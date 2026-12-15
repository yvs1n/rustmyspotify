// Smart desktop "Now Playing" song toasts:
//   1.5s track-change debounce, 3s media-key suppression, >=90% visibility check
//   (`win_shell::window_in_view`), SHQueryUserNotificationState fullscreen/DND check,
//   and WinRT ToastNotificationManager delivery on a non-blocking worker thread.
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const TOAST_DEBOUNCE_MS: u64 = 1500;
pub const MEDIA_KEY_SUPPRESS_MS: u64 = 3000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastVerdict {
    Off,
    NotASong,
    Paused,
    Repeat,
    InView,
    MediaKeySuppressed,
    Busy,
    Show,
}

#[derive(Debug, Clone)]
pub struct ToastInput {
    pub enabled: bool,
    pub is_ad: bool,
    pub is_playing: bool,
    pub track_key: String,
    pub last_shown_key: Option<String>,
    pub window_in_view: bool,
    pub media_key_recent: bool,
    pub user_busy: bool,
}

pub fn decide(input: &ToastInput) -> ToastVerdict {
    if !input.enabled {
        return ToastVerdict::Off;
    }
    if input.is_ad || input.track_key.trim().is_empty() {
        return ToastVerdict::NotASong;
    }
    if !input.is_playing {
        return ToastVerdict::Paused;
    }
    if input.last_shown_key.as_deref() == Some(input.track_key.as_str()) {
        return ToastVerdict::Repeat;
    }
    if input.window_in_view {
        return ToastVerdict::InView;
    }
    if input.media_key_recent {
        return ToastVerdict::MediaKeySuppressed;
    }
    if input.user_busy {
        return ToastVerdict::Busy;
    }
    ToastVerdict::Show
}

#[derive(Debug, Clone)]
pub struct SongToastRequest {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub image_url: String,
}

pub struct PendingToast {
    pub track_key: String,
    pub request: SongToastRequest,
    pub ready_at: Instant,
}

pub struct SmartToastController {
    last_shown_key: Option<String>,
    pending: Option<PendingToast>,
    last_media_key_at: Option<Instant>,
    worker_tx: mpsc::Sender<SongToastRequest>,
}

impl SmartToastController {
    pub fn new(cache_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<SongToastRequest>();
        std::thread::Builder::new()
            .name("rms-toast-worker".into())
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    // Coalesce bursty queued requests to only deliver the newest track
                    let mut latest = req;
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    deliver_toast(&cache_dir, &latest);
                }
            })
            .ok();

        Self {
            last_shown_key: None,
            pending: None,
            last_media_key_at: None,
            worker_tx: tx,
        }
    }

    pub fn note_media_control(&mut self) {
        self.last_media_key_at = Some(Instant::now());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_track(
        &mut self,
        track_key: &str,
        title: &str,
        artist: &str,
        album: &str,
        image_url: &str,
        is_ad: bool,
        is_playing: bool,
    ) {
        if is_ad || !is_playing || title.trim().is_empty() || track_key.trim().is_empty() {
            self.pending = None;
            return;
        }
        if self.last_shown_key.as_deref() == Some(track_key) {
            return;
        }
        let changed = self
            .pending
            .as_ref()
            .is_none_or(|p| p.track_key != track_key);
        if changed {
            self.pending = Some(PendingToast {
                track_key: track_key.to_string(),
                request: SongToastRequest {
                    title: title.to_string(),
                    artist: artist.to_string(),
                    album: album.to_string(),
                    image_url: image_url.to_string(),
                },
                ready_at: Instant::now() + Duration::from_millis(TOAST_DEBOUNCE_MS),
            });
        }
    }

    pub fn poll(
        &mut self,
        enabled: bool,
        is_ad: bool,
        is_playing: bool,
        main_hwnd_raw: isize,
        mini_hwnd_raw: Option<isize>,
    ) {
        let Some(ready_at) = self.pending.as_ref().map(|p| p.ready_at) else {
            return;
        };
        let now = Instant::now();
        if now < ready_at {
            return;
        }
        let Some(pending) = self.pending.take() else {
            return;
        };

        let media_recent = self.last_media_key_at.is_some_and(|t| {
            now.saturating_duration_since(t).as_millis() < MEDIA_KEY_SUPPRESS_MS as u128
        });
        let in_view = crate::win_shell::window_in_view(main_hwnd_raw, mini_hwnd_raw);
        let busy = is_user_busy_fullscreen();

        let verdict = decide(&ToastInput {
            enabled,
            is_ad,
            is_playing,
            track_key: pending.track_key.clone(),
            last_shown_key: self.last_shown_key.clone(),
            window_in_view: in_view,
            media_key_recent: media_recent,
            user_busy: busy,
        });

        if verdict == ToastVerdict::Show {
            self.last_shown_key = Some(pending.track_key);
            let _ = self.worker_tx.send(pending.request);
        }
    }
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

pub fn build_toast_xml(req: &SongToastRequest, local_art_path: Option<&PathBuf>) -> String {
    let title = xml_escape(&req.title);
    let artist = xml_escape(&req.artist);
    let album = xml_escape(&req.album);
    let img_tag = if let Some(path) = local_art_path {
        let s = path.to_string_lossy().replace('\\', "/");
        let uri = if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        };
        format!(
            "<image placement=\"appLogoOverride\" hint-crop=\"none\" src=\"{}\" />",
            xml_escape(&uri)
        )
    } else {
        String::new()
    };
    let album_tag = if album.trim().is_empty() {
        String::new()
    } else {
        format!("<text placement=\"attribution\">{album}</text>")
    };
    format!(
        "<toast activationType=\"foreground\" duration=\"short\"><visual><binding template=\"ToastGeneric\">{img_tag}<text>{title}</text><text>{artist}</text>{album_tag}</binding></visual><audio silent=\"true\" /></toast>"
    )
}

#[cfg(target_os = "windows")]
fn is_user_busy_fullscreen() -> bool {
    use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState};
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => state != QUNS_ACCEPTS_NOTIFICATIONS,
        Err(_) => false,
    }
}

#[cfg(not(target_os = "windows"))]
fn is_user_busy_fullscreen() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn deliver_toast(cache_dir: &PathBuf, req: &SongToastRequest) {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;

    let art_path = cache_album_art(cache_dir, &req.image_url);
    let xml_str = build_toast_xml(req, art_path.as_ref());

    let Ok(doc) = XmlDocument::new() else {
        return;
    };
    if doc.LoadXml(&HSTRING::from(xml_str)).is_err() {
        return;
    }
    let Ok(toast) = ToastNotification::CreateToastNotification(&doc) else {
        return;
    };
    let _ = toast.SetTag(&HSTRING::from("now-playing"));
    let _ = toast.SetGroup(&HSTRING::from("playback"));
    let Ok(notifier) = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
        crate::win_shell::APP_USER_MODEL_ID,
    )) else {
        return;
    };
    let _ = notifier.Show(&toast);
}

#[cfg(not(target_os = "windows"))]
fn deliver_toast(_cache_dir: &PathBuf, _req: &SongToastRequest) {}

#[cfg(target_os = "windows")]
fn cache_album_art(cache_dir: &PathBuf, url: &str) -> Option<PathBuf> {
    if !url.starts_with("https://") {
        return None;
    }
    let resp = crate::http::https_get(url, &[]).ok()?;
    if !(200..300).contains(&resp.status)
        || resp.body.is_empty()
        || resp.body.len() > 2 * 1024 * 1024
    {
        return None;
    }
    let _ = std::fs::create_dir_all(cache_dir);
    let path = cache_dir.join("toast-cover.img");
    std::fs::write(&path, &resp.body).ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> ToastInput {
        ToastInput {
            enabled: true,
            is_ad: false,
            is_playing: true,
            track_key: "track-1".into(),
            last_shown_key: None,
            window_in_view: false,
            media_key_recent: false,
            user_busy: false,
        }
    }

    #[test]
    fn decide_enforces_exact_gating_priority() {
        assert_eq!(decide(&base_input()), ToastVerdict::Show);

        let mut i = base_input();
        i.enabled = false;
        assert_eq!(decide(&i), ToastVerdict::Off);

        let mut i = base_input();
        i.is_ad = true;
        assert_eq!(decide(&i), ToastVerdict::NotASong);

        let mut i = base_input();
        i.is_playing = false;
        assert_eq!(decide(&i), ToastVerdict::Paused);

        let mut i = base_input();
        i.last_shown_key = Some("track-1".into());
        assert_eq!(decide(&i), ToastVerdict::Repeat);

        let mut i = base_input();
        i.window_in_view = true;
        assert_eq!(decide(&i), ToastVerdict::InView);

        let mut i = base_input();
        i.media_key_recent = true;
        assert_eq!(decide(&i), ToastVerdict::MediaKeySuppressed);

        let mut i = base_input();
        i.user_busy = true;
        assert_eq!(decide(&i), ToastVerdict::Busy);
    }

    #[test]
    fn builds_escaped_toast_xml() {
        let req = SongToastRequest {
            title: "Rock & Roll".into(),
            artist: "<Artist>".into(),
            album: "Greatest \"Hits\"".into(),
            image_url: String::new(),
        };
        let xml = build_toast_xml(&req, None);
        assert!(xml.contains("Rock &amp; Roll"));
        assert!(xml.contains("&lt;Artist&gt;"));
        assert!(xml.contains("Greatest &quot;Hits&quot;"));
        assert!(xml.contains("<audio silent=\"true\" />"));
    }
}
