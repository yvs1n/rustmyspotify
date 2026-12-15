// AI-generated artist blocklist (CennoxX/spotify-ai-blocker + loved.music)
// and 30-day artist/track snooze filter.
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

use crate::state::AiFilterMode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const SNOOZE_DURATION_SECS: i64 = 30 * 86_400;
const REFRESH_INTERVAL_SECS: i64 = 7 * 86_400;

const CENNOXX_AI_CSV_URL: &str =
    "https://raw.githubusercontent.com/CennoxX/spotify-ai-blocker/main/SpotifyAiArtists.csv";
const LOVED_MUSIC_AI_CSV_URL: &str =
    "https://raw.githubusercontent.com/gounetmusic/loved-music-ai-artists/main/ai-artists.csv";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnoozeEntry {
    pub kind: String, // "artist" | "track"
    pub id: String,
    pub label: String,
    pub until_unix: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ContentFilter {
    pub ai_artist_ids: BTreeSet<String>,
    pub user_ai_artist_ids: BTreeSet<String>,
    pub allowlist_ids: BTreeSet<String>,
    pub snoozed: BTreeMap<String, SnoozeEntry>, // key = "<kind>:<id>"
    pub last_refresh_unix: i64,
    pub etag_cennox: String,
    pub etag_loved: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackFilterVerdict {
    pub is_ai: bool,
    pub is_snoozed: bool,
    pub should_mark: bool,
    pub should_hide_or_skip: bool,
}

impl ContentFilter {
    pub fn load(cache_path: &Path, user_path: &Path) -> Self {
        let mut cf = Self::default();
        if let Ok(raw) = std::fs::read_to_string(cache_path) {
            cf.parse_cache(&raw);
        }
        if let Ok(raw) = std::fs::read_to_string(user_path) {
            cf.parse_user(&raw);
        }
        cf
    }

    pub fn save_cache(&self, cache_path: &Path) {
        if let Err(e) =
            crate::state::atomic_write(cache_path, self.serialize_cache().as_bytes(), false)
        {
            crate::log::warn(
                "content_filter",
                &format!("failed saving {}: {e}", cache_path.display()),
            );
        }
    }

    pub fn save_user(&self, user_path: &Path) {
        if let Err(e) =
            crate::state::atomic_write(user_path, self.serialize_user().as_bytes(), true)
        {
            crate::log::warn(
                "content_filter",
                &format!("failed saving {}: {e}", user_path.display()),
            );
        }
    }

    pub fn needs_refresh(&self, now_unix: i64) -> bool {
        self.ai_artist_ids.is_empty()
            || now_unix.saturating_sub(self.last_refresh_unix) >= REFRESH_INTERVAL_SECS
    }

    /// Refreshes the AI blocklist from remote CSV feeds with `If-None-Match` ETags.
    pub fn refresh_from_network(&mut self, now_unix: i64) -> bool {
        let mut changed = false;
        let mut any_success = false;
        let mut collected = BTreeSet::new();

        for (url, is_cennox) in [(CENNOXX_AI_CSV_URL, true), (LOVED_MUSIC_AI_CSV_URL, false)] {
            let etag = if is_cennox {
                self.etag_cennox.as_str()
            } else {
                self.etag_loved.as_str()
            };
            let mut headers = Vec::new();
            if !etag.is_empty() {
                headers.push(("If-None-Match", etag));
            }
            match crate::http::https_get(url, &headers) {
                Ok(resp) if resp.status == 304 => {
                    any_success = true;
                }
                Ok(resp) if (200..300).contains(&resp.status) => {
                    any_success = true;
                    let text = String::from_utf8_lossy(&resp.body);
                    extract_spotify_ids_into(&text, &mut collected);
                    if let Some(new_etag) = resp.etag {
                        if is_cennox {
                            self.etag_cennox = new_etag;
                        } else {
                            self.etag_loved = new_etag;
                        }
                    }
                    changed = true;
                }
                Ok(resp) => {
                    crate::log::info("content_filter", &format!("{url} HTTP {}", resp.status));
                }
                Err(e) => {
                    crate::log::info("content_filter", &format!("{url} fetch skipped: {e}"));
                }
            }
        }

        if !collected.is_empty() && self.ai_artist_ids != collected {
            self.ai_artist_ids = collected;
            changed = true;
        }
        if any_success {
            self.last_refresh_unix = now_unix;
        }
        changed
    }

    pub fn prune_expired_snoozes(&mut self, now_unix: i64) -> bool {
        let before = self.snoozed.len();
        self.snoozed.retain(|_, v| v.until_unix > now_unix);
        self.snoozed.len() != before
    }

    pub fn add_snooze(&mut self, kind: &str, id: &str, label: &str, now_unix: i64) {
        let Some(clean_id) = normalize_spotify_id(id) else {
            return;
        };
        let norm_kind = if kind.eq_ignore_ascii_case("artist") {
            "artist"
        } else {
            "track"
        };
        let key = format!("{norm_kind}:{clean_id}");
        self.snoozed.insert(
            key,
            SnoozeEntry {
                kind: norm_kind.to_string(),
                id: clean_id,
                label: label.trim().to_string(),
                until_unix: now_unix.saturating_add(SNOOZE_DURATION_SECS),
            },
        );
    }

    pub fn remove_snooze(&mut self, kind: &str, id: &str) {
        if let Some(clean_id) = normalize_spotify_id(id) {
            let norm_kind = if kind.eq_ignore_ascii_case("artist") {
                "artist"
            } else {
                "track"
            };
            self.snoozed.remove(&format!("{norm_kind}:{clean_id}"));
        }
    }

    pub fn evaluate_track(
        &self,
        mode: AiFilterMode,
        track_id: &str,
        artist_ids: &[String],
        now_unix: i64,
    ) -> TrackFilterVerdict {
        let norm_track = normalize_spotify_id(track_id);
        let is_snoozed = norm_track.as_ref().is_some_and(|tid| {
            self.snoozed
                .get(&format!("track:{tid}"))
                .is_some_and(|e| e.until_unix > now_unix)
        }) || artist_ids.iter().any(|aid| {
            normalize_spotify_id(aid).is_some_and(|id| {
                self.snoozed
                    .get(&format!("artist:{id}"))
                    .is_some_and(|e| e.until_unix > now_unix)
            })
        });

        let is_ai = mode != AiFilterMode::Off
            && artist_ids.iter().any(|aid| {
                normalize_spotify_id(aid).is_some_and(|id| {
                    !self.allowlist_ids.contains(&id)
                        && (self.ai_artist_ids.contains(&id)
                            || self.user_ai_artist_ids.contains(&id))
                })
            });

        let should_mark = is_snoozed || (is_ai && mode == AiFilterMode::Mark);
        let should_hide_or_skip = is_snoozed || (is_ai && mode == AiFilterMode::Hide);

        TrackFilterVerdict {
            is_ai,
            is_snoozed,
            should_mark,
            should_hide_or_skip,
        }
    }

    pub fn parse_cache(&mut self, raw: &str) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("# ") {
                if let Some((k, v)) = rest.split_once('=') {
                    match k.trim() {
                        "updated" => {
                            if let Ok(ts) = v.trim().parse::<i64>() {
                                self.last_refresh_unix = ts;
                            }
                        }
                        "etag_cennox" => self.etag_cennox = v.trim().to_string(),
                        "etag_loved" => self.etag_loved = v.trim().to_string(),
                        _ => {}
                    }
                }
                continue;
            }
            if let Some(id) = normalize_spotify_id(trimmed) {
                self.ai_artist_ids.insert(id);
            }
        }
    }

    pub fn serialize_cache(&self) -> String {
        let mut out = format!(
            "# updated={}\n# etag_cennox={}\n# etag_loved={}\n",
            self.last_refresh_unix, self.etag_cennox, self.etag_loved
        );
        for id in &self.ai_artist_ids {
            out.push_str(id);
            out.push('\n');
        }
        out
    }

    pub fn parse_user(&mut self, raw: &str) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = trimmed.split('\t').collect();
            match parts.as_slice() {
                ["snooze", kind, id, until, label] => {
                    if let (Some(clean_id), Ok(until_unix)) =
                        (normalize_spotify_id(id), until.parse::<i64>())
                    {
                        let norm_kind = if kind.eq_ignore_ascii_case("artist") {
                            "artist"
                        } else {
                            "track"
                        };
                        self.snoozed.insert(
                            format!("{norm_kind}:{clean_id}"),
                            SnoozeEntry {
                                kind: norm_kind.to_string(),
                                id: clean_id,
                                label: label.to_string(),
                                until_unix,
                            },
                        );
                    }
                }
                ["ai", id] => {
                    if let Some(clean) = normalize_spotify_id(id) {
                        self.user_ai_artist_ids.insert(clean);
                    }
                }
                ["allow", id] => {
                    if let Some(clean) = normalize_spotify_id(id) {
                        self.allowlist_ids.insert(clean);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn serialize_user(&self) -> String {
        let mut out = String::from("# RustMySpotify user content filters\n");
        for id in &self.user_ai_artist_ids {
            out.push_str(&format!("ai\t{id}\n"));
        }
        for id in &self.allowlist_ids {
            out.push_str(&format!("allow\t{id}\n"));
        }
        for entry in self.snoozed.values() {
            let clean_label = entry.label.replace(['\t', '\r', '\n'], " ");
            out.push_str(&format!(
                "snooze\t{}\t{}\t{}\t{}\n",
                entry.kind, entry.id, entry.until_unix, clean_label
            ));
        }
        out
    }

    /// Produces a compact JSON payload for `spotify_bridge.js` DOM badging/hiding.
    pub fn to_bridge_json(&self, mode: AiFilterMode, now_unix: i64) -> String {
        let mut out = format!(
            "{{\"mode\":{},\"aiArtists\":[",
            crate::discord_rpc::json_escape(mode.as_str())
        );
        let mut first = true;
        if mode != AiFilterMode::Off {
            for id in self
                .ai_artist_ids
                .iter()
                .chain(self.user_ai_artist_ids.iter())
            {
                if self.allowlist_ids.contains(id) {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str(&crate::discord_rpc::json_escape(id));
            }
        }
        out.push_str("],\"snoozedArtists\":[");
        let mut first_a = true;
        for entry in self.snoozed.values() {
            if entry.kind == "artist" && entry.until_unix > now_unix {
                if !first_a {
                    out.push(',');
                }
                first_a = false;
                out.push_str(&crate::discord_rpc::json_escape(&entry.id));
            }
        }
        out.push_str("],\"snoozedTracks\":[");
        let mut first_t = true;
        for entry in self.snoozed.values() {
            if entry.kind == "track" && entry.until_unix > now_unix {
                if !first_t {
                    out.push(',');
                }
                first_t = false;
                out.push_str(&crate::discord_rpc::json_escape(&entry.id));
            }
        }
        out.push_str("],\"snoozeList\":[");
        let mut first_s = true;
        for entry in self.snoozed.values() {
            if entry.until_unix > now_unix {
                if !first_s {
                    out.push(',');
                }
                first_s = false;
                let days_left = ((entry.until_unix - now_unix) + 86_399) / 86_400;
                out.push_str(&format!(
                    "{{\"kind\":{},\"id\":{},\"label\":{},\"daysLeft\":{days_left}}}",
                    crate::discord_rpc::json_escape(&entry.kind),
                    crate::discord_rpc::json_escape(&entry.id),
                    crate::discord_rpc::json_escape(&entry.label),
                ));
            }
        }
        out.push_str("]}");
        out
    }
}

pub fn normalize_spotify_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    let candidate = if let Some(rest) = trimmed.rsplit('/').next() {
        rest.split(['?', '#']).next().unwrap_or("")
    } else {
        trimmed
    };
    let candidate = candidate
        .strip_prefix("spotify:artist:")
        .or_else(|| candidate.strip_prefix("spotify:track:"))
        .unwrap_or(candidate);

    if candidate.len() == 22 && candidate.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Some(candidate.to_string())
    } else {
        None
    }
}

pub fn extract_spotify_ids_into(text: &str, out: &mut BTreeSet<String>) {
    let mut token_start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch.is_ascii_alphanumeric() {
            if token_start.is_none() {
                token_start = Some(idx);
            }
        } else if let Some(start) = token_start.take() {
            let tok = &text[start..idx];
            if tok.len() == 22 && tok.bytes().any(|b| b.is_ascii_digit()) {
                out.insert(tok.to_string());
            }
        }
    }
    if let Some(start) = token_start {
        let tok = &text[start..];
        if tok.len() == 22 && tok.bytes().any(|b| b.is_ascii_digit()) {
            out.insert(tok.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_22_char_spotify_ids_from_csv_and_urls() {
        let csv = "\
ArtistName,SpotifyID,Url
Some AI Act,4Z8W4fKeB5YxbusRsdQVPb,https://open.spotify.com/artist/4Z8W4fKeB5YxbusRsdQVPb?si=1
\"Other Bot\",\"spotify:artist:1uNFoZAHBGtllmzznpCI3s\"
";
        let mut ids = BTreeSet::new();
        extract_spotify_ids_into(csv, &mut ids);
        assert!(ids.contains("4Z8W4fKeB5YxbusRsdQVPb"));
        assert!(ids.contains("1uNFoZAHBGtllmzznpCI3s"));
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn evaluates_ai_modes_and_30_day_snooze() {
        let mut cf = ContentFilter::default();
        cf.ai_artist_ids.insert("4Z8W4fKeB5YxbusRsdQVPb".into());
        cf.add_snooze("track", "6rqhFgbbKwnb9MLmUQDhG6", "Overplayed Track", 1_000);

        let v_mark = cf.evaluate_track(
            AiFilterMode::Mark,
            "11dFghVXANMlKmJXsNCbNl",
            &["4Z8W4fKeB5YxbusRsdQVPb".into()],
            2_000,
        );
        assert!(v_mark.is_ai && v_mark.should_mark && !v_mark.should_hide_or_skip);

        let v_hide = cf.evaluate_track(
            AiFilterMode::Hide,
            "11dFghVXANMlKmJXsNCbNl",
            &["4Z8W4fKeB5YxbusRsdQVPb".into()],
            2_000,
        );
        assert!(v_hide.is_ai && v_hide.should_hide_or_skip);

        let v_snooze = cf.evaluate_track(
            AiFilterMode::Off,
            "6rqhFgbbKwnb9MLmUQDhG6",
            &[],
            1_000 + SNOOZE_DURATION_SECS - 1,
        );
        assert!(v_snooze.is_snoozed && v_snooze.should_hide_or_skip);

        assert!(cf.prune_expired_snoozes(1_000 + SNOOZE_DURATION_SECS));
        assert!(cf.snoozed.is_empty());
    }

    #[test]
    fn cache_and_user_roundtrip() {
        let mut cf = ContentFilter {
            last_refresh_unix: 555_555,
            etag_cennox: "W/\"abc\"".into(),
            ..Default::default()
        };
        cf.ai_artist_ids.insert("4Z8W4fKeB5YxbusRsdQVPb".into());
        cf.add_snooze("artist", "1uNFoZAHBGtllmzznpCI3s", "Too Much", 10_000);

        let mut loaded = ContentFilter::default();
        loaded.parse_cache(&cf.serialize_cache());
        loaded.parse_user(&cf.serialize_user());
        assert_eq!(loaded.ai_artist_ids, cf.ai_artist_ids);
        assert_eq!(loaded.etag_cennox, cf.etag_cennox);
        assert_eq!(loaded.snoozed, cf.snoozed);
    }
}
