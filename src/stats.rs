// Local privacy-first listening stats (`stats.tsv`), wall-clock-capped
// >=30s stream accounting, 24x7 activity heatmap, and Wrapped Year Review.
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::time::Instant;

pub const MIN_STREAM_MS: u64 = 30_000;
const MAX_TICK_DELTA_MS: u64 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenRecord {
    pub unix_ts: i64,
    pub track_id: String,
    pub artist: String,
    pub title: String,
    pub album: String,
    pub ms_played: u64,
}

impl ListenRecord {
    fn to_tsv_line(&self) -> String {
        let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ");
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            self.unix_ts,
            clean(&self.track_id),
            clean(&self.artist),
            clean(&self.title),
            clean(&self.album),
            self.ms_played
        )
    }

    fn from_tsv_line(line: &str) -> Option<Self> {
        let p: Vec<&str> = line.split('\t').collect();
        if p.len() < 6 {
            return None;
        }
        Some(Self {
            unix_ts: p[0].trim().parse().ok()?,
            track_id: p[1].trim().to_string(),
            artist: p[2].trim().to_string(),
            title: p[3].trim().to_string(),
            album: p[4].trim().to_string(),
            ms_played: p[5].trim().parse().ok()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTrack {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
}

pub struct ListenTracker {
    current: Option<ActiveTrack>,
    playing: bool,
    accumulated_ms: u64,
    last_tick: Option<Instant>,
}

impl Default for ListenTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ListenTracker {
    pub fn new() -> Self {
        Self {
            current: None,
            playing: false,
            accumulated_ms: 0,
            last_tick: None,
        }
    }

    /// Updates playback state and returns a completed `ListenRecord` whenever
    /// an active track changes (or stops/becomes private/ad) after >= 30s played.
    pub fn update(
        &mut self,
        next: Option<ActiveTrack>,
        is_playing: bool,
        private_or_ad: bool,
        now_inst: Instant,
        now_unix: i64,
    ) -> Option<ListenRecord> {
        let track_changed = self.current != next;
        if self.playing
            && !track_changed
            && !private_or_ad
            && let Some(prev_inst) = self.last_tick
        {
            let dt = now_inst.saturating_duration_since(prev_inst).as_millis() as u64;
            self.accumulated_ms = self
                .accumulated_ms
                .saturating_add(dt.min(MAX_TICK_DELTA_MS));
        }

        let committed = if track_changed || private_or_ad {
            self.take_committed_record(now_unix)
        } else {
            None
        };

        if private_or_ad {
            self.current = next;
            self.playing = false;
            self.accumulated_ms = 0;
            self.last_tick = None;
            return committed;
        }

        if track_changed {
            self.current = next;
            self.accumulated_ms = 0;
        }
        self.playing = is_playing && self.current.is_some();
        self.last_tick = if self.playing { Some(now_inst) } else { None };
        committed
    }

    pub fn flush(&mut self, now_unix: i64) -> Option<ListenRecord> {
        self.take_committed_record(now_unix)
    }

    fn take_committed_record(&mut self, now_unix: i64) -> Option<ListenRecord> {
        let ms = self.accumulated_ms;
        self.accumulated_ms = 0;
        self.last_tick = None;
        if ms < MIN_STREAM_MS {
            return None;
        }
        let tr = self.current.as_ref()?;
        if tr.title.trim().is_empty() {
            return None;
        }
        Some(ListenRecord {
            unix_ts: now_unix,
            track_id: tr.track_id.clone(),
            artist: tr.artist.clone(),
            title: tr.title.clone(),
            album: tr.album.clone(),
            ms_played: ms,
        })
    }
}

pub fn append_record(path: &Path, rec: &ListenRecord) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(rec.to_tsv_line().as_bytes());
    }
}

pub fn load_records(path: &Path) -> Vec<ListenRecord> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(ListenRecord::from_tsv_line)
        .collect()
}

#[derive(Debug, Clone)]
pub struct RankedItem {
    pub name: String,
    pub subtitle: String,
    pub plays: usize,
    pub minutes: u64,
}

#[derive(Debug, Clone)]
pub struct StatsSummary {
    pub year: i32,
    pub total_streams: usize,
    pub total_minutes: u64,
    pub unique_tracks: usize,
    pub unique_artists: usize,
    pub longest_streak_days: usize,
    pub active_days: usize,
    pub top_artists: Vec<RankedItem>,
    pub top_tracks: Vec<RankedItem>,
    pub year_streams: usize,
    pub year_minutes: u64,
    pub year_top_artists: Vec<RankedItem>,
    pub year_top_tracks: Vec<RankedItem>,
    /// 7 weekdays (0=Mon..6=Sun) * 24 hours = 168 buckets (minutes listened)
    pub heatmap_minutes: [u64; 168],
}

pub fn summarize(records: &[ListenRecord], now_unix: i64, tz_offset_secs: i64) -> StatsSummary {
    let (current_year, _, _, _, _) = local_date_time(now_unix, tz_offset_secs);

    let mut total_ms = 0u64;
    let mut year_ms = 0u64;
    let mut year_streams = 0usize;
    let mut unique_tracks = BTreeSet::new();
    let mut unique_artists = BTreeSet::new();
    let mut active_day_nums = BTreeSet::new();
    let mut heatmap_ms = [0u64; 168];

    let mut all_artists: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut all_tracks: BTreeMap<(String, String), (usize, u64)> = BTreeMap::new();
    let mut yr_artists: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut yr_tracks: BTreeMap<(String, String), (usize, u64)> = BTreeMap::new();

    for rec in records {
        total_ms = total_ms.saturating_add(rec.ms_played);
        let tkey = (rec.title.clone(), rec.artist.clone());
        unique_tracks.insert(format!("{}|{}", rec.title, rec.artist));
        if !rec.artist.is_empty() {
            unique_artists.insert(rec.artist.clone());
            let entry = all_artists.entry(rec.artist.clone()).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += rec.ms_played;
        }
        let te = all_tracks.entry(tkey.clone()).or_insert((0, 0));
        te.0 += 1;
        te.1 += rec.ms_played;

        let local_secs = rec.unix_ts + tz_offset_secs;
        let day_num = local_secs.div_euclid(86_400);
        active_day_nums.insert(day_num);
        let (yr, _m, _d, weekday_mon0, hour) = local_date_time(rec.unix_ts, tz_offset_secs);
        let cell = (weekday_mon0 * 24 + hour).min(167);
        heatmap_ms[cell] = heatmap_ms[cell].saturating_add(rec.ms_played);

        if yr == current_year {
            year_streams += 1;
            year_ms = year_ms.saturating_add(rec.ms_played);
            if !rec.artist.is_empty() {
                let ye = yr_artists.entry(rec.artist.clone()).or_insert((0, 0));
                ye.0 += 1;
                ye.1 += rec.ms_played;
            }
            let yte = yr_tracks.entry(tkey).or_insert((0, 0));
            yte.0 += 1;
            yte.1 += rec.ms_played;
        }
    }

    let longest_streak_days = longest_consecutive_streak(&active_day_nums);
    let mut heatmap_minutes = [0u64; 168];
    for i in 0..168 {
        heatmap_minutes[i] = heatmap_ms[i] / 60_000;
    }

    StatsSummary {
        year: current_year,
        total_streams: records.len(),
        total_minutes: total_ms / 60_000,
        unique_tracks: unique_tracks.len(),
        unique_artists: unique_artists.len(),
        longest_streak_days,
        active_days: active_day_nums.len(),
        top_artists: rank_artists(all_artists),
        top_tracks: rank_tracks(all_tracks),
        year_streams,
        year_minutes: year_ms / 60_000,
        year_top_artists: rank_artists(yr_artists),
        year_top_tracks: rank_tracks(yr_tracks),
        heatmap_minutes,
    }
}

impl StatsSummary {
    pub fn to_json(&self) -> String {
        let items_json = |items: &[RankedItem]| -> String {
            let mut out = String::from("[");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&format!(
                    "{{\"name\":{},\"subtitle\":{},\"plays\":{},\"minutes\":{}}}",
                    crate::discord_rpc::json_escape(&item.name),
                    crate::discord_rpc::json_escape(&item.subtitle),
                    item.plays,
                    item.minutes,
                ));
            }
            out.push(']');
            out
        };
        let heat: Vec<String> = self
            .heatmap_minutes
            .iter()
            .map(ToString::to_string)
            .collect();
        format!(
            "{{\"year\":{},\"totalStreams\":{},\"totalMinutes\":{},\"uniqueTracks\":{},\"uniqueArtists\":{},\"longestStreakDays\":{},\"activeDays\":{},\"topArtists\":{},\"topTracks\":{},\"yearStreams\":{},\"yearMinutes\":{},\"yearTopArtists\":{},\"yearTopTracks\":{},\"heatmap\":[{}]}}",
            self.year,
            self.total_streams,
            self.total_minutes,
            self.unique_tracks,
            self.unique_artists,
            self.longest_streak_days,
            self.active_days,
            items_json(&self.top_artists),
            items_json(&self.top_tracks),
            self.year_streams,
            self.year_minutes,
            items_json(&self.year_top_artists),
            items_json(&self.year_top_tracks),
            heat.join(","),
        )
    }
}

fn rank_artists(map: BTreeMap<String, (usize, u64)>) -> Vec<RankedItem> {
    let mut vec: Vec<RankedItem> = map
        .into_iter()
        .map(|(name, (plays, ms))| RankedItem {
            name,
            subtitle: String::new(),
            plays,
            minutes: (ms / 60_000).max(1),
        })
        .collect();
    vec.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.minutes.cmp(&a.minutes)));
    vec.truncate(10);
    vec
}

fn rank_tracks(map: BTreeMap<(String, String), (usize, u64)>) -> Vec<RankedItem> {
    let mut vec: Vec<RankedItem> = map
        .into_iter()
        .map(|((title, artist), (plays, ms))| RankedItem {
            name: title,
            subtitle: artist,
            plays,
            minutes: (ms / 60_000).max(1),
        })
        .collect();
    vec.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.minutes.cmp(&a.minutes)));
    vec.truncate(10);
    vec
}

fn longest_consecutive_streak(days: &BTreeSet<i64>) -> usize {
    let mut best = 0usize;
    let mut cur = 0usize;
    let mut prev: Option<i64> = None;
    for &d in days {
        if prev == Some(d - 1) {
            cur += 1;
        } else {
            cur = 1;
        }
        best = best.max(cur);
        prev = Some(d);
    }
    best
}

/// Converts unix timestamp + tz offset to `(year, month, day, weekday_mon0, hour)`.
pub fn local_date_time(unix_secs: i64, tz_offset_secs: i64) -> (i32, u32, u32, usize, usize) {
    let local = unix_secs + tz_offset_secs;
    let days = local.div_euclid(86_400);
    let secs_of_day = local.rem_euclid(86_400);
    let hour = (secs_of_day / 3600) as usize;
    // 1970-01-01 was Thursday (index 3 when Monday = 0)
    let weekday_mon0 = (days + 3).rem_euclid(7) as usize;

    // Howard Hinnant civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32, weekday_mon0, hour)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_requires_30_seconds_and_skips_private_or_ad() {
        let mut tr = ListenTracker::new();
        let t0 = Instant::now();
        let a = ActiveTrack {
            track_id: "t1".into(),
            title: "Song A".into(),
            artist: "Artist A".into(),
            album: "Album A".into(),
        };
        assert!(
            tr.update(Some(a.clone()), true, false, t0, 1_700_000_000)
                .is_none()
        );
        // Simulate 10 ticks of 4s each (= 40s accumulated, within 5s cap per tick)
        let mut inst = t0;
        for _ in 0..10 {
            inst += std::time::Duration::from_secs(4);
            assert!(
                tr.update(Some(a.clone()), true, false, inst, 1_700_000_040)
                    .is_none()
            );
        }
        // Switch track -> commits Song A (40s)
        let b = ActiveTrack {
            track_id: "t2".into(),
            title: "Song B".into(),
            artist: "Artist B".into(),
            album: "Album B".into(),
        };
        let committed = tr
            .update(Some(b), true, false, inst, 1_700_000_045)
            .unwrap();
        assert_eq!(committed.title, "Song A");
        assert!(committed.ms_played >= 35_000);

        // Private session drops Song B without committing
        inst += std::time::Duration::from_secs(40);
        assert!(tr.update(None, false, true, inst, 1_700_000_090).is_none());
    }

    #[test]
    fn summary_builds_year_review_and_heatmap() {
        let recs = vec![
            ListenRecord {
                unix_ts: 1_735_689_600, // 2025-01-01 00:00:00 UTC (Wednesday)
                track_id: "1".into(),
                artist: "Artist X".into(),
                title: "Track One".into(),
                album: "Alb".into(),
                ms_played: 180_000,
            },
            ListenRecord {
                unix_ts: 1_735_776_000, // 2025-01-02 (Thursday)
                track_id: "1".into(),
                artist: "Artist X".into(),
                title: "Track One".into(),
                album: "Alb".into(),
                ms_played: 120_000,
            },
        ];
        let s = summarize(&recs, 1_735_800_000, 0);
        assert_eq!(s.year, 2025);
        assert_eq!(s.total_streams, 2);
        assert_eq!(s.total_minutes, 5);
        assert_eq!(s.longest_streak_days, 2);
        assert_eq!(s.top_artists[0].name, "Artist X");
        assert_eq!(s.year_top_tracks[0].plays, 2);
        // Wednesday (2) * 24 + 0 = cell 48 has 3 min
        assert_eq!(s.heatmap_minutes[2 * 24], 3);
    }
}
