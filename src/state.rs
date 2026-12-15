#[cfg(not(target_os = "windows"))]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SAVE_TICKET: AtomicU64 = AtomicU64::new(1);
static INCIDENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Returns a monotonically increasing ticket so stale background saves cannot
/// overwrite newer state.
#[allow(dead_code)]
pub fn next_save_ticket() -> u64 {
    SAVE_TICKET.fetch_add(1, Ordering::AcqRel)
}

/// Drains any user-facing recovery notices recorded during `load()` (e.g.
/// when a damaged config file was quarantined to `.corrupt`).
pub fn take_recovery_notices() -> Vec<String> {
    let mut guard = match INCIDENTS.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    std::mem::take(&mut *guard)
}

fn push_notice(msg: String) {
    let mut guard = match INCIDENTS.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    guard.push(msg);
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

#[cfg(target_os = "windows")]
fn move_replace_writethrough(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
    };
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    let from_w: Vec<u16> = OsStr::new(from)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to_w: Vec<u16> = OsStr::new(to)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;

    for attempt in 0..5 {
        let res = unsafe { MoveFileExW(PCWSTR(from_w.as_ptr()), PCWSTR(to_w.as_ptr()), flags) };
        if res.is_ok() {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        let code = err.raw_os_error().unwrap_or(0) as u32;
        if attempt >= 4
            || (code != ERROR_SHARING_VIOLATION.0
                && code != ERROR_ACCESS_DENIED.0
                && code != ERROR_LOCK_VIOLATION.0)
        {
            return Err(err);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    unreachable!()
}

#[cfg(not(target_os = "windows"))]
fn sync_parent_dir(path: &Path) {
    if let Some(dir) = path.parent()
        && let Ok(f) = File::open(dir)
    {
        let _ = f.sync_all();
    }
}

#[cfg(not(target_os = "windows"))]
fn move_replace_writethrough(from: &Path, to: &Path) -> std::io::Result<()> {
    for attempt in 0..5 {
        match fs::rename(from, to) {
            Ok(()) => {
                sync_parent_dir(to);
                return Ok(());
            }
            Err(e) if attempt < 4 && e.kind() == std::io::ErrorKind::Interrupted => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn write_flushed_temp(tmp: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    Ok(())
}

/// Crash-safe atomic write:
/// 1. Write & flush `<file>.tmp`
/// 2. Optionally rotate existing `<file>` -> `<file>.old`
/// 3. Write-through rename `<file>.tmp` -> `<file>` (restoring `.old` on failure)
pub(crate) fn atomic_write(path: &Path, data: &[u8], keep_old: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = sibling_with_suffix(path, ".tmp");
    if let Err(e) = write_flushed_temp(&tmp, data) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    let old = sibling_with_suffix(path, ".old");
    let rotated = keep_old && path.exists() && move_replace_writethrough(path, &old).is_ok();

    if let Err(e) = move_replace_writethrough(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        if rotated {
            let _ = move_replace_writethrough(&old, path);
        }
        return Err(e);
    }
    Ok(())
}

fn next_corrupt_path(path: &Path) -> Option<PathBuf> {
    for n in 1..100 {
        let suffix = if n == 1 {
            ".corrupt".to_string()
        } else {
            format!(".corrupt-{n}")
        };
        let candidate = sibling_with_suffix(path, &suffix);
        if !candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn safe_load_with_recovery<T>(path: &Path, accept: impl Fn(&str) -> Option<T>) -> Option<T> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");

    let try_candidate = |candidate: &Path| -> Option<(String, T)> {
        let bytes = fs::read(candidate).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let parsed = accept(&text)?;
        Some((text, parsed))
    };

    match fs::read(path) {
        Ok(bytes) => {
            if let Ok(text) = String::from_utf8(bytes)
                && let Some(parsed) = accept(&text)
            {
                return Some(parsed);
            }

            // Damaged config on disk: preserve it as `.corrupt` (never silently overwrite)
            let kept = next_corrupt_path(path)
                .and_then(|dest| move_replace_writethrough(path, &dest).ok().map(|()| dest));
            let old_path = sibling_with_suffix(path, ".old");
            if let Some((old_text, restored)) = try_candidate(&old_path) {
                let _ = atomic_write(path, old_text.as_bytes(), false);
                crate::log::warn(
                    "state",
                    &format!("{name} was damaged; restored backup (.old)"),
                );
                push_notice(format!("Restored {name} from backup"));
                return Some(restored);
            }

            let detail = kept
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(|n| format!("kept as {n}"))
                .unwrap_or_else(|| "reset to defaults".to_string());
            crate::log::warn("state", &format!("{name} was damaged ({detail})"));
            push_notice(format!("Damaged {name} reset ({detail})"));
            None
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            for suffix in [".tmp", ".old"] {
                let cand = sibling_with_suffix(path, suffix);
                if let Some((text, restored)) = try_candidate(&cand) {
                    let _ = atomic_write(path, text.as_bytes(), false);
                    crate::log::warn("state", &format!("{name} missing; recovered from {suffix}"));
                    return Some(restored);
                }
            }
            None
        }
        Err(e) => {
            crate::log::warn("state", &format!("failed reading {name}: {e}"));
            let old_path = sibling_with_suffix(path, ".old");
            try_candidate(&old_path).map(|(_, v)| v)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowGeometry {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

impl Default for WindowGeometry {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1360,
            height: 860,
            maximized: false,
        }
    }
}

impl WindowGeometry {
    pub fn load(path: &Path) -> Self {
        safe_load_with_recovery(path, Self::parse_checked).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Err(e) = atomic_write(path, self.serialize().as_bytes(), true) {
            crate::log::warn("state", &format!("failed saving {}: {e}", path.display()));
        }
    }

    fn parse_checked(raw: &str) -> Option<Self> {
        if raw.contains('\0') {
            return None;
        }
        let mut geom = Self::default();
        let mut valid_keys = 0usize;
        let mut non_empty_lines = 0usize;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            non_empty_lines += 1;
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            match key {
                "x" => {
                    if let Ok(v) = val.parse::<i32>()
                        && (-8000..=16000).contains(&v)
                    {
                        geom.x = Some(v);
                        valid_keys += 1;
                    }
                }
                "y" => {
                    if let Ok(v) = val.parse::<i32>()
                        && (-8000..=16000).contains(&v)
                    {
                        geom.y = Some(v);
                        valid_keys += 1;
                    }
                }
                "width" => {
                    if let Ok(v) = val.parse::<u32>()
                        && (480..=10000).contains(&v)
                    {
                        geom.width = v;
                        valid_keys += 1;
                    }
                }
                "height" => {
                    if let Ok(v) = val.parse::<u32>()
                        && (360..=10000).contains(&v)
                    {
                        geom.height = v;
                        valid_keys += 1;
                    }
                }
                "maximized" => {
                    geom.maximized = val == "true" || val == "1";
                    valid_keys += 1;
                }
                _ => {}
            }
        }
        if non_empty_lines > 0 && valid_keys == 0 {
            return None;
        }
        Some(geom)
    }

    #[cfg(test)]
    fn parse(raw: &str) -> Self {
        Self::parse_checked(raw).unwrap_or_default()
    }

    fn serialize(&self) -> String {
        let mut out = String::new();
        if let Some(x) = self.x {
            out.push_str(&format!("x={x}\n"));
        }
        if let Some(y) = self.y {
            out.push_str(&format!("y={y}\n"));
        }
        out.push_str(&format!("width={}\n", self.width));
        out.push_str(&format!("height={}\n", self.height));
        out.push_str(&format!("maximized={}\n", self.maximized));
        out
    }
}

pub const PRIVATE_SESSION_SECS: i64 = 6 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiFilterMode {
    Off,
    #[default]
    Mark,
    Hide,
}

impl AiFilterMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Mark => "mark",
            Self::Hide => "hide",
        }
    }

    pub fn from_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "0" => Some(Self::Off),
            "mark" | "1" => Some(Self::Mark),
            "hide" | "2" => Some(Self::Hide),
            _ => None,
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::Mark,
            Self::Mark => Self::Hide,
            Self::Hide => Self::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub shield_enabled: bool,
    pub app_volume: u8,
    pub app_muted: bool,
    pub download_dir: Option<PathBuf>,
    pub spotdl_enabled: bool,
    pub private_session_until: i64,
    pub discord_rpc_enabled: bool,
    pub discord_client_id: Option<String>,
    pub ai_filter_mode: AiFilterMode,
    pub song_toasts_enabled: bool,
    pub lyrics_romanize: bool,
    pub mini_player_mode: String,
    pub mini_player_pos: Option<(i32, i32)>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            shield_enabled: true,
            app_volume: 100,
            app_muted: false,
            download_dir: None,
            spotdl_enabled: true,
            private_session_until: 0,
            discord_rpc_enabled: true,
            discord_client_id: None,
            ai_filter_mode: AiFilterMode::Mark,
            song_toasts_enabled: true,
            lyrics_romanize: true,
            mini_player_mode: "strip".to_string(),
            mini_player_pos: None,
        }
    }
}

pub fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn encode_dir_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            '\0' => out.push_str("%00"),
            _ => out.push(ch),
        }
    }
    out
}

fn decode_dir_value(encoded: &str) -> Option<String> {
    let mut out = String::with_capacity(encoded.len());
    let bytes = encoded.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            match &bytes[i + 1..i + 3] {
                b"25" => {
                    out.push('%');
                    i += 3;
                    continue;
                }
                b"0A" | b"0a" => {
                    out.push('\n');
                    i += 3;
                    continue;
                }
                b"0D" | b"0d" => {
                    out.push('\r');
                    i += 3;
                    continue;
                }
                b"00" => return None,
                _ => {}
            }
        }
        let ch = encoded[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    Some(out)
}

impl AppSettings {
    pub fn is_private_session_active(&self, now_secs: i64) -> bool {
        self.private_session_until > now_secs
    }

    pub fn private_session_remaining_mins(&self, now_secs: i64) -> i64 {
        let rem = self.private_session_until.saturating_sub(now_secs);
        if rem <= 0 { 0 } else { (rem + 59) / 60 }
    }

    pub fn start_private_session(&mut self, now_secs: i64) {
        self.private_session_until = now_secs.saturating_add(PRIVATE_SESSION_SECS);
    }

    pub fn stop_private_session(&mut self) {
        self.private_session_until = 0;
    }

    pub fn effective_discord_client_id(&self) -> Option<String> {
        if let Some(id) = &self.discord_client_id {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        std::env::var("RUSTMYSPOTIFY_DISCORD_CLIENT_ID")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    pub fn load(path: &Path) -> Self {
        safe_load_with_recovery(path, Self::parse_checked).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Err(e) = atomic_write(path, self.serialize().as_bytes(), true) {
            crate::log::warn("state", &format!("failed saving {}: {e}", path.display()));
        }
    }

    fn parse_checked(raw: &str) -> Option<Self> {
        if raw.contains('\0') {
            return None;
        }
        let mut s = Self::default();
        let mut valid_keys = 0usize;
        let mut non_empty_lines = 0usize;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            non_empty_lines += 1;
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            match key {
                "shield_enabled" => {
                    s.shield_enabled = val == "true" || val == "1";
                    valid_keys += 1;
                }
                "app_volume" => {
                    if let Ok(v) = val.parse::<u8>() {
                        s.app_volume = v.min(100);
                        valid_keys += 1;
                    }
                }
                "app_muted" => {
                    s.app_muted = val == "true" || val == "1";
                    valid_keys += 1;
                }
                "download_dir" => {
                    if !val.is_empty() {
                        s.download_dir = Some(PathBuf::from(val));
                        valid_keys += 1;
                    }
                }
                "download_dir_esc" => {
                    if !val.is_empty()
                        && let Some(decoded) = decode_dir_value(val)
                    {
                        s.download_dir = Some(PathBuf::from(decoded));
                        valid_keys += 1;
                    }
                }
                "spotdl_enabled" => {
                    s.spotdl_enabled = val == "true" || val == "1";
                    valid_keys += 1;
                }
                "private_session_until" => {
                    if let Ok(v) = val.parse::<i64>() {
                        s.private_session_until = v.max(0);
                        valid_keys += 1;
                    }
                }
                "discord_rpc_enabled" => {
                    s.discord_rpc_enabled = val == "true" || val == "1";
                    valid_keys += 1;
                }
                "discord_client_id" => {
                    if !val.is_empty() && val.chars().all(|c| c.is_ascii_digit()) {
                        s.discord_client_id = Some(val.to_string());
                        valid_keys += 1;
                    }
                }
                "ai_filter_mode" => {
                    if let Some(m) = AiFilterMode::from_str(val) {
                        s.ai_filter_mode = m;
                        valid_keys += 1;
                    }
                }
                "song_toasts_enabled" => {
                    s.song_toasts_enabled = val == "true" || val == "1";
                    valid_keys += 1;
                }
                "lyrics_romanize" => {
                    s.lyrics_romanize = val == "true" || val == "1";
                    valid_keys += 1;
                }
                "mini_player_mode" => {
                    if matches!(val, "strip" | "square" | "wide") {
                        s.mini_player_mode = val.to_string();
                        valid_keys += 1;
                    }
                }
                "mini_player_pos" => {
                    if let Some((xs, ys)) = val.split_once(',')
                        && let (Ok(x), Ok(y)) = (xs.trim().parse::<i32>(), ys.trim().parse::<i32>())
                    {
                        s.mini_player_pos = Some((x, y));
                        valid_keys += 1;
                    }
                }
                _ => {}
            }
        }
        if non_empty_lines > 0 && valid_keys == 0 {
            return None;
        }
        Some(s)
    }

    #[cfg(test)]
    fn parse(raw: &str) -> Self {
        Self::parse_checked(raw).unwrap_or_default()
    }

    fn serialize(&self) -> String {
        let mut out = format!(
            "shield_enabled={}\napp_volume={}\napp_muted={}\nspotdl_enabled={}\nprivate_session_until={}\ndiscord_rpc_enabled={}\nai_filter_mode={}\nsong_toasts_enabled={}\nlyrics_romanize={}\nmini_player_mode={}\n",
            self.shield_enabled,
            self.app_volume,
            self.app_muted,
            self.spotdl_enabled,
            self.private_session_until,
            self.discord_rpc_enabled,
            self.ai_filter_mode.as_str(),
            self.song_toasts_enabled,
            self.lyrics_romanize,
            self.mini_player_mode,
        );
        if let Some(id) = &self.discord_client_id
            && !id.trim().is_empty()
        {
            out.push_str(&format!("discord_client_id={}\n", id.trim()));
        }
        if let Some((x, y)) = self.mini_player_pos {
            out.push_str(&format!("mini_player_pos={x},{y}\n"));
        }
        if let Some(dir) = &self.download_dir {
            let raw = dir.to_string_lossy();
            if raw.contains(['\n', '\r', '\0', '%']) {
                out.push_str(&format!("download_dir_esc={}\n", encode_dir_value(&raw)));
            } else {
                out.push_str(&format!("download_dir={raw}\n"));
            }
        }
        out
    }
}

pub fn has_data_dir_override() -> bool {
    std::env::var_os("RUSTMYSPOTIFY_DATA_DIR").is_some_and(|v| !v.is_empty())
}

pub fn app_data_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("RUSTMYSPOTIFY_DATA_DIR")
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }

    #[cfg(target_os = "windows")]
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local_app_data).join("RustMySpotify");
    }

    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("rustmyspotify");
    }

    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("rustmyspotify");
    }

    std::env::temp_dir().join("RustMySpotify")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rustmyspotify-state-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrip_geometry() {
        let original = WindowGeometry {
            x: Some(120),
            y: Some(80),
            width: 1440,
            height: 900,
            maximized: true,
        };
        let parsed = WindowGeometry::parse(&original.serialize());
        assert_eq!(parsed, original);
    }

    #[test]
    fn rejects_invalid_geometry_values() {
        let parsed = WindowGeometry::parse("x=-99999\ny=50\nwidth=10\nheight=500\nmaximized=yes");
        assert_eq!(parsed.x, None);
        assert_eq!(parsed.y, Some(50));
        assert_eq!(parsed.width, WindowGeometry::default().width);
        assert_eq!(parsed.height, 500);
        assert!(!parsed.maximized);
    }

    #[test]
    fn roundtrip_and_clamp_app_settings() {
        let original = AppSettings {
            shield_enabled: false,
            app_volume: 65,
            app_muted: true,
            download_dir: Some(PathBuf::from("C:\\Music\\Spotify")),
            spotdl_enabled: false,
            private_session_until: 1_700_000_000,
            discord_rpc_enabled: false,
            discord_client_id: Some("123456789012345678".to_string()),
            ai_filter_mode: AiFilterMode::Hide,
            song_toasts_enabled: false,
            lyrics_romanize: false,
            mini_player_mode: "wide".to_string(),
            mini_player_pos: Some((120, -40)),
        };
        assert_eq!(AppSettings::parse(&original.serialize()), original);

        let clamped = AppSettings::parse(
            "shield_enabled=1\napp_volume=250\napp_muted=false\nredesign_enabled=false\n",
        );
        assert!(clamped.shield_enabled);
        assert_eq!(clamped.app_volume, 100);
        assert!(!clamped.app_muted);
        assert!(clamped.spotdl_enabled);
    }

    #[test]
    fn download_dir_with_newlines_and_equals_cannot_corrupt_config() {
        let original = AppSettings {
            shield_enabled: true,
            app_volume: 42,
            app_muted: false,
            download_dir: Some(PathBuf::from("C:\\Music\\100%=Mix\napp_volume=0\r")),
            spotdl_enabled: true,
            ..AppSettings::default()
        };
        let serialized = original.serialize();
        assert!(!serialized.contains("app_volume=0\n"));
        let parsed = AppSettings::parse(&serialized);
        assert_eq!(parsed, original);
    }

    #[test]
    fn atomic_save_rotates_old_and_quarantines_corrupt_config() {
        let dir = unique_temp_dir("safe");
        let cfg = dir.join("app.cfg");

        let first = AppSettings {
            app_volume: 55,
            ..AppSettings::default()
        };
        first.save(&cfg);
        assert!(cfg.is_file());

        let second = AppSettings {
            app_volume: 75,
            ..AppSettings::default()
        };
        second.save(&cfg);
        assert!(sibling_with_suffix(&cfg, ".old").is_file());

        // Corrupt main file -> quarantined to .corrupt, restored from .old (55)
        fs::write(&cfg, b"\0\xff\xfeGARBAGE").unwrap();
        let loaded = AppSettings::load(&cfg);
        assert_eq!(loaded.app_volume, 55);
        assert!(sibling_with_suffix(&cfg, ".corrupt").is_file());

        // Second corruption -> creates .corrupt-2 without overwriting .corrupt
        fs::remove_file(sibling_with_suffix(&cfg, ".old")).unwrap();
        fs::write(&cfg, b"not_a_config_at_all").unwrap();
        let reset = AppSettings::load(&cfg);
        assert_eq!(reset, AppSettings::default());
        assert!(sibling_with_suffix(&cfg, ".corrupt").is_file());
        assert!(sibling_with_suffix(&cfg, ".corrupt-2").is_file());

        let _ = take_recovery_notices();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovers_from_tmp_when_main_missing() {
        let dir = unique_temp_dir("tmp-recover");
        let cfg = dir.join("window.cfg");
        let geom = WindowGeometry {
            x: Some(40),
            y: Some(60),
            width: 1200,
            height: 800,
            maximized: false,
        };
        fs::write(sibling_with_suffix(&cfg, ".tmp"), geom.serialize()).unwrap();

        let loaded = WindowGeometry::load(&cfg);
        assert_eq!(loaded, geom);
        assert!(cfg.is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_session_expires_after_six_hours() {
        let mut s = AppSettings::default();
        assert!(!s.is_private_session_active(10_000));
        s.start_private_session(10_000);
        assert!(s.is_private_session_active(10_000));
        assert!(s.is_private_session_active(10_000 + PRIVATE_SESSION_SECS - 1));
        assert_eq!(s.private_session_remaining_mins(10_000), 360);
        assert!(!s.is_private_session_active(10_000 + PRIVATE_SESSION_SECS));
        s.stop_private_session();
        assert!(!s.is_private_session_active(10_001));
    }
}
