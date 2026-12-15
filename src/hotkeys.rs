// Customizable local & global hotkeys with key-combo validation and Windows
// RegisterHotKey translation.
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HotkeyAction {
    PlayPause,
    NextTrack,
    PrevTrack,
    MuteToggle,
    VolumeUp,
    VolumeDown,
    ToggleWindow,
    ToggleMiniPlayer,
    ToggleLyrics,
    TogglePrivateSession,
    ToggleCommandPalette,
}

impl HotkeyAction {
    pub const ALL: [Self; 11] = [
        Self::PlayPause,
        Self::NextTrack,
        Self::PrevTrack,
        Self::MuteToggle,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::ToggleWindow,
        Self::ToggleMiniPlayer,
        Self::ToggleLyrics,
        Self::TogglePrivateSession,
        Self::ToggleCommandPalette,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::PlayPause => "play_pause",
            Self::NextTrack => "next_track",
            Self::PrevTrack => "prev_track",
            Self::MuteToggle => "mute_toggle",
            Self::VolumeUp => "volume_up",
            Self::VolumeDown => "volume_down",
            Self::ToggleWindow => "toggle_window",
            Self::ToggleMiniPlayer => "toggle_mini",
            Self::ToggleLyrics => "toggle_lyrics",
            Self::TogglePrivateSession => "toggle_private",
            Self::ToggleCommandPalette => "command_palette",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "Play / Pause",
            Self::NextTrack => "Next Track",
            Self::PrevTrack => "Previous Track",
            Self::MuteToggle => "Mute / Unmute",
            Self::VolumeUp => "Volume +5%",
            Self::VolumeDown => "Volume -5%",
            Self::ToggleWindow => "Show / Hide Window",
            Self::ToggleMiniPlayer => "Mini Player",
            Self::ToggleLyrics => "Synced Lyrics Drawer",
            Self::TogglePrivateSession => "Private Session (6h)",
            Self::ToggleCommandPalette => "Command Palette",
        }
    }

    pub const fn default_local(self) -> &'static str {
        match self {
            Self::PlayPause => "Space",
            Self::NextTrack => "N",
            Self::PrevTrack => "P",
            Self::MuteToggle => "M",
            Self::VolumeUp => "Equal",
            Self::VolumeDown => "Minus",
            Self::ToggleWindow => "",
            Self::ToggleMiniPlayer => "Ctrl+M",
            Self::ToggleLyrics => "Y",
            Self::TogglePrivateSession => "Ctrl+Shift+P",
            Self::ToggleCommandPalette => "Ctrl+K",
        }
    }

    pub const fn default_global(self) -> &'static str {
        match self {
            Self::PlayPause => "",
            Self::NextTrack => "",
            Self::PrevTrack => "",
            Self::MuteToggle => "",
            Self::VolumeUp => "",
            Self::VolumeDown => "",
            Self::ToggleWindow => "",
            Self::ToggleMiniPlayer => "",
            Self::ToggleLyrics => "",
            Self::TogglePrivateSession => "",
            Self::ToggleCommandPalette => "",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id.trim())
    }

    pub const fn global_hotkey_id(self) -> u16 {
        0x7000 + (self as u16)
    }

    pub fn from_global_hotkey_id(id: u16) -> Option<Self> {
        let idx = id.checked_sub(0x7000)? as usize;
        Self::ALL.get(idx).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyScope {
    Local,
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
    pub key_name: &'static str,
}

impl ParsedCombo {
    pub fn canonical(self) -> String {
        let mut parts = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.win {
            parts.push("Win");
        }
        parts.push(self.key_name);
        parts.join("+")
    }

    /// Windows `RegisterHotKey` flags (`MOD_CONTROL=2, MOD_ALT=1, MOD_SHIFT=4, MOD_NOREPEAT=0x4000`).
    pub const fn win32_modifiers(self) -> u32 {
        let mut m = 0x4000u32; // MOD_NOREPEAT
        if self.alt {
            m |= 0x0001;
        }
        if self.ctrl {
            m |= 0x0002;
        }
        if self.shift {
            m |= 0x0004;
        }
        m
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyIssue {
    MediaKey,
    Reserved(&'static str),
    WinKey,
    NeedsModifier,
    InvalidSyntax,
    Conflict(String),
}

impl HotkeyIssue {
    pub fn message(&self) -> String {
        match self {
            Self::MediaKey => {
                "Hardware media keys are already handled globally by the OS.".to_string()
            }
            Self::Reserved(why) => format!("Reserved shortcut ({why})."),
            Self::WinKey => "Win key global shortcuts are reserved by Windows.".to_string(),
            Self::NeedsModifier => {
                "Global hotkeys must use Ctrl or Alt (or be F1–F24).".to_string()
            }
            Self::InvalidSyntax => "Unsupported or incomplete key combination.".to_string(),
            Self::Conflict(other) => format!("Already bound to {other}."),
        }
    }
}

fn canonical_key(token: &str) -> Option<(u32, &'static str)> {
    let up = token.trim().to_ascii_uppercase();
    if up.len() == 1 {
        let b = up.as_bytes()[0];
        if b.is_ascii_uppercase() {
            const LETTERS: [&str; 26] = [
                "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P",
                "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
            ];
            return Some((b as u32, LETTERS[(b - b'A') as usize]));
        }
        if b.is_ascii_digit() {
            const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
            return Some((b as u32, DIGITS[(b - b'0') as usize]));
        }
    }

    match up.as_str() {
        "SPACE" | "SPACEBAR" => Some((0x20, "Space")),
        "ENTER" | "RETURN" => Some((0x0D, "Enter")),
        "TAB" => Some((0x09, "Tab")),
        "ESC" | "ESCAPE" => Some((0x1B, "Esc")),
        "BACKSPACE" => Some((0x08, "Backspace")),
        "DELETE" | "DEL" => Some((0x2E, "Delete")),
        "INSERT" | "INS" => Some((0x2D, "Insert")),
        "HOME" => Some((0x24, "Home")),
        "END" => Some((0x23, "End")),
        "PAGEUP" | "PGUP" => Some((0x21, "PageUp")),
        "PAGEDOWN" | "PGDN" => Some((0x22, "PageDown")),
        "LEFT" | "ARROWLEFT" => Some((0x25, "Left")),
        "UP" | "ARROWUP" => Some((0x26, "Up")),
        "RIGHT" | "ARROWRIGHT" => Some((0x27, "Right")),
        "DOWN" | "ARROWDOWN" => Some((0x28, "Down")),
        "MINUS" | "-" => Some((0xBD, "Minus")),
        "EQUAL" | "EQUALS" | "+" | "=" => Some((0xBB, "Equal")),
        "BRACKETLEFT" | "[" => Some((0xDB, "BracketLeft")),
        "BRACKETRIGHT" | "]" => Some((0xDD, "BracketRight")),
        "SLASH" | "/" => Some((0xBF, "Slash")),
        "BACKSLASH" | "\\" => Some((0xDC, "Backslash")),
        "SEMICOLON" | ";" => Some((0xBA, "Semicolon")),
        "QUOTE" | "'" => Some((0xDE, "Quote")),
        "COMMA" | "," => Some((0xBC, "Comma")),
        "PERIOD" | "." => Some((0xBE, "Period")),
        "BACKQUOTE" | "`" => Some((0xC0, "Backquote")),
        "MEDIAPLAYPAUSE" => Some((0xB3, "MediaPlayPause")),
        "MEDIANEXTTRACK" | "MEDIANEXT" => Some((0xB0, "MediaNextTrack")),
        "MEDIAPREVIOUSTRACK" | "MEDIAPREV" => Some((0xB1, "MediaPreviousTrack")),
        "MEDIASTOP" => Some((0xB2, "MediaStop")),
        "VOLUMEMUTE" | "AUDIOMUTE" => Some((0xAD, "VolumeMute")),
        "VOLUMEUP" | "AUDIOVOLUMEUP" => Some((0xAF, "VolumeUp")),
        "VOLUMEDOWN" | "AUDIOVOLUMEDOWN" => Some((0xAE, "VolumeDown")),
        _ => {
            if let Some(num_str) = up.strip_prefix('F')
                && let Ok(n) = num_str.parse::<u32>()
                && (1..=24).contains(&n)
            {
                const FKEYS: [&str; 24] = [
                    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
                    "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23",
                    "F24",
                ];
                return Some((0x70 + (n - 1), FKEYS[(n - 1) as usize]));
            }
            None
        }
    }
}

pub fn parse_combo(raw: &str) -> Result<ParsedCombo, HotkeyIssue> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(HotkeyIssue::InvalidSyntax);
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut key: Option<(u32, &'static str)> = None;

    for part in trimmed.split('+') {
        let p = part.trim();
        if p.is_empty() {
            return Err(HotkeyIssue::InvalidSyntax);
        }
        match p.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => ctrl = true,
            "ALT" | "OPTION" => alt = true,
            "SHIFT" => shift = true,
            "WIN" | "META" | "CMD" | "SUPER" => win = true,
            _ => {
                if key.is_some() {
                    return Err(HotkeyIssue::InvalidSyntax);
                }
                key = canonical_key(p);
                if key.is_none() {
                    return Err(HotkeyIssue::InvalidSyntax);
                }
            }
        }
    }

    let Some((vk, key_name)) = key else {
        return Err(HotkeyIssue::InvalidSyntax);
    };

    Ok(ParsedCombo {
        ctrl,
        alt,
        shift,
        win,
        vk,
        key_name,
    })
}

pub fn validate_combo(raw: &str, scope: HotkeyScope) -> Result<Option<ParsedCombo>, HotkeyIssue> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = parse_combo(trimmed)?;

    if matches!(
        parsed.key_name,
        "MediaPlayPause"
            | "MediaNextTrack"
            | "MediaPreviousTrack"
            | "MediaStop"
            | "VolumeMute"
            | "VolumeUp"
            | "VolumeDown"
    ) {
        return Err(HotkeyIssue::MediaKey);
    }

    if parsed.key_name == "Tab" {
        return Err(HotkeyIssue::Reserved("Tab navigation"));
    }
    if parsed.key_name == "Esc" && !parsed.ctrl && !parsed.alt {
        return Err(HotkeyIssue::Reserved("Esc closes overlays"));
    }
    if parsed.alt && parsed.key_name == "F4" {
        return Err(HotkeyIssue::Reserved("Alt+F4 closes window"));
    }
    if parsed.key_name == "F10" && !parsed.ctrl && !parsed.alt && !parsed.shift {
        return Err(HotkeyIssue::Reserved("F10 focuses menu bar"));
    }

    if scope == HotkeyScope::Global {
        if parsed.win {
            return Err(HotkeyIssue::WinKey);
        }
        let is_fkey = (0x70..=0x87).contains(&parsed.vk);
        if !parsed.ctrl && !parsed.alt && !is_fkey {
            return Err(HotkeyIssue::NeedsModifier);
        }
    }

    Ok(Some(parsed))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyMap {
    local: BTreeMap<HotkeyAction, String>,
    global: BTreeMap<HotkeyAction, String>,
}

impl Default for HotkeyMap {
    fn default() -> Self {
        let mut local = BTreeMap::new();
        let mut global = BTreeMap::new();
        for action in HotkeyAction::ALL {
            if !action.default_local().is_empty() {
                local.insert(action, action.default_local().to_string());
            }
            if !action.default_global().is_empty() {
                global.insert(action, action.default_global().to_string());
            }
        }
        Self { local, global }
    }
}

impl HotkeyMap {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&raw)
    }

    pub fn save(&self, path: &Path) {
        if let Err(e) = crate::state::atomic_write(path, self.serialize().as_bytes(), true) {
            crate::log::warn("hotkeys", &format!("failed saving {}: {e}", path.display()));
        }
    }

    pub fn get(&self, scope: HotkeyScope, action: HotkeyAction) -> &str {
        let map = match scope {
            HotkeyScope::Local => &self.local,
            HotkeyScope::Global => &self.global,
        };
        map.get(&action).map(String::as_str).unwrap_or("")
    }

    pub fn set(
        &mut self,
        scope: HotkeyScope,
        action: HotkeyAction,
        raw: &str,
    ) -> Result<String, HotkeyIssue> {
        let parsed = validate_combo(raw, scope)?;
        let Some(combo) = parsed else {
            match scope {
                HotkeyScope::Local => {
                    self.local.remove(&action);
                }
                HotkeyScope::Global => {
                    self.global.remove(&action);
                }
            }
            return Ok(String::new());
        };
        let canon = combo.canonical();
        let map = match scope {
            HotkeyScope::Local => &mut self.local,
            HotkeyScope::Global => &mut self.global,
        };
        for (&other_act, other_combo) in map.iter() {
            if other_act != action && other_combo.eq_ignore_ascii_case(&canon) {
                return Err(HotkeyIssue::Conflict(other_act.label().to_string()));
            }
        }
        map.insert(action, canon.clone());
        Ok(canon)
    }

    pub fn reset_defaults(&mut self) {
        *self = Self::default();
    }

    pub fn active_global_win32_bindings(&self) -> Vec<(u16, u32, u32)> {
        let mut out = Vec::new();
        for (&action, combo) in &self.global {
            if let Ok(Some(parsed)) = validate_combo(combo, HotkeyScope::Global) {
                out.push((
                    action.global_hotkey_id(),
                    parsed.win32_modifiers(),
                    parsed.vk,
                ));
            }
        }
        out
    }

    pub fn parse(raw: &str) -> Self {
        let mut map = Self::default();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let v = v.trim();
            if let Some(id) = k.strip_prefix("local.")
                && let Some(act) = HotkeyAction::from_id(id)
            {
                if v.is_empty() {
                    map.local.remove(&act);
                } else if let Ok(Some(parsed)) = validate_combo(v, HotkeyScope::Local) {
                    map.local.insert(act, parsed.canonical());
                }
            } else if let Some(id) = k.strip_prefix("global.")
                && let Some(act) = HotkeyAction::from_id(id)
            {
                if v.is_empty() {
                    map.global.remove(&act);
                } else if let Ok(Some(parsed)) = validate_combo(v, HotkeyScope::Global) {
                    map.global.insert(act, parsed.canonical());
                }
            }
        }
        map
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("# RustMySpotify hotkey overrides\n");
        for action in HotkeyAction::ALL {
            let loc = self.get(HotkeyScope::Local, action);
            out.push_str(&format!("local.{}={loc}\n", action.id()));
            let glob = self.get(HotkeyScope::Global, action);
            if !glob.is_empty() {
                out.push_str(&format!("global.{}={glob}\n", action.id()));
            }
        }
        out
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("[");
        for (i, action) in HotkeyAction::ALL.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let loc = self.get(HotkeyScope::Local, *action);
            let glob = self.get(HotkeyScope::Global, *action);
            let def_loc = action.default_local();
            out.push_str(&format!(
                "{{\"id\":{},\"label\":{},\"local\":{},\"global\":{},\"defaultLocal\":{}}}",
                crate::discord_rpc::json_escape(action.id()),
                crate::discord_rpc::json_escape(action.label()),
                crate::discord_rpc::json_escape(loc),
                crate::discord_rpc::json_escape(glob),
                crate::discord_rpc::json_escape(def_loc),
            ));
        }
        out.push(']');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_canonicalizes_combos() {
        let parsed = validate_combo(" alt + ctrl + m ", HotkeyScope::Global)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.canonical(), "Ctrl+Alt+M");
        assert_eq!(parsed.win32_modifiers() & 0x0003, 0x0003);

        assert_eq!(
            validate_combo("MediaPlayPause", HotkeyScope::Global),
            Err(HotkeyIssue::MediaKey)
        );
        assert_eq!(
            validate_combo("Tab", HotkeyScope::Local),
            Err(HotkeyIssue::Reserved("Tab navigation"))
        );
        assert_eq!(
            validate_combo("Win+K", HotkeyScope::Global),
            Err(HotkeyIssue::WinKey)
        );
        assert_eq!(
            validate_combo("Shift+K", HotkeyScope::Global),
            Err(HotkeyIssue::NeedsModifier)
        );
        assert!(validate_combo("F9", HotkeyScope::Global).is_ok());
    }

    #[test]
    fn hotkey_map_detects_conflicts_and_roundtrips() {
        let mut map = HotkeyMap::default();
        assert!(
            map.set(
                HotkeyScope::Global,
                HotkeyAction::PlayPause,
                "Ctrl+Alt+Space"
            )
            .is_ok()
        );
        assert_eq!(
            map.set(
                HotkeyScope::Global,
                HotkeyAction::NextTrack,
                "alt+ctrl+space"
            ),
            Err(HotkeyIssue::Conflict("Play / Pause".to_string()))
        );
        let raw = map.serialize();
        let parsed = HotkeyMap::parse(&raw);
        assert_eq!(parsed, map);
        assert_eq!(parsed.active_global_win32_bindings().len(), 1);
    }
}
