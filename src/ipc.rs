use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackKind {
    Bug,
    Feature,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcCommand {
    Retry,
    BarReady,
    BarToggleVol,
    BarDlClick,
    FocusSpotify,
    FocusBar,
    KbdPlayPause,
    KbdNext,
    KbdPrev,
    KbdSeekBack,
    KbdSeekFwd,
    KbdSearch,
    KbdHelp,
    NavBack,
    NavForward,
    DlReady(bool),
    UpdateApply,
    WinDrag,
    WinMinimize,
    WinMaximize,
    WinClose,
    AdSkipped,
    SpotdlDownload(String),
    SpotdlDisable,
    SpotdlToggle,
    StatePlaying,
    StatePaused,
    PlaybackProgress(Option<u16>),
    PlaybackLoading,
    PlaybackError,
    AccountTier(String),
    ShieldToggle,
    MuteToggle,
    VolumeSet(u8),
    VolumeDelta(i16),
    Toast(String),
    OpenFeedback {
        kind: FeedbackKind,
        capture: bool,
    },
    FeedbackCaptureUrl(String),
    FeedbackOpenUrl(String),
    UiReady,
    TrackMeta {
        track_id: String,
        title: String,
        artist: String,
        album: String,
        art_url: String,
        pos_ms: i64,
        dur_ms: i64,
        playing: bool,
        is_ad: bool,
        artist_ids: Vec<String>,
    },
    PrivateToggle,
    DiscordToggle,
    DiscordSetId(String),
    ToastsToggle,
    RomanizeToggle,
    AiFilterCycle,
    SnoozeAdd {
        kind: String,
        id: String,
        label: String,
    },
    SnoozeRemove {
        kind: String,
        id: String,
    },
    HotkeySet {
        scope: String,
        action_id: String,
        combo: String,
    },
    HotkeyReset,
    LyricsFetch(bool),
    LyricsOffsetDelta(i64),
    StatsRequest,
    MiniToggle,
    MiniReady,
    MiniDrag,
    MiniRestore,
    MiniClose,
    MiniModeSet(String),
    MiniSeek(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseIpcError(pub String);

impl std::fmt::Display for ParseIpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown IPC message: {}", self.0)
    }
}

impl std::error::Error for ParseIpcError {}

impl FromStr for IpcCommand {
    type Err = ParseIpcError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let cmd = match raw {
            "retry" => Self::Retry,
            "bar:ready" => Self::BarReady,
            "bar:toggle_vol" => Self::BarToggleVol,
            "bar:dl_click" => Self::BarDlClick,
            "nav:focus_spotify" => Self::FocusSpotify,
            "nav:focus_bar" => Self::FocusBar,
            "kbd:play_pause" => Self::KbdPlayPause,
            "kbd:next" => Self::KbdNext,
            "kbd:prev" => Self::KbdPrev,
            "kbd:seek_back" => Self::KbdSeekBack,
            "kbd:seek_fwd" => Self::KbdSeekFwd,
            "kbd:search" => Self::KbdSearch,
            "kbd:help" => Self::KbdHelp,
            "nav:back" => Self::NavBack,
            "nav:forward" => Self::NavForward,
            "dl:ready:1" => Self::DlReady(true),
            "dl:ready:0" => Self::DlReady(false),
            "update:apply" => Self::UpdateApply,
            "win:drag" => Self::WinDrag,
            "win:minimize" => Self::WinMinimize,
            "win:maximize" => Self::WinMaximize,
            "win:close" => Self::WinClose,
            "ad:skipped" => Self::AdSkipped,
            "spotdl:disable" => Self::SpotdlDisable,
            "spotdl:toggle" => Self::SpotdlToggle,
            "state:playing" => Self::StatePlaying,
            "state:paused" => Self::StatePaused,
            "progress:loading" => Self::PlaybackLoading,
            "progress:error" => Self::PlaybackError,
            "progress:none" => Self::PlaybackProgress(None),
            "account:premium" => Self::AccountTier("premium".to_string()),
            "account:free" => Self::AccountTier("free".to_string()),
            "shield:toggle" => Self::ShieldToggle,
            "mute:toggle" => Self::MuteToggle,
            "open:feedback" => Self::OpenFeedback {
                kind: FeedbackKind::Feature,
                capture: false,
            },
            "feedback:bug" => Self::OpenFeedback {
                kind: FeedbackKind::Bug,
                capture: true,
            },
            "feedback:feature" => Self::OpenFeedback {
                kind: FeedbackKind::Feature,
                capture: false,
            },
            "ui:ready" => Self::UiReady,
            "private:toggle" => Self::PrivateToggle,
            "discord:toggle" => Self::DiscordToggle,
            "toasts:toggle" => Self::ToastsToggle,
            "romanize:toggle" => Self::RomanizeToggle,
            "aifilter:cycle" => Self::AiFilterCycle,
            "hotkey:reset" => Self::HotkeyReset,
            "lyrics:fetch" => Self::LyricsFetch(false),
            "lyrics:refresh" => Self::LyricsFetch(true),
            "stats:request" => Self::StatsRequest,
            "mini:toggle" => Self::MiniToggle,
            "mini:ready" => Self::MiniReady,
            "mini:drag" => Self::MiniDrag,
            "mini:restore" => Self::MiniRestore,
            "mini:close" => Self::MiniClose,
            "mini:prev" => Self::KbdPrev,
            "mini:play_pause" => Self::KbdPlayPause,
            "mini:next" => Self::KbdNext,
            _ => {
                if let Some(rest) = raw.strip_prefix("track:") {
                    let parts: Vec<&str> = rest.split('\t').collect();
                    if parts.len() >= 10 {
                        let artist_ids = parts[9]
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                            .collect();
                        return Ok(Self::TrackMeta {
                            track_id: parts[0].trim().to_string(),
                            title: parts[1].trim().to_string(),
                            artist: parts[2].trim().to_string(),
                            album: parts[3].trim().to_string(),
                            art_url: parts[4].trim().to_string(),
                            pos_ms: parts[5].trim().parse::<i64>().unwrap_or(0).max(0),
                            dur_ms: parts[6].trim().parse::<i64>().unwrap_or(0).max(0),
                            playing: parts[7].trim() == "1",
                            is_ad: parts[8].trim() == "1",
                            artist_ids,
                        });
                    }
                    return Err(ParseIpcError(raw.to_string()));
                }
                if let Some(id) = raw.strip_prefix("discord:set_id:") {
                    return Ok(Self::DiscordSetId(id.trim().to_string()));
                }
                if let Some(rest) = raw.strip_prefix("snooze:artist:") {
                    let (id, label) = rest.split_once('\t').unwrap_or((rest, ""));
                    return Ok(Self::SnoozeAdd {
                        kind: "artist".to_string(),
                        id: id.trim().to_string(),
                        label: label.trim().to_string(),
                    });
                }
                if let Some(rest) = raw.strip_prefix("snooze:track:") {
                    let (id, label) = rest.split_once('\t').unwrap_or((rest, ""));
                    return Ok(Self::SnoozeAdd {
                        kind: "track".to_string(),
                        id: id.trim().to_string(),
                        label: label.trim().to_string(),
                    });
                }
                if let Some(rest) = raw.strip_prefix("snooze:remove:") {
                    let (kind, id) = rest
                        .split_once('\t')
                        .ok_or_else(|| ParseIpcError(raw.to_string()))?;
                    return Ok(Self::SnoozeRemove {
                        kind: kind.trim().to_string(),
                        id: id.trim().to_string(),
                    });
                }
                if let Some(rest) = raw.strip_prefix("hotkey_set:") {
                    let parts: Vec<&str> = rest.splitn(3, '\t').collect();
                    if parts.len() == 3 {
                        return Ok(Self::HotkeySet {
                            scope: parts[0].trim().to_string(),
                            action_id: parts[1].trim().to_string(),
                            combo: parts[2].trim().to_string(),
                        });
                    }
                    return Err(ParseIpcError(raw.to_string()));
                }
                if let Some(delta_str) = raw.strip_prefix("lyrics:offset:") {
                    let delta = delta_str
                        .trim()
                        .parse::<i64>()
                        .map_err(|_| ParseIpcError(raw.to_string()))?;
                    return Ok(Self::LyricsOffsetDelta(delta));
                }
                if let Some(mode) = raw.strip_prefix("mini:mode:") {
                    return Ok(Self::MiniModeSet(mode.trim().to_string()));
                }
                if let Some(delta_str) = raw.strip_prefix("mini:vol_delta:") {
                    let delta = delta_str
                        .trim()
                        .parse::<i16>()
                        .map_err(|_| ParseIpcError(raw.to_string()))?;
                    return Ok(Self::VolumeDelta(delta.clamp(-100, 100)));
                }
                if let Some(p_str) = raw.strip_prefix("mini:seek:") {
                    let p = p_str
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| ParseIpcError(raw.to_string()))?;
                    return Ok(Self::MiniSeek(p.min(1000)));
                }
                if let Some(permille_str) = raw.strip_prefix("progress:") {
                    let p = permille_str
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| ParseIpcError(raw.to_string()))?;
                    return Ok(Self::PlaybackProgress(Some(p.min(1000))));
                }
                if let Some(url) = raw.strip_prefix("spotdl:") {
                    return Ok(Self::SpotdlDownload(url.to_string()));
                }
                if let Some(val_str) = raw.strip_prefix("volume:") {
                    let v = val_str
                        .trim()
                        .parse::<u8>()
                        .map_err(|_| ParseIpcError(raw.to_string()))?;
                    return Ok(Self::VolumeSet(v.min(100)));
                }
                if let Some(delta_str) = raw.strip_prefix("volume_delta:") {
                    let delta = delta_str
                        .trim()
                        .parse::<i16>()
                        .map_err(|_| ParseIpcError(raw.to_string()))?;
                    return Ok(Self::VolumeDelta(delta.clamp(-100, 100)));
                }
                if let Some(msg) = raw.strip_prefix("toast:") {
                    return Ok(Self::Toast(msg.to_string()));
                }
                if let Some(url) = raw.strip_prefix("feedback_capture:") {
                    return Ok(Self::FeedbackCaptureUrl(url.to_string()));
                }
                if let Some(url) = raw.strip_prefix("feedback_open:") {
                    return Ok(Self::FeedbackOpenUrl(url.to_string()));
                }
                return Err(ParseIpcError(raw.to_string()));
            }
        };
        Ok(cmd)
    }
}

fn pct_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn build_github_issue_url(
    kind: FeedbackKind,
    os: &str,
    version: &str,
    tier: &str,
    shield: bool,
    with_screenshot: bool,
) -> String {
    let env = format!(
        "{os}, v{version}, tier={tier}, shield={}",
        if shield { "on" } else { "off" }
    );
    match kind {
        FeedbackKind::Bug => {
            let note = if with_screenshot {
                "_(Window screenshot copied to clipboard — press Ctrl+V below)_"
            } else {
                ""
            };
            format!(
                "https://github.com/yvs1n/rustmyspotify/issues/new?template=bug_report.yml&title={}&summary={}&env={}",
                pct_encode_component("[Bug]: "),
                pct_encode_component(note),
                pct_encode_component(&env),
            )
        }
        FeedbackKind::Feature => format!(
            "https://github.com/yvs1n/rustmyspotify/issues/new?template=feature_request.yml&title={}&solution={}",
            pct_encode_component("[Feature]: "),
            pct_encode_component(&format!("Submitted from RustMySpotify ({env})")),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_static_and_parameterized_commands() {
        assert_eq!("win:close".parse::<IpcCommand>(), Ok(IpcCommand::WinClose));
        assert_eq!(
            "nav:focus_bar".parse::<IpcCommand>(),
            Ok(IpcCommand::FocusBar)
        );
        assert_eq!(
            "volume:150".parse::<IpcCommand>(),
            Ok(IpcCommand::VolumeSet(100))
        );
        assert_eq!(
            "volume_delta:-5".parse::<IpcCommand>(),
            Ok(IpcCommand::VolumeDelta(-5))
        );
        assert_eq!(
            "progress:425".parse::<IpcCommand>(),
            Ok(IpcCommand::PlaybackProgress(Some(425)))
        );
        assert_eq!(
            "progress:none".parse::<IpcCommand>(),
            Ok(IpcCommand::PlaybackProgress(None))
        );
        assert_eq!(
            "spotdl:https://open.spotify.com/track/123".parse::<IpcCommand>(),
            Ok(IpcCommand::SpotdlDownload(
                "https://open.spotify.com/track/123".to_string()
            ))
        );
        assert_eq!(
            "feedback:bug".parse::<IpcCommand>(),
            Ok(IpcCommand::OpenFeedback {
                kind: FeedbackKind::Bug,
                capture: true
            })
        );
        assert_eq!(
            "hotkey_set:global\tplay_pause\tCtrl+Alt+Space".parse::<IpcCommand>(),
            Ok(IpcCommand::HotkeySet {
                scope: "global".to_string(),
                action_id: "play_pause".to_string(),
                combo: "Ctrl+Alt+Space".to_string(),
            })
        );
        assert_eq!(
            "snooze:artist:4Z8W4fKeB5YxbusRsdQVPb\tBot Band".parse::<IpcCommand>(),
            Ok(IpcCommand::SnoozeAdd {
                kind: "artist".to_string(),
                id: "4Z8W4fKeB5YxbusRsdQVPb".to_string(),
                label: "Bot Band".to_string(),
            })
        );
        assert_eq!(
            "mini:seek:750".parse::<IpcCommand>(),
            Ok(IpcCommand::MiniSeek(750))
        );
    }

    #[test]
    fn rejects_unknown_or_invalid_commands() {
        assert!("volume:notanumber".parse::<IpcCommand>().is_err());
        assert!("volume_delta:abc".parse::<IpcCommand>().is_err());
        assert_eq!(
            "progress:loading".parse::<IpcCommand>(),
            Ok(IpcCommand::PlaybackLoading)
        );
        assert_eq!(
            "progress:error".parse::<IpcCommand>(),
            Ok(IpcCommand::PlaybackError)
        );
        assert!("progress:abc".parse::<IpcCommand>().is_err());
        assert!("unknown:action".parse::<IpcCommand>().is_err());
    }

    #[test]
    fn builds_valid_github_issue_urls() {
        let bug = build_github_issue_url(FeedbackKind::Bug, "windows", "0.3.0", "free", true, true);
        assert!(bug.starts_with(
            "https://github.com/yvs1n/rustmyspotify/issues/new?template=bug_report.yml"
        ));
        assert!(bug.contains("Ctrl%2BV"));

        let feat = build_github_issue_url(
            FeedbackKind::Feature,
            "linux",
            "0.3.0",
            "premium",
            false,
            false,
        );
        assert!(feat.starts_with(
            "https://github.com/yvs1n/rustmyspotify/issues/new?template=feature_request.yml"
        ));
    }
}
