use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RING_CAPACITY: usize = 16 * 1024;
const FLUSH_THRESHOLD: usize = 4 * 1024;
const MAX_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CRASH_LOGS: usize = 5;
const UNREPORTED_MARKER: &str = "unreported.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Self::Debug => "DBG",
            Self::Info => "INF",
            Self::Warn => "WRN",
            Self::Error => "ERR",
        }
    }
}

/// Fixed-capacity 16 KB circular byte buffer holding the most recent log lines
/// in memory so panics always capture the lead-up even before disk flush.
struct RingBuffer {
    buf: Box<[u8; RING_CAPACITY]>,
    head: usize,
    len: usize,
}

impl RingBuffer {
    fn new() -> Self {
        Self {
            buf: Box::new([0u8; RING_CAPACITY]),
            head: 0,
            len: 0,
        }
    }

    fn push_bytes(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if data.len() >= RING_CAPACITY {
            let tail = &data[data.len() - RING_CAPACITY..];
            self.buf.copy_from_slice(tail);
            self.head = 0;
            self.len = RING_CAPACITY;
            return;
        }
        for &b in data {
            let write_idx = (self.head + self.len) % RING_CAPACITY;
            if self.len == RING_CAPACITY {
                self.buf[self.head] = b;
                self.head = (self.head + 1) % RING_CAPACITY;
            } else {
                self.buf[write_idx] = b;
                self.len += 1;
            }
        }
    }

    fn snapshot(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.len);
        if self.len == 0 {
            return out;
        }
        let first_len = (RING_CAPACITY - self.head).min(self.len);
        out.extend_from_slice(&self.buf[self.head..self.head + first_len]);
        if self.len > first_len {
            out.extend_from_slice(&self.buf[..self.len - first_len]);
        }
        out
    }
}

struct LoggerInner {
    ring: RingBuffer,
    pending: Vec<u8>,
    oldest_pending: Option<Instant>,
    file: Option<File>,
    crash_dir: Option<PathBuf>,
}

impl LoggerInner {
    fn new() -> Self {
        Self {
            ring: RingBuffer::new(),
            pending: Vec::with_capacity(FLUSH_THRESHOLD),
            oldest_pending: None,
            file: None,
            crash_dir: None,
        }
    }

    fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        if let Some(ref mut file) = self.file {
            let _ = file.write_all(&self.pending);
            let _ = file.flush();
        }
        self.pending.clear();
        self.oldest_pending = None;
    }
}

static LOGGER: OnceLock<Mutex<LoggerInner>> = OnceLock::new();
static STDERR_MIRROR: AtomicBool = AtomicBool::new(false);
static PANIC_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);

fn logger() -> &'static Mutex<LoggerInner> {
    LOGGER.get_or_init(|| Mutex::new(LoggerInner::new()))
}

pub fn init(data_dir: &Path) {
    let env_on = std::env::var_os("RUSTMYSPOTIFY_LOG").is_some_and(|v| !v.is_empty() && v != "0");
    STDERR_MIRROR.store(env_on || cfg!(debug_assertions), Ordering::Relaxed);

    let _ = fs::create_dir_all(data_dir);
    let log_path = data_dir.join("rustmyspotify.log");
    if let Ok(meta) = fs::metadata(&log_path)
        && meta.len() > MAX_LOG_FILE_BYTES
    {
        let _ = fs::rename(&log_path, data_dir.join("rustmyspotify.old.log"));
    }

    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok();

    let crash_dir = data_dir.join("crashes");
    let _ = fs::create_dir_all(&crash_dir);
    prune_crash_logs(&crash_dir);

    let mut guard = match logger().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.file = file;
    guard.crash_dir = Some(crash_dir);
}

pub fn install_panic_hook(data_dir: &Path) {
    if PANIC_HOOK_INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    let fallback_crash_dir = data_dir.join("crashes");
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_crash_report(&fallback_crash_dir, info);
        prev(info);
    }));
}

#[allow(dead_code)]
pub fn shutdown() {
    let mut guard = match logger().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.flush_pending();
    guard.file = None;
}

pub fn write(level: Level, tag: &str, message: &str) {
    if level == Level::Debug && !STDERR_MIRROR.load(Ordering::Relaxed) {
        return;
    }

    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_millis())
        .unwrap_or(0);
    let line = format!("{secs}.{millis:03} [{}] {tag:<10} {message}\n", level.tag());

    if STDERR_MIRROR.load(Ordering::Relaxed) {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }

    let mut guard = match logger().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.ring.push_bytes(line.as_bytes());

    if guard.file.is_some() {
        let now = Instant::now();
        if guard.pending.is_empty() {
            guard.oldest_pending = Some(now);
        }
        guard.pending.extend_from_slice(line.as_bytes());
        let aged = guard
            .oldest_pending
            .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(1));
        if level >= Level::Warn || guard.pending.len() >= FLUSH_THRESHOLD || aged {
            guard.flush_pending();
        }
    }
}

#[allow(dead_code)]
pub fn debug(tag: &str, message: &str) {
    write(Level::Debug, tag, message);
}

pub fn info(tag: &str, message: &str) {
    write(Level::Info, tag, message);
}

pub fn warn(tag: &str, message: &str) {
    write(Level::Warn, tag, message);
}

pub fn error(tag: &str, message: &str) {
    write(Level::Error, tag, message);
}

fn write_crash_report(fallback_crash_dir: &Path, info: &std::panic::PanicHookInfo<'_>) {
    let (crash_dir, ring_tail) = match logger().try_lock() {
        Ok(mut guard) => {
            guard.flush_pending();
            let dir = guard
                .crash_dir
                .clone()
                .unwrap_or_else(|| fallback_crash_dir.to_path_buf());
            let tail = guard.ring.snapshot();
            (dir, tail)
        }
        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
            let mut guard = poisoned.into_inner();
            guard.flush_pending();
            let dir = guard
                .crash_dir
                .clone()
                .unwrap_or_else(|| fallback_crash_dir.to_path_buf());
            let tail = guard.ring.snapshot();
            (dir, tail)
        }
        Err(std::sync::TryLockError::WouldBlock) => (fallback_crash_dir.to_path_buf(), Vec::new()),
    };

    let _ = fs::create_dir_all(&crash_dir);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let filename = format!("crash-{stamp}-{}.log", std::process::id());
    let path = crash_dir.join(&filename);

    let mut report = String::new();
    report.push_str(&format!(
        "RustMySpotify v{} Crash Report (unix={stamp}, os={}, arch={})\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if let Some(loc) = info.location() {
        report.push_str(&format!(
            "Location: {}:{}:{}\n",
            loc.file(),
            loc.line(),
            loc.column()
        ));
    }
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    };
    report.push_str(&format!("Panic: {payload}\n"));
    let backtrace = std::backtrace::Backtrace::force_capture();
    report.push_str(&format!("\nBacktrace:\n{backtrace}\n"));
    if !ring_tail.is_empty() {
        report.push_str("\nRecent Log Tail (16 KB ring):\n");
        report.push_str(&String::from_utf8_lossy(&ring_tail));
    }

    if let Ok(mut file) = File::create(&path) {
        let _ = file.write_all(report.as_bytes());
        let _ = file.sync_all();
        let _ = fs::write(crash_dir.join(UNREPORTED_MARKER), filename.as_bytes());
    }
    prune_crash_logs(&crash_dir);
}

pub fn take_unreported_crash(data_dir: &Path) -> Option<PathBuf> {
    let crash_dir = data_dir.join("crashes");
    let marker = crash_dir.join(UNREPORTED_MARKER);
    let name = fs::read_to_string(&marker).ok()?;
    let _ = fs::remove_file(&marker);
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = crash_dir.join(trimmed);
    candidate.is_file().then_some(candidate)
}

fn prune_crash_logs(crash_dir: &Path) {
    let Ok(entries) = fs::read_dir(crash_dir) else {
        return;
    };
    let mut logs: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?;
            if !name.starts_with("crash-") || !name.ends_with(".log") {
                return None;
            }
            let modified = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();

    if logs.len() <= MAX_CRASH_LOGS {
        return;
    }
    logs.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, old_path) in logs.into_iter().skip(MAX_CRASH_LOGS) {
        let _ = fs::remove_file(old_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_keeps_latest_16kb_on_overflow() {
        let mut ring = RingBuffer::new();
        let prefix = vec![b'A'; RING_CAPACITY];
        ring.push_bytes(&prefix);
        ring.push_bytes(b"TAIL_ENTRY\n");

        let snap = ring.snapshot();
        assert_eq!(snap.len(), RING_CAPACITY);
        assert!(snap.ends_with(b"TAIL_ENTRY\n"));
        assert!(snap.starts_with(b"AAA"));
    }

    #[test]
    fn prunes_crash_logs_to_five_and_clears_unreported_marker() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("rms-log-test-{nanos}"));
        let crash_dir = data_dir.join("crashes");
        fs::create_dir_all(&crash_dir).unwrap();

        for i in 0..8 {
            let p = crash_dir.join(format!("crash-10000{i}-1.log"));
            fs::write(&p, format!("report {i}")).unwrap();
            std::thread::sleep(Duration::from_millis(12));
        }
        prune_crash_logs(&crash_dir);

        let remaining: Vec<_> = fs::read_dir(&crash_dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log"))
            })
            .collect();
        assert_eq!(remaining.len(), MAX_CRASH_LOGS);

        let latest = crash_dir.join("crash-100007-1.log");
        assert!(latest.is_file());
        fs::write(crash_dir.join(UNREPORTED_MARKER), "crash-100007-1.log").unwrap();

        assert_eq!(take_unreported_crash(&data_dir), Some(latest));
        assert_eq!(take_unreported_crash(&data_dir), None);

        let _ = fs::remove_dir_all(&data_dir);
    }
}
