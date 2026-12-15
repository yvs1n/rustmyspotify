// Keyless multi-provider word-by-word lyrics waterfall:
//   betterlyrics -> apple (iTunes + Paxsenix TTML) -> lrclib -> netease (YRC/LRC)
// with strict title/artist/duration/version matching, 7-day cache, per-track
// timing offsets, and Hangul/Kana/Cyrillic romanization.
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const NEGATIVE_CACHE_SECS: i64 = 7 * 86_400;
const POSITIVE_CACHE_SECS: i64 = 30 * 86_400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricWord {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub romanized: Option<String>,
    pub words: Vec<LyricWord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsPayload {
    pub track_key: String,
    pub source: String,
    pub synced: bool,
    pub word_synced: bool,
    pub offset_ms: i64,
    pub lines: Vec<LyricLine>,
}

impl LyricsPayload {
    pub fn to_json(&self, include_romanize: bool) -> String {
        let mut out = format!(
            "{{\"trackKey\":{},\"source\":{},\"synced\":{},\"wordSynced\":{},\"offsetMs\":{},\"lines\":[",
            crate::discord_rpc::json_escape(&self.track_key),
            crate::discord_rpc::json_escape(&self.source),
            self.synced,
            self.word_synced,
            self.offset_ms,
        );
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let rom_val = if include_romanize {
                line.romanized
                    .as_deref()
                    .map(crate::discord_rpc::json_escape)
                    .unwrap_or_else(|| "null".to_string())
            } else {
                "null".to_string()
            };
            out.push_str(&format!(
                "{{\"startMs\":{},\"endMs\":{},\"text\":{},\"rom\":{},\"words\":[",
                line.start_ms,
                line.end_ms,
                crate::discord_rpc::json_escape(&line.text),
                rom_val,
            ));
            for (wi, w) in line.words.iter().enumerate() {
                if wi > 0 {
                    out.push(',');
                }
                out.push_str(&format!(
                    "{{\"startMs\":{},\"endMs\":{},\"text\":{}}}",
                    w.start_ms,
                    w.end_ms,
                    crate::discord_rpc::json_escape(&w.text),
                ));
            }
            out.push_str("]}");
        }
        out.push_str("]}");
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsQuery {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
}

impl LyricsQuery {
    pub fn cache_key(&self) -> String {
        if !self.track_id.trim().is_empty() {
            return self.track_id.trim().to_string();
        }
        let combined = format!(
            "{}|{}|{}",
            normalize_title(&self.title),
            normalize_artist(&self.artist),
            self.duration_ms / 1000
        );
        format!("{:016x}", fnv1a_64(combined.as_bytes()))
    }
}

#[derive(Debug, Clone, Default)]
pub struct OffsetStore {
    offsets: BTreeMap<String, i64>,
}

impl OffsetStore {
    pub fn load(path: &Path) -> Self {
        let mut store = Self::default();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return store;
        };
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('\t')
                && let Ok(ms) = v.trim().parse::<i64>()
            {
                store
                    .offsets
                    .insert(k.trim().to_string(), ms.clamp(-10_000, 10_000));
            }
        }
        store
    }

    pub fn save(&self, path: &Path) {
        let mut out = String::from("# RustMySpotify per-track lyric timing offsets (ms)\n");
        for (k, v) in &self.offsets {
            if *v != 0 {
                out.push_str(&format!("{k}\t{v}\n"));
            }
        }
        if let Err(e) = crate::state::atomic_write(path, out.as_bytes(), true) {
            crate::log::warn(
                "lyrics",
                &format!("failed saving offsets {}: {e}", path.display()),
            );
        }
    }

    pub fn get(&self, track_key: &str) -> i64 {
        self.offsets.get(track_key).copied().unwrap_or(0)
    }

    pub fn set(&mut self, track_key: &str, offset_ms: i64) -> i64 {
        let clamped = offset_ms.clamp(-10_000, 10_000);
        if clamped == 0 {
            self.offsets.remove(track_key);
        } else {
            self.offsets.insert(track_key.to_string(), clamped);
        }
        clamped
    }
}

/// Loads cached lyrics or fetches through the waterfall and caches the result.
pub fn fetch_or_load(
    lyrics_dir: &Path,
    query: &LyricsQuery,
    offset_ms: i64,
    now_unix: i64,
    force_refresh: bool,
) -> Option<LyricsPayload> {
    let key = query.cache_key();
    let cache_file = lyrics_dir.join(format!("{key}.txt"));
    if !force_refresh
        && let Ok(raw) = std::fs::read_to_string(&cache_file)
        && let Some(cached) = parse_disk_cache(&raw, &key, offset_ms, now_unix)
    {
        return cached;
    }

    let fetched = fetch_waterfall(query);
    let _ = std::fs::create_dir_all(lyrics_dir);
    match &fetched {
        Some(payload) => {
            let serialized = serialize_disk_cache(Some(payload), now_unix);
            let _ = crate::state::atomic_write(&cache_file, serialized.as_bytes(), false);
        }
        None => {
            let serialized = serialize_disk_cache(None, now_unix);
            let _ = crate::state::atomic_write(&cache_file, serialized.as_bytes(), false);
        }
    }

    fetched.map(|mut p| {
        p.track_key = key;
        p.offset_ms = offset_ms;
        p
    })
}

fn fetch_waterfall(q: &LyricsQuery) -> Option<LyricsPayload> {
    if q.title.trim().is_empty() {
        return None;
    }
    if let Some(p) = try_betterlyrics(q) {
        return Some(p);
    }
    if let Some(p) = try_apple_paxsenix(q) {
        return Some(p);
    }
    if let Some(p) = try_lrclib(q) {
        return Some(p);
    }
    if let Some(p) = try_netease(q) {
        return Some(p);
    }
    None
}

fn try_betterlyrics(q: &LyricsQuery) -> Option<LyricsPayload> {
    let dur_s = (q.duration_ms.max(0) / 1000).to_string();
    let qs = format!(
        "s={}&a={}&al={}&d={}",
        crate::http::url_encode(&q.title),
        crate::http::url_encode(&q.artist),
        crate::http::url_encode(&q.album),
        dur_s,
    );
    for base in [
        "https://api.betterlyrics.org/getLyrics?",
        "https://lyrics-api.boidu.dev/getLyrics?",
    ] {
        let url = format!("{base}{qs}");
        let Ok(resp) = crate::http::https_get(&url, &[]) else {
            continue;
        };
        if !(200..300).contains(&resp.status) {
            continue;
        }
        let body = String::from_utf8_lossy(&resp.body);
        if let Some(ttml) = json_get_string(&body, "ttml") {
            let lines = parse_ttml(&ttml);
            if !lines.is_empty() {
                return Some(finalize_payload("betterlyrics", lines));
            }
        }
    }
    None
}

fn try_apple_paxsenix(q: &LyricsQuery) -> Option<LyricsPayload> {
    let term = format!("{} {}", q.artist, q.title);
    let search_url = format!(
        "https://itunes.apple.com/search?term={}&entity=song&limit=6&media=music",
        crate::http::url_encode(&term)
    );
    let resp = crate::http::https_get(&search_url, &[]).ok()?;
    if !(200..300).contains(&resp.status) {
        return None;
    }
    let body = String::from_utf8_lossy(&resp.body);
    let track_id = pick_best_itunes_track(&body, q)?;
    let pax_url = format!(
        "https://lyrics.paxsenix.org/apple-music/lyrics?id={}",
        crate::http::url_encode(&track_id)
    );
    let pax = crate::http::https_get(&pax_url, &[]).ok()?;
    if !(200..300).contains(&pax.status) {
        return None;
    }
    let pbody = String::from_utf8_lossy(&pax.body);
    if let Some(ttml) = json_get_string(&pbody, "ttml") {
        let lines = parse_ttml(&ttml);
        if !lines.is_empty() {
            return Some(finalize_payload("apple-ttml", lines));
        }
    }
    if let Some(elrc) = json_get_string(&pbody, "elrc").or_else(|| json_get_string(&pbody, "lrc")) {
        let lines = parse_lrc(&elrc);
        if !lines.is_empty() {
            return Some(finalize_payload("apple-lrc", lines));
        }
    }
    None
}

fn try_lrclib(q: &LyricsQuery) -> Option<LyricsPayload> {
    let dur_s = (q.duration_ms.max(0) / 1000).to_string();
    let get_url = format!(
        "https://lrclib.net/api/get?artist_name={}&track_name={}&album_name={}&duration={}",
        crate::http::url_encode(&q.artist),
        crate::http::url_encode(&q.title),
        crate::http::url_encode(&q.album),
        dur_s,
    );
    if let Ok(resp) = crate::http::https_get(&get_url, &[])
        && (200..300).contains(&resp.status)
    {
        let body = String::from_utf8_lossy(&resp.body);
        if let Some(p) = parse_lrclib_object(&body) {
            return Some(p);
        }
    }

    let search_url = format!(
        "https://lrclib.net/api/search?track_name={}&artist_name={}",
        crate::http::url_encode(&q.title),
        crate::http::url_encode(&q.artist),
    );
    let resp = crate::http::https_get(&search_url, &[]).ok()?;
    if !(200..300).contains(&resp.status) {
        return None;
    }
    let body = String::from_utf8_lossy(&resp.body);
    for obj in json_array_objects(&body) {
        let t = json_get_string(obj, "trackName").unwrap_or_default();
        let a = json_get_string(obj, "artistName").unwrap_or_default();
        let d_sec = json_get_f64(obj, "duration").unwrap_or(0.0);
        if tracks_match(q, &t, &a, (d_sec * 1000.0) as i64)
            && let Some(p) = parse_lrclib_object(obj)
        {
            return Some(p);
        }
    }
    None
}

fn parse_lrclib_object(obj: &str) -> Option<LyricsPayload> {
    if let Some(synced) = json_get_string(obj, "syncedLyrics") {
        let lines = parse_lrc(&synced);
        if !lines.is_empty() {
            return Some(finalize_payload("lrclib", lines));
        }
    }
    if let Some(plain) = json_get_string(obj, "plainLyrics") {
        let lines = parse_plain(&plain);
        if !lines.is_empty() {
            return Some(LyricsPayload {
                track_key: String::new(),
                source: "lrclib-plain".into(),
                synced: false,
                word_synced: false,
                offset_ms: 0,
                lines,
            });
        }
    }
    None
}

fn try_netease(q: &LyricsQuery) -> Option<LyricsPayload> {
    let headers = [("Referer", "https://music.163.com/")];
    let term = format!("{} {}", q.artist, q.title);
    let search_url = format!(
        "https://music.163.com/api/cloudsearch/pc?s={}&type=1&limit=8",
        crate::http::url_encode(&term)
    );
    let resp = crate::http::https_get(&search_url, &headers).ok()?;
    if !(200..300).contains(&resp.status) {
        return None;
    }
    let body = String::from_utf8_lossy(&resp.body);
    let song_id = pick_best_netease_song(&body, q)?;
    let lyric_url =
        format!("https://music.163.com/api/song/lyric/v1?id={song_id}&tv=-1&lv=-1&kv=-1&yv=-1");
    let lresp = crate::http::https_get(&lyric_url, &headers).ok()?;
    if !(200..300).contains(&lresp.status) {
        return None;
    }
    let lbody = String::from_utf8_lossy(&lresp.body);
    if let Some(yrc_section) = json_get_object(&lbody, "yrc")
        && let Some(yrc) = json_get_string(yrc_section, "lyric")
    {
        let lines = parse_yrc(&yrc);
        if !lines.is_empty() {
            return Some(finalize_payload("netease-yrc", lines));
        }
    }
    if let Some(lrc_section) = json_get_object(&lbody, "lrc")
        && let Some(lrc) = json_get_string(lrc_section, "lyric")
    {
        let lines = parse_lrc(&lrc);
        if !lines.is_empty() {
            return Some(finalize_payload("netease-lrc", lines));
        }
    }
    None
}

fn finalize_payload(source: &str, mut lines: Vec<LyricLine>) -> LyricsPayload {
    for i in 0..lines.len() {
        if lines[i].end_ms <= lines[i].start_ms {
            let next_start = lines
                .get(i + 1)
                .map(|l| l.start_ms)
                .unwrap_or(lines[i].start_ms + 4000);
            lines[i].end_ms = next_start.max(lines[i].start_ms + 500);
        }
        if lines[i].romanized.is_none() {
            lines[i].romanized = crate::romanize::romanize_line(&lines[i].text);
        }
    }
    let word_synced = lines.iter().any(|l| !l.words.is_empty());
    let synced = !lines.is_empty();
    LyricsPayload {
        track_key: String::new(),
        source: source.to_string(),
        synced,
        word_synced,
        offset_ms: 0,
        lines,
    }
}

pub fn parse_ttml(xml: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    let mut rest = xml;
    while let Some(p_idx) = rest.find("<p ") {
        rest = &rest[p_idx..];
        let Some(gt) = rest.find('>') else { break };
        let open_tag = &rest[..gt];
        let Some(end_p) = rest.find("</p>") else {
            break;
        };
        let inner = &rest[gt + 1..end_p];
        rest = &rest[end_p + 4..];

        let line_begin = xml_attr(open_tag, "begin").and_then(parse_timestamp_ms);
        let line_end = xml_attr(open_tag, "end").and_then(parse_timestamp_ms);
        let Some(start_ms) = line_begin else {
            continue;
        };

        let mut words = Vec::new();
        let mut full_text = String::new();
        let mut inner_rest = inner;
        while let Some(sp_idx) = inner_rest.find("<span ") {
            let prefix = decode_xml_entities(&inner_rest[..sp_idx]);
            if !prefix.is_empty() {
                if let Some(last_w) = words.last_mut() {
                    let prev_w: &mut LyricWord = last_w;
                    prev_w.text.push_str(&prefix);
                }
                full_text.push_str(&prefix);
            }
            inner_rest = &inner_rest[sp_idx..];
            let Some(sgt) = inner_rest.find('>') else {
                break;
            };
            let s_open = &inner_rest[..sgt];
            let Some(send) = inner_rest.find("</span>") else {
                break;
            };
            let span_body = strip_tags(&inner_rest[sgt + 1..send]);
            let decoded_word = decode_xml_entities(&span_body);
            inner_rest = &inner_rest[send + 7..];

            let wb = xml_attr(s_open, "begin").and_then(parse_timestamp_ms);
            let we = xml_attr(s_open, "end").and_then(parse_timestamp_ms);
            if let Some(ws) = wb
                && !decoded_word.is_empty()
            {
                let wed = we.unwrap_or(ws + 300).max(ws);
                words.push(LyricWord {
                    start_ms: ws,
                    end_ms: wed,
                    text: decoded_word.clone(),
                });
            }
            full_text.push_str(&decoded_word);
        }
        let tail = decode_xml_entities(&strip_tags(inner_rest));
        if !tail.is_empty() {
            if let Some(last_w) = words.last_mut() {
                last_w.text.push_str(&tail);
            }
            full_text.push_str(&tail);
        }
        let text = full_text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let end_ms = line_end
            .or_else(|| words.last().map(|w| w.end_ms))
            .unwrap_or(start_ms + 3000)
            .max(start_ms);
        lines.push(LyricLine {
            start_ms,
            end_ms,
            romanized: crate::romanize::romanize_line(&text),
            text,
            words,
        });
    }
    lines.sort_by_key(|l| l.start_ms);
    lines
}

/// Parses NetEase YRC word-synced format: `[lineStart,lineDur](wordStart,wordDur,0)word`
pub fn parse_yrc(raw: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Some(rb) = trimmed.find(']') else {
            continue;
        };
        let hdr = &trimmed[1..rb];
        let Some((ls_s, ld_s)) = hdr.split_once(',') else {
            continue;
        };
        let (Ok(start_ms), Ok(dur_ms)) = (ls_s.trim().parse::<i64>(), ld_s.trim().parse::<i64>())
        else {
            continue;
        };
        let mut rest = &trimmed[rb + 1..];
        let mut words = Vec::new();
        let mut text = String::new();
        while let Some(lp) = rest.find('(') {
            let Some(rp) = rest[lp..].find(')') else {
                break;
            };
            let meta = &rest[lp + 1..lp + rp];
            let mut mparts = meta.split(',');
            let ws = mparts.next().and_then(|s| s.trim().parse::<i64>().ok());
            let wd = mparts.next().and_then(|s| s.trim().parse::<i64>().ok());
            let after = &rest[lp + rp + 1..];
            let next_lp = after.find('(').unwrap_or(after.len());
            let wtext = &after[..next_lp];
            rest = &after[next_lp..];
            if let (Some(w_start), Some(w_dur)) = (ws, wd)
                && !wtext.is_empty()
            {
                words.push(LyricWord {
                    start_ms: w_start,
                    end_ms: w_start + w_dur.max(0),
                    text: wtext.to_string(),
                });
            }
            text.push_str(wtext);
        }
        let clean = text.trim().to_string();
        if clean.is_empty() {
            continue;
        }
        lines.push(LyricLine {
            start_ms,
            end_ms: start_ms + dur_ms.max(500),
            romanized: crate::romanize::romanize_line(&clean),
            text: clean,
            words,
        });
    }
    lines.sort_by_key(|l| l.start_ms);
    lines
}

/// Parses standard `[mm:ss.xx]text` and enhanced LRC `[mm:ss.xx]<mm:ss.xx>word`.
pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        if !rest.starts_with('[') {
            continue;
        }
        let mut stamps = Vec::new();
        while rest.starts_with('[') {
            let Some(rb) = rest.find(']') else { break };
            let tag = &rest[1..rb];
            if let Some(ms) = parse_timestamp_ms(tag) {
                stamps.push(ms);
                rest = rest[rb + 1..].trim_start();
            } else {
                // Metadata tag like [ar:...] or [ti:...]
                stamps.clear();
                break;
            }
        }
        if stamps.is_empty() {
            continue;
        }
        let (clean_text, words) = parse_enhanced_lrc_words(rest);
        if clean_text.is_empty() {
            continue;
        }
        for start_ms in stamps {
            let mut line_words = words.clone();
            if line_words.is_empty() {
                // No inline word tags: word-list stays empty (line-synced).
            } else {
                for idx in 0..line_words.len() {
                    if line_words[idx].end_ms <= line_words[idx].start_ms {
                        let next_s = line_words
                            .get(idx + 1)
                            .map(|w| w.start_ms)
                            .unwrap_or(line_words[idx].start_ms + 500);
                        line_words[idx].end_ms = next_s.max(line_words[idx].start_ms + 100);
                    }
                }
            }
            lines.push(LyricLine {
                start_ms,
                end_ms: 0,
                romanized: crate::romanize::romanize_line(&clean_text),
                text: clean_text.clone(),
                words: line_words,
            });
        }
    }
    lines.sort_by_key(|l| l.start_ms);
    for i in 0..lines.len() {
        let next_start = lines
            .get(i + 1)
            .map(|l| l.start_ms)
            .unwrap_or(lines[i].start_ms + 4000);
        lines[i].end_ms = next_start.max(lines[i].start_ms + 500);
    }
    lines
}

fn parse_enhanced_lrc_words(mut body: &str) -> (String, Vec<LyricWord>) {
    if !body.contains('<') {
        return (body.trim().to_string(), Vec::new());
    }
    let mut clean = String::new();
    let mut words = Vec::new();
    while let Some(lt) = body.find('<') {
        clean.push_str(&body[..lt]);
        let after_lt = &body[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            clean.push_str(&body[lt..]);
            body = "";
            break;
        };
        let ts_tag = &after_lt[..gt];
        let after_gt = &after_lt[gt + 1..];
        let next_lt = after_gt.find('<').unwrap_or(after_gt.len());
        let seg = &after_gt[..next_lt];
        if let Some(ms) = parse_timestamp_ms(ts_tag) {
            if !seg.is_empty() {
                words.push(LyricWord {
                    start_ms: ms,
                    end_ms: ms,
                    text: seg.to_string(),
                });
            }
            clean.push_str(seg);
        } else {
            clean.push('<');
            clean.push_str(ts_tag);
            clean.push('>');
            clean.push_str(seg);
        }
        body = &after_gt[next_lt..];
    }
    clean.push_str(body);
    (clean.trim().to_string(), words)
}

fn parse_plain(raw: &str) -> Vec<LyricLine> {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|text| LyricLine {
            start_ms: 0,
            end_ms: 0,
            romanized: crate::romanize::romanize_line(text),
            text: text.to_string(),
            words: Vec::new(),
        })
        .collect()
}

pub fn parse_timestamp_ms(raw: &str) -> Option<i64> {
    let t = raw.trim();
    if let Some(sec_str) = t.strip_suffix('s') {
        let secs: f64 = sec_str.trim().parse().ok()?;
        return Some((secs * 1000.0).round() as i64);
    }
    let parts: Vec<&str> = t.split(':').collect();
    match parts.as_slice() {
        [mm, ss] => {
            let m: i64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            Some(m * 60_000 + (s * 1000.0).round() as i64)
        }
        [hh, mm, ss] => {
            let h: i64 = hh.parse().ok()?;
            let m: i64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            Some(h * 3_600_000 + m * 60_000 + (s * 1000.0).round() as i64)
        }
        _ => None,
    }
}

fn xml_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let idx = tag.find(&needle)?;
    let rest = &tag[idx + needle.len()..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_xml_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
}

fn normalize_title(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let cut = lower
        .split(" - ")
        .next()
        .unwrap_or(&lower)
        .split('(')
        .next()
        .unwrap_or(&lower);
    cut.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_artist(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn version_qualifiers(s: &str) -> BTreeSet<&'static str> {
    let low = s.to_ascii_lowercase();
    let mut set = BTreeSet::new();
    for kw in [
        "live",
        "acoustic",
        "remix",
        "instrumental",
        "karaoke",
        "sped up",
        "slowed",
        "demo",
        "cover",
    ] {
        if low.contains(kw) {
            set.insert(kw);
        }
    }
    set
}

pub fn tracks_match(
    q: &LyricsQuery,
    cand_title: &str,
    cand_artist: &str,
    cand_dur_ms: i64,
) -> bool {
    if version_qualifiers(&q.title) != version_qualifiers(cand_title) {
        return false;
    }
    if q.duration_ms > 0 && cand_dur_ms > 0 && (q.duration_ms - cand_dur_ms).abs() > 5000 {
        return false;
    }
    let qt = normalize_title(&q.title);
    let ct = normalize_title(cand_title);
    if qt.is_empty() || ct.is_empty() || (!ct.contains(&qt) && !qt.contains(&ct)) {
        return false;
    }
    let qa = normalize_artist(&q.artist);
    let ca = normalize_artist(cand_artist);
    if !qa.is_empty() && !ca.is_empty() {
        let first_qa = qa.split(',').next().unwrap_or(&qa).trim();
        return ca.contains(first_qa) || qa.contains(&ca);
    }
    true
}

fn pick_best_itunes_track(json: &str, q: &LyricsQuery) -> Option<String> {
    for obj in json_array_objects(json) {
        let title = json_get_string(obj, "trackName").unwrap_or_default();
        let artist = json_get_string(obj, "artistName").unwrap_or_default();
        let dur_ms = json_get_i64(obj, "trackTimeMillis").unwrap_or(0);
        if tracks_match(q, &title, &artist, dur_ms)
            && let Some(id) = json_get_i64(obj, "trackId")
        {
            return Some(id.to_string());
        }
    }
    None
}

fn pick_best_netease_song(json: &str, q: &LyricsQuery) -> Option<i64> {
    for obj in json_array_objects(json) {
        let title = json_get_string(obj, "name").unwrap_or_default();
        let dur_ms = json_get_i64(obj, "dt").unwrap_or(0);
        // NetEase song objects nest artist names under `ar:[{name:...}]`
        let artist = json_get_string(obj, "name") // fallback if inner ar array exists
            .unwrap_or_default();
        if let Some(id) = json_get_i64(obj, "id") {
            let ar_slice = json_get_array(obj, "ar").unwrap_or(obj);
            let first_artist = json_get_string(ar_slice, "name").unwrap_or(artist);
            if tracks_match(q, &title, &first_artist, dur_ms) {
                return Some(id);
            }
        }
    }
    None
}

fn serialize_disk_cache(payload: Option<&LyricsPayload>, now_unix: i64) -> String {
    let Some(p) = payload else {
        return format!("NONE\t{now_unix}\n");
    };
    let mut out = format!(
        "OK\t{now_unix}\t{}\t{}\t{}\n",
        p.source, p.synced as u8, p.word_synced as u8
    );
    for l in &p.lines {
        let clean = l.text.replace(['\t', '\r', '\n'], " ");
        let words_enc: Vec<String> = l
            .words
            .iter()
            .map(|w| {
                format!(
                    "{},{},{}",
                    w.start_ms,
                    w.end_ms,
                    hex_encode(w.text.as_bytes())
                )
            })
            .collect();
        out.push_str(&format!(
            "L\t{}\t{}\t{}\t{}\n",
            l.start_ms,
            l.end_ms,
            clean,
            words_enc.join(";")
        ));
    }
    out
}

fn parse_disk_cache(
    raw: &str,
    track_key: &str,
    offset_ms: i64,
    now_unix: i64,
) -> Option<Option<LyricsPayload>> {
    let mut lines_iter = raw.lines();
    let header = lines_iter.next()?;
    let hparts: Vec<&str> = header.split('\t').collect();
    match hparts.as_slice() {
        ["NONE", ts_s] => {
            let ts = ts_s.parse::<i64>().ok()?;
            if now_unix.saturating_sub(ts) < NEGATIVE_CACHE_SECS {
                return Some(None);
            }
            None
        }
        ["OK", ts_s, source, synced_s, word_s] => {
            let ts = ts_s.parse::<i64>().ok()?;
            if now_unix.saturating_sub(ts) >= POSITIVE_CACHE_SECS {
                return None;
            }
            let mut lines = Vec::new();
            for l in lines_iter {
                let lp: Vec<&str> = l.split('\t').collect();
                if lp.len() >= 5
                    && lp[0] == "L"
                    && let (Ok(start_ms), Ok(end_ms)) = (lp[1].parse::<i64>(), lp[2].parse::<i64>())
                {
                    let text = lp[3].to_string();
                    let mut words = Vec::new();
                    if !lp[4].is_empty() {
                        for wpart in lp[4].split(';') {
                            let wp: Vec<&str> = wpart.split(',').collect();
                            if wp.len() == 3
                                && let (Ok(ws), Ok(we), Some(bytes)) = (
                                    wp[0].parse::<i64>(),
                                    wp[1].parse::<i64>(),
                                    hex_decode(wp[2]),
                                )
                            {
                                words.push(LyricWord {
                                    start_ms: ws,
                                    end_ms: we,
                                    text: String::from_utf8_lossy(&bytes).into_owned(),
                                });
                            }
                        }
                    }
                    lines.push(LyricLine {
                        start_ms,
                        end_ms,
                        romanized: crate::romanize::romanize_line(&text),
                        text,
                        words,
                    });
                }
            }
            Some(Some(LyricsPayload {
                track_key: track_key.to_string(),
                source: (*source).to_string(),
                synced: *synced_s == "1",
                word_synced: *word_s == "1",
                offset_ms,
                lines,
            }))
        }
        _ => None,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn hex_decode(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(s, 16).ok()?);
    }
    Some(out)
}

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in data {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

// --- Lightweight zero-dependency JSON field extractors ---

fn json_get_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut pos = 0usize;
    while let Some(idx) = json[pos..].find(&needle) {
        let after_key = &json[pos + idx + needle.len()..];
        let trimmed = after_key.trim_start();
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let val_trim = after_colon.trim_start();
            if let Some(after_quote) = val_trim.strip_prefix('"') {
                return Some(unescape_json_str(after_quote));
            }
        }
        pos += idx + needle.len();
    }
    None
}

fn json_get_i64(json: &str, key: &str) -> Option<i64> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let after = json[idx + needle.len()..].trim_start().strip_prefix(':')?;
    let val = after.trim_start();
    let num_str: String = val
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    num_str.parse().ok()
}

fn json_get_f64(json: &str, key: &str) -> Option<f64> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let after = json[idx + needle.len()..].trim_start().strip_prefix(':')?;
    let val = after.trim_start();
    let num_str: String = val
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '.')
        .collect();
    num_str.parse().ok()
}

fn json_get_object<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let after = json[idx + needle.len()..].trim_start().strip_prefix(':')?;
    let trimmed = after.trim_start();
    if !trimmed.starts_with('{') {
        return None;
    }
    matching_span(trimmed, b'{', b'}')
}

fn json_get_array<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let after = json[idx + needle.len()..].trim_start().strip_prefix(':')?;
    let trimmed = after.trim_start();
    if !trimmed.starts_with('[') {
        return None;
    }
    matching_span(trimmed, b'[', b']')
}

fn json_array_objects(json: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let mut in_str = false;
    let mut escape = false;
    let mut depth = 0usize;
    let mut obj_start = None;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if depth == 0 {
                    obj_start = Some(i);
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(st) = obj_start.take()
                {
                    out.push(&json[st..=i]);
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn matching_span(s: &str, open: u8, close: u8) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escape = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        if b == b'"' {
            in_str = true;
        } else if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(&s[..=i]);
            }
        }
    }
    None
}

fn unescape_json_str(after_open_quote: &str) -> String {
    let mut out = String::new();
    let mut chars = after_open_quote.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => break,
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let h: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u16::from_str_radix(&h, 16)
                        && let Some(decoded) = char::from_u32(u32::from(code))
                    {
                        out.push(decoded);
                    }
                }
                Some(other) => out.push(other),
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ttml_with_word_spans_and_romanizes_hangul() {
        let ttml = r#"
<tt><body><div>
<p begin="00:10.000" end="00:13.500"><span begin="00:10.000" end="00:11.000">Hello</span> <span begin="00:11.200" end="00:13.500">world</span></p>
<p begin="14.0s" end="16.0s"><span>안녕하세요</span></p>
</div></body></tt>
"#;
        let lines = parse_ttml(ttml);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].start_ms, 10_000);
        assert_eq!(lines[0].words.len(), 2);
        assert_eq!(lines[0].words[0].text, "Hello ");
        assert_eq!(lines[0].words[1].text, "world");
        assert_eq!(lines[1].start_ms, 14_000);
        assert_eq!(lines[1].romanized.as_deref(), Some("annyeonghaseyo"));
    }

    #[test]
    fn parses_yrc_and_enhanced_lrc() {
        let yrc = "[1000,2000](1000,500,0)Good (1500,800,0)morning\n";
        let ylines = parse_yrc(yrc);
        assert_eq!(ylines.len(), 1);
        assert_eq!(ylines[0].words.len(), 2);
        assert_eq!(ylines[0].words[1].start_ms, 1500);
        assert_eq!(ylines[0].text, "Good morning");

        let lrc = "[00:05.00]<00:05.00>Time <00:05.50>flies\n[00:10.00]Next line\n";
        let llines = parse_lrc(lrc);
        assert_eq!(llines.len(), 2);
        assert_eq!(llines[0].words.len(), 2);
        assert_eq!(llines[0].end_ms, 10_000);
    }

    #[test]
    fn rejects_version_mismatches_and_roundtrips_cache() {
        let q = LyricsQuery {
            track_id: "track123".into(),
            title: "Midnight City".into(),
            artist: "M83".into(),
            album: "Hurry Up".into(),
            duration_ms: 243_000,
        };
        assert!(tracks_match(&q, "Midnight City", "M83", 244_000));
        assert!(!tracks_match(&q, "Midnight City (Live)", "M83", 243_000));
        assert!(!tracks_match(&q, "Midnight City", "M83", 260_000));

        let payload = finalize_payload("test", parse_lrc("[00:01.00]Line one"));
        let disk = serialize_disk_cache(Some(&payload), 1_000);
        let loaded = parse_disk_cache(&disk, "track123", -250, 2_000)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.source, "test");
        assert_eq!(loaded.offset_ms, -250);
        assert_eq!(loaded.lines[0].text, "Line one");
    }
}
