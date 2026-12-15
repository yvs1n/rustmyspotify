#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarCommand {
    Prev,
    PlayPause,
    Next,
    VolDown,
    VolMute,
    VolUp,
    Reinit,
    ThemeChanged,
    GlobalHotkey(u16),
}

#[cfg(target_os = "windows")]
mod imp {
    use super::TaskbarCommand;
    use crate::icon::{MediaGlyph, generate_media_glyph_rgba, generate_rgba};
    use std::ffi::OsStr;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicI32, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, PROPERTYKEY, WPARAM};
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ, STGM_READWRITE,
    };
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
        RegCloseKey, RegCreateKeyExW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey,
    };
    use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        DestinationList, EnumerableObjectCollection, FOLDERID_Programs, ICustomDestinationList,
        IShellLinkW, ITaskbarList3, KF_FLAG_DONT_VERIFY, SHCNE_CREATE, SHCNE_UPDATEITEM,
        SHCNF_FLUSHNOWAIT, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath, ShellLink,
        TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED, TBPFLAG,
        THB_FLAGS, THB_ICON, THB_TOOLTIP, THBF_ENABLED, THBN_CLICKED, THUMBBUTTON, TaskbarList,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, ChangeWindowMessageFilterEx, CreateIcon, DestroyIcon, GW_HWNDPREV,
        GWLP_WNDPROC, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, HICON,
        IsIconic, IsWindowVisible, MSGFLT_ALLOW, RegisterWindowMessageW, SetWindowLongPtrW,
        WM_COMMAND, WM_HOTKEY, WM_SETTINGCHANGE, WNDPROC,
    };
    use windows::core::{GUID, Interface, PCSTR, PCWSTR};

    pub const APP_USER_MODEL_ID: &str = "RustMySpotify.Desktop";
    pub const APP_DISPLAY_NAME: &str = "RustMySpotify";
    pub const JUMP_COMMAND_MSG_NAME: &str = "RustMySpotify_JumpCommand_v1";

    const THUMB_ID_PREV: u32 = 1001;
    const THUMB_ID_PLAY_PAUSE: u32 = 1002;
    const THUMB_ID_NEXT: u32 = 1003;
    const THUMB_ID_VOL_DOWN: u32 = 1004;
    const THUMB_ID_VOL_MUTE: u32 = 1005;
    const THUMB_ID_VOL_UP: u32 = 1006;

    const PKEY_APPUSERMODEL_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 5,
    };
    const PKEY_APPUSERMODEL_EXCLUDE_FROM_NEW: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 8,
    };
    const PKEY_TITLE: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xF29F85E0_4FF9_1068_AB91_08002B27B3D9),
        pid: 2,
    };

    struct HookState {
        prev_wndproc: WNDPROC,
        taskbar_created_msg: u32,
        jump_command_msg: u32,
        callback: Box<dyn Fn(TaskbarCommand) + Send + Sync>,
    }

    static HOOK_STATE: OnceLock<HookState> = OnceLock::new();
    // -1 = not built yet, 0 = dark taskbar, 1 = light taskbar
    static LAST_JUMP_LIST_LIGHT: AtomicI32 = AtomicI32::new(-1);

    pub fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn write_tooltip(buf: &mut [u16; 260], tip: &str) {
        buf.fill(0);
        for (dst, src) in buf.iter_mut().zip(tip.encode_utf16()).take(259) {
            *dst = src;
        }
    }

    fn create_hicon_from_rgba(rgba: &[u8], size: i32) -> Option<HICON> {
        let pixel_count = (size * size) as usize;
        let mut bgra = Vec::with_capacity(pixel_count * 4);
        let mut and_mask = vec![0u8; pixel_count.div_ceil(8)];

        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            bgra.push(px[2]);
            bgra.push(px[1]);
            bgra.push(px[0]);
            bgra.push(px[3]);
            if px[3] == 0 {
                and_mask[i / 8] |= 1 << (7 - (i % 8));
            }
        }

        unsafe { CreateIcon(None, size, size, 1, 32, and_mask.as_ptr(), bgra.as_ptr()).ok() }
    }

    /// Enables dark mode for native Win32 popup menus (`tray-icon` uses
    /// `TrackPopupMenu`) via `uxtheme.dll` ordinals 135 (`SetPreferredAppMode`)
    /// and 136 (`FlushMenuThemes`).
    pub fn apply_dark_tray_menu_theme() {
        let dll = to_wide("uxtheme.dll");
        let Ok(ux) =
            (unsafe { LoadLibraryExW(PCWSTR(dll.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) })
        else {
            return;
        };
        unsafe {
            if let Some(proc135) = GetProcAddress(ux, PCSTR(135usize as *const u8)) {
                let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(proc135);
                let _ = set_mode(2); // ForceDark
            }
            if let Some(proc136) = GetProcAddress(ux, PCSTR(136usize as *const u8)) {
                let flush: unsafe extern "system" fn() = std::mem::transmute(proc136);
                flush();
            }
        }
    }

    pub fn jump_command_to_wparam(cmd: TaskbarCommand) -> Option<usize> {
        match cmd {
            TaskbarCommand::PlayPause => Some(1),
            TaskbarCommand::Next => Some(2),
            TaskbarCommand::Prev => Some(3),
            _ => None,
        }
    }

    fn jump_command_from_wparam(wp: usize) -> Option<TaskbarCommand> {
        match wp {
            1 => Some(TaskbarCommand::PlayPause),
            2 => Some(TaskbarCommand::Next),
            3 => Some(TaskbarCommand::Prev),
            _ => None,
        }
    }

    unsafe extern "system" fn subclass_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(state) = HOOK_STATE.get() {
            if msg == WM_COMMAND {
                let hi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                let lo = (wparam.0 & 0xFFFF) as u32;
                if hi == THBN_CLICKED {
                    match lo {
                        THUMB_ID_PREV => (state.callback)(TaskbarCommand::Prev),
                        THUMB_ID_PLAY_PAUSE => (state.callback)(TaskbarCommand::PlayPause),
                        THUMB_ID_NEXT => (state.callback)(TaskbarCommand::Next),
                        THUMB_ID_VOL_DOWN => (state.callback)(TaskbarCommand::VolDown),
                        THUMB_ID_VOL_MUTE => (state.callback)(TaskbarCommand::VolMute),
                        THUMB_ID_VOL_UP => (state.callback)(TaskbarCommand::VolUp),
                        _ => {}
                    }
                    return LRESULT(0);
                }
            } else if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
                (state.callback)(TaskbarCommand::Reinit);
            } else if state.jump_command_msg != 0 && msg == state.jump_command_msg {
                if let Some(cmd) = jump_command_from_wparam(wparam.0) {
                    (state.callback)(cmd);
                }
                return LRESULT(0);
            } else if msg == WM_HOTKEY {
                let id = (wparam.0 & 0xFFFF) as u16;
                (state.callback)(TaskbarCommand::GlobalHotkey(id));
                return LRESULT(0);
            } else if msg == WM_SETTINGCHANGE && lparam.0 != 0 {
                let ptr = lparam.0 as *const u16;
                let mut len = 0usize;
                while len < 64 && unsafe { *ptr.add(len) } != 0 {
                    len += 1;
                }
                let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
                if String::from_utf16_lossy(slice) == "ImmersiveColorSet" {
                    (state.callback)(TaskbarCommand::ThemeChanged);
                }
            }

            return unsafe { CallWindowProcW(state.prev_wndproc, hwnd, msg, wparam, lparam) };
        }
        LRESULT(0)
    }

    pub fn install_taskbar_hook<F>(hwnd_raw: isize, on_command: F)
    where
        F: Fn(TaskbarCommand) + Send + Sync + 'static,
    {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let tb_msg_name = to_wide("TaskbarButtonCreated");
        let jump_msg_name = to_wide(JUMP_COMMAND_MSG_NAME);
        unsafe {
            let taskbar_created_msg = RegisterWindowMessageW(PCWSTR(tb_msg_name.as_ptr()));
            let jump_command_msg = RegisterWindowMessageW(PCWSTR(jump_msg_name.as_ptr()));
            if taskbar_created_msg != 0 {
                let _ = ChangeWindowMessageFilterEx(hwnd, taskbar_created_msg, MSGFLT_ALLOW, None);
            }
            if jump_command_msg != 0 {
                let _ = ChangeWindowMessageFilterEx(hwnd, jump_command_msg, MSGFLT_ALLOW, None);
            }
            let _ = ChangeWindowMessageFilterEx(hwnd, WM_COMMAND, MSGFLT_ALLOW, None);

            // Read previous WndProc and initialize HOOK_STATE BEFORE subclassing
            // so messages arriving immediately cannot race an uninitialized OnceLock.
            let prev = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
            let prev_wndproc: WNDPROC = if prev != 0 {
                Some(std::mem::transmute::<
                    isize,
                    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                >(prev))
            } else {
                None
            };
            let _ = HOOK_STATE.set(HookState {
                prev_wndproc,
                taskbar_created_msg,
                jump_command_msg,
                callback: Box::new(on_command),
            });
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, subclass_wndproc as *const () as isize);
        }
    }

    pub fn sync_global_hotkeys(hwnd_raw: isize, bindings: &[(u16, u32, u32)]) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            for id in 0x7000u16..0x7020u16 {
                let _ = UnregisterHotKey(Some(hwnd), i32::from(id));
            }
            for &(id, mods, vk) in bindings {
                if let Err(e) =
                    RegisterHotKey(Some(hwnd), i32::from(id), HOT_KEY_MODIFIERS(mods), vk)
                {
                    crate::log::warn(
                        "hotkeys",
                        &format!("RegisterHotKey failed for id=0x{id:04x} vk=0x{vk:02x}: {e}"),
                    );
                }
            }
        }
    }

    /// Returns `true` when the player window (or mini player) is visible, unminimized,
    /// and either focused or at least 90% uncovered by higher z-order windows.
    pub fn window_in_view(hwnd_raw: isize, mini_hwnd_raw: Option<isize>) -> bool {
        if let Some(mini) = mini_hwnd_raw
            && single_window_in_view(mini, None)
        {
            return true;
        }
        single_window_in_view(hwnd_raw, mini_hwnd_raw)
    }

    fn single_window_in_view(hwnd_raw: isize, ignore_hwnd_raw: Option<isize>) -> bool {
        use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};

        if hwnd_raw == 0 {
            return false;
        }
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return false;
            }
            if GetForegroundWindow() == hwnd {
                return true;
            }
            let target = extended_rect(hwnd);
            if target.right <= target.left || target.bottom <= target.top {
                return false;
            }
            let mut occluders = Vec::new();
            let mut cur = hwnd;
            let ignore_ptr = ignore_hwnd_raw.unwrap_or(0) as *mut core::ffi::c_void;
            for _ in 0..256 {
                let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else {
                    break;
                };
                if prev.0.is_null() {
                    break;
                }
                cur = prev;
                if prev.0 == ignore_ptr || !IsWindowVisible(prev).as_bool() {
                    continue;
                }
                let mut cloaked: u32 = 0;
                let _ = DwmGetWindowAttribute(
                    prev,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                );
                if cloaked != 0 {
                    continue;
                }
                let r = extended_rect(prev);
                if r.right > r.left && r.bottom > r.top {
                    occluders.push([r.left, r.top, r.right, r.bottom]);
                }
            }
            let covered = covered_fraction(
                [target.left, target.top, target.right, target.bottom],
                &occluders,
            );
            covered < 0.10
        }
    }

    unsafe fn extended_rect(hwnd: HWND) -> windows::Win32::Foundation::RECT {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
        let mut rect = RECT::default();
        let ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        if ok.is_err() {
            unsafe {
                let _ = GetWindowRect(hwnd, &mut rect);
            }
        }
        rect
    }

    /// Computes exact union-of-occluders coverage ratio in `[0.0, 1.0]` over `target = [l, t, r, b]`.
    fn covered_fraction(target: [i32; 4], occluders: &[[i32; 4]]) -> f64 {
        let width = i64::from(target[2] - target[0]);
        let height = i64::from(target[3] - target[1]);
        if width <= 0 || height <= 0 {
            return 1.0;
        }
        let clipped: Vec<[i32; 4]> = occluders
            .iter()
            .filter_map(|&r| {
                let l = r[0].max(target[0]);
                let t = r[1].max(target[1]);
                let ri = r[2].min(target[2]);
                let b = r[3].min(target[3]);
                (ri > l && b > t).then_some([l, t, ri, b])
            })
            .collect();
        if clipped.is_empty() {
            return 0.0;
        }
        let mut xs: Vec<i32> = clipped.iter().flat_map(|r| [r[0], r[2]]).collect();
        xs.sort_unstable();
        xs.dedup();
        let mut covered_area = 0i64;
        for w in xs.windows(2) {
            let x0 = w[0];
            let x1 = w[1];
            if x1 <= x0 {
                continue;
            }
            let mut ys: Vec<(i32, i32)> = clipped
                .iter()
                .filter(|r| r[0] <= x0 && r[2] >= x1)
                .map(|r| (r[1], r[3]))
                .collect();
            if ys.is_empty() {
                continue;
            }
            ys.sort_unstable_by_key(|v| v.0);
            let mut cur_y0 = ys[0].0;
            let mut cur_y1 = ys[0].1;
            let mut y_sum = 0i64;
            for (y0, y1) in ys.into_iter().skip(1) {
                if y0 <= cur_y1 {
                    cur_y1 = cur_y1.max(y1);
                } else {
                    y_sum += i64::from(cur_y1 - cur_y0);
                    cur_y0 = y0;
                    cur_y1 = y1;
                }
            }
            y_sum += i64::from(cur_y1 - cur_y0);
            covered_area += i64::from(x1 - x0) * y_sum;
        }
        (covered_area as f64) / ((width * height) as f64)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ProgressState {
        None,
        Normal(u16),
        Paused(u16),
        Loading,
        Error(u16),
    }

    impl ProgressState {
        fn tbpf(self) -> TBPFLAG {
            match self {
                Self::None => TBPF_NOPROGRESS,
                Self::Normal(_) => TBPF_NORMAL,
                Self::Paused(_) => TBPF_PAUSED,
                Self::Loading => TBPF_INDETERMINATE,
                Self::Error(_) => TBPF_ERROR,
            }
        }

        fn completed(self) -> Option<u64> {
            match self {
                Self::Normal(v) | Self::Paused(v) | Self::Error(v) => Some(u64::from(v)),
                Self::None | Self::Loading => None,
            }
        }
    }

    pub struct TaskbarMediaBar {
        hwnd: HWND,
        taskbar: ITaskbarList3,
        icon_prev: HICON,
        icon_play: HICON,
        icon_pause: HICON,
        icon_next: HICON,
        icon_vol_down: HICON,
        icon_vol_mute: HICON,
        icon_vol_unmuted: HICON,
        icon_vol_up: HICON,
        buttons_added: bool,
        last_progress: ProgressState,
    }

    impl TaskbarMediaBar {
        pub fn new(hwnd_raw: isize) -> Option<Self> {
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let taskbar: ITaskbarList3 =
                unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()? };
            unsafe {
                taskbar.HrInit().ok()?;
            }

            let icon_prev =
                create_hicon_from_rgba(&generate_media_glyph_rgba(MediaGlyph::Previous, 32), 32)?;
            let icon_play =
                create_hicon_from_rgba(&generate_media_glyph_rgba(MediaGlyph::Play, 32), 32)?;
            let icon_pause =
                create_hicon_from_rgba(&generate_media_glyph_rgba(MediaGlyph::Pause, 32), 32)?;
            let icon_next =
                create_hicon_from_rgba(&generate_media_glyph_rgba(MediaGlyph::Next, 32), 32)?;
            let icon_vol_down =
                create_hicon_from_rgba(&generate_media_glyph_rgba(MediaGlyph::VolumeDown, 32), 32)?;
            let icon_vol_mute =
                create_hicon_from_rgba(&generate_media_glyph_rgba(MediaGlyph::VolumeMute, 32), 32)?;
            let icon_vol_unmuted = create_hicon_from_rgba(
                &generate_media_glyph_rgba(MediaGlyph::VolumeUnmuted, 32),
                32,
            )?;
            let icon_vol_up =
                create_hicon_from_rgba(&generate_media_glyph_rgba(MediaGlyph::VolumeUp, 32), 32)?;

            Some(Self {
                hwnd,
                taskbar,
                icon_prev,
                icon_play,
                icon_pause,
                icon_next,
                icon_vol_down,
                icon_vol_mute,
                icon_vol_unmuted,
                icon_vol_up,
                buttons_added: false,
                last_progress: ProgressState::None,
            })
        }

        pub fn ensure_buttons(&mut self, is_playing: bool, volume: u8, muted: bool) {
            let buttons = self.build_buttons(is_playing, volume, muted);
            unsafe {
                if !self.buttons_added {
                    if self.taskbar.ThumbBarAddButtons(self.hwnd, &buttons).is_ok() {
                        self.buttons_added = true;
                    }
                } else {
                    let _ = self.taskbar.ThumbBarUpdateButtons(self.hwnd, &buttons);
                }
            }
        }

        pub fn readd_buttons(&mut self, is_playing: bool, volume: u8, muted: bool) {
            self.buttons_added = false;
            self.ensure_buttons(is_playing, volume, muted);
            self.apply_progress(self.last_progress);
        }

        pub fn update_state(&mut self, is_playing: bool, volume: u8, muted: bool) {
            if !self.buttons_added {
                self.ensure_buttons(is_playing, volume, muted);
                return;
            }
            let buttons = self.build_buttons(is_playing, volume, muted);
            unsafe {
                let _ = self.taskbar.ThumbBarUpdateButtons(self.hwnd, &buttons);
            }
        }

        pub fn set_progress(&mut self, is_playing: bool, permille: Option<u16>) {
            let next = match permille {
                Some(p) if is_playing => ProgressState::Normal(p.min(1000)),
                Some(p) if p > 0 => ProgressState::Paused(p.min(1000)),
                _ => ProgressState::None,
            };
            self.update_progress(next);
        }

        pub fn set_transient_progress(&mut self, error: bool, last: Option<u16>) {
            self.update_progress(if error {
                ProgressState::Error(last.filter(|&v| v > 0).unwrap_or(1000))
            } else {
                ProgressState::Loading
            });
        }

        fn update_progress(&mut self, next: ProgressState) {
            if next == self.last_progress {
                return;
            }
            let flag_changed =
                std::mem::discriminant(&next) != std::mem::discriminant(&self.last_progress);
            self.last_progress = next;
            if flag_changed {
                self.apply_progress(next);
            } else if let Some(completed) = next.completed() {
                unsafe {
                    let _ = self.taskbar.SetProgressValue(self.hwnd, completed, 1000);
                }
            }
        }

        fn apply_progress(&self, state: ProgressState) {
            unsafe {
                if let Some(completed) = state.completed() {
                    let _ = self.taskbar.SetProgressValue(self.hwnd, completed, 1000);
                }
                let _ = self.taskbar.SetProgressState(self.hwnd, state.tbpf());
            }
        }

        fn build_buttons(&self, is_playing: bool, volume: u8, muted: bool) -> [THUMBBUTTON; 6] {
            let mut prev = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: THUMB_ID_PREV,
                hIcon: self.icon_prev,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            write_tooltip(&mut prev.szTip, "Previous");

            let play_pause = self.play_pause_button(is_playing);

            let mut next = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: THUMB_ID_NEXT,
                hIcon: self.icon_next,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            write_tooltip(&mut next.szTip, "Next");

            let vol_label = if muted {
                "Muted".to_string()
            } else {
                format!("{volume}%")
            };

            let mut vol_down = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: THUMB_ID_VOL_DOWN,
                hIcon: self.icon_vol_down,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            write_tooltip(&mut vol_down.szTip, &format!("Volume Down ({vol_label})"));

            let mut vol_mute = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: THUMB_ID_VOL_MUTE,
                hIcon: if muted {
                    self.icon_vol_mute
                } else {
                    self.icon_vol_unmuted
                },
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            let mute_tip = if muted {
                "Unmute App (Muted)".to_string()
            } else {
                format!("Mute App ({volume}%)")
            };
            write_tooltip(&mut vol_mute.szTip, &mute_tip);

            let mut vol_up = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: THUMB_ID_VOL_UP,
                hIcon: self.icon_vol_up,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            write_tooltip(&mut vol_up.szTip, &format!("Volume Up ({vol_label})"));

            [prev, play_pause, next, vol_down, vol_mute, vol_up]
        }

        fn play_pause_button(&self, is_playing: bool) -> THUMBBUTTON {
            let mut btn = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: THUMB_ID_PLAY_PAUSE,
                hIcon: if is_playing {
                    self.icon_pause
                } else {
                    self.icon_play
                },
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            write_tooltip(&mut btn.szTip, if is_playing { "Pause" } else { "Play" });
            btn
        }
    }

    impl Drop for TaskbarMediaBar {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyIcon(self.icon_prev);
                let _ = DestroyIcon(self.icon_play);
                let _ = DestroyIcon(self.icon_pause);
                let _ = DestroyIcon(self.icon_next);
                let _ = DestroyIcon(self.icon_vol_down);
                let _ = DestroyIcon(self.icon_vol_mute);
                let _ = DestroyIcon(self.icon_vol_unmuted);
                let _ = DestroyIcon(self.icon_vol_up);
            }
        }
    }

    // ---- AUMID + Start Menu shortcut + Jump List ---------------------------------------------------

    fn effective_aumid() -> String {
        if let Some(val) = std::env::var_os("RUSTMYSPOTIFY_AUMID") {
            let s = val.to_string_lossy();
            if !s.is_empty() && s.len() <= 128 && !s.contains([' ', '\\', '/', '\t']) {
                return s.into_owned();
            }
        }
        APP_USER_MODEL_ID.to_string()
    }

    fn registration_allowed() -> bool {
        !crate::state::has_data_dir_override()
            || std::env::var_os("RUSTMYSPOTIFY_AUMID").is_some_and(|v| !v.is_empty())
    }

    fn system_uses_light_theme() -> bool {
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let value_name = to_wide("SystemUsesLightTheme");
        let mut val: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let res = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(value_name.as_ptr()),
                windows::Win32::System::Registry::RRF_RT_REG_DWORD,
                None,
                Some(&mut val as *mut u32 as *mut _),
                Some(&mut size),
            )
        };
        res.0 == 0 && val != 0
    }

    fn write_if_changed(path: &Path, bytes: &[u8]) -> bool {
        if let Ok(existing) = fs::read(path)
            && existing == bytes
        {
            return false;
        }
        crate::state::atomic_write(path, bytes, false).is_ok()
    }

    fn reg_read_sz(subkey: &str, name: &str) -> Option<String> {
        let subkey_w = to_wide(subkey);
        let name_w = to_wide(name);
        let mut hkey = Default::default();
        let open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey_w.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if open.0 != 0 {
            return None;
        }
        let mut bytes: u32 = 0;
        let q1 = unsafe {
            RegGetValueW(
                hkey,
                None,
                PCWSTR(name_w.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut bytes),
            )
        };
        if q1.0 != 0 || bytes < 2 {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize) / 2 + 1];
        let q2 = unsafe {
            RegGetValueW(
                hkey,
                None,
                PCWSTR(name_w.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut bytes),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if q2.0 != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn register_aumid_registry(aumid: &str, icon_png: &Path) {
        let key_path = format!("Software\\Classes\\AppUserModelId\\{aumid}");
        let icon_str = icon_png.to_string_lossy().into_owned();
        if reg_read_sz(&key_path, "DisplayName").as_deref() == Some(APP_DISPLAY_NAME)
            && reg_read_sz(&key_path, "IconUri").as_deref() == Some(icon_str.as_str())
        {
            return;
        }
        let key_w = to_wide(&key_path);
        let mut hkey = Default::default();
        let st = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_w.as_ptr()),
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if st.0 != 0 {
            crate::log::warn(
                "winshell",
                &format!("AppUserModelId key write failed: {}", st.0),
            );
            return;
        }
        for (name, val) in [("DisplayName", APP_DISPLAY_NAME), ("IconUri", &icon_str)] {
            let name_w = to_wide(name);
            let val_w = to_wide(val);
            let byte_slice =
                unsafe { std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2) };
            unsafe {
                let _ = RegSetValueExW(
                    hkey,
                    PCWSTR(name_w.as_ptr()),
                    Some(0),
                    REG_SZ,
                    Some(byte_slice),
                );
            }
        }
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }

    fn start_menu_programs_dir() -> Option<PathBuf> {
        unsafe {
            let raw = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DONT_VERIFY, None).ok()?;
            let s = raw.to_string().ok();
            CoTaskMemFree(Some(raw.0.cast()));
            s.map(PathBuf::from)
        }
    }

    fn set_link_prop_str(store: &IPropertyStore, key: &PROPERTYKEY, val: &str) {
        let pv = PROPVARIANT::from(val);
        unsafe {
            let _ = store.SetValue(key, &pv);
        }
    }

    fn set_link_prop_bool(store: &IPropertyStore, key: &PROPERTYKEY, val: bool) {
        let pv = PROPVARIANT::from(val);
        unsafe {
            let _ = store.SetValue(key, &pv);
        }
    }

    fn ensure_start_shortcut(exe: &Path, shell_dir: &Path, aumid: &str) {
        if std::env::var_os("RUSTMYSPOTIFY_AUMID").is_some_and(|v| !v.is_empty()) {
            return;
        }
        let Some(programs_dir) = start_menu_programs_dir() else {
            return;
        };
        let lnk = programs_dir.join("RustMySpotify.lnk");
        let marker = shell_dir.join("start-shortcut.flag");
        let lnk_w = to_wide(&lnk.to_string_lossy());

        if lnk.exists() {
            unsafe {
                let Ok(link) =
                    CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
                else {
                    return;
                };
                let Ok(file) = link.cast::<IPersistFile>() else {
                    return;
                };
                if file.Load(PCWSTR(lnk_w.as_ptr()), STGM_READ).is_err() {
                    return;
                }
                let mut target_buf = [0u16; 260];
                if link
                    .GetPath(&mut target_buf, std::ptr::null_mut(), 0)
                    .is_err()
                {
                    return;
                }
                let tlen = target_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(target_buf.len());
                let target = String::from_utf16_lossy(&target_buf[..tlen]);
                if !target.eq_ignore_ascii_case(&exe.to_string_lossy()) {
                    return;
                }
                let Ok(store) = link.cast::<IPropertyStore>() else {
                    return;
                };
                let current_id = store
                    .GetValue(&PKEY_APPUSERMODEL_ID)
                    .ok()
                    .and_then(|mut pv| {
                        let out = if pv.Anonymous.Anonymous.vt == VT_LPWSTR
                            && !pv.Anonymous.Anonymous.Anonymous.pwszVal.is_null()
                        {
                            pv.Anonymous.Anonymous.Anonymous.pwszVal.to_string().ok()
                        } else {
                            None
                        };
                        let _ = PropVariantClear(&mut pv);
                        out
                    })
                    .unwrap_or_default();
                if current_id == aumid {
                    return;
                }
                if file.Load(PCWSTR(lnk_w.as_ptr()), STGM_READWRITE).is_ok() {
                    set_link_prop_str(&store, &PKEY_APPUSERMODEL_ID, aumid);
                    if store.Commit().is_ok() && file.Save(PCWSTR(lnk_w.as_ptr()), true).is_ok() {
                        SHChangeNotify(
                            SHCNE_UPDATEITEM,
                            SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                            Some(lnk_w.as_ptr().cast()),
                            None,
                        );
                    }
                }
            }
            return;
        }

        if marker.exists() {
            return;
        }

        let _ = fs::create_dir_all(&programs_dir);
        let exe_w = to_wide(&exe.to_string_lossy());
        let dir_w = to_wide(&exe.parent().unwrap_or(exe).to_string_lossy());
        let desc_w = to_wide("RustMySpotify Desktop Client");
        unsafe {
            let Ok(link) =
                CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
            else {
                return;
            };
            let _ = link.SetPath(PCWSTR(exe_w.as_ptr()));
            let _ = link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()));
            let _ = link.SetDescription(PCWSTR(desc_w.as_ptr()));
            let _ = link.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0);
            if let Ok(store) = link.cast::<IPropertyStore>() {
                set_link_prop_str(&store, &PKEY_APPUSERMODEL_ID, aumid);
                set_link_prop_bool(&store, &PKEY_APPUSERMODEL_EXCLUDE_FROM_NEW, true);
                let _ = store.Commit();
            }
            if let Ok(file) = link.cast::<IPersistFile>()
                && file.Save(PCWSTR(lnk_w.as_ptr()), true).is_ok()
            {
                SHChangeNotify(
                    SHCNE_CREATE,
                    SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                    Some(lnk_w.as_ptr().cast()),
                    None,
                );
                let _ = crate::state::atomic_write(&marker, b"1", false);
            }
        }
    }

    fn build_jump_list(exe: &Path, shell_dir: &Path, aumid: &str, light_theme: bool) {
        let tasks = [
            ("play-pause", "Play / Pause", MediaGlyph::Play),
            ("next", "Next Track", MediaGlyph::Next),
            ("previous", "Previous Track", MediaGlyph::Previous),
        ];
        let glyph_rgba_color = if light_theme {
            [0x1A, 0x1A, 0x1A]
        } else {
            [0xFF, 0xFF, 0xFF]
        };

        unsafe {
            let Ok(list) = CoCreateInstance::<_, ICustomDestinationList>(
                &DestinationList,
                None,
                CLSCTX_INPROC_SERVER,
            ) else {
                return;
            };
            let aumid_w = to_wide(aumid);
            if list.SetAppID(PCWSTR(aumid_w.as_ptr())).is_err() {
                return;
            }
            let mut slots = 0u32;
            let Ok(_removed): Result<IObjectArray, _> = list.BeginList(&mut slots) else {
                return;
            };
            let Ok(collection) = CoCreateInstance::<_, IObjectCollection>(
                &EnumerableObjectCollection,
                None,
                CLSCTX_INPROC_SERVER,
            ) else {
                let _ = list.AbortList();
                return;
            };

            let exe_w = to_wide(&exe.to_string_lossy());
            let dir_w = to_wide(&exe.parent().unwrap_or(exe).to_string_lossy());
            let mode_suffix = if light_theme { "light" } else { "dark" };

            for (cmd_arg, title, glyph) in tasks {
                let ico_path = shell_dir.join(format!("task-{cmd_arg}-{mode_suffix}.ico"));
                let ico_bytes = encode_glyph_ico(glyph, glyph_rgba_color, &[16, 20, 24, 32]);
                write_if_changed(&ico_path, &ico_bytes);
                let icon_loc = if ico_path.exists() {
                    to_wide(&ico_path.to_string_lossy())
                } else {
                    exe_w.clone()
                };

                let Ok(link) =
                    CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
                else {
                    let _ = list.AbortList();
                    return;
                };
                let args_w = to_wide(&format!("--command {cmd_arg}"));
                let title_w = to_wide(title);
                let _ = link.SetPath(PCWSTR(exe_w.as_ptr()));
                let _ = link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()));
                let _ = link.SetArguments(PCWSTR(args_w.as_ptr()));
                let _ = link.SetIconLocation(PCWSTR(icon_loc.as_ptr()), 0);
                let _ = link.SetDescription(PCWSTR(title_w.as_ptr()));
                if let Ok(store) = link.cast::<IPropertyStore>() {
                    set_link_prop_str(&store, &PKEY_TITLE, title);
                    let _ = store.Commit();
                }
                if collection.AddObject(&link).is_err() {
                    let _ = list.AbortList();
                    return;
                }
            }

            let ok = collection
                .cast::<IObjectArray>()
                .and_then(|arr| list.AddUserTasks(&arr))
                .and_then(|()| list.CommitList())
                .is_ok();
            if ok {
                LAST_JUMP_LIST_LIGHT.store(i32::from(light_theme), Ordering::Release);
            } else {
                let _ = list.AbortList();
            }
        }
    }

    pub fn register_windows_shell(data_dir: &Path) {
        if !registration_allowed() {
            crate::log::info(
                "winshell",
                "sandbox data dir active: skipping HKCU AppUserModelId & Jump List",
            );
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let shell_dir = data_dir.join("shell");
        let aumid = effective_aumid();
        let light = system_uses_light_theme();
        LAST_JUMP_LIST_LIGHT.store(i32::from(light), Ordering::Release);

        let _ = std::thread::Builder::new()
            .name("rms-winshell".to_string())
            .spawn(move || unsafe {
                let co = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let png_path = shell_dir.join("RustMySpotify.png");
                let rgba = generate_rgba(256);
                let png = encode_rgba_png(256, 256, &rgba);
                write_if_changed(&png_path, &png);
                register_aumid_registry(&aumid, &png_path);
                ensure_start_shortcut(&exe, &shell_dir, &aumid);
                build_jump_list(&exe, &shell_dir, &aumid, light);
                if co.is_ok() {
                    CoUninitialize();
                }
            });
    }

    pub fn refresh_jump_list_if_theme_changed(data_dir: &Path) {
        if !registration_allowed() {
            return;
        }
        let light = system_uses_light_theme();
        let next = i32::from(light);
        if LAST_JUMP_LIST_LIGHT.swap(next, Ordering::AcqRel) == next {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let shell_dir = data_dir.join("shell");
        let aumid = effective_aumid();
        let _ = std::thread::Builder::new()
            .name("rms-jumplist-refresh".to_string())
            .spawn(move || unsafe {
                let co = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                build_jump_list(&exe, &shell_dir, &aumid, light);
                if co.is_ok() {
                    CoUninitialize();
                }
            });
    }

    fn encode_glyph_ico(glyph: MediaGlyph, rgb: [u8; 3], sizes: &[u32]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0u16.to_le_bytes()); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // type = icon
        out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());

        let mut images = Vec::with_capacity(sizes.len());
        for &px in sizes {
            let mut rgba = generate_media_glyph_rgba(glyph, px);
            for chunk in rgba.as_chunks_mut::<4>().0 {
                if chunk[3] > 0 {
                    chunk[0] = rgb[0];
                    chunk[1] = rgb[1];
                    chunk[2] = rgb[2];
                }
            }
            let and_row_bytes = px.div_ceil(32) * 4;
            let xor_bytes = (px * px * 4) as usize;
            let and_bytes = (and_row_bytes * px) as usize;
            let mut dib = Vec::with_capacity(40 + xor_bytes + and_bytes);
            dib.extend_from_slice(&40u32.to_le_bytes());
            dib.extend_from_slice(&(px as i32).to_le_bytes());
            dib.extend_from_slice(&((px * 2) as i32).to_le_bytes());
            dib.extend_from_slice(&1u16.to_le_bytes());
            dib.extend_from_slice(&32u16.to_le_bytes());
            dib.extend_from_slice(&0u32.to_le_bytes());
            dib.extend_from_slice(&(xor_bytes as u32).to_le_bytes());
            dib.extend_from_slice(&[0u8; 16]);

            for y in (0..px).rev() {
                for x in 0..px {
                    let i = ((y * px + x) * 4) as usize;
                    dib.push(rgba[i + 2]);
                    dib.push(rgba[i + 1]);
                    dib.push(rgba[i]);
                    dib.push(rgba[i + 3]);
                }
            }
            dib.resize(40 + xor_bytes + and_bytes, 0);
            images.push((px, dib));
        }

        let mut offset = 6 + 16 * images.len() as u32;
        for (px, dib) in &images {
            let dim = if *px >= 256 { 0u8 } else { *px as u8 };
            out.push(dim);
            out.push(dim);
            out.push(0);
            out.push(0);
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&32u16.to_le_bytes());
            out.extend_from_slice(&(dib.len() as u32).to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            offset += dib.len() as u32;
        }
        for (_, dib) in images {
            out.extend_from_slice(&dib);
        }
        out
    }

    pub(crate) fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
        for row in rgba.chunks_exact(width as usize * 4) {
            raw.push(0); // filter type 0 (None)
            raw.extend_from_slice(row);
        }

        // Uncompressed stored DEFLATE stream inside zlib wrapper
        let mut zlib = Vec::with_capacity(raw.len() + 64);
        zlib.push(0x78); // CMF
        zlib.push(0x01); // FLG
        let mut offset = 0usize;
        while offset < raw.len() {
            let chunk_len = (raw.len() - offset).min(65535);
            let is_final = u8::from(offset + chunk_len >= raw.len());
            zlib.push(is_final);
            let len16 = chunk_len as u16;
            zlib.extend_from_slice(&len16.to_le_bytes());
            zlib.extend_from_slice(&(!len16).to_le_bytes());
            zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
            offset += chunk_len;
        }
        zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

        let mut png = Vec::with_capacity(zlib.len() + 64);
        png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.push(8); // bit depth
        ihdr.push(6); // RGBA
        ihdr.push(0); // compression
        ihdr.push(0); // filter
        ihdr.push(0); // interlace
        write_png_chunk(&mut png, *b"IHDR", &ihdr);
        write_png_chunk(&mut png, *b"IDAT", &zlib);
        write_png_chunk(&mut png, *b"IEND", &[]);
        png
    }

    fn write_png_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&kind);
        out.extend_from_slice(data);
        let crc = crc32_two(&kind, data);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut s1 = 1u32;
        let mut s2 = 0u32;
        for &b in data {
            s1 = (s1 + u32::from(b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        (s2 << 16) | s1
    }

    fn crc32_two(a: &[u8], b: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in a.iter().chain(b.iter()) {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if (crc & 1) != 0 {
                    0xEDB8_8320u32 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn encodes_valid_png_and_ico_headers() {
            let rgba = vec![255u8; 4 * 4 * 4];
            let png = encode_rgba_png(4, 4, &rgba);
            assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
            assert!(png.ends_with(b"IEND\xAE\x42\x60\x82"));

            let ico = encode_glyph_ico(MediaGlyph::Play, [255, 255, 255], &[16, 24]);
            assert_eq!(&ico[..6], &[0, 0, 1, 0, 2, 0]);
        }

        #[test]
        fn covered_fraction_unions_overlapping_occluders() {
            let target = [0, 0, 100, 100];
            assert_eq!(covered_fraction(target, &[]), 0.0);
            // Two overlapping 50x100 windows that together cover 60x100 = 60%
            let frac = covered_fraction(target, &[[0, 0, 50, 100], [10, 0, 60, 100]]);
            assert!((frac - 0.6).abs() < 1e-6);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::TaskbarCommand;
    use std::path::Path;

    pub struct TaskbarMediaBar;

    impl TaskbarMediaBar {
        pub fn new(_hwnd_raw: isize) -> Option<Self> {
            None
        }
        pub fn ensure_buttons(&mut self, _is_playing: bool, _volume: u8, _muted: bool) {}
        pub fn readd_buttons(&mut self, _is_playing: bool, _volume: u8, _muted: bool) {}
        pub fn update_state(&mut self, _is_playing: bool, _volume: u8, _muted: bool) {}
        pub fn set_transient_progress(&mut self, _error: bool, _last: Option<u16>) {}
        pub fn set_progress(&mut self, _is_playing: bool, _permille: Option<u16>) {}
    }

    pub fn apply_dark_tray_menu_theme() {}
    pub fn register_windows_shell(_data_dir: &Path) {}
    pub fn refresh_jump_list_if_theme_changed(_data_dir: &Path) {}
    pub fn install_taskbar_hook<F>(_hwnd_raw: isize, _on_command: F)
    where
        F: Fn(TaskbarCommand) + Send + 'static,
    {
    }
    pub fn sync_global_hotkeys(_hwnd_raw: isize, _bindings: &[(u16, u32, u32)]) {}
    pub fn window_in_view(_hwnd_raw: isize, _mini_hwnd_raw: Option<isize>) -> bool {
        false
    }
}

pub use imp::{
    TaskbarMediaBar, apply_dark_tray_menu_theme, install_taskbar_hook,
    refresh_jump_list_if_theme_changed, register_windows_shell, sync_global_hotkeys,
    window_in_view,
};

#[cfg(target_os = "windows")]
pub use imp::{
    APP_DISPLAY_NAME, APP_USER_MODEL_ID, JUMP_COMMAND_MSG_NAME, jump_command_to_wparam, to_wide,
};
