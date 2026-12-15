#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutGroup {
    Playback,
    SeekVolume,
    Navigation,
    ViewsApp,
}

impl ShortcutGroup {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Playback => "Playback",
            Self::SeekVolume => "Seek & Volume",
            Self::Navigation => "Keyboard Navigation",
            Self::ViewsApp => "Views & App Tools",
        }
    }

    pub const ALL: [Self; 4] = [
        Self::Playback,
        Self::SeekVolume,
        Self::Navigation,
        Self::ViewsApp,
    ];
}

#[derive(Debug, Clone, Copy)]
pub struct ShortcutSpec {
    pub group: ShortcutGroup,
    pub label: &'static str,
    pub keys: &'static [&'static str],
}

pub const SHORTCUTS: &[ShortcutSpec] = &[
    ShortcutSpec {
        group: ShortcutGroup::Playback,
        label: "Play / Pause",
        keys: &["Space", "K"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Playback,
        label: "Next Track",
        keys: &["N", "Ctrl+→"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Playback,
        label: "Previous Track",
        keys: &["P", "Ctrl+←"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Playback,
        label: "Shuffle / Repeat",
        keys: &["S", "R"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Playback,
        label: "Play Focused Track",
        keys: &["Enter"],
    },
    ShortcutSpec {
        group: ShortcutGroup::SeekVolume,
        label: "Seek -10s / +10s",
        keys: &["J", "L", "[", "]"],
    },
    ShortcutSpec {
        group: ShortcutGroup::SeekVolume,
        label: "Jump to 0% – 90%",
        keys: &["0–9"],
    },
    ShortcutSpec {
        group: ShortcutGroup::SeekVolume,
        label: "Volume +5% / -5%",
        keys: &["+", "-", "Shift+↑/↓"],
    },
    ShortcutSpec {
        group: ShortcutGroup::SeekVolume,
        label: "Mute / Unmute",
        keys: &["M"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Navigation,
        label: "Cycle App Regions",
        keys: &["F6", "Shift+F6"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Navigation,
        label: "Focus Top Bar",
        keys: &["F10", "Alt+T"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Navigation,
        label: "Spatial Grid / Rows",
        keys: &["↑", "↓", "←", "→"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Navigation,
        label: "Back / Forward History",
        keys: &["Alt+←", "Alt+→"],
    },
    ShortcutSpec {
        group: ShortcutGroup::Navigation,
        label: "Jump Views",
        keys: &["Alt+1–5"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Command Palette",
        keys: &["Ctrl+K"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Search",
        keys: &["/", "Ctrl+F"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Word-by-Word Lyrics",
        keys: &["Y"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Mini Player / Private (6h)",
        keys: &["Ctrl+M", "Ctrl+Shift+P"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Queue / Now Playing View",
        keys: &["Q", "V"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Download (spotdl)",
        keys: &["D"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Ad Shield Toggle",
        keys: &["B"],
    },
    ShortcutSpec {
        group: ShortcutGroup::ViewsApp,
        label: "Shortcuts / Close",
        keys: &["?", "Esc"],
    },
];

/// Renders the two-column inner body of the `?` Keyboard Shortcuts modal from `SHORTCUTS`.
pub fn render_help_grid_html() -> String {
    let mut out = String::with_capacity(2048);
    out.push_str(r#"<div class="cols">"#);
    for group in ShortcutGroup::ALL {
        out.push_str(r#"<div class="grp"><div class="grp-title">"#);
        out.push_str(group.title());
        out.push_str("</div>");
        for spec in SHORTCUTS.iter().filter(|s| s.group == group) {
            out.push_str(r#"<div class="row"><span>"#);
            out.push_str(spec.label);
            out.push_str(r#"</span><span class="keys">"#);
            for key in spec.keys {
                out.push_str("<kbd>");
                out.push_str(key);
                out.push_str("</kbd>");
            }
            out.push_str("</span></div>");
        }
        out.push_str("</div>");
    }
    out.push_str("</div>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_populated_and_render_cleanly() {
        assert!(SHORTCUTS.len() >= 15);
        for spec in SHORTCUTS {
            assert!(!spec.label.is_empty());
            assert!(!spec.keys.is_empty());
        }
        let html = render_help_grid_html();
        assert!(html.contains("<kbd>Space</kbd>"));
        assert!(html.contains("<kbd>F6</kbd>"));
        assert!(html.contains("Playback"));
    }
}
