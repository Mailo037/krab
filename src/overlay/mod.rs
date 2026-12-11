//! The capture overlay: a frozen screenshot with a selection and markup
//! tools on top.
//!
//! This module is deliberately window-system agnostic. It consumes abstract
//! input events and renders into any `u32` pixel buffer, which makes the whole
//! interaction model unit-testable and lets the README images be produced by
//! the real renderer.

mod layout;
mod menu;
mod render;

use crate::annotate::{text_size, Annotation, Grip, Shape, Source, Tool};
use crate::capture::{Shot, WinInfo, WindowCache};
use crate::config::Config;
use crate::geom::{Pt, RectF, RectI};
use crate::gfx::{theme, Canvas, Color};
use crate::output::Image;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Rect,
    Freeform,
    Window,
    Fullscreen,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.to_ascii_lowercase().as_str() {
            "rect" | "rectangle" | "region" | "area" => Some(Mode::Rect),
            "freeform" | "free" | "lasso" => Some(Mode::Freeform),
            "window" | "win" => Some(Mode::Window),
            "full" | "fullscreen" | "screen" | "monitor" => Some(Mode::Fullscreen),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Rect => "rect",
            Mode::Freeform => "freeform",
            Mode::Window => "window",
            Mode::Fullscreen => "full",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Snip,
    Record,
}

/// State mirrored across the overlays of all monitors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shared {
    pub mode: Mode,
    pub kind: Kind,
    /// Seconds used by the delay button.
    pub delay: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    Kind(Kind),
    Mode(Mode),
    Delay,
    Cancel,
    Tool(Tool),
    Undo,
    Redo,
    /// Opens or closes the palette of markup tools.
    Tools,
    /// Opens the menu with save, pin, text and the like.
    More,
    /// Cover e-mail addresses, phone numbers and the like.
    Redact,
    /// Put the snip on a background with padding and a shadow.
    Frame,
    Copy,
    Color(u8),
    Width(u8),
    Record,
    /// Live markup: stop drawing and let the pointer reach the screen again.
    Done,
    /// Live markup: remove everything drawn.
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Char(char),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    /// Ctrl, or Cmd on macOS.
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    /// Drags the view around while zoomed in.
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Default,
    Crosshair,
    Pointer,
    Move,
    Text,
    ResizeNs,
    ResizeEw,
    ResizeNesw,
    ResizeNwse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Copy,
    SaveAs,
    OpenExternal,
    ExtractText,
    Pin,
    /// Upload to a free image host and copy the link.
    Upload,
}

pub enum Outcome {
    Cancel,
    Finish(Finish, Image),
    /// Close, wait this many seconds, then start over with a fresh capture.
    Delay(u32),
    /// Start recording this area (pixels, relative to the monitor).
    Record(RectI),
    /// Put text on the clipboard; the overlay stays open.
    CopyText(String),
    CopyQr(String),
    /// Find sensitive text in this image of the selection; the answer comes
    /// back through [`Overlay::apply_redactions`].
    Redact(Image),
    /// Start a scrolling capture of this area (pixels, relative to the monitor).
    Scroll(RectI),
}

pub use crate::capture::WindowGrabber;

/// Per-session settings derived from the user's config.
#[derive(Clone, Debug)]
pub struct Options {
    pub quick_copy: bool,
    /// Copy the text in the area as soon as it is selected.
    pub quick_text: bool,
    /// Start a scrolling capture of the area as soon as it is selected.
    pub scroll: bool,
    pub loupe: bool,
    pub border: Option<(Color, u32)>,
    pub color: Color,
    /// Used to show a picked window without the windows covering it.
    pub grab_window: Option<WindowGrabber>,
    /// The covered windows as they were rendered when the snip started;
    /// preferred over rendering them with `grab_window` once picked.
    pub precaptured: Option<WindowCache>,
    /// Framed output: background gradient colours.
    pub frame: Option<(Color, Color)>,
    /// Colours used when framing is switched on in the overlay.
    pub frame_colors: (Color, Color),
    /// What the colour picker copies: "hex", "rgb" or "hsl".
    pub color_format: String,
    /// Fade menus, tooltips and the like in as they appear.
    pub animate: bool,
}

impl Options {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            quick_copy: cfg.quick_copy(),
            quick_text: false,
            scroll: false,
            loupe: cfg.loupe,
            border: cfg.border.then(|| (cfg.border_color(), cfg.border_width)),
            color: cfg.annotation_color(),
            grab_window: Some(crate::capture::grab_window),
            precaptured: None,
            frame: cfg.frame.then(|| cfg.frame_colors()),
            frame_colors: cfg.frame_colors(),
            color_format: cfg.color_format.clone(),
            animate: crate::platform::animations_enabled(),
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            quick_copy: false,
            quick_text: false,
            scroll: false,
            loupe: true,
            border: None,
            color: theme::PALETTE[0],
            grab_window: None,
            precaptured: None,
            frame: None,
            frame_colors: (theme::ACCENT, Color::rgb(0x7B, 0x2F, 0xF7)),
            color_format: "hex".into(),
            // Off by default so a rendered frame does not depend on timing.
            animate: false,
        }
    }
}

/// A top-level window as seen from one monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Win {
    /// The part on this monitor, local pixels.
    rect: RectI,
    /// The whole window, local pixels; may reach past the monitor.
    full: RectI,
    id: u64,
    /// Another window lies on (or casts its shadow onto) part of it.
    covered: bool,
}

/// One step of undo history.
#[derive(Clone)]
struct Snapshot {
    annotations: Vec<Annotation>,
    /// Where the selection was.
    rect: Option<RectF>,
}

struct Mask {
    poly: Vec<Pt>,
    rect: RectI,
    /// Coverage, `rect.w * rect.h` bytes.
    a: Vec<u8>,
}

struct Selection {
    rect: RectF,
    mask: Option<Mask>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
}

enum Drag {
    None,
    NewRect {
        start: Pt,
    },
    Lasso {
        pts: Vec<Pt>,
    },
    Move {
        grab: Pt,
        orig: RectF,
    },
    Resize {
        handle: Handle,
        orig: RectF,
    },
    Draw {
        start: Pt,
    },
    Erase {
        checkpointed: bool,
    },
    Button(Btn),
    /// Moving the picked markup object; `before` is the undo step it makes.
    MoveMarkup {
        grab: Pt,
        orig: Annotation,
        before: Snapshot,
    },
    /// Dragging one of the picked object's handles.
    ReshapeMarkup {
        grip: Grip,
        orig: Annotation,
        before: Snapshot,
    },
    /// Dragging the zoomed-in view (`grab` in window pixels).
    Pan {
        grab: Pt,
        view: Pt,
    },
}

struct TextEdit {
    pos: Pt,
    text: String,
    /// Typing into a callout pointing here.
    tip: Option<Pt>,
}

pub struct Overlay {
    /// The screenshot at the size it is displayed at.
    px: Vec<u32>,
    qr_pending: Option<std::sync::mpsc::Receiver<Vec<crate::ocr::QrCode>>>,
    qr_codes: Vec<crate::ocr::QrCode>,
    w: u32,
    h: u32,
    /// The capture as taken, kept only while `px` is a resampled copy.
    original: Option<(Vec<u32>, u32, u32)>,
    scale: f32,
    opts: Options,
    /// Windows in local pixels, top-most first.
    windows: Vec<Win>,
    /// The same windows at capture resolution.
    captured_windows: Vec<Win>,
    /// Pixels of `px` replaced by a window rendered on its own, with what
    /// was there before.
    patch: Option<(RectI, Vec<u32>)>,
    ui: Shared,

    sel: Option<Selection>,
    tool: Tool,
    color: Color,
    width_idx: usize,
    annotations: Vec<Annotation>,
    /// The markup object picked for editing: it shows handles, can be moved,
    /// resized, recoloured and deleted.
    picked: Option<usize>,
    /// The object the select tool would pick under the pointer.
    hover_markup: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Arrow keys are moving the selection; a run of them is one undo step.
    nudging: bool,
    draft: Option<Annotation>,
    text_edit: Option<TextEdit>,

    drag: Drag,
    /// The pointer in screenshot pixels.
    cursor: Pt,
    /// The pointer in window pixels (differs from `cursor` while zoomed).
    mouse: Pt,
    /// Magnification of the screenshot; 1 shows it as it is.
    zoom: f32,
    /// The screenshot pixel shown at the window's top-left corner.
    view: Pt,
    cursor_inside: bool,
    mods: Mods,
    /// The palette of markup tools is open.
    palette: bool,
    hover_btn: Option<Btn>,
    hover_window: Option<RectI>,
    last_click: Option<(Instant, Pt)>,

    outcome: Option<Outcome>,
    flash: Option<(String, Instant)>,
    dirty: bool,
    started_selection: bool,
    /// The right-click menu, while open.
    menu: Option<menu::Menu>,
    /// Menus opened so far.
    menu_serial: u64,
    /// The press that closed the menu must not also start a selection.
    swallow_release: bool,

    /// Bumped whenever `annotations` changes.
    ann_version: u64,
    /// The selection with its finished markup, rendered once.
    layer: Option<render::Layer>,
    /// What the last frame showed, to repaint only what changed.
    prev: Option<render::PrevFrame>,
    /// Reused buffer for partial repaints.
    scratch: Vec<u32>,
    /// What the last frame showed of the parts that fade in, and since when.
    shown: Option<Vec<(render::Part, Option<Instant>)>>,
    /// The moment the frame being drawn shows (fades are measured from it).
    frame_time: Instant,
    /// When the fades the last frame was in the middle of are over.
    fade_until: Option<Instant>,
    /// Tests stop the clock to check what a fade looks like part way.
    /// A markup layer over a running recording (see [`Overlay::live`]).
    live: bool,
    /// The live layer is only showing its markup: no toolbars, no frame.
    live_idle: bool,
    #[cfg(test)]
    clock: Option<Instant>,
}

/// How far the view can be zoomed in.
const MAX_ZOOM: f32 = 16.0;
/// Zoom per notch of the mouse wheel.
const WHEEL_ZOOM: f32 = 1.2;
/// Zoom per key press or menu entry.
const KEY_ZOOM: f32 = 1.5;
const FLASH_TIME: Duration = Duration::from_millis(1500);
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

impl Overlay {
    pub fn new(shot: Shot, windows: &[WinInfo], opts: Options, shared: Shared) -> Self {
        let bounds = RectI::new(0, 0, shot.w as i32, shot.h as i32);
        // Window shadows reach this far (native units) past the frame.
        let shadow = (16.0 * shot.scale / shot.px_per_unit()).round() as i32;
        let local: Vec<Win> = windows
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                let full = shot.native_to_local(w.rect);
                let rect = full.intersect(&bounds);
                let covered = windows[..i].iter().any(|above| {
                    let r = above.rect;
                    let reach = RectI::new(
                        r.x - shadow,
                        r.y - shadow,
                        r.w + 2 * shadow,
                        r.h + 2 * shadow,
                    );
                    !reach.intersect(&w.rect).is_empty()
                });
                (rect.w > 8 && rect.h > 8).then_some(Win {
                    rect,
                    full,
                    id: w.id,
                    covered,
                })
            })
            .collect();
        let color = opts.color;
        Self {
            w: shot.w,
            h: shot.h,
            scale: shot.scale.max(0.5),
            px: shot.px,
            qr_pending: None,
            qr_codes: Vec::new(),
            original: None,
            opts,
            captured_windows: local.clone(),
            windows: local,
            patch: None,
            ui: shared,
            sel: None,
            tool: Tool::Select,
            color,
            width_idx: 1,
            annotations: Vec::new(),
            picked: None,
            hover_markup: None,
            undo: Vec::new(),
            redo: Vec::new(),
            nudging: false,
            draft: None,
            text_edit: None,
            drag: Drag::None,
            cursor: Pt::new(-1.0, -1.0),
            mouse: Pt::new(-1.0, -1.0),
            zoom: 1.0,
            view: Pt::new(0.0, 0.0),
            cursor_inside: false,
            mods: Mods::default(),
            palette: false,
            hover_btn: None,
            hover_window: None,
            last_click: None,
            outcome: None,
            flash: None,
            dirty: true,
            started_selection: false,
            menu: None,
            menu_serial: 0,
            swallow_release: false,
            ann_version: 0,
            layer: None,
            prev: None,
            scratch: Vec::new(),
            shown: None,
            frame_time: Instant::now(),
            fade_until: None,
            live: false,
            live_idle: false,
            #[cfg(test)]
            clock: None,
        }
    }

    /// A markup layer over a running recording, `w` x `h` pixels (one
    /// monitor). The background is transparent, the area being recorded,
    /// `region`, is the fixed selection, and only tools that need no picture
    /// underneath are offered. It starts out only showing the markup.
    pub fn live(w: u32, h: u32, scale: f32, region: RectI, color: Color) -> Self {
        let shot = Shot {
            native: RectI::new(0, 0, w as i32, h as i32),
            w,
            h,
            px: vec![0; (w * h) as usize],
            scale,
            primary: true,
            name: String::new(),
        };
        let opts = Options {
            loupe: false,
            color,
            ..Options::default()
        };
        let shared = Shared {
            mode: Mode::Rect,
            kind: Kind::Snip,
            delay: 0,
        };
        let mut ov = Self::new(shot, &[], opts, shared);
        ov.sel = Some(Selection {
            rect: region
                .intersect(&RectI::new(0, 0, w as i32, h as i32))
                .to_f(),
            mask: None,
        });
        ov.tool = Tool::Pen;
        ov.live = true;
        ov.live_idle = true;
        ov
    }

    /// Live layer: take input and show the tools, or only show the markup.
    pub fn set_drawing(&mut self, on: bool) {
        if self.live_idle != on {
            return;
        }
        self.live_idle = !on;
        if !on {
            if !matches!(self.drag, Drag::None) {
                self.step_back();
            }
            self.drag = Drag::None;
            self.commit_text();
            self.palette = false;
            self.picked = None;
            self.hover_markup = None;
            self.hover_btn = None;
            self.menu = None;
            self.cursor_inside = false;
        }
        // While drawing, the recorded area gets an all but invisible tint:
        // a layered window lets clicks through where it is fully transparent.
        let tint = if on { 0x0100_0000 } else { 0 };
        if let Some(r) = self.sel.as_ref().map(|s| s.rect.round()) {
            let w = self.w as usize;
            for y in r.y..r.bottom() {
                let o = y as usize * w;
                self.px[o + r.x as usize..o + r.right() as usize].fill(tint);
            }
        }
        self.layer = None;
        self.prev = None;
        self.dirty = true;
    }

    /// Only the markup tools that need no picture underneath are offered:
    /// for recordings, and on the live layer over one.
    pub(super) fn live_tools_only(&self) -> bool {
        self.live || self.ui.kind == Kind::Record
    }

    /// Markup that can be carried over the live screen (not the kinds that
    /// show the frozen picture underneath).
    pub fn live_markup(&self) -> Vec<Annotation> {
        self.markup()
            .into_iter()
            .filter(|a| {
                !matches!(
                    a.shape,
                    Shape::Pixelate(_) | Shape::Blur(_) | Shape::Magnify { .. }
                )
            })
            .collect()
    }

    /// Start the live layer with markup drawn before the recording began.
    pub fn set_markup(&mut self, list: Vec<Annotation>) {
        self.annotations = list;
        self.picked = None;
        self.ann_version += 1;
        self.dirty = true;
    }

    pub fn is_drawing(&self) -> bool {
        self.live && !self.live_idle
    }

    /// Everything the live layer shows of the markup right now, including
    /// what is being drawn or typed, in this overlay's pixels.
    pub fn markup(&self) -> Vec<Annotation> {
        let mut all = self.annotations.clone();
        all.extend(self.draft.clone());
        if let Some(edit) = self
            .text_edit
            .as_ref()
            .filter(|e| !e.text.trim().is_empty())
        {
            all.push(self.text_annotation(edit.pos, edit.text.clone(), edit.tip));
        }
        all
    }

    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(t) = self.clock {
            return t;
        }
        Instant::now()
    }

    // ---- accessors used by the window layer -------------------------------

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    pub fn shared(&self) -> Shared {
        self.ui
    }

    pub fn set_shared(&mut self, s: Shared) {
        if self.ui != s {
            self.ui = s;
            self.dirty = true;
        }
    }

    pub fn has_selection(&self) -> bool {
        self.sel.is_some() || !matches!(self.drag, Drag::None | Drag::Button(_) | Drag::Pan { .. })
    }

    /// True once after this overlay began (or received) a selection, so the
    /// window layer can reset the overlays on other monitors.
    pub fn take_started_selection(&mut self) -> bool {
        std::mem::take(&mut self.started_selection)
    }

    pub fn take_outcome(&mut self) -> Option<Outcome> {
        self.outcome.take()
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn is_typing(&self) -> bool {
        self.text_edit.is_some()
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    pub fn annotation_count(&self) -> usize {
        self.annotations.len()
    }

    pub fn selection(&self) -> Option<RectI> {
        self.sel.as_ref().map(|s| s.rect.round())
    }

    /// When the overlay needs a redraw without input (transient messages,
    /// the next frame of a fade).
    pub fn next_wakeup(&self) -> Option<Instant> {
        let now = self.now();
        let frame = now + render::FRAME;
        let flash = self.flash.as_ref().map(|(_, t)| {
            let gone = *t + FLASH_TIME;
            let fade_out = gone - render::FADE_OUT;
            match self.opts.animate {
                true if now < fade_out => fade_out,
                true => frame.min(gone),
                false => gone,
            }
        });
        let fade = self.fade_until.map(|_| frame);
        let scan = self
            .qr_pending
            .as_ref()
            .map(|_| now + Duration::from_millis(32));
        flash.into_iter().chain(fade).chain(scan).min()
    }

    /// Once per frozen capture, after the first frame is visible.
    pub(crate) fn scan_qr(&mut self) {
        if self.ui.kind != Kind::Snip || self.sel.is_some() || self.opts.scroll {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.qr_pending = Some(rx);
        let (w, h) = (self.w as usize, self.h as usize);
        let pixels = self.px.clone();
        std::thread::spawn(move || {
            let codes = crate::ocr::detect_qr(w, h, |x, y| {
                let p = pixels[y * w + x];
                (((p >> 16 & 255) * 77 + (p >> 8 & 255) * 150 + (p & 255) * 29) >> 8) as u8
            });
            let _ = tx.send(codes);
        });
    }

    fn qr_targets(&self) -> impl Iterator<Item = (RectF, &str)> {
        let visible = self.sel.is_none()
            && self.ui.kind == Kind::Snip
            && self.ui.mode == Mode::Rect
            && self.patch.is_none();
        let (w, h) = (self.w as f32, self.h as f32);
        self.qr_codes
            .iter()
            .filter(move |_| visible)
            .map(move |code| {
                let r = code.bounds;
                (
                    RectF::new(r.x * w, r.y * h, r.w * w, r.h * h),
                    code.text.as_str(),
                )
            })
    }

    fn qr_at(&self, p: Pt) -> Option<&str> {
        self.qr_targets()
            .find(|(r, _)| r.contains(p))
            .map(|(_, text)| text)
    }

    pub fn tick(&mut self) {
        if let Some(rx) = &self.qr_pending {
            match rx.try_recv() {
                Ok(codes) => {
                    self.qr_pending = None;
                    self.qr_codes = codes;
                    self.dirty = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.qr_pending = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some((_, t)) = &self.flash {
            let age = self.now().saturating_duration_since(*t);
            if age >= FLASH_TIME {
                self.flash = None;
                self.dirty = true;
            } else if self.opts.animate && age >= FLASH_TIME - render::FADE_OUT {
                self.dirty = true;
            }
        }
        // Frames until the fades are over, and one more that shows them done;
        // a window that is not drawn meanwhile does not keep this going.
        if let Some(t) = self.fade_until {
            self.dirty = true;
            if self.now() >= t {
                self.fade_until = None;
            }
        }
    }

    fn bounds(&self) -> RectF {
        RectF::new(0.0, 0.0, self.w as f32, self.h as f32)
    }

    fn stroke_width(&self) -> f32 {
        theme::WIDTHS[self.width_idx] * self.scale
    }

    fn text_em(&self) -> f32 {
        (11.0 + theme::WIDTHS[self.width_idx] * 2.6) * self.scale
    }

    // ---- selection ---------------------------------------------------------

    /// Drop the selection and everything drawn on it.
    pub fn clear_selection(&mut self) {
        self.restore_patch();
        self.sel = None;
        self.annotations.clear();
        self.picked = None;
        self.hover_markup = None;
        self.ann_version += 1;
        self.undo.clear();
        self.redo.clear();
        self.nudging = false;
        self.draft = None;
        self.text_edit = None;
        self.drag = Drag::None;
        self.tool = Tool::Select;
        self.palette = false;
        self.dirty = true;
    }

    /// Select the whole monitor.
    pub fn select_all(&mut self) {
        self.set_selection(self.bounds(), None);
    }

    /// Select the window with this platform id, as if it had been clicked.
    /// False when it does not show on this monitor.
    pub fn select_window_id(&mut self, id: u64) -> bool {
        let Some(win) = self.windows.iter().copied().find(|w| w.id == id) else {
            return false;
        };
        self.select_window(win);
        true
    }

    fn set_selection(&mut self, rect: RectF, mask: Option<Mask>) {
        self.select(rect, mask, None);
    }

    /// Select a window. When other windows lie on top of it, the window is
    /// shown - and captured - on its own, as far as the platform can render
    /// it by itself.
    fn select_window(&mut self, win: Win) {
        self.select(win.rect.to_f(), None, Some(win));
    }

    fn select(&mut self, rect: RectF, mask: Option<Mask>, window: Option<Win>) {
        self.restore_patch();
        if let Some(win) = window {
            self.isolate(win);
        }
        self.annotations.clear();
        self.picked = None;
        self.hover_markup = None;
        self.ann_version += 1;
        self.undo.clear();
        self.redo.clear();
        self.nudging = false;
        self.tool = Tool::Select;
        self.sel = Some(Selection {
            rect: rect.intersect(&self.bounds()).round().to_f(),
            mask,
        });
        self.started_selection = true;
        self.dirty = true;
        if self.ui.kind == Kind::Snip && self.opts.scroll {
            if let Some(r) = self.selection() {
                self.outcome = Some(Outcome::Scroll(r));
            }
        } else if self.ui.kind == Kind::Snip && self.opts.quick_text {
            self.finish(Finish::ExtractText);
        } else if self.ui.kind == Kind::Snip && self.opts.quick_copy {
            self.finish(Finish::Copy);
        }
    }

    fn finish_lasso(&mut self, pts: Vec<Pt>) {
        if pts.len() < 3 {
            return;
        }
        let mut bb = RectF::new(pts[0].x, pts[0].y, 0.0, 0.0);
        for p in &pts {
            bb = bb.union(&RectF::new(p.x, p.y, 0.0, 0.0));
        }
        let rect = bb.intersect(&self.bounds()).round();
        if rect.w < 5 || rect.h < 5 {
            return;
        }
        // Rasterize the lasso once; coverage doubles as the output alpha.
        let mut tmp = vec![0u32; (rect.w * rect.h) as usize];
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(pts[0].x, pts[0].y);
        for p in &pts[1..] {
            pb.line_to(p.x, p.y);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            Canvas::new(&mut tmp, rect.w as u32, rect.h as u32)
                .with_offset(-rect.x as f32, -rect.y as f32)
                .fill_path(&path, Color::WHITE);
        }
        let a: Vec<u8> = tmp.iter().map(|p| (p >> 24) as u8).collect();
        if a.iter().all(|v| *v == 0) {
            return;
        }
        self.set_selection(rect.to_f(), Some(Mask { poly: pts, rect, a }));
    }

    fn handle_points(r: RectF) -> [(Handle, Pt); 8] {
        let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        [
            (Handle::Nw, Pt::new(x0, y0)),
            (Handle::N, Pt::new(cx, y0)),
            (Handle::Ne, Pt::new(x1, y0)),
            (Handle::E, Pt::new(x1, cy)),
            (Handle::Se, Pt::new(x1, y1)),
            (Handle::S, Pt::new(cx, y1)),
            (Handle::Sw, Pt::new(x0, y1)),
            (Handle::W, Pt::new(x0, cy)),
        ]
    }

    /// Whether the selection can currently be moved / resized.
    fn adjustable(&self) -> bool {
        match &self.sel {
            Some(s) => !self.live && s.mask.is_none() && self.tool == Tool::Select,
            None => false,
        }
    }

    /// The handle of the selection under the pointer.
    fn handle_at(&self) -> Option<Handle> {
        let sel = self.sel.as_ref()?;
        // A picked markup object shows its own handles instead.
        if !self.adjustable() || self.picked.is_some() {
            return None;
        }
        let p = self.mouse;
        let reach = 9.0 * self.scale;
        let r = self.rect_to_screen(sel.rect);
        if let Some((h, _)) = Self::handle_points(r)
            .into_iter()
            .find(|(_, hp)| hp.dist(p) <= reach)
        {
            return Some(h);
        }
        // Edges between the handles.
        let edge = 5.0 * self.scale;
        let in_x = p.x >= r.x && p.x <= r.right();
        let in_y = p.y >= r.y && p.y <= r.bottom();
        if in_x && (p.y - r.y).abs() <= edge {
            Some(Handle::N)
        } else if in_x && (p.y - r.bottom()).abs() <= edge {
            Some(Handle::S)
        } else if in_y && (p.x - r.x).abs() <= edge {
            Some(Handle::W)
        } else if in_y && (p.x - r.right()).abs() <= edge {
            Some(Handle::E)
        } else {
            None
        }
    }

    fn resized(&self, handle: Handle, orig: RectF, p: Pt) -> RectF {
        let b = self.bounds();
        let p = Pt::new(p.x.clamp(b.x, b.right()), p.y.clamp(b.y, b.bottom()));
        let (mut x0, mut y0, mut x1, mut y1) = (orig.x, orig.y, orig.right(), orig.bottom());
        match handle {
            Handle::N | Handle::Ne | Handle::Nw => y0 = p.y,
            Handle::S | Handle::Se | Handle::Sw => y1 = p.y,
            _ => {}
        }
        match handle {
            Handle::W | Handle::Nw | Handle::Sw => x0 = p.x,
            Handle::E | Handle::Ne | Handle::Se => x1 = p.x,
            _ => {}
        }
        RectF::from_points(Pt::new(x0, y0), Pt::new(x1, y1))
            .round()
            .to_f()
    }

    fn window_at(&self, p: Pt) -> Option<Win> {
        self.windows
            .iter()
            .copied()
            .find(|w| w.rect.contains(p.x as i32, p.y as i32))
    }

    /// Replace the screen pixels of a covered window with the window
    /// rendered on its own, so whatever lay on top of it disappears.
    fn isolate(&mut self, win: Win) {
        if !win.covered || self.ui.kind != Kind::Snip || win.full.w <= 0 || win.full.h <= 0 {
            return;
        }
        let rendered = self.opts.precaptured.as_ref().and_then(|c| c.get(win.id));
        let Some(img) = rendered.or_else(|| {
            let grab = self.opts.grab_window?;
            grab(win.id).map(Arc::new)
        }) else {
            return;
        };
        let r = win
            .rect
            .intersect(&RectI::new(0, 0, self.w as i32, self.h as i32));
        if r.is_empty() || img.w == 0 || img.h == 0 {
            return;
        }
        // Where the window did not draw (rounded corners), the screen shows
        // what lies behind it - unless another window lies there instead.
        let shadow = (16.0 * self.scale).round() as i32;
        let above: Vec<RectI> = self
            .windows
            .iter()
            .take_while(|w| w.id != win.id)
            .map(|w| {
                let r = w.rect;
                RectI::new(
                    r.x - shadow,
                    r.y - shadow,
                    r.w + 2 * shadow,
                    r.h + 2 * shadow,
                )
            })
            .collect();
        let iw = img.w as usize;
        let mut saved = Vec::with_capacity((r.w * r.h) as usize);
        for y in r.y..r.bottom() {
            let sy = ((y - win.full.y) as i64 * img.h as i64 / win.full.h as i64)
                .clamp(0, img.h as i64 - 1) as usize;
            let line = &img.px[sy * iw..(sy + 1) * iw];
            let row = y as usize * self.w as usize;
            for x in r.x..r.right() {
                let sx = ((x - win.full.x) as i64 * img.w as i64 / win.full.w as i64)
                    .clamp(0, img.w as i64 - 1) as usize;
                let dst = &mut self.px[row + x as usize];
                saved.push(*dst);
                let src = line[sx];
                let behind = if src >> 24 == 255 || !above.iter().any(|a| a.contains(x, y)) {
                    *dst
                } else {
                    // Square the corner off with the window's own edge.
                    drawn_inward(line, sx)
                };
                *dst = over(src, behind);
            }
        }
        self.patch = Some((r, saved));
        self.screenshot_changed();
    }

    /// `px` was changed in place: what earlier frames showed of it is stale.
    fn screenshot_changed(&mut self) {
        self.layer = None;
        self.prev = None;
        self.dirty = true;
    }

    /// Put back the screen pixels `isolate` replaced.
    fn restore_patch(&mut self) {
        let Some((r, saved)) = self.patch.take() else {
            return;
        };
        let w = r.w as usize;
        for (i, y) in (r.y..r.bottom()).enumerate() {
            let row = y as usize * self.w as usize + r.x as usize;
            self.px[row..row + w].copy_from_slice(&saved[i * w..(i + 1) * w]);
        }
        self.screenshot_changed();
    }

    // ---- history -----------------------------------------------------------

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            annotations: self.annotations.clone(),
            rect: self.sel.as_ref().map(|s| s.rect),
        }
    }

    fn restore(&mut self, snap: Snapshot) {
        self.annotations = snap.annotations;
        self.picked = None;
        self.hover_markup = None;
        self.ann_version += 1;
        if let (Some(rect), Some(sel)) = (snap.rect, &mut self.sel) {
            sel.rect = rect;
        }
        self.dirty = true;
    }

    /// Remember the current state before changing it.
    fn checkpoint(&mut self) {
        let snap = self.snapshot();
        self.push_undo(snap);
    }

    fn push_undo(&mut self, snap: Snapshot) {
        self.undo.push(snap);
        self.redo.clear();
        self.nudging = false;
        // Every change to the markup is preceded by a checkpoint.
        self.ann_version += 1;
    }

    pub fn undo(&mut self) {
        self.commit_text();
        self.nudging = false;
        if let Some(prev) = self.undo.pop() {
            let now = self.snapshot();
            self.redo.push(now);
            self.restore(prev);
        }
    }

    pub fn redo(&mut self) {
        self.nudging = false;
        if let Some(next) = self.redo.pop() {
            let now = self.snapshot();
            self.undo.push(now);
            self.restore(next);
        }
    }

    /// A finished move or resize of the selection becomes one undo step.
    fn record_adjustment(&mut self, orig: RectF) {
        if self.sel.as_ref().is_some_and(|s| s.rect != orig) {
            let snap = Snapshot {
                annotations: self.annotations.clone(),
                rect: Some(orig),
            };
            self.push_undo(snap);
        }
    }

    fn commit_text(&mut self) {
        if let Some(edit) = self.text_edit.take() {
            if !edit.text.trim().is_empty() {
                self.checkpoint();
                let a = self.text_annotation(edit.pos, edit.text, edit.tip);
                self.annotations.push(a);
                self.picked = Some(self.annotations.len() - 1);
            }
            self.dirty = true;
        }
    }

    /// Typed text as a markup object.
    fn text_annotation(&self, pos: Pt, text: String, tip: Option<Pt>) -> Annotation {
        let size = self.text_em();
        let shape = match tip {
            Some(tip) => Shape::Callout {
                tip,
                pos,
                text,
                size,
            },
            None => Shape::Text { pos, text, size },
        };
        Annotation {
            shape,
            color: self.color,
            width: self.stroke_width(),
        }
    }

    /// How much bigger a new magnifier shows things.
    fn magnify_zoom(&self) -> f32 {
        crate::annotate::MAGNIFY_ZOOM[self.width_idx]
    }

    /// The ring around a magnifier.
    fn lens_ring(&self) -> f32 {
        3.0 * self.scale
    }

    /// The radius of a new step marker.
    fn step_radius(&self) -> f32 {
        (9.0 + theme::WIDTHS[self.width_idx] * 1.6) * self.scale
    }

    /// Cover what the background search found. `boxes` are in pixels of
    /// the selection, as handed out with [`Outcome::Redact`].
    pub fn apply_redactions(&mut self, boxes: Result<Vec<RectF>, String>) {
        let Some(sel) = self.selection() else {
            return;
        };
        match boxes {
            Ok(boxes) if !boxes.is_empty() => {
                self.commit_text();
                self.checkpoint();
                let n = boxes.len();
                for b in boxes {
                    let r = RectF::new(b.x + sel.x as f32, b.y + sel.y as f32, b.w, b.h)
                        .intersect(&sel.to_f());
                    if !r.is_empty() {
                        self.annotations.push(Annotation {
                            shape: Shape::Fill(r),
                            color: Color::rgb(0x0B, 0x0B, 0x0D),
                            width: 0.0,
                        });
                    }
                }
                self.flash(if n == 1 {
                    "Covered 1 item".to_string()
                } else {
                    format!("Covered {n} items")
                });
            }
            Ok(_) => self.flash("Nothing personal found"),
            Err(e) => self.flash(e),
        }
    }

    // ---- output ------------------------------------------------------------

    fn finish(&mut self, kind: Finish) {
        self.commit_text();
        if self.live {
            return;
        }
        if let Some(img) = self.compose() {
            self.outcome = Some(Outcome::Finish(kind, img));
        }
    }

    /// Render the selection with all annotations to a standalone image.
    pub fn compose(&self) -> Option<Image> {
        let img = self.compose_with(true)?;
        Some(match self.opts.frame {
            Some((a, b)) => crate::output::frame(&img, a, b, self.scale),
            None => img,
        })
    }

    /// The selected pixels, with or without the markup.
    fn compose_with(&self, markup: bool) -> Option<Image> {
        let sel = self.sel.as_ref()?;
        let r = sel
            .rect
            .round()
            .intersect(&RectI::new(0, 0, self.w as i32, self.h as i32));
        if r.is_empty() {
            return None;
        }
        let (w, h) = (r.w as usize, r.h as usize);
        let mut out = Vec::with_capacity(w * h);
        for y in r.y..r.bottom() {
            let row = y as usize * self.w as usize;
            out.extend_from_slice(&self.px[row + r.x as usize..row + r.right() as usize]);
        }
        {
            let src = Source {
                px: &self.px,
                w: self.w,
                h: self.h,
            };
            let mut c =
                Canvas::new(&mut out, w as u32, h as u32).with_offset(-r.x as f32, -r.y as f32);
            for a in self.annotations.iter().filter(|_| markup) {
                a.draw(&mut c, &src, self.scale);
            }
            if let (Some((color, bw)), None, true) = (self.opts.border, &sel.mask, markup) {
                let bw = bw as f32;
                let inner =
                    RectF::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32).inflate(-bw / 2.0);
                c.stroke_rrect(inner, 0.0, bw, color);
            }
        }
        let mut rgba = Vec::with_capacity(w * h * 4);
        for (i, p) in out.iter().enumerate() {
            let a = match &sel.mask {
                Some(m) if m.rect == r => m.a[i],
                _ => 255,
            };
            rgba.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, a]);
        }
        Some(Image {
            w: w as u32,
            h: h as u32,
            rgba,
        })
    }

    // ---- input: pointer ----------------------------------------------------

    pub fn set_mods(&mut self, mods: Mods) {
        self.mods = mods;
    }

    /// Show or hide the pixel magnifier while selecting (tapping Alt toggles it).
    pub fn set_loupe(&mut self, on: bool) {
        if self.opts.loupe != on {
            self.opts.loupe = on;
            self.dirty = true;
        }
    }

    pub fn pointer_left(&mut self) {
        if self.cursor_inside {
            self.cursor_inside = false;
            self.hover_btn = None;
            self.hover_window = None;
            self.dirty = true;
        }
    }

    pub fn pointer_moved(&mut self, x: f32, y: f32) {
        let m = Pt::new(x, y);
        self.mouse = m;
        let p = self.to_image(m);
        self.cursor = p;
        self.cursor_inside = true;
        self.dirty = true;

        if self.menu.is_some() {
            let hover = self.menu_hit(m);
            if let Some(m) = &mut self.menu {
                m.hover = hover;
            }
            return;
        }

        let b = self.bounds();
        let clamped = Pt::new(p.x.clamp(b.x, b.right()), p.y.clamp(b.y, b.bottom()));
        match self.drag {
            Drag::None => {}
            Drag::Button(_) => {
                self.hover_btn = self.bars().hit(m);
                return;
            }
            Drag::Pan { grab, view } => {
                self.view = Pt::new(
                    view.x - (m.x - grab.x) / self.zoom,
                    view.y - (m.y - grab.y) / self.zoom,
                );
                self.view_changed();
                return;
            }
            Drag::MoveMarkup { .. } | Drag::ReshapeMarkup { .. } => {
                self.drag_markup(p);
                return;
            }
            Drag::NewRect { .. } => return,
            Drag::Lasso { ref mut pts } => {
                if pts.last().is_none_or(|l| l.dist(clamped) >= 1.5) {
                    pts.push(clamped);
                }
                return;
            }
            Drag::Move { grab, orig } => {
                let (dx, dy) = (p.x - grab.x, p.y - grab.y);
                let nx = (orig.x + dx).clamp(0.0, (b.w - orig.w).max(0.0));
                let ny = (orig.y + dy).clamp(0.0, (b.h - orig.h).max(0.0));
                let rect = RectF::new(nx.round(), ny.round(), orig.w, orig.h);
                if let Some(sel) = &mut self.sel {
                    sel.rect = rect;
                }
                return;
            }
            Drag::Resize { handle, orig } => {
                let rect = self.resized(handle, orig, p);
                if let Some(sel) = &mut self.sel {
                    sel.rect = rect;
                }
                return;
            }
            Drag::Draw { start } => {
                self.update_draft(start, p);
                return;
            }
            Drag::Erase { .. } => {
                self.erase_at(p);
                return;
            }
        }

        let bars = self.bars();
        self.hover_btn = bars.hit(m);
        self.hover_window = None;
        if self.sel.is_none() && self.ui.mode == Mode::Window && !bars.contains(m) {
            self.hover_window = self.window_at(p).map(|w| w.rect);
        }
        self.hover_markup = None;
        if self.tool == Tool::Select && !self.palette && !bars.contains(m) {
            self.hover_markup = self.markup_at(p);
        }
    }

    pub fn pointer_button(&mut self, button: Button, pressed: bool) {
        self.dirty = true;
        if self.menu.is_some() {
            match (button, pressed) {
                (Button::Left, true) => {
                    if !self.menu_contains(self.mouse) {
                        self.menu = None;
                        self.swallow_release = true;
                    }
                }
                (Button::Left, false) => {
                    if let Some(i) = self.menu_hit(self.mouse) {
                        self.run_menu(i);
                    }
                }
                (Button::Right, true) => self.context_click(),
                (Button::Right, false) | (Button::Middle, _) => {}
            }
            return;
        }
        match (button, pressed) {
            (Button::Middle, true) => {
                if self.zoom > 1.0 && matches!(self.drag, Drag::None) {
                    self.drag = Drag::Pan {
                        grab: self.mouse,
                        view: self.view,
                    };
                }
            }
            (Button::Middle, false) => {
                if matches!(self.drag, Drag::Pan { .. }) {
                    self.drag = Drag::None;
                }
            }
            (Button::Left, true) => self.press(),
            (Button::Left, false) => {
                if !std::mem::take(&mut self.swallow_release) {
                    self.release()
                }
            }
            // Right click cancels a drag in progress, otherwise opens the menu.
            (Button::Right, true) if !matches!(self.drag, Drag::None) => self.step_back(),
            // The live layer has no menu: nothing in it applies.
            (Button::Right, true) if self.live => {}
            (Button::Right, true) => self.context_click(),
            (Button::Right, false) => {}
        }
    }

    fn press(&mut self) {
        let p = self.cursor;
        let bars = self.bars();
        if let Some(btn) = bars.hit(self.mouse) {
            if self.btn_enabled(btn) {
                self.drag = Drag::Button(btn);
            }
            return;
        }
        if bars.contains(self.mouse) {
            return;
        }
        // A run of arrow keys ends here.
        self.nudging = false;
        if std::mem::take(&mut self.palette) {
            // A click next to the open palette only closes it.
            self.swallow_release = true;
            return;
        }
        self.commit_text();
        if self.sel.is_none() {
            self.press_selecting(p);
        } else {
            self.press_editing(p);
        }
    }

    fn press_selecting(&mut self, p: Pt) {
        match self.ui.mode {
            Mode::Rect => {
                self.drag = Drag::NewRect { start: p };
                self.started_selection = true;
            }
            Mode::Freeform => {
                self.drag = Drag::Lasso { pts: vec![p] };
                self.started_selection = true;
            }
            Mode::Window => match self.window_at(p) {
                Some(win) => self.select_window(win),
                None => self.select_all(),
            },
            Mode::Fullscreen => self.select_all(),
        }
    }

    fn is_double_click(&mut self, p: Pt) -> bool {
        let now = Instant::now();
        let reach = self.ui_px(5.0);
        let hit = self
            .last_click
            .is_some_and(|(t, lp)| now.duration_since(t) <= DOUBLE_CLICK && lp.dist(p) <= reach);
        self.last_click = if hit { None } else { Some((now, p)) };
        hit
    }

    fn press_editing(&mut self, p: Pt) {
        let Some(sel) = self.sel.as_ref().map(|s| s.rect) else {
            return;
        };
        let inside = sel.contains(p);

        if self.press_markup(p, inside) {
            return;
        }

        if self.adjustable() {
            if let Some(handle) = self.handle_at() {
                self.drag = Drag::Resize { handle, orig: sel };
                return;
            }
            if inside {
                if self.is_double_click(p) {
                    self.confirm();
                } else {
                    self.drag = Drag::Move { grab: p, orig: sel };
                }
                return;
            }
        } else if self.tool == Tool::Select && inside {
            if self.is_double_click(p) {
                self.confirm();
            }
            return;
        }

        if !inside {
            // Clicking outside starts over, unless that would discard markup
            // (or the area is being recorded).
            if !self.live
                && self.annotations.is_empty()
                && (self.tool == Tool::Select || self.ui.kind == Kind::Record)
            {
                self.clear_selection();
                self.press_selecting(p);
            }
            return;
        }

        match self.tool {
            Tool::Select => {}
            Tool::Pen | Tool::Highlighter => {
                self.draft = Some(Annotation {
                    shape: Shape::Stroke {
                        pts: vec![p],
                        highlighter: self.tool == Tool::Highlighter,
                    },
                    color: self.color,
                    width: self.stroke_width(),
                });
                self.drag = Drag::Draw { start: p };
            }
            Tool::Line
            | Tool::Arrow
            | Tool::Rect
            | Tool::Ellipse
            | Tool::Pixelate
            | Tool::Blur
            | Tool::Magnify
            | Tool::Measure
            | Tool::Callout => {
                self.drag = Drag::Draw { start: p };
            }
            Tool::Step => {
                let n = self
                    .annotations
                    .iter()
                    .filter_map(|a| match a.shape {
                        Shape::Step { n, .. } => Some(n),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(0)
                    + 1;
                self.checkpoint();
                self.annotations.push(Annotation {
                    shape: Shape::Step {
                        at: p,
                        n,
                        r: self.step_radius(),
                    },
                    color: self.color,
                    width: self.stroke_width(),
                });
                self.picked = Some(self.annotations.len() - 1);
            }
            Tool::Text => {
                let m = crate::gfx::text::ui().metrics(self.text_em());
                // Place the caret so the click lands on the text's mid-line.
                self.text_edit = Some(TextEdit {
                    pos: Pt::new(p.x, p.y - m.line_height / 2.0),
                    text: String::new(),
                    tip: None,
                });
            }
            Tool::Eraser => {
                self.drag = Drag::Erase {
                    checkpointed: false,
                };
                self.erase_at(p);
            }
            Tool::Pipette => self.pick_color(p),
        }
    }

    fn release(&mut self) {
        let p = self.cursor;
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::None | Drag::Erase { .. } | Drag::Pan { .. } => {}
            Drag::Move { orig, .. } | Drag::Resize { orig, .. } => self.record_adjustment(orig),
            Drag::MoveMarkup { orig, before, .. } | Drag::ReshapeMarkup { orig, before, .. } => {
                if self.picked.and_then(|i| self.annotations.get(i)) != Some(&orig) {
                    self.push_undo(before);
                }
            }
            Drag::Button(btn) => {
                let m = self.mouse;
                if self.bars().hit(m) == Some(btn) {
                    self.activate(btn);
                }
                self.hover_btn = self.bars().hit(m);
            }
            Drag::NewRect { start } => {
                let rect = RectF::from_points(start, p).intersect(&self.bounds());
                if rect.w >= 3.0 && rect.h >= 3.0 {
                    self.set_selection(rect, None);
                } else if start.dist(p) < 3.0 {
                    if let Some(text) = self.qr_at(start) {
                        self.outcome = Some(Outcome::CopyQr(text.to_owned()));
                    }
                }
            }
            Drag::Lasso { mut pts } => {
                let b = self.bounds();
                pts.push(Pt::new(
                    p.x.clamp(b.x, b.right()),
                    p.y.clamp(b.y, b.bottom()),
                ));
                self.finish_lasso(pts);
            }
            Drag::Draw { start } => {
                if self.tool == Tool::Callout {
                    self.draft = None;
                    // A plain click puts the bubble up and to the right.
                    let pos = if start.dist(p) < self.ui_px(8.0) {
                        Pt::new(start.x + self.ui_px(28.0), start.y - self.ui_px(56.0))
                    } else {
                        p
                    };
                    let m = crate::gfx::text::ui().metrics(self.text_em());
                    self.text_edit = Some(TextEdit {
                        pos: Pt::new(pos.x, pos.y - m.line_height / 2.0),
                        text: String::new(),
                        tip: Some(start),
                    });
                    return;
                }
                if let Some(d) = self.draft.take() {
                    let keep = match &d.shape {
                        Shape::Stroke { .. } => true,
                        Shape::Line { a, b, .. } | Shape::Measure { a, b, .. } => a.dist(*b) >= 3.0,
                        Shape::Rect(r)
                        | Shape::Ellipse(r)
                        | Shape::Pixelate(r)
                        | Shape::Blur(r)
                        | Shape::Fill(r)
                        | Shape::Magnify { r, .. } => r.w >= 3.0 && r.h >= 3.0,
                        Shape::Text { .. } | Shape::Step { .. } | Shape::Callout { .. } => true,
                    };
                    if keep {
                        self.checkpoint();
                        // Shapes stay picked so they can be adjusted at once;
                        // freehand ink does not, so the next stroke can start
                        // right on top of it.
                        let pick = !matches!(d.shape, Shape::Stroke { .. });
                        self.annotations.push(d);
                        if pick {
                            self.picked = Some(self.annotations.len() - 1);
                        }
                    }
                }
            }
        }
    }

    fn update_draft(&mut self, start: Pt, p: Pt) {
        let shift = self.mods.shift;
        let (color, width) = (self.color, self.stroke_width());
        let square = |a: Pt, b: Pt| -> RectF {
            if !shift {
                return RectF::from_points(a, b);
            }
            let side = (b.x - a.x).abs().max((b.y - a.y).abs());
            let c = Pt::new(
                a.x + side * (b.x - a.x).signum(),
                a.y + side * (b.y - a.y).signum(),
            );
            RectF::from_points(a, c)
        };
        match self.tool {
            Tool::Pen | Tool::Highlighter => {
                if let Some(Annotation {
                    shape: Shape::Stroke { pts, .. },
                    ..
                }) = &mut self.draft
                {
                    if shift {
                        // Straight, axis-aligned stroke: ideal for underlining.
                        let end = if (p.x - start.x).abs() >= (p.y - start.y).abs() {
                            Pt::new(p.x, start.y)
                        } else {
                            Pt::new(start.x, p.y)
                        };
                        *pts = vec![start, end];
                    } else if pts.last().is_none_or(|l| l.dist(p) >= 1.0) {
                        pts.push(p);
                    }
                }
            }
            Tool::Line | Tool::Arrow => {
                let b = if shift { snap_angle(start, p) } else { p };
                self.draft = Some(Annotation {
                    shape: Shape::Line {
                        a: start,
                        b,
                        arrow: self.tool == Tool::Arrow,
                    },
                    color,
                    width,
                });
            }
            Tool::Rect => {
                self.draft = Some(Annotation {
                    shape: Shape::Rect(square(start, p)),
                    color,
                    width,
                })
            }
            Tool::Ellipse => {
                self.draft = Some(Annotation {
                    shape: Shape::Ellipse(square(start, p)),
                    color,
                    width,
                })
            }
            Tool::Pixelate => {
                self.draft = Some(Annotation {
                    shape: Shape::Pixelate(square(start, p)),
                    color,
                    width,
                })
            }
            Tool::Blur => {
                self.draft = Some(Annotation {
                    shape: Shape::Blur(square(start, p)),
                    color,
                    width,
                })
            }
            Tool::Magnify => {
                // Round unless Shift is held: then any oval.
                let r = if shift {
                    RectF::from_points(start, p)
                } else {
                    let side = (p.x - start.x).abs().max((p.y - start.y).abs());
                    RectF::from_points(
                        start,
                        Pt::new(
                            start.x + side * (p.x - start.x).signum(),
                            start.y + side * (p.y - start.y).signum(),
                        ),
                    )
                };
                self.draft = Some(Annotation {
                    shape: Shape::Magnify {
                        r,
                        zoom: self.magnify_zoom(),
                    },
                    color,
                    width: self.lens_ring(),
                })
            }
            Tool::Measure => {
                let b = if shift { snap_angle(start, p) } else { p };
                self.draft = Some(Annotation {
                    shape: Shape::Measure {
                        a: start,
                        b,
                        size: 11.5 * self.scale,
                    },
                    color,
                    width: (width * 0.5).max(1.5 * self.scale),
                })
            }
            Tool::Callout => {
                // Preview the tail while choosing where the bubble goes.
                self.draft = Some(Annotation {
                    shape: Shape::Line {
                        a: p,
                        b: start,
                        arrow: false,
                    },
                    color,
                    width: 2.0 * self.scale,
                })
            }
            _ => {}
        }
    }

    fn erase_at(&mut self, p: Pt) {
        let tol = self.ui_px(6.0);
        if let Some(i) = self.annotations.iter().rposition(|a| a.hit(p, tol)) {
            if let Drag::Erase { checkpointed } = &mut self.drag {
                if !*checkpointed {
                    *checkpointed = true;
                    self.checkpoint();
                }
            }
            self.annotations.remove(i);
            self.picked = None;
            self.hover_markup = None;
            self.ann_version += 1;
        }
    }

    fn pick_color(&mut self, p: Pt) {
        let (x, y) = (p.x as i32, p.y as i32);
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let c = Color::from_u32(self.px[(y as u32 * self.w + x as u32) as usize]);
        self.color = c;
        let text = c.format(&self.opts.color_format);
        self.flash = Some((format!("Copied {text}"), Instant::now()));
        self.outcome = Some(Outcome::CopyText(text));
    }

    /// Show a short message at the top of the overlay.
    pub fn flash(&mut self, msg: impl Into<String>) {
        self.flash = Some((msg.into(), Instant::now()));
        self.dirty = true;
    }

    pub fn scroll(&mut self, dy: f32) {
        if dy == 0.0 {
            return;
        }
        if self.mods.ctrl {
            // Ctrl + wheel zooms in and out around the pointer.
            let at = self.mouse;
            self.zoom_by(WHEEL_ZOOM.powf(dy.clamp(-3.0, 3.0)), at);
            return;
        }
        if self.hover_btn.is_none() && self.zoom > 1.0 {
            // Zoomed in, the wheel scrolls the view (Shift: sideways).
            let step = 90.0 * self.scale / self.zoom * dy;
            if self.mods.shift {
                self.view.x -= step;
            } else {
                self.view.y -= step;
            }
            self.view_changed();
            return;
        }
        if self.hover_btn == Some(Btn::Delay) {
            const STEPS: [u32; menu::DELAY_STEPS.len()] = menu::DELAY_STEPS;
            let i = STEPS.iter().position(|s| *s >= self.ui.delay).unwrap_or(0);
            let n = if dy > 0.0 {
                (i + 1) % STEPS.len()
            } else {
                (i + STEPS.len() - 1) % STEPS.len()
            };
            self.ui.delay = STEPS[n];
            self.dirty = true;
        } else if self.sel.is_some() && self.tool.has_style() {
            let max = theme::WIDTHS.len() - 1;
            self.width_idx = if dy > 0.0 {
                (self.width_idx + 1).min(max)
            } else {
                self.width_idx.saturating_sub(1)
            };
            self.dirty = true;
        }
    }

    // ---- input: keyboard ---------------------------------------------------

    /// Esc: undo one level of state, closing at the outermost.
    fn step_back(&mut self) {
        if !matches!(self.drag, Drag::None) {
            // Cancel the drag: a moved or resized selection or object goes back.
            match std::mem::replace(&mut self.drag, Drag::None) {
                Drag::Move { orig, .. } | Drag::Resize { orig, .. } => {
                    if let Some(sel) = &mut self.sel {
                        sel.rect = orig;
                    }
                }
                Drag::MoveMarkup { orig, .. } | Drag::ReshapeMarkup { orig, .. } => {
                    if let Some(a) = self.picked.and_then(|i| self.annotations.get_mut(i)) {
                        *a = orig;
                        self.ann_version += 1;
                    }
                }
                _ => {}
            }
            self.draft = None;
        } else if self.text_edit.is_some() {
            self.commit_text();
        } else if self.palette {
            self.palette = false;
        } else if self.picked.is_some() {
            self.picked = None;
        } else if self.sel.is_some() && !self.live {
            self.clear_selection();
        } else {
            self.outcome = Some(Outcome::Cancel);
        }
    }

    /// Enter / double click: the primary action for the current state.
    fn confirm(&mut self) {
        if self.sel.is_none() {
            return;
        }
        if self.live {
            // Enter ends drawing on the live layer.
            self.commit_text();
            self.outcome = Some(Outcome::Cancel);
            return;
        }
        match self.ui.kind {
            Kind::Snip => self.finish(Finish::Copy),
            Kind::Record => {
                self.commit_text();
                if let Some(r) = self.selection() {
                    self.outcome = Some(Outcome::Record(r));
                }
            }
        }
    }

    pub fn text_input(&mut self, s: &str) {
        if let Some(edit) = &mut self.text_edit {
            edit.text.extend(s.chars().filter(|c| !c.is_control()));
            self.dirty = true;
        }
    }

    pub fn key(&mut self, key: Key) {
        self.dirty = true;
        if let Some(menu) = &mut self.menu {
            let n = menu.items.len();
            let step = |from: Option<usize>, fwd: bool| {
                let mut i = from.unwrap_or(if fwd { n - 1 } else { 0 });
                for _ in 0..n {
                    i = if fwd { (i + 1) % n } else { (i + n - 1) % n };
                    if menu.items[i].is_some() {
                        return Some(i);
                    }
                }
                None
            };
            match key {
                Key::Down => menu.hover = step(menu.hover, true),
                Key::Up => menu.hover = step(menu.hover, false),
                Key::Enter => {
                    if let Some(i) = menu.hover {
                        self.run_menu(i);
                    }
                }
                _ => self.menu = None,
            }
            return;
        }
        if self.text_edit.is_some() {
            match key {
                Key::Escape => self.commit_text(),
                Key::Enter if self.mods.shift => {
                    if let Some(e) = &mut self.text_edit {
                        e.text.push('\n');
                    }
                }
                Key::Enter => self.commit_text(),
                Key::Backspace => {
                    if let Some(e) = &mut self.text_edit {
                        e.text.pop();
                    }
                }
                Key::Char(c) if self.mods.ctrl => self.ctrl_shortcut(c),
                _ => {}
            }
            return;
        }
        match key {
            Key::Escape => self.step_back(),
            Key::Enter => self.confirm(),
            Key::Char(c) if self.mods.ctrl => self.ctrl_shortcut(c),
            Key::Char(c) => self.plain_shortcut(c.to_ascii_lowercase()),
            Key::Left | Key::Right | Key::Up | Key::Down if self.picked.is_some() => {
                self.nudge_markup(key)
            }
            Key::Left | Key::Right | Key::Up | Key::Down => self.nudge(key),
            Key::Backspace | Key::Delete => self.delete_markup(),
        }
    }

    fn ctrl_shortcut(&mut self, c: char) {
        let c = c.to_ascii_lowercase();
        if self.live && !matches!(c, 'z' | 'y' | 'd') {
            return;
        }
        match c {
            'c' => self.confirm(),
            's' if self.sel.is_some() && self.ui.kind == Kind::Snip => self.finish(Finish::SaveAs),
            't' if self.sel.is_some() && self.ui.kind == Kind::Snip => self.finish(Finish::Pin),
            'u' if self.sel.is_some() && self.ui.kind == Kind::Snip => self.finish(Finish::Upload),
            'z' if self.mods.shift => self.redo(),
            'z' => self.undo(),
            'y' => self.redo(),
            'd' => self.duplicate_markup(),
            '+' | '=' => self.zoom_step(true),
            '-' => self.zoom_step(false),
            '0' => self.reset_zoom(),
            'a' => {
                self.clear_selection();
                self.select_all();
            }
            _ => {}
        }
    }

    fn plain_shortcut(&mut self, c: char) {
        // Z zooms in where the pointer is, Shift+Z zooms back out.
        if c == 'z' && !self.live {
            self.zoom_step(!self.mods.shift);
            return;
        }
        if self.sel.is_none() {
            let mode = match c {
                'r' => Mode::Rect,
                'f' if self.ui.kind == Kind::Snip => Mode::Freeform,
                'w' => Mode::Window,
                'm' => Mode::Fullscreen,
                _ => return,
            };
            self.activate(Btn::Mode(mode));
            return;
        }
        // Tools that need the picture underneath: a recording shows the
        // live screen instead.
        if self.live_tools_only() && matches!(c, 'b' | 'g' | 'u' | 'i' | 'c' | 'f') {
            return;
        }
        let tool = match c {
            'v' | 's' => Tool::Select,
            'p' => Tool::Pen,
            'h' => Tool::Highlighter,
            'l' => Tool::Line,
            'a' => Tool::Arrow,
            'r' => Tool::Rect,
            'e' | 'o' => Tool::Ellipse,
            't' => Tool::Text,
            'b' => Tool::Pixelate,
            'g' => Tool::Blur,
            'u' => Tool::Magnify,
            'k' => Tool::Callout,
            'n' => Tool::Step,
            'm' => Tool::Measure,
            'x' => Tool::Eraser,
            'i' | 'c' => Tool::Pipette,
            'f' => {
                self.activate(Btn::Frame);
                return;
            }
            _ => return,
        };
        self.set_tool(tool);
    }

    fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.palette = false;
        if matches!(tool, Tool::Eraser | Tool::Pipette) {
            self.picked = None;
        }
        if tool != Tool::Select {
            self.hover_markup = None;
        }
    }

    fn nudge(&mut self, key: Key) {
        if !self.adjustable() {
            return;
        }
        let step = if self.mods.shift { 10.0 } else { 1.0 };
        let (dx, dy) = match key {
            Key::Left => (-step, 0.0),
            Key::Right => (step, 0.0),
            Key::Up => (0.0, -step),
            _ => (0.0, step),
        };
        let b = self.bounds();
        let Some(r) = self.sel.as_ref().map(|s| s.rect) else {
            return;
        };
        let moved = if self.mods.ctrl {
            // Grow / shrink from the bottom-right corner.
            RectF::new(
                r.x,
                r.y,
                (r.w + dx).clamp(1.0, b.w - r.x),
                (r.h + dy).clamp(1.0, b.h - r.y),
            )
        } else {
            RectF::new(
                (r.x + dx).clamp(0.0, b.w - r.w),
                (r.y + dy).clamp(0.0, b.h - r.h),
                r.w,
                r.h,
            )
        };
        if moved == r {
            return;
        }
        // Holding an arrow key repeats it; the whole run is one undo step.
        if !self.nudging {
            self.checkpoint();
            self.nudging = true;
        }
        if let Some(sel) = &mut self.sel {
            sel.rect = moved;
        }
    }

    // ---- zoom --------------------------------------------------------------

    /// Window pixels to screenshot pixels.
    fn to_image(&self, p: Pt) -> Pt {
        Pt::new(self.view.x + p.x / self.zoom, self.view.y + p.y / self.zoom)
    }

    /// Screenshot pixels to window pixels.
    pub(super) fn to_screen(&self, p: Pt) -> Pt {
        Pt::new(
            (p.x - self.view.x) * self.zoom,
            (p.y - self.view.y) * self.zoom,
        )
    }

    pub(super) fn rect_to_screen(&self, r: RectF) -> RectF {
        let o = self.to_screen(Pt::new(r.x, r.y));
        RectF::new(o.x, o.y, r.w * self.zoom, r.h * self.zoom)
    }

    /// `v` UI pixels measured in screenshot pixels.
    fn ui_px(&self, v: f32) -> f32 {
        v * self.scale / self.zoom
    }

    /// How far the screenshot is magnified (1 when it is not).
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Magnify by `factor`, keeping the screenshot pixel under `at`
    /// (window pixels) where it is.
    pub fn zoom_by(&mut self, factor: f32, at: Pt) {
        if self.live {
            return;
        }
        let old = self.zoom;
        let mut z = (old * factor).clamp(1.0, MAX_ZOOM);
        if z < 1.02 {
            z = 1.0;
        }
        if z == old {
            return;
        }
        let fixed = self.to_image(at);
        self.zoom = z;
        self.view = Pt::new(fixed.x - at.x / z, fixed.y - at.y / z);
        self.view_changed();
    }

    /// One step in or out, around the pointer (or the middle of the screen).
    fn zoom_step(&mut self, zoom_in: bool) {
        let at = if self.cursor_inside {
            self.mouse
        } else {
            Pt::new(self.w as f32 / 2.0, self.h as f32 / 2.0)
        };
        self.zoom_by(if zoom_in { KEY_ZOOM } else { 1.0 / KEY_ZOOM }, at);
    }

    /// Back to the screenshot at its actual size.
    pub fn reset_zoom(&mut self) {
        if self.zoom != 1.0 {
            self.zoom = 1.0;
            self.view_changed();
        }
    }

    /// Keep the view on the screenshot after it moved or changed its zoom.
    fn view_changed(&mut self) {
        if self.zoom <= 1.0 {
            self.zoom = 1.0;
            self.view = Pt::new(0.0, 0.0);
        } else {
            let (vw, vh) = (self.w as f32 / self.zoom, self.h as f32 / self.zoom);
            self.view = Pt::new(
                self.view.x.clamp(0.0, (self.w as f32 - vw).max(0.0)),
                self.view.y.clamp(0.0, (self.h as f32 - vh).max(0.0)),
            );
        }
        self.cursor = self.to_image(self.mouse);
        self.prev = None;
        self.dirty = true;
    }

    // ---- picked markup -----------------------------------------------------

    /// The topmost markup object under `p` (screenshot pixels).
    fn markup_at(&self, p: Pt) -> Option<usize> {
        if !self.sel.as_ref().is_some_and(|s| s.rect.contains(p)) {
            return None;
        }
        let tol = self.ui_px(5.0);
        self.annotations.iter().rposition(|a| a.hit(p, tol))
    }

    fn picked_markup(&self) -> Option<&Annotation> {
        self.picked.and_then(|i| self.annotations.get(i))
    }

    /// The handle of the picked object under the pointer.
    fn grip_at(&self, a: &Annotation) -> Option<Grip> {
        let reach = 7.0 * self.scale;
        a.grips()
            .into_iter()
            .map(|(g, q)| (g, self.to_screen(q).dist(self.mouse)))
            .filter(|(_, d)| *d <= reach)
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(g, _)| g)
    }

    /// Whether a press at `p` grabs the picked object itself. The select
    /// tool grabs it anywhere in its box, the other tools only on its ink,
    /// so they can still start drawing inside a picked rectangle.
    fn on_picked_body(&self, a: &Annotation, p: Pt, inside: bool) -> bool {
        let tol = self.ui_px(5.0);
        inside
            && (a.hit(p, tol)
                || (self.tool == Tool::Select
                    && a.ends().is_none()
                    && a.frame().inflate(tol).contains(p)))
    }

    /// The tools that act on markup rather than draw it.
    fn edits_markup(&self) -> bool {
        !matches!(self.tool, Tool::Eraser | Tool::Pipette)
    }

    /// A press that picks, moves or reshapes markup. False when it did
    /// none of these (and the press does what it did before).
    fn press_markup(&mut self, p: Pt, inside: bool) -> bool {
        if !self.edits_markup() {
            return false;
        }
        if let Some(a) = self.picked_markup().cloned() {
            if let Some(grip) = self.grip_at(&a) {
                self.drag = Drag::ReshapeMarkup {
                    grip,
                    orig: a,
                    before: self.snapshot(),
                };
                return true;
            }
            if self.on_picked_body(&a, p, inside) {
                self.drag = Drag::MoveMarkup {
                    grab: p,
                    orig: a,
                    before: self.snapshot(),
                };
                return true;
            }
        }
        if self.tool == Tool::Select {
            if let Some(i) = self.markup_at(p) {
                self.picked = Some(i);
                self.drag = Drag::MoveMarkup {
                    grab: p,
                    orig: self.annotations[i].clone(),
                    before: self.snapshot(),
                };
                return true;
            }
        }
        self.picked = None;
        false
    }

    /// Follow the pointer while moving or reshaping the picked object.
    fn drag_markup(&mut self, p: Pt) {
        let Some(i) = self.picked else {
            return;
        };
        let shift = self.mods.shift;
        let new = match &self.drag {
            Drag::MoveMarkup { grab, orig, .. } => {
                let (mut dx, mut dy) = (p.x - grab.x, p.y - grab.y);
                // Shift keeps the move straight.
                if shift {
                    if dx.abs() >= dy.abs() {
                        dy = 0.0;
                    } else {
                        dx = 0.0;
                    }
                }
                let mut a = orig.clone();
                a.translate(dx.round(), dy.round());
                a
            }
            Drag::ReshapeMarkup { grip, orig, .. } => {
                // Shift snaps a line to 45 degree steps, a box to its ratio.
                let q = match (grip, orig.ends()) {
                    (Grip::A, Some((_, b))) if shift => snap_angle(b, p),
                    (Grip::B, Some((a, _))) if shift => snap_angle(a, p),
                    _ => p,
                };
                orig.with_grip(*grip, q, shift)
            }
            _ => return,
        };
        if let Some(slot) = self.annotations.get_mut(i) {
            if *slot != new {
                *slot = new;
                self.ann_version += 1;
            }
        }
    }

    /// The pointer over markup: what a press there would do.
    fn markup_cursor(&self, inside: bool) -> Option<CursorKind> {
        if !self.edits_markup() {
            return None;
        }
        if let Some(a) = self.picked_markup() {
            if let Some(g) = self.grip_at(a) {
                return Some(grip_cursor(g));
            }
            if self.on_picked_body(a, self.cursor, inside) {
                return Some(CursorKind::Move);
            }
        }
        (self.tool == Tool::Select && self.hover_markup.is_some()).then_some(CursorKind::Move)
    }

    /// Change the picked object, as one undo step.
    fn edit_markup(&mut self, edit: impl FnOnce(&mut Vec<Annotation>, usize) -> Option<usize>) {
        let Some(i) = self.picked.filter(|i| *i < self.annotations.len()) else {
            return;
        };
        let before = self.snapshot();
        let mut list = self.annotations.clone();
        let picked = edit(&mut list, i);
        if list != self.annotations {
            self.push_undo(before);
            self.annotations = list;
            self.ann_version += 1;
        }
        self.picked = picked;
        self.hover_markup = None;
        self.dirty = true;
    }

    /// Del: remove the picked object.
    pub fn delete_markup(&mut self) {
        self.edit_markup(|list, i| {
            list.remove(i);
            None
        });
    }

    /// Ctrl+D: a copy of the picked object, a little offset, picked instead.
    fn duplicate_markup(&mut self) {
        let off = (12.0 * self.scale).round();
        self.edit_markup(|list, i| {
            let mut copy = list[i].clone();
            copy.translate(off, off);
            list.push(copy);
            Some(list.len() - 1)
        });
    }

    fn markup_to_front(&mut self) {
        self.edit_markup(|list, i| {
            let a = list.remove(i);
            list.push(a);
            Some(list.len() - 1)
        });
    }

    fn markup_to_back(&mut self) {
        self.edit_markup(|list, i| {
            let a = list.remove(i);
            list.insert(0, a);
            Some(0)
        });
    }

    /// Give the picked object the current colour, or the current size.
    fn restyle_markup(&mut self, color: bool) {
        if !self.picked_markup().is_some_and(|a| a.has_style()) {
            return;
        }
        let (c, sw, em, r, zoom) = (
            self.color,
            self.stroke_width(),
            self.text_em(),
            self.step_radius(),
            self.magnify_zoom(),
        );
        let scale = self.scale;
        self.edit_markup(|list, i| {
            let a = &mut list[i];
            if color {
                a.color = c;
            } else {
                match &mut a.shape {
                    Shape::Text { size, .. } | Shape::Callout { size, .. } => *size = em,
                    Shape::Step { r: radius, .. } => *radius = r,
                    Shape::Magnify { zoom: z, .. } => *z = zoom,
                    Shape::Measure { .. } => a.width = (sw * 0.5).max(1.5 * scale),
                    _ => a.width = sw,
                }
            }
            Some(i)
        });
    }

    /// Arrow keys move the picked object; a run of them is one undo step.
    fn nudge_markup(&mut self, key: Key) {
        let Some(i) = self.picked.filter(|i| *i < self.annotations.len()) else {
            return;
        };
        let step = if self.mods.shift { 10.0 } else { 1.0 };
        let (dx, dy) = match key {
            Key::Left => (-step, 0.0),
            Key::Right => (step, 0.0),
            Key::Up => (0.0, -step),
            _ => (0.0, step),
        };
        if !self.nudging {
            self.checkpoint();
            self.nudging = true;
        }
        self.annotations[i].translate(dx, dy);
        self.ann_version += 1;
    }

    // ---- buttons -----------------------------------------------------------

    fn btn_enabled(&self, btn: Btn) -> bool {
        match btn {
            Btn::Undo => !self.undo.is_empty() || self.text_edit.is_some(),
            Btn::Clear => !self.annotations.is_empty() || self.text_edit.is_some(),
            Btn::Redo => !self.redo.is_empty(),
            Btn::Mode(Mode::Freeform) => self.ui.kind == Kind::Snip,
            _ => true,
        }
    }

    fn btn_active(&self, btn: Btn) -> bool {
        match btn {
            Btn::Kind(k) => self.ui.kind == k,
            Btn::Mode(m) => self.ui.mode == m,
            Btn::Tool(t) => self.tool == t,
            Btn::Color(i) => theme::PALETTE[i as usize] == self.color,
            Btn::Frame => self.opts.frame.is_some(),
            Btn::Tools => self.palette,
            Btn::Width(i) => self.width_idx == i as usize,
            _ => false,
        }
    }

    /// Run a button's action (public so shortcuts and tests share one path).
    pub fn activate(&mut self, btn: Btn) {
        if !self.btn_enabled(btn) {
            return;
        }
        self.dirty = true;
        match btn {
            Btn::Kind(k) => {
                if k == Kind::Record {
                    // Recordings show the live screen, not an isolated window.
                    self.restore_patch();
                    if matches!(
                        self.tool,
                        Tool::Pixelate | Tool::Blur | Tool::Magnify | Tool::Pipette
                    ) {
                        self.tool = Tool::Select;
                    }
                }
                self.ui.kind = k;
                if k == Kind::Record && self.ui.mode == Mode::Freeform {
                    self.ui.mode = Mode::Rect;
                }
            }
            Btn::Mode(m) => {
                self.ui.mode = m;
                if m == Mode::Fullscreen && self.sel.is_none() {
                    self.select_all();
                }
            }
            Btn::Delay => self.outcome = Some(Outcome::Delay(self.ui.delay)),
            Btn::Cancel => self.outcome = Some(Outcome::Cancel),
            Btn::Tool(t) => {
                self.commit_text();
                self.set_tool(t);
            }
            Btn::Undo => self.undo(),
            Btn::Redo => self.redo(),
            Btn::Redact => {
                self.commit_text();
                if let Some(img) = self.compose_with(false) {
                    self.outcome = Some(Outcome::Redact(img));
                    self.flash("Looking for addresses, numbers and keys...");
                }
            }
            Btn::Frame => {
                self.opts.frame = match self.opts.frame {
                    Some(_) => None,
                    None => Some(self.opts.frame_colors),
                };
                self.flash(if self.opts.frame.is_some() {
                    "The snip gets a background"
                } else {
                    "No background"
                });
            }
            Btn::Tools => {
                self.commit_text();
                self.palette = !self.palette;
            }
            Btn::More => {
                let slot = self
                    .bars()
                    .iter()
                    .flat_map(|b| b.slots.iter())
                    .find(|sl| sl.btn == Btn::More)
                    .map(|sl| sl.rect);
                if let Some(r) = slot {
                    self.open_more_menu(r);
                }
            }
            Btn::Copy => self.finish(Finish::Copy),
            Btn::Color(i) => {
                self.color = theme::PALETTE[i as usize];
                self.restyle_markup(true);
            }
            Btn::Width(i) => {
                self.width_idx = (i as usize).min(theme::WIDTHS.len() - 1);
                self.restyle_markup(false);
            }
            Btn::Record => self.confirm(),
            Btn::Done => self.confirm(),
            Btn::Clear => {
                self.text_edit = None;
                if !self.annotations.is_empty() {
                    self.checkpoint();
                    self.annotations.clear();
                }
                self.picked = None;
                self.hover_markup = None;
            }
        }
    }

    pub fn cursor_kind(&self) -> CursorKind {
        if let Some(m) = &self.menu {
            return if m.hover.is_some() {
                CursorKind::Pointer
            } else {
                CursorKind::Default
            };
        }
        match &self.drag {
            Drag::Move { .. } | Drag::MoveMarkup { .. } | Drag::Pan { .. } => {
                return CursorKind::Move
            }
            Drag::Resize { handle, .. } => return handle_cursor(*handle),
            Drag::ReshapeMarkup { grip, .. } => return grip_cursor(*grip),
            _ => {}
        }
        if matches!(self.drag, Drag::None | Drag::Button(_)) {
            if self.hover_btn.is_some() {
                return CursorKind::Pointer;
            }
            if self.bars().contains(self.mouse) {
                return CursorKind::Default;
            }
        }
        let Some(sel) = &self.sel else {
            if self.qr_at(self.cursor).is_some() {
                return CursorKind::Pointer;
            }
            return match self.ui.mode {
                Mode::Rect | Mode::Freeform => CursorKind::Crosshair,
                Mode::Window | Mode::Fullscreen => CursorKind::Pointer,
            };
        };
        let inside = sel.rect.contains(self.cursor);
        if let Some(cursor) = self.markup_cursor(inside) {
            return cursor;
        }
        if let Some(h) = self.handle_at() {
            return handle_cursor(h);
        }
        if self.adjustable() {
            return if inside {
                CursorKind::Move
            } else {
                CursorKind::Crosshair
            };
        }
        if !inside {
            return CursorKind::Default;
        }
        match self.tool {
            Tool::Select => CursorKind::Default,
            Tool::Text => CursorKind::Text,
            Tool::Step => CursorKind::Pointer,
            Tool::Eraser => CursorKind::Pointer,
            _ => CursorKind::Crosshair,
        }
    }
}

fn grip_cursor(g: Grip) -> CursorKind {
    match g {
        Grip::N | Grip::S => CursorKind::ResizeNs,
        Grip::E | Grip::W => CursorKind::ResizeEw,
        Grip::Ne | Grip::Sw => CursorKind::ResizeNesw,
        Grip::Nw | Grip::Se => CursorKind::ResizeNwse,
        Grip::A | Grip::B => CursorKind::Move,
    }
}

fn handle_cursor(h: Handle) -> CursorKind {
    match h {
        Handle::N | Handle::S => CursorKind::ResizeNs,
        Handle::E | Handle::W => CursorKind::ResizeEw,
        Handle::Ne | Handle::Sw => CursorKind::ResizeNesw,
        Handle::Nw | Handle::Se => CursorKind::ResizeNwse,
    }
}

/// The nearest fully drawn pixel from `x` towards the middle of `line`.
fn drawn_inward(line: &[u32], x: usize) -> u32 {
    let mid = line.len() / 2;
    let found = if x < mid {
        line[x..=mid].iter().find(|p| *p >> 24 == 255)
    } else {
        line[mid..=x].iter().rev().find(|p| *p >> 24 == 255)
    };
    found.copied().unwrap_or(0xFF00_0000)
}

/// Premultiplied `src` over the opaque pixel `dst`.
fn over(src: u32, dst: u32) -> u32 {
    let a = src >> 24;
    match a {
        255 => src,
        0 => dst,
        _ => {
            let inv = 255 - a;
            let ch =
                |s: u32| ((((src >> s) & 0xFF) + ((dst >> s) & 0xFF) * inv / 255).min(255)) << s;
            0xFF00_0000 | ch(16) | ch(8) | ch(0)
        }
    }
}

/// Snap the direction `a`->`b` to the nearest 45 degree step.
fn snap_angle(a: Pt, b: Pt) -> Pt {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = (dx * dx + dy * dy).sqrt();
    let step = std::f32::consts::FRAC_PI_4;
    let ang = (dy.atan2(dx) / step).round() * step;
    Pt::new(a.x + len * ang.cos(), a.y + len * ang.sin())
}

/// Size of the text currently being typed (used for the caret box).
fn edit_size(edit: &TextEdit, em: f32) -> (f32, f32) {
    text_size(
        if edit.text.is_empty() {
            " "
        } else {
            &edit.text
        },
        em,
    )
}

#[cfg(test)]
mod tests;
