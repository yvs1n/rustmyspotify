// Coordinates RustMySpotify Tier 2 features cleanly outside `main.rs`:
// Discord RPC, Customizable Global Hotkeys, AI Blocklist & 30d Snooze,
// Keyless Word-by-Word Lyrics, Listening Stats, Smart Toasts, and Mini Player.

use crate::content_filter::ContentFilter;
use crate::discord_rpc::{DiscordActivity, DiscordRpc};
use crate::hotkeys::{HotkeyAction, HotkeyMap, HotkeyScope};
use crate::ipc::IpcCommand;
use crate::lyrics::{self, LyricsPayload, LyricsQuery, OffsetStore};
use crate::mini_player::{self, MiniMode};
use crate::notifications::SmartToastController;
use crate::scripts;
use crate::state::{AppSettings, unix_now_secs};
use crate::stats::{self, ActiveTrack, ListenTracker};
use std::path::PathBuf;
use std::time::Instant;
use tao::dpi::LogicalSize;
use tao::event::WindowEvent;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowId};
use wry::{WebView, WebViewBuilder};

#[derive(Debug, Clone)]
pub struct TrackSnapshot {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    pub pos_ms: i64,
    pub dur_ms: i64,
    pub playing: bool,
    pub is_ad: bool,
    pub artist_ids: Vec<String>,
    pub updated_at: Instant,
}

impl TrackSnapshot {
    pub fn track_key(&self) -> String {
        if !self.track_id.is_empty() {
            return self.track_id.clone();
        }
        format!("{}|{}", self.title, self.artist)
    }

    pub fn interpolated_pos_ms(&self) -> i64 {
        if !self.playing {
            return self.pos_ms;
        }
        let elapsed = self.updated_at.elapsed().as_millis() as i64;
        let est = self.pos_ms.saturating_add(elapsed);
        if self.dur_ms > 0 {
            est.min(self.dur_ms)
        } else {
            est
        }
    }

    pub fn permille(&self) -> Option<u16> {
        if self.dur_ms <= 0 || self.is_ad {
            return None;
        }
        let ratio = (self.interpolated_pos_ms() * 1000) / self.dur_ms;
        Some(ratio.clamp(0, 1000) as u16)
    }
}

pub struct MiniPlayerHandle {
    pub window: Window,
    pub webview: WebView,
}

#[derive(Debug)]
pub enum Tier2Event {
    Heartbeat,
    FilterRefreshed(ContentFilter),
    LyricsFetched {
        track_key: String,
        payload: Option<LyricsPayload>,
    },
    MiniIpc(String),
}

pub struct Tier2Coordinator {
    hotkeys_path: PathBuf,
    ai_cache_path: PathBuf,
    user_filter_path: PathBuf,
    offsets_path: PathBuf,
    lyrics_dir: PathBuf,
    stats_path: PathBuf,

    discord: DiscordRpc,
    pub hotkeys: HotkeyMap,
    pub filter: ContentFilter,
    offsets: OffsetStore,
    tracker: ListenTracker,
    pub toasts: SmartToastController,

    pub current_track: Option<TrackSnapshot>,
    active_lyrics: Option<LyricsPayload>,
    last_private_active: bool,
    last_mini_script: String,
    mini: Option<MiniPlayerHandle>,
}

impl Tier2Coordinator {
    pub fn new<U: Send + 'static>(
        data_dir: PathBuf,
        settings: &AppSettings,
        main_hwnd: isize,
        proxy: EventLoopProxy<U>,
        map_event: fn(Tier2Event) -> U,
    ) -> Self {
        let hotkeys_path = data_dir.join("hotkeys.cfg");
        let ai_cache_path = data_dir.join("ai-artists.cache");
        let user_filter_path = data_dir.join("content-filters.cfg");
        let offsets_path = data_dir.join("lyrics-offsets.cfg");
        let lyrics_dir = data_dir.join("lyrics");
        let stats_path = data_dir.join("stats.tsv");

        let now = unix_now_secs();
        let hotkeys = HotkeyMap::load(&hotkeys_path);
        crate::win_shell::sync_global_hotkeys(main_hwnd, &hotkeys.active_global_win32_bindings());

        let mut filter = ContentFilter::load(&ai_cache_path, &user_filter_path);
        if filter.prune_expired_snoozes(now) {
            filter.save_user(&user_filter_path);
        }
        if filter.needs_refresh(now) {
            let mut bg_filter = filter.clone();
            let cache_out = ai_cache_path.clone();
            let p_clone = proxy.clone();
            std::thread::Builder::new()
                .name("rms-ai-filter-refresh".into())
                .spawn(move || {
                    let ts = unix_now_secs();
                    if bg_filter.refresh_from_network(ts) {
                        bg_filter.save_cache(&cache_out);
                        let _ =
                            p_clone.send_event(map_event(Tier2Event::FilterRefreshed(bg_filter)));
                    }
                })
                .ok();
        }

        let offsets = OffsetStore::load(&offsets_path);
        let toasts = SmartToastController::new(data_dir.join("cache"));

        let discord = DiscordRpc::new();
        let priv_active = settings.is_private_session_active(now);
        sync_discord_client(&discord, settings, priv_active);

        // 1s heartbeat for Smart Toast debouncing & Private Session auto-expiry
        std::thread::Builder::new()
            .name("rms-tier2-heartbeat".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    if proxy.send_event(map_event(Tier2Event::Heartbeat)).is_err() {
                        break;
                    }
                }
            })
            .ok();

        Self {
            hotkeys_path,
            ai_cache_path,
            user_filter_path,
            offsets_path,
            lyrics_dir,
            stats_path,
            discord,
            hotkeys,
            filter,
            offsets,
            tracker: ListenTracker::new(),
            toasts,
            current_track: None,
            active_lyrics: None,
            last_private_active: priv_active,
            last_mini_script: String::new(),
            mini: None,
        }
    }

    pub fn mini_window_id(&self) -> Option<WindowId> {
        self.mini.as_ref().map(|m| m.window.id())
    }

    pub fn mini_hwnd_raw(&self) -> Option<isize> {
        self.mini
            .as_ref()
            .map(|m| mini_player::window_hwnd_raw(&m.window))
    }

    pub fn sync_bridge(&self, webview: &WebView, settings: &AppSettings) {
        let now = unix_now_secs();
        let priv_active = settings.is_private_session_active(now);
        let priv_mins = settings.private_session_remaining_mins(now);
        let has_id = settings.effective_discord_client_id().is_some();
        let d_stats = self.discord.stats();
        let hk_json = self.hotkeys.to_json();
        let flt_json = self.filter.to_bridge_json(settings.ai_filter_mode, now);

        let js = scripts::build_tier2_sync_script(
            priv_active,
            priv_mins,
            settings.discord_rpc_enabled,
            has_id,
            d_stats.connected,
            settings.song_toasts_enabled,
            settings.lyrics_romanize,
            self.mini.is_some(),
            &settings.mini_player_mode,
            &hk_json,
            &flt_json,
        );
        let _ = webview.evaluate_script(&js);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_event<U: Send + 'static>(
        &mut self,
        ev: Tier2Event,
        webview: &WebView,
        settings: &mut AppSettings,
        app_cfg_path: &std::path::Path,
        main_hwnd: isize,
        proxy: &EventLoopProxy<U>,
        map_event: fn(Tier2Event) -> U,
    ) {
        match ev {
            Tier2Event::Heartbeat => {
                let now = unix_now_secs();
                let priv_active = settings.is_private_session_active(now);
                if self.last_private_active && !priv_active {
                    settings.stop_private_session();
                    settings.save(app_cfg_path);
                    sync_discord_client(&self.discord, settings, false);
                    self.update_discord_activity(settings, false);
                    self.sync_bridge(webview, settings);
                    let _ = webview.evaluate_script(&scripts::build_toast_script(
                        "Private Session expired (6h)",
                    ));
                }
                self.last_private_active = priv_active;

                let (is_ad, is_playing) = self
                    .current_track
                    .as_ref()
                    .map(|t| (t.is_ad, t.playing))
                    .unwrap_or((false, false));
                self.toasts.poll(
                    settings.song_toasts_enabled,
                    is_ad,
                    is_playing,
                    main_hwnd,
                    self.mini_hwnd_raw(),
                );
                self.sync_mini_player(settings);
            }
            Tier2Event::FilterRefreshed(next_filter) => {
                let now = unix_now_secs();
                self.filter.ai_artist_ids = next_filter.ai_artist_ids;
                self.filter.etag_cennox = next_filter.etag_cennox;
                self.filter.etag_loved = next_filter.etag_loved;
                self.filter.last_refresh_unix = next_filter.last_refresh_unix;
                let _ = self.filter.prune_expired_snoozes(now);
                self.filter.save_cache(&self.ai_cache_path);
                self.sync_bridge(webview, settings);
            }
            Tier2Event::LyricsFetched { track_key, payload } => {
                if self
                    .current_track
                    .as_ref()
                    .is_some_and(|t| t.track_key() == track_key)
                {
                    let json = payload
                        .as_ref()
                        .map(|p| p.to_json(settings.lyrics_romanize));
                    self.active_lyrics = payload;
                    let js = scripts::build_lyrics_push_script(json.as_deref(), &track_key, false);
                    let _ = webview.evaluate_script(&js);
                    self.sync_mini_player(settings);
                }
            }
            Tier2Event::MiniIpc(raw) => {
                if let Ok(cmd) = raw.parse::<IpcCommand>() {
                    match cmd {
                        IpcCommand::MiniReady => {
                            self.last_mini_script.clear();
                            self.sync_mini_player(settings);
                        }
                        IpcCommand::MiniDrag => {
                            if let Some(m) = &self.mini {
                                let _ = m.window.drag_window();
                            }
                        }
                        IpcCommand::KbdPlayPause => {
                            self.toasts.note_media_control();
                            let _ = webview.evaluate_script("window.__rmsPlayPause?.();");
                        }
                        IpcCommand::KbdNext => {
                            self.toasts.note_media_control();
                            let _ = webview.evaluate_script("window.__rmsNextTrack?.();");
                        }
                        IpcCommand::KbdPrev => {
                            self.toasts.note_media_control();
                            let _ = webview.evaluate_script("window.__rmsPrevTrack?.();");
                        }
                        IpcCommand::MiniSeek(p) => {
                            let _ =
                                webview.evaluate_script(&scripts::build_seek_permille_script(p));
                        }
                        IpcCommand::MiniModeSet(mode_str) => {
                            let mode = MiniMode::from_str(&mode_str);
                            settings.mini_player_mode = mode.as_str().to_string();
                            settings.save(app_cfg_path);
                            if let Some(m) = &self.mini {
                                let (lw, lh) = mode.logical_size();
                                m.window.set_inner_size(LogicalSize::new(lw, lh));
                                if let Some(pos) = mini_player::snap_window_position(&m.window) {
                                    settings.mini_player_pos = Some(pos);
                                    settings.save(app_cfg_path);
                                }
                            }
                            self.sync_mini_player(settings);
                            self.sync_bridge(webview, settings);
                        }
                        IpcCommand::MiniClose => {
                            if let Some(m) = self.mini.take()
                                && let Some(pos) = mini_player::snap_window_position(&m.window)
                            {
                                settings.mini_player_pos = Some(pos);
                                settings.save(app_cfg_path);
                            }
                            self.sync_bridge(webview, settings);
                        }
                        IpcCommand::MiniRestore => {
                            // Caller handles restoring main window visibility
                        }
                        IpcCommand::VolumeDelta(delta) => {
                            let next = (i16::from(settings.app_volume) + delta).clamp(0, 100) as u8;
                            settings.app_volume = next;
                            if next > 0 && settings.app_muted {
                                settings.app_muted = false;
                            }
                            crate::platform::apply_app_volume(
                                settings.app_volume,
                                settings.app_muted,
                            );
                            settings.save(app_cfg_path);
                        }
                        _ => {}
                    }
                }
            }
        }
        let _ = proxy;
        let _ = map_event;
    }

    pub fn handle_mini_window_event(
        &mut self,
        window_id: WindowId,
        event: &WindowEvent,
        webview: &WebView,
        settings: &mut AppSettings,
        app_cfg_path: &std::path::Path,
    ) -> bool {
        let Some(m) = &self.mini else {
            return false;
        };
        if m.window.id() != window_id {
            return false;
        }
        match event {
            WindowEvent::CloseRequested => {
                if let Some(pos) = mini_player::snap_window_position(&m.window) {
                    settings.mini_player_pos = Some(pos);
                    settings.save(app_cfg_path);
                }
                self.mini = None;
                self.sync_bridge(webview, settings);
            }
            WindowEvent::Moved(_) => {
                if let Some(pos) = mini_player::snap_window_position(&m.window) {
                    settings.mini_player_pos = Some(pos);
                    settings.save(app_cfg_path);
                }
            }
            _ => {}
        }
        true
    }

    pub fn toggle_mini_player<U: Send + 'static>(
        &mut self,
        elwt: &EventLoopWindowTarget<U>,
        settings: &mut AppSettings,
        app_cfg_path: &std::path::Path,
        webview: &WebView,
        proxy: &EventLoopProxy<U>,
        map_event: fn(Tier2Event) -> U,
    ) {
        if let Some(m) = self.mini.take() {
            if let Some(pos) = mini_player::snap_window_position(&m.window) {
                settings.mini_player_pos = Some(pos);
                settings.save(app_cfg_path);
            }
            self.sync_bridge(webview, settings);
            return;
        }
        let mode = MiniMode::from_str(&settings.mini_player_mode);
        let Some(win) = mini_player::build_mini_window(elwt, mode, settings.mini_player_pos) else {
            return;
        };
        let p = proxy.clone();
        let mut wb = WebViewBuilder::new()
            .with_initialization_script(scripts::PLAYER_THEME_JS)
            .with_html(mini_player::MINI_HTML)
            .with_ipc_handler(move |req| {
                let _ = p.send_event(map_event(Tier2Event::MiniIpc(req.body().to_string())));
            });
        #[cfg(target_os = "windows")]
        {
            use wry::WebViewBuilderExtWindows;
            wb = wb.with_additional_browser_args("--disable-features=msSmartScreenProtection");
        }
        let Ok(mini_wv) = mini_player::build_mini_webview(wb, &win).ok_or(()) else {
            return;
        };
        win.set_visible(true);
        self.mini = Some(MiniPlayerHandle {
            window: win,
            webview: mini_wv,
        });
        self.sync_mini_player(settings);
        self.sync_bridge(webview, settings);
    }

    pub fn close_mini_player(
        &mut self,
        settings: &mut AppSettings,
        app_cfg_path: &std::path::Path,
        webview: &WebView,
    ) {
        if let Some(m) = self.mini.take() {
            if let Some(pos) = mini_player::snap_window_position(&m.window) {
                settings.mini_player_pos = Some(pos);
                settings.save(app_cfg_path);
            }
            self.sync_bridge(webview, settings);
        }
    }

    pub fn handle_global_hotkey(&mut self, id: u16, webview: &WebView) -> Option<HotkeyAction> {
        let act = HotkeyAction::from_global_hotkey_id(id)?;
        match act {
            HotkeyAction::PlayPause => {
                self.toasts.note_media_control();
                let _ = webview.evaluate_script(scripts::JS_PLAY_PAUSE);
            }
            HotkeyAction::NextTrack => {
                self.toasts.note_media_control();
                let _ = webview.evaluate_script(scripts::JS_NEXT_TRACK);
            }
            HotkeyAction::PrevTrack => {
                self.toasts.note_media_control();
                let _ = webview.evaluate_script(scripts::JS_PREV_TRACK);
            }
            HotkeyAction::MuteToggle
            | HotkeyAction::VolumeUp
            | HotkeyAction::VolumeDown
            | HotkeyAction::ToggleWindow
            | HotkeyAction::ToggleMiniPlayer
            | HotkeyAction::TogglePrivateSession => {}
            HotkeyAction::ToggleLyrics | HotkeyAction::ToggleCommandPalette => {
                let _ = webview.evaluate_script(&scripts::build_action_trigger_script(act.id()));
            }
        }
        Some(act)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_track_meta<U: Send + 'static>(
        &mut self,
        snap: TrackSnapshot,
        settings: &AppSettings,
        webview: &WebView,
        proxy: &EventLoopProxy<U>,
        map_event: fn(Tier2Event) -> U,
    ) {
        let now_unix = unix_now_secs();
        let priv_active = settings.is_private_session_active(now_unix);
        let verdict = self.filter.evaluate_track(
            settings.ai_filter_mode,
            &snap.track_id,
            &snap.artist_ids,
            now_unix,
        );
        let prev_key = self.current_track.as_ref().map(TrackSnapshot::track_key);
        let next_key = snap.track_key();
        let changed = prev_key.as_deref() != Some(next_key.as_str());

        let active_tr = if snap.title.trim().is_empty() || snap.is_ad {
            None
        } else {
            Some(ActiveTrack {
                track_id: snap.track_id.clone(),
                title: snap.title.clone(),
                artist: snap.artist.clone(),
                album: snap.album.clone(),
            })
        };
        if let Some(rec) = self.tracker.update(
            active_tr,
            snap.playing,
            priv_active || snap.is_ad || verdict.should_hide_or_skip,
            Instant::now(),
            now_unix,
        ) {
            stats::append_record(&self.stats_path, &rec);
        }

        if !verdict.should_hide_or_skip {
            self.toasts.stage_track(
                &next_key,
                &snap.title,
                &snap.artist,
                &snap.album,
                &snap.art_url,
                snap.is_ad,
                snap.playing,
            );
        }

        self.current_track = Some(snap);
        self.update_discord_activity(settings, priv_active || verdict.should_hide_or_skip);

        if changed {
            self.active_lyrics = None;
            let _ = proxy;
            let _ = map_event;
        }
        self.sync_mini_player(settings);
        let _ = webview;
    }

    pub fn spawn_lyrics_fetch<U: Send + 'static>(
        &mut self,
        force_refresh: bool,
        webview: &WebView,
        settings: &AppSettings,
        proxy: &EventLoopProxy<U>,
        map_event: fn(Tier2Event) -> U,
    ) {
        let Some(tr) = &self.current_track else {
            let _ = webview.evaluate_script(&scripts::build_lyrics_push_script(None, "", false));
            return;
        };
        if tr.title.trim().is_empty() || tr.is_ad {
            let _ = webview.evaluate_script(&scripts::build_lyrics_push_script(None, "", false));
            return;
        }
        let q = LyricsQuery {
            track_id: tr.track_id.clone(),
            title: tr.title.clone(),
            artist: tr.artist.clone(),
            album: tr.album.clone(),
            duration_ms: tr.dur_ms,
        };
        let key = tr.track_key();
        let offset_ms = self.offsets.get(&key);
        let lyrics_dir = self.lyrics_dir.clone();
        let p = proxy.clone();
        let _ = webview.evaluate_script(&scripts::build_lyrics_push_script(None, &key, true));
        let _ = settings;
        std::thread::Builder::new()
            .name("rms-lyrics-fetch".into())
            .spawn(move || {
                let mut payload = lyrics::fetch_or_load(
                    &lyrics_dir,
                    &q,
                    offset_ms,
                    unix_now_secs(),
                    force_refresh,
                );
                // The on-disk fallback key is a hash. Consumers use the live
                // track identity even when Spotify has not supplied a URI.
                if let Some(ref mut data) = payload {
                    data.track_key.clone_from(&key);
                }
                let _ = p.send_event(map_event(Tier2Event::LyricsFetched {
                    track_key: key,
                    payload,
                }));
            })
            .ok();
    }

    pub fn push_stats(&self, webview: &WebView) {
        let recs = stats::load_records(&self.stats_path);
        let tz = local_utc_offset_secs();
        let summary = stats::summarize(&recs, unix_now_secs(), tz);
        let _ = webview.evaluate_script(&scripts::build_stats_push_script(&summary.to_json()));
    }

    pub fn adjust_lyrics_offset(
        &mut self,
        delta_ms: i64,
        webview: &WebView,
        settings: &AppSettings,
    ) {
        let Some(tr) = &self.current_track else {
            return;
        };
        let key = tr.track_key();
        let cur = self.offsets.get(&key);
        let next = self.offsets.set(&key, cur + delta_ms);
        self.offsets.save(&self.offsets_path);
        if let Some(ref mut p) = self.active_lyrics
            && p.track_key == key
        {
            p.offset_ms = next;
            let json = p.to_json(settings.lyrics_romanize);
            let _ = webview.evaluate_script(&scripts::build_lyrics_push_script(
                Some(&json),
                &key,
                false,
            ));
        }
    }

    pub fn resync_active_lyrics(&self, webview: &WebView, settings: &AppSettings) {
        if let Some(ref p) = self.active_lyrics {
            let json = p.to_json(settings.lyrics_romanize);
            let _ = webview.evaluate_script(&scripts::build_lyrics_push_script(
                Some(&json),
                &p.track_key,
                false,
            ));
        }
    }

    pub fn update_discord_on_settings(&mut self, settings: &AppSettings) {
        let priv_active = settings.is_private_session_active(unix_now_secs());
        self.last_private_active = priv_active;
        sync_discord_client(&self.discord, settings, priv_active);
        self.update_discord_activity(settings, priv_active);
    }

    pub fn set_hotkey(
        &mut self,
        scope_str: &str,
        action_id: &str,
        combo: &str,
        main_hwnd: isize,
    ) -> Result<String, String> {
        let scope = if scope_str.eq_ignore_ascii_case("global") {
            HotkeyScope::Global
        } else {
            HotkeyScope::Local
        };
        let act =
            HotkeyAction::from_id(action_id).ok_or_else(|| "Unknown hotkey action".to_string())?;
        let canon = self
            .hotkeys
            .set(scope, act, combo)
            .map_err(|issue| issue.message())?;
        self.hotkeys.save(&self.hotkeys_path);
        if scope == HotkeyScope::Global {
            crate::win_shell::sync_global_hotkeys(
                main_hwnd,
                &self.hotkeys.active_global_win32_bindings(),
            );
        }
        Ok(canon)
    }

    pub fn reset_hotkeys(&mut self, main_hwnd: isize) {
        self.hotkeys.reset_defaults();
        self.hotkeys.save(&self.hotkeys_path);
        crate::win_shell::sync_global_hotkeys(
            main_hwnd,
            &self.hotkeys.active_global_win32_bindings(),
        );
    }

    pub fn add_snooze(&mut self, kind: &str, id: &str, label: &str) {
        self.filter.add_snooze(kind, id, label, unix_now_secs());
        self.filter.save_user(&self.user_filter_path);
    }

    pub fn remove_snooze(&mut self, kind: &str, id: &str) {
        self.filter.remove_snooze(kind, id);
        self.filter.save_user(&self.user_filter_path);
    }

    pub fn flush_on_exit(&mut self) {
        if let Some(rec) = self.tracker.flush(unix_now_secs()) {
            stats::append_record(&self.stats_path, &rec);
        }
        self.discord.clear();
    }

    fn update_discord_activity(&self, settings: &AppSettings, priv_active: bool) {
        if priv_active || !settings.discord_rpc_enabled {
            self.discord.clear();
            return;
        }
        let Some(tr) = &self.current_track else {
            self.discord.clear();
            return;
        };
        if !tr.playing || tr.is_ad || tr.title.trim().is_empty() {
            self.discord.clear();
            return;
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let pos = tr.interpolated_pos_ms();
        let start_ms = now_ms - pos;
        let end_ms = if tr.dur_ms > pos {
            start_ms + tr.dur_ms
        } else {
            0
        };
        self.discord.set_activity(DiscordActivity {
            title: tr.title.clone(),
            artist: tr.artist.clone(),
            album: tr.album.clone(),
            image_url: tr.art_url.clone(),
            start_unix_ms: start_ms,
            end_unix_ms: end_ms,
        });
    }

    fn sync_mini_player(&mut self, settings: &AppSettings) {
        let Some(ref mini) = self.mini else {
            return;
        };
        let mode = MiniMode::from_str(&settings.mini_player_mode);
        let (title, artist, art_url, playing, permille, pos_ms, key) = match &self.current_track {
            Some(tr) if !tr.is_ad => (
                tr.title.as_str(),
                tr.artist.as_str(),
                tr.art_url.as_str(),
                tr.playing,
                tr.permille(),
                tr.interpolated_pos_ms(),
                tr.track_key(),
            ),
            _ => (
                "Nothing playing",
                "Spotify",
                "",
                false,
                None,
                0,
                String::new(),
            ),
        };
        let lyric = if let Some(ref p) = self.active_lyrics
            && p.synced
            && p.track_key == key
        {
            let adj = pos_ms + p.offset_ms;
            p.lines
                .iter()
                .rfind(|l| l.start_ms <= adj)
                .map(|l| l.text.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let js = mini_player::build_mini_sync_script(
            mode, title, artist, art_url, playing, permille, &lyric,
        );
        if self.last_mini_script != js && mini.webview.evaluate_script(&js).is_ok() {
            self.last_mini_script = js;
        }
    }
}

fn sync_discord_client(discord: &DiscordRpc, settings: &AppSettings, priv_active: bool) {
    if priv_active || !settings.discord_rpc_enabled {
        discord.set_client_id(None);
    } else {
        discord.set_client_id(settings.effective_discord_client_id());
    }
}

#[cfg(target_os = "windows")]
fn local_utc_offset_secs() -> i64 {
    // Win32 TIME_ZONE_INFORMATION Bias is UTC = local + Bias (minutes)
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    let mut tzi = TIME_ZONE_INFORMATION::default();
    let kind = unsafe { GetTimeZoneInformation(&mut tzi) };
    let bias_mins = match kind {
        2 => tzi.Bias + tzi.DaylightBias,
        1 => tzi.Bias + tzi.StandardBias,
        _ => tzi.Bias,
    };
    -i64::from(bias_mins) * 60
}

#[cfg(not(target_os = "windows"))]
fn local_utc_offset_secs() -> i64 {
    0
}
