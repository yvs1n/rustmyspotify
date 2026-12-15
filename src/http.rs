#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub etag: Option<String>,
    pub body: Vec<u8>,
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(target_os = "windows")]
pub fn https_get(url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CUSTOM, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    };
    use windows::core::PCWSTR;

    const REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP: u32 = 1;
    const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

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

    let agent = to_wide(&format!("RustMySpotify/{}", env!("CARGO_PKG_VERSION")));
    let host_w = to_wide(host);
    let verb_w = to_wide("GET");
    let path_w = to_wide(path);
    let mut header_block = String::new();
    for (k, v) in headers {
        if !k.contains(['\r', '\n']) && !v.contains(['\r', '\n']) {
            header_block.push_str(k);
            header_block.push_str(": ");
            header_block.push_str(v);
            header_block.push_str("\r\n");
        }
    }
    let headers_w = (!header_block.is_empty()).then(|| to_wide(&header_block));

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
        let _ = WinHttpSetTimeouts(session.0, 5000, 8000, 8000, 15000);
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

        let header_slice = headers_w.as_ref().map(|h| &h[..h.len() - 1]);
        WinHttpSendRequest(request.0, header_slice, None, 0, 0, 0)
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

        let etag = query_header_str(request.0, WINHTTP_QUERY_CUSTOM, Some("ETag"));

        if status == 304 || status == 404 || status == 401 {
            return Ok(HttpResponse {
                status: status as u16,
                etag,
                body: Vec::new(),
            });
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
            if body.len() > MAX_BODY_BYTES {
                return Err("response exceeded 16 MB cap".to_string());
            }
        }
        if has_content_length && body.len() != expected_len as usize {
            return Err("truncated HTTP response body".to_string());
        }
        Ok(HttpResponse {
            status: status as u16,
            etag,
            body,
        })
    }
}

#[cfg(target_os = "windows")]
unsafe fn query_header_str(
    request: *mut core::ffi::c_void,
    query: u32,
    name: Option<&str>,
) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Networking::WinHttp::WinHttpQueryHeaders;
    use windows::core::PCWSTR;

    let name_w = name.map(|n| {
        OsStr::new(n)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<u16>>()
    });
    let pcw = name_w
        .as_ref()
        .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
    let mut byte_len: u32 = 0;
    let _ = unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            pcw,
            None,
            &mut byte_len,
            std::ptr::null_mut(),
        )
    };
    if byte_len == 0 || byte_len > 8192 {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            pcw,
            Some(buf.as_mut_ptr() as *mut _),
            &mut byte_len,
            std::ptr::null_mut(),
        )
        .ok()?;
    }
    let char_len = (byte_len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..char_len]);
    let trimmed = s.trim_end_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(not(target_os = "windows"))]
pub fn https_get(url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, String> {
    if !url.starts_with("https://") {
        return Err("non-HTTPS URL rejected".to_string());
    }
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "-sSL",
        "--max-time",
        "15",
        "--proto-redir",
        "=https",
        "-w",
        "\n__RMS_STATUS__:%{http_code}",
        "-H",
        &format!("User-Agent: RustMySpotify/{}", env!("CARGO_PKG_VERSION")),
    ]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    cmd.arg(url);
    let out = cmd.output().map_err(|e| format!("curl failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl exited with {}", out.status));
    }
    let marker = b"\n__RMS_STATUS__:";
    let pos = out
        .stdout
        .windows(marker.len())
        .rposition(|w| w == marker)
        .ok_or_else(|| "missing status marker".to_string())?;
    let body = out.stdout[..pos].to_vec();
    let status_str = String::from_utf8_lossy(&out.stdout[pos + marker.len()..]);
    let status = status_str.trim().parse::<u16>().unwrap_or(0);
    if body.len() > 16 * 1024 * 1024 {
        return Err("response exceeded 16 MB cap".to_string());
    }
    Ok(HttpResponse {
        status,
        etag: None,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encodes_query_parameters() {
        assert_eq!(
            url_encode("Hello World & More!"),
            "Hello%20World%20%26%20More%21"
        );
        assert_eq!(url_encode("abc-123_~."), "abc-123_~.");
    }
}
