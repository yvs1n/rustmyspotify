use crate::shortcuts;

pub const SPOTIFY_URL: &str = "https://open.spotify.com";

pub const JS_PLAY_PAUSE: &str =
    "document.querySelector('[data-testid=\"control-button-playpause\"]')?.click();";
pub const JS_NEXT_TRACK: &str =
    "document.querySelector('[data-testid=\"control-button-skip-forward\"]')?.click();";
pub const JS_PREV_TRACK: &str =
    "document.querySelector('[data-testid=\"control-button-skip-back\"]')?.click();";

/// Standalone 38px custom top bar HTML for the bounded Windows & Linux child WebView.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub const TITLEBAR_HTML: &str = include_str!("assets/titlebar.html");

const SPOTIFY_CLEAN_CSS: &str = include_str!("assets/spotify_clean.css");
const SPOTIFY_BRIDGE_JS: &str = include_str!("assets/spotify_bridge.js");
const SPOTIFY_TIER2_JS: &str = include_str!("assets/spotify_tier2.js");

fn quote_js_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '<' => out.push_str("\\u003C"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Composes the page initialization script by injecting Rust-owned constants
/// (sanitized stylesheet + shortcut table rendered from `crate::shortcuts`) into the small DOM bridge.
pub fn build_init_script() -> String {
    let css_lit = quote_js_string(SPOTIFY_CLEAN_CSS);
    let shortcuts_lit = quote_js_string(&shortcuts::render_help_grid_html());
    format!(
        "window.__RMS_CLEAN_CSS = {css_lit};\nwindow.__RMS_SHORTCUTS_HTML = {shortcuts_lit};\n{SPOTIFY_BRIDGE_JS}\n{SPOTIFY_TIER2_JS}"
    )
}

pub fn build_cosmetic_css_script(css: &str) -> String {
    let escaped = css
        .replace('\\', "\\\\")
        .replace('`', "\\`")
        .replace("${", "\\${");
    format!(
        r#"(() => {{
            const id = 'rustmyspotify-cosmetic-css';
            let el = document.getElementById(id);
            const css = `{escaped}`;
            if (!css) {{
                if (el) el.remove();
                return;
            }}
            if (!el) {{
                el = document.createElement('style');
                el.id = id;
                (document.head || document.documentElement).appendChild(el);
            }}
            el.textContent = css;
        }})();"#
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_sync_state_script(
    shield: bool,
    blocked: u64,
    volume: u8,
    muted: bool,
    maximized: bool,
    update_version: Option<&str>,
    spotdl_enabled: bool,
    spotdl_available: bool,
    account_tier: &str,
) -> String {
    let upd = update_version.unwrap_or("");
    let upd_escaped = upd.replace('\\', "\\\\").replace('"', "\\\"");
    let tier_escaped = account_tier.replace('\\', "\\\\").replace('"', "\\\"");
    let native_mixer = cfg!(target_os = "windows");
    let platform_os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    let app_version = env!("CARGO_PKG_VERSION");
    format!(
        "window.__rmsSync?.({{shield:{shield},blocked:{blocked},volume:{volume},muted:{muted},maximized:{maximized},updateVersion:\"{upd_escaped}\",nativeMixer:{native_mixer},spotdlEnabled:{spotdl_enabled},spotdlAvailable:{spotdl_available},accountTier:\"{tier_escaped}\",platformOs:\"{platform_os}\",appVersion:\"{app_version}\"}});"
    )
}

pub fn build_toast_script(message: &str) -> String {
    let escaped = message.replace('\\', "\\\\").replace('"', "\\\"");
    format!("window.__rmsSync?.({{toast:\"{escaped}\"}});")
}

#[allow(clippy::too_many_arguments)]
pub fn build_tier2_sync_script(
    private_session: bool,
    private_mins: i64,
    discord_enabled: bool,
    discord_has_id: bool,
    discord_connected: bool,
    toasts_enabled: bool,
    romanize_enabled: bool,
    mini_active: bool,
    mini_mode: &str,
    hotkeys_json: &str,
    filter_json: &str,
) -> String {
    format!(
        "window.__rmsTier2Sync?.({{privateSession:{private_session},privateMins:{private_mins},discordEnabled:{discord_enabled},discordHasId:{discord_has_id},discordConnected:{discord_connected},toastsEnabled:{toasts_enabled},romanizeEnabled:{romanize_enabled},miniActive:{mini_active},miniMode:{},hotkeys:{hotkeys_json},filters:{filter_json}}});",
        crate::discord_rpc::json_escape(mini_mode),
    )
}

pub fn build_lyrics_push_script(
    payload_json: Option<&str>,
    track_key: &str,
    loading: bool,
) -> String {
    let key_esc = crate::discord_rpc::json_escape(track_key);
    let data = payload_json.unwrap_or("null");
    format!("window.__rmsLyricsData?.({{trackKey:{key_esc},loading:{loading},payload:{data}}});")
}

pub fn build_stats_push_script(stats_json: &str) -> String {
    format!("window.__rmsStatsData?.({stats_json});")
}

pub fn build_action_trigger_script(action_id: &str) -> String {
    format!(
        "window.__rmsRunAction?.({});",
        crate::discord_rpc::json_escape(action_id)
    )
}

pub fn build_seek_permille_script(permille: u16) -> String {
    format!(
        "(() => {{ const inp = document.querySelector('[data-testid=\"playback-progressbar\"] input[type=\"range\"], [data-testid=\"progress-bar\"] input[type=\"range\"]'); if (!inp) return; const max = Number(inp.max) || 0; if (max <= 0) return; const v = Math.round((max * {permille}) / 1000); inp.value = String(v); inp.dispatchEvent(new Event('input', {{ bubbles: true }})); inp.dispatchEvent(new Event('change', {{ bubbles: true }})); }})();"
    )
}

pub const OFFLINE_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Spotify</title>
<style>
  * { box-sizing: border-box; user-select: none; }
  html, body {
    margin: 0; padding: 0; width: 100%; height: 100%;
    background: #121212; color: #f4f4f6;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    display: flex; align-items: center; justify-content: center; text-align: center;
  }
  .box { max-width: 360px; padding: 32px; border-radius: 16px; background: #1c1c1e; border: 1px solid #2c2c2e; }
  h1 { margin: 0 0 8px; font-size: 20px; font-weight: 700; }
  p { margin: 0 0 24px; font-size: 14px; color: #a0a0a6; line-height: 1.5; }
  button {
    border: 0; padding: 11px 28px; border-radius: 999px;
    background: #1ed760; color: #121212; font-weight: 700; font-size: 14px; cursor: pointer;
  }
  button:hover { background: #2ce06e; }
</style>
</head>
<body>
  <div class="box">
    <h1>Spotify couldn't connect</h1>
    <p>Check your internet connection or firewall settings and try again.</p>
    <button onclick="window.ipc && window.ipc.postMessage('retry')">Retry</button>
  </div>
</body>
</html>"#;

fn extract_scheme_and_host(url: &str) -> Option<(&str, &str)> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    let authority = rest.split(&['/', '?', '#'][..]).next()?;
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = host_port.split(':').next()?;
    Some((scheme, host))
}

fn host_matches(host: &str, domain: &str) -> bool {
    let h = host.to_ascii_lowercase();
    let d = domain.to_ascii_lowercase();
    h == d || h.ends_with(&format!(".{d}"))
}

pub fn is_google_recaptcha_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some((scheme, host)) = extract_scheme_and_host(trimmed) else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    if host_matches(host, "recaptcha.net") || host_matches(host, "recaptcha.google.com") {
        return true;
    }
    if (host.eq_ignore_ascii_case("google.com") || host.eq_ignore_ascii_case("www.google.com"))
        && let Some((_, rest)) = trimmed.split_once("://")
        && let Some((_, path)) = rest.split_once('/')
    {
        return path.starts_with("recaptcha/");
    }
    false
}

pub fn is_allowed_in_app_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed == "about:blank"
        || trimmed.starts_with("blob:")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("chrome-error://")
    {
        return true;
    }
    if is_google_recaptcha_url(trimmed) {
        return true;
    }
    let Some((scheme, host)) = extract_scheme_and_host(trimmed) else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    const ALLOWED_DOMAINS: &[&str] = &[
        "spotify.com",
        "scdn.co",
        "spotifycdn.com",
        "accounts.google.com",
        "accounts.youtube.com",
        "apis.google.com",
        "oauth2.googleapis.com",
        "appleid.apple.com",
        "facebook.com",
        "challenges.cloudflare.com",
        "recaptcha.net",
        "recaptcha.google.com",
        "gstatic.com",
    ];
    ALLOWED_DOMAINS
        .iter()
        .any(|domain| host_matches(host, domain))
}

pub fn is_auth_popup_url(url: &str) -> bool {
    let Some((scheme, host)) = extract_scheme_and_host(url) else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    const AUTH_DOMAINS: &[&str] = &[
        "accounts.spotify.com",
        "login.spotify.com",
        "accounts.google.com",
        "appleid.apple.com",
        "facebook.com",
    ];
    AUTH_DOMAINS.iter().any(|domain| host_matches(host, domain))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_spotify_and_auth_urls() {
        assert!(is_allowed_in_app_url("https://open.spotify.com/"));
        assert!(is_allowed_in_app_url(
            "https://accounts.spotify.com/en/login"
        ));
        assert!(is_allowed_in_app_url(
            "https://accounts.google.com/o/oauth2/v2/auth"
        ));
        assert!(is_allowed_in_app_url(
            "https://www.google.com/recaptcha/api2/anchor?k=123"
        ));
        assert!(is_google_recaptcha_url(
            "https://www.google.com/recaptcha/enterprise/anchor"
        ));
        assert!(!is_google_recaptcha_url(
            "https://www.google.com/search?q=spotify"
        ));
        assert!(is_allowed_in_app_url(
            "https://appleid.apple.com/auth/authorize"
        ));
        assert!(is_allowed_in_app_url("about:blank"));
    }

    #[test]
    fn redirects_external_urls() {
        assert!(!is_allowed_in_app_url("https://www.wikipedia.org/"));
        assert!(!is_allowed_in_app_url(
            "https://lh3.googleusercontent.com/avatar"
        ));
        assert!(!is_google_recaptcha_url(
            "https://evil.google.com/recaptcha/api2"
        ));
        assert!(!is_allowed_in_app_url("http://open.spotify.com/"));
        assert!(!is_allowed_in_app_url("https://evil-spotify.com/"));
        assert!(!is_allowed_in_app_url("javascript:alert(1)"));
    }

    #[test]
    fn identifies_auth_popups() {
        assert!(is_auth_popup_url("https://accounts.google.com/signin"));
        assert!(is_auth_popup_url("https://www.facebook.com/login.php"));
        assert!(!is_auth_popup_url("https://open.spotify.com/artist/123"));
    }

    #[test]
    fn builds_clean_init_and_sync_scripts() {
        let css_script =
            build_cosmetic_css_script("[data-testid=\"ad\"] { display: none !important; }");
        assert!(css_script.contains("rustmyspotify-cosmetic-css"));
        let sync = build_sync_state_script(
            true,
            12,
            80,
            false,
            true,
            Some("0.3.0"),
            true,
            true,
            "premium",
        );
        assert!(sync.starts_with("window.__rmsSync?.({shield:true,blocked:12,volume:80,muted:false,maximized:true,updateVersion:\"0.3.0\",nativeMixer:"));
        assert!(sync.contains(
            "spotdlEnabled:true,spotdlAvailable:true,accountTier:\"premium\",platformOs:"
        ));
        assert!(!sync.contains("redesign:"));
        let init = build_init_script();
        assert!(init.contains("replaceClassicSpotifyLogo"));
        assert!(
            init.contains("data-rms-tier=\"premium\"")
                || init.contains("data-rms-tier=\\\"premium\\\"")
        );
        assert!(init.contains("window.__rmsPlayPause"));
        assert!(init.contains("window.__rmsFocusRegion"));
        assert!(!init.contains("mountFusionShell"));
        assert!(TITLEBAR_HTML.contains("bar:ready"));
        assert!(TITLEBAR_HTML.contains("nav:focus_spotify"));
    }
}
