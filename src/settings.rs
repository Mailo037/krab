//! The settings window: shortcuts, capture behaviour and app options.
//!
//! Like the overlay it is a pure state machine - pointer and key events in,
//! pixels and [`Action`]s out - so it can be tested without a window. Every
//! change is applied immediately; there is no OK / Cancel.

mod captures;

use crate::brand::{self, Mark};
use crate::config::Config;
use crate::geom::{Pt, RectF};
use crate::gfx::icons::{self, Icon};
use crate::gfx::{push_rrect, rrect_path, text, theme, Canvas, Color};
use crate::hotkey::{self, Mods, Recorded, Slot};
use crate::hud::ellipsize;
use crate::titlebar::{self, Control};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tiny_skia::{FillRule, PathBuilder, Transform};
use winit::keyboard::KeyCode;
use winit::window::ResizeDirection;

pub use captures::Zoom;
use captures::{CapHit, Captures, Popup};

/// Logical size of the window.
pub const SIZE: (f32, f32) = (680.0, 500.0);

/// Smallest logical size: pages scroll when they are cut off, but a row never
/// gets too narrow for its controls.
pub const MIN_SIZE: (f32, f32) = (SIZE.0, 240.0);

/// How wide the pictures of the captures page can be made, at least.
pub const TILE_SIZES: (u32, u32) = (104, 600);

/// Pages that are opened from elsewhere (index into `Settings::pages`).
pub const CAPTURES: usize = 0;
const SHORTCUTS: usize = 1;

/// Height of the search field with the space below it.
const SEARCH: f32 = 38.0;
/// Width of the navigation, open and as icons only.
const SIDE: f32 = 176.0;
const RAIL: f32 = 60.0;
/// How long the navigation takes to open or close.
const SLIDE: Duration = Duration::from_millis(220);
/// Space between the panel and the window edge.
const MARGIN: f32 = 8.0;
/// Height of the soft edge where scrolled content is cut off.
const FADE: f32 = 24.0;
/// The one corner radius, and the small one for key caps.
const RADIUS: f32 = 10.0;
/// The panel that holds a page.
const PANEL_RADIUS: f32 = 16.0;
const RADIUS_SM: f32 = 6.0;
const HEADER: f32 = titlebar::HEIGHT;

const TIP: Color = Color::rgb(0x3A, 0x3B, 0x42);
const CARD: Color = Color::rgb(0x25, 0x26, 0x2C);
const POPUP: Color = Color::rgb(0x2E, 0x2F, 0x36);
const CONTROL: Color = Color::rgba(255, 255, 255, 16);
const CONTROL_HOVER: Color = titlebar::HOVER;
/// The picked option of a choice: light, so orange stays for switches.
const SELECTED: Color = Color::rgba(255, 255, 255, 46);

pub(super) fn edit_selection(_text: &str, cursor: usize, anchor: usize) -> (usize, usize) {
    if cursor <= anchor { (cursor, anchor) } else { (anchor, cursor) }
}

pub(super) fn edit_insert(text: &mut String, cursor: &mut usize, anchor: &mut usize, input: &str) {
    let input: String = input.chars().filter(|c| !c.is_control()).collect();
    if input.is_empty() { return; }
    let (start, end) = edit_selection(text, *cursor, *anchor);
    text.replace_range(start..end, &input);
    *cursor = start + input.len();
    *anchor = *cursor;
}

pub(super) fn edit_delete(text: &mut String, cursor: &mut usize, anchor: &mut usize, forward: bool) {
    let (start, end) = edit_selection(text, *cursor, *anchor);
    if start != end {
        text.replace_range(start..end, "");
        *cursor = start;
    } else if forward {
        if let Some(ch) = text[start..].chars().next() {
            text.replace_range(start..start + ch.len_utf8(), "");
        }
    } else if start > 0 {
        let prev = text[..start].char_indices().next_back().map_or(0, |(i, _)| i);
        text.replace_range(prev..start, "");
        *cursor = prev;
    }
    *anchor = *cursor;
}

pub(super) fn edit_move(text: &str, cursor: &mut usize, anchor: &mut usize, right: bool, extend: bool) {
    let mut to = *cursor;
    if right {
        to += text[to..].chars().next().map_or(0, char::len_utf8);
    } else {
        to = text[..to].char_indices().next_back().map_or(0, |(i, _)| i);
    }
    if extend {
        *cursor = to;
    } else {
        let (start, end) = edit_selection(text, *cursor, *anchor);
        *cursor = if *cursor != *anchor { if right { end } else { start } } else { to };
        *anchor = *cursor;
    }
}

/// What the app has to do after an input.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// `cfg` changed: write it and apply it.
    Save,
    /// A shortcut is being recorded: release the global shortcuts meanwhile.
    SuspendHotkeys,
    /// Recording was cancelled: register the shortcuts again.
    ResumeHotkeys,
    PickFolder,
    OpenConfigFile,
    CheckForUpdates,
    /// Show a sample notification where and how big it will be.
    PreviewToast,
    SetAutostart(bool),
    DisableWindowsSnipping,
    /// Open a capture in the overlay again, all of it or one part.
    EditCapture(PathBuf, Option<crate::full::Part>),
    OpenFile(PathBuf),
    /// Show a file in its folder.
    Reveal(PathBuf),
    CopyCapture(PathBuf),
    /// Rename a capture file and keep its history/full-capture index in sync.
    RenameCapture(PathBuf, String),
    /// Copy one screen or window from a full capture.
    CopyPart { image: PathBuf, crop: Option<crate::geom::RectI> },
    DeleteCapture(PathBuf),
    /// List what is in the full capture in this folder (see `show_parts`).
    ShowParts(PathBuf),
    /// Delete all full captures.
    ClearFull,
    /// The title bar was grabbed: let the system move the window.
    DragWindow,
    /// An edge of the window was grabbed: let the system resize it.
    ResizeWindow(ResizeDirection),
    Minimize,
    /// Fill the whole screen, or stop doing so.
    ToggleFullscreen,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Toggle {
    Copy,
    AutoSave,
    Notifications,
    Border,
    Loupe,
    Precapture,
    Background,
    Autostart,
    AutoUpdate,
    Frame,
    History,
    RecordCursor,
    RecordClicks,
    RestartOnCrash,
    HideFromCapture,
    FullCaptures,
    LifetimeDefault,
    LifetimeDeleteFile,
    LifetimeClearClipboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    AfterCapture,
    Format,
    Mode,
    ColorFormat,
    TranslateLanguage,
    RecordFormat,
    Audio,
    Encoder,
    ToastSize,
    FullSize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Shortcut(Slot),
    Clear(Slot),
    Toggle(Toggle),
    Choice(Choice, usize),
    /// Quick preset for the default lifetime (in seconds).
    LifetimePreset(u32),
    /// Editable custom lifetime field.
    LifetimeInput,
    /// A spot in the notification position picker (index into `ToastPos::ALL`).
    ToastPos(usize),
    /// One of the app icons (index into `Mark::ALL`).
    AppIcon(usize),
    ChangeFolder,
    OpenConfig,
    CheckUpdates,
    DisableWinSnip,
    /// An entry of the navigation on the left.
    Nav(usize),
    /// Show the navigation with its labels, or as icons only.
    Sidebar,
    Search,
    ClearSearch,
    /// Delete all full captures (asks first).
    ClearFull,
    /// The button of a choice that opens a list.
    Options(Choice),
    /// Something on the captures page, or on top of the window.
    Capture(CapHit),
    Minimize,
    Fullscreen,
    Close,
}

const AFTER_CAPTURE: [(&str, &str); 2] = [("edit", "Annotate"), ("copy", "Copy at once")];
const FORMATS: [(&str, &str); 4] = [
    ("png", "PNG"),
    ("jpg", "JPG"),
    ("bmp", "BMP"),
    ("gif", "GIF"),
];
const MODES: [(&str, &str); 4] = [
    ("rect", "Area"),
    ("window", "Window"),
    ("full", "Screen"),
    ("freeform", "Freeform"),
];
const COLOR_FORMATS: [(&str, &str); 3] = [("hex", "HEX"), ("rgb", "RGB"), ("hsl", "HSL")];
const RECORD_FORMATS: [(&str, &str); 2] = [("mp4", "MP4"), ("gif", "GIF")];
const AUDIO: [(&str, &str); 4] = [
    ("off", "Off"),
    ("system", "Computer"),
    ("mic", "Mic"),
    ("both", "Both"),
];
const ENCODERS: [(&str, &str); 2] = [("auto", "Graphics card"), ("software", "CPU")];
const TOAST_SIZES: [(&str, &str); 3] =
    [("small", "Small"), ("medium", "Medium"), ("large", "Large")];

const FULL_SIZES: [(&str, &str); 4] = [
    ("1", "1 GB"),
    ("5", "5 GB"),
    ("20", "20 GB"),
    ("100", "100 GB"),
];

impl Choice {
    fn options(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Choice::AfterCapture => &AFTER_CAPTURE,
            Choice::Format => &FORMATS,
            Choice::Mode => &MODES,
            Choice::ColorFormat => &COLOR_FORMATS,
            Choice::TranslateLanguage => &crate::ocr::LANGUAGES,
            Choice::RecordFormat => &RECORD_FORMATS,
            Choice::Audio => &AUDIO,
            Choice::Encoder => &ENCODERS,
            Choice::ToastSize => &TOAST_SIZES,
            Choice::FullSize => &FULL_SIZES,
        }
    }

    fn value(self, cfg: &Config) -> &str {
        match self {
            Choice::AfterCapture => {
                if cfg.quick_copy() {
                    "copy"
                } else {
                    "edit"
                }
            }
            Choice::Format => &cfg.file_format,
            Choice::Mode => &cfg.default_mode,
            Choice::ColorFormat => &cfg.color_format,
            Choice::TranslateLanguage => &cfg.translate_language,
            Choice::RecordFormat => &cfg.record_format,
            Choice::Audio => &cfg.record_audio,
            Choice::Encoder => &cfg.record_encoder,
            Choice::ToastSize => &cfg.toast_size,
            Choice::FullSize => {
                let gb = cfg.full_captures_gb.to_string();
                FULL_SIZES.iter().find(|o| o.0 == gb).map_or("", |o| o.0)
            }
        }
    }

    fn set(self, cfg: &mut Config, v: &str) {
        match self {
            Choice::AfterCapture => cfg.after_capture = v.into(),
            Choice::Format => cfg.file_format = v.into(),
            Choice::Mode => cfg.default_mode = v.into(),
            Choice::ColorFormat => cfg.color_format = v.into(),
            Choice::TranslateLanguage => cfg.translate_language = v.into(),
            Choice::RecordFormat => cfg.record_format = v.into(),
            Choice::Audio => cfg.record_audio = v.into(),
            Choice::Encoder => cfg.record_encoder = v.into(),
            Choice::ToastSize => cfg.toast_size = v.into(),
            Choice::FullSize => cfg.full_captures_gb = v.parse().unwrap_or(5),
        }
    }

    /// Too many options for buttons side by side.
    fn is_long(self) -> bool {
        self.options().len() > 6
    }
}

impl Toggle {
    fn label(self) -> &'static str {
        match self {
            Toggle::Copy => "Copy to clipboard",
            Toggle::AutoSave => "Save every snip automatically",
            Toggle::Notifications => "Show a notification after a snip",
            Toggle::Border => "Draw a border around snips",
            Toggle::Loupe => {
                if cfg!(target_os = "macos") {
                    "Colour magnifier (tap Option to toggle)"
                } else {
                    "Colour magnifier (tap Alt to toggle)"
                }
            }
            Toggle::Precapture => "Capture covered windows as the snip starts",
            Toggle::Background => {
                if cfg!(target_os = "macos") {
                    "Keep running in the menu bar"
                } else {
                    "Keep running in the tray"
                }
            }
            Toggle::Autostart => "Start when I log in",
            Toggle::Frame => "Put snips on a background",
            Toggle::History => "Remember recent snips in the tray",
            Toggle::RecordCursor => "Show the mouse pointer",
            Toggle::RecordClicks => "Highlight the pointer and clicks",
            Toggle::AutoUpdate => "Install updates automatically",
            Toggle::RestartOnCrash => "Restart automatically after a crash",
            Toggle::HideFromCapture => "Hide Krab from screen capture",
            Toggle::FullCaptures => "Full captures",
            Toggle::LifetimeDefault => "Auto-delete every snip by default",
            Toggle::LifetimeDeleteFile => "Delete saved file when expired",
            Toggle::LifetimeClearClipboard => "Remove from clipboard when expired",
        }
    }
}

/// One line of the window.
enum Row {
    Shortcut(Slot),
    WindowsSnipping,
    Choice(Choice, &'static str),
    Toggle(Toggle),
    /// Default lifetime duration (presets + editable custom input).
    Lifetime,
    Folder,
    /// Where notifications appear: a small screen with six spots.
    ToastPosition,
    /// The app icons to choose from.
    AppIcon,
    /// The space full captures use.
    FullSpace,
    About,
}

impl Row {
    /// Every word the row can be found by.
    fn words(&self) -> String {
        match self {
            Row::Shortcut(slot) => format!("{} shortcut hotkey key", slot.label()),
            Row::WindowsSnipping => "windows snipping tool print screen".into(),
            Row::Choice(c, label) => {
                let options: Vec<&str> = c.options().iter().map(|o| o.1).collect();
                let more = match c {
                    Choice::TranslateLanguage => "language translation",
                    Choice::Format => "type",
                    Choice::RecordFormat => "video recording mp4 gif",
                    Choice::Audio => "audio microphone",
                    Choice::Encoder => "gpu encoder",
                    Choice::ColorFormat => "color",
                    Choice::FullSize => "full captures storage disk",
                    _ => "",
                };
                format!("{label} {more} {}", options.join(" "))
            }
            Row::Toggle(t) => {
                let more = match t {
                    Toggle::FullCaptures => "beta windows screens edit again",
                    Toggle::Autostart => "autostart startup boot",
                    Toggle::Loupe => "color zoom",
                    Toggle::RecordCursor => "cursor",
                    Toggle::HideFromCapture => {
                        "recording screen share screenshot privacy invisible overlay pin toast settings"
                    }
                    Toggle::LifetimeDefault => "timed temporary lifetime expire timer seconds",
                    Toggle::LifetimeDeleteFile => "timed temporary lifetime expire remove disk",
                    Toggle::LifetimeClearClipboard => {
                        "timed temporary lifetime expire remove paste"
                    }
                    _ => "",
                };
                format!("{} {more}", t.label())
            }
            Row::Lifetime => {
                "default lifetime duration timer seconds minutes auto delete temporary expire"
                    .into()
            }
            Row::Folder => "save to folder location path".into(),
            Row::ToastPosition => "position corner".into(),
            Row::AppIcon => "app icon logo tray taskbar frame crab orange dark light".into(),
            Row::FullSpace => "full captures storage disk delete".into(),
            Row::About => "version config file check for updates".into(),
        }
    }

    fn height(&self) -> f32 {
        match self {
            Row::ToastPosition => 120.0,
            Row::AppIcon => 64.0,
            _ => 48.0,
        }
    }
}

/// What a page is made of, top to bottom.
enum Line {
    /// The page the rows below were found on.
    Title(&'static str),
    Row(Row),
    Gap,
}

impl Line {
    fn height(&self) -> f32 {
        match self {
            Line::Title(_) => 28.0,
            Line::Row(row) => row.height(),
            Line::Gap => 12.0,
        }
    }
}

/// A scrollable column.
#[derive(Clone, Copy, Debug, Default)]
struct Scroll {
    pos: f32,
    /// Height of everything in it, and of the part that is visible.
    content: f32,
    view: f32,
}

impl Scroll {
    fn max(&self) -> f32 {
        (self.content - self.view).max(0.0)
    }

    fn set(&mut self, content: f32, view: f32) {
        self.content = content;
        self.view = view;
        self.pos = self.pos.clamp(0.0, self.max());
    }
}

pub struct Settings {
    pub cfg: Config,
    /// Result of registering each shortcut (in [`Slot::ALL`] order).
    pub status: crate::hotkey::Statuses,
    pub autostart: bool,
    /// Windows grabs Print Screen for its own Snipping Tool.
    pub windows_snipping: bool,
    /// Shown next to "Check for updates".
    pub update_note: String,
    recording: Option<Slot>,
    pending: String,
    reject: Option<&'static str>,
    /// Logical pointer position in window coordinates.
    pointer: Option<Pt>,
    view: (f32, f32),
    hits: Vec<(RectF, Hit)>,
    /// Window buttons in the title bar.
    title_hits: Vec<(RectF, Hit)>,
    dirty: bool,
    /// Slide the navigation instead of switching at once.
    pub animate: bool,
    /// The window fills the whole screen.
    pub fullscreen: bool,
    /// 0 = navigation open, 1 = icons only; in between while it slides.
    slide: f32,
    /// When `slide` last moved; `None` while it rests.
    slide_at: Option<Instant>,
    /// How far the page and the navigation are scrolled.
    page_scroll: Scroll,
    nav_scroll: Scroll,
    /// The open page (index into [`Settings::pages`]).
    nav: usize,
    /// What is typed into the search field, and whether keys go there.
    query: String,
    query_cursor: usize,
    query_anchor: usize,
    typing: bool,
    /// Editing the custom default lifetime input field.
    editing_lifetime: bool,
    lifetime_buf: String,
    lifetime_cursor: usize,
    lifetime_anchor: usize,
    captures: Captures,
}

impl Settings {
    pub fn new(
        cfg: Config,
        status: crate::hotkey::Statuses,
        autostart: bool,
        windows_snipping: bool,
    ) -> Self {
        let slide = if cfg.settings_rail { 1.0 } else { 0.0 };
        Settings {
            cfg,
            status,
            autostart,
            windows_snipping,
            update_note: String::new(),
            recording: None,
            pending: String::new(),
            reject: None,
            pointer: None,
            view: SIZE,
            hits: Vec::new(),
            title_hits: Vec::new(),
            dirty: true,
            animate: false,
            fullscreen: false,
            slide,
            slide_at: None,
            page_scroll: Scroll::default(),
            nav_scroll: Scroll::default(),
            nav: SHORTCUTS,
            query: String::new(),
            query_cursor: 0,
            query_anchor: 0,
            typing: false,
            editing_lifetime: false,
            lifetime_buf: String::new(),
            lifetime_cursor: 0,
            lifetime_anchor: 0,
            captures: Captures::default(),
        }
    }

    /// Open one page.
    pub fn show(&mut self, page: usize) {
        self.nav = page;
        self.query.clear();
        self.query_cursor = 0;
        self.query_anchor = 0;
        self.typing = false;
        self.editing_lifetime = false;
        self.lifetime_buf.clear();
        self.lifetime_cursor = 0;
        self.lifetime_anchor = 0;
        self.close_popup();
        self.close_parts();
        self.page_scroll.pos = 0.0;
        self.dirty = true;
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Whether the pointer is over something clickable.
    pub fn hovering_control(&self) -> bool {
        !matches!(
            self.hover(),
            None | Some(Hit::Capture(CapHit::Dismiss | CapHit::Entry(usize::MAX)))
        )
    }

    /// The pages of the navigation; rows that belong together form a group.
    fn pages(&self) -> Vec<(&'static str, Icon, Vec<Vec<Row>>)> {
        let mut shortcuts = vec![
            vec![
                Row::Shortcut(Slot::Snip),
                Row::Shortcut(Slot::SnipAlt),
                Row::Shortcut(Slot::Active),
                Row::Shortcut(Slot::TimedSnip),
            ],
            vec![Row::Shortcut(Slot::Record), Row::Shortcut(Slot::Text)],
        ];
        if crate::platform::DRAWS_ON_SCREEN {
            shortcuts[1].push(Row::Shortcut(Slot::Draw));
            shortcuts[1].push(Row::Shortcut(Slot::QuickDraw));
            shortcuts[1].push(Row::Shortcut(Slot::ClearDrawings));
        }
        shortcuts[1].push(Row::Shortcut(Slot::Settings));
        let uses_print = Slot::ALL
            .iter()
            .any(|s| s.get(&self.cfg).eq_ignore_ascii_case("PrintScreen"));
        if self.windows_snipping && uses_print {
            shortcuts.insert(0, vec![Row::WindowsSnipping]);
        }
        let mut live = vec![Row::Toggle(Toggle::Loupe)];
        if crate::platform::RENDERS_WINDOWS {
            live.push(Row::Toggle(Toggle::Precapture));
        }
        let mut full = vec![Row::Toggle(Toggle::FullCaptures)];
        if self.cfg.full_captures {
            full.push(Row::Choice(Choice::FullSize, "Use at most"));
        }
        if self.cfg.full_captures || self.captures.full_bytes > 0 {
            full.push(Row::FullSpace);
        }
        let mut notifications = vec![vec![Row::Toggle(Toggle::Notifications)]];
        // Linux shows the desktop's own notifications instead.
        if !cfg!(target_os = "linux") && self.cfg.notifications {
            notifications.push(vec![
                Row::ToastPosition,
                Row::Choice(Choice::ToastSize, "Size"),
            ]);
        }
        vec![
            ("Captures", Icon::Grid, Vec::new()),
            ("Shortcuts", Icon::Keyboard, shortcuts),
            (
                "Snipping",
                Icon::ModeRect,
                vec![
                    vec![
                        Row::Choice(Choice::Mode, "Start with"),
                        Row::Choice(Choice::ColorFormat, "Colour picker copies"),
                        Row::Choice(Choice::TranslateLanguage, "Translate to"),
                    ],
                    live,
                    full,
                ],
            ),
            (
                "After a snip",
                Icon::Copy,
                vec![
                    vec![
                        Row::Choice(Choice::AfterCapture, "When an area is selected"),
                        Row::Toggle(Toggle::Copy),
                    ],
                    vec![
                        Row::Toggle(Toggle::AutoSave),
                        Row::Folder,
                        Row::Choice(Choice::Format, "File format"),
                    ],
                    vec![
                        Row::Toggle(Toggle::Border),
                        Row::Toggle(Toggle::Frame),
                        Row::Toggle(Toggle::History),
                    ],
                ],
            ),
            (
                "Auto-delete",
                Icon::Hourglass,
                vec![
                    vec![Row::Lifetime, Row::Toggle(Toggle::LifetimeDefault)],
                    vec![
                        Row::Toggle(Toggle::LifetimeDeleteFile),
                        Row::Toggle(Toggle::LifetimeClearClipboard),
                    ],
                ],
            ),
            ("Recording", Icon::Video, {
                let mut format = vec![Row::Choice(Choice::RecordFormat, "Format")];
                if self.cfg.record_format != "gif" {
                    format.push(Row::Choice(Choice::Audio, "Sound"));
                    format.push(Row::Choice(Choice::Encoder, "Encode with"));
                }
                vec![
                    format,
                    vec![
                        Row::Toggle(Toggle::RecordCursor),
                        Row::Toggle(Toggle::RecordClicks),
                    ],
                ]
            }),
            ("Notifications", Icon::Bell, notifications),
            ("App", Icon::Sliders, {
                let mut app = vec![
                    Row::Toggle(Toggle::Background),
                    Row::Toggle(Toggle::Autostart),
                    Row::Toggle(Toggle::AutoUpdate),
                    Row::Toggle(Toggle::RestartOnCrash),
                ];
                if crate::platform::HIDES_FROM_CAPTURE {
                    app.push(Row::Toggle(Toggle::HideFromCapture));
                }
                vec![app, vec![Row::AppIcon, Row::About]]
            }),
        ]
    }

    fn toggle_value(&self, t: Toggle) -> bool {
        let c = &self.cfg;
        match t {
            Toggle::Copy => c.copy_to_clipboard,
            Toggle::AutoSave => c.auto_save,
            Toggle::Notifications => c.notifications,
            Toggle::Border => c.border,
            Toggle::Loupe => c.loupe,
            Toggle::Precapture => c.precapture_windows,
            Toggle::Background => c.run_in_background,
            Toggle::Autostart => self.autostart,
            Toggle::AutoUpdate => c.auto_update,
            Toggle::RestartOnCrash => c.restart_on_crash,
            Toggle::HideFromCapture => c.hide_from_capture,
            Toggle::FullCaptures => c.full_captures,
            Toggle::Frame => c.frame,
            Toggle::History => c.history,
            Toggle::RecordCursor => c.record_cursor,
            Toggle::RecordClicks => c.record_clicks,
            Toggle::LifetimeDefault => c.lifetime_default,
            Toggle::LifetimeDeleteFile => c.lifetime_delete_file,
            Toggle::LifetimeClearClipboard => c.lifetime_clear_clipboard,
        }
    }

    /// Width of the navigation right now.
    fn side(&self) -> f32 {
        // The labels fade out first (see `render`), then the width moves.
        let t = ((self.slide - 0.25) / 0.75).clamp(0.0, 1.0);
        SIDE + (RAIL - SIDE) * t * t * (3.0 - 2.0 * t)
    }

    /// The rows every word of the search is found in, by page.
    fn found(&self) -> Vec<(&'static str, Vec<Row>)> {
        let query = self.query.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.pages()
            .into_iter()
            .map(|(page, _, groups)| {
                let rows = groups.into_iter().flatten().filter(|row| {
                    let text = format!("{page} {}", row.words()).to_lowercase();
                    words.iter().all(|w| text.contains(w))
                });
                (page, rows.collect::<Vec<Row>>())
            })
            .filter(|(_, rows)| !rows.is_empty())
            .collect()
    }

    /// Whether something moves or fades: keep painting.
    pub fn animating(&self) -> bool {
        self.slide_at.is_some() || self.popup_fading()
    }

    fn advance_slide(&mut self) {
        let Some(at) = self.slide_at else {
            return;
        };
        let now = Instant::now();
        let step = (now - at).as_secs_f32() / SLIDE.as_secs_f32();
        let goal = if self.cfg.settings_rail { 1.0 } else { 0.0 };
        self.slide += (goal - self.slide).clamp(-step, step);
        self.slide_at = (self.slide != goal).then_some(now);
    }

    fn toggle_sidebar(&mut self) -> Action {
        self.cfg.settings_rail = !self.cfg.settings_rail;
        if self.animate {
            self.slide_at.get_or_insert_with(Instant::now);
        } else {
            self.slide = if self.cfg.settings_rail { 1.0 } else { 0.0 };
        }
        self.dirty = true;
        Action::Save
    }

    // ---- input -------------------------------------------------------------

    fn hover(&self) -> Option<Hit> {
        let p = self.pointer?;
        if let Some(hit) = self.popup_hover(p) {
            return Some(hit);
        }
        let hits = if p.y < HEADER {
            &self.title_hits
        } else {
            &self.hits
        };
        hits.iter()
            .rev()
            .find(|(r, _)| r.contains(p))
            .map(|(_, h)| *h)
    }

    /// Pointer position in logical window coordinates.
    pub fn pointer_moved(&mut self, x: f32, y: f32) {
        let before = self.hover();
        self.pointer = Some(Pt::new(x, y));
        self.drop_pick();
        if self.hover() != before {
            self.dirty = true;
        }
    }

    pub fn pointer_left(&mut self) {
        if self.hover().is_some() {
            self.dirty = true;
        }
        self.pointer = None;
    }

    /// The wheel moves what is under the pointer: the navigation or the page.
    pub fn scroll(&mut self, lines: f32) {
        if self.scroll_popup(lines) {
            return;
        }
        let side = self.side();
        let s = match self.pointer {
            Some(p) if p.x < side => &mut self.nav_scroll,
            _ => &mut self.page_scroll,
        };
        let to = (s.pos - lines * 48.0).clamp(0.0, s.max());
        if to != s.pos {
            s.pos = to;
            self.dirty = true;
        }
    }

    /// The window edge under the pointer, if any.
    pub fn resize_edge(&self) -> Option<ResizeDirection> {
        let p = self.pointer.filter(|_| !self.fullscreen)?;
        let (w, h) = self.view;
        titlebar::edge_at(p, w, h)
    }

    /// Left button pressed: a press on a window edge starts resizing, one on
    /// the title bar (outside its buttons)
    /// starts moving the window.
    pub fn press(&mut self) -> Option<Action> {
        let p = self.pointer?;
        // A popup is modal. Do not let a drag on the title bar or an edge move
        // the whole settings window while the menu is open.
        if self.captures.popup.is_some() {
            return None;
        }
        if let Some(edge) = self.resize_edge() {
            return Some(Action::ResizeWindow(edge));
        }
        let bar = p.y < HEADER && !self.fullscreen;
        (bar && self.hover().is_none()).then_some(Action::DragWindow)
    }

    /// Whether keys go to a text field.
    pub fn is_typing(&self) -> bool {
        self.typing
            || self.editing_lifetime
            || self.is_finding()
            || self.is_renaming()
            || self.capture_typing()
    }

    fn commit_lifetime(&mut self) -> Option<Action> {
        self.editing_lifetime = false;
        let parsed = crate::lifetime::parse_positive(&self.lifetime_buf);
        self.lifetime_buf.clear();
        self.lifetime_cursor = 0;
        self.lifetime_anchor = 0;
        self.dirty = true;
        if let Some(secs) = parsed {
            if secs != self.cfg.lifetime_seconds {
                self.cfg.lifetime_seconds = secs;
                return Some(Action::Save);
            }
        }
        None
    }

    /// Typed text: goes into the active field, or into search.
    pub fn text_input(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        if self.editing_lifetime {
            let valid: String = text
                .chars()
                .filter(|c| c.is_ascii_digit() || matches!(c.to_ascii_lowercase(), 's' | 'm' | 'h'))
                .collect();
            if !valid.is_empty() {
                for ch in valid.chars() {
                    let (start, end) = edit_selection(
                        &self.lifetime_buf,
                        self.lifetime_cursor,
                        self.lifetime_anchor,
                    );
                    if self.lifetime_buf.len() - (end - start) + ch.len_utf8() <= 10 {
                        edit_insert(
                            &mut self.lifetime_buf,
                            &mut self.lifetime_cursor,
                            &mut self.lifetime_anchor,
                            &ch.to_string(),
                        );
                    }
                }
                self.dirty = true;
            }
            return;
        }
        if self.is_finding() && !text.is_empty() {
            return self.find_input(&text);
        }
        if self.is_renaming() {
            return self.rename_input(&text);
        }
        if self.capture_typing() && !text.is_empty() {
            return self.capture_find_input(&text);
        }
        if self.recording.is_some() || self.captures.popup.is_some() {
            return;
        }
        if text.is_empty() || (self.query.is_empty() && text.trim().is_empty()) {
            return;
        }
        edit_insert(
            &mut self.query,
            &mut self.query_cursor,
            &mut self.query_anchor,
            &text,
        );
        self.typing = true;
        self.page_scroll.pos = 0.0;
        self.dirty = true;
    }

    /// Escape: close what is open on top or go back one step. False when
    /// there is nothing left to close but the window.
    pub fn step_back(&mut self) -> bool {
        if self.editing_lifetime {
            self.editing_lifetime = false;
            self.lifetime_buf.clear();
            self.dirty = true;
            return true;
        }
        if self.close_popup() {
            return true;
        }
        if self.capture_typing() {
            self.captures.capture_typing = false;
            self.captures.capture_find.clear();
            self.page_scroll.pos = 0.0;
            self.dirty = true;
            return true;
        }
        if self.typing || !self.query.is_empty() {
            self.typing = false;
            self.query.clear();
            self.query_cursor = 0;
            self.query_anchor = 0;
            self.page_scroll.pos = 0.0;
            return true;
        }
        self.close_parts()
    }

    fn choose(&mut self, choice: Choice, i: usize) -> Vec<Action> {
        let mut out = Vec::new();
        let Some((v, _)) = choice.options().get(i) else {
            return out;
        };
        if choice.value(&self.cfg) != *v {
            let was_gif = choice == Choice::RecordFormat && self.cfg.record_format == "gif";
            choice.set(&mut self.cfg, v);
            if was_gif && *v == "mp4" && self.cfg.record_audio == "off" {
                self.cfg.record_audio = "system".into();
            }
            out.push(Action::Save);
        }
        if choice == Choice::ToastSize {
            out.push(Action::PreviewToast);
        }
        out
    }

    /// Left click (on release).
    pub fn click(&mut self) -> Vec<Action> {
        let hit = self.hover();
        let mut out = Vec::new();
        // Clicking anywhere else ends a recording.
        if self.recording.is_some() && !matches!(hit, Some(Hit::Shortcut(_))) {
            self.stop_recording();
            out.push(Action::ResumeHotkeys);
        }
        self.clear_notice();
        if self.editing_lifetime && hit != Some(Hit::LifetimeInput) {
            if let Some(a) = self.commit_lifetime() {
                out.push(a);
            }
        }
        if self.typing && hit != Some(Hit::Search) {
            self.typing = false;
            self.dirty = true;
        }
        let Some(hit) = hit else {
            return out;
        };
        self.dirty = true;
        match hit {
            Hit::Shortcut(slot) => {
                if self.recording == Some(slot) {
                    self.stop_recording();
                    out.push(Action::ResumeHotkeys);
                } else {
                    let was = self.recording.is_some();
                    self.recording = Some(slot);
                    self.pending.clear();
                    self.reject = None;
                    if !was {
                        out.push(Action::SuspendHotkeys);
                    }
                }
            }
            Hit::Clear(slot) => {
                slot.set(&mut self.cfg, String::new());
                out.push(Action::Save);
            }
            Hit::Toggle(Toggle::Autostart) => {
                self.autostart = !self.autostart;
                out.push(Action::SetAutostart(self.autostart));
            }
            Hit::Toggle(t) => {
                let c = &mut self.cfg;
                let v = match t {
                    Toggle::Copy => &mut c.copy_to_clipboard,
                    Toggle::AutoSave => &mut c.auto_save,
                    Toggle::Notifications => &mut c.notifications,
                    Toggle::Border => &mut c.border,
                    Toggle::Loupe => &mut c.loupe,
                    Toggle::Precapture => &mut c.precapture_windows,
                    Toggle::Background => &mut c.run_in_background,
                    Toggle::AutoUpdate => &mut c.auto_update,
                    Toggle::RestartOnCrash => &mut c.restart_on_crash,
                    Toggle::HideFromCapture => &mut c.hide_from_capture,
                    Toggle::FullCaptures => &mut c.full_captures,
                    Toggle::Frame => &mut c.frame,
                    Toggle::History => &mut c.history,
                    Toggle::RecordCursor => &mut c.record_cursor,
                    Toggle::RecordClicks => &mut c.record_clicks,
                    Toggle::LifetimeDefault => &mut c.lifetime_default,
                    Toggle::LifetimeDeleteFile => &mut c.lifetime_delete_file,
                    Toggle::LifetimeClearClipboard => &mut c.lifetime_clear_clipboard,
                    Toggle::Autostart => unreachable!(),
                };
                *v = !*v;
                out.push(Action::Save);
                if t == Toggle::Notifications && self.cfg.notifications {
                    out.push(Action::PreviewToast);
                }
            }
            Hit::Choice(choice, i) => out.extend(self.choose(choice, i)),
            Hit::LifetimePreset(secs) => {
                if self.cfg.lifetime_seconds != secs {
                    self.cfg.lifetime_seconds = secs;
                    out.push(Action::Save);
                }
            }
            Hit::LifetimeInput => {
                self.editing_lifetime = true;
                self.lifetime_buf = self.cfg.lifetime_seconds.to_string();
                // All selected, so the first typed letter replaces it.
                self.lifetime_cursor = self.lifetime_buf.len();
                self.lifetime_anchor = 0;
            }
            Hit::Options(choice) => {
                let under = self.hits.iter().find(|(_, h)| *h == hit);
                let under = under.map(|(r, _)| *r).unwrap_or_default();
                self.open_popup(Popup::Options { choice, under });
            }
            Hit::Capture(hit) => out.extend(self.click_capture(hit)),
            Hit::ClearFull => self.open_popup(Popup::ClearFull),
            Hit::Search => {
                self.typing = true;
                if self.cfg.settings_rail {
                    out.push(self.toggle_sidebar());
                }
            }
            Hit::ClearSearch => {
                self.query.clear();
                self.query_cursor = 0;
                self.query_anchor = 0;
                self.typing = true;
                self.page_scroll.pos = 0.0;
            }
            Hit::ToastPos(i) => {
                let key = crate::hud::ToastPos::ALL[i].key();
                if self.cfg.toast_position != key {
                    self.cfg.toast_position = key.into();
                    out.push(Action::Save);
                }
                out.push(Action::PreviewToast);
            }
            Hit::AppIcon(i) => {
                if self.cfg.mark() != Mark::ALL[i] {
                    self.cfg.app_icon = Mark::ALL[i].key().into();
                    out.push(Action::Save);
                }
            }
            Hit::ChangeFolder => out.push(Action::PickFolder),
            Hit::OpenConfig => out.push(Action::OpenConfigFile),
            Hit::CheckUpdates => {
                self.update_note = "Checking...".into();
                out.push(Action::CheckForUpdates);
            }
            Hit::Nav(i) => self.show(i),
            Hit::Sidebar => out.push(self.toggle_sidebar()),
            Hit::DisableWinSnip => out.push(Action::DisableWindowsSnipping),
            Hit::Minimize => out.push(Action::Minimize),
            Hit::Fullscreen => out.push(Action::ToggleFullscreen),
            Hit::Close => out.push(Action::Close),
        }
        out
    }

    fn stop_recording(&mut self) {
        self.recording = None;
        self.pending.clear();
        self.reject = None;
        self.dirty = true;
    }

    /// A key went down (or, for Print Screen, up: Windows only reports the
    /// release of that key to applications).
    pub fn key(&mut self, code: KeyCode, mods: Mods) -> Vec<Action> {
        let Some(slot) = self.recording else {
            let ctrl = (mods.ctrl && !mods.alt) || mods.meta;
            if code == KeyCode::F11 {
                return vec![Action::ToggleFullscreen];
            }
            if self.editing_lifetime {
                match code {
                    KeyCode::Enter | KeyCode::NumpadEnter => {
                        return self.commit_lifetime().into_iter().collect();
                    }
                    KeyCode::Escape => {
                        self.step_back();
                    }
                    KeyCode::Backspace => {
                        if ctrl {
                            self.lifetime_buf.clear();
                            self.lifetime_cursor = 0;
                            self.lifetime_anchor = 0;
                        } else {
                            edit_delete(&mut self.lifetime_buf, &mut self.lifetime_cursor, &mut self.lifetime_anchor, false);
                        }
                        self.dirty = true;
                    }
                    KeyCode::Delete => {
                        edit_delete(&mut self.lifetime_buf, &mut self.lifetime_cursor, &mut self.lifetime_anchor, true);
                        self.dirty = true;
                    }
                    KeyCode::ArrowLeft => edit_move(&self.lifetime_buf, &mut self.lifetime_cursor, &mut self.lifetime_anchor, false, mods.shift),
                    KeyCode::ArrowRight => edit_move(&self.lifetime_buf, &mut self.lifetime_cursor, &mut self.lifetime_anchor, true, mods.shift),
                    KeyCode::Home => { self.lifetime_cursor = 0; if !mods.shift { self.lifetime_anchor = 0; } }
                    KeyCode::End => { self.lifetime_cursor = self.lifetime_buf.len(); if !mods.shift { self.lifetime_anchor = self.lifetime_cursor; } }
                    KeyCode::KeyA if ctrl => { self.lifetime_anchor = 0; self.lifetime_cursor = self.lifetime_buf.len(); }
                    _ => {}
                }
                return Vec::new();
            }
            if self.capture_typing() {
                match code {
                    KeyCode::Backspace => self.capture_find_backspace(ctrl),
                    KeyCode::Delete => edit_delete(
                        &mut self.captures.capture_find,
                        &mut self.captures.capture_find_cursor,
                        &mut self.captures.capture_find_anchor,
                        true,
                    ),
                    KeyCode::ArrowLeft => edit_move(
                        &self.captures.capture_find,
                        &mut self.captures.capture_find_cursor,
                        &mut self.captures.capture_find_anchor,
                        false,
                        mods.shift,
                    ),
                    KeyCode::ArrowRight => edit_move(
                        &self.captures.capture_find,
                        &mut self.captures.capture_find_cursor,
                        &mut self.captures.capture_find_anchor,
                        true,
                        mods.shift,
                    ),
                    KeyCode::Home => {
                        self.captures.capture_find_cursor = 0;
                        if !mods.shift { self.captures.capture_find_anchor = 0; }
                    }
                    KeyCode::End => {
                        self.captures.capture_find_cursor = self.captures.capture_find.len();
                        if !mods.shift { self.captures.capture_find_anchor = self.captures.capture_find_cursor; }
                    }
                    KeyCode::KeyA if ctrl => {
                        self.captures.capture_find_anchor = 0;
                        self.captures.capture_find_cursor = self.captures.capture_find.len();
                    }
                    KeyCode::Escape => {
                        self.captures.capture_typing = false;
                        self.captures.capture_find.clear();
                        self.captures.capture_find_cursor = 0;
                        self.captures.capture_find_anchor = 0;
                        self.dirty = true;
                    }
                    _ => {}
                }
                return Vec::new();
            }
            if self.captures.popup.is_some() {
                if self.is_renaming() {
                    match code {
                        KeyCode::Enter | KeyCode::NumpadEnter => {
                            return self.click_capture(CapHit::Confirm);
                        }
                        KeyCode::Backspace => {
                            self.rename_backspace(ctrl);
                        }
                        KeyCode::Delete => {
                            if let Some(captures::Popup::Rename { value, .. }) = &mut self.captures.popup {
                                edit_delete(value, &mut self.captures.rename_cursor, &mut self.captures.rename_anchor, true);
                            }
                        }
                        KeyCode::ArrowLeft => {
                            if let Some(captures::Popup::Rename { value, .. }) = &self.captures.popup {
                                edit_move(value, &mut self.captures.rename_cursor, &mut self.captures.rename_anchor, false, mods.shift);
                            }
                        }
                        KeyCode::ArrowRight => {
                            if let Some(captures::Popup::Rename { value, .. }) = &self.captures.popup {
                                edit_move(value, &mut self.captures.rename_cursor, &mut self.captures.rename_anchor, true, mods.shift);
                            }
                        }
                        KeyCode::Home => {
                            self.captures.rename_cursor = 0;
                            if !mods.shift { self.captures.rename_anchor = 0; }
                        }
                        KeyCode::End => {
                            if let Some(captures::Popup::Rename { value, .. }) = &self.captures.popup {
                                self.captures.rename_cursor = value.len();
                                if !mods.shift { self.captures.rename_anchor = self.captures.rename_cursor; }
                            }
                        }
                        KeyCode::KeyA if ctrl => {
                            if let Some(captures::Popup::Rename { value, .. }) = &self.captures.popup {
                                self.captures.rename_anchor = 0;
                                self.captures.rename_cursor = value.len();
                            }
                        }
                        _ => {}
                    }
                    return Vec::new();
                }
                return self.popup_key(code, ctrl);
            }
            match code {
                KeyCode::KeyB if ctrl => return vec![self.toggle_sidebar()],
                KeyCode::KeyF if ctrl => {
                    self.typing = true;
                    self.dirty = true;
                    if self.cfg.settings_rail {
                        return vec![self.toggle_sidebar()];
                    }
                }
                KeyCode::Backspace if self.typing => {
                    if ctrl {
                        self.query.clear();
                        self.query_cursor = 0;
                        self.query_anchor = 0;
                    } else {
                        edit_delete(&mut self.query, &mut self.query_cursor, &mut self.query_anchor, false);
                    }
                    self.page_scroll.pos = 0.0;
                    self.dirty = true;
                }
                KeyCode::Delete if self.typing => {
                    edit_delete(&mut self.query, &mut self.query_cursor, &mut self.query_anchor, true);
                    self.page_scroll.pos = 0.0;
                    self.dirty = true;
                }
                KeyCode::ArrowLeft if self.typing => edit_move(&self.query, &mut self.query_cursor, &mut self.query_anchor, false, mods.shift),
                KeyCode::ArrowRight if self.typing => edit_move(&self.query, &mut self.query_cursor, &mut self.query_anchor, true, mods.shift),
                KeyCode::Home if self.typing => { self.query_cursor = 0; if !mods.shift { self.query_anchor = 0; } }
                KeyCode::End if self.typing => { self.query_cursor = self.query.len(); if !mods.shift { self.query_anchor = self.query_cursor; } }
                KeyCode::KeyA if self.typing && ctrl => { self.query_anchor = 0; self.query_cursor = self.query.len(); }
                _ => {}
            }
            return Vec::new();
        };
        self.dirty = true;
        if !mods.any() {
            match code {
                KeyCode::Escape => {
                    self.stop_recording();
                    return vec![Action::ResumeHotkeys];
                }
                KeyCode::Backspace | KeyCode::Delete => {
                    self.stop_recording();
                    slot.set(&mut self.cfg, String::new());
                    return vec![Action::Save];
                }
                _ => {}
            }
        }
        match hotkey::record(code, mods) {
            Recorded::Pending(p) => {
                self.pending = p;
                self.reject = None;
                Vec::new()
            }
            Recorded::Rejected(why) => {
                self.pending.clear();
                self.reject = Some(why);
                Vec::new()
            }
            Recorded::Done(spec) => {
                self.stop_recording();
                slot.set(&mut self.cfg, spec);
                vec![Action::Save]
            }
        }
    }

    /// Modifier state changed while recording (shows "Ctrl + Shift + ...").
    pub fn modifiers(&mut self, mods: Mods) {
        if self.recording.is_some() {
            let p = match hotkey::record(KeyCode::ShiftLeft, mods) {
                Recorded::Pending(p) => p,
                _ => String::new(),
            };
            if p != self.pending {
                self.pending = p;
                self.dirty = true;
            }
        }
    }

    // ---- drawing -----------------------------------------------------------

    pub fn render(&mut self, buf: &mut [u32], w: u32, h: u32, scale: f32) {
        if w == 0 || h == 0 || buf.len() != (w * h) as usize {
            return;
        }
        self.view = (w as f32 / scale, h as f32 / scale);
        self.advance_slide();
        buf.fill(theme::PANEL_SOLID.to_u32());
        let mut c = Canvas::new(buf, w, h);
        let hover = self.hover();
        let mut hits = Vec::new();
        let mut p = Painter {
            c: &mut c,
            s: scale,
            hover,
        };

        let pages = self.pages();
        let nav = self.nav.min(pages.len() - 1);
        let (vw, vh) = self.view;
        let side = self.side();
        let view_h = (vh - HEADER - MARGIN).max(0.0);

        // The navigation sits on the bare window.
        let nav_h = (view_h - SEARCH).max(0.0);
        self.nav_scroll.set(pages.len() as f32 * 40.0 - 4.0, nav_h);
        let nav_view = RectF::new(0.0, HEADER + SEARCH, side, nav_h);
        let label = (1.0 - self.slide / 0.3).clamp(0.0, 1.0);
        let searching = !self.query.trim().is_empty();
        let captures = nav == CAPTURES && !searching;
        let mut tip = None;
        for (i, (name, icon, _)) in pages.iter().enumerate() {
            let y = nav_view.y + i as f32 * 40.0 - self.nav_scroll.pos;
            let r = RectF::new(12.0, y, side - 24.0, 36.0);
            let hit = Hit::Nav(i);
            let on = i == nav && !searching;
            if on {
                p.c.fill_rrect(p.r(r), RADIUS * scale, CONTROL_HOVER);
            } else if p.hover == Some(hit) {
                p.c.fill_rrect(p.r(r), RADIUS * scale, CONTROL);
            }
            let col = if on { theme::TEXT } else { theme::TEXT_DIM };
            let cy = r.center().y;
            let at = p.pt(Pt::new(r.x + 18.0, cy));
            icons::draw(p.c, *icon, at, 18.0 * scale, col);
            if label > 0.0 {
                p.text(name, r.x + 36.0, cy + 4.8, 13.5, col.alpha(label));
            } else if self.slide >= 1.0 && p.hover == Some(hit) {
                tip = Some((*name, cy));
            }
            push_clipped(&mut hits, r, hit, nav_view);
        }
        p.fades(nav_view, &self.nav_scroll, theme::PANEL_SOLID);

        // One panel holds the page.
        let panel = RectF::new(side, HEADER, vw - side - MARGIN, view_h);
        p.c.fill_rrect(p.r(panel), PANEL_RADIUS * scale, CARD);
        let mut lines: Vec<Line> = Vec::new();
        if searching {
            for (page, rows) in self.found() {
                lines.push(Line::Title(page));
                lines.extend(rows.into_iter().map(Line::Row));
            }
        } else {
            for (i, (_, _, groups)) in pages.into_iter().enumerate() {
                for group in groups.into_iter().filter(|_| i == nav) {
                    if !lines.is_empty() {
                        lines.push(Line::Gap);
                    }
                    lines.extend(group.into_iter().map(Line::Row));
                }
            }
        }
        if captures {
            self.draw_captures(&mut p, panel, &mut hits);
        } else {
            let rows_h: f32 = lines.iter().map(Line::height).sum();
            self.page_scroll.set(rows_h + 16.0, view_h);
            let mut row_hits = Vec::new();
            let mut y = panel.y + 8.0 - self.page_scroll.pos;
            for line in &lines {
                let r = RectF::new(panel.x, y, panel.w, line.height());
                y += r.h;
                if r.bottom() <= panel.y || r.y >= panel.bottom() {
                    continue;
                }
                match line {
                    Line::Title(t) => {
                        p.text(t, r.x + 16.0, r.bottom() - 4.0, 12.0, theme::TEXT_DIM);
                    }
                    Line::Row(row) => self.draw_row(&mut p, row, r, &mut row_hits),
                    Line::Gap => {}
                }
            }
            if lines.is_empty() {
                p.centered("Nothing found", panel, 13.5, theme::TEXT_DIM);
            }
            for (r, hit) in row_hits {
                push_clipped(&mut hits, r, hit, panel);
            }
            p.fades(panel, &self.page_scroll, CARD);
        }
        self.hits = hits;

        // Cover what was scrolled out of the two columns: everything around
        // the panel, and the strips above and below the navigation.
        let mut around = PathBuilder::new();
        let outer = p.r(RectF::new(side, 0.0, vw - side, vh));
        push_rrect(&mut around, outer, 0.0);
        push_rrect(&mut around, p.r(panel), PANEL_RADIUS * scale);
        if let Some(path) = around.finish() {
            p.c.fill_path_ex(
                &path,
                theme::PANEL_SOLID,
                FillRule::EvenOdd,
                Transform::identity(),
            );
        }
        for (y, h) in [(0.0, HEADER + SEARCH), (vh - MARGIN, MARGIN)] {
            p.c.fill_rect(p.r(RectF::new(0.0, y, side, h)), theme::PANEL_SOLID);
        }
        p.scrollbar(nav_view, &self.nav_scroll);
        let page_view = if captures {
            RectF::new(panel.x, panel.y + 40.0, panel.w, (panel.h - 40.0).max(0.0))
        } else {
            panel
        };
        p.scrollbar(page_view, &self.page_scroll);

        self.draw_search(&mut p, side, label);

        // Icons alone say their name when pointed at.
        if let Some((name, cy)) = tip {
            let w = text::ui().measure(name, 12.5 * scale) / scale + 20.0;
            let r = RectF::new(side + 2.0, cy - 14.0, w, 28.0);
            p.c.fill_rrect(p.r(r), r.h / 2.0 * scale, TIP);
            p.centered(name, r, 12.5, theme::TEXT);
        }

        // Custom title bar: the whole strip drags the window; its
        // buttons sit on the right.
        let controls = titlebar::controls(vw, HEADER);
        let hit = |control| match control {
            Control::Minimize => Hit::Minimize,
            Control::Fullscreen => Hit::Fullscreen,
            Control::Close => Hit::Close,
        };
        let over = controls.iter().find(|(_, c)| p.hover == Some(hit(*c)));
        let over = over.map(|(_, c)| *c);
        titlebar::draw_controls(p.c, scale, &controls, over, self.fullscreen);
        // On the left the icon, in line with those of the navigation, then the
        // name and the button that folds the navigation.
        let cy = HEADER / 2.0;
        let icon = RectF::new(20.0, cy - 10.0, 20.0, 20.0);
        brand::draw_mark(p.c, p.r(icon), self.cfg.mark(), true);
        let (name, em) = ("Krab", 13.0);
        let x = icon.right() + 8.0;
        let baseline = text::ui().baseline_for_center(cy, em);
        p.text(name, x, baseline, em, theme::TEXT);
        let bar = RectF {
            x: x + text::ui().measure(name, em * scale) / scale + 8.0,
            ..controls[0].0
        };
        if p.hover == Some(Hit::Sidebar) {
            p.c.fill_rrect(p.r(bar), RADIUS * scale, CONTROL_HOVER);
        }
        let at = p.pt(bar.center());
        icons::draw(p.c, Icon::Sidebar, at, 16.0 * scale, theme::TEXT_DIM);
        self.title_hits = vec![(bar, Hit::Sidebar)];
        self.title_hits
            .extend(controls.map(|(r, control)| (r, hit(control))));
        self.draw_popup(&mut p);
    }

    /// The search field above the navigation; only its icon when that is
    /// closed. `label` is how much of the words there shows.
    fn draw_search(&mut self, p: &mut Painter, side: f32, label: f32) {
        let r = RectF::new(12.0, HEADER, side - 24.0, 28.0);
        let cy = r.center().y;
        p.control(r, r.h / 2.0, Hit::Search);
        self.hits.push((r, Hit::Search));
        let at = p.pt(Pt::new(r.x + 18.0, cy));
        icons::draw(p.c, Icon::Search, at, 17.0 * p.s, theme::TEXT_DIM);
        if label <= 0.0 {
            return;
        }
        let edit = self.typing.then_some((self.query_cursor, self.query_anchor));
        let clear = p.search_text(r, 36.0, 13.5, &self.query, edit, label, Hit::ClearSearch);
        self.hits.extend(clear.map(|r| (r, Hit::ClearSearch)));
    }

    fn draw_row(&self, p: &mut Painter, row: &Row, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let lx = r.x + 16.0;
        let right = r.right() - 16.0;
        let cy = r.y + r.h / 2.0;
        match row {
            Row::Shortcut(slot) => {
                let i = Slot::ALL.iter().position(|s| s == slot).unwrap_or(0);
                let recording = self.recording == Some(*slot);
                let quiet = !recording && !self.status[i].is_problem();
                let ly = if quiet { cy + 5.0 } else { cy - 3.0 };
                p.text(slot.label(), lx, ly, 13.5, theme::TEXT);
                let (msg, col) = if recording {
                    match self.reject {
                        Some(why) => (why.to_string(), theme::DANGER),
                        None => ("Esc cancels, Backspace clears".into(), theme::TEXT_DIM),
                    }
                } else {
                    let st = &self.status[i];
                    let col = if st.is_problem() {
                        theme::DANGER
                    } else {
                        theme::TEXT_DIM
                    };
                    (st.message().to_string(), col)
                };

                let spec = slot.get(&self.cfg);
                let chip_w = 178.0;
                let chip = RectF::new(right - chip_w, cy - 16.0, chip_w, 32.0);
                let fit = ellipsize(&msg, 11.5 * p.s, (chip.x - lx - 12.0) * p.s);
                if !quiet {
                    p.text(&fit, lx, cy + 15.0, 11.5, col);
                }
                let hit = Hit::Shortcut(*slot);
                // Tinted fills instead of outlines: orange while listening,
                // red when the shortcut does not work.
                if recording {
                    p.c.fill_rrect(p.r(chip), chip.h / 2.0 * p.s, theme::ACCENT.alpha(0.22));
                } else if spec.trim().is_empty() {
                    p.control(chip, chip.h / 2.0, hit);
                }
                let (label, col) = if recording {
                    if self.pending.is_empty() {
                        ("Press a shortcut".to_string(), theme::ACCENT_HOVER)
                    } else {
                        (
                            format!(
                                "{} ...",
                                hotkey::display(self.pending.trim_end_matches('+'))
                            ),
                            theme::TEXT,
                        )
                    }
                } else if spec.trim().is_empty() {
                    ("Click to set".to_string(), theme::TEXT_DIM)
                } else {
                    (hotkey::display(spec), theme::TEXT)
                };
                if recording || spec.trim().is_empty() {
                    p.centered(&label, chip, 13.0, col);
                    hits.push((chip, hit));
                } else {
                    let clear_hit = Hit::Clear(*slot);
                    let over = p.hover == Some(hit) || p.hover == Some(clear_hit);
                    let mut kx = right;
                    let keys: Vec<&str> = label.split(" + ").collect();
                    for (k, key) in keys.iter().enumerate().rev() {
                        // The two outer ends of the row are round.
                        let (first, last) = (k == 0, k + 1 == keys.len());
                        let ends = 3.0 * (first as u8 + last as u8) as f32;
                        let w = text::ui().measure(key, 12.5 * p.s) / p.s + 18.0 + ends;
                        let w = w.max(28.0 + ends);
                        let cap = RectF::new(kx - w, cy - 14.0, w, 28.0);
                        let fill = if !quiet {
                            theme::DANGER.alpha(0.22)
                        } else if over {
                            CONTROL_HOVER
                        } else {
                            CONTROL
                        };
                        p.keycap(cap, first, last, fill);
                        p.centered(key, cap, 12.5, col);
                        kx -= w + 4.0;
                    }
                    let clear = RectF::new(kx - 32.0, cy - 14.0, 28.0, 28.0);
                    if over {
                        if p.hover == Some(clear_hit) {
                            p.c.fill_rrect(p.r(clear), clear.h / 2.0 * p.s, CONTROL_HOVER);
                        }
                        icons::draw(
                            p.c,
                            Icon::Close,
                            p.pt(clear.center()),
                            15.0 * p.s,
                            theme::TEXT_DIM,
                        );
                    }
                    hits.push((RectF::new(kx, cy - 16.0, right - kx, 32.0), hit));
                    hits.push((clear, clear_hit));
                }
            }
            Row::WindowsSnipping => {
                p.text(
                    "Windows may open its own Snipping Tool",
                    lx,
                    cy - 3.0,
                    13.5,
                    theme::TEXT,
                );
                p.text(
                    "when Print Screen is pressed",
                    lx,
                    cy + 15.0,
                    11.5,
                    theme::TEXT_DIM,
                );
                let b = p.button("Turn that off", right, cy, Hit::DisableWinSnip);
                hits.push(b);
            }
            Row::Choice(choice, label) if choice.is_long() => {
                p.text(label, lx, cy + 5.0, 13.5, theme::TEXT);
                let value = choice.value(&self.cfg);
                let now = choice.options().iter().find(|o| o.0 == value);
                let now = now.map_or("", |o| o.1);
                let w = text::ui().measure(now, 12.5 * p.s) / p.s + 46.0;
                let b = RectF::new(right - w, cy - 16.0, w, 32.0);
                let hit = Hit::Options(*choice);
                p.control(b, b.h / 2.0, hit);
                p.text(now, b.x + 14.0, cy + 4.5, 12.5, theme::TEXT);
                let at = p.pt(Pt::new(b.right() - 17.0, cy));
                icons::draw(p.c, Icon::Chevron, at, 14.0 * p.s, theme::TEXT_DIM);
                hits.push((b, hit));
            }
            Row::Choice(choice, label) => {
                p.text(label, lx, cy + 5.0, 13.5, theme::TEXT);
                let face = text::ui();
                let opts = choice.options();
                let em = 12.5;
                let widths: Vec<f32> = opts
                    .iter()
                    .map(|(_, l)| face.measure(l, em * p.s) / p.s + 24.0)
                    .collect();
                let total: f32 = widths.iter().sum::<f32>() + 6.0;
                let seg = RectF::new(right - total, cy - 16.0, total, 32.0);
                p.c.fill_rrect(p.r(seg), seg.h / 2.0 * p.s, CONTROL);
                let current = choice.value(&self.cfg);
                let mut sx = seg.x + 3.0;
                for ((value, l), w) in opts.iter().zip(&widths) {
                    let cell = RectF::new(sx, seg.y + 3.0, *w, 26.0);
                    let idx = opts.iter().position(|o| o.0 == *value).unwrap_or(0);
                    let hit = Hit::Choice(*choice, idx);
                    let on = current == *value;
                    if on {
                        p.c.fill_rrect(p.r(cell), cell.h / 2.0 * p.s, SELECTED);
                    } else if p.hover == Some(hit) {
                        p.c.fill_rrect(p.r(cell), cell.h / 2.0 * p.s, CONTROL);
                    }
                    p.centered(l, cell, em, if on { Color::WHITE } else { theme::TEXT });
                    hits.push((cell, hit));
                    sx += w;
                }
            }
            Row::Toggle(t) => {
                if *t == Toggle::FullCaptures {
                    p.text(t.label(), lx, cy - 3.0, 13.5, theme::TEXT);
                    let x = lx + text::ui().measure(t.label(), 13.5 * p.s) / p.s + 8.0;
                    let tag = RectF::new(x, cy - 17.0, 38.0, 19.0);
                    p.c.fill_rrect(p.r(tag), tag.h / 2.0 * p.s, CONTROL_HOVER);
                    p.centered("Beta", tag, 11.0, theme::TEXT);
                    // It keeps private things too, so it says what it does.
                    let what = "Keeps all screens and windows, to edit snips again later";
                    let fit = ellipsize(what, 11.5 * p.s, (right - 56.0 - lx) * p.s);
                    p.text(&fit, lx, cy + 15.0, 11.5, theme::TEXT_DIM);
                } else if *t == Toggle::HideFromCapture {
                    p.text(t.label(), lx, cy - 3.0, 13.5, theme::TEXT);
                    let what =
                        "Keeps overlays, notifications, pins, drawings and settings out of recordings";
                    let fit = ellipsize(what, 11.5 * p.s, (right - 56.0 - lx) * p.s);
                    p.text(&fit, lx, cy + 15.0, 11.5, theme::TEXT_DIM);
                } else {
                    p.text(t.label(), lx, cy + 5.0, 13.5, theme::TEXT);
                }
                let on = self.toggle_value(*t);
                let track = RectF::new(right - 40.0, cy - 12.0, 40.0, 24.0);
                let col = if on {
                    theme::ACCENT
                } else {
                    Color::rgba(255, 255, 255, 46)
                };
                p.c.fill_rrect(p.r(track), track.h / 2.0 * p.s, col);
                let kx = if on {
                    track.right() - 12.0
                } else {
                    track.x + 12.0
                };
                let knob = RectF::new(kx - 9.0, cy - 9.0, 18.0, 18.0);
                p.c.fill_rrect(p.r(knob), knob.h / 2.0 * p.s, Color::WHITE);
                // The whole row is clickable.
                hits.push((r, Hit::Toggle(*t)));
                if p.hover == Some(Hit::Toggle(*t)) {
                    p.c.fill_rrect(
                        p.r(r.inflate(-4.0)),
                        12.0 * p.s,
                        Color::rgba(255, 255, 255, 8),
                    );
                }
            }
            Row::Lifetime => {
                if self.editing_lifetime {
                    p.text("Default lifetime", lx, cy - 3.0, 13.5, theme::TEXT);
                    p.text(
                        "Type seconds (e.g. 45, 2m), Enter to save",
                        lx,
                        cy + 15.0,
                        11.5,
                        theme::TEXT_DIM,
                    );
                } else {
                    p.text("Default lifetime", lx, cy + 5.0, 13.5, theme::TEXT);
                }
                let input_w = 72.0;
                let input = RectF::new(right - input_w, cy - 16.0, input_w, 32.0);
                let is_custom =
                    !crate::lifetime::SETTINGS_PRESETS.contains(&self.cfg.lifetime_seconds);
                if self.editing_lifetime {
                    p.c.fill_rrect(p.r(input), input.h / 2.0 * p.s, theme::ACCENT.alpha(0.22));
                    if self.lifetime_buf.is_empty() {
                        p.centered("...", input, 12.5, theme::TEXT);
                    } else {
                        let buf = &self.lifetime_buf;
                        let cursor = self.lifetime_cursor.min(buf.len());
                        let anchor = self.lifetime_anchor.min(buf.len());
                        let face = text::ui();
                        let em = 12.5 * p.s;
                        let x = input.center().x * p.s - face.measure(buf, em) / 2.0;
                        let (lo, hi) = (cursor.min(anchor), cursor.max(anchor));
                        if lo < hi {
                            let sel = RectF::new(
                                x + face.measure(&buf[..lo], em),
                                (input.center().y - 9.0) * p.s,
                                face.measure(&buf[lo..hi], em),
                                18.0 * p.s,
                            );
                            p.c.fill_rect(sel, theme::ACCENT.alpha(0.45));
                        }
                        let baseline = face.baseline_for_center(input.center().y * p.s, em);
                        face.draw(p.c, buf, x, baseline, em, theme::TEXT);
                        // Whole pixels, so it is one sharp line and not a blur.
                        let w = (1.5 * p.s).round().max(1.0);
                        let caret_x = (x + face.measure(&buf[..cursor], em) - w / 2.0).round();
                        let caret = RectF::new(
                            caret_x,
                            ((input.center().y - 8.0) * p.s).round(),
                            w,
                            (16.0 * p.s).round(),
                        );
                        p.c.fill_rect(caret, theme::ACCENT);
                    }
                } else {
                    let fill = if is_custom {
                        SELECTED
                    } else if p.hover == Some(Hit::LifetimeInput) {
                        CONTROL_HOVER
                    } else {
                        CONTROL
                    };
                    p.c.fill_rrect(p.r(input), input.h / 2.0 * p.s, fill);
                    let label = crate::lifetime::format_short(self.cfg.lifetime_seconds);
                    p.centered(
                        &label,
                        input,
                        12.5,
                        if is_custom { Color::WHITE } else { theme::TEXT },
                    );
                }
                hits.push((input, Hit::LifetimeInput));

                if !self.editing_lifetime {
                    let face = text::ui();
                    let em = 12.5;
                    let presets = crate::lifetime::SETTINGS_PRESETS;
                    let labels: Vec<String> = presets
                        .iter()
                        .map(|&s| crate::lifetime::format_short(s))
                        .collect();
                    let widths: Vec<f32> = labels
                        .iter()
                        .map(|l| face.measure(l, em * p.s) / p.s + 20.0)
                        .collect();
                    let total: f32 = widths.iter().sum::<f32>() + 6.0;
                    let seg = RectF::new(input.x - 8.0 - total, cy - 16.0, total, 32.0);
                    p.c.fill_rrect(p.r(seg), seg.h / 2.0 * p.s, CONTROL);
                    let mut sx = seg.x + 3.0;
                    for ((&secs, l), w) in presets.iter().zip(&labels).zip(&widths) {
                        let cell = RectF::new(sx, seg.y + 3.0, *w, 26.0);
                        let hit = Hit::LifetimePreset(secs);
                        let on = self.cfg.lifetime_seconds == secs;
                        if on {
                            p.c.fill_rrect(p.r(cell), cell.h / 2.0 * p.s, SELECTED);
                        } else if p.hover == Some(hit) {
                            p.c.fill_rrect(p.r(cell), cell.h / 2.0 * p.s, CONTROL);
                        }
                        p.centered(l, cell, em, if on { Color::WHITE } else { theme::TEXT });
                        hits.push((cell, hit));
                        sx += w;
                    }
                }
            }
            Row::Folder => {
                p.text("Save to", lx, cy - 3.0, 13.5, theme::TEXT);
                let b = p.button("Change...", right, cy, Hit::ChangeFolder);
                let path = self.cfg.save_dir().display().to_string();
                let max = b.0.x - lx - 16.0;
                let fit = ellipsize(&path, 11.5 * p.s, max * p.s);
                p.text(&fit, lx, cy + 15.0, 11.5, theme::TEXT_DIM);
                hits.push(b);
            }
            Row::ToastPosition => {
                p.text("Position", lx, r.y + 30.0, 13.5, theme::TEXT);
                // A little monitor: the screen and its stand.
                let screen = RectF::new(right - 176.0, r.y + 14.0, 176.0, 92.0);
                let stand = RectF::new(screen.center().x - 18.0, screen.bottom() + 3.0, 36.0, 4.0);
                p.c.fill_rrect(p.r(stand), 2.0 * p.s, CONTROL_HOVER);
                p.c.fill_rrect(p.r(screen), RADIUS * p.s, CONTROL);
                let current = crate::hud::ToastPos::parse(&self.cfg.toast_position);
                let (cw, ch) = (screen.w / 3.0, screen.h / 2.0);
                for (i, pos) in crate::hud::ToastPos::ALL.into_iter().enumerate() {
                    let col = (pos.column() + 1) as f32;
                    let row = if pos.top() { 0.0 } else { 1.0 };
                    // Each spot reacts anywhere in its sixth of the screen.
                    let cell = RectF::new(screen.x + col * cw, screen.y + row * ch, cw, ch);
                    let (sw, sh) = (40.0, 15.0);
                    let sx = match pos.column() {
                        -1 => screen.x + 9.0,
                        0 => screen.center().x - sw / 2.0,
                        _ => screen.right() - 9.0 - sw,
                    };
                    let sy = if pos.top() {
                        screen.y + 9.0
                    } else {
                        screen.bottom() - 9.0 - sh
                    };
                    let spot = RectF::new(sx, sy, sw, sh);
                    let hit = Hit::ToastPos(i);
                    let fill = if pos == current {
                        theme::ACCENT
                    } else if p.hover == Some(hit) {
                        Color::rgba(255, 255, 255, 90)
                    } else {
                        Color::rgba(255, 255, 255, 34)
                    };
                    p.c.fill_rrect(p.r(spot), spot.h / 2.0 * p.s, fill);
                    hits.push((cell, hit));
                }
            }
            Row::AppIcon => {
                p.text("App icon", lx, cy + 5.0, 13.5, theme::TEXT);
                let (cell, gap) = (48.0, 8.0);
                let n = Mark::ALL.len();
                // The two drawings stand a little apart.
                let mut x = right - n as f32 * cell - gap;
                for (i, mark) in Mark::ALL.into_iter().enumerate() {
                    if i == n / 2 {
                        x += gap;
                    }
                    let r = RectF::new(x, cy - cell / 2.0, cell, cell);
                    let hit = Hit::AppIcon(i);
                    if self.cfg.mark() == mark {
                        p.c.fill_rrect(p.r(r), 14.0 * p.s, SELECTED);
                    } else if p.hover == Some(hit) {
                        p.c.fill_rrect(p.r(r), 14.0 * p.s, CONTROL);
                    }
                    brand::draw_mark(p.c, p.r(r.inflate(-6.0)), mark, false);
                    hits.push((r, hit));
                    x += cell;
                }
            }
            Row::FullSpace => {
                let used = captures::bytes(self.captures.full_bytes);
                p.text(&format!("{used} used"), lx, cy + 5.0, 13.5, theme::TEXT);
                if self.captures.full_bytes > 0 {
                    let b = p.button("Delete all...", right, cy, Hit::ClearFull);
                    hits.push(b);
                }
            }
            Row::About => {
                let b2 = p.button("Check for updates", right, cy, Hit::CheckUpdates);
                let b1 = p.button("Open config file", b2.0.x - 8.0, cy, Hit::OpenConfig);
                let note = if self.update_note.is_empty() {
                    format!("Version {}", env!("CARGO_PKG_VERSION"))
                } else {
                    self.update_note.clone()
                };
                let max = b1.0.x - lx - 12.0;
                p.text(
                    &ellipsize(&note, 12.5 * p.s, max * p.s),
                    lx,
                    cy + 5.0,
                    12.5,
                    theme::TEXT_DIM,
                );
                hits.push(b1);
                hits.push(b2);
            }
        }
    }
}

/// Remember a clickable spot, as far as `view` shows it.
fn push_clipped(hits: &mut Vec<(RectF, Hit)>, r: RectF, hit: Hit, view: RectF) {
    let (x, y) = (r.x.max(view.x), r.y.max(view.y));
    let w = r.right().min(view.right()) - x;
    let h = r.bottom().min(view.bottom()) - y;
    if w > 0.0 && h > 0.0 {
        hits.push((RectF::new(x, y, w, h), hit));
    }
}

/// Logical-coordinate drawing helpers.
struct Painter<'a, 'b> {
    c: &'a mut Canvas<'b>,
    s: f32,
    hover: Option<Hit>,
}

impl Painter<'_, '_> {
    fn r(&self, r: RectF) -> RectF {
        RectF::new(r.x * self.s, r.y * self.s, r.w * self.s, r.h * self.s)
    }

    fn pt(&self, p: Pt) -> Pt {
        Pt::new(p.x * self.s, p.y * self.s)
    }

    fn text(&mut self, t: &str, x: f32, baseline: f32, em: f32, col: Color) {
        text::ui().draw(self.c, t, x * self.s, baseline * self.s, em * self.s, col);
    }

    fn centered(&mut self, t: &str, r: RectF, em: f32, col: Color) {
        let c = r.center();
        text::ui().draw_centered(self.c, t, c.x * self.s, c.y * self.s, em * self.s, col);
    }

    fn control(&mut self, r: RectF, radius: f32, hit: Hit) {
        let col = if self.hover == Some(hit) {
            CONTROL_HOVER
        } else {
            CONTROL
        };
        self.c.fill_rrect(self.r(r), radius * self.s, col);
    }

    /// One key of a shortcut; the sides at the ends of the row are round.
    fn keycap(&mut self, r: RectF, first: bool, last: bool, col: Color) {
        let r = self.r(r);
        let radius = |end: bool| if end { r.h / 2.0 } else { RADIUS_SM * self.s };
        let (a, b) = (radius(first), radius(last));
        // How far the curve's handles stay from the corner, for a circle.
        let (ka, kb) = (a * 0.4477, b * 0.4477);
        let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
        let mut pb = PathBuilder::new();
        pb.move_to(x0 + a, y0);
        pb.line_to(x1 - b, y0);
        pb.cubic_to(x1 - kb, y0, x1, y0 + kb, x1, y0 + b);
        pb.line_to(x1, y1 - b);
        pb.cubic_to(x1, y1 - kb, x1 - kb, y1, x1 - b, y1);
        pb.line_to(x0 + a, y1);
        pb.cubic_to(x0 + ka, y1, x0, y1 - ka, x0, y1 - a);
        pb.line_to(x0, y0 + a);
        pb.cubic_to(x0, y0 + ka, x0 + ka, y0, x0 + a, y0);
        pb.close();
        if let Some(path) = pb.finish() {
            self.c.fill_path(&path, col);
        }
    }

    /// Let cut-off content fade into `bg` at the top and bottom of `view`.
    fn fades(&mut self, view: RectF, scroll: &Scroll, bg: Color) {
        let clear = bg.alpha(0.0);
        let h = FADE.min(view.h / 2.0);
        let top = RectF::new(view.x, view.y, view.w, h);
        let bottom = RectF::new(view.x, view.bottom() - h, view.w, h);
        for (r, more, from, to) in [
            (top, scroll.pos > 0.5, bg, clear),
            (bottom, scroll.pos < scroll.max() - 0.5, clear, bg),
        ] {
            let r = self.r(r);
            if let (true, Some(path)) = (more, rrect_path(r, 0.0)) {
                let (a, b) = (Pt::new(r.x, r.y), Pt::new(r.x, r.bottom()));
                self.c.fill_path_gradient(&path, a, from, b, to);
            }
        }
    }

    /// A thin bar on the right of `view`, only when there is more to see.
    fn scrollbar(&mut self, view: RectF, scroll: &Scroll) {
        let max = scroll.max();
        let track = view.h - 16.0;
        if max <= 0.0 || track <= 0.0 {
            return;
        }
        let thumb = (track * scroll.view / scroll.content).max(24.0).min(track);
        let y = view.y + 8.0 + (track - thumb) * (scroll.pos / max);
        let r = RectF::new(view.right() - 7.0, y, 4.0, thumb);
        self.c.fill_rrect(self.r(r), 2.0 * self.s, SELECTED);
    }

    /// A button whose right edge is at `right`, vertically centred on `cy`.
    fn button(&mut self, label: &str, right: f32, cy: f32, hit: Hit) -> (RectF, Hit) {
        let w = text::ui().measure(label, 12.5 * self.s) / self.s + 28.0;
        let r = RectF::new(right - w, cy - 16.0, w, 32.0);
        self.control(r, r.h / 2.0, hit);
        self.centered(label, r, 12.5, theme::TEXT);
        (r, hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Status;

    fn settings() -> Settings {
        let cfg = Config {
            hotkey: "PrintScreen".into(),
            hotkey_alt: "Alt+Shift+S".into(),
            hotkey_record: String::new(),
            ..Config::default()
        };
        Settings::new(
            cfg,
            [
                Status::Active,
                Status::Taken,
                Status::Off,
                Status::Off,
                Status::Off,
                Status::Off,
                Status::Off,
                Status::Off,
                Status::Off,
                Status::Off,
            ],
            false,
            false,
        )
    }

    fn frame(s: &mut Settings) {
        let (w, h) = (SIZE.0 as u32, SIZE.1 as u32);
        let mut buf = vec![0u32; (w * h) as usize];
        s.render(&mut buf, w, h, 1.0);
    }

    /// Open the page that holds `hit` and say where it is.
    fn find(s: &mut Settings, hit: Hit) -> Option<RectF> {
        (0..s.pages().len()).find_map(|page| {
            s.show(page);
            frame(s);
            s.hits.iter().find(|(_, h)| *h == hit).map(|(r, _)| *r)
        })
    }

    fn click_on(s: &mut Settings, hit: Hit) -> Vec<Action> {
        let r = find(s, hit).unwrap_or_else(|| panic!("{hit:?} not on any page"));
        s.pointer_moved(r.center().x, r.center().y);
        s.click()
    }

    #[test]
    fn a_shortcut_is_recorded_from_key_presses() {
        let mut s = settings();
        assert_eq!(
            click_on(&mut s, Hit::Shortcut(Slot::Record)),
            vec![Action::SuspendHotkeys]
        );
        assert!(s.is_recording());
        let mods = Mods {
            alt: true,
            shift: true,
            ..Mods::default()
        };
        assert!(s.key(KeyCode::ShiftLeft, mods).is_empty());
        assert_eq!(s.key(KeyCode::KeyR, mods), vec![Action::Save]);
        assert_eq!(s.cfg.hotkey_record, "Alt+Shift+R");
        assert!(!s.is_recording());
    }

    #[test]
    fn escape_cancels_and_backspace_clears() {
        let mut s = settings();
        click_on(&mut s, Hit::Shortcut(Slot::Snip));
        assert_eq!(
            s.key(KeyCode::Escape, Mods::default()),
            vec![Action::ResumeHotkeys]
        );
        assert_eq!(s.cfg.hotkey, "PrintScreen");
        click_on(&mut s, Hit::Shortcut(Slot::Snip));
        assert_eq!(
            s.key(KeyCode::Backspace, Mods::default()),
            vec![Action::Save]
        );
        assert_eq!(s.cfg.hotkey, "");
    }

    #[test]
    fn a_taken_shortcut_can_be_cleared() {
        let mut s = settings();
        assert_eq!(
            click_on(&mut s, Hit::Clear(Slot::SnipAlt)),
            vec![Action::Save]
        );
        assert_eq!(s.cfg.hotkey_alt, "");
    }

    #[test]
    fn plain_letters_are_rejected_without_leaving_recording() {
        let mut s = settings();
        click_on(&mut s, Hit::Shortcut(Slot::Record));
        assert!(s.key(KeyCode::KeyR, Mods::default()).is_empty());
        assert!(s.is_recording());
        assert!(s.reject.is_some());
    }

    #[test]
    fn toggles_and_choices_change_the_config() {
        let mut s = settings();
        let before = s.cfg.loupe;
        assert_eq!(
            click_on(&mut s, Hit::Toggle(Toggle::Loupe)),
            vec![Action::Save]
        );
        assert_eq!(s.cfg.loupe, !before);
        assert_eq!(
            click_on(&mut s, Hit::Choice(Choice::Format, 1)),
            vec![Action::Save]
        );
        assert_eq!(s.cfg.file_format, "jpg");
        assert_eq!(
            click_on(&mut s, Hit::Toggle(Toggle::Autostart)),
            vec![Action::SetAutostart(true)]
        );
    }

    #[test]
    fn every_app_icon_can_be_picked() {
        let mut s = settings();
        assert_eq!(s.cfg.mark(), Mark::FrameOrange);
        for (i, mark) in Mark::ALL.into_iter().enumerate().rev() {
            assert_eq!(click_on(&mut s, Hit::AppIcon(i)), vec![Action::Save]);
            assert_eq!(s.cfg.mark(), mark);
        }
        // Picking the one in use changes nothing.
        assert_eq!(click_on(&mut s, Hit::AppIcon(0)), vec![]);
    }

    #[test]
    fn capturing_covered_windows_in_advance_can_be_switched_off() {
        let mut s = settings();
        let shown = find(&mut s, Hit::Toggle(Toggle::Precapture)).is_some();
        assert_eq!(shown, crate::platform::RENDERS_WINDOWS);
        if shown {
            assert!(s.cfg.precapture_windows);
            assert_eq!(
                click_on(&mut s, Hit::Toggle(Toggle::Precapture)),
                vec![Action::Save]
            );
            assert!(!s.cfg.precapture_windows);
        }
    }

    #[test]
    fn hiding_krab_from_screen_capture_toggles_the_config() {
        let mut s = settings();
        let shown = find(&mut s, Hit::Toggle(Toggle::HideFromCapture)).is_some();
        assert_eq!(shown, crate::platform::HIDES_FROM_CAPTURE);
        if shown {
            assert!(!s.cfg.hide_from_capture);
            assert_eq!(
                click_on(&mut s, Hit::Toggle(Toggle::HideFromCapture)),
                vec![Action::Save]
            );
            assert!(s.cfg.hide_from_capture);
        }
    }

    #[test]
    fn every_page_fits_the_window() {
        let mut s = settings();
        s.windows_snipping = true;
        for page in 0..s.pages().len() {
            s.show(page);
            frame(&mut s);
            for (r, h) in &s.hits {
                assert!(
                    r.x >= 0.0 && r.right() <= SIZE.0 - MARGIN && r.bottom() <= SIZE.1 - MARGIN,
                    "{h:?} on page {page} leaves the panel: {r:?}"
                );
            }
        }
    }

    #[test]
    fn labels_do_not_run_into_the_choices() {
        let s = settings();
        for (page, _, groups) in s.pages() {
            for row in groups.iter().flatten() {
                if let Row::Choice(c, label) = row {
                    if c.is_long() {
                        continue;
                    }
                    let w = |t: &str, em| text::ui().measure(t, em);
                    let opts: f32 = c.options().iter().map(|(_, l)| w(l, 12.5) + 24.0).sum();
                    let room = SIZE.0 - SIDE - 12.0 - 32.0;
                    assert!(
                        w(label, 13.5) + 12.0 + opts + 6.0 <= room,
                        "{page}: {label}"
                    );
                }
            }
        }
    }

    /// A window too low for its content.
    fn small_frame(s: &mut Settings) {
        let (w, h) = (MIN_SIZE.0 as u32, MIN_SIZE.1 as u32);
        s.render(&mut vec![0u32; (w * h) as usize], w, h, 1.0);
    }

    #[test]
    fn a_small_window_scrolls_the_page_and_the_navigation() {
        let mut s = settings();
        s.show(3);
        small_frame(&mut s);
        let history = Hit::Toggle(Toggle::History);
        let app = Hit::Nav(7);
        let seen = |s: &Settings, hit| s.hits.iter().any(|(r, h)| *h == hit && r.h >= 30.0);
        assert!(!seen(&s, history) && !seen(&s, app));
        // Nothing can be clicked outside the panel.
        assert!(s
            .hits
            .iter()
            .all(|(r, _)| r.y >= HEADER && r.bottom() <= MIN_SIZE.1 - MARGIN));

        s.pointer_moved(400.0, 120.0);
        s.scroll(-100.0);
        small_frame(&mut s);
        assert!(seen(&s, history) && !seen(&s, app));
        assert!(s
            .hits
            .iter()
            .all(|(r, _)| r.y >= HEADER && r.bottom() <= MIN_SIZE.1 - MARGIN));

        s.pointer_moved(80.0, 160.0);
        s.scroll(-100.0);
        small_frame(&mut s);
        assert!(seen(&s, app));

        // Big again: nothing stays scrolled away.
        frame(&mut s);
        assert_eq!((s.page_scroll.pos, s.nav_scroll.pos), (0.0, 0.0));
    }

    #[test]
    fn the_navigation_shrinks_to_icons_and_back() {
        let mut s = settings();
        frame(&mut s);
        let bar = s
            .title_hits
            .iter()
            .find(|(_, h)| *h == Hit::Sidebar)
            .unwrap()
            .0;
        s.pointer_moved(bar.center().x, bar.center().y);
        assert_eq!(s.click(), vec![Action::Save]);
        assert!(s.cfg.settings_rail);
        assert_eq!(s.side(), RAIL);
        frame(&mut s);
        assert!(s.hits.iter().any(|(_, h)| *h == Hit::Nav(7)));
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(s.key(KeyCode::KeyB, ctrl), vec![Action::Save]);
        assert_eq!(s.side(), SIDE);
    }

    #[test]
    fn the_navigation_slides_when_animated() {
        let mut s = settings();
        s.animate = true;
        s.toggle_sidebar();
        assert!(s.animating());
        assert_eq!(s.side(), SIDE);
        s.slide_at = Instant::now().checked_sub(SLIDE);
        frame(&mut s);
        assert!(!s.animating());
        assert_eq!(s.side(), RAIL);
    }

    #[test]
    fn the_window_edges_resize_and_the_title_bar_moves() {
        let mut s = settings();
        frame(&mut s);
        let mut press = |x, y| {
            s.pointer_moved(x, y);
            s.press()
        };
        use ResizeDirection::*;
        assert_eq!(
            press(300.0, SIZE.1 - 1.0),
            Some(Action::ResizeWindow(South))
        );
        assert_eq!(press(SIZE.0 - 1.0, 300.0), Some(Action::ResizeWindow(East)));
        assert_eq!(press(1.0, 8.0), Some(Action::ResizeWindow(NorthWest)));
        assert_eq!(press(300.0, 20.0), Some(Action::DragWindow));
        assert_eq!(press(400.0, 300.0), None);
    }

    #[test]
    fn a_button_and_f11_switch_full_screen() {
        let mut s = settings();
        frame(&mut s);
        let button = |s: &Settings| {
            let mut hits = s.title_hits.iter();
            hits.find(|(_, h)| *h == Hit::Fullscreen).unwrap().0
        };
        let c = button(&s).center();
        s.pointer_moved(c.x, c.y);
        assert_eq!(s.click(), vec![Action::ToggleFullscreen]);
        let f11 = s.key(KeyCode::F11, Mods::default());
        assert_eq!(f11, vec![Action::ToggleFullscreen]);
        // Then there is nothing to move or resize.
        s.fullscreen = true;
        s.pointer_moved(1.0, 8.0);
        assert_eq!(s.press(), None);
        s.pointer_moved(300.0, 20.0);
        assert_eq!(s.press(), None);
    }

    fn typed(s: &mut Settings, text: &str) -> Vec<Hit> {
        for c in text.chars() {
            s.text_input(&c.to_string());
        }
        frame(s);
        s.hits.iter().map(|(_, h)| *h).collect()
    }

    #[test]
    fn typing_finds_settings_on_every_page() {
        let mut s = settings();
        // By its label, its options, and the name of its page.
        let hits = typed(&mut s, "clicks");
        assert!(hits.contains(&Hit::Toggle(Toggle::RecordClicks)));
        assert!(!hits.contains(&Hit::Toggle(Toggle::RecordCursor)));
        assert!(s.step_back(), "Escape ends the search first");
        assert!(typed(&mut s, "JPG").contains(&Hit::Choice(Choice::Format, 1)));
        s.step_back();
        let hits = typed(&mut s, "recording pointer");
        assert!(hits.contains(&Hit::Toggle(Toggle::RecordCursor)));
        assert_eq!(typed(&mut s, "xyz").len(), 10, "only search and navigation");
        for _ in 0..3 {
            s.key(KeyCode::Backspace, Mods::default());
        }
        assert_eq!(s.query, "recording pointer");
        // What was found works right there.
        frame(&mut s);
        let hit = Hit::Toggle(Toggle::RecordCursor);
        let r = s.hits.iter().find(|(_, h)| *h == hit).unwrap().0;
        s.pointer_moved(r.center().x, r.center().y);
        assert_eq!(s.click(), vec![Action::Save]);
        assert!(!s.cfg.record_cursor);
        // Opening a page ends the search.
        click_on(&mut s, Hit::Nav(SHORTCUTS));
        assert!(s.query.is_empty());
        assert!(!s.step_back());
    }

    #[test]
    fn a_long_choice_opens_a_list() {
        let mut s = settings();
        s.cfg.translate_language = "de".into();
        let choice = Choice::TranslateLanguage;
        assert!(click_on(&mut s, Hit::Options(choice)).is_empty());
        s.scroll(-100.0);
        assert!(s.click_capture(CapHit::Entry(32)).contains(&Action::Save));
        assert_eq!(s.cfg.translate_language, choice.options()[32].0);
        assert!(s.captures.popup.is_none());
    }

    #[test]
    fn a_long_list_is_searched_by_typing() {
        let choice = Choice::TranslateLanguage;
        let open = || {
            let mut s = settings();
            s.cfg.translate_language = "de".into();
            click_on(&mut s, Hit::Options(choice));
            s
        };
        let plain = Mods::default();
        let mut s = open();
        assert!(s.is_typing());
        typed(&mut s, "jap");
        assert!(s.query.is_empty(), "the search of the window stays out");
        assert!(s.key(KeyCode::Enter, plain).contains(&Action::Save));
        assert_eq!(s.cfg.translate_language, "ja");
        assert!(!s.is_typing());

        // Names that begin with it come first: not "German".
        let mut s = open();
        typed(&mut s, "an");
        typed(&mut s, "x");
        s.key(
            KeyCode::Backspace,
            Mods {
                ctrl: true,
                ..plain
            },
        );
        typed(&mut s, "s");
        s.key(KeyCode::Enter, plain);
        assert_eq!(s.cfg.translate_language, "es");

        // Nothing found: nothing to pick, and it stays open.
        let mut s = open();
        typed(&mut s, "japx");
        s.key(KeyCode::ArrowDown, plain);
        assert!(s.key(KeyCode::Enter, plain).is_empty());
        s.key(KeyCode::Backspace, plain);
        assert!(s.key(KeyCode::Enter, plain).contains(&Action::Save));

        // The arrow keys move on, and a click takes what is under it.
        let mut s = open();
        typed(&mut s, "chinese");
        s.key(KeyCode::ArrowDown, plain);
        s.key(KeyCode::ArrowDown, plain);
        s.key(KeyCode::Enter, plain);
        assert_eq!(s.cfg.translate_language, "zh-TW");
        assert!(open().step_back());
    }

    #[test]
    fn the_navigation_opens_a_page() {
        let mut s = settings();
        click_on(&mut s, Hit::Nav(5));
        assert_eq!(s.nav, 5);
        frame(&mut s);
        assert!(s
            .hits
            .iter()
            .any(|(_, h)| *h == Hit::Choice(Choice::Audio, 0)));
        assert!(!s.hits.iter().any(|(_, h)| *h == Hit::Shortcut(Slot::Snip)));
    }

    #[test]
    fn switching_recording_format_from_gif_to_mp4_enables_sound() {
        let mut s = settings();
        // Switch from default MP4 to GIF: sound and encoder rows disappear.
        assert_eq!(
            click_on(&mut s, Hit::Choice(Choice::RecordFormat, 1)),
            vec![Action::Save]
        );
        assert_eq!(s.cfg.record_format, "gif");
        frame(&mut s);
        assert!(!s
            .hits
            .iter()
            .any(|(_, h)| matches!(h, Hit::Choice(Choice::Audio | Choice::Encoder, _))));

        // Switch from GIF back to MP4 while sound was off: sound turns on to system.
        s.cfg.record_audio = "off".into();
        assert_eq!(
            click_on(&mut s, Hit::Choice(Choice::RecordFormat, 0)),
            vec![Action::Save]
        );
        assert_eq!(s.cfg.record_format, "mp4");
        assert_eq!(s.cfg.record_audio, "system");
        frame(&mut s);
        assert!(s
            .hits
            .iter()
            .any(|(_, h)| *h == Hit::Choice(Choice::Audio, 1)));

        // Custom sound choice (e.g. mic) is kept when toggling GIF -> MP4.
        s.cfg.record_audio = "mic".into();
        click_on(&mut s, Hit::Choice(Choice::RecordFormat, 1));
        click_on(&mut s, Hit::Choice(Choice::RecordFormat, 0));
        assert_eq!(s.cfg.record_audio, "mic");
    }

    #[test]
    fn windows_snipping_hint_only_with_print_screen() {
        let mut s = settings();
        s.windows_snipping = true;
        assert_eq!(
            click_on(&mut s, Hit::DisableWinSnip),
            vec![Action::DisableWindowsSnipping]
        );
        s.cfg.hotkey = "Alt+Shift+A".into();
        assert!(find(&mut s, Hit::DisableWinSnip).is_none());
    }

    #[test]
    fn lifetime_presets_custom_input_and_toggles_update_config() {
        let mut s = settings();
        assert_eq!(s.cfg.lifetime_seconds, 30);
        assert!(!s.cfg.lifetime_default);
        assert!(s.cfg.lifetime_delete_file);
        assert!(s.cfg.lifetime_clear_clipboard);

        // Quick preset button.
        assert_eq!(
            click_on(&mut s, Hit::LifetimePreset(60)),
            vec![Action::Save]
        );
        assert_eq!(s.cfg.lifetime_seconds, 60);

        // Custom typed value (e.g. "45" + Enter).
        assert!(click_on(&mut s, Hit::LifetimeInput).is_empty());
        assert!(s.is_typing());
        s.text_input("4");
        s.text_input("5");
        assert_eq!(s.key(KeyCode::Enter, Mods::default()), vec![Action::Save]);
        assert!(!s.is_typing());
        assert_eq!(s.cfg.lifetime_seconds, 45);

        // Escape cancels without changing the saved value.
        click_on(&mut s, Hit::LifetimeInput);
        s.text_input("9");
        s.text_input("9");
        assert!(s.step_back());
        assert!(!s.is_typing());
        assert_eq!(s.cfg.lifetime_seconds, 45);

        // Independent toggles for file deletion, clipboard clearing and default mode.
        assert_eq!(
            click_on(&mut s, Hit::Toggle(Toggle::LifetimeDefault)),
            vec![Action::Save]
        );
        assert!(s.cfg.lifetime_default);
        assert_eq!(
            click_on(&mut s, Hit::Toggle(Toggle::LifetimeDeleteFile)),
            vec![Action::Save]
        );
        assert!(!s.cfg.lifetime_delete_file);
        assert_eq!(
            click_on(&mut s, Hit::Toggle(Toggle::LifetimeClearClipboard)),
            vec![Action::Save]
        );
        assert!(!s.cfg.lifetime_clear_clipboard);
    }
}
