use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
#[cfg(any(target_os = "windows", test))]
use adblock::request::Request;
use std::fs;
use std::path::{Path, PathBuf};

const CACHE_MAGIC: &[u8; 8] = b"RMSADB05";

const DEFAULT_CUSTOM_FILTERS_TEMPLATE: &str = "\
! RustMySpotify Custom Filters (Brave / Adblock Plus / uBlock syntax)
! Add your own rules or paste EasyList / uBO rules below, then click
! 'Reload Filters' in the system tray menu.
!
! Examples:
! ||example-tracker.com^
! open.spotify.com##.some-banner
";

/// Curated Brave-compatible filter rules focused on Spotify ad/telemetry
/// endpoints and third-party ad networks while keeping playback CDNs,
/// Widevine DRM, storage-resolve, artwork, search, lyrics, and OAuth untouched.
pub const BUILTIN_RULES: &str = r#"
! === Spotify ad & telemetry endpoints (never block audio/ad-audio CDNs or playback control) ===
||adeventtracker.spotify.com^
||ads.spotify.com^
||ads-fa.spotify.com^
||analytics.spotify.com^
||pixel.spotify.com^
||log.spotify.com^
||log2.spotify.com^
*spclient*.spotify.com/ads/
*spclient*.spotify.com/ad-logic/
*spclient*.spotify.com/ads-identity-web-enricher/
*spclient*.spotify.com/ad-dsa-metadata-lookup
*spclient*.spotify.com/sponsoredplaylist/
*spclient*.spotify.com/gabo-receiver-service/
*spclient*.spotify.com/sponsored-content/
||spotify.com/ads/
||spotify.com/ad-logic/

! === Third-party ad & tracking networks (EasyList / EasyPrivacy core) ===
||doubleclick.net^
||googlesyndication.com^
||googleadservices.com^
||googletagmanager.com^
||google-analytics.com^
||adservice.google.com^
||pagead2.googlesyndication.com^
||adnxs.com^
||pubmatic.com^
||rubiconproject.com^
||openx.net^
||criteo.com^
||criteo.net^
||moatads.com^
||scorecardresearch.com^
||quantserve.com^
||taboola.com^
||outbrain.com^
||demdex.net^
||omtrdc.net^
||2mdn.net^
||adsafeprotected.com^
||serving-sys.com^
||casalemedia.com^
||amazon-adsystem.com^
||branch.io^
||app.link^
||adjust.com^
||appsflyer.com^
||kochava.com^
||sentry.io^
||ingest.sentry.io^
||bugsnag.com^
||newrelic.com^
||nr-data.net^
||hotjar.com^
||mixpanel.com^
||segment.io^
||segment.com^
||amplitude.com^
||clarity.ms^

! === Cosmetic hiding on Spotify Web Player ===
open.spotify.com##[data-testid="home-ads-container"]
open.spotify.com##[data-testid="ad-slot-container"]
open.spotify.com##[data-testid="billboard-ad"]
open.spotify.com##[data-testid="hpto-ad"]
open.spotify.com##[data-testid="sponsored-playlist-card"]
open.spotify.com##[data-testid="scroll-card-ad"]
open.spotify.com##div[class*="ad-slot"]
"#;

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockAction {
    Allow,
    EmptyJson,
    Deny,
}

pub struct AdblockEngine {
    engine: Engine,
}

impl AdblockEngine {
    pub fn load_or_build(data_dir: &Path) -> Self {
        let _ = fs::create_dir_all(data_dir);
        let filters_path = custom_filters_path(data_dir);
        if !filters_path.exists() {
            let _ = fs::write(&filters_path, DEFAULT_CUSTOM_FILTERS_TEMPLATE);
        }

        let user_rules = fs::read_to_string(&filters_path).unwrap_or_default();
        let digest = fnv1a64(&[BUILTIN_RULES.as_bytes(), b"\n", user_rules.as_bytes()]);
        let cache_path = data_dir.join("adblock.dat");

        if let Some(engine) = Self::try_load_cache(&cache_path, digest) {
            return Self { engine };
        }

        let engine = Self::compile(&user_rules);
        Self::save_cache(&cache_path, digest, &engine);
        Self { engine }
    }

    #[cfg(test)]
    pub fn from_rules_for_test(extra_rules: &str) -> Self {
        Self {
            engine: Self::compile(extra_rules),
        }
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn evaluate_request(
        &self,
        url: &str,
        source_url: &str,
        request_type: &str,
        method: &str,
    ) -> BlockAction {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return BlockAction::Allow;
        }
        // Fail-safe guard: never interfere with music streams, Widevine EME licenses,
        // playback state/storage APIs, UI chunks, artwork, or sign-in providers.
        if is_playback_or_auth_url(url, request_type) {
            return BlockAction::Allow;
        }
        let Ok(request) = Request::new(url, source_url, request_type, method) else {
            return BlockAction::Allow;
        };
        if !self.engine.check_network_request(&request).should_block() {
            return BlockAction::Allow;
        }

        match request_type {
            "media" => BlockAction::Allow,
            "xhr" | "fetch" if url.contains("spotify.com") => BlockAction::EmptyJson,
            _ => BlockAction::Deny,
        }
    }

    pub fn cosmetic_css(&self, page_url: &str) -> String {
        let res = self.engine.url_cosmetic_resources(page_url);
        if res.hide_selectors.is_empty() {
            return String::new();
        }
        let mut css = String::new();
        for (idx, selector) in res.hide_selectors.iter().enumerate() {
            if idx > 0 {
                css.push_str(", ");
            }
            css.push_str(selector);
        }
        css.push_str(" { display: none !important; }");
        css
    }

    fn compile(user_rules: &str) -> Engine {
        let mut filter_set = FilterSet::new(false);
        filter_set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
        if !user_rules.trim().is_empty() {
            filter_set.add_filter_list(user_rules.to_string(), ParseOptions::default());
        }
        Engine::new_with_filter_set(filter_set)
    }

    fn try_load_cache(cache_path: &Path, expected_digest: u64) -> Option<Engine> {
        let bytes = fs::read(cache_path).ok()?;
        if bytes.len() < 16 || &bytes[..8] != CACHE_MAGIC {
            return None;
        }
        let stored_digest = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        if stored_digest != expected_digest {
            return None;
        }
        let mut engine = Engine::default();
        engine.deserialize(&bytes[16..]).ok()?;
        Some(engine)
    }

    fn save_cache(cache_path: &Path, digest: u64, engine: &Engine) {
        let serialized = engine.serialize();
        let mut out = Vec::with_capacity(16 + serialized.len());
        out.extend_from_slice(CACHE_MAGIC);
        out.extend_from_slice(&digest.to_le_bytes());
        out.extend_from_slice(&serialized);
        let _ = fs::write(cache_path, out);
    }
}

pub fn custom_filters_path(data_dir: &Path) -> PathBuf {
    data_dir.join("filters.txt")
}

#[cfg(any(target_os = "windows", test))]
fn is_playback_or_auth_url(url: &str, request_type: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if request_type == "media" {
        return true;
    }
    if lower.contains("scdn.co")
        || lower.contains("spotifycdn.com")
        || lower.contains("pscdn.co")
        || lower.contains("akamaized.net")
    {
        return true;
    }
    if lower.contains("accounts.spotify.com")
        || lower.contains("login.spotify.com")
        || lower.contains("accounts.google.com")
        || lower.contains("appleid.apple.com")
        || lower.contains("dealer.spotify.com")
        || lower.contains("api.spotify.com")
        || lower.contains("api-partner.spotify.com")
    {
        return true;
    }
    const PLAYBACK_PATHS: &[&str] = &[
        "widevine",
        "license",
        "storage-resolve",
        "track-playback",
        "connect-state",
        "seektable",
        "melody",
        "color-lyrics",
        "/bootstrap/",
        "/playlist/",
        "/collection/",
        "/metadata/",
    ];
    PLAYBACK_PATHS.iter().any(|p| lower.contains(p))
}

fn fnv1a64(chunks: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for chunk in chunks {
        for &byte in *chunk {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_regional_spotify_ads_with_empty_json_and_media() {
        let engine = AdblockEngine::from_rules_for_test("");
        assert_eq!(
            engine.evaluate_request(
                "https://adeventtracker.spotify.com/v1/event",
                "https://open.spotify.com/",
                "xhr",
                "POST",
            ),
            BlockAction::EmptyJson
        );
        assert_eq!(
            engine.evaluate_request(
                "https://gue1-spclient.spotify.com/gabo-receiver-service/v2/events",
                "https://open.spotify.com/",
                "fetch",
                "POST",
            ),
            BlockAction::EmptyJson
        );
        assert_eq!(
            engine.evaluate_request(
                "https://gew1-spclient.spotify.com/sponsored-content/v1/slot",
                "https://open.spotify.com/",
                "xhr",
                "GET",
            ),
            BlockAction::EmptyJson
        );
        assert_eq!(
            engine.evaluate_request(
                "https://spclient.wg.spotify.com/ads/v2/config",
                "https://open.spotify.com/",
                "fetch",
                "GET",
            ),
            BlockAction::EmptyJson
        );
        assert_eq!(
            engine.evaluate_request(
                "https://spclient.wg.spotify.com/ads-identity-web-enricher/v1/gpcSignals",
                "https://open.spotify.com/",
                "fetch",
                "POST",
            ),
            BlockAction::EmptyJson
        );
        assert_eq!(
            engine.evaluate_request(
                "https://securepubads.g.doubleclick.net/gampad/ads",
                "https://open.spotify.com/",
                "script",
                "GET",
            ),
            BlockAction::Deny
        );
    }

    #[test]
    fn never_blocks_spotify_audio_cdn_streams_or_drm() {
        let engine = AdblockEngine::from_rules_for_test("||spotifycdn.com^\n||widevine^");
        for (url, kind) in [
            ("https://audio-sp-lon.spotifycdn.com/audio/track123", "xhr"),
            ("https://audio-sp-fra.pscdn.co/mp4/chunk.m4s", "fetch"),
            ("https://audio-fa.scdn.co/audio/track123", "media"),
            (
                "https://gew1-spclient.spotify.com/storage-resolve/v2/files/audio/interactive/1",
                "xhr",
            ),
            (
                "https://gew1-spclient.spotify.com/widevine-license/v1/audio/license",
                "fetch",
            ),
        ] {
            assert_eq!(
                engine.evaluate_request(url, "https://open.spotify.com/", kind, "GET"),
                BlockAction::Allow,
                "Playback resource must always be allowed: {url}"
            );
        }
    }

    #[test]
    fn preserves_spotify_playback_artwork_and_auth() {
        let engine = AdblockEngine::from_rules_for_test("");
        assert_eq!(
            engine.evaluate_request(
                "https://open.spotify.com/",
                "https://open.spotify.com/",
                "document",
                "GET",
            ),
            BlockAction::Allow
        );
        assert_eq!(
            engine.evaluate_request(
                "https://i.scdn.co/image/ab67616d0000b273abc123",
                "https://open.spotify.com/",
                "image",
                "GET",
            ),
            BlockAction::Allow
        );
        assert_eq!(
            engine.evaluate_request(
                "https://audio-fa.scdn.co/audio/track123",
                "https://open.spotify.com/",
                "media",
                "GET",
            ),
            BlockAction::Allow
        );
        assert_eq!(
            engine.evaluate_request(
                "https://gue1-spclient.spotify.com/track-playback/v1/devices",
                "https://open.spotify.com/",
                "xhr",
                "GET",
            ),
            BlockAction::Allow
        );
        assert_eq!(
            engine.evaluate_request(
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://accounts.spotify.com/",
                "document",
                "GET",
            ),
            BlockAction::Allow
        );
    }

    #[test]
    fn generates_cosmetic_css_and_supports_custom_rules() {
        let engine = AdblockEngine::from_rules_for_test("||custom-ad-domain.example^");
        assert_eq!(
            engine.evaluate_request(
                "https://cdn.custom-ad-domain.example/banner.js",
                "https://open.spotify.com/",
                "script",
                "GET",
            ),
            BlockAction::Deny
        );
        let css = engine.cosmetic_css("https://open.spotify.com/");
        assert!(css.contains("ad-slot-container"));
        assert!(css.contains("display: none !important"));
    }

    #[test]
    fn flatbuffer_cache_roundtrip_works() {
        let tmp = std::env::temp_dir().join("rustmyspotify_adblock_test");
        let _ = fs::remove_dir_all(&tmp);
        let first = AdblockEngine::load_or_build(&tmp);
        assert_eq!(
            first.evaluate_request(
                "https://doubleclick.net/ad.js",
                "https://open.spotify.com/",
                "script",
                "GET",
            ),
            BlockAction::Deny
        );
        assert!(tmp.join("adblock.dat").is_file());
        let second = AdblockEngine::load_or_build(&tmp);
        assert_eq!(
            second.evaluate_request(
                "https://doubleclick.net/ad.js",
                "https://open.spotify.com/",
                "script",
                "GET",
            ),
            BlockAction::Deny
        );
        let _ = fs::remove_dir_all(&tmp);
    }
}
