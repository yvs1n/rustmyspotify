// Zero-SDK Discord Rich Presence over the local Discord IPC pipe/socket
// (\\.\pipe\discord-ipc-0..9 on Windows; $XDG_RUNTIME_DIR / /tmp on Unix).
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const MAX_FRAME_BYTES: usize = 64 * 1024;
const RATE_LIMIT_COUNT: usize = 5;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(20);
const TIMESTAMP_SLACK_MS: i64 = 2000;
const INITIAL_BACKOFF: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordActivity {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub image_url: String,
    pub start_unix_ms: i64,
    pub end_unix_ms: i64,
}

impl DiscordActivity {
    fn same_within_slack(&self, other: &Self) -> bool {
        self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.image_url == other.image_url
            && (self.start_unix_ms - other.start_unix_ms).abs() <= TIMESTAMP_SLACK_MS
            && (self.end_unix_ms - other.end_unix_ms).abs() <= TIMESTAMP_SLACK_MS
    }
}

#[derive(Debug, Clone, Default)]
struct WantedState {
    client_id: Option<String>,
    activity: Option<DiscordActivity>,
    shutdown: bool,
    generation: u64,
}

#[derive(Debug, Default)]
struct Inner {
    state: Mutex<WantedState>,
    cv: Condvar,
    connected: AtomicBool,
    connect_attempts: AtomicU64,
    frames_sent: AtomicU64,
    handled_gen: AtomicU64,
    idle_cv: Condvar,
}

pub struct DiscordRpc {
    inner: Arc<Inner>,
    worker: Option<std::thread::JoinHandle<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscordStats {
    pub connected: bool,
    pub connect_attempts: u64,
    pub frames_sent: u64,
}

impl DiscordRpc {
    pub fn new() -> Self {
        Self::with_pipe_base(default_ipc_base())
    }

    pub fn with_pipe_base(base: impl Into<String>) -> Self {
        let base = base.into();
        let inner = Arc::new(Inner::default());
        let worker_inner = Arc::clone(&inner);
        let worker = std::thread::Builder::new()
            .name("rms-discord-rpc".into())
            .spawn(move || worker_loop(&worker_inner, &base))
            .ok();
        Self { inner, worker }
    }

    pub fn set_client_id(&self, client_id: Option<String>) {
        let normalized = client_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut st = self.inner.state.lock().unwrap();
        if st.client_id != normalized {
            st.client_id = normalized;
            st.generation += 1;
            self.inner.cv.notify_one();
        }
    }

    pub fn set_activity(&self, activity: DiscordActivity) {
        let mut st = self.inner.state.lock().unwrap();
        if let Some(prev) = &st.activity
            && prev.same_within_slack(&activity)
        {
            return;
        }
        st.activity = Some(activity);
        st.generation += 1;
        self.inner.cv.notify_one();
    }

    pub fn clear(&self) {
        let mut st = self.inner.state.lock().unwrap();
        if st.activity.is_some() {
            st.activity = None;
            st.generation += 1;
            self.inner.cv.notify_one();
        }
    }

    pub fn stats(&self) -> DiscordStats {
        DiscordStats {
            connected: self.inner.connected.load(Ordering::Relaxed),
            connect_attempts: self.inner.connect_attempts.load(Ordering::Relaxed),
            frames_sent: self.inner.frames_sent.load(Ordering::Relaxed),
        }
    }

    #[cfg(test)]
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let target_gen = self.inner.state.lock().unwrap().generation;
        let deadline = Instant::now() + timeout;
        let mut guard = self.inner.state.lock().unwrap();
        while self.inner.handled_gen.load(Ordering::Acquire) < target_gen {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (g, res) = self.inner.idle_cv.wait_timeout(guard, rem).unwrap();
            guard = g;
            if res.timed_out() && self.inner.handled_gen.load(Ordering::Acquire) < target_gen {
                return false;
            }
        }
        true
    }
}

impl Default for DiscordRpc {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DiscordRpc {
    fn drop(&mut self) {
        {
            let mut st = self.inner.state.lock().unwrap();
            st.shutdown = true;
            st.activity = None;
            st.generation += 1;
            self.inner.cv.notify_one();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// Truncates or pads text to Discord's `[2, 128]` UTF-16 code unit requirement.
pub fn fit_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let utf16_len: usize = trimmed.chars().map(|c| c.len_utf16()).sum();
    if utf16_len == 1 {
        let mut out = String::with_capacity(trimmed.len() + 3);
        out.push_str(trimmed);
        out.push('\u{200B}');
        return out;
    }
    if utf16_len <= 128 {
        return trimmed.to_string();
    }
    let mut out = String::new();
    let mut units = 0usize;
    for ch in trimmed.chars() {
        let next_units = ch.len_utf16();
        if units + next_units > 127 {
            break;
        }
        out.push(ch);
        units += next_units;
    }
    out.push('…');
    out
}

pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn encode_frame(op: i32, json_payload: &str) -> Vec<u8> {
    let bytes = json_payload.as_bytes();
    let len = bytes.len() as i32;
    let mut buf = Vec::with_capacity(8 + bytes.len());
    buf.extend_from_slice(&op.to_le_bytes());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(bytes);
    buf
}

fn build_handshake_json(client_id: &str) -> String {
    format!("{{\"v\":1,\"client_id\":{}}}", json_escape(client_id))
}

fn build_set_activity_json(pid: u32, activity: Option<&DiscordActivity>, nonce: u64) -> String {
    let mut out = format!("{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid},\"activity\":");
    match activity {
        None => out.push_str("null"),
        Some(act) => {
            out.push_str("{\"type\":2");
            let details = fit_text(&act.title);
            if !details.is_empty() {
                out.push_str(&format!(",\"details\":{}", json_escape(&details)));
            }
            let state_text = fit_text(&act.artist);
            if !state_text.is_empty() {
                out.push_str(&format!(",\"state\":{}", json_escape(&state_text)));
            }
            if !act.image_url.trim().is_empty() || !act.album.trim().is_empty() {
                out.push_str(",\"assets\":{");
                let mut first = true;
                let url = act.image_url.trim();
                if url.starts_with("https://") {
                    out.push_str(&format!("\"large_image\":{}", json_escape(url)));
                    first = false;
                }
                let album_fit = fit_text(&act.album);
                if !album_fit.is_empty() {
                    if !first {
                        out.push(',');
                    }
                    out.push_str(&format!("\"large_text\":{}", json_escape(&album_fit)));
                }
                out.push('}');
            }
            if act.start_unix_ms > 0 && act.end_unix_ms > act.start_unix_ms {
                out.push_str(&format!(
                    ",\"timestamps\":{{\"start\":{},\"end\":{}}}",
                    act.start_unix_ms, act.end_unix_ms
                ));
            } else if act.start_unix_ms > 0 {
                out.push_str(&format!(
                    ",\"timestamps\":{{\"start\":{}}}",
                    act.start_unix_ms
                ));
            }
            out.push('}');
        }
    }
    out.push_str(&format!("}},\"nonce\":\"rms-{nonce}\"}}"));
    out
}

fn worker_loop(inner: &Inner, base: &str) {
    let pid = std::process::id();
    let mut transport: Option<IpcTransport> = None;
    let mut active_client_id: Option<String> = None;
    let mut last_sent_activity: Option<DiscordActivity> = None;
    let mut sent_times: VecDeque<Instant> = VecDeque::new();
    let mut backoff = INITIAL_BACKOFF;
    let mut retry_at: Option<Instant> = None;
    let mut nonce: u64 = 1;

    loop {
        let snapshot = {
            let mut st = inner.state.lock().unwrap();
            loop {
                if st.shutdown {
                    break st.clone();
                }
                let need_send = match (&st.client_id, &st.activity) {
                    (None, _) => transport.is_some(),
                    (Some(cid), wanted_act) => {
                        if active_client_id.as_deref() != Some(cid.as_str()) {
                            wanted_act.is_some() || transport.is_some()
                        } else {
                            match (wanted_act, &last_sent_activity) {
                                (None, None) => false,
                                (None, Some(_)) => true,
                                (Some(a), Some(b))
                                    if a.same_within_slack(b) && transport.is_some() =>
                                {
                                    false
                                }
                                (Some(_), _) => true,
                            }
                        }
                    }
                };

                if !need_send {
                    mark_handled(inner, st.generation);
                    st = inner.cv.wait(st).unwrap();
                    continue;
                }

                let now = Instant::now();
                let mut wait_dur: Option<Duration> = None;
                if transport.is_none()
                    && let Some(until) = retry_at
                    && until > now
                {
                    wait_dur = Some(until - now);
                }

                if wait_dur.is_none() && transport.is_some() {
                    while let Some(&front) = sent_times.front() {
                        if now.duration_since(front) >= RATE_LIMIT_WINDOW {
                            sent_times.pop_front();
                        } else {
                            break;
                        }
                    }
                    if sent_times.len() >= RATE_LIMIT_COUNT
                        && let Some(&oldest) = sent_times.front()
                    {
                        let rate_wait =
                            RATE_LIMIT_WINDOW.saturating_sub(now.duration_since(oldest));
                        if !rate_wait.is_zero() {
                            wait_dur = Some(rate_wait);
                        }
                    }
                }

                if let Some(dur) = wait_dur {
                    mark_handled(inner, st.generation);
                    let (new_st, _) = inner.cv.wait_timeout(st, dur).unwrap();
                    st = new_st;
                    continue;
                }

                break st.clone();
            }
        };

        if snapshot.shutdown {
            if let Some(mut t) = transport.take()
                && last_sent_activity.is_some()
            {
                let payload = build_set_activity_json(pid, None, nonce);
                let _ = t.write_frame(1, &payload);
            }
            inner.connected.store(false, Ordering::Relaxed);
            mark_handled(inner, snapshot.generation);
            break;
        }

        let Some(cid) = snapshot.client_id.clone() else {
            if let Some(mut t) = transport.take()
                && last_sent_activity.is_some()
            {
                let payload = build_set_activity_json(pid, None, nonce);
                nonce += 1;
                let _ = t.write_frame(1, &payload);
            }
            last_sent_activity = None;
            active_client_id = None;
            inner.connected.store(false, Ordering::Relaxed);
            mark_handled(inner, snapshot.generation);
            continue;
        };

        // Reconnect if app ID changed
        if active_client_id.as_deref() != Some(cid.as_str()) {
            transport = None;
            last_sent_activity = None;
            active_client_id = None;
            inner.connected.store(false, Ordering::Relaxed);
            retry_at = None;
            backoff = INITIAL_BACKOFF;
        }

        if snapshot.activity.is_none() && transport.is_none() {
            last_sent_activity = None;
            mark_handled(inner, snapshot.generation);
            continue;
        }

        if transport.is_none() {
            inner.connect_attempts.fetch_add(1, Ordering::Relaxed);
            match connect_and_handshake(base, &cid) {
                Ok(t) => {
                    transport = Some(t);
                    active_client_id = Some(cid.clone());
                    backoff = INITIAL_BACKOFF;
                    retry_at = None;
                    inner.connected.store(true, Ordering::Relaxed);
                }
                Err(_) => {
                    inner.connected.store(false, Ordering::Relaxed);
                    retry_at = Some(Instant::now() + backoff);
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    mark_handled(inner, snapshot.generation);
                    continue;
                }
            }
        }

        if let Some(t) = transport.as_mut() {
            let json = build_set_activity_json(pid, snapshot.activity.as_ref(), nonce);
            nonce += 1;
            if t.write_frame(1, &json).is_ok() {
                let _ = t.drain_replies();
                sent_times.push_back(Instant::now());
                inner.frames_sent.fetch_add(1, Ordering::Relaxed);
                last_sent_activity = snapshot.activity.clone();
                if last_sent_activity.is_none() {
                    // Nothing left to display; keep pipe open briefly or close cleanly on pause
                    transport = None;
                    inner.connected.store(false, Ordering::Relaxed);
                }
            } else {
                transport = None;
                last_sent_activity = None;
                inner.connected.store(false, Ordering::Relaxed);
                retry_at = Some(Instant::now() + backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
        mark_handled(inner, snapshot.generation);
    }
}

fn mark_handled(inner: &Inner, generation: u64) {
    let prev = inner.handled_gen.load(Ordering::Acquire);
    if generation > prev {
        inner.handled_gen.store(generation, Ordering::Release);
        inner.idle_cv.notify_all();
    }
}

fn connect_and_handshake(base: &str, client_id: &str) -> Result<IpcTransport, ()> {
    for idx in 0..10 {
        for candidate in candidate_endpoints(base, idx) {
            if let Ok(mut t) = IpcTransport::connect(&candidate) {
                let hs = build_handshake_json(client_id);
                if t.write_frame(0, &hs).is_ok()
                    && let Ok((op, _)) = t.read_frame(Duration::from_secs(2))
                    && op == 1
                {
                    return Ok(t);
                }
            }
        }
    }
    Err(())
}

fn default_ipc_base() -> String {
    #[cfg(target_os = "windows")]
    {
        r"\\.\pipe\discord-ipc-".to_string()
    }
    #[cfg(not(target_os = "windows"))]
    {
        "discord-ipc-".to_string()
    }
}

fn candidate_endpoints(base: &str, idx: usize) -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        vec![format!("{base}{idx}")]
    }
    #[cfg(not(target_os = "windows"))]
    {
        if base.contains('/') {
            return vec![format!("{base}{idx}")];
        }
        let mut dirs = Vec::new();
        for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
            if let Ok(v) = std::env::var(var)
                && !v.trim().is_empty()
            {
                let clean = v.trim_end_matches('/').to_string();
                dirs.push(clean.clone());
                dirs.push(format!("{clean}/app/com.discordapp.Discord"));
                dirs.push(format!("{clean}/snap.discord"));
            }
        }
        dirs.push("/tmp".to_string());
        dirs.into_iter()
            .map(|d| format!("{d}/{base}{idx}"))
            .collect()
    }
}

#[cfg(target_os = "windows")]
struct IpcTransport {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(target_os = "windows")]
impl IpcTransport {
    fn connect(pipe_name: &str) -> Result<Self, ()> {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
        };
        use windows::core::PCWSTR;

        const GENERIC_RW: u32 = 0x8000_0000 | 0x4000_0000;
        let wide: Vec<u16> = OsStr::new(pipe_name).encode_wide().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_RW,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|_| ())?;
        if handle == INVALID_HANDLE_VALUE {
            return Err(());
        }
        Ok(Self { handle })
    }

    fn write_frame(&mut self, op: i32, json: &str) -> Result<(), ()> {
        let frame = encode_frame(op, json);
        if frame.len() > MAX_FRAME_BYTES + 8 {
            return Err(());
        }
        self.overlapped_write(&frame, Duration::from_secs(2))
    }

    fn read_frame(&mut self, timeout: Duration) -> Result<(i32, String), ()> {
        let mut hdr = [0u8; 8];
        self.overlapped_read_exact(&mut hdr, timeout)?;
        let op = i32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let len = i32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if len < 0 || (len as usize) > MAX_FRAME_BYTES {
            return Err(());
        }
        let mut payload = vec![0u8; len as usize];
        if len > 0 {
            self.overlapped_read_exact(&mut payload, timeout)?;
        }
        Ok((op, String::from_utf8_lossy(&payload).into_owned()))
    }

    fn drain_replies(&mut self) -> Result<(), ()> {
        use windows::Win32::System::Pipes::PeekNamedPipe;
        loop {
            let mut avail = 0u32;
            let ok = unsafe { PeekNamedPipe(self.handle, None, 0, None, Some(&mut avail), None) };
            if ok.is_err() || avail < 8 {
                break;
            }
            let (op, _) = self.read_frame(Duration::from_millis(500))?;
            if op == 3 {
                let _ = self.write_frame(4, "{}");
            } else if op == 2 {
                return Err(());
            }
        }
        Ok(())
    }

    fn overlapped_write(&self, data: &[u8], timeout: Duration) -> Result<(), ()> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, GetLastError};
        use windows::Win32::Storage::FileSystem::WriteFile;
        use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

        let event = unsafe { CreateEventW(None, true, false, None) }.map_err(|_| ())?;
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut written = 0u32;
        let res = unsafe { WriteFile(self.handle, Some(data), Some(&mut written), Some(&mut ov)) };
        let ok = match res {
            Ok(()) => true,
            Err(_) => {
                if unsafe { GetLastError() } == ERROR_IO_PENDING {
                    let wait = unsafe { WaitForSingleObject(event, timeout.as_millis() as u32) };
                    if wait.0 == 0 {
                        unsafe { GetOverlappedResult(self.handle, &ov, &mut written, false) }
                            .is_ok()
                    } else {
                        unsafe {
                            let _ = CancelIoEx(self.handle, Some(&ov));
                        }
                        false
                    }
                } else {
                    false
                }
            }
        };
        unsafe {
            let _ = CloseHandle(event);
        }
        if ok && written as usize == data.len() {
            Ok(())
        } else {
            Err(())
        }
    }

    fn overlapped_read_exact(&self, mut buf: &mut [u8], timeout: Duration) -> Result<(), ()> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, GetLastError};
        use windows::Win32::Storage::FileSystem::ReadFile;
        use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

        while !buf.is_empty() {
            let event = unsafe { CreateEventW(None, true, false, None) }.map_err(|_| ())?;
            let mut ov = OVERLAPPED {
                hEvent: event,
                ..Default::default()
            };
            let mut read = 0u32;
            let res = unsafe { ReadFile(self.handle, Some(buf), Some(&mut read), Some(&mut ov)) };
            let ok = match res {
                Ok(()) => true,
                Err(_) => {
                    if unsafe { GetLastError() } == ERROR_IO_PENDING {
                        let wait =
                            unsafe { WaitForSingleObject(event, timeout.as_millis() as u32) };
                        if wait.0 == 0 {
                            unsafe { GetOverlappedResult(self.handle, &ov, &mut read, false) }
                                .is_ok()
                        } else {
                            unsafe {
                                let _ = CancelIoEx(self.handle, Some(&ov));
                            }
                            false
                        }
                    } else {
                        false
                    }
                }
            };
            unsafe {
                let _ = CloseHandle(event);
            }
            if !ok || read == 0 {
                return Err(());
            }
            buf = &mut buf[read as usize..];
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
impl Drop for IpcTransport {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

#[cfg(not(target_os = "windows"))]
struct IpcTransport {
    stream: std::os::unix::net::UnixStream,
}

#[cfg(not(target_os = "windows"))]
impl IpcTransport {
    fn connect(path: &str) -> Result<Self, ()> {
        use std::os::unix::net::UnixStream;
        let stream = UnixStream::connect(path).map_err(|_| ())?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        Ok(Self { stream })
    }

    fn write_frame(&mut self, op: i32, json: &str) -> Result<(), ()> {
        use std::io::Write;
        let frame = encode_frame(op, json);
        if frame.len() > MAX_FRAME_BYTES + 8 {
            return Err(());
        }
        self.stream.write_all(&frame).map_err(|_| ())
    }

    fn read_frame(&mut self, timeout: Duration) -> Result<(i32, String), ()> {
        use std::io::Read;
        let _ = self.stream.set_read_timeout(Some(timeout));
        let mut hdr = [0u8; 8];
        self.stream.read_exact(&mut hdr).map_err(|_| ())?;
        let op = i32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let len = i32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if len < 0 || (len as usize) > MAX_FRAME_BYTES {
            return Err(());
        }
        let mut payload = vec![0u8; len as usize];
        if len > 0 {
            self.stream.read_exact(&mut payload).map_err(|_| ())?;
        }
        Ok((op, String::from_utf8_lossy(&payload).into_owned()))
    }

    fn drain_replies(&mut self) -> Result<(), ()> {
        let _ = self.stream.set_nonblocking(true);
        let res = loop {
            match self.read_frame(Duration::from_millis(50)) {
                Ok((3, _)) => {
                    let _ = self.stream.set_nonblocking(false);
                    let _ = self.write_frame(4, "{}");
                    let _ = self.stream.set_nonblocking(true);
                }
                Ok((2, _)) => break Err(()),
                Ok(_) => continue,
                Err(_) => break Ok(()),
            }
        };
        let _ = self.stream.set_nonblocking(false);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_text_enforces_discord_bounds() {
        assert_eq!(fit_text("A"), "A\u{200B}");
        assert_eq!(fit_text("Hi"), "Hi");
        let long = "x".repeat(200);
        let fitted = fit_text(&long);
        let utf16: usize = fitted.chars().map(|c| c.len_utf16()).sum();
        assert_eq!(utf16, 128);
        assert!(fitted.ends_with('…'));

        let emoji_long = "🎵".repeat(80); // 160 UTF-16 units
        let fitted_emoji = fit_text(&emoji_long);
        let utf16_e: usize = fitted_emoji.chars().map(|c| c.len_utf16()).sum();
        assert!(utf16_e <= 128);
        assert!(fitted_emoji.ends_with('…'));
    }

    #[test]
    fn activity_json_formats_listening_payload() {
        let act = DiscordActivity {
            title: "Nightcall".to_string(),
            artist: "Kavinsky".to_string(),
            album: "OutRun".to_string(),
            image_url: "https://i.scdn.co/image/abc".to_string(),
            start_unix_ms: 1_700_000_000_000,
            end_unix_ms: 1_700_000_250_000,
        };
        let json = build_set_activity_json(42, Some(&act), 7);
        assert!(json.contains("\"type\":2"));
        assert!(json.contains("\"details\":\"Nightcall\""));
        assert!(json.contains("\"state\":\"Kavinsky\""));
        assert!(json.contains("\"large_image\":\"https://i.scdn.co/image/abc\""));
        assert!(json.contains("\"timestamps\":{\"start\":1700000000000,\"end\":1700000250000}"));
        let cleared = build_set_activity_json(42, None, 8);
        assert!(cleared.contains("\"activity\":null"));
    }

    #[test]
    fn activity_dedup_respects_two_second_slack() {
        let a = DiscordActivity {
            title: "A".into(),
            artist: "B".into(),
            album: "C".into(),
            image_url: String::new(),
            start_unix_ms: 10_000,
            end_unix_ms: 100_000,
        };
        let mut b = a.clone();
        b.start_unix_ms = 11_500;
        b.end_unix_ms = 101_500;
        assert!(a.same_within_slack(&b));
        b.start_unix_ms = 13_000;
        assert!(!a.same_within_slack(&b));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_named_pipe_handshake_and_activity_exchange() {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
        };
        use windows::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
        };
        use windows::core::PCWSTR;

        let unique = format!(
            r"\\.\pipe\rms-test-discord-{}-",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let pipe0 = format!("{unique}0");
        let wide: Vec<u16> = OsStr::new(&pipe0).encode_wide().chain(Some(0)).collect();
        let server = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        assert_ne!(server, INVALID_HANDLE_VALUE);
        let _ = FILE_FLAG_OVERLAPPED;

        let srv_addr = server.0 as usize;
        let server_thread = std::thread::spawn(move || {
            let srv = windows::Win32::Foundation::HANDLE(srv_addr as *mut std::ffi::c_void);
            unsafe {
                let _ = ConnectNamedPipe(srv, None);
            }
            let read_frame = |h| -> (i32, String) {
                let mut hdr = [0u8; 8];
                let mut got = 0u32;
                let mut off = 0usize;
                while off < 8 {
                    let _ = unsafe { ReadFile(h, Some(&mut hdr[off..]), Some(&mut got), None) };
                    assert!(got > 0);
                    off += got as usize;
                }
                let op = i32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                let len = i32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                let mut body = vec![0u8; len];
                let mut boff = 0usize;
                while boff < len {
                    let _ = unsafe { ReadFile(h, Some(&mut body[boff..]), Some(&mut got), None) };
                    assert!(got > 0);
                    boff += got as usize;
                }
                (op, String::from_utf8_lossy(&body).into_owned())
            };

            let (op0, body0) = read_frame(srv);
            assert_eq!(op0, 0);
            assert!(body0.contains("123456789"));

            let reply = encode_frame(1, "{\"cmd\":\"DISPATCH\",\"evt\":\"READY\"}");
            let mut wrote = 0u32;
            let _ = unsafe { WriteFile(srv, Some(&reply), Some(&mut wrote), None) };

            let (op1, body1) = read_frame(srv);
            assert_eq!(op1, 1);
            assert!(body1.contains("SET_ACTIVITY"));
            assert!(body1.contains("Instant Crush"));

            let (op2, body2) = read_frame(srv);
            assert_eq!(op2, 1);
            assert!(body2.contains("\"activity\":null"));

            unsafe {
                let _ = CloseHandle(srv);
            }
        });

        let rpc = DiscordRpc::with_pipe_base(unique);
        rpc.set_client_id(Some("123456789".to_string()));
        rpc.set_activity(DiscordActivity {
            title: "Instant Crush".into(),
            artist: "Daft Punk".into(),
            album: "Random Access Memories".into(),
            image_url: "https://i.scdn.co/image/ram".into(),
            start_unix_ms: 1000,
            end_unix_ms: 5000,
        });
        assert!(rpc.wait_idle(Duration::from_secs(3)));
        rpc.clear();
        assert!(rpc.wait_idle(Duration::from_secs(3)));
        let st = rpc.stats();
        assert!(st.frames_sent >= 2);
        drop(rpc);
        server_thread.join().unwrap();
    }
}
