//! macOS and Linux back-end, built on `xcap` (CoreGraphics on macOS,
//! X11 / Wayland portals on Linux).

use crate::capture::{Shot, WinInfo, WindowImage};
use crate::geom::RectI;
use crate::gfx::rgba_to_argb;
use xcap::{Monitor, Window};

pub fn init_process() {}

pub fn attach_console() {}

pub fn allow_foreground_handoff() {}

/// Only needed on Windows, see the Windows back-end.
pub fn cloak(_window: &winit::window::Window, _on: bool) {}

/// Only needed on Windows, see the Windows back-end.
pub fn suppress_caption_paint(_window: &winit::window::Window) {}

pub fn cursor_pos() -> Option<(i32, i32)> {
    None
}

pub fn message_cursor_pos() -> Option<(i32, i32)> {
    None
}

pub fn hide_console(_cmd: &mut std::process::Command) {}

/// Only Windows needs (and allows) putting a recording first.
pub fn prefer(_cmd: &mut std::process::Command) {}

pub fn prefer_this_thread() {}

/// Not known here; callers leave room for a panel or dock themselves.
pub fn work_area(_m: &winit::monitor::MonitorHandle) -> Option<RectI> {
    None
}

/// Only needed on Windows, where winit panics on a monitor that is gone.
pub fn monitor_alive(_m: &winit::monitor::MonitorHandle) -> bool {
    true
}

pub fn capture_monitors() -> Result<Vec<Shot>, String> {
    let monitors = Monitor::all().map_err(|e| format!("could not list monitors: {e}"))?;
    let mut shots = Vec::with_capacity(monitors.len());
    for m in monitors {
        let img = m
            .capture_image()
            .map_err(|e| format!("screen capture failed: {e}"))?;
        let (w, h) = (img.width(), img.height());
        let native = RectI::new(
            m.x().unwrap_or(0),
            m.y().unwrap_or(0),
            m.width().unwrap_or(w) as i32,
            m.height().unwrap_or(h) as i32,
        );
        shots.push(Shot {
            native,
            w,
            h,
            px: rgba_to_argb(img.as_raw()),
            scale: m.scale_factor().unwrap_or(1.0),
            primary: m.is_primary().unwrap_or(false),
            name: m.name().unwrap_or_default(),
        });
    }
    Ok(shots)
}

/// The window that has the focus, when the platform tells.
pub fn foreground_windows() -> Vec<u64> {
    Window::all()
        .unwrap_or_default()
        .iter()
        .filter(|w| w.is_focused().unwrap_or(false))
        .filter_map(|w| w.id().ok().map(u64::from))
        .take(1)
        .collect()
}

/// Visible top-level windows, top-most first. Empty when the platform does
/// not expose them (e.g. most Wayland compositors).
pub fn list_windows() -> Vec<WinInfo> {
    let Ok(windows) = Window::all() else {
        return Vec::new();
    };
    let mut list: Vec<(i32, WinInfo)> = windows
        .iter()
        .filter_map(|w| {
            if w.is_minimized().unwrap_or(false) {
                return None;
            }
            let rect = RectI::new(
                w.x().ok()?,
                w.y().ok()?,
                w.width().ok()? as i32,
                w.height().ok()? as i32,
            );
            if rect.w <= 8 || rect.h <= 8 {
                return None;
            }
            Some((
                w.z().unwrap_or(0),
                WinInfo {
                    rect,
                    title: w.title().unwrap_or_default(),
                    id: w.id().ok()? as u64,
                },
            ))
        })
        .collect();
    list.sort_by_key(|w| std::cmp::Reverse(w.0));
    list.into_iter().map(|(_, w)| w).collect()
}

/// Whether [`capture_window`] can render a window by itself.
pub const RENDERS_WINDOWS: bool = cfg!(target_os = "macos");

/// Render one window by itself. macOS composes every window separately, so
/// asking for just this window leaves out whatever covers it.
#[cfg(target_os = "macos")]
pub fn capture_window(id: u64) -> Option<WindowImage> {
    let window = Window::all()
        .ok()?
        .into_iter()
        .find(|w| w.id().is_ok_and(|i| i as u64 == id))?;
    let img = window.capture_image().ok()?;
    let px = img
        .as_raw()
        .chunks_exact(4)
        .map(|c| (c[3] as u32) << 24 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32)
        .collect();
    Some(WindowImage {
        w: img.width(),
        h: img.height(),
        px,
    })
}

/// X11 only keeps the visible parts of a window unless a compositor is
/// running, so window snips keep showing the screen as it was.
#[cfg(not(target_os = "macos"))]
pub fn capture_window(_id: u64) -> Option<WindowImage> {
    None
}

/// Not available here: the list of windows shows a plain icon.
pub fn window_icon(_id: u64) -> Option<WindowImage> {
    None
}

pub struct Grabber {
    monitor: Monitor,
    local: RectI,
}

/// Move a file to the trash.
pub fn trash(path: &std::path::Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut cmd;
    if cfg!(target_os = "macos") {
        cmd = Command::new("osascript");
        cmd.args(["-e", "on run argv"])
            .args([
                "-e",
                "tell application \"Finder\" to delete (POSIX file (item 1 of argv) as alias)",
            ])
            .args(["-e", "end run"]);
    } else {
        cmd = Command::new("gio");
        cmd.arg("trash");
    }
    let done = cmd
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match done {
        Ok(s) if s.success() => Ok(()),
        _ => Err("It could not be moved to the trash".into()),
    }
}

/// Show a file in its folder.
pub fn reveal(path: &std::path::Path) {
    if cfg!(target_os = "macos") {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
    } else if let Some(dir) = path.parent() {
        let _ = open::that_detached(dir);
    }
}

/// No system-wide switch is read here: fades are always on.
pub fn animations_enabled() -> bool {
    true
}

/// Not available here; recordings show no click highlights.
pub fn mouse_down() -> bool {
    false
}

/// Applications cannot scroll other windows here: scrolling captures ask
/// the user to scroll.
pub fn scroll_wheel_at(_at: (i32, i32), _notches: i32) -> bool {
    false
}

impl Grabber {
    /// The pointer is not drawn: the platform capture leaves it out.
    pub fn new(
        monitor: usize,
        _monitor_native: RectI,
        local: RectI,
        _cursor: bool,
    ) -> Result<Self, String> {
        let monitor = Monitor::all()
            .map_err(|e| e.to_string())?
            .into_iter()
            .nth(monitor)
            .ok_or_else(|| "monitor disappeared".to_string())?;
        Ok(Self { monitor, local })
    }

    pub fn grab(&mut self, out: &mut Vec<u32>) -> Result<(), String> {
        let img = self.monitor.capture_image().map_err(|e| e.to_string())?;
        let (iw, ih) = (img.width() as i32, img.height() as i32);
        let raw = img.as_raw();
        let r = self.local;
        out.clear();
        out.reserve_exact((r.w * r.h) as usize);
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                if x >= 0 && y >= 0 && x < iw && y < ih {
                    let i = ((y * iw + x) * 4) as usize;
                    out.push(
                        0xFF00_0000
                            | (raw[i] as u32) << 16
                            | (raw[i + 1] as u32) << 8
                            | raw[i + 2] as u32,
                    );
                } else {
                    out.push(0xFF00_0000);
                }
            }
        }
        Ok(())
    }
}

/// Only Windows has a system snipping tool bound to Print Screen.
pub fn print_screen_opens_snipping_tool() -> bool {
    false
}

pub fn disable_snipping_tool_on_print_screen() -> std::io::Result<()> {
    Ok(())
}

/// Whether there can be a [`LayerSurface`], so markup over the live screen.
pub const DRAWS_ON_SCREEN: bool = false;

/// Whether windows can be excluded from screen recordings and captures.
pub const HIDES_FROM_CAPTURE: bool = cfg!(target_os = "macos");

/// Per-pixel transparent windows are only implemented on Windows; elsewhere
/// recordings simply offer no live markup.
pub struct LayerSurface;

impl LayerSurface {
    pub fn new(
        _window: &winit::window::Window,
        _origin: (i32, i32),
        _w: u32,
        _h: u32,
    ) -> Option<LayerSurface> {
        None
    }

    pub fn set_click_through(&mut self, _on: bool) {}

    pub fn size(&self) -> (u32, u32) {
        (0, 0)
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        &mut []
    }

    pub fn present(&mut self, _dirty: Option<crate::geom::RectI>) -> bool {
        false
    }
}

pub fn active_window() -> u64 {
    0
}

pub fn activate_window(_id: u64) {}

pub fn bring_to_top(_window: &winit::window::Window) {}
