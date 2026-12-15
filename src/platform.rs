#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEvent {
    DeviceChanged,
    HeadphonesDisconnected,
    CallDuckStarted,
    CallDuckEnded,
}

#[cfg(target_os = "windows")]
mod imp {
    use super::AudioEvent;
    use crate::win_shell::{
        APP_DISPLAY_NAME, APP_USER_MODEL_ID, JUMP_COMMAND_MSG_NAME, TaskbarCommand,
        jump_command_to_wparam, to_wide,
    };
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_EnumeratorName;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, PROPERTYKEY, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    use windows::Win32::Media::Audio::{
        DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, Handset, Headphones, Headset,
        IAudioSessionControl2, IAudioSessionManager2, IAudioVolumeDuckNotification,
        IAudioVolumeDuckNotification_Impl, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
        IMMNotificationClient_Impl, ISimpleAudioVolume, MMDeviceEnumerator,
        PKEY_AudioEndpoint_FormFactor, eMultimedia, eRender,
    };
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, STGM_READ,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, CreateMutexW, GetCurrentProcessId, INFINITE, SetEvent, WaitForSingleObject,
    };
    use windows::Win32::System::Variant::{VT_LPWSTR, VT_UI4};
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreForWindow,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
        IShellItem, SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH, SetCurrentProcessExplicitAppUserModelID, ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, CreateIcon, EnumWindows, GetPropW, GetWindowThreadProcessId,
        HICON, ICON_BIG, ICON_SMALL, IsIconic, PostMessageW, RegisterWindowMessageW, SW_RESTORE,
        SW_SHOW, SendMessageW, SetForegroundWindow, SetPropW, ShowWindow, WM_SETICON,
    };
    use windows::core::{BOOL, GUID, Interface, PCWSTR, implement};

    const MUTEX_NAME: &str = "Local\\RustMySpotify_SingleInstance_v1";
    const WINDOW_PROP_NAME: &str = "RustMySpotify_MainWindow";

    fn create_hicon_from_rgba(rgba: &[u8], size: i32) -> Option<HICON> {
        let pixel_count = (size * size) as usize;
        let mut bgra = Vec::with_capacity(pixel_count * 4);
        let mut and_mask = vec![0u8; pixel_count.div_ceil(8)];

        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            bgra.push(px[2]); // B
            bgra.push(px[1]); // G
            bgra.push(px[0]); // R
            bgra.push(px[3]); // A
            if px[3] == 0 {
                and_mask[i / 8] |= 1 << (7 - (i % 8));
            }
        }

        unsafe { CreateIcon(None, size, size, 1, 32, and_mask.as_ptr(), bgra.as_ptr()).ok() }
    }

    pub struct SingleInstanceGuard {
        handle: HANDLE,
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.handle.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
            }
        }
    }

    pub fn acquire_single_instance(
        jump_cmd: Option<TaskbarCommand>,
    ) -> Option<SingleInstanceGuard> {
        let wide_name = to_wide(MUTEX_NAME);
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(wide_name.as_ptr())).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                if let Some(cmd) = jump_cmd {
                    forward_jump_command(cmd);
                } else {
                    focus_existing_window();
                }
                return None;
            }
            Some(SingleInstanceGuard { handle })
        }
    }

    fn find_existing_window() -> Option<HWND> {
        let mut found = HWND::default();
        unsafe {
            let _ = EnumWindows(
                Some(enum_windows_cb),
                LPARAM(&mut found as *mut HWND as isize),
            );
        }
        (!found.is_invalid() && !found.0.is_null()).then_some(found)
    }

    fn forward_jump_command(cmd: TaskbarCommand) {
        let Some(wp) = jump_command_to_wparam(cmd) else {
            return;
        };
        let Some(target) = find_existing_window() else {
            return;
        };
        let msg_name = to_wide(JUMP_COMMAND_MSG_NAME);
        unsafe {
            let msg = RegisterWindowMessageW(PCWSTR(msg_name.as_ptr()));
            if msg == 0 {
                return;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(target, Some(&mut pid));
            if pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
            let _ = PostMessageW(Some(target), msg, WPARAM(wp), LPARAM(0));
        }
    }

    const PKEY_APPUSERMODEL_RELAUNCH_COMMAND: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 2,
    };
    const PKEY_APPUSERMODEL_RELAUNCH_ICON_RESOURCE: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 3,
    };
    const PKEY_APPUSERMODEL_RELAUNCH_DISPLAY_NAME_RESOURCE: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 4,
    };
    const PKEY_APPUSERMODEL_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 5,
    };

    pub fn set_app_user_model_id() {
        let app_id = to_wide(APP_USER_MODEL_ID);
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(PCWSTR(app_id.as_ptr()));
        }
        invalidate_stale_mui_cache();
    }

    fn invalidate_stale_mui_cache() {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let exe_str = exe.to_string_lossy();
        let subkey = to_wide(
            "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache",
        );
        let friendly = to_wide(&format!("{exe_str}.FriendlyAppName"));
        let company = to_wide(&format!("{exe_str}.ApplicationCompany"));
        let exe_wide = to_wide(&exe_str);
        unsafe {
            let mut hkey = Default::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_SET_VALUE,
                &mut hkey,
            )
            .is_ok()
            {
                let _ = RegDeleteValueW(hkey, PCWSTR(friendly.as_ptr()));
                let _ = RegDeleteValueW(hkey, PCWSTR(company.as_ptr()));
                let _ = RegCloseKey(hkey);
            }
            SHChangeNotify(
                SHCNE_UPDATEITEM,
                SHCNF_PATHW,
                Some(exe_wide.as_ptr() as *const core::ffi::c_void),
                None,
            );
        }
    }

    fn set_prop_str(store: &IPropertyStore, key: &PROPERTYKEY, val: &str) {
        let prop = PROPVARIANT::from(val);
        unsafe {
            let _ = store.SetValue(key, &prop);
        }
    }

    pub fn tag_main_window(hwnd_raw: isize) {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let prop = to_wide(WINDOW_PROP_NAME);
        unsafe {
            let _ = SetPropW(hwnd, PCWSTR(prop.as_ptr()), Some(HANDLE(1usize as _)));
        }

        // Bind Taskbar Jump List AppUserModelID + Relaunch Name & Icon directly on HWND
        if let Ok(store) = unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) } {
            set_prop_str(&store, &PKEY_APPUSERMODEL_ID, APP_USER_MODEL_ID);
            if let Ok(exe) = std::env::current_exe() {
                let exe_str = exe.to_string_lossy();
                set_prop_str(
                    &store,
                    &PKEY_APPUSERMODEL_RELAUNCH_COMMAND,
                    &format!("\"{exe_str}\""),
                );
                set_prop_str(
                    &store,
                    &PKEY_APPUSERMODEL_RELAUNCH_ICON_RESOURCE,
                    &format!("{exe_str},-1"),
                );
                set_prop_str(
                    &store,
                    &PKEY_APPUSERMODEL_RELAUNCH_DISPLAY_NAME_RESOURCE,
                    &format!("@{exe_str},-101"),
                );
            } else {
                set_prop_str(
                    &store,
                    &PKEY_APPUSERMODEL_RELAUNCH_DISPLAY_NAME_RESOURCE,
                    APP_DISPLAY_NAME,
                );
            }
            unsafe {
                let _ = store.Commit();
            }
        }

        // Apply crisp native small (24px) & large (64px) window HICONs directly
        if let Some(small) = create_hicon_from_rgba(&crate::icon::generate_rgba(24), 24) {
            unsafe {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(small.0 as isize)),
                );
            }
        }
        if let Some(big) = create_hicon_from_rgba(&crate::icon::generate_rgba(64), 64) {
            unsafe {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(big.0 as isize)),
                );
            }
        }
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let prop = to_wide(WINDOW_PROP_NAME);
        let val = unsafe { GetPropW(hwnd, PCWSTR(prop.as_ptr())) };
        if val.0 as usize == 1 {
            let out_ptr = lparam.0 as *mut HWND;
            unsafe {
                *out_ptr = hwnd;
            }
            return BOOL(0);
        }
        BOOL(1)
    }

    fn focus_existing_window() {
        if let Some(found) = find_existing_window() {
            unsafe {
                if IsIconic(found).as_bool() {
                    let _ = ShowWindow(found, SW_RESTORE);
                } else {
                    let _ = ShowWindow(found, SW_SHOW);
                }
                let _ = SetForegroundWindow(found);
            }
        }
    }

    pub fn apply_dark_titlebar(hwnd_raw: isize) {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let dark_mode: BOOL = BOOL(1);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_mode as *const BOOL as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );

            let black_caption: u32 = 0x0000_0000;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                &black_caption as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );

            let subtle_border: u32 = 0x0018_1818;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &subtle_border as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );

            let white_text: u32 = 0x00FF_FFFF;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                &white_text as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );

            let corner_pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const _ as *const _,
                std::mem::size_of_val(&corner_pref) as u32,
            );
        }
    }

    pub fn open_external_url(url: &str) {
        let lower = url.trim().to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return;
        }
        let wide_url = to_wide(url.trim());
        let wide_open = to_wide("open");
        unsafe {
            ShellExecuteW(
                None,
                PCWSTR(wide_open.as_ptr()),
                PCWSTR(wide_url.as_ptr()),
                None,
                None,
                SW_SHOW,
            );
        }
    }

    pub fn capture_window_screenshot_to_clipboard(hwnd_raw: isize, out_path: &Path) -> bool {
        use std::os::windows::process::CommandExt;
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let path_escaped = out_path.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName System.Drawing,System.Windows.Forms; \
             Add-Type 'using System; using System.Runtime.InteropServices; public class Cap {{ [StructLayout(LayoutKind.Sequential)] public struct RECT {{ public int L,T,R,B; }} [DllImport(\"user32.dll\")] public static extern bool GetWindowRect(IntPtr h, out RECT r); [DllImport(\"user32.dll\")] public static extern bool PrintWindow(IntPtr h, IntPtr d, uint f); }}'; \
             $h = [IntPtr]{hwnd_raw}; $r = New-Object Cap+RECT; \
             if ([Cap]::GetWindowRect($h, [ref]$r)) {{ \
               $w = [Math]::Max(1, $r.R - $r.L); $ht = [Math]::Max(1, $r.B - $r.T); \
               $b = New-Object System.Drawing.Bitmap($w, $ht); \
               $g = [System.Drawing.Graphics]::FromImage($b); \
               $hdc = $g.GetHdc(); [Cap]::PrintWindow($h, $hdc, 2) | Out-Null; $g.ReleaseHdc($hdc); \
               $b.Save('{path_escaped}', [System.Drawing.Imaging.ImageFormat]::Png); \
               [System.Windows.Forms.Clipboard]::SetImage($b); \
               $g.Dispose(); $b.Dispose(); \
             }}"
        );
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &ps])
            .creation_flags(0x0800_0000)
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn open_path_in_default_app(path: &Path) {
        let wide_path = to_wide(&path.to_string_lossy());
        let wide_open = to_wide("open");
        unsafe {
            ShellExecuteW(
                None,
                PCWSTR(wide_open.as_ptr()),
                PCWSTR(wide_path.as_ptr()),
                None,
                None,
                SW_SHOW,
            );
        }
    }

    pub fn pick_download_folder(hwnd_raw: isize, initial_dir: Option<&Path>) -> Option<PathBuf> {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let existing = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(existing | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .ok()?;

            let title = to_wide("Choose download folder for spotdl");
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));

            let default_dir = initial_dir.map(Path::to_path_buf).or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|p| PathBuf::from(p).join("Music"))
                    .filter(|p| p.is_dir())
            });
            if let Some(dir) = default_dir {
                let wide_dir = to_wide(&dir.to_string_lossy());
                if let Ok(item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide_dir.as_ptr()), None)
                {
                    let _ = dialog.SetFolder(&item);
                }
            }

            if dialog.Show(Some(hwnd)).is_err() {
                return None;
            }
            let item = dialog.GetResult().ok()?;
            let raw_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let mut len = 0usize;
            while *raw_pwstr.0.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(raw_pwstr.0, len);
            let path_str = String::from_utf16_lossy(slice);
            CoTaskMemFree(Some(raw_pwstr.0 as *const _));
            if path_str.is_empty() {
                None
            } else {
                Some(PathBuf::from(path_str))
            }
        }
    }

    pub fn launch_spotdl_in_cmd(spotify_url: &str, target_dir: &Path) -> bool {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

        let Some(clean_url) = super::sanitize_spotify_media_url(spotify_url) else {
            return false;
        };

        let cmd_script = format!(
            "title RustMySpotify - spotdl & where spotdl >nul 2>nul & if errorlevel 1 (echo spotdl was not found in PATH. Install it with: pip install spotdl) else (echo Downloading {clean_url} to %CD%... & spotdl {clean_url})"
        );

        std::process::Command::new("cmd.exe")
            .args(["/K", &cmd_script])
            .current_dir(target_dir)
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .is_ok()
    }

    /// Collects the current PID and all descendant process PIDs (WebView2 spawns
    /// audio playback inside child `msedgewebview2.exe` processes).
    fn collect_process_tree_pids() -> HashSet<u32> {
        let root_pid = unsafe { GetCurrentProcessId() };
        let mut tree = HashSet::new();
        tree.insert(root_pid);

        let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return tree;
        };

        let mut pairs = Vec::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        unsafe {
            if Process32FirstW(snapshot, &mut entry).is_ok() {
                loop {
                    pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snapshot);
        }

        // Fixed-point BFS over parent -> child links (typically 2-3 hops)
        loop {
            let mut added = false;
            for &(pid, ppid) in &pairs {
                if tree.contains(&ppid) && tree.insert(pid) {
                    added = true;
                }
            }
            if !added {
                break;
            }
        }

        tree
    }

    unsafe fn apply_volume_to_device(
        device: &IMMDevice,
        pids: &HashSet<u32>,
        level: f32,
        muted: bool,
    ) -> bool {
        let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) })
        else {
            return false;
        };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else {
            return false;
        };
        let Ok(count) = (unsafe { sessions.GetCount() }) else {
            return false;
        };

        let mut applied = false;
        for idx in 0..count {
            let Ok(control) = (unsafe { sessions.GetSession(idx) }) else {
                continue;
            };
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(session_pid) = (unsafe { control2.GetProcessId() }) else {
                continue;
            };
            if !pids.contains(&session_pid) {
                continue;
            }
            if let Ok(simple_vol) = control.cast::<ISimpleAudioVolume>()
                && unsafe { simple_vol.SetMasterVolume(level, std::ptr::null()) }.is_ok()
                && unsafe { simple_vol.SetMute(muted, std::ptr::null()) }.is_ok()
            {
                applied = true;
            }
        }
        applied
    }

    /// Applies per-app WASAPI master volume (0..=100) and mute state to every active
    /// Windows audio session owned by this app or its WebView2 child processes across
    /// all active render endpoints (so Bluetooth / headset switches stay in sync).
    pub fn apply_app_volume(volume_percent: u8, muted: bool) -> bool {
        let pids = collect_process_tree_pids();
        let level = (f32::from(volume_percent.min(100))) / 100.0;

        unsafe {
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return false;
            };

            let mut applied = false;
            if let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
                && let Ok(dev_count) = collection.GetCount()
            {
                for idx in 0..dev_count {
                    if let Ok(device) = collection.Item(idx)
                        && apply_volume_to_device(&device, &pids, level, muted)
                    {
                        applied = true;
                    }
                }
            } else if let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) {
                applied = apply_volume_to_device(&device, &pids, level, muted);
            }

            applied
        }
    }

    unsafe fn default_render_endpoint_id(enumerator: &IMMDeviceEnumerator) -> Option<String> {
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }.ok()?;
        let pwstr = unsafe { device.GetId() }.ok()?;
        let id = unsafe { pwstr.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
        id
    }

    #[derive(Debug)]
    enum RawAudioMsg {
        DefaultChanged(String),
        StateChanged(String, bool),
        CallStarted,
        CallEnded,
    }

    struct AudioQueue {
        wake: HANDLE,
        items: Mutex<VecDeque<RawAudioMsg>>,
    }

    impl AudioQueue {
        fn new() -> Option<Self> {
            let wake = unsafe { CreateEventW(None, false, false, None).ok()? };
            Some(Self {
                wake,
                items: Mutex::new(VecDeque::new()),
            })
        }

        fn push(&self, item: RawAudioMsg) {
            {
                let mut guard = match self.items.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                guard.push_back(item);
            }
            unsafe {
                let _ = SetEvent(self.wake);
            }
        }

        fn take_all(&self) -> VecDeque<RawAudioMsg> {
            let mut guard = match self.items.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            std::mem::take(&mut *guard)
        }
    }

    impl Drop for AudioQueue {
        fn drop(&mut self) {
            if !self.wake.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.wake);
                }
            }
        }
    }

    #[implement(IMMNotificationClient)]
    struct DeviceClient {
        queue: Arc<AudioQueue>,
    }

    impl IMMNotificationClient_Impl for DeviceClient_Impl {
        fn OnDeviceStateChanged(
            &self,
            pwstrdeviceid: &windows::core::PCWSTR,
            dwnewstate: DEVICE_STATE,
        ) -> windows::core::Result<()> {
            if !pwstrdeviceid.is_null()
                && let Ok(id) = unsafe { pwstrdeviceid.to_string() }
            {
                self.queue.push(RawAudioMsg::StateChanged(
                    id,
                    dwnewstate == DEVICE_STATE_ACTIVE,
                ));
            }
            Ok(())
        }

        fn OnDeviceAdded(
            &self,
            _pwstrdeviceid: &windows::core::PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn OnDeviceRemoved(
            &self,
            pwstrdeviceid: &windows::core::PCWSTR,
        ) -> windows::core::Result<()> {
            if !pwstrdeviceid.is_null()
                && let Ok(id) = unsafe { pwstrdeviceid.to_string() }
            {
                self.queue.push(RawAudioMsg::StateChanged(id, false));
            }
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            role: ERole,
            pwstrdefaultdeviceid: &windows::core::PCWSTR,
        ) -> windows::core::Result<()> {
            if flow == eRender && role == eMultimedia {
                let id = if pwstrdefaultdeviceid.is_null() {
                    String::new()
                } else {
                    unsafe { pwstrdefaultdeviceid.to_string() }.unwrap_or_default()
                };
                self.queue.push(RawAudioMsg::DefaultChanged(id));
            }
            Ok(())
        }

        fn OnPropertyValueChanged(
            &self,
            _pwstrdeviceid: &windows::core::PCWSTR,
            _key: &PROPERTYKEY,
        ) -> windows::core::Result<()> {
            Ok(())
        }
    }

    #[implement(IAudioVolumeDuckNotification)]
    struct DuckClient {
        queue: Arc<AudioQueue>,
    }

    impl IAudioVolumeDuckNotification_Impl for DuckClient_Impl {
        fn OnVolumeDuckNotification(
            &self,
            _sessionid: &windows::core::PCWSTR,
            _countcommunicationsessions: u32,
        ) -> windows::core::Result<()> {
            self.queue.push(RawAudioMsg::CallStarted);
            Ok(())
        }

        fn OnVolumeUnduckNotification(
            &self,
            _sessionid: &windows::core::PCWSTR,
        ) -> windows::core::Result<()> {
            self.queue.push(RawAudioMsg::CallEnded);
            Ok(())
        }
    }

    unsafe fn is_personal_endpoint(
        enumerator: &IMMDeviceEnumerator,
        cache: &mut HashMap<String, bool>,
        id: &str,
    ) -> bool {
        if id.is_empty() {
            return false;
        }
        if let Some(&cached) = cache.get(id) {
            return cached;
        }

        let mut personal = false;
        let id_w = to_wide(id);
        if let Ok(dev) = unsafe { enumerator.GetDevice(PCWSTR(id_w.as_ptr())) }
            && let Ok(props) = unsafe { dev.OpenPropertyStore(STGM_READ) }
        {
            if let Ok(mut pv) = unsafe { props.GetValue(&PKEY_AudioEndpoint_FormFactor) } {
                unsafe {
                    if pv.Anonymous.Anonymous.vt == VT_UI4 {
                        let ff = pv.Anonymous.Anonymous.Anonymous.ulVal as i32;
                        personal = ff == Headphones.0 || ff == Headset.0 || ff == Handset.0;
                    }
                    let _ = PropVariantClear(&mut pv);
                }
            }
            if !personal && let Ok(mut pv) = unsafe { props.GetValue(&PKEY_Device_EnumeratorName) }
            {
                unsafe {
                    if pv.Anonymous.Anonymous.vt == VT_LPWSTR
                        && !pv.Anonymous.Anonymous.Anonymous.pwszVal.is_null()
                        && let Ok(enum_name) = pv.Anonymous.Anonymous.Anonymous.pwszVal.to_string()
                    {
                        personal = enum_name.to_ascii_uppercase().starts_with("BTH");
                    }
                    let _ = PropVariantClear(&mut pv);
                }
            }
        }
        cache.insert(id.to_string(), personal);
        personal
    }

    struct DuckSubscription {
        sessions: IAudioSessionManager2,
        session_control: Option<IAudioSessionControl2>,
        client: IAudioVolumeDuckNotification,
    }

    impl Drop for DuckSubscription {
        fn drop(&mut self) {
            unsafe {
                let _ = self.sessions.UnregisterDuckNotification(&self.client);
                if let Some(ref ctrl) = self.session_control {
                    let _ = ctrl.SetDuckingPreference(false);
                }
            }
        }
    }

    unsafe fn register_duck_on_device(
        enumerator: &IMMDeviceEnumerator,
        device_id: &str,
        duck_client: &IAudioVolumeDuckNotification,
    ) -> Option<DuckSubscription> {
        if device_id.is_empty() {
            return None;
        }
        let id_w = to_wide(device_id);
        let dev = unsafe { enumerator.GetDevice(PCWSTR(id_w.as_ptr())) }.ok()?;
        let sessions: IAudioSessionManager2 = unsafe { dev.Activate(CLSCTX_ALL, None) }.ok()?;

        let mut session_control: Option<IAudioSessionControl2> = None;
        let mut session_id_pwstr = windows::core::PWSTR::null();

        if let Ok(ctrl) = unsafe { sessions.GetAudioSessionControl(None, 0) }
            && let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>()
        {
            let _ = unsafe { ctrl2.SetDuckingPreference(true) };
            if let Ok(sid) = unsafe { ctrl2.GetSessionInstanceIdentifier() } {
                session_id_pwstr = sid;
            }
            session_control = Some(ctrl2);
        }

        let reg =
            unsafe { sessions.RegisterDuckNotification(PCWSTR(session_id_pwstr.0), duck_client) };
        if !session_id_pwstr.is_null() {
            unsafe { CoTaskMemFree(Some(session_id_pwstr.0.cast())) };
        }
        if let Err(e) = reg {
            crate::log::warn(
                "audiofocus",
                &format!("call ducking notification unavailable: {e}"),
            );
            return None;
        }

        Some(DuckSubscription {
            sessions,
            session_control,
            client: duck_client.clone(),
        })
    }

    /// Event-driven Windows audio watcher via `IMMNotificationClient` and
    /// `IAudioVolumeDuckNotification`:
    /// - Re-applies per-app volume and WebView2 output routing on endpoint switch
    /// - Detects personal headphone/Bluetooth disconnects for auto-pause
    /// - Handles Teams/Discord/Zoom call ducking without Windows double-ducking
    pub fn start_audio_device_watcher<F: Fn(AudioEvent) + Send + 'static>(on_event: F) {
        let _ = std::thread::Builder::new()
            .name("rms-audio-watcher".to_string())
            .spawn(move || unsafe {
                let co = CoInitializeEx(None, COINIT_MULTITHREADED);
                let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(
                    &MMDeviceEnumerator,
                    None,
                    CLSCTX_ALL,
                ) else {
                    crate::log::warn("audiofocus", "MMDeviceEnumerator unavailable");
                    if co.is_ok() {
                        CoUninitialize();
                    }
                    return;
                };
                let Some(queue) = AudioQueue::new().map(Arc::new) else {
                    return;
                };

                let device_client: IMMNotificationClient = DeviceClient {
                    queue: Arc::clone(&queue),
                }
                .into();
                let duck_client: IAudioVolumeDuckNotification = DuckClient {
                    queue: Arc::clone(&queue),
                }
                .into();

                if let Err(e) = enumerator.RegisterEndpointNotificationCallback(&device_client) {
                    crate::log::warn(
                        "audiofocus",
                        &format!("RegisterEndpointNotificationCallback failed: {e}"),
                    );
                    return;
                }

                let mut personal_cache: HashMap<String, bool> = HashMap::new();
                let mut default_id = default_render_endpoint_id(&enumerator).unwrap_or_default();
                let _ = is_personal_endpoint(&enumerator, &mut personal_cache, &default_id);
                let mut duck_sub = register_duck_on_device(&enumerator, &default_id, &duck_client);
                let mut last_unplugged: Option<String> = None;

                loop {
                    WaitForSingleObject(queue.wake, INFINITE);
                    for msg in queue.take_all() {
                        match msg {
                            RawAudioMsg::StateChanged(id, active) => {
                                if !active
                                    && id == default_id
                                    && is_personal_endpoint(&enumerator, &mut personal_cache, &id)
                                    && last_unplugged.as_deref() != Some(id.as_str())
                                {
                                    last_unplugged = Some(id);
                                    on_event(AudioEvent::HeadphonesDisconnected);
                                } else if active && last_unplugged.as_deref() == Some(id.as_str()) {
                                    last_unplugged = None;
                                }
                            }
                            RawAudioMsg::DefaultChanged(new_id) => {
                                if new_id == default_id {
                                    continue;
                                }
                                let prev_personal = !default_id.is_empty()
                                    && is_personal_endpoint(
                                        &enumerator,
                                        &mut personal_cache,
                                        &default_id,
                                    );
                                let next_personal =
                                    is_personal_endpoint(&enumerator, &mut personal_cache, &new_id);
                                if prev_personal
                                    && !next_personal
                                    && last_unplugged.as_deref() != Some(default_id.as_str())
                                {
                                    last_unplugged = Some(default_id.clone());
                                    on_event(AudioEvent::HeadphonesDisconnected);
                                } else if next_personal {
                                    last_unplugged = None;
                                }
                                default_id = new_id;
                                on_event(AudioEvent::DeviceChanged);
                                drop(duck_sub.take());
                                duck_sub =
                                    register_duck_on_device(&enumerator, &default_id, &duck_client);
                            }
                            RawAudioMsg::CallStarted => on_event(AudioEvent::CallDuckStarted),
                            RawAudioMsg::CallEnded => on_event(AudioEvent::CallDuckEnded),
                        }
                    }
                }
            });
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::AudioEvent;
    use crate::win_shell::TaskbarCommand;

    pub struct SingleInstanceGuard;

    pub fn acquire_single_instance(
        _jump_cmd: Option<TaskbarCommand>,
    ) -> Option<SingleInstanceGuard> {
        Some(SingleInstanceGuard)
    }

    pub fn set_app_user_model_id() {}

    pub fn apply_app_volume(_volume_percent: u8, _muted: bool) -> bool {
        false
    }

    pub fn start_audio_device_watcher<F: Fn(AudioEvent) + Send + 'static>(_on_event: F) {}

    #[cfg(target_os = "macos")]
    pub fn configure_macos_unified_toolbar(ns_window: *mut core::ffi::c_void) {
        use core::ffi::{c_char, c_void};

        #[link(name = "objc", kind = "dylib")]
        unsafe extern "C" {
            fn objc_getClass(name: *const c_char) -> *mut c_void;
            fn sel_registerName(name: *const c_char) -> *mut c_void;
            fn objc_msgSend();
        }

        unsafe {
            if ns_window.is_null() {
                return;
            }
            let msg_alloc: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_init_str: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
            ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const ());
            let msg_str_utf8: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *const c_char,
            ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const ());
            let msg_set_bool: unsafe extern "C" fn(*mut c_void, *mut c_void, bool) =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_responds: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_set_obj: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_set_isize: unsafe extern "C" fn(*mut c_void, *mut c_void, isize) =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_void: unsafe extern "C" fn(*mut c_void, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const ());

            let ns_string_cls = objc_getClass(c"NSString".as_ptr());
            let sel_str_utf8 = sel_registerName(c"stringWithUTF8String:".as_ptr());
            let toolbar_id = msg_str_utf8(
                ns_string_cls,
                sel_str_utf8,
                c"RustMySpotifyToolbar".as_ptr(),
            );

            let ns_toolbar_cls = objc_getClass(c"NSToolbar".as_ptr());
            let sel_alloc = sel_registerName(c"alloc".as_ptr());
            let sel_init_id = sel_registerName(c"initWithIdentifier:".as_ptr());
            let toolbar = msg_init_str(
                msg_alloc(ns_toolbar_cls, sel_alloc),
                sel_init_id,
                toolbar_id,
            );

            if !toolbar.is_null() {
                let sel_responds = sel_registerName(c"respondsToSelector:".as_ptr());
                let sel_set_baseline = sel_registerName(c"setShowsBaselineSeparator:".as_ptr());
                if msg_responds(toolbar, sel_responds, sel_set_baseline) {
                    msg_set_bool(toolbar, sel_set_baseline, false);
                }

                let sel_set_toolbar = sel_registerName(c"setToolbar:".as_ptr());
                msg_set_obj(ns_window, sel_set_toolbar, toolbar);

                // NSWindowToolbarStyleUnified = 3 (macOS 11+)
                let sel_set_style = sel_registerName(c"setToolbarStyle:".as_ptr());
                if msg_responds(ns_window, sel_responds, sel_set_style) {
                    msg_set_isize(ns_window, sel_set_style, 3);
                }
                msg_void(toolbar, sel_registerName(c"release".as_ptr()));
            }
        }
    }

    pub fn open_external_url(url: &str) {
        let lower = url.trim().to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return;
        }
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(url).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }

    pub fn capture_window_screenshot_to_clipboard(
        _hwnd_raw: isize,
        out_path: &std::path::Path,
    ) -> bool {
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("screencapture")
                .args(["-x", "-c", &out_path.to_string_lossy()])
                .status()
                .is_ok_and(|s| s.success());
            return out_path.exists();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let ok = std::process::Command::new("gnome-screenshot")
                .args(["-w", "-f", &out_path.to_string_lossy()])
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                let _ = std::process::Command::new("xclip")
                    .args([
                        "-selection",
                        "clipboard",
                        "-t",
                        "image/png",
                        "-i",
                        &out_path.to_string_lossy(),
                    ])
                    .spawn();
            }
            return ok;
        }
        #[allow(unreachable_code)]
        false
    }

    pub fn open_path_in_default_app(path: &std::path::Path) {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(path).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }

    pub fn pick_download_folder(
        _hwnd_raw: isize,
        initial_dir: Option<&std::path::Path>,
    ) -> Option<std::path::PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("osascript")
                .args([
                    "-e",
                    "POSIX path of (choose folder with prompt \"Choose download folder for spotdl\")",
                ])
                .output()
                .ok()?;
            if output.status.success() {
                let p = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !p.is_empty() {
                    return Some(std::path::PathBuf::from(p));
                }
            }
            initial_dir.map(std::path::Path::to_path_buf)
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Ok(out) = std::process::Command::new("zenity")
                .args([
                    "--file-selection",
                    "--directory",
                    "--title=Choose download folder for spotdl",
                ])
                .output()
                && out.status.success()
            {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !p.is_empty() {
                    return Some(std::path::PathBuf::from(p));
                }
            }
            if let Ok(out) = std::process::Command::new("kdialog")
                .args(["--getexistingdirectory", "."])
                .output()
                && out.status.success()
            {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !p.is_empty() {
                    return Some(std::path::PathBuf::from(p));
                }
            }
            initial_dir.map(std::path::Path::to_path_buf).or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| std::path::PathBuf::from(h).join("Music"))
                    .filter(|p| p.is_dir())
                    .or_else(|| std::env::var_os("HOME").map(std::path::PathBuf::from))
            })
        }
    }

    pub fn launch_spotdl_in_cmd(spotify_url: &str, target_dir: &std::path::Path) -> bool {
        let Some(clean_url) = super::sanitize_spotify_media_url(spotify_url) else {
            return false;
        };

        #[cfg(target_os = "macos")]
        {
            let dir_escaped = target_dir.to_string_lossy().replace('\'', "'\\''");
            let cmd = format!(
                "cd '{}' && (command -v spotdl >/dev/null 2>&1 && spotdl {} || echo 'spotdl not found. Install with: pip install spotdl')",
                dir_escaped, clean_url
            );
            let apple = format!(
                "tell application \"Terminal\"\nactivate\ndo script \"{}\"\nend tell",
                cmd.replace('\\', "\\\\").replace('"', "\\\"")
            );
            std::process::Command::new("osascript")
                .args(["-e", &apple])
                .spawn()
                .is_ok()
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let shell_cmd = format!(
                "if command -v spotdl >/dev/null 2>&1; then spotdl {clean_url}; else echo 'spotdl not found. Install with: pip install spotdl'; fi; echo ''; read -p 'Press Enter to close...' _"
            );
            for (term, args) in [
                ("x-terminal-emulator", vec!["-e", "sh", "-c", &shell_cmd]),
                ("gnome-terminal", vec!["--", "sh", "-c", &shell_cmd]),
                ("konsole", vec!["-e", "sh", "-c", &shell_cmd]),
                (
                    "xfce4-terminal",
                    vec!["-e", &format!("sh -c \"{shell_cmd}\"")],
                ),
                ("kitty", vec!["sh", "-c", &shell_cmd]),
                ("alacritty", vec!["-e", "sh", "-c", &shell_cmd]),
                ("xterm", vec!["-e", "sh", "-c", &shell_cmd]),
            ] {
                if std::process::Command::new(term)
                    .args(&args)
                    .current_dir(target_dir)
                    .spawn()
                    .is_ok()
                {
                    return true;
                }
            }
            false
        }
    }
}

pub fn is_spotdl_installed() -> bool {
    let exe_name = if cfg!(target_os = "windows") {
        "spotdl.exe"
    } else {
        "spotdl"
    };

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(exe_name).is_file() {
                return true;
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(home) = std::env::var_os("HOME") {
        let base = std::path::PathBuf::from(home);
        for extra in [
            base.join(".local/bin"),
            std::path::PathBuf::from("/opt/homebrew/bin"),
        ] {
            if extra.join(exe_name).is_file() {
                return true;
            }
        }
    }

    false
}

pub fn sanitize_spotify_media_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix("https://open.spotify.com/")?;
    let clean = rest.split(['?', '#']).next()?;
    let mut parts = clean.split('/');
    let kind = parts.next()?;
    let id = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !matches!(
        kind,
        "track" | "playlist" | "album" | "artist" | "episode" | "show"
    ) {
        return None;
    }
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(format!("https://open.spotify.com/{kind}/{id}"))
}

pub fn parse_jump_command_arg<I, S>(args: I) -> Option<crate::win_shell::TaskbarCommand>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg.as_ref().eq_ignore_ascii_case("--command") {
            let val = iter.next()?;
            return match val.as_ref().to_ascii_lowercase().as_str() {
                "play-pause" => Some(crate::win_shell::TaskbarCommand::PlayPause),
                "next" => Some(crate::win_shell::TaskbarCommand::Next),
                "previous" | "prev" => Some(crate::win_shell::TaskbarCommand::Prev),
                _ => None,
            };
        }
    }
    None
}

pub use imp::{
    acquire_single_instance, apply_app_volume, capture_window_screenshot_to_clipboard,
    launch_spotdl_in_cmd, open_external_url, open_path_in_default_app, pick_download_folder,
    set_app_user_model_id, start_audio_device_watcher,
};

#[cfg(target_os = "windows")]
pub use imp::{apply_dark_titlebar, tag_main_window};

#[cfg(target_os = "macos")]
pub use imp::configure_macos_unified_toolbar;

#[cfg(test)]
mod tests {
    use super::{parse_jump_command_arg, sanitize_spotify_media_url};
    use crate::win_shell::TaskbarCommand;

    #[test]
    fn parses_jump_list_command_cli_args() {
        assert_eq!(
            parse_jump_command_arg(["rustmyspotify.exe", "--command", "play-pause"]),
            Some(TaskbarCommand::PlayPause)
        );
        assert_eq!(
            parse_jump_command_arg(["rustmyspotify.exe", "--command", "next"]),
            Some(TaskbarCommand::Next)
        );
        assert_eq!(
            parse_jump_command_arg(["rustmyspotify.exe", "--command", "previous"]),
            Some(TaskbarCommand::Prev)
        );
        assert_eq!(
            parse_jump_command_arg(["rustmyspotify.exe", "--command", "unknown"]),
            None
        );
        assert_eq!(parse_jump_command_arg(["rustmyspotify.exe"]), None);
    }

    #[test]
    fn sanitizes_spotify_media_urls_safely() {
        assert_eq!(
            sanitize_spotify_media_url(
                "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc&pt=1"
            ),
            Some("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".to_string())
        );
        assert_eq!(
            sanitize_spotify_media_url("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"),
            Some("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC".to_string())
        );
        assert_eq!(
            sanitize_spotify_media_url("https://open.spotify.com/album/1ATL5GLyefJaxhQzSPVrLX"),
            Some("https://open.spotify.com/album/1ATL5GLyefJaxhQzSPVrLX".to_string())
        );
        assert_eq!(
            sanitize_spotify_media_url("https://open.spotify.com/"),
            None
        );
        assert_eq!(
            sanitize_spotify_media_url("https://open.spotify.com/track/abc&&calc.exe"),
            None
        );
        assert_eq!(
            sanitize_spotify_media_url("https://evil.com/track/123"),
            None
        );
    }
}
