#![cfg_attr(not(test), windows_subsystem = "windows")]

mod adblock_engine;
mod content_filter;
mod discord_rpc;
mod hotkeys;
mod http;
mod icon;
mod icon_math;
mod ipc;
mod log;
mod lyrics;
mod mini_player;
mod notifications;
mod platform;
mod romanize;
mod scripts;
mod sha256;
mod shortcuts;
mod state;
mod stats;
mod tier2;
mod updater;
mod win_shell;

#[cfg(target_os = "windows")]
use adblock_engine::BlockAction;
use adblock_engine::{AdblockEngine, custom_filters_path};
use platform::AudioEvent;
use state::{AppSettings, WindowGeometry};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
#[cfg(not(target_os = "macos"))]
use tao::dpi::LogicalPosition;
#[cfg(not(target_os = "macos"))]
use tao::dpi::PhysicalSize;
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
#[cfg(not(target_os = "macos"))]
use tao::window::Theme as TaoTheme;
use tao::window::WindowBuilder;
#[cfg(not(target_os = "macos"))]
use tray_icon::TrayIconBuilder;
#[cfg(target_os = "macos")]
use tray_icon::menu::AboutMetadata;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use updater::StagedUpdate;
use win_shell::{TaskbarCommand, TaskbarMediaBar};
#[cfg(not(target_os = "macos"))]
use wry::Rect;
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, WebContext,
    WebViewBuilder,
};

#[cfg(target_os = "macos")]
use tao::platform::macos::{WindowBuilderExtMacOS, WindowExtMacOS};

#[cfg(target_os = "linux")]
use gtk::prelude::*;
#[cfg(target_os = "linux")]
use tao::platform::unix::WindowExtUnix;
#[cfg(target_os = "linux")]
use wry::WebViewBuilderExtUnix;

#[cfg(target_os = "windows")]
use tao::platform::windows::{EventLoopBuilderExtWindows, WindowExtWindows};
#[cfg(target_os = "windows")]
use wry::{
    MemoryUsageLevel, ScrollBarStyle, Theme as WryTheme, WebViewBuilderExtWindows,
    WebViewExtWindows,
};

#[cfg(not(target_os = "macos"))]
const TITLEBAR_HEIGHT: u32 = 38;

#[cfg(not(target_os = "macos"))]
fn titlebar_bounds(logical_w: u32) -> Rect {
    Rect {
        position: LogicalPosition::new(0, 0).into(),
        size: LogicalSize::new(logical_w.max(1), TITLEBAR_HEIGHT).into(),
    }
}

#[cfg(not(target_os = "macos"))]
fn spotify_bounds(logical_w: u32, logical_h: u32) -> Rect {
    Rect {
        position: LogicalPosition::new(0, TITLEBAR_HEIGHT as i32).into(),
        size: LogicalSize::new(
            logical_w.max(1),
            logical_h.saturating_sub(TITLEBAR_HEIGHT).max(1),
        )
        .into(),
    }
}

#[cfg(not(target_os = "macos"))]
fn js_quote(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
        .replace('\r', "");
    format!("\"{escaped}\"")
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug)]
enum UserEvent {
    TitleChanged(String),
    PageFinished(String),
    IpcMessage(String),
    BlockedIncremented,
    UpdateStaged(StagedUpdate),
    UpdateCheckedNone,
    Audio(AudioEvent),
    ReapplyAppVolume,
    Taskbar(TaskbarCommand),
    TrayClick(TrayIconEvent),
    TrayMenu(MenuEvent),
    Tier2(tier2::Tier2Event),
}

fn main() {
    let data_dir = state::app_data_dir();
    if std::env::args().any(|arg| arg == "--smoke-test") {
        log::init(&data_dir);
        let _ = WindowGeometry::load(&data_dir.join("window.cfg"));
        let _ = AppSettings::load(&data_dir.join("app.cfg"));
        let _ = AdblockEngine::load_or_build(&data_dir);
        updater::cleanup_old_binary(&data_dir);
        log::info("smoke", "headless smoke test passed");
        log::shutdown();
        return;
    }

    let jump_cmd = platform::parse_jump_command_arg(std::env::args());
    let Some(_single_instance) = platform::acquire_single_instance(jump_cmd) else {
        return;
    };

    log::init(&data_dir);
    log::install_panic_hook(&data_dir);
    updater::cleanup_old_binary(&data_dir);
    platform::set_app_user_model_id();
    win_shell::apply_dark_tray_menu_theme();

    let enable_devtools = std::env::args().any(|arg| arg == "--devtools");
    #[cfg(target_os = "windows")]
    let enable_cdp = std::env::args().any(|arg| arg == "--cdp");

    let profile_dir = data_dir.join("profile");
    let geom_path = data_dir.join("window.cfg");
    let app_cfg_path = data_dir.join("app.cfg");
    let filters_file = custom_filters_path(&data_dir);

    let mut geometry = WindowGeometry::load(&geom_path);
    let mut settings = AppSettings::load(&app_cfg_path);
    let mut startup_notices = state::take_recovery_notices();
    if let Some(crash_log) = log::take_unreported_crash(&data_dir) {
        log::warn(
            "crash",
            &format!("previous session panicked; log at {}", crash_log.display()),
        );
        startup_notices.push("Recovered from previous crash — crash log saved".to_string());
    }

    let adblock = Rc::new(RefCell::new(AdblockEngine::load_or_build(&data_dir)));
    let shield_enabled = Rc::new(Cell::new(settings.shield_enabled));
    let blocked_count = Rc::new(Cell::new(0u64));
    let current_url = Rc::new(RefCell::new(scripts::SPOTIFY_URL.to_string()));

    let mut event_loop_builder = EventLoopBuilder::<UserEvent>::with_user_event();
    #[cfg(target_os = "windows")]
    event_loop_builder.with_theme(Some(TaoTheme::Dark));
    #[cfg(target_os = "windows")]
    let native_kbd_rx = {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, MSG, WM_KEYDOWN, WM_SYSKEYDOWN,
        };

        let (tx, rx) = std::sync::mpsc::channel::<String>();
        event_loop_builder.with_msg_hook(move |raw| {
            // SAFETY: tao passes a pointer to a live MSG for the duration of the call.
            let msg = unsafe { &*(raw as *const MSG) };
            if !matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
                return false;
            }
            // Keys addressed to a WebView2 control (or its inner Chromium windows)
            // are handled by the injected JS bridge, which also covers the separated
            // titlebar. Only keys that land on the native top-level window fall
            // through to here — the classic "Alt+Tab / tray restore loses webview
            // focus" gap where Space and friends would otherwise do nothing.
            let mut class_buf = [0u16; 48];
            let class_len = unsafe { GetClassNameW(msg.hwnd, &mut class_buf) };
            if class_len > 0 {
                let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
                if class_name == "WRY_WEBVIEW"
                    || class_name.contains("Chrome")
                    || class_name == "MSCTFIME UI"
                {
                    return false;
                }
            }
            if let Some(command) = native_kbd_command(msg) {
                let _ = tx.send(command.to_string());
                return true;
            }
            false
        });
        rx
    };
    let event_loop = event_loop_builder.build();
    #[cfg(target_os = "windows")]
    {
        let kbd_proxy = event_loop.create_proxy();
        std::thread::spawn(move || {
            while let Ok(command) = native_kbd_rx.recv() {
                let _ = kbd_proxy.send_event(UserEvent::IpcMessage(command));
            }
        });
    }
    #[cfg(target_os = "macos")]
    let _app_menu = init_macos_menu_bar();

    let tray_proxy = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = tray_proxy.send_event(UserEvent::TrayClick(event));
    }));

    let menu_proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = menu_proxy.send_event(UserEvent::TrayMenu(event));
    })));

    let win_icon = icon::window_icon();

    let mut window_builder = WindowBuilder::new()
        .with_title("RustMySpotify")
        .with_maximized(geometry.maximized)
        .with_window_icon(win_icon.clone())
        .with_visible(false);

    #[cfg(target_os = "macos")]
    {
        window_builder = window_builder
            .with_decorations(true)
            .with_inner_size(LogicalSize::new(
                f64::from(geometry.width.max(960)),
                f64::from(geometry.height.max(640)),
            ))
            .with_min_inner_size(LogicalSize::new(900.0, 600.0))
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
            .with_movable_by_window_background(false)
            .with_theme(None);
    }

    #[cfg(not(target_os = "macos"))]
    {
        window_builder = window_builder
            .with_decorations(false)
            .with_inner_size(PhysicalSize::new(geometry.width, geometry.height))
            .with_min_inner_size(LogicalSize::new(640.0, 480.0))
            .with_theme(Some(TaoTheme::Dark));
    }

    if let (Some(x), Some(y)) = (geometry.x, geometry.y) {
        window_builder = window_builder.with_position(PhysicalPosition::new(x, y));
    }

    let window = window_builder
        .build(&event_loop)
        .expect("Failed to create application window");

    #[cfg(target_os = "macos")]
    platform::configure_macos_unified_toolbar(window.ns_window());

    #[cfg(target_os = "windows")]
    let hwnd = window.hwnd();
    #[cfg(not(target_os = "windows"))]
    let hwnd = 0isize;

    #[cfg(target_os = "windows")]
    {
        platform::tag_main_window(hwnd);
        platform::apply_dark_titlebar(hwnd);
        window.set_taskbar_icon(win_icon);
        let tb_proxy = event_loop.create_proxy();
        win_shell::install_taskbar_hook(hwnd, move |cmd| {
            let _ = tb_proxy.send_event(UserEvent::Taskbar(cmd));
        });
        win_shell::register_windows_shell(&data_dir);
    }

    let mut web_context = WebContext::new(Some(profile_dir));

    #[cfg(target_os = "linux")]
    let gtk_fixed = {
        let fixed = gtk::Fixed::new();
        if let Some(vbox) = window.default_vbox() {
            vbox.pack_start(&fixed, true, true, 0);
            fixed.show_all();
        }
        fixed
    };

    #[cfg(not(target_os = "macos"))]
    let init_logical = window.inner_size().to_logical::<u32>(window.scale_factor());

    #[cfg(not(target_os = "macos"))]
    let mut bar_web_context = WebContext::new(Some(data_dir.join("bar-profile")));

    #[cfg(not(target_os = "macos"))]
    let titlebar_webview = {
        let bar_ipc_proxy = event_loop.create_proxy();
        #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
        let mut bar_builder = WebViewBuilder::new_with_web_context(&mut bar_web_context)
            .with_background_color((12, 12, 14, 255))
            .with_devtools(enable_devtools)
            .with_hotkeys_zoom(false)
            .with_bounds(titlebar_bounds(init_logical.width))
            .with_html(scripts::TITLEBAR_HTML)
            .with_ipc_handler(move |req| {
                let _ = bar_ipc_proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
            });
        #[cfg(target_os = "windows")]
        {
            bar_builder = bar_builder
                .with_theme(WryTheme::Dark)
                .with_browser_accelerator_keys(enable_devtools)
                .with_default_context_menus(enable_devtools);
        }
        #[cfg(target_os = "windows")]
        let bar = bar_builder
            .build_as_child(&window)
            .expect("Failed to initialize separated titlebar WebView2");
        #[cfg(target_os = "linux")]
        let bar = bar_builder
            .build_gtk(&gtk_fixed)
            .expect("Failed to initialize separated titlebar WebKitGTK");
        bar
    };

    let base_init_script = scripts::build_init_script();
    #[cfg(not(target_os = "macos"))]
    let spotify_init_script = format!("window.__rmsSeparateBar = true;\n{base_init_script}");
    #[cfg(target_os = "macos")]
    let spotify_init_script = base_init_script;

    let title_proxy = event_loop.create_proxy();
    let load_proxy = event_loop.create_proxy();
    let ipc_proxy = event_loop.create_proxy();

    let mut webview_builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_background_color((0, 0, 0, 255))
        .with_autoplay(true)
        .with_devtools(enable_devtools)
        .with_hotkeys_zoom(false)
        .with_back_forward_navigation_gestures(cfg!(target_os = "macos"))
        .with_general_autofill_enabled(false)
        .with_clipboard(true)
        .with_initialization_script(&spotify_init_script)
        .with_permission_handler(|kind| match kind {
            PermissionKind::Autoplay
            | PermissionKind::MediaKeySystemAccess
            | PermissionKind::ClipboardRead => PermissionResponse::Allow,
            _ => PermissionResponse::Deny,
        })
        .with_document_title_changed_handler(move |title| {
            let _ = title_proxy.send_event(UserEvent::TitleChanged(title));
        })
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = load_proxy.send_event(UserEvent::PageFinished(url));
            }
        })
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
        })
        .with_navigation_handler(|url| {
            if scripts::is_allowed_in_app_url(&url) {
                true
            } else {
                platform::open_external_url(&url);
                false
            }
        })
        .with_new_window_req_handler(|url, _features| {
            if scripts::is_auth_popup_url(&url) {
                NewWindowResponse::Allow
            } else if scripts::is_google_recaptcha_url(&url) {
                NewWindowResponse::Deny
            } else {
                platform::open_external_url(&url);
                NewWindowResponse::Deny
            }
        });

    #[cfg(target_os = "macos")]
    {
        webview_builder = webview_builder.with_user_agent(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.4 Safari/605.1.15",
        );
    }

    #[cfg(target_os = "windows")]
    {
        let mut browser_args = String::from(
            "--autoplay-policy=no-user-gesture-required \
             --disable-background-timer-throttling \
             --disable-backgrounding-occluded-windows \
             --disable-renderer-backgrounding \
             --disable-domain-reliability \
             --no-pings \
             --disk-cache-size=268435456 \
             --disable-features=msWebOOUI,msPdfOOUI,Translate \
             --enable-gpu-rasterization",
        );
        if enable_cdp {
            browser_args.push_str(" --remote-debugging-port=9230");
        }
        webview_builder = webview_builder
            .with_theme(WryTheme::Dark)
            .with_scroll_bar_style(ScrollBarStyle::FluentOverlay)
            .with_browser_accelerator_keys(enable_devtools)
            .with_default_context_menus(enable_devtools)
            .with_additional_browser_args(&browser_args);
    }

    #[cfg(not(target_os = "macos"))]
    {
        webview_builder =
            webview_builder.with_bounds(spotify_bounds(init_logical.width, init_logical.height));
    }

    #[cfg(target_os = "macos")]
    let webview = webview_builder
        .build(&window)
        .expect("Failed to initialize embedded WebKit");
    #[cfg(target_os = "windows")]
    let webview = webview_builder
        .build_as_child(&window)
        .expect("Failed to initialize embedded WebView2");
    #[cfg(target_os = "linux")]
    let webview = webview_builder
        .build_gtk(&gtk_fixed)
        .expect("Failed to initialize embedded WebKitGTK");

    #[cfg(target_os = "windows")]
    install_webview2_adblocker(
        &webview,
        Rc::clone(&adblock),
        Rc::clone(&shield_enabled),
        Rc::clone(&blocked_count),
        Rc::clone(&current_url),
        event_loop.create_proxy(),
    );

    let _ = webview.load_url(scripts::SPOTIFY_URL);

    // Tray menu setup
    let tray_menu = Menu::new();
    let item_toggle = MenuItem::new("Show / Hide Spotify", true, None);
    let item_play_pause = MenuItem::new("Play / Pause", true, None);
    let item_next = MenuItem::new("Next Track", true, None);
    let item_prev = MenuItem::new("Previous Track", true, None);

    let item_vol_mute = MenuItem::new(
        if settings.app_muted {
            "Unmute App"
        } else {
            "Mute App"
        },
        true,
        None,
    );
    let item_vol_100 = MenuItem::new("100%", true, None);
    let item_vol_75 = MenuItem::new("75%", true, None);
    let item_vol_50 = MenuItem::new("50%", true, None);
    let item_vol_25 = MenuItem::new("25%", true, None);
    let item_vol_10 = MenuItem::new("10%", true, None);
    let vol_submenu = Submenu::with_items(
        format_volume_menu_label(settings.app_volume, settings.app_muted),
        true,
        &[
            &item_vol_mute,
            &PredefinedMenuItem::separator(),
            &item_vol_100,
            &item_vol_75,
            &item_vol_50,
            &item_vol_25,
            &item_vol_10,
        ],
    )
    .expect("Failed to create volume submenu");

    let item_shield = MenuItem::new(
        format_shield_menu_label(settings.shield_enabled, 0),
        true,
        None,
    );
    let item_edit_filters = MenuItem::new("Edit Custom Filters...", true, None);
    let item_reload_filters = MenuItem::new("Reload Filters", true, None);
    let item_update = MenuItem::new(
        format!("Check for Updates (v{})", updater::CURRENT_VERSION),
        true,
        None,
    );
    let item_reload = MenuItem::new("Reload Player", true, None);
    let item_feedback = MenuItem::new("Send Feedback / Feature Request...", true, None);
    let item_mini = MenuItem::new("Mini Player", true, None);
    let item_private = MenuItem::new(
        if settings.is_private_session_active(state::unix_now_secs()) {
            "Private Session: On (6h)"
        } else {
            "Private Session: Off"
        },
        true,
        None,
    );
    let item_quit = MenuItem::new("Quit", true, None);

    let _ = tray_menu.append_items(&[
        &item_toggle,
        &item_mini,
        &PredefinedMenuItem::separator(),
        &item_play_pause,
        &item_next,
        &item_prev,
        &vol_submenu,
        &PredefinedMenuItem::separator(),
        &item_private,
        &item_shield,
        &item_edit_filters,
        &item_reload_filters,
        &PredefinedMenuItem::separator(),
        &item_update,
        &item_feedback,
        &item_reload,
        &item_quit,
    ]);

    let toggle_id = item_toggle.id().clone();
    let mini_id = item_mini.id().clone();
    let private_id = item_private.id().clone();
    let play_pause_id = item_play_pause.id().clone();
    let next_id = item_next.id().clone();
    let prev_id = item_prev.id().clone();
    let vol_mute_id = item_vol_mute.id().clone();
    let vol_100_id = item_vol_100.id().clone();
    let vol_75_id = item_vol_75.id().clone();
    let vol_50_id = item_vol_50.id().clone();
    let vol_25_id = item_vol_25.id().clone();
    let vol_10_id = item_vol_10.id().clone();
    let shield_id = item_shield.id().clone();
    let edit_filters_id = item_edit_filters.id().clone();
    let reload_filters_id = item_reload_filters.id().clone();
    let update_id = item_update.id().clone();
    let reload_id = item_reload.id().clone();
    let feedback_id = item_feedback.id().clone();
    let quit_id = item_quit.id().clone();

    #[cfg(target_os = "macos")]
    let tray_icon: Option<tray_icon::TrayIcon> = {
        let _ = tray_menu;
        None
    };
    #[cfg(not(target_os = "macos"))]
    let tray_icon = icon::tray_icon().and_then(|ic| {
        TrayIconBuilder::new()
            .with_menu(Box::new(tray_menu))
            .with_tooltip("RustMySpotify")
            .with_icon(ic)
            .build()
            .ok()
    });

    window.set_visible(true);
    let _ = webview.focus();

    let mut taskbar_bar = TaskbarMediaBar::new(hwnd);
    if let Some(ref mut bar) = taskbar_bar {
        bar.ensure_buttons(false, settings.app_volume, settings.app_muted);
    }

    let mut is_hidden = false;
    let mut is_playing = false;
    let mut paused_by_call = false;
    let mut last_progress: Option<u16> = None;
    let mut staged_update: Option<StagedUpdate> = None;
    let mut spotdl_available = platform::is_spotdl_installed();
    let mut account_tier = String::from("unknown");
    let mut manual_shield_override = false;
    #[cfg(not(target_os = "macos"))]
    let mut current_title = String::from("RustMySpotify");
    #[cfg(not(target_os = "macos"))]
    let mut last_dl_ready = false;
    let update_proxy = event_loop.create_proxy();

    spawn_update_check(update_proxy.clone(), true);

    let audio_watch_proxy = event_loop.create_proxy();
    platform::start_audio_device_watcher(move |ev| {
        let _ = audio_watch_proxy.send_event(UserEvent::Audio(ev));
    });
    let audio_retry_proxy = event_loop.create_proxy();
    let tier2_proxy = event_loop.create_proxy();
    let mut tier2 = tier2::Tier2Coordinator::new(
        data_dir.clone(),
        &settings,
        hwnd,
        tier2_proxy.clone(),
        UserEvent::Tier2,
    );

    event_loop.run(move |event, elwt, control_flow| {
        *control_flow = ControlFlow::Wait;
        #[cfg(not(target_os = "macos"))]
        let titlebar_opt: Option<&wry::WebView> = Some(&titlebar_webview);
        #[cfg(target_os = "macos")]
        let titlebar_opt: Option<&wry::WebView> = None;

        match event {
            Event::WindowEvent {
                window_id,
                event: ref win_ev,
                ..
            } if tier2.mini_window_id() == Some(window_id) => {
                tier2.handle_mini_window_event(
                    window_id,
                    win_ev,
                    &webview,
                    &mut settings,
                    &app_cfg_path,
                );
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                tier2.flush_on_exit();
                save_state_and_exit(
                    &window,
                    &mut geometry,
                    &geom_path,
                    &settings,
                    &app_cfg_path,
                    staged_update.take(),
                );
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. },
                ..
            } => {
                #[cfg(not(target_os = "macos"))]
                {
                    let logical = window.inner_size().to_logical::<u32>(window.scale_factor());
                    let _ = titlebar_webview.set_bounds(titlebar_bounds(logical.width));
                    let _ = webview.set_bounds(spotify_bounds(logical.width, logical.height));
                }
                #[cfg(target_os = "windows")]
                {
                    let level = if window.is_minimized() || is_hidden {
                        MemoryUsageLevel::Low
                    } else {
                        MemoryUsageLevel::Normal
                    };
                    let _ = webview.set_memory_usage_level(level);
                }
                sync_all_views(
                    &webview,
                    titlebar_opt,
                    shield_enabled.get(),
                    blocked_count.get(),
                    &settings,
                    window.is_maximized(),
                    staged_update.as_ref().map(|u| u.version.as_str()),
                    spotdl_available,
                    &account_tier,
                );
            }
            Event::UserEvent(user_event) => match user_event {
                UserEvent::TitleChanged(raw_title) => {
                    let clean = raw_title.trim();
                    let clean_lower = clean.to_ascii_lowercase();
                    let display_title = if clean.is_empty()
                        || clean_lower == "spotify"
                        || clean_lower.starts_with("spotify – web player")
                        || clean_lower.starts_with("spotify - web player")
                    {
                        "RustMySpotify"
                    } else {
                        clean
                    };
                    window.set_title(display_title);
                    #[cfg(not(target_os = "macos"))]
                    {
                        current_title = display_title.to_string();
                        let _ = titlebar_webview.evaluate_script(&format!(
                            "window.__rmsBarTitle?.({});",
                            js_quote(display_title)
                        ));
                    }
                    if let Some(ref tray) = tray_icon {
                        let _ = tray.set_tooltip(Some(display_title));
                    }
                    platform::apply_app_volume(settings.app_volume, settings.app_muted);
                    tier2.sync_bridge(&webview, &settings);
                }
                UserEvent::PageFinished(url) => {
                    if url.starts_with("chrome-error://") {
                        let _ = webview.load_html(scripts::OFFLINE_HTML);
                        return;
                    }
                    *current_url.borrow_mut() = url.clone();
                    if shield_enabled.get() {
                        let css = adblock.borrow().cosmetic_css(&url);
                        if !css.is_empty() {
                            let _ = webview.evaluate_script(&scripts::build_cosmetic_css_script(&css));
                        }
                    }
                    sync_all_views(
                        &webview,
                        titlebar_opt,
                        shield_enabled.get(),
                        blocked_count.get(),
                        &settings,
                        window.is_maximized(),
                        staged_update.as_ref().map(|u| u.version.as_str()),
                        spotdl_available,
                        &account_tier,
                    );
                    platform::apply_app_volume(settings.app_volume, settings.app_muted);
                    tier2.sync_bridge(&webview, &settings);
                }
                UserEvent::BlockedIncremented => {
                    let count = blocked_count.get();
                    item_shield.set_text(format_shield_menu_label(shield_enabled.get(), count));
                    sync_all_views(
                        &webview,
                        titlebar_opt,
                        shield_enabled.get(),
                        count,
                        &settings,
                        window.is_maximized(),
                        staged_update.as_ref().map(|u| u.version.as_str()),
                        spotdl_available,
                        &account_tier,
                    );
                }
                UserEvent::UpdateStaged(update) => {
                    item_update.set_text(format!("Restart & Update to v{}", update.version));
                    let ver = update.version.clone();
                    staged_update = Some(update);
                    sync_all_views(
                        &webview,
                        titlebar_opt,
                        shield_enabled.get(),
                        blocked_count.get(),
                        &settings,
                        window.is_maximized(),
                        Some(&ver),
                        spotdl_available,
                        &account_tier,
                    );
                    send_toast(&webview, titlebar_opt, &format!("Update v{ver} ready"));
                }
                UserEvent::UpdateCheckedNone => {
                    send_toast(
                        &webview,
                        titlebar_opt,
                        &format!("Up to date (v{})", updater::CURRENT_VERSION),
                    );
                }
                UserEvent::IpcMessage(msg) => {
                    let Ok(cmd) = msg.parse::<ipc::IpcCommand>() else {
                        return;
                    };
                    match cmd {
                        ipc::IpcCommand::Retry => {
                            let _ = webview.load_url(scripts::SPOTIFY_URL);
                        }
                        ipc::IpcCommand::BarReady => {
                            #[cfg(not(target_os = "macos"))]
                            {
                                sync_webview_state(
                                    &titlebar_webview,
                                    shield_enabled.get(),
                                    blocked_count.get(),
                                    &settings,
                                    window.is_maximized(),
                                    staged_update.as_ref().map(|u| u.version.as_str()),
                                    spotdl_available,
                                    &account_tier,
                                );
                                let _ = titlebar_webview.evaluate_script(&format!(
                                    "window.__rmsSync?.({{canDownload:{last_dl_ready}}});window.__rmsBarTitle?.({});",
                                    js_quote(&current_title)
                                ));
                            }
                        }
                        ipc::IpcCommand::BarToggleVol => {
                            let _ = webview.focus();
                            let _ = webview.evaluate_script("window.__rmsToggleBarPopover?.();");
                        }
                        ipc::IpcCommand::BarDlClick => {
                            let _ = webview.evaluate_script("window.__rmsTriggerBarDownload?.();");
                        }
                        ipc::IpcCommand::FocusSpotify => {
                            let _ = webview.focus();
                        }
                        ipc::IpcCommand::FocusBar => {
                            #[cfg(not(target_os = "macos"))]
                            {
                                let _ = titlebar_webview.focus();
                                let _ = titlebar_webview.evaluate_script("window.__rmsFocusBar?.();");
                            }
                        }
                        ipc::IpcCommand::KbdPlayPause => {
                            tier2.toasts.note_media_control();
                            let _ = webview.evaluate_script("window.__rmsPlayPause?.();");
                        }
                        ipc::IpcCommand::KbdNext => {
                            tier2.toasts.note_media_control();
                            let _ = webview.evaluate_script("window.__rmsNextTrack?.();");
                        }
                        ipc::IpcCommand::KbdPrev => {
                            tier2.toasts.note_media_control();
                            let _ = webview.evaluate_script("window.__rmsPrevTrack?.();");
                        }
                        ipc::IpcCommand::KbdSeekBack => {
                            let _ = webview.evaluate_script("window.__rmsSeekDelta?.(-10);");
                        }
                        ipc::IpcCommand::KbdSeekFwd => {
                            let _ = webview.evaluate_script("window.__rmsSeekDelta?.(10);");
                        }
                        ipc::IpcCommand::KbdSearch => {
                            let _ = webview.focus();
                            let _ = webview.evaluate_script("window.__rmsOpenSearch?.();");
                        }
                        ipc::IpcCommand::KbdHelp => {
                            let _ = webview.focus();
                            let _ = webview.evaluate_script("window.__rmsToggleShortcutsHelp?.();");
                        }
                        ipc::IpcCommand::NavBack => {
                            let _ = webview.evaluate_script("window.history.back();");
                        }
                        ipc::IpcCommand::NavForward => {
                            let _ = webview.evaluate_script("window.history.forward();");
                        }
                        ipc::IpcCommand::DlReady(ready) => {
                            #[cfg(not(target_os = "macos"))]
                            {
                                last_dl_ready = ready;
                                let _ = titlebar_webview.evaluate_script(&format!(
                                    "window.__rmsSync?.({{canDownload:{last_dl_ready}}});"
                                ));
                            }
                            #[cfg(target_os = "macos")]
                            let _ = ready;
                        }
                        ipc::IpcCommand::UiReady => {
                            spotdl_available = platform::is_spotdl_installed();
                            sync_all_views(
                                &webview,
                                titlebar_opt,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &settings,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                            if let Some(notice) = startup_notices.drain(..).next() {
                                send_toast(&webview, titlebar_opt, &notice);
                            }
                            tier2.sync_bridge(&webview, &settings);
                        }
                        ipc::IpcCommand::UpdateApply => {
                            if let Some(ref update) = staged_update
                                && updater::apply_staged_update(&update.staged_path, true)
                            {
                                staged_update = None;
                                tier2.flush_on_exit();
                                save_state_and_exit(
                                    &window,
                                    &mut geometry,
                                    &geom_path,
                                    &settings,
                                    &app_cfg_path,
                                    None,
                                );
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                        ipc::IpcCommand::WinDrag => {
                            let _ = window.drag_window();
                        }
                        ipc::IpcCommand::WinMinimize => {
                            window.set_minimized(true);
                            #[cfg(target_os = "windows")]
                            let _ = webview.set_memory_usage_level(MemoryUsageLevel::Low);
                        }
                        ipc::IpcCommand::AdSkipped => {
                            let count = blocked_count.get().saturating_add(1);
                            blocked_count.set(count);
                            item_shield.set_text(format_shield_menu_label(shield_enabled.get(), count));
                            sync_all_views(
                                &webview,
                                titlebar_opt,
                                shield_enabled.get(),
                                count,
                                &settings,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                        }
                        ipc::IpcCommand::WinMaximize => {
                            let next_max = !window.is_maximized();
                            window.set_maximized(next_max);
                            sync_all_views(
                                &webview,
                                titlebar_opt,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &settings,
                                next_max,
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                        }
                        ipc::IpcCommand::WinClose => {
                            tier2.flush_on_exit();
                            save_state_and_exit(
                                &window,
                                &mut geometry,
                                &geom_path,
                                &settings,
                                &app_cfg_path,
                                staged_update.take(),
                            );
                            *control_flow = ControlFlow::Exit;
                        }
                        ipc::IpcCommand::SpotdlDownload(raw_url) => {
                            if let Some(clean_url) = platform::sanitize_spotify_media_url(&raw_url) {
                                if let Some(folder) =
                                    platform::pick_download_folder(hwnd, settings.download_dir.as_deref())
                                {
                                    settings.download_dir = Some(folder.clone());
                                    settings.save(&app_cfg_path);
                                    if platform::launch_spotdl_in_cmd(&clean_url, &folder) {
                                        send_toast(&webview, titlebar_opt, "Started spotdl in cmd");
                                    } else {
                                        send_toast(&webview, titlebar_opt, "Failed to launch cmd");
                                    }
                                }
                            } else {
                                send_toast(&webview, titlebar_opt, "Open a song, playlist, or album first");
                            }
                        }
                        ipc::IpcCommand::StatePlaying => {
                            is_playing = true;
                            paused_by_call = false;
                            if let Some(ref mut bar) = taskbar_bar {
                                bar.update_state(true, settings.app_volume, settings.app_muted);
                                bar.set_progress(true, last_progress);
                            }
                            platform::apply_app_volume(settings.app_volume, settings.app_muted);
                        }
                        ipc::IpcCommand::StatePaused => {
                            is_playing = false;
                            if let Some(ref mut bar) = taskbar_bar {
                                bar.update_state(false, settings.app_volume, settings.app_muted);
                                bar.set_progress(false, last_progress);
                            }
                        }
                        ipc::IpcCommand::PlaybackLoading | ipc::IpcCommand::PlaybackError => {
                            if let Some(ref mut bar) = taskbar_bar {
                                bar.set_transient_progress(matches!(cmd, ipc::IpcCommand::PlaybackError), last_progress);
                            }
                        }
                        ipc::IpcCommand::PlaybackProgress(permille) => {
                            last_progress = permille;
                            if let Some(ref mut bar) = taskbar_bar {
                                bar.set_progress(is_playing, last_progress);
                            }
                        }
                        ipc::IpcCommand::OpenFeedback { kind, capture } => {
                            let captured = if capture {
                                let snap_path = data_dir.join("bug-report-screenshot.png");
                                platform::capture_window_screenshot_to_clipboard(hwnd, &snap_path)
                            } else {
                                false
                            };
                            let issue_url = ipc::build_github_issue_url(
                                kind,
                                std::env::consts::OS,
                                updater::CURRENT_VERSION,
                                &account_tier,
                                shield_enabled.get(),
                                captured,
                            );
                            platform::open_external_url(&issue_url);
                            if captured {
                                send_toast(
                                    &webview,
                                    titlebar_opt,
                                    "GitHub opened • Screenshot copied (paste Ctrl+V)",
                                );
                            }
                        }
                        ipc::IpcCommand::FeedbackCaptureUrl(issue_url) => {
                            if issue_url.starts_with("https://github.com/yvs1n/rustmyspotify/issues/new") {
                                let snap_path = data_dir.join("bug-report-screenshot.png");
                                let captured = platform::capture_window_screenshot_to_clipboard(hwnd, &snap_path);
                                platform::open_external_url(&issue_url);
                                send_toast(
                                    &webview,
                                    titlebar_opt,
                                    if captured {
                                        "GitHub opened • Screenshot copied (paste Ctrl+V)"
                                    } else {
                                        "Opened GitHub issue template"
                                    },
                                );
                            }
                        }
                        ipc::IpcCommand::FeedbackOpenUrl(issue_url) => {
                            if issue_url.starts_with("https://github.com/yvs1n/rustmyspotify/issues/new") {
                                platform::open_external_url(&issue_url);
                            }
                        }
                        ipc::IpcCommand::SpotdlDisable => {
                            settings.spotdl_enabled = false;
                            settings.save(&app_cfg_path);
                            sync_all_views(
                                &webview,
                                titlebar_opt,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &settings,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                            send_toast(&webview, titlebar_opt, "Downloads disabled");
                        }
                        ipc::IpcCommand::SpotdlToggle => {
                            settings.spotdl_enabled = !settings.spotdl_enabled;
                            spotdl_available = platform::is_spotdl_installed();
                            settings.save(&app_cfg_path);
                            sync_all_views(
                                &webview,
                                titlebar_opt,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &settings,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                            send_toast(
                                &webview,
                                titlebar_opt,
                                if settings.spotdl_enabled {
                                    "Downloads enabled"
                                } else {
                                    "Downloads disabled"
                                },
                            );
                        }
                        ipc::IpcCommand::AccountTier(tier) => {
                            account_tier = tier;
                            let desired_shield = account_tier == "free";
                            if !manual_shield_override && shield_enabled.get() != desired_shield {
                                set_shield_enabled(
                                    &webview,
                                    titlebar_opt,
                                    &adblock.borrow(),
                                    &shield_enabled,
                                    &blocked_count,
                                    &current_url.borrow(),
                                    &mut settings,
                                    &app_cfg_path,
                                    &item_shield,
                                    window.is_maximized(),
                                    staged_update.as_ref().map(|u| u.version.as_str()),
                                    spotdl_available,
                                    &account_tier,
                                    desired_shield,
                                );
                                send_toast(
                                    &webview,
                                    titlebar_opt,
                                    if desired_shield {
                                        "Spotify Free — Ad Shield on"
                                    } else {
                                        "Spotify Premium — Ad Shield off"
                                    },
                                );
                            } else {
                                sync_all_views(
                                    &webview,
                                    titlebar_opt,
                                    shield_enabled.get(),
                                    blocked_count.get(),
                                    &settings,
                                    window.is_maximized(),
                                    staged_update.as_ref().map(|u| u.version.as_str()),
                                    spotdl_available,
                                    &account_tier,
                                );
                            }
                        }
                        ipc::IpcCommand::ShieldToggle => {
                            manual_shield_override = true;
                            let next = !shield_enabled.get();
                            set_shield_enabled(
                                &webview,
                                titlebar_opt,
                                &adblock.borrow(),
                                &shield_enabled,
                                &blocked_count,
                                &current_url.borrow(),
                                &mut settings,
                                &app_cfg_path,
                                &item_shield,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                                next,
                            );
                        }
                        ipc::IpcCommand::MuteToggle => {
                            settings.app_muted = !settings.app_muted;
                            apply_and_sync_volume(
                                &webview,
                                titlebar_opt,
                                &mut settings,
                                &app_cfg_path,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &vol_submenu,
                                &item_vol_mute,
                                &mut taskbar_bar,
                                is_playing,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                        }
                        ipc::IpcCommand::VolumeSet(v) => {
                            settings.app_volume = v;
                            if settings.app_volume > 0 && settings.app_muted {
                                settings.app_muted = false;
                            }
                            apply_and_sync_volume(
                                &webview,
                                titlebar_opt,
                                &mut settings,
                                &app_cfg_path,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &vol_submenu,
                                &item_vol_mute,
                                &mut taskbar_bar,
                                is_playing,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                        }
                        ipc::IpcCommand::VolumeDelta(delta) => {
                            let next = (i16::from(settings.app_volume) + delta).clamp(0, 100) as u8;
                            settings.app_volume = next;
                            if next > 0 && settings.app_muted {
                                settings.app_muted = false;
                            }
                            apply_and_sync_volume(
                                &webview,
                                titlebar_opt,
                                &mut settings,
                                &app_cfg_path,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &vol_submenu,
                                &item_vol_mute,
                                &mut taskbar_bar,
                                is_playing,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                        }
                        ipc::IpcCommand::Toast(toast_msg) => {
                            send_toast(&webview, titlebar_opt, &toast_msg);
                        }
                        ipc::IpcCommand::TrackMeta {
                            track_id,
                            title,
                            artist,
                            album,
                            art_url,
                            pos_ms,
                            dur_ms,
                            playing,
                            is_ad,
                            artist_ids,
                        } => {
                            let snap = tier2::TrackSnapshot {
                                track_id,
                                title,
                                artist,
                                album,
                                art_url,
                                pos_ms,
                                dur_ms,
                                playing,
                                is_ad,
                                artist_ids,
                                updated_at: std::time::Instant::now(),
                            };
                            tier2.handle_track_meta(
                                snap,
                                &settings,
                                &webview,
                                &tier2_proxy,
                                UserEvent::Tier2,
                            );
                        }
                        ipc::IpcCommand::PrivateToggle => {
                            let now = state::unix_now_secs();
                            if settings.is_private_session_active(now) {
                                settings.stop_private_session();
                                item_private.set_text("Private Session: Off");
                                send_toast(&webview, titlebar_opt, "Private Session ended");
                            } else {
                                settings.start_private_session(now);
                                item_private.set_text("Private Session: On (6h)");
                                send_toast(&webview, titlebar_opt, "Private Session on for 6h");
                            }
                            settings.save(&app_cfg_path);
                            tier2.update_discord_on_settings(&settings);
                            tier2.sync_bridge(&webview, &settings);
                        }
                        ipc::IpcCommand::DiscordToggle => {
                            settings.discord_rpc_enabled = !settings.discord_rpc_enabled;
                            settings.save(&app_cfg_path);
                            tier2.update_discord_on_settings(&settings);
                            tier2.sync_bridge(&webview, &settings);
                            send_toast(
                                &webview,
                                titlebar_opt,
                                if settings.discord_rpc_enabled {
                                    "Discord Rich Presence enabled"
                                } else {
                                    "Discord Rich Presence paused"
                                },
                            );
                        }
                        ipc::IpcCommand::DiscordSetId(id) => {
                            let cleaned = id.trim().to_string();
                            if !cleaned.is_empty() && !cleaned.chars().all(|c| c.is_ascii_digit()) {
                                send_toast(&webview, titlebar_opt, "Discord App ID must be numeric");
                            } else {
                                settings.discord_client_id =
                                    (!cleaned.is_empty()).then_some(cleaned);
                                settings.save(&app_cfg_path);
                                tier2.update_discord_on_settings(&settings);
                                tier2.sync_bridge(&webview, &settings);
                                send_toast(
                                    &webview,
                                    titlebar_opt,
                                    if settings.discord_client_id.is_some() {
                                        "Discord App ID saved"
                                    } else {
                                        "Discord App ID cleared"
                                    },
                                );
                            }
                        }
                        ipc::IpcCommand::ToastsToggle => {
                            settings.song_toasts_enabled = !settings.song_toasts_enabled;
                            settings.save(&app_cfg_path);
                            tier2.sync_bridge(&webview, &settings);
                            send_toast(
                                &webview,
                                titlebar_opt,
                                if settings.song_toasts_enabled {
                                    "Smart Song Toasts enabled"
                                } else {
                                    "Smart Song Toasts disabled"
                                },
                            );
                        }
                        ipc::IpcCommand::RomanizeToggle => {
                            settings.lyrics_romanize = !settings.lyrics_romanize;
                            settings.save(&app_cfg_path);
                            tier2.resync_active_lyrics(&webview, &settings);
                            tier2.sync_bridge(&webview, &settings);
                        }
                        ipc::IpcCommand::AiFilterCycle => {
                            settings.ai_filter_mode = settings.ai_filter_mode.cycle();
                            settings.save(&app_cfg_path);
                            tier2.sync_bridge(&webview, &settings);
                            send_toast(
                                &webview,
                                titlebar_opt,
                                &format!("AI Artist Filter: {}", settings.ai_filter_mode.as_str()),
                            );
                        }
                        ipc::IpcCommand::SnoozeAdd { kind, id, label } => {
                            tier2.add_snooze(&kind, &id, &label);
                            tier2.sync_bridge(&webview, &settings);
                            send_toast(&webview, titlebar_opt, "Snoozed for 30 days");
                        }
                        ipc::IpcCommand::SnoozeRemove { kind, id } => {
                            tier2.remove_snooze(&kind, &id);
                            tier2.sync_bridge(&webview, &settings);
                            send_toast(&webview, titlebar_opt, "Removed 30-day snooze");
                        }
                        ipc::IpcCommand::HotkeySet {
                            scope,
                            action_id,
                            combo,
                        } => match tier2.set_hotkey(&scope, &action_id, &combo, hwnd) {
                            Ok(saved) => {
                                tier2.sync_bridge(&webview, &settings);
                                let msg = if saved.is_empty() {
                                    "Hotkey cleared".to_string()
                                } else {
                                    format!("Saved {scope} hotkey: {saved}")
                                };
                                send_toast(&webview, titlebar_opt, &msg);
                            }
                            Err(err) => {
                                send_toast(&webview, titlebar_opt, &err);
                            }
                        },
                        ipc::IpcCommand::HotkeyReset => {
                            tier2.reset_hotkeys(hwnd);
                            tier2.sync_bridge(&webview, &settings);
                            send_toast(&webview, titlebar_opt, "Hotkeys reset to defaults");
                        }
                        ipc::IpcCommand::LyricsFetch(force) => {
                            tier2.spawn_lyrics_fetch(
                                force,
                                &webview,
                                &settings,
                                &tier2_proxy,
                                UserEvent::Tier2,
                            );
                        }
                        ipc::IpcCommand::LyricsOffsetDelta(delta) => {
                            tier2.adjust_lyrics_offset(delta, &webview, &settings);
                        }
                        ipc::IpcCommand::StatsRequest => {
                            tier2.push_stats(&webview);
                        }
                        ipc::IpcCommand::MiniToggle => {
                            tier2.toggle_mini_player(
                                elwt,
                                &mut settings,
                                &app_cfg_path,
                                &webview,
                                &tier2_proxy,
                                UserEvent::Tier2,
                            );
                        }
                        ipc::IpcCommand::MiniModeSet(mode_str) => {
                            tier2.on_event(
                                tier2::Tier2Event::MiniIpc(format!("mini:mode:{mode_str}")),
                                &webview,
                                &mut settings,
                                &app_cfg_path,
                                hwnd,
                                &tier2_proxy,
                                UserEvent::Tier2,
                            );
                        }
                        ipc::IpcCommand::MiniReady
                        | ipc::IpcCommand::MiniDrag
                        | ipc::IpcCommand::MiniRestore
                        | ipc::IpcCommand::MiniClose
                        | ipc::IpcCommand::MiniSeek(_) => {}
                    }
                }
                UserEvent::Audio(audio_ev) => match audio_ev {
                    AudioEvent::DeviceChanged => {
                        platform::apply_app_volume(settings.app_volume, settings.app_muted);
                        let _ = webview.evaluate_script("window.__rmsAudioDeviceChanged?.();");
                        let retry_proxy = audio_retry_proxy.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(600));
                            let _ = retry_proxy.send_event(UserEvent::ReapplyAppVolume);
                            std::thread::sleep(std::time::Duration::from_millis(1000));
                            let _ = retry_proxy.send_event(UserEvent::ReapplyAppVolume);
                        });
                    }
                    AudioEvent::HeadphonesDisconnected => {
                        if is_playing {
                            let _ = webview.evaluate_script("window.__rmsPause?.();");
                            send_toast(
                                &webview,
                                titlebar_opt,
                                "Headphones disconnected — paused",
                            );
                        }
                    }
                    AudioEvent::CallDuckStarted => {
                        if is_playing {
                            paused_by_call = true;
                            let _ = webview.evaluate_script("window.__rmsPause?.();");
                            send_toast(&webview, titlebar_opt, "Paused for call");
                        }
                    }
                    AudioEvent::CallDuckEnded => {
                        if paused_by_call {
                            paused_by_call = false;
                            if !is_playing {
                                let _ = webview.evaluate_script("window.__rmsPlay?.();");
                            }
                        }
                    }
                },
                UserEvent::ReapplyAppVolume => {
                    platform::apply_app_volume(settings.app_volume, settings.app_muted);
                    tier2.sync_bridge(&webview, &settings);
                }
                UserEvent::Taskbar(cmd) => match cmd {
                    TaskbarCommand::Prev => {
                        tier2.toasts.note_media_control();
                        let _ = webview.evaluate_script(scripts::JS_PREV_TRACK);
                    }
                    TaskbarCommand::PlayPause => {
                        tier2.toasts.note_media_control();
                        let _ = webview.evaluate_script(scripts::JS_PLAY_PAUSE);
                    }
                    TaskbarCommand::Next => {
                        tier2.toasts.note_media_control();
                        let _ = webview.evaluate_script(scripts::JS_NEXT_TRACK);
                    }
                    TaskbarCommand::VolDown => {
                        settings.app_volume = settings.app_volume.saturating_sub(10);
                        if settings.app_volume == 0 {
                            settings.app_muted = true;
                        }
                        apply_and_sync_volume(
                            &webview,
                            titlebar_opt,
                            &mut settings,
                            &app_cfg_path,
                            shield_enabled.get(),
                            blocked_count.get(),
                            &vol_submenu,
                            &item_vol_mute,
                            &mut taskbar_bar,
                            is_playing,
                            window.is_maximized(),
                            staged_update.as_ref().map(|u| u.version.as_str()),
                            spotdl_available,
                            &account_tier,
                        );
                    }
                    TaskbarCommand::VolMute => {
                        settings.app_muted = !settings.app_muted;
                        apply_and_sync_volume(
                            &webview,
                            titlebar_opt,
                            &mut settings,
                            &app_cfg_path,
                            shield_enabled.get(),
                            blocked_count.get(),
                            &vol_submenu,
                            &item_vol_mute,
                            &mut taskbar_bar,
                            is_playing,
                            window.is_maximized(),
                            staged_update.as_ref().map(|u| u.version.as_str()),
                            spotdl_available,
                            &account_tier,
                        );
                    }
                    TaskbarCommand::VolUp => {
                        settings.app_volume = (settings.app_volume + 10).min(100);
                        settings.app_muted = false;
                        apply_and_sync_volume(
                            &webview,
                            titlebar_opt,
                            &mut settings,
                            &app_cfg_path,
                            shield_enabled.get(),
                            blocked_count.get(),
                            &vol_submenu,
                            &item_vol_mute,
                            &mut taskbar_bar,
                            is_playing,
                            window.is_maximized(),
                            staged_update.as_ref().map(|u| u.version.as_str()),
                            spotdl_available,
                            &account_tier,
                        );
                    }
                    TaskbarCommand::Reinit => {
                        if let Some(ref mut bar) = taskbar_bar {
                            bar.readd_buttons(is_playing, settings.app_volume, settings.app_muted);
                        }
                    }
                    TaskbarCommand::ThemeChanged => {
                        win_shell::apply_dark_tray_menu_theme();
                        win_shell::refresh_jump_list_if_theme_changed(&data_dir);
                    }
                    TaskbarCommand::GlobalHotkey(id) => {
                        if let Some(act) = tier2.handle_global_hotkey(id, &webview) {
                            match act {
                                hotkeys::HotkeyAction::MuteToggle => {
                                    settings.app_muted = !settings.app_muted;
                                    apply_and_sync_volume(
                                        &webview,
                                        titlebar_opt,
                                        &mut settings,
                                        &app_cfg_path,
                                        shield_enabled.get(),
                                        blocked_count.get(),
                                        &vol_submenu,
                                        &item_vol_mute,
                                        &mut taskbar_bar,
                                        is_playing,
                                        window.is_maximized(),
                                        staged_update.as_ref().map(|u| u.version.as_str()),
                                        spotdl_available,
                                        &account_tier,
                                    );
                                }
                                hotkeys::HotkeyAction::VolumeUp => {
                                    settings.app_volume = (settings.app_volume + 5).min(100);
                                    settings.app_muted = false;
                                    apply_and_sync_volume(
                                        &webview,
                                        titlebar_opt,
                                        &mut settings,
                                        &app_cfg_path,
                                        shield_enabled.get(),
                                        blocked_count.get(),
                                        &vol_submenu,
                                        &item_vol_mute,
                                        &mut taskbar_bar,
                                        is_playing,
                                        window.is_maximized(),
                                        staged_update.as_ref().map(|u| u.version.as_str()),
                                        spotdl_available,
                                        &account_tier,
                                    );
                                }
                                hotkeys::HotkeyAction::VolumeDown => {
                                    settings.app_volume = settings.app_volume.saturating_sub(5);
                                    if settings.app_volume == 0 {
                                        settings.app_muted = true;
                                    }
                                    apply_and_sync_volume(
                                        &webview,
                                        titlebar_opt,
                                        &mut settings,
                                        &app_cfg_path,
                                        shield_enabled.get(),
                                        blocked_count.get(),
                                        &vol_submenu,
                                        &item_vol_mute,
                                        &mut taskbar_bar,
                                        is_playing,
                                        window.is_maximized(),
                                        staged_update.as_ref().map(|u| u.version.as_str()),
                                        spotdl_available,
                                        &account_tier,
                                    );
                                }
                                hotkeys::HotkeyAction::ToggleWindow => {
                                    toggle_window_visibility(&window, &webview, &mut is_hidden);
                                }
                                hotkeys::HotkeyAction::ToggleMiniPlayer => {
                                    tier2.toggle_mini_player(
                                        elwt,
                                        &mut settings,
                                        &app_cfg_path,
                                        &webview,
                                        &tier2_proxy,
                                        UserEvent::Tier2,
                                    );
                                }
                                hotkeys::HotkeyAction::TogglePrivateSession => {
                                    let now = state::unix_now_secs();
                                    if settings.is_private_session_active(now) {
                                        settings.stop_private_session();
                                        item_private.set_text("Private Session: Off");
                                    } else {
                                        settings.start_private_session(now);
                                        item_private.set_text("Private Session: On (6h)");
                                    }
                                    settings.save(&app_cfg_path);
                                    tier2.update_discord_on_settings(&settings);
                                    tier2.sync_bridge(&webview, &settings);
                                }
                                _ => {}
                            }
                        }
                    }
                },
                UserEvent::Tier2(t2_ev) => {
                    if let tier2::Tier2Event::MiniIpc(ref raw) = t2_ev {
                        if raw == "mini:restore" {
                            if is_hidden || !window.is_visible() {
                                toggle_window_visibility(&window, &webview, &mut is_hidden);
                            } else {
                                window.set_minimized(false);
                                window.set_focus();
                                let _ = webview.focus();
                            }
                            tier2.close_mini_player(&mut settings, &app_cfg_path, &webview);
                            return;
                        } else if raw.starts_with("mini:vol_delta:")
                            && let Ok(ipc::IpcCommand::VolumeDelta(delta)) = raw.parse()
                        {
                            let next = (i16::from(settings.app_volume) + delta).clamp(0, 100) as u8;
                            settings.app_volume = next;
                            if next > 0 && settings.app_muted {
                                settings.app_muted = false;
                            }
                            apply_and_sync_volume(
                                &webview,
                                titlebar_opt,
                                &mut settings,
                                &app_cfg_path,
                                shield_enabled.get(),
                                blocked_count.get(),
                                &vol_submenu,
                                &item_vol_mute,
                                &mut taskbar_bar,
                                is_playing,
                                window.is_maximized(),
                                staged_update.as_ref().map(|u| u.version.as_str()),
                                spotdl_available,
                                &account_tier,
                            );
                            return;
                        }
                    }
                    tier2.on_event(
                        t2_ev,
                        &webview,
                        &mut settings,
                        &app_cfg_path,
                        hwnd,
                        &tier2_proxy,
                        UserEvent::Tier2,
                    );
                    if !settings.is_private_session_active(state::unix_now_secs()) {
                        item_private.set_text("Private Session: Off");
                    }
                }
                UserEvent::TrayClick(TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }) => {
                    toggle_window_visibility(&window, &webview, &mut is_hidden);
                }
                UserEvent::TrayMenu(menu_event) => {
                    let id = menu_event.id();
                    if *id == toggle_id {
                        toggle_window_visibility(&window, &webview, &mut is_hidden);
                    } else if *id == mini_id {
                        tier2.toggle_mini_player(
                            elwt,
                            &mut settings,
                            &app_cfg_path,
                            &webview,
                            &tier2_proxy,
                            UserEvent::Tier2,
                        );
                    } else if *id == private_id {
                        let now = state::unix_now_secs();
                        if settings.is_private_session_active(now) {
                            settings.stop_private_session();
                            item_private.set_text("Private Session: Off");
                        } else {
                            settings.start_private_session(now);
                            item_private.set_text("Private Session: On (6h)");
                        }
                        settings.save(&app_cfg_path);
                        tier2.update_discord_on_settings(&settings);
                        tier2.sync_bridge(&webview, &settings);
                    } else if *id == play_pause_id {
                        let _ = webview.evaluate_script(scripts::JS_PLAY_PAUSE);
                    } else if *id == next_id {
                        let _ = webview.evaluate_script(scripts::JS_NEXT_TRACK);
                    } else if *id == prev_id {
                        let _ = webview.evaluate_script(scripts::JS_PREV_TRACK);
                    } else if *id == vol_mute_id {
                        settings.app_muted = !settings.app_muted;
                        apply_and_sync_volume(
                            &webview,
                            titlebar_opt,
                            &mut settings,
                            &app_cfg_path,
                            shield_enabled.get(),
                            blocked_count.get(),
                            &vol_submenu,
                            &item_vol_mute,
                            &mut taskbar_bar,
                            is_playing,
                            window.is_maximized(),
                            staged_update.as_ref().map(|u| u.version.as_str()),
                            spotdl_available,
                            &account_tier,
                        );
                    } else if *id == vol_100_id
                        || *id == vol_75_id
                        || *id == vol_50_id
                        || *id == vol_25_id
                        || *id == vol_10_id
                    {
                        settings.app_volume = if *id == vol_100_id {
                            100
                        } else if *id == vol_75_id {
                            75
                        } else if *id == vol_50_id {
                            50
                        } else if *id == vol_25_id {
                            25
                        } else {
                            10
                        };
                        settings.app_muted = false;
                        apply_and_sync_volume(
                            &webview,
                            titlebar_opt,
                            &mut settings,
                            &app_cfg_path,
                            shield_enabled.get(),
                            blocked_count.get(),
                            &vol_submenu,
                            &item_vol_mute,
                            &mut taskbar_bar,
                            is_playing,
                            window.is_maximized(),
                            staged_update.as_ref().map(|u| u.version.as_str()),
                            spotdl_available,
                            &account_tier,
                        );
                    } else if *id == shield_id {
                        manual_shield_override = true;
                        let next = !shield_enabled.get();
                        set_shield_enabled(
                            &webview,
                            titlebar_opt,
                            &adblock.borrow(),
                            &shield_enabled,
                            &blocked_count,
                            &current_url.borrow(),
                            &mut settings,
                            &app_cfg_path,
                            &item_shield,
                            window.is_maximized(),
                            staged_update.as_ref().map(|u| u.version.as_str()),
                            spotdl_available,
                            &account_tier,
                            next,
                        );
                    } else if *id == feedback_id {
                        let url = ipc::build_github_issue_url(
                            ipc::FeedbackKind::Feature,
                            std::env::consts::OS,
                            updater::CURRENT_VERSION,
                            &account_tier,
                            shield_enabled.get(),
                            false,
                        );
                        platform::open_external_url(&url);
                    } else if *id == edit_filters_id {
                        platform::open_path_in_default_app(&filters_file);
                    } else if *id == reload_filters_id {
                        *adblock.borrow_mut() = AdblockEngine::load_or_build(&data_dir);
                        let css = if shield_enabled.get() {
                            adblock.borrow().cosmetic_css(&current_url.borrow())
                        } else {
                            String::new()
                        };
                        let _ = webview.evaluate_script(&scripts::build_cosmetic_css_script(&css));
                    } else if *id == update_id {
                        if let Some(ref update) = staged_update {
                            if updater::apply_staged_update(&update.staged_path, true) {
                                staged_update = None;
                                tier2.flush_on_exit();
                                save_state_and_exit(
                                    &window,
                                    &mut geometry,
                                    &geom_path,
                                    &settings,
                                    &app_cfg_path,
                                    None,
                                );
                                *control_flow = ControlFlow::Exit;
                            }
                        } else {
                            spawn_update_check(update_proxy.clone(), false);
                        }
                    } else if *id == reload_id {
                        let _ = webview.load_url(scripts::SPOTIFY_URL);
                    } else if *id == quit_id {
                        tier2.flush_on_exit();
                        save_state_and_exit(
                            &window,
                            &mut geometry,
                            &geom_path,
                            &settings,
                            &app_cfg_path,
                            staged_update.take(),
                        );
                        *control_flow = ControlFlow::Exit;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    });
}

fn spawn_update_check(proxy: tao::event_loop::EventLoopProxy<UserEvent>, silent: bool) {
    std::thread::spawn(move || {
        if silent {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        if let Some(staged) = updater::check_and_stage_update() {
            let _ = proxy.send_event(UserEvent::UpdateStaged(staged));
        } else if !silent {
            let _ = proxy.send_event(UserEvent::UpdateCheckedNone);
        }
    });
}

fn save_state_and_exit(
    window: &tao::window::Window,
    geometry: &mut WindowGeometry,
    geom_path: &std::path::Path,
    settings: &AppSettings,
    app_cfg_path: &std::path::Path,
    staged_update: Option<StagedUpdate>,
) {
    geometry.maximized = window.is_maximized();
    if !geometry.maximized && !window.is_minimized() {
        #[cfg(target_os = "macos")]
        let (w, h) = {
            let logical = window.inner_size().to_logical::<u32>(window.scale_factor());
            (logical.width, logical.height)
        };
        #[cfg(not(target_os = "macos"))]
        let (w, h) = {
            let size = window.inner_size();
            (size.width, size.height)
        };
        if w >= 480 && h >= 360 {
            geometry.width = w;
            geometry.height = h;
        }
        if let Ok(pos) = window.outer_position() {
            geometry.x = Some(pos.x);
            geometry.y = Some(pos.y);
        }
    }
    geometry.save(geom_path);
    settings.save(app_cfg_path);

    if let Some(update) = staged_update {
        let _ = updater::apply_staged_update(&update.staged_path, false);
    }

    log::shutdown();

    #[cfg(target_os = "macos")]
    std::process::exit(0);
}

#[cfg(target_os = "macos")]
fn init_macos_menu_bar() -> Menu {
    let menu_bar = Menu::new();

    let app_menu = Submenu::new("RustMySpotify", true);
    let _ = app_menu.append_items(&[
        &PredefinedMenuItem::about(
            Some("About RustMySpotify"),
            Some(AboutMetadata {
                name: Some("RustMySpotify".to_string()),
                version: Some(updater::CURRENT_VERSION.to_string()),
                ..Default::default()
            }),
        ),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::services(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(None),
        &PredefinedMenuItem::hide_others(None),
        &PredefinedMenuItem::show_all(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(None),
    ]);

    let edit_menu = Submenu::new("Edit", true);
    let _ = edit_menu.append_items(&[
        &PredefinedMenuItem::undo(None),
        &PredefinedMenuItem::redo(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::cut(None),
        &PredefinedMenuItem::copy(None),
        &PredefinedMenuItem::paste(None),
        &PredefinedMenuItem::select_all(None),
    ]);

    let view_menu = Submenu::new("View", true);
    let _ = view_menu.append_items(&[&PredefinedMenuItem::fullscreen(None)]);

    let window_menu = Submenu::new("Window", true);
    let _ = window_menu.append_items(&[
        &PredefinedMenuItem::minimize(None),
        &PredefinedMenuItem::maximize(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::close_window(None),
    ]);

    let _ = menu_bar.append_items(&[&app_menu, &edit_menu, &view_menu, &window_menu]);
    menu_bar.init_for_nsapp();
    menu_bar
}

#[cfg(target_os = "windows")]
fn install_webview2_adblocker(
    webview: &wry::WebView,
    adblock: Rc<RefCell<AdblockEngine>>,
    shield_enabled: Rc<Cell<bool>>,
    blocked_count: Rc<Cell<u64>>,
    current_url: Rc<RefCell<String>>,
    proxy: tao::event_loop::EventLoopProxy<UserEvent>,
) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2_22,
    };
    use webview2_com::{WebResourceRequestedEventHandler, take_pwstr};
    use windows::core::{HSTRING, Interface, PWSTR};

    let icore = webview.webview();
    let env = webview.environment();

    unsafe {
        for pattern in ["https://*", "http://*"] {
            let filter = HSTRING::from(pattern);
            match icore.cast::<ICoreWebView2_22>() {
                Ok(icore22) => {
                    let _ = icore22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                        &filter,
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                    );
                }
                Err(_) => {
                    let _ = icore.AddWebResourceRequestedFilter(
                        &filter,
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    );
                }
            }
        }

        let blocked_status = HSTRING::from("Blocked");
        let blocked_headers = HSTRING::from("Access-Control-Allow-Origin: *\r\n");
        let ok_status = HSTRING::from("OK");
        let json_headers =
            HSTRING::from("Content-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\n");
        let mut token = 0i64;

        let _ = icore.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if !shield_enabled.get() {
                    return Ok(());
                }
                let Some(args) = args else {
                    return Ok(());
                };
                let request = args.Request()?;
                let uri = {
                    let mut raw = PWSTR::null();
                    request.Uri(&mut raw)?;
                    take_pwstr(raw)
                };
                let method = {
                    let mut raw = PWSTR::null();
                    if request.Method(&mut raw).is_ok() {
                        take_pwstr(raw)
                    } else {
                        "GET".to_string()
                    }
                };
                if method.eq_ignore_ascii_case("OPTIONS") {
                    return Ok(());
                }

                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                let _ = args.ResourceContext(&mut ctx);
                let req_type = map_resource_context(ctx);
                let source = current_url.borrow();

                let action = adblock
                    .borrow()
                    .evaluate_request(&uri, &source, req_type, &method);

                match action {
                    BlockAction::Allow => {}
                    BlockAction::EmptyJson => {
                        let stream = windows::Win32::UI::Shell::SHCreateMemStream(Some(b"{}"));
                        if let Ok(resp) = env.CreateWebResourceResponse(
                            stream.as_ref(),
                            200,
                            &ok_status,
                            &json_headers,
                        ) {
                            let _ = args.SetResponse(&resp);
                        }
                        blocked_count.set(blocked_count.get().saturating_add(1));
                        let _ = proxy.send_event(UserEvent::BlockedIncremented);
                    }
                    BlockAction::Deny => {
                        if let Ok(resp) = env.CreateWebResourceResponse(
                            None,
                            403,
                            &blocked_status,
                            &blocked_headers,
                        ) {
                            let _ = args.SetResponse(&resp);
                        }
                        blocked_count.set(blocked_count.get().saturating_add(1));
                        let _ = proxy.send_event(UserEvent::BlockedIncremented);
                    }
                }

                Ok(())
            })),
            &mut token,
        );
    }
}

#[cfg(target_os = "windows")]
fn native_kbd_command(msg: &windows::Win32::UI::WindowsAndMessaging::MSG) -> Option<&'static str> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;

    // VK codes (WinUser.h); kept local so the mapping is independent of the
    // windows crate's generated constant layout.
    const VK_SPACE: u32 = 0x20;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;
    const VK_SHIFT: i32 = 0x10;
    const KC_K: u32 = b'K' as u32;
    const KC_F: u32 = b'F' as u32;
    const KC_N: u32 = b'N' as u32;
    const KC_P: u32 = b'P' as u32;
    const KC_J: u32 = b'J' as u32;
    const KC_L: u32 = b'L' as u32;
    const KC_M: u32 = b'M' as u32;
    const KC_B: u32 = b'B' as u32;
    const VK_F10: u32 = 0x79;
    const VK_OEM_COMMA: u32 = 0xBC; // ',' / '<'
    const VK_OEM_PERIOD: u32 = 0xBE; // '.' / '>'
    const VK_OEM_2: u32 = 0xBF; // '/' / '?'
    const VK_OEM_4: u32 = 0xDB; // '['
    const VK_OEM_6: u32 = 0xDD; // ']'
    const VK_OEM_PLUS: u32 = 0xBB; // '=' / '+'
    const VK_OEM_MINUS: u32 = 0xBD; // '-' / '_'
    const VK_LEFT: u32 = 0x25;
    const VK_UP: u32 = 0x26;
    const VK_RIGHT: u32 = 0x27;
    const VK_DOWN: u32 = 0x28;

    // Bit 30 of lParam: previous key state — 1 means auto-repeat.
    if (msg.lParam.0 as u32) & 0x4000_0000 != 0 {
        return None;
    }
    // GetKeyState reflects the current modifier state on this thread.
    let ctrl = unsafe { GetKeyState(VK_CONTROL) } < 0;
    let alt = unsafe { GetKeyState(VK_MENU) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT) } < 0;
    let vk = msg.wParam.0 as u32;

    if !ctrl && !alt && !shift {
        match vk {
            VK_SPACE | KC_K => return Some("kbd:play_pause"),
            KC_N => return Some("kbd:next"),
            KC_P => return Some("kbd:prev"),
            KC_J => return Some("kbd:seek_back"),
            KC_L => return Some("kbd:seek_fwd"),
            VK_OEM_4 => return Some("kbd:seek_back"), // [
            VK_OEM_6 => return Some("kbd:seek_fwd"),  // ]
            KC_M => return Some("mute:toggle"),
            KC_B => return Some("shield:toggle"),
            VK_OEM_2 => return Some("kbd:search"), // /
            VK_OEM_PLUS => return Some("volume_delta:5"),
            VK_OEM_MINUS => return Some("volume_delta:-5"),
            VK_F10 => return Some("nav:focus_bar"),
            _ => {}
        }
    } else if !ctrl && !alt && shift {
        match vk {
            VK_OEM_2 => return Some("kbd:help"),            // ?
            VK_OEM_PERIOD => return Some("kbd:next"),       // >
            VK_OEM_COMMA => return Some("kbd:prev"),        // <
            VK_OEM_PLUS => return Some("volume_delta:5"),   // +
            VK_OEM_MINUS => return Some("volume_delta:-5"), // _
            VK_UP => return Some("volume_delta:5"),
            VK_DOWN => return Some("volume_delta:-5"),
            VK_LEFT => return Some("kbd:seek_back"),
            VK_RIGHT => return Some("kbd:seek_fwd"),
            _ => {}
        }
    } else if ctrl && !alt && !shift {
        match vk {
            KC_F | KC_K => return Some("kbd:search"),
            VK_LEFT => return Some("kbd:prev"),
            VK_RIGHT => return Some("kbd:next"),
            VK_UP => return Some("volume_delta:5"),
            VK_DOWN => return Some("volume_delta:-5"),
            _ => {}
        }
    } else if alt && !ctrl && !shift {
        match vk {
            VK_LEFT => return Some("nav:back"),
            VK_RIGHT => return Some("nav:forward"),
            _ => {}
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn map_resource_context(
    ctx: webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_RESOURCE_CONTEXT,
) -> &'static str {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    match ctx {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "document",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => "xhr",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "fetch",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
        _ => "other",
    }
}

#[allow(clippy::too_many_arguments)]
fn set_shield_enabled(
    webview: &wry::WebView,
    bar: Option<&wry::WebView>,
    adblock: &AdblockEngine,
    shield_enabled: &Cell<bool>,
    blocked_count: &Cell<u64>,
    current_url: &str,
    settings: &mut AppSettings,
    cfg_path: &std::path::Path,
    menu_item: &MenuItem,
    maximized: bool,
    update_ver: Option<&str>,
    spotdl_available: bool,
    account_tier: &str,
    next: bool,
) {
    shield_enabled.set(next);
    settings.shield_enabled = next;
    settings.save(cfg_path);

    menu_item.set_text(format_shield_menu_label(next, blocked_count.get()));

    let css = if next {
        adblock.cosmetic_css(current_url)
    } else {
        String::new()
    };
    let _ = webview.evaluate_script(&scripts::build_cosmetic_css_script(&css));
    sync_all_views(
        webview,
        bar,
        next,
        blocked_count.get(),
        settings,
        maximized,
        update_ver,
        spotdl_available,
        account_tier,
    );
}

#[allow(clippy::too_many_arguments)]
fn sync_all_views(
    webview: &wry::WebView,
    bar: Option<&wry::WebView>,
    shield: bool,
    blocked: u64,
    settings: &AppSettings,
    maximized: bool,
    update_ver: Option<&str>,
    spotdl_available: bool,
    account_tier: &str,
) {
    sync_webview_state(
        webview,
        shield,
        blocked,
        settings,
        maximized,
        update_ver,
        spotdl_available,
        account_tier,
    );
    if let Some(b) = bar {
        sync_webview_state(
            b,
            shield,
            blocked,
            settings,
            maximized,
            update_ver,
            spotdl_available,
            account_tier,
        );
    }
}

fn send_toast(webview: &wry::WebView, bar: Option<&wry::WebView>, msg: &str) {
    let script = scripts::build_toast_script(msg);
    let _ = webview.evaluate_script(&script);
    if let Some(b) = bar {
        let _ = b.evaluate_script(&script);
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_webview_state(
    webview: &wry::WebView,
    shield: bool,
    blocked: u64,
    settings: &AppSettings,
    maximized: bool,
    update_ver: Option<&str>,
    spotdl_available: bool,
    account_tier: &str,
) {
    let _ = webview.evaluate_script(&scripts::build_sync_state_script(
        shield,
        blocked,
        settings.app_volume,
        settings.app_muted,
        maximized,
        update_ver,
        settings.spotdl_enabled,
        spotdl_available,
        account_tier,
    ));
}

#[allow(clippy::too_many_arguments)]
fn apply_and_sync_volume(
    webview: &wry::WebView,
    bar: Option<&wry::WebView>,
    settings: &mut AppSettings,
    cfg_path: &std::path::Path,
    shield: bool,
    blocked: u64,
    vol_submenu: &Submenu,
    mute_item: &MenuItem,
    taskbar_bar: &mut Option<TaskbarMediaBar>,
    is_playing: bool,
    maximized: bool,
    update_ver: Option<&str>,
    spotdl_available: bool,
    account_tier: &str,
) {
    platform::apply_app_volume(settings.app_volume, settings.app_muted);
    settings.save(cfg_path);

    if let Some(tbar) = taskbar_bar.as_mut() {
        tbar.update_state(is_playing, settings.app_volume, settings.app_muted);
    }

    vol_submenu.set_text(format_volume_menu_label(
        settings.app_volume,
        settings.app_muted,
    ));
    mute_item.set_text(if settings.app_muted {
        "Unmute App"
    } else {
        "Mute App"
    });
    sync_all_views(
        webview,
        bar,
        shield,
        blocked,
        settings,
        maximized,
        update_ver,
        spotdl_available,
        account_tier,
    );
}

fn format_shield_menu_label(enabled: bool, blocked: u64) -> String {
    if enabled {
        format!("Ad Shield: On ({blocked} blocked)")
    } else {
        "Ad Shield: Off".to_string()
    }
}

fn format_volume_menu_label(volume: u8, muted: bool) -> String {
    if muted {
        "App Volume (Muted)".to_string()
    } else {
        format!("App Volume ({volume}%)")
    }
}

fn toggle_window_visibility(
    window: &tao::window::Window,
    webview: &wry::WebView,
    is_hidden: &mut bool,
) {
    if *is_hidden || !window.is_visible() {
        window.set_visible(true);
        window.set_minimized(false);
        window.set_focus();
        let _ = webview.focus();
        *is_hidden = false;
        #[cfg(target_os = "windows")]
        let _ = webview.set_memory_usage_level(MemoryUsageLevel::Normal);
    } else {
        window.set_visible(false);
        *is_hidden = true;
        #[cfg(target_os = "windows")]
        let _ = webview.set_memory_usage_level(MemoryUsageLevel::Low);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = webview;
}
