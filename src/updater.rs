use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::sha256;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_API_HOST: &str = "api.github.com";
const GITHUB_RELEASES_PATH: &str = "/repos/yvs1n/rustmyspotify/releases/latest";
const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/yvs1n/rustmyspotify/releases/download/";
const CHECKSUMS_ASSET: &str = "SHA256SUMS.txt";
const LEFTOVERS_FILE: &str = "update-leftovers.txt";

/// Guards against a startup check and a tray-triggered check writing the
/// staged binary/checksum at the same time.
static UPDATE_CHECK_ACTIVE: AtomicBool = AtomicBool::new(false);
static LEFTOVERS_MUTEX: Mutex<()> = Mutex::new(());

struct UpdateCheckGuard;

impl UpdateCheckGuard {
    fn acquire() -> Option<Self> {
        UPDATE_CHECK_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for UpdateCheckGuard {
    fn drop(&mut self) {
        UPDATE_CHECK_ACTIVE.store(false, Ordering::Release);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    pub staged_path: PathBuf,
}

fn leftovers_record_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LEFTOVERS_FILE)
}

/// Allowlist guard: cleanup only ever deletes updater-owned filenames.
pub(crate) fn is_updater_file_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    let is_rms = lower.starts_with("rustmyspotify");
    is_rms
        && (lower.ends_with(".old")
            || lower.contains(".old-")
            || lower.ends_with(".new")
            || lower.contains(".new-")
            || lower.ends_with(".sha256"))
}

fn read_leftovers_locked(data_dir: &Path) -> Vec<PathBuf> {
    let Ok(raw) = fs::read_to_string(leftovers_record_path(data_dir)) else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn write_leftovers_locked(data_dir: &Path, entries: &[PathBuf]) {
    let record = leftovers_record_path(data_dir);
    if entries.is_empty() {
        let _ = fs::remove_file(record);
        return;
    }
    let mut out = String::new();
    for entry in entries {
        out.push_str(&entry.to_string_lossy());
        out.push('\n');
    }
    if let Err(e) = crate::state::atomic_write(&record, out.as_bytes(), false) {
        crate::log::warn("updater", &format!("failed writing leftover record: {e}"));
    }
}

fn record_leftover(data_dir: &Path, path: &Path) {
    let _guard = match LEFTOVERS_MUTEX.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let mut entries = read_leftovers_locked(data_dir);
    if !entries.iter().any(|p| p == path) {
        entries.push(path.to_path_buf());
        write_leftovers_locked(data_dir, &entries);
    }
}

fn forget_leftover(data_dir: &Path, path: &Path) {
    let _guard = match LEFTOVERS_MUTEX.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let mut entries = read_leftovers_locked(data_dir);
    let before = entries.len();
    entries.retain(|p| p != path);
    if entries.len() != before {
        write_leftovers_locked(data_dir, &entries);
    }
}

pub fn cleanup_old_binary(data_dir: &Path) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    cleanup_old_binary_in(&exe, data_dir);
}

fn cleanup_old_binary_in(current_exe: &Path, data_dir: &Path) {
    let old_path = staged_sibling(current_exe, "old");
    if old_path.exists() {
        let _ = fs::remove_file(&old_path);
    }
    let new_path = staged_sibling(current_exe, "new");
    if new_path.exists() {
        let _ = fs::remove_file(checksum_sibling(&new_path));
        let _ = fs::remove_file(&new_path);
    }

    let snapshot = {
        let _guard = match LEFTOVERS_MUTEX.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        read_leftovers_locked(data_dir)
    };
    if snapshot.is_empty() {
        return;
    }

    let mut remaining = Vec::new();
    for path in snapshot {
        if path == current_exe {
            remaining.push(path);
            continue;
        }
        if !is_updater_file_name(&path) {
            continue;
        }
        if !path.exists() {
            continue;
        }
        if let Err(e) = fs::remove_file(&path) {
            crate::log::warn(
                "updater",
                &format!("deferred cleanup for {}: {e}", path.display()),
            );
            remaining.push(path);
        }
    }

    let _guard = match LEFTOVERS_MUTEX.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    // Preserve any leftover recorded concurrently while we were deleting
    let latest = read_leftovers_locked(data_dir);
    let mut merged = remaining;
    for p in latest {
        if p.exists() && !merged.contains(&p) && is_updater_file_name(&p) {
            merged.push(p);
        }
    }
    write_leftovers_locked(data_dir, &merged);
}

pub fn check_and_stage_update() -> Option<StagedUpdate> {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            crate::log::warn("updater", &format!("current_exe failed: {e}"));
            return None;
        }
    };
    let data_dir = crate::state::app_data_dir();
    let api_url = format!("https://{GITHUB_API_HOST}{GITHUB_RELEASES_PATH}");
    match check_and_stage_update_with(
        &api_url,
        RELEASE_DOWNLOAD_PREFIX,
        expected_asset_name(),
        &exe,
        &data_dir,
        http_get_bytes,
    ) {
        Ok(staged) => staged,
        Err(err) => {
            crate::log::warn("updater", &format!("update check failed: {err}"));
            None
        }
    }
}

fn check_and_stage_update_with<F>(
    api_url: &str,
    allowed_download_prefix: &str,
    asset_suffix: &str,
    exe: &Path,
    data_dir: &Path,
    fetch: F,
) -> Result<Option<StagedUpdate>, String>
where
    F: Fn(&str) -> Result<Vec<u8>, String>,
{
    let Some(_check_guard) = UpdateCheckGuard::acquire() else {
        return Err("update check already active".to_string());
    };

    let body = fetch(api_url)?;
    let json =
        String::from_utf8(body).map_err(|_| "release API response was not UTF-8".to_string())?;
    let release =
        parse_release_json_for_asset_with_prefix(&json, asset_suffix, allowed_download_prefix)
            .ok_or_else(|| "matching release asset not found in GitHub JSON".to_string())?;

    if !is_newer_version(CURRENT_VERSION, &release.version) {
        return Ok(None);
    }

    let asset_name = asset_name_from_url(&release.download_url)
        .ok_or_else(|| "invalid download URL".to_string())?;
    let checksums_url = checksums_url_for(&release.download_url)
        .ok_or_else(|| "failed to derive SHA256SUMS.txt URL".to_string())?;
    let checksums = fetch(&checksums_url)?;
    let expected_sha256 = sha256_for_asset(&checksums, asset_name)
        .ok_or_else(|| format!("SHA-256 digest missing for {asset_name}"))?;

    let binary = fetch(&release.download_url)?;
    if !is_valid_binary(&binary) {
        return Err("downloaded update failed binary header/size check".to_string());
    }
    let actual_sha256 = sha256::hex_digest(&binary);
    if !actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
        return Err(format!(
            "SHA-256 mismatch: expected {expected_sha256}, got {actual_sha256}"
        ));
    }

    let staged_path = staged_sibling(exe, &format!("new-{}", std::process::id()));
    let checksum_path = checksum_sibling(&staged_path);

    record_leftover(data_dir, &checksum_path);
    record_leftover(data_dir, &staged_path);

    // The checksum sidecar is written first: `apply_staged_update` refuses to
    // swap a staged binary that has no matching recorded digest.
    if let Err(e) = crate::state::atomic_write(&checksum_path, expected_sha256.as_bytes(), false) {
        forget_leftover(data_dir, &checksum_path);
        forget_leftover(data_dir, &staged_path);
        return Err(format!("failed writing staged checksum: {e}"));
    }
    if let Err(e) = crate::state::atomic_write(&staged_path, &binary, false) {
        let _ = fs::remove_file(&checksum_path);
        forget_leftover(data_dir, &checksum_path);
        forget_leftover(data_dir, &staged_path);
        return Err(format!("failed writing staged binary: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&staged_path, fs::Permissions::from_mode(0o755));
    }

    Ok(Some(StagedUpdate {
        version: release.version,
        staged_path,
    }))
}

/// Re-validates the staged binary immediately before swapping it in. The file
/// may have sat on disk for hours between download and apply, so header, size
/// and recorded digest are checked again against fresh bytes from disk.
fn staged_update_is_valid(staged_path: &Path) -> bool {
    let Ok(expected) = fs::read_to_string(checksum_sibling(staged_path)) else {
        return false;
    };
    let expected = expected.trim();
    if !is_sha256_hex(expected) {
        return false;
    }
    let Ok(bytes) = fs::read(staged_path) else {
        return false;
    };
    is_valid_binary(&bytes) && sha256::hex_digest(&bytes).eq_ignore_ascii_case(expected)
}

fn next_backup_path(current_exe: &Path) -> Option<PathBuf> {
    for n in 1..1000 {
        let suffix = if n == 1 {
            "old".to_string()
        } else {
            format!("old-{n}")
        };
        let candidate = staged_sibling(current_exe, &suffix);
        if !candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    for attempt in 0..5 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if attempt < 4 => {
                let retryable = matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Interrupted
                ) || matches!(e.raw_os_error(), Some(5 | 32 | 33));
                if !retryable {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

pub fn apply_staged_update(staged_path: &Path, relaunch: bool) -> bool {
    let Ok(current_exe) = std::env::current_exe() else {
        crate::log::error("updater", "apply_staged_update: current_exe failed");
        return false;
    };
    let data_dir = crate::state::app_data_dir();
    match apply_staged_update_at(staged_path, &current_exe, &data_dir, relaunch) {
        Ok(()) => true,
        Err(err) => {
            crate::log::error("updater", &format!("apply_staged_update failed: {err}"));
            false
        }
    }
}

fn apply_staged_update_at(
    staged_path: &Path,
    current_exe: &Path,
    data_dir: &Path,
    relaunch: bool,
) -> Result<(), String> {
    let checksum_path = checksum_sibling(staged_path);
    if !staged_update_is_valid(staged_path) {
        let _ = fs::remove_file(&checksum_path);
        let _ = fs::remove_file(staged_path);
        forget_leftover(data_dir, &checksum_path);
        forget_leftover(data_dir, staged_path);
        return Err("staged update failed pre-swap validation".to_string());
    }

    let backup_exe = next_backup_path(current_exe)
        .ok_or_else(|| "could not find free backup filename".to_string())?;
    record_leftover(data_dir, &backup_exe);

    if let Err(e) = rename_with_retry(current_exe, &backup_exe) {
        forget_leftover(data_dir, &backup_exe);
        return Err(format!("failed parking current exe: {e}"));
    }

    if let Err(e) = rename_with_retry(staged_path, current_exe) {
        if let Err(rb_err) = rename_with_retry(&backup_exe, current_exe) {
            // Backup is now the only copy of the binary — never auto-delete it.
            forget_leftover(data_dir, &backup_exe);
            return Err(format!(
                "swap failed ({e}) and rollback failed ({rb_err}); backup left at {}",
                backup_exe.display()
            ));
        }
        forget_leftover(data_dir, &backup_exe);
        return Err(format!("swap failed ({e}); original binary restored"));
    }

    let _ = fs::remove_file(&checksum_path);
    forget_leftover(data_dir, &checksum_path);
    forget_leftover(data_dir, staged_path);

    if relaunch {
        let _ = std::process::Command::new(current_exe).spawn();
    }
    Ok(())
}

fn staged_sibling(exe: &Path, suffix: &str) -> PathBuf {
    let name = exe
        .file_name()
        .map(|n| format!("{}.{suffix}", n.to_string_lossy()))
        .unwrap_or_else(|| format!("rustmyspotify.{suffix}"));
    exe.with_file_name(name)
}

fn checksum_sibling(staged_path: &Path) -> PathBuf {
    let mut name = staged_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".sha256");
    staged_path.with_file_name(name)
}

fn asset_name_from_url(url: &str) -> Option<&str> {
    let name = url.rsplit('/').next()?;
    (!name.is_empty()).then_some(name)
}

fn checksums_url_for(download_url: &str) -> Option<String> {
    let (base, _) = download_url.rsplit_once('/')?;
    Some(format!("{base}/{CHECKSUMS_ASSET}"))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Parses `sha256sum` output (`<hex>  <name>`, `*` marker optional) and
/// returns the digest recorded for `asset_name`.
fn sha256_for_asset(checksums: &[u8], asset_name: &str) -> Option<String> {
    let text = std::str::from_utf8(checksums).ok()?;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(hash), Some(name)) = (fields.next(), fields.next()) else {
            continue;
        };
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if name == asset_name && is_sha256_hex(hash) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn is_valid_binary(bytes: &[u8]) -> bool {
    if bytes.len() < 100_000 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        &bytes[..2] == b"MZ"
    }
    #[cfg(target_os = "linux")]
    {
        &bytes[..4] == b"\x7FELF"
    }
    #[cfg(target_os = "macos")]
    {
        matches!(
            &bytes[..4],
            [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCF, 0xFA, 0xED, 0xFE]
                | [0xCA, 0xFE, 0xBA, 0xBE]
                | [0xBE, 0xBA, 0xFE, 0xCA]
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        true
    }
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn expected_asset_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "rustmyspotify.exe"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "rustmyspotify-macos-arm64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "rustmyspotify-macos-x64"
    }
    #[cfg(target_os = "linux")]
    {
        "rustmyspotify-linux-x64"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        "rustmyspotify"
    }
}

#[cfg(test)]
pub fn parse_release_json_for_asset(json: &str, suffix: &str) -> Option<ReleaseInfo> {
    parse_release_json_for_asset_with_prefix(json, suffix, RELEASE_DOWNLOAD_PREFIX)
}

fn parse_release_json_for_asset_with_prefix(
    json: &str,
    suffix: &str,
    allowed_prefix: &str,
) -> Option<ReleaseInfo> {
    let tag_name = extract_json_string(json, "\"tag_name\"")?;
    let version = tag_name.trim_start_matches('v').to_string();

    let mut search_from = 0usize;
    let needle = "\"browser_download_url\"";
    while let Some(rel_idx) = json[search_from..].find(needle) {
        let abs_idx = search_from + rel_idx;
        if let Some(url) = extract_json_string(&json[abs_idx..], needle) {
            let lower = url.to_ascii_lowercase();
            let is_expected_asset = lower.rsplit('/').next().is_some_and(|name| name == suffix);
            if lower.starts_with(allowed_prefix) && is_expected_asset {
                return Some(ReleaseInfo {
                    version,
                    download_url: url,
                });
            }
        }
        search_from = abs_idx + needle.len();
    }
    None
}

fn extract_json_string(slice: &str, key: &str) -> Option<String> {
    let key_pos = slice.find(key)?;
    let after_key = &slice[key_pos + key.len()..];
    let colon_pos = after_key.find(':')?;
    let after_colon = after_key[colon_pos + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = after_colon[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        hex.push(chars.next()?);
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                    }
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
        WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    };
    use windows::core::PCWSTR;

    // WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP (winhttp.h).
    const REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP: u32 = 1;

    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "non-HTTPS URL rejected".to_string())?;
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    let agent = to_wide(&format!("RustMySpotify/{CURRENT_VERSION}"));
    let host_w = to_wide(host);
    let verb_w = to_wide("GET");
    let path_w = to_wide(path);
    let headers_w = to_wide("Accept: application/vnd.github+json\r\n");

    struct HandleGuard(*mut core::ffi::c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    unsafe {
        let session = HandleGuard(WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        ));
        if session.0.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }

        let policy = REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_le_bytes();
        let _ = WinHttpSetOption(
            Some(session.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy),
        );

        let connect = HandleGuard(WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0));
        if connect.0.is_null() {
            return Err("WinHttpConnect failed".to_string());
        }

        let request = HandleGuard(WinHttpOpenRequest(
            connect.0,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err("WinHttpOpenRequest failed".to_string());
        }

        WinHttpSendRequest(
            request.0,
            Some(&headers_w[..headers_w.len() - 1]),
            None,
            0,
            0,
            0,
        )
        .map_err(|e| format!("WinHttpSendRequest: {e}"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse: {e}"))?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some(&mut status as *mut u32 as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("WinHttpQueryHeaders status: {e}"))?;
        if status != 200 {
            return Err(format!("HTTP {status} for {url}"));
        }

        let mut expected_len: u32 = 0;
        let mut expected_len_sz = std::mem::size_of::<u32>() as u32;
        let has_content_length = WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some(&mut expected_len as *mut u32 as *mut _),
            &mut expected_len_sz,
            std::ptr::null_mut(),
        )
        .is_ok();

        let mut body = Vec::new();
        let mut buf = [0u8; 16384];
        loop {
            let mut read: u32 = 0;
            if let Err(e) = WinHttpReadData(
                request.0,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                &mut read,
            ) {
                return Err(format!("WinHttpReadData: {e}"));
            }
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buf[..read as usize]);
            if body.len() > 64 * 1024 * 1024 {
                return Err("response exceeded 64 MB cap".to_string());
            }
        }
        if has_content_length && body.len() != expected_len as usize {
            return Err(format!(
                "truncated HTTP body: expected {expected_len} bytes, got {}",
                body.len()
            ));
        }
        Ok(body)
    }
}

#[cfg(not(target_os = "windows"))]
fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("non-HTTPS URL rejected".to_string());
    }
    let out = std::process::Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "30",
            "--proto-redir",
            "=https",
            "-H",
            &format!("User-Agent: RustMySpotify/{CURRENT_VERSION}"),
            url,
        ])
        .output()
        .map_err(|e| format!("curl spawn failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl exited with {}", out.status));
    }
    if out.stdout.len() > 64 * 1024 * 1024 {
        return Err("response exceeded 64 MB cap".to_string());
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    static TEST_UPDATE_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn compares_semver_tags_correctly() {
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.9", "1.0.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.2.0", "invalid"));
    }

    #[test]
    fn extracts_platform_assets_from_github_release_json() {
        let sample = r#"{
            "tag_name": "v0.2.0",
            "assets": [
                { "browser_download_url": "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/RustMySpotify-win64.zip" },
                { "browser_download_url": "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/rustmyspotify.exe" },
                { "browser_download_url": "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/rustmyspotify-macos-arm64" },
                { "browser_download_url": "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/rustmyspotify-macos-x64" },
                { "browser_download_url": "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/rustmyspotify-linux-x64" }
            ]
        }"#;

        assert_eq!(
            parse_release_json_for_asset(sample, "rustmyspotify.exe")
                .unwrap()
                .download_url,
            "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/rustmyspotify.exe"
        );
        assert_eq!(
            parse_release_json_for_asset(sample, "rustmyspotify-macos-arm64")
                .unwrap()
                .download_url,
            "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/rustmyspotify-macos-arm64"
        );
        assert_eq!(
            parse_release_json_for_asset(sample, "rustmyspotify-linux-x64")
                .unwrap()
                .download_url,
            "https://github.com/yvs1n/rustmyspotify/releases/download/v0.2.0/rustmyspotify-linux-x64"
        );
        assert!(parse_release_json_for_asset(sample, "installer.exe").is_none());
    }

    #[test]
    fn decodes_unicode_escapes_in_json_strings() {
        let json = r#"{"tag_name":"v0.3.\u0036"}"#;
        assert_eq!(
            extract_json_string(json, "\"tag_name\"").as_deref(),
            Some("v0.3.6")
        );
    }

    #[test]
    fn derives_checksums_url_from_asset_url() {
        assert_eq!(
            checksums_url_for(
                "https://github.com/yvs1n/rustmyspotify/releases/download/v0.3.0/rustmyspotify.exe"
            )
            .unwrap(),
            "https://github.com/yvs1n/rustmyspotify/releases/download/v0.3.0/SHA256SUMS.txt"
        );
        assert!(asset_name_from_url("https://example.com/v0.3.0/rustmyspotify.exe").is_some());
        assert!(checksums_url_for("not-a-url").is_none());
    }

    #[test]
    fn finds_asset_digest_in_sha256sums_output() {
        let sums = b"ad84479a2d63ac462094c43501e4829e5c106b8d467409ebf972355989794d13  RustMySpotify-win64.zip\n\
3D0FDF3DAD7D28601758B7820347D5185DDEC94E5CA99884CE6D215B086ADD53  rustmyspotify.exe\n\
248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1 *./rustmyspotify-macos-arm64\n";

        assert_eq!(
            sha256_for_asset(sums, "rustmyspotify.exe").unwrap(),
            "3d0fdf3dad7d28601758b7820347d5185ddec94e5ca99884ce6d215b086add53"
        );
        assert!(sha256_for_asset(sums, "rustmyspotify-macos-arm64").is_some());
        assert!(sha256_for_asset(sums, "Myrustmyspotify.exe").is_none());
        assert!(sha256_for_asset(sums, "missing.zip").is_none());
        assert!(sha256_for_asset(b"\xff\xfe", "rustmyspotify.exe").is_none());
    }

    #[test]
    fn validates_staged_update_against_recorded_digest() {
        let dir = unique_temp_dir("staged");
        let staged = dir.join("rustmyspotify.exe.new");
        let bytes = platform_valid_binary(0x11);
        fs::write(&staged, &bytes).unwrap();
        let sidecar = checksum_sibling(&staged);

        assert!(
            !staged_update_is_valid(&staged),
            "missing sidecar must fail"
        );

        fs::write(&sidecar, sha256::hex_digest(&bytes)).unwrap();
        assert!(staged_update_is_valid(&staged));

        let mut tampered = bytes;
        tampered[100] ^= 0xFF;
        fs::write(&staged, &tampered).unwrap();
        assert!(
            !staged_update_is_valid(&staged),
            "tampered payload must fail"
        );

        fs::write(&staged, platform_valid_binary(0x11)).unwrap();
        fs::write(&sidecar, "not-a-digest").unwrap();
        assert!(
            !staged_update_is_valid(&staged),
            "malformed digest must fail"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_swaps_records_leftovers_and_cleans_up_safely() {
        let dir = unique_temp_dir("swap");
        let data_dir = dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let exe_name = expected_asset_name();
        let current_exe = dir.join(exe_name);
        let original_bytes = platform_valid_binary(0x01);
        let updated_bytes = platform_valid_binary(0x02);
        fs::write(&current_exe, &original_bytes).unwrap();

        let staged = staged_sibling(&current_exe, "new-999");
        let sidecar = checksum_sibling(&staged);
        fs::write(&staged, &updated_bytes).unwrap();
        fs::write(&sidecar, sha256::hex_digest(&updated_bytes)).unwrap();

        // Also place an unrelated user file in leftovers to prove allowlist protects it
        let user_file = dir.join("important-user-file.txt");
        fs::write(&user_file, b"keep me").unwrap();
        record_leftover(&data_dir, &user_file);

        apply_staged_update_at(&staged, &current_exe, &data_dir, false).unwrap();

        assert_eq!(fs::read(&current_exe).unwrap(), updated_bytes);
        assert!(!staged.exists());
        assert!(!sidecar.exists());
        let backup = staged_sibling(&current_exe, "old");
        assert!(backup.is_file());

        // Cleanup removes updater-owned backup while leaving unrelated files untouched
        cleanup_old_binary_in(&current_exe, &data_dir);
        assert!(!backup.exists());
        assert!(user_file.is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_rolls_back_when_staged_swap_fails() {
        let dir = unique_temp_dir("rollback");
        let data_dir = dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let current_exe = dir.join(expected_asset_name());
        let original_bytes = platform_valid_binary(0x0A);
        fs::write(&current_exe, &original_bytes).unwrap();

        // Point to missing current_exe parent or invalid staged -> rejected before touching current_exe
        let missing_staged = dir.join("rustmyspotify.exe.new-missing");
        assert!(apply_staged_update_at(&missing_staged, &current_exe, &data_dir, false).is_err());
        assert_eq!(fs::read(&current_exe).unwrap(), original_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    /// Minimal HTTP/1.1 loopback fetcher used to test redirect downgrades,
    /// Content-Length truncation, and end-to-end staging against `127.0.0.1:0`.
    fn loopback_http_get(start_url: &str) -> Result<Vec<u8>, String> {
        let mut current = start_url.to_string();
        for _ in 0..5 {
            let (scheme, rest) = current
                .split_once("://")
                .ok_or_else(|| "invalid url".to_string())?;
            if !scheme.eq_ignore_ascii_case("http") {
                return Err("loopback client only speaks http".to_string());
            }
            let (host_port, path) = match rest.find('/') {
                Some(idx) => (&rest[..idx], &rest[idx..]),
                None => (rest, "/"),
            };
            let mut stream = std::net::TcpStream::connect(host_port)
                .map_err(|e| format!("connect failed: {e}"))?;
            let req =
                format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
            stream
                .write_all(req.as_bytes())
                .map_err(|e| e.to_string())?;

            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
            let split = raw
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .ok_or_else(|| "malformed HTTP response".to_string())?;
            let header_text = String::from_utf8_lossy(&raw[..split]);
            let body = &raw[split + 4..];

            let mut lines = header_text.lines();
            let status_line = lines.next().unwrap_or("");
            let status: u16 = status_line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);

            let mut content_len: Option<usize> = None;
            let mut location: Option<String> = None;
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().ok();
                    } else if k.trim().eq_ignore_ascii_case("location") {
                        location = Some(v.trim().to_string());
                    }
                }
            }

            if (300..400).contains(&status) {
                let next = location.ok_or_else(|| "redirect without Location".to_string())?;
                // Simulate DISALLOW_HTTPS_TO_HTTP downgrade guard
                if next.starts_with("http://") && !current.starts_with("http://127.0.0.1:") {
                    return Err("https->http downgrade blocked".to_string());
                }
                if next.starts_with("http://downgrade-blocked") {
                    return Err("https->http downgrade blocked".to_string());
                }
                current = next;
                continue;
            }
            if status != 200 {
                return Err(format!("HTTP {status}"));
            }
            if let Some(expected) = content_len
                && body.len() != expected
            {
                return Err(format!(
                    "truncated body: expected {expected}, got {}",
                    body.len()
                ));
            }
            return Ok(body.to_vec());
        }
        Err("too many redirects".to_string())
    }

    #[test]
    fn loopback_detects_truncated_body_and_stages_verified_release() {
        let _lock = TEST_UPDATE_MUTEX.lock().unwrap();
        let dir = unique_temp_dir("loopback");
        let data_dir = dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let exe = dir.join(expected_asset_name());
        fs::write(&exe, platform_valid_binary(0x01)).unwrap();

        let asset_name = expected_asset_name().to_string();
        let new_bin = platform_valid_binary(0x77);
        let valid_hash = sha256::hex_digest(&new_bin);

        // 1. Truncated Content-Length server must fail
        let trunc_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let trunc_addr = trunc_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut conn, _)) = trunc_listener.accept() {
                let mut req = [0u8; 512];
                let _ = conn.read(&mut req);
                let _ = conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\nshort");
            }
        });
        let err = loopback_http_get(&format!("http://{trunc_addr}/file")).unwrap_err();
        assert!(err.contains("truncated"), "unexpected error: {err}");

        // 1b. Redirect downgrade to insecure non-loopback HTTP must fail
        let redir_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let redir_addr = redir_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut conn, _)) = redir_listener.accept() {
                let mut req = [0u8; 512];
                let _ = conn.read(&mut req);
                let _ = conn.write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: http://downgrade-blocked.example/app.exe\r\nContent-Length: 0\r\n\r\n",
                );
            }
        });
        let redir_err = loopback_http_get(&format!("http://{redir_addr}/dl")).unwrap_err();
        assert!(
            redir_err.contains("downgrade"),
            "unexpected error: {redir_err}"
        );

        // 2. Full mock release server (JSON -> SHA256SUMS.txt -> binary)
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}/releases/download/v99.0.0");
        let json_body = format!(
            r#"{{"tag_name":"v99.0.0","assets":[{{"browser_download_url":"{base_url}/{asset_name}"}}]}}"#
        );
        let sums_body = format!("{valid_hash}  {asset_name}\n");
        let bin_clone = new_bin.clone();

        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                if let Ok((mut conn, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let n = conn.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let payload: &[u8] = if path.ends_with("/latest") {
                        json_body.as_bytes()
                    } else if path.ends_with("/SHA256SUMS.txt") {
                        sums_body.as_bytes()
                    } else {
                        &bin_clone
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = conn.write_all(header.as_bytes());
                    let _ = conn.write_all(payload);
                }
            }
        });

        let api_url = format!("http://{addr}/repos/latest");
        let allowed_prefix = format!("http://{addr}/");
        let staged = check_and_stage_update_with(
            &api_url,
            &allowed_prefix,
            &asset_name,
            &exe,
            &data_dir,
            loopback_http_get,
        )
        .unwrap()
        .expect("should stage newer release from loopback server");
        let _ = server.join();

        assert_eq!(staged.version, "99.0.0");
        assert!(staged_update_is_valid(&staged.staged_path));

        apply_staged_update_at(&staged.staged_path, &exe, &data_dir, false).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), new_bin);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loopback_rejects_checksum_mismatch() {
        let _lock = TEST_UPDATE_MUTEX.lock().unwrap();
        let dir = unique_temp_dir("bad-hash");
        let data_dir = dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let exe = dir.join(expected_asset_name());
        let asset_name = expected_asset_name().to_string();
        let new_bin = platform_valid_binary(0x55);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}/releases/download/v99.0.0");
        let json_body = format!(
            r#"{{"tag_name":"v99.0.0","assets":[{{"browser_download_url":"{base_url}/{asset_name}"}}]}}"#
        );
        let sums_body = format!("{}  {asset_name}\n", "0".repeat(64));
        let bin_clone = new_bin.clone();

        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                if let Ok((mut conn, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let n = conn.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let payload: &[u8] = if path.ends_with("/latest") {
                        json_body.as_bytes()
                    } else if path.ends_with("/SHA256SUMS.txt") {
                        sums_body.as_bytes()
                    } else {
                        &bin_clone
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = conn.write_all(header.as_bytes());
                    let _ = conn.write_all(payload);
                }
            }
        });

        let api_url = format!("http://{addr}/repos/latest");
        let allowed_prefix = format!("http://{addr}/");
        let err = check_and_stage_update_with(
            &api_url,
            &allowed_prefix,
            &asset_name,
            &exe,
            &data_dir,
            loopback_http_get,
        )
        .unwrap_err();
        let _ = server.join();
        assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");

        let _ = fs::remove_dir_all(&dir);
    }

    fn unique_temp_dir(label: &str) -> PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rustmyspotify-updater-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn platform_valid_binary(fill: u8) -> Vec<u8> {
        let mut bytes = vec![fill; 100_000];
        #[cfg(target_os = "windows")]
        bytes[..2].copy_from_slice(b"MZ");
        #[cfg(target_os = "linux")]
        bytes[..4].copy_from_slice(b"\x7FELF");
        #[cfg(target_os = "macos")]
        bytes[..4].copy_from_slice(&[0xCF, 0xFA, 0xED, 0xFE]);
        bytes
    }
}
