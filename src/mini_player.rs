// Floating compact Mini Player mode (`Strip` / `Square` / `Wide`) with
// edge-snapping work-area persistence and sync payload helpers.
//
// Clean-room Rust implementation inspired by ShadeTube (shadesofdeath, BSD 4-Clause).

use tao::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use tao::window::{Window, WindowBuilder};

pub const MINI_HTML: &str = include_str!("assets/mini_player.html");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MiniMode {
    #[default]
    Strip,
    Square,
    Wide,
}

impl MiniMode {
    pub fn from_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "square" => Self::Square,
            "wide" => Self::Wide,
            _ => Self::Strip,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strip => "strip",
            Self::Square => "square",
            Self::Wide => "wide",
        }
    }

    pub fn logical_size(self) -> (u32, u32) {
        match self {
            Self::Strip => (340, 56),
            Self::Square => (220, 260),
            Self::Wide => (420, 148),
        }
    }
}

/// Computes snapped `(x, y)` inside `work = [left, top, right, bottom]` keeping
/// a 16px edge snap margin and preventing off-screen placement.
pub fn snap_to_work_area(x: i32, y: i32, width: i32, height: i32, work: [i32; 4]) -> (i32, i32) {
    const SNAP_GAP: i32 = 16;
    const MARGIN: i32 = 12;
    let [wl, wt, wr, wb] = work;
    let min_x = wl + MARGIN;
    let max_x = (wr - width - MARGIN).max(min_x);
    let min_y = wt + MARGIN;
    let max_y = (wb - height - MARGIN).max(min_y);

    let mut nx = x.clamp(min_x, max_x);
    let mut ny = y.clamp(min_y, max_y);

    if (nx - min_x).abs() <= SNAP_GAP {
        nx = min_x;
    } else if (max_x - nx).abs() <= SNAP_GAP {
        nx = max_x;
    }
    if (ny - min_y).abs() <= SNAP_GAP {
        ny = min_y;
    } else if (max_y - ny).abs() <= SNAP_GAP {
        ny = max_y;
    }
    (nx, ny)
}

pub fn build_mini_window<T>(
    event_loop: &tao::event_loop::EventLoopWindowTarget<T>,
    mode: MiniMode,
    saved_pos: Option<(i32, i32)>,
) -> Option<Window> {
    let (lw, lh) = mode.logical_size();
    let mut wb = WindowBuilder::new()
        .with_title("RustMySpotify Mini")
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top(true)
        .with_inner_size(LogicalSize::new(lw, lh));
    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        wb = wb.with_skip_taskbar(true);
    }

    if let Some((px, py)) = saved_pos {
        wb = wb.with_position(PhysicalPosition::new(px, py));
    } else if let Some(mon) = event_loop
        .primary_monitor()
        .or_else(|| event_loop.available_monitors().next())
    {
        let scale = mon.scale_factor();
        let mpos = mon.position();
        let msize = mon.size();
        let pw = (f64::from(lw) * scale).round() as i32;
        let ph = (f64::from(lh) * scale).round() as i32;
        let x = mpos.x + (msize.width as i32 - pw - 24).max(12);
        let y = mpos.y + (msize.height as i32 - ph - 64).max(12);
        let _ = LogicalPosition::<i32>::new(0, 0);
        wb = wb.with_position(PhysicalPosition::new(x, y));
    }

    wb.build(event_loop).ok()
}

pub fn window_hwnd_raw(window: &Window) -> isize {
    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::WindowExtWindows;
        window.hwnd()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
        0
    }
}

pub fn build_mini_webview(wb: wry::WebViewBuilder<'_>, win: &Window) -> Option<wry::WebView> {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let fixed = gtk::Fixed::new();
        if let Some(vbox) = win.default_vbox() {
            vbox.pack_start(&fixed, true, true, 0);
            fixed.show_all();
        }
        wb.build_gtk(&fixed).ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        wb.build(win).ok()
    }
}

pub fn snap_window_position(window: &Window) -> Option<(i32, i32)> {
    let pos = window.outer_position().ok()?;
    let size = window.outer_size();
    let mon = window
        .current_monitor()
        .or_else(|| window.primary_monitor())?;
    let mp = mon.position();
    let ms = mon.size();
    let work = [mp.x, mp.y, mp.x + ms.width as i32, mp.y + ms.height as i32];
    let snapped = snap_to_work_area(pos.x, pos.y, size.width as i32, size.height as i32, work);
    if snapped != (pos.x, pos.y) {
        window.set_outer_position(PhysicalPosition::new(snapped.0, snapped.1));
    }
    Some(snapped)
}

#[allow(clippy::too_many_arguments)]
pub fn build_mini_sync_script(
    mode: MiniMode,
    title: &str,
    artist: &str,
    art_url: &str,
    playing: bool,
    progress_permille: Option<u16>,
    active_lyric: &str,
) -> String {
    let pct = progress_permille.unwrap_or(0);
    format!(
        "window.__rmsMiniSync?.({{mode:{},title:{},artist:{},artUrl:{},playing:{},progress:{pct},lyric:{}}});",
        crate::discord_rpc::json_escape(mode.as_str()),
        crate::discord_rpc::json_escape(title),
        crate::discord_rpc::json_escape(artist),
        crate::discord_rpc::json_escape(art_url),
        playing,
        crate::discord_rpc::json_escape(active_lyric),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_near_edges_and_clamps_inside_work_area() {
        let work = [0, 0, 1920, 1040];
        assert_eq!(snap_to_work_area(4, 6, 340, 56, work), (12, 12));
        assert_eq!(snap_to_work_area(1900, 1000, 340, 56, work), (1568, 972));
        assert_eq!(snap_to_work_area(500, 400, 340, 56, work), (500, 400));
    }
}
