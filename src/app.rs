//! The windowing layer: turns captures into overlay windows, routes input to
//! [`Overlay`], and carries out what the user decided.

use crate::capture::{self, Capture, Shot, WinInfo, WindowCache};
use crate::config::Config;
use crate::geom::RectI;
use crate::hotkey::{self, Hotkeys, Slot};
use crate::hud::Hud;
use crate::ipc::{Message, Request};
use crate::output::{self, Image};
use crate::overlay::{
    self, Button, CursorKind, Finish, Kind, Mode, Mods, Options, Outcome, Overlay, Shared,
};
use crate::record::Recorder;
use crate::settings::{self, Settings};
use crate::trace;
use crate::update;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{
    ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle,
};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::monitor::MonitorHandle;
use winit::window::{CursorIcon, Window, WindowId, WindowLevel};

type Surface = softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>;

pub enum UserEvent {
    Captured(Box<Result<Capture, String>>, Request),
    Message(Message),
    /// A global shortcut was pressed (its id).
    Hotkey(u32),
    /// Its key was let go.
    HotkeyReleased(u32),
    /// A drawing with the screen under it, and what to do with it.
    SketchShot(Result<Image, String>, Finish),
    Menu(String),
    TrayClick,
    RecordingDone(Result<PathBuf, String>),
    TextExtracted(Result<String, String>),
    /// The translated lines of the selection, or why there are none.
    Translations(WindowId, Result<Vec<crate::ocr::Translation>, String>),
    /// An upload finished: the link, or why it failed.
    Uploaded(Result<String, String>),
    /// Boxes over sensitive text in the selection, or why there are none.
    Redacted(WindowId, Result<Vec<crate::geom::RectF>, String>),
    /// A snip was added to the history (refresh the tray menu).
    HistoryChanged,
    /// A full capture was written (see `full`).
    FullSaved,
    /// A capture was renamed, or why it was not.
    Renamed(Result<(), String>),
    /// What the captures page lists, and the bytes full captures take up.
    Captures(Vec<crate::gallery::Item>, u64),
    /// A preview for the captures page.
    Thumb(crate::gallery::ThumbKey, Option<crate::gallery::Thumb>),
    /// App icons for the windows in one full capture.
    PartIcons(PathBuf, crate::gallery::PartIcons),
    /// A capture was read back for editing.
    /// Also the file it was read from, if that is what gets edited.
    EditReady(Box<Result<EditStart, String>>, Option<PathBuf>),
    /// A scrolling capture finished.
    Scrolled(Result<Image, String>),
    /// An update check finished; `true` when the user asked for it.
    Update(Result<update::Outcome, String>, bool),
}

/// An earlier capture that is opened in the overlay again.
pub enum EditStart {
    /// Everything that was on screen.
    Full {
        cap: Capture,
        edit: overlay::Edit,
        dir: PathBuf,
    },
    /// Only the finished picture.
    Picture(Image),
}

/// How this process was started.
pub struct Launch {
    /// Stay alive in the background (tray icon, hotkey, IPC).
    pub daemon: bool,
    /// A capture already running on another thread; it reports back once it
    /// receives the event-loop proxy through this channel.
    pub pending_capture: Option<mpsc::Sender<EventLoopProxy<UserEvent>>>,
    /// A request to start once the event loop runs (delayed one-shot snips).
    pub initial: Option<Request>,
    pub output: Option<PathBuf>,
    pub quiet: bool,
    /// This background instance replaces one that installed an update.
    pub updated: bool,
    /// Open the settings window right away.
    pub open_settings: bool,
    /// Start drawing on the live screen right away.
    pub draw: bool,
    /// Krab was just installed as an app: welcome the user.
    pub installed: bool,
    pub exit_after: Option<Duration>,
}

struct OverlayWin {
    window: Rc<Window>,
    surface: Surface,
    overlay: Overlay,
    /// Index of the monitor in capture order, and its native bounds.
    index: usize,
    native: RectI,
    monitor: Option<MonitorHandle>,
    cursor: CursorKind,
    presented: bool,
    /// A window for one picture instead of a whole monitor.
    floating: bool,
    /// The button of its title bar that was pressed.
    pressed: Option<overlay::WindowHit>,
    /// Scale, primary and name of the monitor, as captured.
    shot: (f32, bool, String),
}

struct Session {
    wins: Vec<OverlayWin>,
    keep: Keep,
    /// The file that was opened for editing.
    origin: Option<PathBuf>,
    /// Optional per-capture overrides for auto-delete behaviour.
    delete_file: Option<bool>,
    clear_clipboard: Option<bool>,
}

/// Lifetime settings captured when a snip finishes or a recording starts.
#[derive(Clone, Copy, Debug)]
struct PendingLifetime {
    seconds: u32,
    delete_file: Option<bool>,
    clear_clipboard: Option<bool>,
}

impl Session {
    /// A picture being edited in an ordinary window, which leaves the screen
    /// free for everything else.
    fn is_window(&self) -> bool {
        self.wins.iter().all(|w| w.floating)
    }
}

/// What a session needs to keep a full capture once it finishes.
enum Keep {
    Nothing,
    /// The screen as it is now.
    Fresh {
        windows: Vec<WinInfo>,
        cache: Option<WindowCache>,
        icons: WindowCache,
    },
    /// An old capture is being edited.
    Same {
        dir: PathBuf,
        /// The monitor shown, and how it was fitted onto this one
        /// (scale, x, y) if the monitors are not the same any more.
        fitted: Option<(usize, (f32, f32, f32))>,
    },
}

/// What differs from a new snip when an old one is opened.
struct Start {
    edit: Option<overlay::Edit>,
    picture: Option<overlay::Picture>,
    keep: Keep,
    /// The file being edited, if it can be replaced.
    origin: Option<PathBuf>,
    /// Show the only picture on this monitor.
    monitor: Option<MonitorHandle>,
    /// In a window of its own size, not over the whole monitor.
    floating: bool,
}

/// A hidden, ready-made overlay window for one monitor. Creating a window is
/// the slowest part of opening the overlay, so windows are made ahead of
/// time (while the screen is still being captured) and reused between snips.
struct PoolWin {
    window: Rc<Window>,
    monitor: MonitorHandle,
}

/// Platforms where a window can exist without being shown. Wayland cannot
/// hide a mapped window, so Linux creates overlay windows on demand instead.
const POOL_WINDOWS: bool = cfg!(any(windows, target_os = "macos"));

/// Position and size of a monitor, or `None` once it is gone (switched off,
/// unplugged, asleep). Ask this before anything else about a monitor that was
/// stored earlier: winit panics on the size of a monitor that is gone.
fn monitor_key(m: &MonitorHandle) -> Option<(i32, i32, u32, u32)> {
    if !crate::platform::monitor_alive(m) {
        return None;
    }
    let (pos, size) = (m.position(), m.size());
    Some((pos.x, pos.y, size.width, size.height))
}

/// `m` if it is still connected.
fn live_monitor(m: Option<MonitorHandle>) -> Option<MonitorHandle> {
    m.filter(crate::platform::monitor_alive)
}

/// Whether a pre-made overlay window still lies exactly on its monitor, given
/// as [`monitor_key`]. Windows moves windows, hidden ones too, to another
/// monitor when theirs goes to sleep or is unplugged and does not bring them
/// back, and leaves their size alone when a monitor is rotated or changes its
/// resolution. The capture would be stretched over the wrong screen.
fn covers_monitor(window: &Window, (x, y, w, h): (i32, i32, u32, u32)) -> bool {
    // Elsewhere the window is only put in place when it is shown.
    if !cfg!(windows) {
        return true;
    }
    let placed = window.outer_position();
    placed.is_ok_and(|p| (p.x, p.y) == (x, y)) && window.inner_size() == PhysicalSize::new(w, h)
}

// Toasts are native notifications on Linux, so only one anchor is used there.
#[cfg_attr(target_os = "linux", allow(dead_code))]
#[derive(Clone, Copy)]
enum Anchor {
    TopCenter,
    /// Where the user wants notifications.
    Toast(crate::hud::ToastPos),
}

struct PinWin {
    window: Rc<Window>,
    surface: Surface,
    pin: crate::pin::Pin,
    scale: f32,
    last_click: Option<Instant>,
}

/// Markup over the live screen or a running recording: a transparent window
/// covering one monitor. It lets every click through to the screen except
/// while the user is drawing.
struct LayerWin {
    window: Rc<Window>,
    surface: crate::platform::LayerSurface,
    overlay: Overlay,
    /// The monitor it covers.
    native: RectI,
    /// What the recorder paints into every frame.
    markup: std::sync::Arc<crate::record::LiveMarkup>,
    cursor: CursorKind,
    /// Something has been shown (later frames only repaint what changed).
    presented: bool,
    /// The window that had the keyboard before drawing started.
    return_focus: u64,
    /// A snip interrupted the drawing: finished, it takes the drawing with
    /// it, cancelled, the drawing goes on.
    snipped: bool,
}

/// One of the transparent windows that are drawn on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LayerId {
    Recording,
    /// Index into [`App::sketches`].
    Sketch(usize),
    Quick,
}

/// How a status window gets its pixels onto the screen.
enum HudSurface {
    /// An ordinary opaque window.
    Plain(Surface),
    /// See-through, for round corners and a shadow (Windows).
    Layer(crate::platform::LayerSurface),
}

struct HudWin {
    window: Rc<Window>,
    surface: HudSurface,
    /// Room for the shadow on every side of the HUD (device pixels).
    pad: i32,
    /// When it was painted last.
    drawn: Instant,
    hud: Hud,
    scale: f32,
    expires: Option<Instant>,
    /// How long it stays; the time starts again while the pointer is on it.
    ttl: Option<Duration>,
    hovered: bool,
}

pub struct App {
    cfg: Config,
    launch: Launch,
    proxy: EventLoopProxy<UserEvent>,
    context: Option<softbuffer::Context<OwnedDisplayHandle>>,
    session: Option<Session>,
    /// The edit window, while a new snip is taken over it.
    parked: Option<Session>,
    /// Quit once the open question about unsaved changes is answered.
    quitting: bool,
    pool: Vec<PoolWin>,
    huds: Vec<HudWin>,
    mods: Mods,
    /// Alt went down on its own in an overlay; releasing it toggles the loupe.
    alt_tap: bool,
    /// A capture thread is running.
    capturing: bool,
    /// Countdown before a delayed capture.
    delay: Option<(Instant, Request)>,
    /// Short pause that lets menus and our own windows disappear first.
    settle: Option<(Instant, Request)>,
    recorder: Option<Recorder>,
    /// Markup drawn over the running recording.
    layer: Option<LayerWin>,
    /// Drawings on the live screen, one per monitor at most.
    sketches: Vec<LayerWin>,
    /// The drawing that lasts as long as its shortcut is held.
    quick: Option<LayerWin>,
    /// Background jobs (text extraction) still running.
    busy: usize,
    /// A finished snip waiting to be copied / saved.
    pending: Option<(Finish, Image)>,
    /// Auto-delete settings for the pending snip.
    pending_lifetime: Option<PendingLifetime>,
    /// Auto-delete settings for the active recording.
    recording_lifetime: Option<PendingLifetime>,
    /// Captures waiting to expire (delete file / clear clipboard).
    expiring: Vec<crate::lifetime::Expiring>,
    /// What was on screen for that snip, to be kept with it.
    pending_full: Option<crate::full::Pending>,
    /// The file that snip was made from, for [`Finish::Save`].
    replace: Option<PathBuf>,
    last_monitor: Option<MonitorHandle>,
    /// Show a sample toast (asked for by the settings, which have no event
    /// loop at hand).
    preview_toast: bool,
    /// Testing aid: when to cancel the open overlay automatically.
    session_deadline: Option<Instant>,
    started: bool,
    tray: Option<tray::Tray>,
    hotkeys: Option<Hotkeys>,
    hotkey_status: hotkey::Statuses,
    settings: Option<SettingsWin>,
    /// Modifier keys, as the settings window sees them.
    key_mods: hotkey::Mods,
    /// Snips pinned to the screen.
    pins: Vec<PinWin>,
    /// Where the next pin goes (the selection's top-left, device pixels).
    pin_at: Option<PhysicalPosition<i32>>,
    /// A scrolling capture is running.
    scrolling: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

struct SettingsWin {
    window: Rc<Window>,
    surface: Surface,
    ui: Settings,
    /// Asks the preview thread for a picture; it ends with the window.
    thumbs: mpsc::Sender<crate::gallery::ThumbKey>,
}

pub fn run(cfg: Config, launch: Launch) -> Result<(), String> {
    crate::brand::set_current(cfg.mark());
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // A menu-bar style app: no Dock icon.
        builder.with_activation_policy(ActivationPolicy::Accessory);
    }
    let event_loop = builder
        .build()
        .map_err(|e| format!("could not start the event loop: {e}"))?;
    trace::mark("event loop ready");
    let proxy = event_loop.create_proxy();
    let capturing = match &launch.pending_capture {
        Some(tx) => tx.send(proxy.clone()).is_ok(),
        None => false,
    };
    let mut app = App {
        cfg,
        launch,
        proxy,
        context: None,
        session: None,
        parked: None,
        quitting: false,
        pool: Vec::new(),
        huds: Vec::new(),
        mods: Mods::default(),
        alt_tap: false,
        capturing,
        delay: None,
        settle: None,
        recorder: None,
        layer: None,
        sketches: Vec::new(),
        quick: None,
        busy: 0,
        pending: None,
        pending_lifetime: None,
        recording_lifetime: None,
        expiring: Vec::new(),
        pending_full: None,
        replace: None,
        last_monitor: None,
        preview_toast: false,
        session_deadline: None,
        started: false,
        tray: None,
        hotkeys: None,
        hotkey_status: std::array::from_fn(|_| hotkey::Status::Off),
        settings: None,
        key_mods: hotkey::Mods::default(),
        pins: Vec::new(),
        pin_at: None,
        scrolling: None,
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())
}

fn cursor_icon(kind: CursorKind) -> CursorIcon {
    match kind {
        CursorKind::Default => CursorIcon::Default,
        CursorKind::Crosshair => CursorIcon::Crosshair,
        CursorKind::Pointer => CursorIcon::Pointer,
        CursorKind::Move => CursorIcon::Move,
        CursorKind::Text => CursorIcon::Text,
        CursorKind::ResizeNs => CursorIcon::NsResize,
        CursorKind::ResizeEw => CursorIcon::EwResize,
        CursorKind::ResizeNesw => CursorIcon::NeswResize,
        CursorKind::ResizeNwse => CursorIcon::NwseResize,
    }
}

/// Find the winit monitor a shot was taken from.
/// Whether `shot` can be shown on `m` exactly where and as it was taken.
fn shows_on(m: &MonitorHandle, shot: &Shot) -> bool {
    let k = shot.px_per_unit();
    let at = |v: i32| (v as f32 * k).round() as i32;
    let pos = (m.position().x, m.position().y);
    (m.size().width, m.size().height) == (shot.w, shot.h)
        && (pos == (shot.native.x, shot.native.y) || pos == (at(shot.native.x), at(shot.native.y)))
}

/// Everything needed to edit the capture at `path` again, or only one screen
/// or window of it.
fn read_edit(path: &Path, part: Option<crate::full::Part>) -> Result<EditStart, String> {
    use crate::full::Part;
    let dir = crate::full::index(&crate::full::root()).remove(path);
    let Some(dir) = dir else {
        return crate::history::load(path).map(EditStart::Picture);
    };
    let (cap, edit) = match crate::full::load(&dir) {
        Ok(full) => full,
        Err(e) => {
            eprintln!("krab: {e}");
            return crate::history::load(path).map(EditStart::Picture);
        }
    };
    let blank = |monitor: usize, rect: RectI, window| overlay::Edit {
        monitor,
        rect: rect.to_f(),
        window,
        lasso: None,
        framed: false,
        markup: Vec::new(),
    };
    let edit = match part {
        None => edit,
        Some(Part::Monitor(i)) => {
            let shot = cap.shots.get(i).ok_or("that screen is gone")?;
            blank(i, RectI::new(0, 0, shot.w as i32, shot.h as i32), None)
        }
        Some(Part::Window(id)) => {
            let win = cap.windows.iter().find(|w| w.id == id);
            let win = win.ok_or("that window is gone")?;
            let (i, shot) = cap
                .shots
                .iter()
                .enumerate()
                .max_by_key(|(_, s)| s.native.intersect(&win.rect).area())
                .ok_or("that window is gone")?;
            let bounds = RectI::new(0, 0, shot.w as i32, shot.h as i32);
            let rect = shot.native_to_local(win.rect).intersect(&bounds);
            blank(i, rect, Some(id))
        }
    };
    Ok(EditStart::Full { cap, edit, dir })
}

fn copy_part(image: &Path, crop: Option<RectI>) -> Result<(), String> {
    let mut img = image::open(image).map_err(|e| e.to_string())?.to_rgba8();
    if let Some(rect) = crop {
        let bounds = RectI::new(0, 0, img.width() as i32, img.height() as i32);
        let rect = rect.intersect(&bounds);
        if rect.is_empty() {
            return Err("The screen or window is empty".into());
        }
        img = image::imageops::crop_imm(
            &img,
            rect.x as u32,
            rect.y as u32,
            rect.w as u32,
            rect.h as u32,
        )
        .to_image();
    }
    output::copy_image(&Image {
        w: img.width(),
        h: img.height(),
        rgba: img.into_raw(),
    })
}

fn match_monitor(monitors: &[MonitorHandle], shot: &Shot, index: usize) -> Option<MonitorHandle> {
    let k = shot.px_per_unit();
    let scaled = (
        (shot.native.x as f32 * k).round() as i32,
        (shot.native.y as f32 * k).round() as i32,
    );
    let raw = (shot.native.x, shot.native.y);
    let monitors: Vec<MonitorHandle> = monitors
        .iter()
        .filter(|m| crate::platform::monitor_alive(m))
        .cloned()
        .collect();
    let pos = |m: &MonitorHandle| (m.position().x, m.position().y);
    let size_ok = |m: &MonitorHandle| m.size().width == shot.w && m.size().height == shot.h;
    monitors
        .iter()
        .find(|m| size_ok(m) && (pos(m) == raw || pos(m) == scaled))
        .or_else(|| monitors.iter().find(|m| pos(m) == raw || pos(m) == scaled))
        .or_else(|| {
            monitors
                .iter()
                .find(|m| !shot.name.is_empty() && m.name().as_deref() == Some(shot.name.as_str()))
        })
        .or_else(|| monitors.get(index))
        .cloned()
}

/// Create a hidden, borderless, always-on-top window covering `monitor`
/// (or the given native bounds when the monitor could not be identified).
fn create_overlay_window(
    el: &ActiveEventLoop,
    monitor: Option<&MonitorHandle>,
    native: RectI,
    size: (u32, u32),
    hide_from_capture: bool,
) -> Option<Rc<Window>> {
    let mut attrs = Window::default_attributes()
        .with_title("Krab")
        .with_decorations(false)
        .with_resizable(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_content_protected(hide_from_capture)
        .with_visible(false);
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowAttributesExtWindows;
        // No drag-and-drop target: skips OLE initialization on the hot path.
        attrs = attrs.with_skip_taskbar(true).with_drag_and_drop(false);
    }
    // macOS full screen would animate into a new Space; "simple full screen"
    // (applied when the window is shown) covers the menu bar without that.
    if !cfg!(target_os = "macos") && monitor.is_some() {
        attrs = attrs.with_fullscreen(Some(winit::window::Fullscreen::Borderless(
            monitor.cloned(),
        )));
    } else {
        let pos = monitor
            .map(|m| m.position())
            .unwrap_or(PhysicalPosition::new(native.x, native.y));
        let size = monitor
            .map(|m| m.size())
            .unwrap_or(PhysicalSize::new(size.0, size.1));
        attrs = attrs.with_position(pos).with_inner_size(size);
    }
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowAttributesExtMacOS;
        attrs = attrs.with_has_shadow(false);
    }
    let window = el.create_window(attrs).ok()?;
    crate::platform::suppress_caption_paint(&window);
    Some(Rc::new(window))
}

/// Krab's icon for the title bar and the taskbar.
fn window_icon() -> Option<winit::window::Icon> {
    let rgba = crate::brand::mark_rgba(crate::brand::current(), 64, false);
    winit::window::Icon::from_rgba(rgba, 64, 64).ok()
}

/// An ordinary window, still hidden, for which Krab draws the title bar.
/// `min` is its smallest size in logical pixels.
fn own_window_attributes(
    min: (f32, f32),
    hide_from_capture: bool,
) -> winit::window::WindowAttributes {
    let attrs = Window::default_attributes()
        .with_title("Krab")
        .with_min_inner_size(winit::dpi::LogicalSize::new(min.0, min.1))
        .with_decorations(false)
        .with_resizable(true)
        .with_content_protected(hide_from_capture)
        .with_visible(false)
        .with_window_icon(window_icon());
    #[cfg(windows)]
    let attrs = {
        use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
        attrs
            .with_undecorated_shadow(true)
            .with_corner_preference(CornerPreference::Round)
            .with_taskbar_icon(window_icon())
            .with_drag_and_drop(false)
    };
    attrs
}

/// The window for editing one picture, at `native`.
fn create_edit_window(
    el: &ActiveEventLoop,
    native: RectI,
    hide_from_capture: bool,
) -> Option<Rc<Window>> {
    let attrs = own_window_attributes(overlay::MIN_WINDOW, hide_from_capture)
        .with_position(PhysicalPosition::new(native.x, native.y))
        .with_inner_size(PhysicalSize::new(native.w as u32, native.h as u32));
    let window = el.create_window(attrs).ok()?;
    crate::platform::suppress_caption_paint(&window);
    Some(Rc::new(window))
}

fn draw_overlay(win: &mut OverlayWin) {
    let size = win.window.inner_size();
    let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
        return;
    };
    if win.surface.resize(w, h).is_err() {
        return;
    }
    let Ok(mut buf) = win.surface.buffer_mut() else {
        return;
    };
    // Age 1: the buffer still holds the frame presented last, so only what
    // changed since has to be painted and handed to the window system.
    let incremental = buf.age() == 1;
    match win
        .overlay
        .render_frame(&mut buf, size.width, size.height, incremental)
    {
        Some(damage) => {
            let rects: Vec<softbuffer::Rect> = damage
                .iter()
                .filter_map(|r| {
                    Some(softbuffer::Rect {
                        x: r.x as u32,
                        y: r.y as u32,
                        width: NonZeroU32::new(r.w as u32)?,
                        height: NonZeroU32::new(r.h as u32)?,
                    })
                })
                .collect();
            let _ = buf.present_with_damage(&rects);
        }
        None => {
            let _ = buf.present();
        }
    }
    if !win.presented {
        win.presented = true;
        trace::mark("overlay on screen");
    }
}

fn draw_layer(layer: &mut LayerWin) {
    let (w, h) = layer.surface.size();
    let incremental = layer.presented;
    let damage = layer
        .overlay
        .render_frame(layer.surface.pixels(), w, h, incremental);
    let dirty = match damage {
        Some(rects) => match rects.into_iter().reduce(|a, b| a.union(&b)) {
            Some(r) => Some(r),
            None => return,
        },
        None => None,
    };
    if layer.surface.present(dirty) {
        layer.presented = true;
    }
}

/// Let `layer` take input for drawing, or only show its markup and let
/// clicks through. Returns whether that changed anything.
fn set_layer_drawing(layer: &mut LayerWin, on: bool) -> bool {
    if layer.overlay.is_drawing() == on {
        return false;
    }
    layer.overlay.set_drawing(on);
    if on {
        layer.return_focus = crate::platform::active_window();
        layer.surface.set_click_through(false);
        layer.window.focus_window();
    } else {
        layer.surface.set_click_through(true);
        crate::platform::activate_window(std::mem::take(&mut layer.return_focus));
    }
    layer.markup.set(layer.overlay.markup());
    draw_layer(layer);
    true
}

/// Take a layer and its markup off the screen.
fn drop_layer(mut layer: LayerWin) {
    if layer.overlay.is_drawing() {
        crate::platform::activate_window(std::mem::take(&mut layer.return_focus));
    }
    layer.window.set_visible(false);
}

/// Let the settings or the edit window fill the screen it is on, or make it as big as it
/// was before.
fn set_own_fullscreen(window: &Window, on: bool) {
    // On Windows the shadow takes a line of pixels at the edge, and the round
    // corners would show what is behind.
    #[cfg(windows)]
    let dress = |on: bool| {
        use winit::platform::windows::{CornerPreference, WindowExtWindows};
        window.set_undecorated_shadow(on);
        window.set_corner_preference(if on {
            CornerPreference::Round
        } else {
            CornerPreference::DoNotRound
        });
    };
    #[cfg(windows)]
    if on {
        dress(false);
    }
    window.set_fullscreen(on.then_some(winit::window::Fullscreen::Borderless(None)));
    #[cfg(windows)]
    if !on {
        dress(true);
    }
}

/// The overlay key for a key press, if it has one.
fn overlay_key(key: &WinitKey) -> Option<overlay::Key> {
    match key {
        WinitKey::Named(NamedKey::Escape) => Some(overlay::Key::Escape),
        WinitKey::Named(NamedKey::Enter) => Some(overlay::Key::Enter),
        WinitKey::Named(NamedKey::Backspace) => Some(overlay::Key::Backspace),
        WinitKey::Named(NamedKey::Delete) => Some(overlay::Key::Delete),
        WinitKey::Named(NamedKey::ArrowLeft) => Some(overlay::Key::Left),
        WinitKey::Named(NamedKey::ArrowRight) => Some(overlay::Key::Right),
        WinitKey::Named(NamedKey::Home) => Some(overlay::Key::Home),
        WinitKey::Named(NamedKey::End) => Some(overlay::Key::End),
        WinitKey::Named(NamedKey::ArrowUp) => Some(overlay::Key::Up),
        WinitKey::Named(NamedKey::ArrowDown) => Some(overlay::Key::Down),
        WinitKey::Character(s) => s.chars().next().map(overlay::Key::Char),
        _ => None,
    }
}

fn draw_hud(win: &mut HudWin) {
    win.drawn = Instant::now();
    let surface = match &mut win.surface {
        HudSurface::Plain(s) => s,
        HudSurface::Layer(layer) => {
            let (w, h) = layer.size();
            let pad = win.pad as u32;
            let (cw, ch) = (w - 2 * pad, h - 2 * pad);
            let mut card = vec![0u32; (cw * ch) as usize];
            win.hud.render(&mut card, cw, ch, win.scale, win.hovered);
            let px = layer.pixels();
            px.fill(0);
            let r = crate::geom::RectF::new(pad as f32, pad as f32, cw as f32, ch as f32);
            let radius = win.hud.radius() * win.scale;
            let mut c = crate::gfx::Canvas::new(px, w, h);
            // The shadow reaches further down than up, by 0.3 of its spread.
            c.shadow(r, radius, pad as f32 / 1.3, 0.5);
            c.draw_image(&card, cw, ch, r, radius);
            layer.present(None);
            return;
        }
    };
    let size = win.window.inner_size();
    let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
        return;
    };
    if surface.resize(w, h).is_err() {
        return;
    }
    let Ok(mut buf) = surface.buffer_mut() else {
        return;
    };
    win.hud
        .render(&mut buf, size.width, size.height, win.scale, win.hovered);
    let _ = buf.present();
}

fn draw_pin(win: &mut PinWin) {
    let size = win.window.inner_size();
    let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
        return;
    };
    if win.surface.resize(w, h).is_err() {
        return;
    }
    let Ok(mut buf) = win.surface.buffer_mut() else {
        return;
    };
    win.pin.render(&mut buf, size.width, size.height, win.scale);
    let _ = buf.present();
}

/// "Screenshots" from ".../Pictures/Screenshots/Krab_x.png".
fn folder_name(path: &Path) -> String {
    path.parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

impl App {
    fn context(
        &mut self,
        el: &ActiveEventLoop,
    ) -> Option<&softbuffer::Context<OwnedDisplayHandle>> {
        if self.context.is_none() {
            self.context = softbuffer::Context::new(el.owned_display_handle()).ok();
        }
        self.context.as_ref()
    }

    /// Whether the overlay is over the screen (an edit window is not).
    fn covers_screen(&self) -> bool {
        self.session.as_ref().is_some_and(|s| !s.is_window())
    }

    fn idle(&self) -> bool {
        self.session.is_none()
            && self.huds.is_empty()
            && !self.capturing
            && self.delay.is_none()
            && self.settle.is_none()
            && self.recorder.is_none()
            && self.busy == 0
            && self.pending.is_none()
            && self.expiring.is_empty()
            && self.settings.is_none()
            && self.pins.is_empty()
            && self.sketches.is_empty()
            && self.scrolling.is_none()
            && !output::clipboard_busy()
    }

    /// Make sure a hidden overlay window exists for every connected monitor.
    fn sync_pool(&mut self, el: &ActiveEventLoop) {
        if !POOL_WINDOWS {
            return;
        }
        let monitors: Vec<(MonitorHandle, (i32, i32, u32, u32))> = el
            .available_monitors()
            .filter_map(|m| monitor_key(&m).map(|k| (m, k)))
            .collect();
        // Windows of monitors that are gone (or changed) are dropped, and so
        // are those that are no longer where their monitor is.
        self.pool.retain(|p| {
            monitor_key(&p.monitor).is_some_and(|key| {
                monitors.iter().any(|(_, k)| *k == key) && covers_monitor(&p.window, key)
            })
        });
        for (m, (x, y, w, h)) in monitors {
            if self
                .pool
                .iter()
                .any(|p| monitor_key(&p.monitor) == Some((x, y, w, h)))
            {
                continue;
            }
            let size = (w, h);
            let native = RectI::new(x, y, w as i32, h as i32);
            if let Some(window) =
                create_overlay_window(el, Some(&m), native, size, self.cfg.hide_from_capture)
            {
                self.pool.push(PoolWin { window, monitor: m });
            }
        }
        trace::mark("overlay windows ready");
    }

    // ---- capture lifecycle -------------------------------------------------

    /// Entry point for every "take a snip" trigger.
    fn request(&mut self, el: &ActiveEventLoop, req: Request) {
        trace::mark("snip requested");
        if let Some(stop) = &self.scrolling {
            // The hotkey doubles as "done" for a scrolling capture.
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        if let Some(rec) = &self.recorder {
            // The hotkey doubles as "stop recording".
            if !rec.is_stopping() {
                self.stop_recording();
            }
            return;
        }
        if self.covers_screen() || self.capturing || self.delay.is_some() || self.settle.is_some() {
            return;
        }
        if req.delay > 0 {
            let secs = req.delay;
            self.begin_delay(el, secs, Request { delay: 0, ..req });
            return;
        }
        if self.rest_sketches(true) {
            // The drawing belongs in the picture, its toolbar does not: give
            // the screen a moment to show it without.
            self.settle = Some((Instant::now() + Duration::from_millis(80), req));
            return;
        }
        self.capturing = true;
        let proxy = self.proxy.clone();
        let snip = req.kind == Kind::Snip;
        let keep = self.cfg.full_captures && snip;
        let precapture = self.cfg.precapture_windows && snip;
        let active = req.active;
        std::thread::spawn(move || {
            let mut result = capture::capture_all(active);
            if keep {
                result = result.map(Capture::precapture_all);
            } else if precapture {
                result = result.map(Capture::precapture);
            }
            let _ = proxy.send_event(UserEvent::Captured(Box::new(result), req));
        });
    }

    /// Open an earlier capture in the overlay again.
    fn open_edit(&mut self, el: &ActiveEventLoop, start: EditStart, origin: Option<PathBuf>) {
        // One edit window at a time: it may hold changes.
        if let Some(session) = self.session.as_ref().filter(|s| s.is_window()) {
            for win in &session.wins {
                win.window.set_minimized(false);
                win.window.focus_window();
            }
            return;
        }
        if self.session.is_some()
            || self.capturing
            || self.recorder.is_some()
            || self.scrolling.is_some()
            || self.delay.is_some()
            || self.settle.is_some()
        {
            return;
        }
        let monitors: Vec<MonitorHandle> = el
            .available_monitors()
            .filter(crate::platform::monitor_alive)
            .collect();
        // Where the settings window is, if only one monitor is needed.
        let here = self
            .settings
            .as_ref()
            .and_then(|s| live_monitor(s.window.current_monitor()))
            .or_else(|| live_monitor(el.primary_monitor()))
            .or_else(|| monitors.first().cloned());
        let Some(here) = here else {
            return;
        };
        let (mw, mh) = (here.size().width, here.size().height);
        let scale = here.scale_factor() as f32;
        let req = Request {
            mode: Some(Mode::Rect),
            quick: Some(false),
            ..Request::default()
        };
        let (cap, mut start) = match start {
            EditStart::Full { cap, edit, dir } => {
                let same = cap
                    .shots
                    .iter()
                    .all(|s| monitors.iter().any(|m| shows_on(m, s)));
                if same {
                    let start = Start {
                        edit: Some(edit),
                        picture: None,
                        keep: Keep::Same { dir, fitted: None },
                        monitor: None,
                        floating: false,
                        origin: None,
                    };
                    (cap, start)
                } else {
                    // Other monitors by now: show the one that matters here.
                    let Capture {
                        mut shots,
                        windows,
                        precaptured,
                        ..
                    } = cap;
                    let index = edit.monitor.min(shots.len() - 1);
                    let shot = shots.swap_remove(index);
                    let fit = overlay::fit(shot.w, shot.h, mw, mh);
                    let (k, x, y) = fit;
                    // Native units per pixel of the fitted picture, so that
                    // the windows end up where they are shown.
                    let unit = 1.0 / (shot.px_per_unit() * k);
                    let f = |v: f32| (v * unit).round() as i32;
                    let native = RectI::new(
                        shot.native.x - f(x),
                        shot.native.y - f(y),
                        f(mw as f32),
                        f(mh as f32),
                    );
                    let shot = Shot {
                        px: overlay::fitted(&shot.px, shot.w, shot.h, mw, mh),
                        native,
                        w: mw,
                        h: mh,
                        scale,
                        ..shot
                    };
                    let cap = Capture {
                        shots: vec![shot],
                        windows,
                        cursor: None,
                        active: None,
                        precaptured,
                    };
                    let edit = overlay::Edit {
                        monitor: 0,
                        ..edit.mapped(k, x, y)
                    };
                    let start = Start {
                        edit: Some(edit),
                        picture: None,
                        keep: Keep::Same {
                            dir,
                            fitted: Some((index, fit)),
                        },
                        monitor: Some(here),
                        floating: false,
                        origin: None,
                    };
                    (cap, start)
                }
            }
            EditStart::Picture(img) => {
                // Only a picture as big as the monitor covers all of it.
                let window = overlay::window_size(img.w, img.h, scale, mw, mh);
                let floating = window.is_some();
                let (w, h) = window.unwrap_or((mw, mh));
                let corner = here.position();
                let native = RectI::new(
                    corner.x + (mw - w) as i32 / 2,
                    corner.y + (mh - h) as i32 / 2,
                    w as i32,
                    h as i32,
                );
                let spot = overlay::fit(img.w, img.h, w, h);
                let mut picture = overlay::Picture {
                    w: img.w,
                    h: img.h,
                    px: crate::gfx::rgba_to_argb(&img.rgba),
                    alpha: (!img.is_opaque())
                        .then(|| img.rgba.chunks_exact(4).map(|p| p[3]).collect()),
                    at: Default::default(),
                };
                picture.at = picture.rect_at(spot);
                let shot = Shot {
                    native,
                    w,
                    h,
                    px: picture.placed(w, h, spot),
                    scale,
                    primary: true,
                    name: String::new(),
                };
                let cap = Capture {
                    shots: vec![shot],
                    windows: Vec::new(),
                    cursor: None,
                    active: None,
                    precaptured: None,
                };
                let start = Start {
                    edit: None,
                    picture: Some(picture),
                    keep: Keep::Nothing,
                    monitor: Some(here),
                    floating,
                    origin: None,
                };
                (cap, start)
            }
        };
        start.origin = origin;
        self.open_session(el, cap, req, Some(start));
    }

    /// Read a capture back on another thread; `EditReady` follows.
    fn load_edit(&mut self, path: PathBuf, part: Option<crate::full::Part>) {
        self.busy += 1;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            // A part of a capture is another picture than the file.
            let origin = part.is_none().then(|| path.clone());
            let result = read_edit(&path, part);
            let _ = proxy.send_event(UserEvent::EditReady(Box::new(result), origin));
        });
    }

    /// What to keep of the session that finished on monitor `idx`.
    fn take_full(&mut self, idx: usize) -> Option<crate::full::Pending> {
        use crate::full::{Pending, Pixels};
        let session = self.session.as_mut()?;
        match std::mem::replace(&mut session.keep, Keep::Nothing) {
            Keep::Nothing => None,
            Keep::Fresh {
                windows,
                cache,
                icons,
            } => {
                let edit = session.wins[idx].overlay.edit_state(idx)?;
                let shots = session
                    .wins
                    .iter_mut()
                    .map(|win| {
                        let (px, w, h) = win.overlay.take_screen();
                        let (scale, primary, name) = win.shot.clone();
                        Shot {
                            native: win.native,
                            w,
                            h,
                            px,
                            scale,
                            primary,
                            name,
                        }
                    })
                    .collect();
                let pixels = Pixels::Fresh {
                    shots,
                    windows,
                    cache,
                    icons,
                };
                Some(Pending { pixels, edit })
            }
            Keep::Same { dir, fitted } => {
                let win = &session.wins[idx];
                let edit = match fitted {
                    Some((monitor, (k, x, y))) => {
                        let edit = win.overlay.edit_state(monitor)?;
                        edit.mapped(1.0 / k, -x / k, -y / k)
                    }
                    None => win.overlay.edit_state(win.index)?,
                };
                let pixels = Pixels::Same(dir);
                Some(Pending { pixels, edit })
            }
        }
    }

    fn open_session(
        &mut self,
        el: &ActiveEventLoop,
        cap: Capture,
        req: Request,
        start: Option<Start>,
    ) {
        trace::mark("capture received");
        // Our own toasts must not sit on top of the overlay.
        self.huds.retain(|h| !matches!(h.hud, Hud::Toast { .. }));
        if !start.as_ref().is_some_and(|s| s.floating) {
            // Nor drawings: they are in the picture already.
            self.rest_sketches(false);
            self.close_quick();
            self.cloak_sketches(true);
        }

        self.sync_pool(el);
        let monitors: Vec<MonitorHandle> = el.available_monitors().collect();
        let mode = req
            .mode
            .or_else(|| Mode::parse(&self.cfg.default_mode))
            .unwrap_or(Mode::Rect);
        let lifetime = match req.lifetime {
            Some(0) => None,
            Some(n) => Some(n),
            None if req.timed || (self.cfg.lifetime_default && start.is_none()) => {
                Some(self.cfg.lifetime_seconds)
            }
            None => None,
        };
        let shared = Shared {
            mode,
            kind: req.kind,
            delay: self.cfg.delay_seconds,
            lifetime,
        };
        let mut opts = Options::from_config(&self.cfg);
        if let Some(q) = req.quick {
            opts.quick_copy = q;
        }
        opts.quick_text = req.text;
        opts.scroll = req.scroll;
        if req.kind == Kind::Record && opts.record_format == crate::record::Format::Mp4 {
            crate::record::warm_up();
        }
        let cursor = cap.cursor;
        let Capture {
            shots,
            windows,
            active,
            precaptured,
            ..
        } = cap;
        opts.precaptured = precaptured.clone();
        if start.is_some() {
            // The windows of back then: what is open now is something else.
            opts.grab_window = None;
            opts.window_icon = None;
        }
        let only = start.as_ref().and_then(|s| s.monitor.clone());
        let floating = start.as_ref().is_some_and(|s| s.floating);
        let mut wins = Vec::with_capacity(shots.len());
        let mut focus = 0;

        for (index, shot) in shots.into_iter().enumerate() {
            let monitor = only
                .clone()
                .or_else(|| match_monitor(&monitors, &shot, index));
            let meta = (shot.scale, shot.primary, shot.name.clone());
            let native = shot.native;
            let (w, h) = (shot.w, shot.h);
            let under_cursor = match cursor {
                Some((x, y)) => native.contains(x, y),
                None => shot.primary,
            };
            let overlay = Overlay::new(shot, &windows, opts.clone(), shared);

            // Prefer a pre-made window for this monitor.
            let covered = monitor.as_ref().filter(|_| !floating);
            let pooled = covered.and_then(monitor_key).and_then(|key| {
                self.pool
                    .iter()
                    .position(|p| monitor_key(&p.monitor) == Some(key))
                    .map(|i| self.pool.swap_remove(i).window)
            });
            let window = match pooled {
                Some(window) => window,
                None => {
                    let hide = self.cfg.hide_from_capture;
                    let window = if floating {
                        create_edit_window(el, native, hide)
                    } else {
                        create_overlay_window(el, covered, native, (w, h), hide)
                    };
                    let Some(window) = window else {
                        continue;
                    };
                    window
                }
            };
            let Some(context) = self.context(el) else {
                continue;
            };
            let Ok(surface) = softbuffer::Surface::new(context, window.clone()) else {
                continue;
            };
            if under_cursor {
                focus = wins.len();
            }
            wins.push(OverlayWin {
                window,
                surface,
                overlay,
                index,
                native,
                monitor,
                cursor: CursorKind::Default,
                presented: false,
                floating,
                pressed: None,
                shot: meta,
            });
        }
        if wins.is_empty() {
            self.cloak_sketches(false);
            self.resume_sketches();
            self.toast(
                el,
                "Krab could not open the overlay".into(),
                String::new(),
                None,
                None,
            );
            return;
        }
        trace::mark("windows created");
        Overlay::link_apps(wins.iter_mut().map(|win| &mut win.overlay));

        // Snip the active window: select it on the monitor that shows most
        // of it. Without one (the desktop has the focus), the window is picked
        // by hand as usual.
        if req.active {
            let picked = active.and_then(|id| {
                let rect = windows.iter().find(|w| w.id == id)?.rect;
                let i = (0..wins.len()).max_by_key(|&i| wins[i].native.intersect(&rect).area())?;
                wins[i].overlay.select_window_id(id).then_some(i)
            });
            if let Some(i) = picked {
                focus = i;
            }
        }
        if mode == Mode::Fullscreen {
            wins[focus].overlay.select_all();
        }
        let mut origin = None;
        let keep = match start {
            Some(start) => {
                origin = start.origin;
                wins[focus].overlay.set_replaceable(origin.is_some());
                if let Some(edit) = start.edit {
                    focus = wins
                        .iter()
                        .position(|w| w.index == edit.monitor)
                        .unwrap_or(focus);
                    wins[focus].overlay.set_replaceable(origin.is_some());
                    wins[focus].overlay.restore_edit(edit);
                }
                if let Some(picture) = start.picture {
                    let ov = &mut wins[focus].overlay;
                    if start.floating {
                        ov.set_picture_window(picture);
                    } else {
                        ov.set_picture(picture);
                    }
                }
                start.keep
            }
            None if self.cfg.full_captures && req.kind == Kind::Snip => Keep::Fresh {
                // Snapshot app icons while these window handles are still live,
                // including when the user never opens the window picker.
                icons: WindowCache::with_grabber(
                    windows.iter().map(|w| w.id).collect(),
                    capture::window_icon,
                ),
                windows,
                cache: precaptured,
            },
            None => Keep::Nothing,
        };
        self.last_monitor = wins[focus].monitor.clone();
        for (i, win) in wins.iter_mut().enumerate() {
            win.overlay.set_mods(self.mods);
            win.window.set_content_protected(self.cfg.hide_from_capture);
            if cfg!(windows) {
                // Render first, then show and blit while cloaked: the overlay
                // appears with its first frame already in place.
                crate::platform::cloak(&win.window, true);
                let size = win.window.inner_size();
                if let (Some(w), Some(h)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                {
                    if win.surface.resize(w, h).is_ok() {
                        if let Ok(mut buf) = win.surface.buffer_mut() {
                            win.overlay.render(&mut buf, size.width, size.height);
                            win.window.set_visible(true);
                            let _ = buf.present();
                            win.presented = true;
                        }
                    }
                }
            }
            win.window.set_visible(true);
            crate::platform::cloak(&win.window, false);
            #[cfg(target_os = "macos")]
            {
                use winit::platform::macos::WindowExtMacOS;
                if !floating && !win.window.simple_fullscreen() {
                    win.window.set_simple_fullscreen(true);
                }
            }
            if i == focus {
                win.window.focus_window();
            }
            win.window.request_redraw();
        }
        trace::mark("overlay on screen");
        for win in &mut wins {
            win.overlay.scan_qr();
        }
        // An edit window stays where it is and goes on after this snip.
        self.parked = self.session.take().filter(Session::is_window);
        self.session = Some(Session {
            wins,
            keep,
            origin,
            delete_file: req.delete_file,
            clear_clipboard: req.clear_clipboard,
        });
        self.session_deadline = self.launch.exit_after.map(|d| Instant::now() + d);
        self.after_input(el, focus);
    }

    fn close_session(&mut self) {
        if let Some(session) = self.session.take() {
            self.cloak_sketches(false);
            for win in session.wins {
                win.window.set_visible(false);
                // Keep the window for the next snip; its pixel buffers (the
                // surface) are dropped so an idle Krab stays small.
                if let (true, Some(monitor)) = (
                    POOL_WINDOWS && self.launch.daemon && !win.floating,
                    live_monitor(win.monitor),
                ) {
                    self.pool.push(PoolWin {
                        window: win.window,
                        monitor,
                    });
                }
            }
            // Back to the edit window, if one is open.
            self.session = self.parked.take();
            for win in self.session.iter().flat_map(|s| &s.wins) {
                win.window.request_redraw();
            }
        }
    }

    /// The overlay a background job was started from, if it is still open and
    /// has something selected.
    fn asking_overlay(&mut self, id: WindowId) -> Option<&mut OverlayWin> {
        let sessions = self.session.iter_mut().chain(&mut self.parked);
        sessions
            .flat_map(|s| &mut s.wins)
            .find(|w| w.window.id() == id && w.overlay.has_selection())
    }

    /// Bookkeeping after any input reached overlay `idx`.
    fn after_input(&mut self, el: &ActiveEventLoop, idx: usize) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        // A pick from another screen must run the whole selection path there,
        // including quick copy, scrolling capture and recording coordinates.
        let idx = match session.wins[idx].overlay.take_remote_pick() {
            Some((screen, id)) if session.wins[screen].overlay.select_window_id(id) => screen,
            _ => idx,
        };
        if session.wins[idx].overlay.take_started_selection() {
            // Only one monitor holds a selection at a time.
            for (i, win) in session.wins.iter_mut().enumerate() {
                if i != idx && win.overlay.has_selection() {
                    win.overlay.clear_selection();
                }
            }
        }
        let shared = session.wins[idx].overlay.shared();
        let rec_format = session.wins[idx].overlay.record_format();
        let rec_audio = session.wins[idx].overlay.record_audio();
        let outcome = session.wins[idx].overlay.take_outcome();
        if outcome.is_none() && !session.wins[idx].overlay.is_asking() {
            // Answered with "Cancel": Krab stays.
            self.quitting = false;
        }
        let preview = session.wins[idx].overlay.app_preview();
        for (i, win) in session.wins.iter_mut().enumerate() {
            win.overlay.set_shared(shared);
            win.overlay.set_remote_preview(
                preview
                    .filter(|(screen, _)| *screen == i && i != idx)
                    .map(|(_, id)| id),
            );
            win.overlay.set_record_prefs(rec_format, rec_audio);
            let kind = win.overlay.cursor_kind();
            if kind != win.cursor {
                win.cursor = kind;
                win.window.set_cursor(cursor_icon(kind));
            }
            if win.overlay.take_dirty() {
                win.window.request_redraw();
            }
        }
        if rec_format.as_str() != self.cfg.record_format
            || rec_audio.as_str() != self.cfg.record_audio
        {
            self.cfg.record_format = rec_format.as_str().into();
            self.cfg.record_audio = rec_audio.as_str().into();
            let _ = self.cfg.save();
            if let Some(sw) = &mut self.settings {
                sw.ui.cfg.record_format = self.cfg.record_format.clone();
                sw.ui.cfg.record_audio = self.cfg.record_audio.clone();
                sw.ui.invalidate();
                sw.window.request_redraw();
            }
            if rec_format == crate::record::Format::Mp4 {
                crate::record::warm_up();
            }
        }
        if let Some(outcome) = outcome {
            self.handle_outcome(el, idx, outcome);
        }
    }

    fn set_edit_fullscreen(&mut self, idx: usize, on: bool) {
        if let Some(win) = self.session.as_mut().and_then(|s| s.wins.get_mut(idx)) {
            set_own_fullscreen(&win.window, on);
            win.overlay.set_fullscreen(on);
            win.window.request_redraw();
        }
    }

    fn handle_outcome(&mut self, el: &ActiveEventLoop, idx: usize, outcome: Outcome) {
        match outcome {
            Outcome::CopyQr(text) => {
                self.close_session();
                self.resume_sketches();
                match output::copy_text(&text) {
                    Ok(()) => self.toast(el, "QR code copied".into(), String::new(), None, None),
                    Err(e) => self.toast(
                        el,
                        "Could not copy QR code".into(),
                        e.to_string(),
                        None,
                        None,
                    ),
                }
            }
            Outcome::CopyText(text) => {
                let _ = output::copy_text(&text);
            }
            // Only offered while drawing on the live screen.
            Outcome::WithScreen(_) => {}
            Outcome::Cancel => {
                self.close_session();
                self.resume_sketches();
                if self.quitting {
                    self.quit(el);
                }
            }
            Outcome::LeaveFullscreen => self.set_edit_fullscreen(idx, false),
            Outcome::Redact(img) => {
                let Some(id) = self.session.as_ref().map(|s| s.wins[idx].window.id()) else {
                    return;
                };
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let _ = proxy.send_event(UserEvent::Redacted(id, crate::redact::find(&img)));
                });
            }
            Outcome::Translate(img, language) => {
                let Some(id) = self.session.as_ref().map(|s| s.wins[idx].window.id()) else {
                    return;
                };
                self.busy += 1;
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let result = crate::ocr::translate_lines(&img, &language);
                    let _ = proxy.send_event(UserEvent::Translations(id, result));
                });
            }
            Outcome::Scroll(rect) => {
                let Some((index, native)) = self
                    .session
                    .as_ref()
                    .map(|s| (s.wins[idx].index, s.wins[idx].native))
                else {
                    return;
                };
                self.close_session();
                self.start_scrolling(el, index, native, rect);
            }
            Outcome::Finish(kind, img) => {
                if kind == Finish::Pin {
                    self.pin_at = self.session.as_ref().and_then(|s| {
                        let w = &s.wins[idx];
                        let sel = w.overlay.selection()?;
                        let o = w.window.inner_position().ok()?;
                        Some(PhysicalPosition::new(o.x + sel.x, o.y + sel.y))
                    });
                }
                let lifetime = self.session.as_ref().and_then(|s| {
                    s.wins[idx]
                        .overlay
                        .shared()
                        .lifetime
                        .map(|seconds| PendingLifetime {
                            seconds,
                            delete_file: s.delete_file,
                            clear_clipboard: s.clear_clipboard,
                        })
                });
                let hides_temp = lifetime
                    .is_some_and(|l| l.delete_file.unwrap_or(self.cfg.lifetime_delete_file));
                self.pending_lifetime = lifetime;
                // Do not keep a permanent full-screen backup of an auto-deleting snip.
                // Nor one that opens as a snip for a picture of the drawing alone.
                self.pending_full = if hides_temp || kind == Finish::SaveDrawing {
                    None
                } else {
                    self.take_full(idx)
                };
                self.replace = self.session.as_mut().and_then(|s| s.origin.take());
                if kind != Finish::ExtractText {
                    // They are in the picture now.
                    self.drop_snipped_sketches();
                }
                self.close_session();
                self.resume_sketches();
                // Delivered from `about_to_wait`: showing a native dialog (a
                // nested message loop) from inside a window-event callback
                // leaves the event loop unable to shut down afterwards.
                self.pending = Some((kind, img));
            }
            Outcome::Delay(secs) => {
                let (shared, delete_file, clear_clipboard) = self
                    .session
                    .as_ref()
                    .map(|s| {
                        (
                            Some(s.wins[idx].overlay.shared()),
                            s.delete_file,
                            s.clear_clipboard,
                        )
                    })
                    .unwrap_or((None, None, None));
                self.close_session();
                self.resume_sketches();
                let req = Request {
                    mode: shared.map(|s| s.mode),
                    kind: shared.map(|s| s.kind).unwrap_or(Kind::Snip),
                    delay: 0,
                    quick: None,
                    text: false,
                    scroll: false,
                    active: false,
                    timed: false,
                    lifetime: shared.and_then(|s| s.lifetime),
                    delete_file,
                    clear_clipboard,
                };
                self.begin_delay(el, secs, req);
            }
            Outcome::Record(rect) => {
                let Some((index, native, monitor, markup, lifetime)) =
                    self.session.as_ref().map(|s| {
                        let lifetime =
                            s.wins[idx]
                                .overlay
                                .shared()
                                .lifetime
                                .map(|seconds| PendingLifetime {
                                    seconds,
                                    delete_file: s.delete_file,
                                    clear_clipboard: s.clear_clipboard,
                                });
                        (
                            s.wins[idx].index,
                            s.wins[idx].native,
                            s.wins[idx].monitor.clone(),
                            s.wins[idx].overlay.live_markup(),
                            lifetime,
                        )
                    })
                else {
                    return;
                };
                self.close_session();
                for layer in &mut self.sketches {
                    layer.snipped = false;
                }
                self.last_monitor = monitor;
                self.recording_lifetime = lifetime;
                self.start_recording(el, index, native, rect, markup);
            }
        }
    }

    // ---- results -----------------------------------------------------------

    /// Remember a finished snip for the tray's "Recent snips" and the
    /// captures page, with everything that was on screen if that is kept.
    fn remember(&mut self, img: &Image, saved: Option<PathBuf>) {
        let full = self.pending_full.take();
        let history = self.cfg.history;
        if !history && (full.is_none() || saved.is_none()) {
            return;
        }
        if full.is_some() {
            self.busy += 1;
        }
        let limit = self.full_limit();
        let img = img.clone();
        let proxy = self.proxy.clone();
        let writing = std::thread::spawn(move || {
            let path = if history {
                crate::history::add(&img, saved.as_deref()).ok()
            } else {
                saved
            };
            drop(img);
            let _ = proxy.send_event(UserEvent::HistoryChanged);
            if let Some(full) = full {
                if let Some(path) = path {
                    let root = crate::full::root();
                    if let Err(e) = crate::full::save(&root, &path, full, limit) {
                        eprintln!("krab: could not keep the full capture: {e}");
                    }
                }
                let _ = proxy.send_event(UserEvent::FullSaved);
            }
        });
        if self.quitting {
            let _ = writing.join();
        }
    }

    /// How many bytes full captures may take up.
    fn full_limit(&self) -> u64 {
        self.cfg.full_captures_gb as u64 * 1_000_000_000
    }

    /// Read the list for the captures page again, if it can be seen.
    fn refresh_captures(&self) {
        if self.settings.is_none() {
            return;
        }
        let cfg = self.cfg.clone();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let items = crate::gallery::list(&cfg);
            let bytes = crate::full::size(&crate::full::root());
            let _ = proxy.send_event(UserEvent::Captures(items, bytes));
        });
    }

    /// Write an edited picture over its file, or as a new one.
    fn write_edited(&mut self, kind: Finish, img: &Image) -> Result<PathBuf, String> {
        match self.replace.take() {
            Some(path) if kind == Finish::Save => {
                img.replace(&path, self.cfg.jpeg_quality)?;
                if let Some(sw) = &mut self.settings {
                    sw.ui.forget_thumbs(&path);
                    sw.window.request_redraw();
                }
                Ok(path)
            }
            _ if kind == Finish::SaveDrawing => output::save_drawing(img, &self.cfg),
            _ => output::auto_save(img, &self.cfg),
        }
    }

    /// Schedule a timed capture to delete its file and/or clear the clipboard
    /// once its lifetime has elapsed.
    fn schedule_expiry(
        &mut self,
        lifetime: Option<PendingLifetime>,
        path: Option<PathBuf>,
        clipboard: Option<output::ClipboardToken>,
    ) -> Option<String> {
        let lifetime = lifetime?;
        let delete_file = lifetime
            .delete_file
            .unwrap_or(self.cfg.lifetime_delete_file)
            && path.is_some();
        let clear_clipboard = lifetime
            .clear_clipboard
            .unwrap_or(self.cfg.lifetime_clear_clipboard)
            && clipboard.is_some();
        if !delete_file && !clear_clipboard {
            return None;
        }
        self.expiring.push(crate::lifetime::Expiring::new(
            lifetime.seconds,
            path,
            clipboard,
            delete_file,
            clear_clipboard,
        ));
        crate::lifetime::expiry_detail(lifetime.seconds, delete_file, clear_clipboard)
    }

    fn deliver(&mut self, el: &ActiveEventLoop, kind: Finish, img: Image) {
        let quality = self.cfg.jpeg_quality;
        let lifetime = self.pending_lifetime.take();
        let hide_temp =
            lifetime.is_some_and(|l| l.delete_file.unwrap_or(self.cfg.lifetime_delete_file));
        match kind {
            Finish::Pin => {
                if !hide_temp {
                    self.remember(&img, None);
                }
                let at = self.pin_at.take();
                self.open_pin(el, img, at);
            }
            Finish::Copy => {
                let mut title = String::new();
                let mut detail = String::new();
                let mut action = None;
                let mut clip_token = None;
                if self.cfg.copy_to_clipboard {
                    match output::copy_image_tracked(&img) {
                        Ok(token) => {
                            title = "Copied to clipboard".into();
                            clip_token = Some(token);
                        }
                        Err(e) => {
                            title = "Could not copy to the clipboard".into();
                            detail = e;
                        }
                    }
                }
                let saved = match &self.launch.output {
                    Some(path) => Some(img.save(path, quality).map(|_| path.clone())),
                    None if self.cfg.auto_save => Some(output::auto_save(&img, &self.cfg)),
                    None => None,
                };
                match saved {
                    Some(Ok(path)) => {
                        self.remember(&img, Some(path.clone()));
                        if title.is_empty() {
                            title = "Screenshot saved".into();
                        }
                        if detail.is_empty() {
                            detail = format!("Saved to {} - click to open", folder_name(&path));
                        }
                        action = Some(path);
                    }
                    Some(Err(e)) => {
                        if !hide_temp {
                            self.remember(&img, None);
                        }
                        detail = format!("Not saved: {e}");
                    }
                    None => {
                        if !hide_temp {
                            self.remember(&img, None);
                        }
                    }
                }
                if let Some(exp) = self.schedule_expiry(lifetime, action.clone(), clip_token) {
                    detail = if action.is_some() {
                        format!("{exp} - click to open")
                    } else if detail.is_empty() {
                        exp
                    } else {
                        format!("{detail} ({exp})")
                    };
                }
                if title.is_empty() {
                    title = "Snip taken".into();
                }
                self.toast(el, title, detail, Some(&img), action);
            }
            Finish::Save | Finish::SaveCopy | Finish::SaveDrawing => match self.write_edited(kind, &img) {
                Ok(path) => {
                    self.remember(&img, Some(path.clone()));
                    let detail = match self.schedule_expiry(lifetime, Some(path.clone()), None) {
                        Some(exp) => format!("{exp} - click to open"),
                        None => format!("Saved to {} - click to open", folder_name(&path)),
                    };
                    self.toast(
                        el,
                        "Screenshot saved".into(),
                        detail,
                        Some(&img),
                        Some(path),
                    );
                }
                // The changes must not get lost: let the user pick a place.
                Err(e) => {
                    self.quitting = false;
                    self.pending_lifetime = lifetime;
                    self.toast(el, "Could not save".into(), e, Some(&img), None);
                    // A drawing that takes the mouse would cover the dialog.
                    self.rest_sketches(false);
                    self.deliver(el, Finish::SaveAs, img);
                }
            },
            Finish::SaveAs => {
                // Copy first so the snip survives a cancelled dialog.
                let clip_token = if self.cfg.copy_to_clipboard {
                    output::copy_image_tracked(&img).ok()
                } else {
                    None
                };
                let copied = clip_token.is_some();
                let result = output::save_as(&img, &self.cfg);
                let saved_path = result.as_ref().ok().cloned().flatten();
                if saved_path.is_some() || !hide_temp {
                    self.remember(&img, saved_path.clone());
                }
                match result {
                    Ok(Some(path)) => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let detail =
                            match self.schedule_expiry(lifetime, Some(path.clone()), clip_token) {
                                Some(exp) => format!("{exp} - click to open"),
                                None => format!("{name} - click to open"),
                            };
                        self.toast(
                            el,
                            "Screenshot saved".into(),
                            detail,
                            Some(&img),
                            Some(path),
                        );
                    }
                    Ok(None) if copied => {
                        let detail = self
                            .schedule_expiry(lifetime, None, clip_token)
                            .unwrap_or_else(|| "Not saved to a file".into());
                        self.toast(el, "Copied to clipboard".into(), detail, Some(&img), None);
                    }
                    Ok(None) => {}
                    Err(e) => self.toast(el, "Could not save".into(), e, Some(&img), None),
                }
            }
            Finish::OpenExternal => {
                let saved = if self.cfg.auto_save {
                    output::auto_save(&img, &self.cfg)
                } else {
                    let path = output::unique_path(&std::env::temp_dir(), "Krab", "png");
                    img.save(&path, quality).map(|_| path)
                };
                match saved {
                    Ok(path) => {
                        if self.cfg.auto_save || !hide_temp {
                            self.remember(&img, self.cfg.auto_save.then(|| path.clone()));
                        }
                        output::open_path(&path);
                        let detail = self
                            .schedule_expiry(lifetime, Some(path.clone()), None)
                            .unwrap_or_else(|| format!("Saved to {}", folder_name(&path)));
                        self.toast(
                            el,
                            "Opened in your default app".into(),
                            detail,
                            Some(&img),
                            Some(path),
                        );
                    }
                    Err(e) => self.toast(el, "Could not save".into(), e, Some(&img), None),
                }
            }
            Finish::ExtractText => {
                self.busy += 1;
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let _ =
                        proxy.send_event(UserEvent::TextExtracted(crate::ocr::extract_text(&img)));
                });
            }
            Finish::GoogleLens => {
                // Google Lens accepts pasted images: the snip goes on the
                // clipboard, ready to paste.
                let copied = output::copy_image(&img).is_ok();
                output::open_url("https://lens.google.com/");
                self.toast(
                    el,
                    "Google Lens opened".into(),
                    if copied {
                        if cfg!(target_os = "macos") {
                            "Paste the snip there with Cmd+V".into()
                        } else {
                            "Paste the snip there with Ctrl+V".into()
                        }
                    } else {
                        "The snip could not be copied".into()
                    },
                    None,
                    None,
                );
            }
            Finish::Upload => {
                self.remember(&img, None);
                self.busy += 1;
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let _ = proxy.send_event(UserEvent::Uploaded(crate::upload::upload(&img)));
                });
            }
        }
    }

    fn toast(
        &mut self,
        el: &ActiveEventLoop,
        title: String,
        detail: String,
        img: Option<&Image>,
        action: Option<PathBuf>,
    ) {
        if !self.cfg.notifications {
            return;
        }
        self.show_toast(el, title, detail, img, action);
    }

    /// A toast that shows whether or not notifications are switched on
    /// (the preview in the settings).
    fn show_toast(
        &mut self,
        el: &ActiveEventLoop,
        title: String,
        detail: String,
        img: Option<&Image>,
        action: Option<PathBuf>,
    ) {
        #[cfg(target_os = "linux")]
        {
            // Desktop notifications are the native idiom here (and Wayland
            // does not let applications position their own windows).
            let _ = (el, img);
            let mut n = notify_rust::Notification::new();
            n.appname("Krab")
                .summary(&title)
                .body(&detail)
                .icon("camera-photo")
                .timeout(3500);
            if let Some(path) = action.as_deref().and_then(Path::to_str) {
                n.image_path(path);
            }
            let _ = n.show();
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.huds.retain(|h| !matches!(h.hud, Hud::Toast { .. }));
            let size = crate::hud::ToastSize::parse(&self.cfg.toast_size);
            let pos = crate::hud::ToastPos::parse(&self.cfg.toast_position);
            let (tw, th) = size.thumb_size();
            let thumb = img.map(|i| crate::hud::thumbnail(i, tw, th));
            let hud = Hud::toast(title, detail, thumb, action, size).at_top(pos.top());
            self.show_hud(el, hud, Anchor::Toast(pos), Some(crate::hud::TOAST_TIME));
        }
    }

    fn show_hud(&mut self, el: &ActiveEventLoop, hud: Hud, anchor: Anchor, ttl: Option<Duration>) {
        // The screen of the last snip, else the main screen.
        let monitor = live_monitor(self.last_monitor.clone())
            .or_else(|| el.primary_monitor())
            .or_else(|| el.available_monitors().next());
        let (origin, area, scale) = match &monitor {
            Some(m) => (m.position(), m.size(), m.scale_factor() as f32),
            None => (
                PhysicalPosition::new(0, 0),
                PhysicalSize::new(1280, 720),
                1.0,
            ),
        };
        let (lw, lh) = hud.size();
        let (w, h) = ((lw * scale).round() as u32, (lh * scale).round() as u32);
        let margin = (16.0 * scale) as i32;
        // See-through around the round shape, with room for a shadow in the
        // gap kept to the edge of the screen.
        let see_through = cfg!(windows);
        let mut pad = if see_through { margin } else { 0 };
        let (x, y) = match anchor {
            Anchor::TopCenter => (
                origin.x + (area.width as i32 - w as i32) / 2,
                origin.y + (18.0 * scale) as i32,
            ),
            Anchor::Toast(pos) => {
                // Keep clear of the taskbar; where it is not known, leave
                // room for one at the bottom.
                let work = monitor
                    .as_ref()
                    .and_then(crate::platform::work_area)
                    .unwrap_or(RectI::new(
                        origin.x,
                        origin.y,
                        area.width as i32,
                        area.height as i32 - (48.0 * scale) as i32,
                    ));
                pos.place(work, w as i32, h as i32, margin)
            }
        };
        let (x, y) = (x - pad, y - pad);
        let (w, h) = (w + 2 * pad as u32, h + 2 * pad as u32);
        let protected = self.cfg.hide_from_capture;
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut attrs = Window::default_attributes()
            .with_title("Krab")
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_active(false)
            .with_content_protected(protected)
            .with_visible(false)
            .with_inner_size(PhysicalSize::new(w, h))
            .with_position(PhysicalPosition::new(x, y));
        #[cfg(windows)]
        {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attrs = attrs
                .with_skip_taskbar(true)
                .with_corner_preference(if see_through {
                    CornerPreference::DoNotRound
                } else {
                    CornerPreference::Round
                });
        }
        let Ok(window) = el.create_window(attrs) else {
            return;
        };
        crate::platform::suppress_caption_paint(&window);
        let window = Rc::new(window);
        // Created hidden: show it cloaked and uncloak it with its first frame
        // in place, so no white bar or empty window flashes up first.
        crate::platform::cloak(&window, true);
        let layer = if see_through {
            window.set_visible(true);
            crate::platform::LayerSurface::new(&window, (x, y), w, h)
        } else {
            None
        };
        let surface = if let Some(mut layer) = layer {
            layer.set_click_through(false);
            HudSurface::Layer(layer)
        } else {
            if pad > 0 {
                // No see-through window: an ordinary one without the shadow,
                // so a recording can always be stopped.
                let size = PhysicalSize::new(w - 2 * pad as u32, h - 2 * pad as u32);
                let _ = window.request_inner_size(size);
                window.set_outer_position(PhysicalPosition::new(x + pad, y + pad));
                pad = 0;
            }
            let Some(context) = self.context(el) else {
                return;
            };
            let Ok(surface) = softbuffer::Surface::new(context, window.clone()) else {
                return;
            };
            window.set_visible(true);
            HudSurface::Plain(surface)
        };
        let mut win = HudWin {
            window,
            surface,
            pad,
            drawn: Instant::now(),
            hud,
            scale,
            expires: ttl.map(|d| Instant::now() + d),
            ttl,
            hovered: false,
        };
        draw_hud(&mut win);
        crate::platform::cloak(&win.window, false);
        win.window.request_redraw();
        self.huds.push(win);
    }

    // ---- delay -------------------------------------------------------------

    fn begin_delay(&mut self, el: &ActiveEventLoop, secs: u32, req: Request) {
        let deadline = Instant::now() + Duration::from_secs(secs as u64);
        self.delay = Some((deadline, req));
        let total = Duration::from_secs(secs as u64);
        let hud = Hud::Countdown { deadline, total };
        self.show_hud(el, hud, Anchor::TopCenter, None);
    }

    // ---- recording ---------------------------------------------------------

    /// Record `rect` on the monitor at `native`, showing `markup` (drawn
    /// before the recording began) from the first frame.
    fn start_recording(
        &mut self,
        el: &ActiveEventLoop,
        index: usize,
        native: RectI,
        rect: RectI,
        markup: Vec<crate::annotate::Annotation>,
    ) {
        let proxy = self.proxy.clone();
        let settings = crate::record::Settings {
            format: crate::record::Format::parse(&self.cfg.record_format),
            fps: self.cfg.record_fps,
            dir: self.cfg.video_dir(),
            cursor: self.cfg.record_cursor,
            clicks: self.cfg.record_clicks,
            audio: crate::audio::Source::parse(&self.cfg.record_audio),
            encoder: self.cfg.record_encoder.clone(),
            markup: None,
        };
        // Before the indicator, so the indicator stays on top of it.
        self.layer = self.open_layer(el, native, Some(rect), markup.clone(), false);
        let fixed = || {
            // No layer here: the markup drawn beforehand still shows.
            let scale = self
                .last_monitor
                .as_ref()
                .map_or(1.0, |m| m.scale_factor() as f32);
            let m = crate::record::LiveMarkup::new(scale);
            m.set(markup);
            std::sync::Arc::new(m)
        };
        let settings = crate::record::Settings {
            markup: Some(match &self.layer {
                Some(l) => l.markup.clone(),
                None => fixed(),
            }),
            ..settings
        };
        let recorder = Recorder::start(index, native, rect, settings, move |result| {
            let _ = proxy.send_event(UserEvent::RecordingDone(result));
        });
        let control = recorder.control.clone();
        self.recorder = Some(recorder);
        self.show_hud(
            el,
            Hud::Recording {
                control,
                saving: false,
                pointer: None,
                drawing: self.layer.as_ref().map(|_| false),
            },
            Anchor::TopCenter,
            None,
        );
    }

    /// The transparent window for markup on the monitor at `native`: over a
    /// recording of `region`, or else on the live screen (`None` where the
    /// platform cannot show one). `quick`: without any toolbar.
    fn open_layer(
        &mut self,
        el: &ActiveEventLoop,
        native: RectI,
        region: Option<RectI>,
        markup: Vec<crate::annotate::Annotation>,
        quick: bool,
    ) -> Option<LayerWin> {
        let (w, h) = (native.w.max(1) as u32, native.h.max(1) as u32);
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut attrs = Window::default_attributes()
            .with_title("Krab")
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_active(false)
            // Recordings paint the markup themselves, without the toolbars.
            // The recorder excludes transparent Krab layers directly, so the
            // window does not need to be hidden from every screen-sharing app.
            .with_content_protected(self.cfg.hide_from_capture)
            .with_visible(false)
            .with_inner_size(PhysicalSize::new(w, h))
            .with_position(PhysicalPosition::new(native.x, native.y));
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_skip_taskbar(true).with_drag_and_drop(false);
        }
        let window = el.create_window(attrs).ok()?;
        crate::platform::suppress_caption_paint(&window);
        crate::platform::cloak(&window, true);
        window.set_visible(true);
        let Some(surface) = crate::platform::LayerSurface::new(&window, (native.x, native.y), w, h)
        else {
            window.set_visible(false);
            return None;
        };
        let scale = self
            .last_monitor
            .as_ref()
            .map_or(1.0, |m| m.scale_factor() as f32);
        let color = self.cfg.annotation_color();
        let mut overlay = match region {
            Some(region) => Overlay::live(w, h, scale, region, color),
            None if quick => Overlay::quick_sketch(w, h, scale, color),
            None => Overlay::sketch(w, h, scale, color),
        };
        overlay.set_markup(markup.clone());
        let live = crate::record::LiveMarkup::new(scale);
        live.set(markup);
        let mut layer = LayerWin {
            window: Rc::new(window),
            surface,
            overlay,
            native,
            markup: std::sync::Arc::new(live),
            cursor: CursorKind::Default,
            presented: false,
            return_focus: 0,
            snipped: false,
        };
        draw_layer(&mut layer);
        crate::platform::cloak(&layer.window, false);
        Some(layer)
    }

    /// Start or stop drawing over the recording.
    fn set_drawing(&mut self, on: bool) {
        let Some(layer) = self.layer.as_mut() else {
            return;
        };
        if !set_layer_drawing(layer, on) {
            return;
        }
        for win in &mut self.huds {
            if let Hud::Recording {
                drawing: Some(d), ..
            } = &mut win.hud
            {
                *d = on;
                // Keep the indicator clickable above the layer.
                crate::platform::bring_to_top(&win.window);
                win.window.request_redraw();
            }
        }
    }

    fn close_layer(&mut self) {
        if let Some(layer) = self.layer.take() {
            drop_layer(layer);
        }
    }

    // ---- drawing on the live screen ----------------------------------------

    /// The "draw on the screen" shortcut: start drawing on the monitor under
    /// the pointer, or stop and leave the drawing there.
    fn toggle_sketch(&mut self, el: &ActiveEventLoop) {
        if self.covers_screen()
            || self.capturing
            || self.settle.is_some()
            || self.scrolling.is_some()
            || self.quick.is_some()
            || self.rest_sketches(false)
        {
            return;
        }
        // Only one of the two takes the mouse.
        self.set_drawing(false);
        let Some(native) = self.pointer_monitor(el) else {
            return;
        };
        if !self.sketches.iter().any(|l| l.native == native) {
            let Some(layer) = self.open_layer(el, native, None, Vec::new(), false) else {
                self.toast(
                    el,
                    "Could not draw on the screen".into(),
                    String::new(),
                    None,
                    None,
                );
                return;
            };
            self.sketches.push(layer);
        }
        if let Some(layer) = self.sketches.iter_mut().find(|l| l.native == native) {
            layer.snipped = false;
            set_layer_drawing(layer, true);
        }
        self.raise_recording_hud();
    }

    /// A running recording can still be stopped while drawing.
    fn raise_recording_hud(&self) {
        for win in &self.huds {
            if matches!(win.hud, Hud::Recording { .. }) {
                crate::platform::bring_to_top(&win.window);
            }
        }
    }

    /// The monitor under the pointer, which becomes the last one used.
    fn pointer_monitor(&mut self, el: &ActiveEventLoop) -> Option<RectI> {
        let pointer = crate::platform::cursor_pos();
        let area = |m: &MonitorHandle| {
            let (p, s) = (m.position(), m.size());
            RectI::new(p.x, p.y, s.width as i32, s.height as i32)
        };
        let monitor = el
            .available_monitors()
            .find(|m| {
                let a = area(m);
                pointer
                    .is_some_and(|(x, y)| x >= a.x && x < a.right() && y >= a.y && y < a.bottom())
            })
            .or_else(|| el.primary_monitor())
            .or_else(|| el.available_monitors().next())?;
        let native = area(&monitor);
        self.last_monitor = Some(monitor);
        Some(native)
    }

    /// The "quick draw" shortcut went down: draw until it is let go.
    fn open_quick(&mut self, el: &ActiveEventLoop) {
        let drawing = |l: &LayerWin| l.overlay.is_drawing();
        if self.covers_screen()
            || self.capturing
            || self.settle.is_some()
            || self.scrolling.is_some()
            || self.quick.is_some()
            || self.sketches.iter().chain(&self.layer).any(drawing)
        {
            return;
        }
        let Some(native) = self.pointer_monitor(el) else {
            return;
        };
        let Some(mut layer) = self.open_layer(el, native, None, Vec::new(), true) else {
            return;
        };
        set_layer_drawing(&mut layer, true);
        self.quick = Some(layer);
        self.raise_recording_hud();
    }

    /// It was let go: the drawing disappears.
    fn close_quick(&mut self) {
        if let Some(layer) = self.quick.take() {
            drop_layer(layer);
            // Its window does not hear about the keys any more.
            self.mods = Mods::default();
            self.record_quick();
        }
    }

    /// Show the quick drawing in a running recording of the same monitor.
    fn record_quick(&self) {
        if let Some(layer) = &self.layer {
            let mut all = layer.overlay.markup();
            if let Some(quick) = self.quick.as_ref().filter(|q| q.native == layer.native) {
                all.extend(quick.overlay.markup());
            }
            layer.markup.set(all);
        }
    }

    /// The drawings a finished snip took with it leave the screen.
    fn drop_snipped_sketches(&mut self) {
        for i in (0..self.sketches.len()).rev() {
            if self.sketches[i].snipped {
                drop_layer(self.sketches.remove(i));
            }
        }
    }

    /// Go on with the drawing a snip interrupted.
    fn resume_sketches(&mut self) {
        for layer in &mut self.sketches {
            if std::mem::take(&mut layer.snipped) {
                set_layer_drawing(layer, true);
            }
        }
    }

    /// Take a picture of the screen under a drawing, with the drawing on it
    /// but without its toolbar; `SketchShot` follows.
    fn shoot_sketch(&mut self, index: usize, kind: Finish) {
        if self.capturing {
            return;
        }
        let Some(layer) = self.sketches.get(index) else {
            return;
        };
        self.capturing = true;
        crate::platform::cloak(&layer.window, true);
        let (native, markup) = (layer.native, layer.markup.clone());
        // A message about the last one does not belong in the picture.
        self.huds.retain(|h| !matches!(h.hud, Hud::Toast { .. }));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            // Give the screen a moment to show it without the drawing.
            std::thread::sleep(Duration::from_millis(80));
            let result = capture::capture_all(false).and_then(|cap| {
                let shot = cap.shots.into_iter().find(|s| s.native == native);
                let mut shot = shot.ok_or("The screen is gone")?;
                markup.draw(&mut shot.px, shot.w, shot.h, (0, 0));
                Ok(Image {
                    w: shot.w,
                    h: shot.h,
                    rgba: crate::gfx::argb_to_rgba(&shot.px),
                })
            });
            let _ = proxy.send_event(UserEvent::SketchShot(result, kind));
        });
    }

    /// Stop drawing on the live screen but leave the drawings there, for a
    /// snip of them if `snip`. Returns whether the user was drawing.
    fn rest_sketches(&mut self, snip: bool) -> bool {
        let mut was_drawing = false;
        for layer in &mut self.sketches {
            if set_layer_drawing(layer, false) {
                was_drawing = true;
                layer.snipped = snip;
            }
        }
        // Nothing drawn: nothing to keep.
        for i in (0..self.sketches.len()).rev() {
            if self.sketches[i].overlay.annotation_count() == 0 {
                drop_layer(self.sketches.remove(i));
            }
        }
        was_drawing
    }

    /// Take every drawing off the live screen.
    fn close_sketches(&mut self) {
        self.sketches.drain(..).for_each(drop_layer);
    }

    /// The "remove drawings" shortcut: everything drawn over the screen goes,
    /// also what was put aside and no longer takes keys, and the markup over
    /// a running recording.
    fn clear_drawings(&mut self) {
        self.close_sketches();
        if let Some(layer) = self.layer.as_mut() {
            layer.overlay.activate(overlay::Btn::Clear);
            layer.markup.set(layer.overlay.markup());
            draw_layer(layer);
        }
    }

    /// Hide the drawings for a moment, or show them again.
    fn cloak_sketches(&self, on: bool) {
        for layer in &self.sketches {
            crate::platform::cloak(&layer.window, on);
        }
    }

    /// An event for one of the windows that are drawn on.
    fn layer_event(&mut self, id: LayerId, event: WindowEvent) {
        let layer = match id {
            LayerId::Recording => self.layer.as_mut(),
            LayerId::Sketch(i) => self.sketches.get_mut(i),
            LayerId::Quick => self.quick.as_mut(),
        };
        let Some(layer) = layer else {
            return;
        };
        if matches!(event, WindowEvent::RedrawRequested) {
            draw_layer(layer);
            return;
        }
        if let WindowEvent::ModifiersChanged(m) = &event {
            let st = m.state();
            self.mods = Mods {
                shift: st.shift_key(),
                ctrl: st.control_key() || st.super_key(),
                alt: st.alt_key(),
            };
            layer.overlay.set_mods(self.mods);
            return;
        }
        // Only showing the markup: input is not for us.
        if !layer.overlay.is_drawing() {
            return;
        }
        let ov = &mut layer.overlay;
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                ov.pointer_moved(position.x as f32, position.y as f32);
            }
            WindowEvent::CursorLeft { .. } => ov.pointer_left(),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    _ => return,
                };
                if let (Some((sx, sy)), Ok(origin)) = (
                    crate::platform::message_cursor_pos(),
                    layer.window.inner_position(),
                ) {
                    ov.pointer_moved((sx - origin.x) as f32, (sy - origin.y) as f32);
                }
                ov.pointer_button(button, state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                ov.scroll(dy);
            }
            // Keys still held from the shortcut are not tool keys.
            WindowEvent::KeyboardInput {
                is_synthetic: true, ..
            } => return,
            // Nor are the keys that are held to draw.
            WindowEvent::KeyboardInput { event, .. } if event.repeat && id == LayerId::Quick => {
                return
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let key = overlay_key(&event.logical_key);
                let control_key = matches!(
                    key,
                    Some(overlay::Key::Escape | overlay::Key::Enter | overlay::Key::Backspace)
                );
                if ov.is_typing() && !self.mods.ctrl && !control_key {
                    if let Some(text) = &event.text {
                        ov.text_input(text);
                    }
                } else if let Some(key) = key {
                    ov.key(key);
                }
            }
            _ => return,
        }
        layer.markup.set(ov.markup());
        let kind = ov.cursor_kind();
        if kind != layer.cursor {
            layer.cursor = kind;
            layer.window.set_cursor(cursor_icon(kind));
        }
        if ov.take_dirty() {
            draw_layer(layer);
        }
        let outcome = layer.overlay.take_outcome();
        match (id, outcome) {
            (LayerId::Recording, Some(Outcome::Cancel)) => self.set_drawing(false),
            (LayerId::Sketch(_), Some(Outcome::Cancel)) => self.close_sketches(),
            (LayerId::Quick, Some(Outcome::Cancel)) => self.close_quick(),
            (LayerId::Quick, _) => self.record_quick(),
            (LayerId::Sketch(_), Some(Outcome::Finish(kind, img))) => {
                self.pending = Some((kind, img));
            }
            (LayerId::Sketch(i), Some(Outcome::WithScreen(kind))) => self.shoot_sketch(i, kind),
            _ => {}
        }
    }

    fn start_scrolling(&mut self, el: &ActiveEventLoop, index: usize, native: RectI, rect: RectI) {
        use std::sync::atomic::{AtomicBool, AtomicU32};
        use std::sync::Arc;
        // A drawing does not scroll along: it would spoil the stitching.
        self.cloak_sketches(true);
        let stop = Arc::new(AtomicBool::new(false));
        let height = Arc::new(AtomicU32::new(0));
        let (s, h, proxy) = (stop.clone(), height.clone(), self.proxy.clone());
        std::thread::spawn(move || {
            let result = crate::scroll::capture(index, native, rect, &s, &h);
            let _ = proxy.send_event(UserEvent::Scrolled(result));
        });
        self.scrolling = Some(stop);
        let auto = crate::platform::scroll_wheel_at((0, 0), 0);
        self.show_hud(el, Hud::Scrolling { height, auto }, Anchor::TopCenter, None);
    }

    // ---- pinned snips ------------------------------------------------------

    fn open_pin(&mut self, el: &ActiveEventLoop, img: Image, at: Option<PhysicalPosition<i32>>) {
        let mut pin = crate::pin::Pin::new(img);
        let monitor = live_monitor(self.last_monitor.clone())
            .or_else(|| el.primary_monitor())
            .or_else(|| el.available_monitors().next());
        let scale = monitor.as_ref().map_or(1.0, |m| m.scale_factor() as f32);
        if let Some(m) = &monitor {
            // Larger than the screen: start zoomed out.
            let (w, h) = pin.size();
            let fit = (m.size().width as f32 * 0.9 / w as f32)
                .min(m.size().height as f32 * 0.9 / h as f32);
            if fit < 1.0 {
                pin.zoom = fit.max(crate::pin::MIN_ZOOM);
            }
        }
        let (w, h) = pin.size();
        let pos = at.unwrap_or_else(|| match &monitor {
            Some(m) => PhysicalPosition::new(
                m.position().x + (m.size().width as i32 - w as i32) / 2,
                m.position().y + (m.size().height as i32 - h as i32) / 2,
            ),
            None => PhysicalPosition::new(100, 100),
        });
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut attrs = Window::default_attributes()
            .with_title("Krab - pinned snip")
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_content_protected(self.cfg.hide_from_capture)
            .with_visible(false)
            .with_inner_size(PhysicalSize::new(w, h))
            .with_position(pos);
        #[cfg(windows)]
        {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attrs = attrs
                .with_skip_taskbar(true)
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round)
                .with_drag_and_drop(false);
        }
        let Ok(window) = el.create_window(attrs) else {
            return;
        };
        crate::platform::suppress_caption_paint(&window);
        let window = Rc::new(window);
        let Some(context) = self.context(el) else {
            return;
        };
        let Ok(surface) = softbuffer::Surface::new(context, window.clone()) else {
            return;
        };
        let mut win = PinWin {
            window,
            surface,
            pin,
            scale,
            last_click: None,
        };
        crate::platform::cloak(&win.window, true);
        win.window.set_visible(true);
        draw_pin(&mut win);
        crate::platform::cloak(&win.window, false);
        win.window.focus_window();
        win.window.request_redraw();
        self.pins.push(win);
    }

    fn pin_event(&mut self, el: &ActiveEventLoop, idx: usize, event: WindowEvent) {
        let win = &mut self.pins[idx];
        let width = win.window.inner_size().width as f32;
        match event {
            WindowEvent::RedrawRequested => draw_pin(win),
            WindowEvent::CloseRequested => {
                self.pins.remove(idx);
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                win.window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let before = (
                    win.pin.pointer.is_some(),
                    win.pin.over_close(width, win.scale),
                );
                win.pin.pointer = Some(crate::geom::Pt::new(position.x as f32, position.y as f32));
                if before != (true, win.pin.over_close(width, win.scale)) {
                    win.window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                win.pin.pointer = None;
                win.window.request_redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let now = Instant::now();
                let double = win
                    .last_click
                    .is_some_and(|t| now.duration_since(t) < Duration::from_millis(400));
                if win.pin.over_close(width, win.scale) || double {
                    self.pins.remove(idx);
                    return;
                }
                win.last_click = Some(now);
                let _ = win.window.drag_window();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                if win.pin.zoom_by(steps) {
                    let (w, h) = win.pin.size();
                    let _ = win.window.request_inner_size(PhysicalSize::new(w, h));
                    win.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let st = m.state();
                self.mods.ctrl = st.control_key() || st.super_key();
                self.mods.shift = st.shift_key();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let ctrl = self.mods.ctrl;
                match &event.logical_key {
                    WinitKey::Named(NamedKey::Escape) => {
                        self.pins.remove(idx);
                    }
                    WinitKey::Character(c) if ctrl && c.eq_ignore_ascii_case("c") => {
                        let img = win.pin.img.clone();
                        let ok = output::copy_image(&img).is_ok();
                        let title = if ok {
                            "Copied to clipboard"
                        } else {
                            "Could not copy to the clipboard"
                        };
                        self.toast(el, title.into(), String::new(), Some(&img), None);
                    }
                    WinitKey::Character(c) if ctrl && c.eq_ignore_ascii_case("s") => {
                        self.pending = Some((Finish::SaveAs, win.pin.img.clone()));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn stop_recording(&mut self) {
        if let Some(rec) = &self.recorder {
            rec.stop();
        }
        self.close_layer();
        for win in &mut self.huds {
            if let Hud::Recording { saving, .. } = &mut win.hud {
                *saving = true;
                win.window.request_redraw();
            }
        }
    }

    // ---- window events -----------------------------------------------------

    fn overlay_event(&mut self, el: &ActiveEventLoop, idx: usize, event: WindowEvent) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        // Keys go to whichever monitor holds the selection, even if another
        // overlay window has keyboard focus.
        let key_target = session
            .wins
            .iter()
            .position(|w| w.overlay.has_selection())
            .or_else(|| {
                session
                    .wins
                    .iter()
                    .position(|w| w.overlay.app_preview().is_some())
            })
            .unwrap_or(idx);
        let mut target = idx;
        match event {
            WindowEvent::RedrawRequested => {
                draw_overlay(&mut session.wins[idx]);
                return;
            }
            WindowEvent::CloseRequested => {
                target = key_target;
                session.wins[target].overlay.request_close();
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
                if session.wins[idx].floating =>
            {
                let win = &mut session.wins[idx];
                win.overlay.set_scale(win.window.scale_factor() as f32);
                // The system can end full screen as well.
                let full = win.window.fullscreen().is_some();
                win.overlay.set_fullscreen(full);
                win.window.request_redraw();
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                session.wins[idx].window.request_redraw();
                return;
            }
            WindowEvent::CursorMoved { position, .. } => {
                session.wins[idx]
                    .overlay
                    .pointer_moved(position.x as f32, position.y as f32);
            }
            WindowEvent::CursorLeft { .. } => session.wins[idx].overlay.pointer_left(),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    MouseButton::Middle => Button::Middle,
                    _ => return,
                };
                self.alt_tap = false;
                let win = &mut session.wins[idx];
                // Use the position that belongs to this click (see
                // `message_cursor_pos`), not the last move event seen.
                if let (Some((sx, sy)), Ok(origin)) = (
                    crate::platform::message_cursor_pos(),
                    win.window.inner_position(),
                ) {
                    win.overlay
                        .pointer_moved((sx - origin.x) as f32, (sy - origin.y) as f32);
                }
                if win.floating && button == Button::Left {
                    use crate::titlebar::Control;
                    use overlay::WindowHit;
                    let hit = win.overlay.window_hit();
                    if state == ElementState::Pressed {
                        win.pressed = None;
                        match hit {
                            Some(WindowHit::Control(_)) => win.pressed = hit,
                            Some(WindowHit::Resize(edge)) => {
                                let _ = win.window.drag_resize_window(edge);
                            }
                            Some(WindowHit::Drag) if !win.overlay.is_fullscreen() => {
                                let _ = win.window.drag_window();
                            }
                            _ => {}
                        }
                        if hit.is_some() {
                            return;
                        }
                    } else if let Some(pressed) = win.pressed.take() {
                        // Like any button: it counts where it is let go.
                        if hit == Some(pressed) {
                            match pressed {
                                WindowHit::Control(Control::Minimize) => {
                                    win.window.set_minimized(true)
                                }
                                WindowHit::Control(Control::Fullscreen) => {
                                    let on = !win.overlay.is_fullscreen();
                                    self.set_edit_fullscreen(idx, on);
                                }
                                WindowHit::Control(Control::Close) => {
                                    win.overlay.request_close();
                                    self.after_input(el, idx);
                                }
                                _ => {}
                            }
                        }
                        return;
                    }
                }
                win.overlay
                    .pointer_button(button, state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // In notches of a mouse wheel (touchpads report pixels).
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                session.wins[idx].overlay.scroll(dy);
            }
            WindowEvent::ModifiersChanged(m) => {
                let st = m.state();
                self.mods = Mods {
                    shift: st.shift_key(),
                    ctrl: st.control_key() || st.super_key(),
                    alt: st.alt_key(),
                };
                for win in &mut session.wins {
                    win.overlay.set_mods(self.mods);
                }
                return;
            }
            WindowEvent::Focused(false) => {
                self.alt_tap = false;
                return;
            }
            // Tapping Alt on its own shows or hides the pixel magnifier.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } if event.logical_key == WinitKey::Named(NamedKey::Alt) => {
                if event.state == ElementState::Pressed {
                    if !event.repeat {
                        self.alt_tap = !self.mods.ctrl && !self.mods.shift;
                    }
                    return;
                }
                // Releases made up when the window loses focus (Alt+Tab) don't count.
                if !std::mem::take(&mut self.alt_tap) || is_synthetic {
                    return;
                }
                self.cfg.loupe = !self.cfg.loupe;
                for win in &mut session.wins {
                    win.overlay.set_loupe(self.cfg.loupe);
                }
                if let Some(sw) = &mut self.settings {
                    sw.ui.cfg.loupe = self.cfg.loupe;
                    sw.window.request_redraw();
                }
                if let Err(e) = self.cfg.save() {
                    eprintln!("krab: could not save the settings: {e}");
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.alt_tap = false;
                target = key_target;
                let ov = &mut session.wins[target].overlay;
                let key = overlay_key(&event.logical_key);
                let control_key = matches!(
                    key,
                    Some(overlay::Key::Escape | overlay::Key::Enter | overlay::Key::Backspace)
                );
                if ov.is_typing() && !self.mods.ctrl && !control_key {
                    if let Some(text) = &event.text {
                        ov.text_input(text);
                    }
                } else if let Some(key) = key {
                    ov.key(key);
                }
            }
            _ => return,
        }
        self.after_input(el, target);
    }

    fn hud_event(&mut self, idx: usize, event: WindowEvent) {
        let win = &mut self.huds[idx];
        match event {
            WindowEvent::RedrawRequested => draw_hud(win),
            WindowEvent::CursorEntered { .. } | WindowEvent::CursorMoved { .. } => {
                let mut inside = win.pad == 0;
                if let WindowEvent::CursorMoved { position, .. } = &event {
                    let size = win.window.inner_size();
                    let pad = win.pad as f32;
                    let p = crate::geom::Pt::new(position.x as f32 - pad, position.y as f32 - pad);
                    // The shadow around it is not part of it.
                    inside |= p.x >= 0.0
                        && p.y >= 0.0
                        && p.x < size.width as f32 - 2.0 * pad
                        && p.y < size.height as f32 - 2.0 * pad;
                    win.hud.set_pointer(inside.then_some(p));
                    win.window.request_redraw();
                } else if !inside {
                    // Only the first move tells where the pointer is.
                    return;
                }
                if win.hovered != inside {
                    win.hovered = inside;
                    win.window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                win.hovered = false;
                win.hud.set_pointer(None);
                win.window.request_redraw();
            }
            // A click on the shadow is not meant for the HUD.
            WindowEvent::MouseInput { .. } if win.pad > 0 && !win.hovered => {}
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => match &win.hud {
                Hud::Toast {
                    action, pointer, ..
                } => {
                    use crate::hud::HudHit;
                    let Some(p) = pointer else { return };
                    let size = win.window.inner_size();
                    let pad = 2.0 * win.pad as f32;
                    let (w, h) = (size.width as f32 - pad, size.height as f32 - pad);
                    let hit = win.hud.hit(*p, w, h, win.scale);
                    let mut edit = None;
                    if let Some(path) = action {
                        match hit {
                            HudHit::Close => {}
                            HudHit::Edit => edit = Some(path.clone()),
                            HudHit::Folder => crate::platform::reveal(path),
                            _ => output::open_path(path),
                        }
                    }
                    self.huds.remove(idx);
                    if let Some(path) = edit {
                        self.load_edit(path, None);
                    }
                }
                Hud::Countdown { .. } => {
                    self.delay = None;
                    self.huds.remove(idx);
                }
                Hud::Scrolling { .. } => {
                    if let Some(stop) = &self.scrolling {
                        stop.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                Hud::Recording {
                    saving,
                    pointer,
                    control,
                    ..
                } => {
                    let size = win.window.inner_size();
                    let pad = 2.0 * win.pad as f32;
                    let (w, h) = (size.width as f32 - pad, size.height as f32 - pad);
                    let hit = pointer.map(|p| win.hud.hit(p, w, h, win.scale));
                    if *saving {
                    } else if hit == Some(crate::hud::HudHit::Draw) {
                        let on = self.layer.as_ref().is_some_and(|l| !l.overlay.is_drawing());
                        self.set_drawing(on);
                    } else if hit == Some(crate::hud::HudHit::Pause) {
                        control.toggle_pause();
                        win.window.request_redraw();
                    } else {
                        self.stop_recording();
                    }
                }
            },
            _ => {}
        }
    }

    // ---- timers ------------------------------------------------------------

    fn tick(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        if self.session_deadline.is_some_and(|t| now >= t) {
            self.session_deadline = None;
            self.close_session();
        }
        if self.delay.as_ref().is_some_and(|(t, _)| now >= *t) {
            if let Some((_, req)) = self.delay.take() {
                self.huds
                    .retain(|h| !matches!(h.hud, Hud::Countdown { .. }));
                self.settle = Some((now + Duration::from_millis(160), req));
            }
        }
        if self.settle.as_ref().is_some_and(|(t, _)| now >= *t) {
            if let Some((_, req)) = self.settle.take() {
                self.request(el, req);
            }
        }
        // Expire any timed snips / clips whose lifetime has elapsed.
        let mut i = 0;
        let mut history_dirty = false;
        while i < self.expiring.len() {
            if now >= self.expiring[i].deadline {
                let item = self.expiring.swap_remove(i);
                let res = item.expire();
                history_dirty |= res.file_deleted;
                if let Some(detail) = crate::lifetime::expired_detail(res) {
                    self.toast(el, "Timed snip expired".into(), detail, None, None);
                }
            } else {
                i += 1;
            }
        }
        if history_dirty {
            if let Some(t) = &self.tray {
                t.set_history(&crate::history::list());
            }
            self.refresh_captures();
        }
        for win in &mut self.huds {
            if let (Some(ttl), Some(expires)) = (win.ttl, win.expires.as_mut()) {
                // The pointer on it holds it; the time starts again after.
                if win.hovered {
                    *expires = now + ttl;
                }
                if let Hud::Toast { left, .. } = &mut win.hud {
                    *left = expires.saturating_duration_since(now).as_secs_f32()
                        / ttl.as_secs_f32().max(0.001);
                }
            }
        }
        self.huds.retain(|h| h.expires.is_none_or(|t| now < t));
        for win in &mut self.huds {
            match &win.surface {
                // Layered windows are painted directly, at most 60 times a
                // second however fast the pointer moves.
                HudSurface::Layer(_) => {
                    if now.saturating_duration_since(win.drawn) >= Duration::from_millis(16) {
                        draw_hud(win);
                    }
                }
                HudSurface::Plain(_) => {
                    if win.hud.frame_interval().is_some() {
                        win.window.request_redraw();
                    }
                }
            }
        }
        if let Some(session) = self.session.as_mut() {
            for win in &mut session.wins {
                win.overlay.tick();
                if win.overlay.take_dirty() {
                    win.window.request_redraw();
                }
            }
        }
        let layers = self.layer.iter_mut().chain(&mut self.sketches);
        for layer in layers.chain(&mut self.quick) {
            layer.overlay.tick();
            if layer.overlay.take_dirty() {
                draw_layer(layer);
            }
        }
    }

    fn next_wakeup(&self) -> Option<Instant> {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        let mut consider = |t: Instant| next = Some(next.map_or(t, |n| n.min(t)));
        if let Some(t) = self.session_deadline {
            consider(t);
        }
        if let Some((t, _)) = &self.delay {
            consider(*t);
        }
        if let Some((t, _)) = &self.settle {
            consider(*t);
        }
        for item in &self.expiring {
            consider(item.deadline);
        }
        if output::clipboard_busy() {
            // Poll until the background copy is done, then exit if idle.
            consider(now + Duration::from_millis(40));
        }
        for win in &self.huds {
            if let Some(t) = win.expires {
                consider(if win.hovered {
                    now + Duration::from_millis(400)
                } else {
                    t
                });
            }
            if let Some(every) = win.hud.frame_interval() {
                consider(now + every);
            }
        }
        if let Some(session) = &self.session {
            for win in &session.wins {
                if let Some(t) = win.overlay.next_wakeup() {
                    consider(t);
                }
            }
        }
        for layer in self.layer.iter().chain(&self.sketches).chain(&self.quick) {
            if let Some(t) = layer.overlay.next_wakeup() {
                consider(t);
            }
        }
        next
    }

    /// Quit Krab, unless the edit window has changes: then it asks first.
    fn quit(&mut self, el: &ActiveEventLoop) {
        let wins = self.session.iter_mut().flat_map(|s| &mut s.wins);
        let Some(win) = wins.into_iter().find(|w| w.overlay.has_changes()) else {
            if self.parked.is_some() {
                // Under the overlay of a new snip there is an edit window.
                self.close_session();
                return self.quit(el);
            }
            return el.exit();
        };
        win.overlay.request_close();
        self.quitting = true;
        win.window.set_minimized(false);
        win.window.focus_window();
        win.window.request_redraw();
    }

    fn menu(&mut self, el: &ActiveEventLoop, id: &str) {
        let settle = |app: &mut App, req: Request| {
            // Give the tray menu time to fade out before the screen is frozen.
            app.settle = Some((Instant::now() + Duration::from_millis(220), req));
        };
        match id {
            "snip" => settle(self, Request::default()),
            "rect" | "window" | "full" | "freeform" => settle(
                self,
                Request {
                    mode: Mode::parse(id),
                    ..Request::default()
                },
            ),
            "delay" => self.request(
                el,
                Request {
                    delay: self.cfg.delay_seconds,
                    ..Request::default()
                },
            ),
            "timed" => settle(
                self,
                Request {
                    lifetime: Some(self.cfg.lifetime_seconds),
                    ..Request::default()
                },
            ),
            "record" => settle(
                self,
                Request {
                    kind: Kind::Record,
                    ..Request::default()
                },
            ),
            "text" => settle(
                self,
                Request {
                    text: true,
                    ..Request::default()
                },
            ),
            "scroll" => settle(
                self,
                Request {
                    scroll: true,
                    ..Request::default()
                },
            ),
            "draw" => self.toggle_sketch(el),
            "clear-drawings" => self.clear_drawings(),
            "folder" => {
                let dir = self.cfg.save_dir();
                let _ = std::fs::create_dir_all(&dir);
                output::open_path(&dir);
            }
            "history-clear" => {
                crate::history::clear();
                if let Some(t) = &self.tray {
                    t.set_history(&[]);
                }
                // Full captures of the pictures just deleted go as well.
                let limit = self.full_limit();
                std::thread::spawn(move || crate::full::clean(&crate::full::root(), limit));
                self.refresh_captures();
            }
            id if id.starts_with("history:") => {
                let n: usize = id["history:".len()..].parse().unwrap_or(usize::MAX);
                if let Some(entry) = crate::history::list().get(n) {
                    match crate::history::load(&entry.path) {
                        Ok(img) => {
                            let ok = output::copy_image(&img).is_ok();
                            let title = if ok {
                                "Copied to clipboard"
                            } else {
                                "Could not copy to the clipboard"
                            };
                            self.toast(
                                el,
                                title.into(),
                                format!("{} - click to open", entry.label()),
                                Some(&img),
                                Some(entry.path.clone()),
                            );
                        }
                        Err(e) => self.toast(el, "Could not open the snip".into(), e, None, None),
                    }
                }
            }
            "settings" | "config" => self.open_settings(el),
            "captures" => {
                self.open_settings(el);
                if let Some(sw) = &mut self.settings {
                    sw.ui.show(settings::CAPTURES);
                    sw.window.request_redraw();
                }
            }
            "update" => self.check_for_updates(),
            "quit" => self.quit(el),
            _ => {}
        }
    }

    /// Look for a new version shortly after start and then once a day.
    fn start_update_checks(&self) {
        let enabled = self.cfg.auto_update && update::enabled_here();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            update::cleanup();
            crate::install::refresh();
            if !enabled {
                return;
            }
            // Stay out of the way while the desktop is still starting up.
            std::thread::sleep(Duration::from_secs(20));
            loop {
                if update::due() {
                    update::mark_checked();
                    let result = update::check_and_install();
                    let installed = matches!(result, Ok(update::Outcome::Updated { .. }));
                    let _ = proxy.send_event(UserEvent::Update(result, false));
                    if installed {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_secs(60 * 60));
            }
        });
    }

    fn check_for_updates(&mut self) {
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            update::mark_checked();
            let _ = proxy.send_event(UserEvent::Update(update::check_and_install(), true));
        });
    }

    fn start_daemon(&mut self, el: &ActiveEventLoop) {
        let proxy = self.proxy.clone();
        if let Err(e) = crate::ipc::listen(move |msg| {
            let _ = proxy.send_event(UserEvent::Message(msg));
        }) {
            // Another instance owns the background role; finish what this one
            // was started for and leave.
            eprintln!("krab: could not listen for requests: {e}");
            self.launch.daemon = false;
            return;
        }
        self.start_update_checks();

        let mut hotkeys = Hotkeys::new();
        self.hotkey_status = hotkeys.apply(&self.cfg);
        self.hotkeys = Some(hotkeys);
        let p = self.proxy.clone();
        global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(
            move |e: global_hotkey::GlobalHotKeyEvent| {
                let _ = p.send_event(match e.state() {
                    global_hotkey::HotKeyState::Pressed => UserEvent::Hotkey(e.id()),
                    global_hotkey::HotKeyState::Released => UserEvent::HotkeyReleased(e.id()),
                });
            },
        ));

        let snip_key = self.active_snip_hotkey();
        match tray::Tray::create(
            snip_key.as_deref(),
            self.cfg.delay_seconds,
            self.cfg.lifetime_seconds,
            self.proxy.clone(),
        ) {
            Ok(t) => {
                if self.cfg.history {
                    t.set_history(&crate::history::list());
                }
                self.tray = Some(t);
            }
            Err(e) => eprintln!("krab: tray unavailable: {e}"),
        }

        if self.launch.installed {
            // A tray app is expected to be there after logging in.
            let _ = crate::platform::autostart::set(true);
            let place = if cfg!(windows) {
                "Find it in the Start menu and the tray"
            } else if cfg!(target_os = "macos") {
                "Find it in Applications and the menu bar"
            } else {
                "Find it in your app menu and the tray"
            };
            self.toast(el, "Krab is installed".into(), place.into(), None, None);
            self.launch.open_settings = true;
        } else if self.launch.updated {
            self.toast(
                el,
                format!("Krab was updated to {}", env!("CARGO_PKG_VERSION")),
                "The new version is running".into(),
                None,
                None,
            );
        } else if !self.launch.quiet {
            let detail = match snip_key {
                Some(h) => format!("Press {} to take a snip", hotkey::display(&h)),
                None if self.tray.is_some() => "Click the tray icon to take a snip".into(),
                None => "Run krab to take a snip".into(),
            };
            self.toast(el, "Krab is running".into(), detail, None, None);
        }
        if self.launch.open_settings {
            self.open_settings(el);
        }
    }

    /// The first working "new snip" shortcut, as written in the config.
    fn active_snip_hotkey(&self) -> Option<String> {
        [Slot::Snip, Slot::SnipAlt]
            .into_iter()
            .zip(&self.hotkey_status)
            .find(|(_, st)| **st == hotkey::Status::Active)
            .map(|(slot, _)| slot.get(&self.cfg).to_string())
    }

    fn reapply_hotkeys(&mut self) {
        if let Some(h) = &mut self.hotkeys {
            self.hotkey_status = h.apply(&self.cfg);
        } else {
            // A one-shot instance registers nothing; still report typos.
            let mut h = Hotkeys::new();
            self.hotkey_status = h.apply(&self.cfg);
            h.suspend();
        }
        let snip_key = self.active_snip_hotkey();
        if let Some(t) = &self.tray {
            t.set_hotkey(snip_key.as_deref());
        }
        if let Some(sw) = &mut self.settings {
            sw.ui.status = self.hotkey_status.clone();
            sw.ui.invalidate();
        }
    }

    /// Update screen-capture exclusion on every existing Krab window.
    fn apply_capture_protection(&self) {
        let hide = self.cfg.hide_from_capture;
        for win in self
            .session
            .iter()
            .chain(&self.parked)
            .flat_map(|s| &s.wins)
        {
            win.window.set_content_protected(hide);
        }
        for pooled in &self.pool {
            pooled.window.set_content_protected(hide);
        }
        for win in &self.huds {
            win.window.set_content_protected(hide);
        }
        if let Some(layer) = &self.layer {
            layer.window.set_content_protected(hide);
        }
        for sketch in self.sketches.iter().chain(&self.quick) {
            sketch.window.set_content_protected(hide);
        }
        for pin in &self.pins {
            pin.window.set_content_protected(hide);
        }
        if let Some(sw) = &self.settings {
            sw.window.set_content_protected(hide);
        }
    }

    /// Show the icon picked in the settings everywhere, if it is a new one.
    fn apply_icon(&self) {
        if !crate::brand::set_current(self.cfg.mark()) {
            return;
        }
        if let Some(t) = &self.tray {
            t.set_icon();
        }
        let editors = self.session.iter().chain(&self.parked);
        let editors = editors.filter(|s| s.is_window()).flat_map(|s| &s.wins);
        let windows = editors.map(|w| &w.window);
        for window in windows.chain(self.settings.as_ref().map(|sw| &sw.window)) {
            window.set_window_icon(window_icon());
            #[cfg(windows)]
            {
                use winit::platform::windows::WindowExtWindows;
                window.set_taskbar_icon(window_icon());
            }
        }
        // The Start menu entry; drawing all the sizes takes a moment.
        std::thread::spawn(crate::install::refresh_icon);
    }

    // ---- settings window ---------------------------------------------------

    fn open_settings(&mut self, el: &ActiveEventLoop) {
        if let Some(sw) = &self.settings {
            sw.window.set_minimized(false);
            sw.window.focus_window();
            return;
        }
        let (w, mut h) = settings::SIZE;
        let min = settings::MIN_SIZE;
        // Lower on a small screen; the pages scroll then.
        if let Some(m) = el.primary_monitor() {
            let room = m.size().height as f32 / m.scale_factor() as f32 - 80.0;
            h = h.min(room).max(min.1);
        }
        let attrs = own_window_attributes(min, self.cfg.hide_from_capture)
            .with_inner_size(winit::dpi::LogicalSize::new(w, h));
        let Ok(window) = el.create_window(attrs) else {
            return;
        };
        crate::platform::suppress_caption_paint(&window);
        let window = Rc::new(window);
        let Some(context) = self.context(el) else {
            return;
        };
        let Ok(surface) = softbuffer::Surface::new(context, window.clone()) else {
            return;
        };
        let mut ui = Settings::new(
            self.cfg.clone(),
            self.hotkey_status.clone(),
            crate::platform::autostart::is_enabled(),
            crate::platform::print_screen_opens_snipping_tool(),
        );
        ui.animate = crate::platform::animations_enabled();
        // Previews are made one after the other on their own thread.
        let (thumbs, wanted) = mpsc::channel::<crate::gallery::ThumbKey>();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            for key in wanted {
                let thumb = crate::gallery::thumb(&key);
                if proxy.send_event(UserEvent::Thumb(key, thumb)).is_err() {
                    break;
                }
            }
        });
        let mut sw = SettingsWin {
            window,
            surface,
            ui,
            thumbs,
        };
        // Created hidden: show it cloaked and uncloak it with its first frame
        // in place, so no white title bar flashes up first.
        crate::platform::cloak(&sw.window, true);
        sw.window.set_visible(true);
        draw_settings(&mut sw);
        crate::platform::cloak(&sw.window, false);
        sw.window.focus_window();
        sw.window.request_redraw();
        self.settings = Some(sw);
        self.refresh_captures();
        if self.hotkeys.is_none() {
            self.reapply_hotkeys();
        }
    }

    fn close_settings(&mut self) {
        if let Some(sw) = self.settings.take() {
            if sw.ui.is_recording() {
                self.reapply_hotkeys();
            }
        }
    }

    fn settings_event(&mut self, event: WindowEvent) {
        let Some(sw) = self.settings.as_mut() else {
            return;
        };
        let scale = sw.window.scale_factor() as f32;
        let mut actions = Vec::new();
        match event {
            WindowEvent::RedrawRequested => {
                draw_settings(sw);
                return;
            }
            WindowEvent::CloseRequested => {
                self.close_settings();
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                // The system can end full screen as well.
                sw.ui.fullscreen = sw.window.fullscreen().is_some();
                sw.ui.invalidate();
            }
            WindowEvent::CursorMoved { position, .. } => {
                sw.ui
                    .pointer_moved(position.x as f32 / scale, position.y as f32 / scale);
                sw.window
                    .set_cursor(if let Some(edge) = sw.ui.resize_edge() {
                        edge.into()
                    } else if sw.ui.hovering_control() {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
            }
            WindowEvent::CursorLeft { .. } => sw.ui.pointer_left(),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                match sw.ui.press() {
                    Some(settings::Action::ResizeWindow(edge)) => {
                        let _ = sw.window.drag_resize_window(edge);
                    }
                    Some(_) => {
                        let _ = sw.window.drag_window();
                    }
                    None => {}
                }
                return;
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => actions = sw.ui.click(),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } => sw.ui.right_click(),
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / scale / 48.0,
                };
                let ctrl = self.key_mods.ctrl || self.key_mods.meta;
                if ctrl && sw.ui.can_zoom() {
                    actions = sw.ui.zoom_wheel(lines);
                } else {
                    sw.ui.scroll(lines);
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let st = m.state();
                self.key_mods = hotkey::Mods {
                    ctrl: st.control_key(),
                    alt: st.alt_key(),
                    shift: st.shift_key(),
                    meta: st.super_key(),
                };
                sw.ui.modifiers(self.key_mods);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                use winit::keyboard::{KeyCode, PhysicalKey};
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                // Windows reports only the release of Print Screen.
                let pressed = event.state == ElementState::Pressed
                    || (code == KeyCode::PrintScreen && !event.repeat);
                if !pressed || (event.repeat && !sw.ui.is_typing()) {
                    return;
                }
                if !sw.ui.is_recording() && code == KeyCode::Escape && !sw.ui.step_back() {
                    if sw.ui.fullscreen {
                        self.settings_action(settings::Action::ToggleFullscreen);
                    } else {
                        self.close_settings();
                    }
                    return;
                }
                // Where + and - are depends on the keyboard layout.
                let zoom = match &event.logical_key {
                    WinitKey::Character(c) => match c.as_str() {
                        "+" | "=" => Some(settings::Zoom::In),
                        "-" => Some(settings::Zoom::Out),
                        "0" => Some(settings::Zoom::Reset),
                        _ => None,
                    },
                    _ => None,
                };
                let ctrl = (self.key_mods.ctrl && !self.key_mods.alt) || self.key_mods.meta;
                actions = match zoom {
                    Some(zoom) if ctrl && sw.ui.can_zoom() => sw.ui.zoom(zoom),
                    _ => sw.ui.key(code, self.key_mods),
                };
                // Ctrl with Alt is AltGr, which does type.
                let typed = event.text.as_deref().unwrap_or_default();
                let mods = self.key_mods;
                if actions.is_empty() && mods.ctrl == mods.alt && !mods.meta {
                    sw.ui.text_input(typed);
                }
            }
            _ => return,
        }
        if sw.ui.take_dirty() {
            sw.window.request_redraw();
        }
        for action in actions {
            self.settings_action(action);
        }
    }

    fn settings_action(&mut self, action: settings::Action) {
        use settings::Action;
        match action {
            Action::Close => {
                self.close_settings();
                return;
            }
            Action::Minimize => {
                if let Some(sw) = &self.settings {
                    sw.window.set_minimized(true);
                }
            }
            Action::ToggleFullscreen => {
                if let Some(sw) = &mut self.settings {
                    let on = sw.window.fullscreen().is_none();
                    set_own_fullscreen(&sw.window, on);
                    sw.ui.fullscreen = on;
                }
            }
            Action::DragWindow => {
                if let Some(sw) = &self.settings {
                    let _ = sw.window.drag_window();
                }
            }
            Action::ResizeWindow(edge) => {
                if let Some(sw) = &self.settings {
                    let _ = sw.window.drag_resize_window(edge);
                }
            }
            Action::Save => {
                if let Some(sw) = &self.settings {
                    self.cfg = sw.ui.cfg.clone();
                }
                if let Err(e) = self.cfg.save() {
                    eprintln!("krab: could not save the settings: {e}");
                }
                self.reapply_hotkeys();
                if let Some(t) = &self.tray {
                    t.set_lifetime(self.cfg.lifetime_seconds);
                }
                self.apply_capture_protection();
                self.apply_icon();
            }
            Action::SuspendHotkeys => {
                if let Some(h) = &mut self.hotkeys {
                    h.suspend();
                }
            }
            Action::ResumeHotkeys => self.reapply_hotkeys(),
            Action::PickFolder => {
                let current = self.cfg.save_dir();
                let mut dialog = rfd::FileDialog::new().set_title("Save snips to");
                if current.is_dir() {
                    dialog = dialog.set_directory(&current);
                }
                if let Some(dir) = dialog.pick_folder() {
                    if let Some(sw) = &mut self.settings {
                        sw.ui.cfg.save_dir = dir.display().to_string();
                    }
                    self.settings_action(Action::Save);
                    self.refresh_captures();
                }
            }
            Action::OpenConfigFile => {
                if let Ok(path) = Config::ensure_file() {
                    output::open_path(&path);
                }
            }
            Action::CheckForUpdates => self.check_for_updates(),
            Action::EditCapture(path, part) => self.load_edit(path, part),
            Action::OpenFile(path) => output::open_path(&path),
            Action::Reveal(path) => crate::platform::reveal(&path),
            Action::CopyCapture(path) => {
                let copied = crate::history::load(&path).and_then(|img| output::copy_image(&img));
                if let Some(sw) = &mut self.settings {
                    sw.ui.notice(match copied {
                        Ok(()) => "Copied to clipboard".into(),
                        Err(e) => format!("Could not copy: {e}"),
                    });
                }
            }
            Action::CopyPart { image, crop } => {
                let copied = copy_part(&image, crop);
                if let Some(sw) = &mut self.settings {
                    sw.ui.notice(match copied {
                        Ok(()) => "Copied to clipboard".into(),
                        Err(e) => format!("Could not copy: {e}"),
                    });
                    sw.window.request_redraw();
                }
            }
            Action::RenameCapture(old, requested) => {
                // May have to wait for a full capture that is being written.
                self.busy += 1;
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let result = crate::gallery::rename(&old, &requested);
                    let _ = proxy.send_event(UserEvent::Renamed(result));
                });
            }
            Action::ShowParts(dir) => {
                if let Some(sw) = &mut self.settings {
                    let parts = crate::full::parts(&dir);
                    let windows: Vec<_> = parts
                        .iter()
                        .filter_map(|p| match p.part {
                            crate::full::Part::Window(id) => Some((id, p.label.clone())),
                            _ => None,
                        })
                        .collect();
                    sw.ui.show_parts(parts);
                    if !windows.is_empty() {
                        let proxy = self.proxy.clone();
                        std::thread::spawn(move || {
                            let icons = crate::gallery::part_icons(&dir, windows);
                            let _ = proxy.send_event(UserEvent::PartIcons(dir, icons));
                        });
                    }
                }
            }
            Action::DeleteCapture(path) => {
                // Gone from the list at once; the files follow.
                match crate::platform::trash(&path) {
                    Ok(()) => {
                        crate::history::forget(&path);
                        let proxy = self.proxy.clone();
                        std::thread::spawn(move || {
                            crate::full::remove(&crate::full::root(), &path);
                            let _ = proxy.send_event(UserEvent::HistoryChanged);
                        });
                    }
                    Err(e) => {
                        if let Some(sw) = &mut self.settings {
                            sw.ui.notice(format!("Not deleted. {e}."));
                        }
                        self.refresh_captures();
                    }
                }
            }
            Action::ClearFull => {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    crate::full::clear(&crate::full::root());
                    let _ = proxy.send_event(UserEvent::HistoryChanged);
                });
            }
            Action::PreviewToast => self.preview_toast = true,
            Action::SetAutostart(on) => {
                if let Err(e) = crate::platform::autostart::set(on) {
                    eprintln!("krab: autostart: {e}");
                }
                if let Some(sw) = &mut self.settings {
                    sw.ui.autostart = crate::platform::autostart::is_enabled();
                }
            }
            Action::DisableWindowsSnipping => {
                let result = crate::platform::disable_snipping_tool_on_print_screen();
                if let Some(sw) = &mut self.settings {
                    sw.ui.windows_snipping = crate::platform::print_screen_opens_snipping_tool();
                    sw.ui.update_note = match result {
                        Ok(()) => "Print Screen now belongs to Krab".into(),
                        Err(e) => format!("Could not change the Windows setting: {e}"),
                    };
                }
            }
        }
        if let Some(sw) = &mut self.settings {
            sw.ui.invalidate();
            sw.window.request_redraw();
        }
    }
}

impl App {
    fn update_result(
        &mut self,
        el: &ActiveEventLoop,
        result: Result<update::Outcome, String>,
        manual: bool,
    ) {
        let in_settings = self.settings.is_some();
        match result {
            Ok(update::Outcome::Updated { exe, .. }) => {
                // Restarts into the new version as soon as nothing is
                // in progress; the new instance confirms the update.
                update::request_restart(exe);
            }
            Ok(update::Outcome::UpToDate(v)) if manual && !in_settings => self.toast(
                el,
                "Krab is up to date".into(),
                format!("Version {v} is the newest"),
                None,
                None,
            ),
            Ok(_) => {}
            Err(e) if manual && !in_settings => {
                self.toast(el, "Update failed".into(), e, None, None)
            }
            Err(e) => eprintln!("krab: update check failed: {e}"),
        }
    }
}

fn draw_settings(sw: &mut SettingsWin) {
    let size = sw.window.inner_size();
    let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
        return;
    };
    if sw.surface.resize(w, h).is_err() {
        return;
    }
    let Ok(mut buf) = sw.surface.buffer_mut() else {
        return;
    };
    let scale = sw.window.scale_factor() as f32;
    sw.ui.render(&mut buf, size.width, size.height, scale);
    let _ = buf.present();
    for key in sw.ui.take_wanted() {
        let _ = sw.thumbs.send(key);
    }
    if sw.ui.animating() {
        sw.window.request_redraw();
    }
}
impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.started {
            return;
        }
        self.started = true;
        // Build the overlay windows now, in parallel with the screen capture.
        if self.launch.daemon || self.capturing {
            self.sync_pool(el);
        }
        if self.launch.daemon {
            self.start_daemon(el);
        }
        if let Some(req) = self.launch.initial.take() {
            self.request(el, req);
        }
        if self.launch.draw {
            self.toggle_sketch(el);
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Captured(result, req) => {
                self.capturing = false;
                match *result {
                    Ok(cap) => self.open_session(el, cap, req, None),
                    Err(e) => {
                        eprintln!("krab: {e}");
                        self.resume_sketches();
                        self.toast(el, "Screen capture failed".into(), e, None, None);
                    }
                }
            }
            UserEvent::Message(Message::Snip(req)) => self.request(el, req),
            UserEvent::Message(Message::Quit) => el.exit(),
            UserEvent::Message(Message::Ping) => {}
            UserEvent::Message(Message::Settings) => self.open_settings(el),
            UserEvent::Message(Message::Draw) => self.toggle_sketch(el),
            UserEvent::Message(Message::Expire) => {
                let mut history_dirty = false;
                let mut any_file = false;
                let mut any_clip = false;
                for item in self.expiring.drain(..) {
                    let res = item.expire();
                    history_dirty |= res.file_deleted;
                    any_file |= res.file_deleted;
                    any_clip |= res.clipboard_cleared;
                }
                if history_dirty {
                    if let Some(t) = &self.tray {
                        t.set_history(&crate::history::list());
                    }
                    self.refresh_captures();
                }
                if let Some(detail) = crate::lifetime::expired_detail(crate::lifetime::Expired {
                    file_deleted: any_file,
                    clipboard_cleared: any_clip,
                }) {
                    self.toast(el, "Timed snip expired".into(), detail, None, None);
                }
            }
            UserEvent::Message(Message::ReloadConfig) => {
                self.cfg = Config::load();
                self.reapply_hotkeys();
                if let Some(t) = &self.tray {
                    t.set_lifetime(self.cfg.lifetime_seconds);
                }
                self.apply_capture_protection();
                self.apply_icon();
                if let Some(sw) = &mut self.settings {
                    sw.ui.cfg = self.cfg.clone();
                    sw.ui.invalidate();
                    sw.window.request_redraw();
                }
            }
            UserEvent::Message(Message::Updated(path)) => {
                let path = std::path::PathBuf::from(path);
                let same = |p: &Path| p.canonicalize().ok();
                let mine = std::env::current_exe().ok().and_then(|p| same(&p));
                // On Linux the running file was replaced, so compare names
                // without the " (deleted)" the kernel appends.
                let mine = mine.or_else(|| {
                    std::env::current_exe()
                        .ok()
                        .map(|p| PathBuf::from(p.to_string_lossy().trim_end_matches(" (deleted)")))
                });
                if mine.is_some() && mine == same(&path).or(Some(path.clone())) {
                    update::request_restart(path);
                }
            }
            UserEvent::TrayClick => self.request(el, Request::default()),
            UserEvent::Hotkey(id) => {
                let slot = self.hotkeys.as_ref().and_then(|h| h.slot(id));
                let req = match slot {
                    Some(Slot::Record) => Request {
                        kind: Kind::Record,
                        ..Request::default()
                    },
                    Some(Slot::Text) => Request {
                        text: true,
                        ..Request::default()
                    },
                    Some(Slot::Active) => Request {
                        mode: Some(Mode::Window),
                        active: true,
                        ..Request::default()
                    },
                    Some(Slot::TimedSnip) => Request {
                        lifetime: Some(self.cfg.lifetime_seconds),
                        ..Request::default()
                    },
                    Some(Slot::Draw) => return self.toggle_sketch(el),
                    Some(Slot::QuickDraw) => return self.open_quick(el),
                    Some(Slot::ClearDrawings) => return self.clear_drawings(),
                    Some(Slot::Settings) => return self.open_settings(el),
                    Some(Slot::Snip | Slot::SnipAlt) => Request::default(),
                    None => return,
                };
                self.request(el, req);
            }
            UserEvent::HotkeyReleased(id) => {
                // Also when the shortcut was changed in the meantime.
                let slot = self.hotkeys.as_ref().and_then(|h| h.slot(id));
                if matches!(slot, None | Some(Slot::QuickDraw)) {
                    self.close_quick();
                }
            }
            UserEvent::SketchShot(result, kind) => {
                self.capturing = false;
                self.cloak_sketches(false);
                match result {
                    Ok(img) => self.pending = Some((kind, img)),
                    Err(e) => self.toast(el, "Screen capture failed".into(), e, None, None),
                }
            }
            UserEvent::Menu(id) => self.menu(el, &id),
            UserEvent::RecordingDone(result) => {
                self.recorder = None;
                let lifetime = self.recording_lifetime.take();
                self.refresh_captures();
                self.close_layer();
                self.huds
                    .retain(|h| !matches!(h.hud, Hud::Recording { .. }));
                match result {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let detail = match self.schedule_expiry(lifetime, Some(path.clone()), None)
                        {
                            Some(exp) => format!("{exp} - click to open"),
                            None => format!("{name} - click to open"),
                        };
                        self.toast(el, "Recording saved".into(), detail, None, Some(path));
                    }
                    Err(e) => self.toast(el, "Recording failed".into(), e, None, None),
                }
            }
            UserEvent::TextExtracted(result) => {
                self.busy = self.busy.saturating_sub(1);
                match result {
                    Ok(text) if !text.trim().is_empty() => {
                        let _ = output::copy_text(&text);
                        let preview: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        self.toast(el, "Text copied to clipboard".into(), preview, None, None);
                    }
                    Ok(_) => self.toast(
                        el,
                        "No text found".into(),
                        "Nothing was copied".into(),
                        None,
                        None,
                    ),
                    Err(e) => self.toast(el, "Could not read text".into(), e, None, None),
                }
            }
            UserEvent::Translations(id, result) => {
                self.busy = self.busy.saturating_sub(1);
                if let Some(win) = self.asking_overlay(id) {
                    win.overlay.apply_translations(result);
                    if win.overlay.take_dirty() {
                        win.window.request_redraw();
                    }
                }
            }
            UserEvent::Uploaded(result) => {
                self.busy = self.busy.saturating_sub(1);
                match result {
                    Ok(link) => match output::copy_text(&link) {
                        Ok(()) => self.toast(el, "Link copied".into(), link, None, None),
                        Err(e) => self.toast(
                            el,
                            "Uploaded, but could not copy".into(),
                            format!("{link} ({e})"),
                            None,
                            None,
                        ),
                    },
                    Err(e) => self.toast(el, "Could not upload".into(), e, None, None),
                }
            }
            UserEvent::Redacted(id, result) => {
                if let Some(win) = self.asking_overlay(id) {
                    win.overlay.apply_redactions(result);
                    if win.overlay.take_dirty() {
                        win.window.request_redraw();
                    }
                }
            }
            UserEvent::HistoryChanged => {
                if let Some(t) = &self.tray {
                    t.set_history(&crate::history::list());
                }
                self.refresh_captures();
            }
            UserEvent::FullSaved => {
                self.busy = self.busy.saturating_sub(1);
                self.refresh_captures();
            }
            UserEvent::Renamed(result) => {
                self.busy = self.busy.saturating_sub(1);
                let success = result.is_ok();
                if let Some(sw) = &mut self.settings {
                    sw.ui.notice(match result {
                        Ok(()) => "Capture renamed".into(),
                        Err(e) => format!("Could not rename: {e}"),
                    });
                    sw.window.request_redraw();
                }
                if success {
                    self.refresh_captures();
                }
            }
            UserEvent::Captures(items, bytes) => {
                if let Some(sw) = &mut self.settings {
                    sw.ui.set_captures(items, bytes);
                    sw.window.request_redraw();
                }
            }
            UserEvent::Thumb(key, thumb) => {
                if let Some(sw) = &mut self.settings {
                    sw.ui.set_thumb(key, thumb);
                    sw.window.request_redraw();
                }
            }
            UserEvent::PartIcons(dir, icons) => {
                if let Some(sw) = &mut self.settings {
                    sw.ui.set_part_icons(&dir, icons);
                    sw.window.request_redraw();
                }
            }
            UserEvent::EditReady(result, origin) => {
                self.busy = self.busy.saturating_sub(1);
                match *result {
                    Ok(start) => self.open_edit(el, start, origin),
                    Err(e) => {
                        self.toast(el, "Could not open the capture".into(), e, None, None);
                    }
                }
            }
            UserEvent::Scrolled(result) => {
                self.scrolling = None;
                self.cloak_sketches(false);
                self.resume_sketches();
                self.huds
                    .retain(|h| !matches!(h.hud, Hud::Scrolling { .. }));
                match result {
                    Ok(img) => self.pending = Some((Finish::Copy, img)),
                    Err(e) => self.toast(el, "Scrolling capture failed".into(), e, None, None),
                }
            }
            UserEvent::Update(result, manual) => {
                if let Some(sw) = &mut self.settings {
                    sw.ui.update_note = match &result {
                        Ok(update::Outcome::Updated { to, .. }) => {
                            format!("Version {to} installed - restarts when this window closes")
                        }
                        Ok(update::Outcome::UpToDate(v)) => format!("Version {v} is the newest"),
                        Err(e) => format!("Update failed: {e}"),
                    };
                    sw.ui.invalidate();
                    sw.window.request_redraw();
                }
                self.update_result(el, result, manual);
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(idx) = self
            .session
            .as_ref()
            .and_then(|s| s.wins.iter().position(|w| w.window.id() == id))
        {
            self.overlay_event(el, idx, event);
        } else if let Some(win) = self
            .parked
            .iter_mut()
            .flat_map(|s| &mut s.wins)
            .find(|w| w.window.id() == id)
        {
            // Under the overlay of a new snip: only shown.
            if event == WindowEvent::RedrawRequested {
                draw_overlay(win);
            }
        } else if self.layer.as_ref().is_some_and(|l| l.window.id() == id) {
            self.layer_event(LayerId::Recording, event);
        } else if self.quick.as_ref().is_some_and(|l| l.window.id() == id) {
            self.layer_event(LayerId::Quick, event);
        } else if let Some(idx) = self.sketches.iter().position(|l| l.window.id() == id) {
            self.layer_event(LayerId::Sketch(idx), event);
        } else if let Some(idx) = self.huds.iter().position(|h| h.window.id() == id) {
            self.hud_event(idx, event);
        } else if self.settings.as_ref().is_some_and(|s| s.window.id() == id) {
            self.settings_event(event);
        } else if let Some(idx) = self.pins.iter().position(|p| p.window.id() == id) {
            self.pin_event(el, idx, event);
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some((kind, img)) = self.pending.take() {
            self.deliver(el, kind, img);
            // Not every way to finish keeps the snip.
            self.pending_full = None;
            if self.quitting {
                // Krab goes as soon as the message about it is gone.
                self.close_settings();
                self.pins.clear();
                self.close_sketches();
                if self.session.is_some() {
                    // Another one was open under it.
                    self.quit(el);
                }
            }
        }
        if std::mem::take(&mut self.preview_toast) {
            let sample = crate::hud::sample_image();
            self.show_toast(
                el,
                "Copied to clipboard".into(),
                "Notifications show up here, like this".into(),
                Some(&sample),
                None,
            );
            // Making the toast window can swallow the settings window's
            // pending repaint, which then still shows the old spot.
            if let Some(sw) = self.settings.as_mut() {
                draw_settings(sw);
            }
        }
        self.tick(el);
        let leaving = !self.launch.daemon || self.quitting || update::restart_requested().is_some();
        if leaving && self.idle() {
            el.exit();
            return;
        }
        el.set_control_flow(match self.next_wakeup() {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        });
    }
}

/// The tray icon (Windows notification area, macOS menu bar, Linux
/// StatusNotifierItem) and its menu.
mod tray {
    use super::UserEvent;
    use winit::event_loop::EventLoopProxy;

    /// Menu entries: (id, label). `None` is a separator.
    fn entries(
        snip_hotkey: Option<&str>,
        delay: u32,
        lifetime: u32,
    ) -> Vec<Option<(&'static str, String)>> {
        let snip = match snip_hotkey {
            Some(h) if cfg!(windows) => format!("New snip\t{}", crate::hotkey::display(h)),
            Some(h) => format!("New snip ({})", crate::hotkey::display(h)),
            None => "New snip".into(),
        };
        let mut list = vec![
            Some(("snip", snip)),
            None,
            Some(("rect", "Rectangle".into())),
            Some(("window", "Window".into())),
            Some(("full", "Full screen".into())),
            Some(("freeform", "Freeform".into())),
            None,
            Some(("delay", format!("Snip in {delay} seconds"))),
            Some((
                "timed",
                format!("Timed snip ({})", crate::lifetime::format_short(lifetime)),
            )),
            Some(("record", "Record screen".into())),
            Some(("text", "Copy text from screen".into())),
            Some(("scroll", "Scrolling capture".into())),
            None,
            Some(("folder", "Open screenshots folder".into())),
            Some(("captures", "Captures...".into())),
            Some(("settings", "Settings...".into())),
            Some(("update", "Check for updates".into())),
            None,
            Some(("quit", "Quit Krab".into())),
        ];
        if crate::platform::DRAWS_ON_SCREEN {
            let record = |e: &Option<(&str, String)>| matches!(e, Some(("record", _)));
            if let Some(i) = list.iter().position(record) {
                list.insert(i + 1, Some(("draw", "Draw on the screen".into())));
                let clear = "Remove drawings from the screen".into();
                list.insert(i + 2, Some(("clear-drawings", clear)));
            }
        }
        list
    }

    /// How many recent snips the tray menu lists.
    const RECENT: usize = 10;

    #[cfg(any(windows, target_os = "macos"))]
    pub struct Tray {
        icon: tray_icon::TrayIcon,
        snip: tray_icon::menu::MenuItem,
        timed: tray_icon::menu::MenuItem,
        recent: tray_icon::menu::Submenu,
        /// What `recent` holds now, to take it out again.
        recent_items: std::cell::RefCell<Vec<tray_icon::menu::MenuItem>>,
        recent_sep: std::cell::RefCell<Option<tray_icon::menu::PredefinedMenuItem>>,
    }

    #[cfg(any(windows, target_os = "macos"))]
    impl Tray {
        pub fn create(
            snip_hotkey: Option<&str>,
            delay: u32,
            lifetime: u32,
            proxy: EventLoopProxy<UserEvent>,
        ) -> Result<Tray, String> {
            use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
            use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

            let menu = Menu::new();
            let mut snip = None;
            let mut timed = None;
            let recent = Submenu::with_id("recent", "Recent snips", true);
            for entry in entries(snip_hotkey, delay, lifetime) {
                match entry {
                    None => menu.append(&PredefinedMenuItem::separator()),
                    Some((id, label)) => {
                        let item = MenuItem::with_id(id, &label, true, None);
                        if id == "snip" {
                            snip = Some(item.clone());
                        }
                        if id == "timed" {
                            timed = Some(item.clone());
                        }
                        if id == "folder" {
                            menu.append(&recent).map_err(|e| e.to_string())?;
                        }
                        menu.append(&item)
                    }
                }
                .map_err(|e| e.to_string())?;
            }

            let p = proxy.clone();
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                let _ = p.send_event(UserEvent::Menu(e.id.0.clone()));
            }));
            let p = proxy;
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                {
                    let _ = p.send_event(UserEvent::TrayClick);
                }
            }));

            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip(tooltip(snip_hotkey))
                .with_icon(tray_picture()?)
                .build()
                .map_err(|e| e.to_string())?;
            let tray = Tray {
                icon,
                snip: snip.ok_or("menu without snip entry")?,
                timed: timed.ok_or("menu without timed entry")?,
                recent,
                recent_items: Default::default(),
                recent_sep: Default::default(),
            };
            tray.set_history(&[]);
            Ok(tray)
        }

        /// Show the icon in use now.
        pub fn set_icon(&self) {
            let _ = self.icon.set_icon(tray_picture().ok());
        }

        /// List the newest snips under "Recent snips".
        pub fn set_history(&self, entries: &[crate::history::Entry]) {
            use tray_icon::menu::{MenuItem, PredefinedMenuItem};
            for item in self.recent_items.borrow_mut().drain(..) {
                let _ = self.recent.remove(&item);
            }
            if let Some(sep) = self.recent_sep.borrow_mut().take() {
                let _ = self.recent.remove(&sep);
            }
            let mut items = Vec::new();
            for (i, e) in entries.iter().take(RECENT).enumerate() {
                items.push(MenuItem::with_id(
                    format!("history:{i}"),
                    e.label(),
                    true,
                    None,
                ));
            }
            if items.is_empty() {
                items.push(MenuItem::with_id(
                    "history-none",
                    "No snips yet",
                    false,
                    None,
                ));
            }
            for item in &items {
                let _ = self.recent.append(item);
            }
            if !entries.is_empty() {
                let sep = PredefinedMenuItem::separator();
                let _ = self.recent.append(&sep);
                let clear = MenuItem::with_id("history-clear", "Clear history", true, None);
                let _ = self.recent.append(&clear);
                items.push(clear);
                *self.recent_sep.borrow_mut() = Some(sep);
            }
            *self.recent_items.borrow_mut() = items;
        }

        /// Show the current snip shortcut in the menu and tooltip.
        pub fn set_hotkey(&self, snip_hotkey: Option<&str>) {
            if let Some(Some((_, label))) = entries(snip_hotkey, 0, 0).into_iter().next() {
                self.snip.set_text(label);
            }
            let _ = self.icon.set_tooltip(Some(tooltip(snip_hotkey)));
        }

        /// Update the default lifetime shown on the "Timed snip" menu entry.
        pub fn set_lifetime(&self, lifetime: u32) {
            self.timed.set_text(format!(
                "Timed snip ({})",
                crate::lifetime::format_short(lifetime)
            ));
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn tray_picture() -> Result<tray_icon::Icon, String> {
        let size = 64;
        let rgba = crate::brand::mark_rgba(crate::brand::current(), size, true);
        tray_icon::Icon::from_rgba(rgba, size, size).map_err(|e| e.to_string())
    }

    fn tooltip(snip_hotkey: Option<&str>) -> String {
        match snip_hotkey {
            Some(h) => format!("Krab - {} to snip", crate::hotkey::display(h)),
            None => "Krab".to_string(),
        }
    }

    #[cfg(target_os = "linux")]
    pub struct Tray {
        handle: ksni::blocking::Handle<Sni>,
    }

    #[cfg(target_os = "linux")]
    pub struct Sni {
        proxy: EventLoopProxy<UserEvent>,
        snip_hotkey: Option<String>,
        delay: u32,
        lifetime: u32,
        /// Labels of the newest snips.
        recent: Vec<String>,
    }

    #[cfg(target_os = "linux")]
    impl ksni::Tray for Sni {
        fn id(&self) -> String {
            "krab".into()
        }

        fn title(&self) -> String {
            "Krab".into()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::ApplicationStatus
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            [22u32, 32, 48, 64]
                .iter()
                .map(|&size| {
                    // StatusNotifierItem wants ARGB32 in network byte order.
                    let rgba = crate::brand::mark_rgba(crate::brand::current(), size, true);
                    let data = rgba
                        .chunks_exact(4)
                        .flat_map(|p| [p[3], p[0], p[1], p[2]])
                        .collect();
                    ksni::Icon {
                        width: size as i32,
                        height: size as i32,
                        data,
                    }
                })
                .collect()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: tooltip(self.snip_hotkey.as_deref()),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.proxy.send_event(UserEvent::TrayClick);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::{StandardItem, SubMenu};
            let item = |id: String, label: String, enabled: bool| -> ksni::MenuItem<Self> {
                StandardItem {
                    label,
                    enabled,
                    activate: Box::new(move |t: &mut Sni| {
                        let _ = t.proxy.send_event(UserEvent::Menu(id.clone()));
                    }),
                    ..Default::default()
                }
                .into()
            };
            let mut recent: Vec<ksni::MenuItem<Self>> = self
                .recent
                .iter()
                .enumerate()
                .map(|(i, label)| item(format!("history:{i}"), label.clone(), true))
                .collect();
            if recent.is_empty() {
                recent.push(item("history-none".into(), "No snips yet".into(), false));
            } else {
                recent.push(ksni::MenuItem::Separator);
                recent.push(item("history-clear".into(), "Clear history".into(), true));
            }
            let mut out = Vec::new();
            for e in entries(self.snip_hotkey.as_deref(), self.delay, self.lifetime) {
                match e {
                    None => out.push(ksni::MenuItem::Separator),
                    Some((id, label)) => {
                        if id == "folder" {
                            out.push(
                                SubMenu {
                                    label: "Recent snips".into(),
                                    submenu: std::mem::take(&mut recent),
                                    ..Default::default()
                                }
                                .into(),
                            );
                        }
                        out.push(item(id.to_string(), label, true));
                    }
                }
            }
            out
        }
    }

    #[cfg(target_os = "linux")]
    impl Tray {
        pub fn create(
            snip_hotkey: Option<&str>,
            delay: u32,
            lifetime: u32,
            proxy: EventLoopProxy<UserEvent>,
        ) -> Result<Tray, String> {
            use ksni::blocking::TrayMethods;
            let sni = Sni {
                proxy,
                snip_hotkey: snip_hotkey.map(str::to_string),
                delay,
                lifetime,
                recent: Vec::new(),
            };
            // Desktops without a tray (plain GNOME) simply do not show it.
            let handle = sni
                .assume_sni_available(true)
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(Tray { handle })
        }

        pub fn set_hotkey(&self, snip_hotkey: Option<&str>) {
            let h = snip_hotkey.map(str::to_string);
            self.handle.update(move |t| t.snip_hotkey = h);
        }

        pub fn set_lifetime(&self, lifetime: u32) {
            self.handle.update(move |t| t.lifetime = lifetime);
        }

        /// Show the icon in use now: every update reads it again.
        pub fn set_icon(&self) {
            self.handle.update(|_| {});
        }

        pub fn set_history(&self, entries: &[crate::history::Entry]) {
            let labels: Vec<String> = entries.iter().take(RECENT).map(|e| e.label()).collect();
            self.handle.update(move |t| t.recent = labels);
        }
    }
}
