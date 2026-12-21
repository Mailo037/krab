//! The right-click menu of the overlay.

use super::{Finish, Kind, Outcome, Overlay, Win};
use crate::geom::{Pt, RectF};
use crate::gfx::icons::{self, Icon};
use crate::gfx::{text, theme, Canvas, Color};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Copy,
    SaveAs,
    /// The markup without what is under it.
    SaveDrawing,
    CopyDrawing,
    /// A sketch together with the screen under it.
    SaveWithScreen,
    CopyWithScreen,
    ExtractText,
    TranslateText,
    TranslateLanguage,
    TranslateTo(&'static str, &'static str),
    GoogleLens,
    Upload,
    OpenExternal,
    StartRecording,
    Pin,
    Redact,
    Frame,
    CopyColor,
    CopyColorRgb,
    CopyColorHsl,
    SnipWindow,
    SnipScreen,
    Undo,
    StartOver,
    Cancel,
    /// Wait this many seconds before snipping (the delay button's choices).
    Delay(u32),
    /// Auto-delete lifetime in seconds (`None` = keep permanently).
    Lifetime(Option<u32>),
    /// Sound to include in an MP4 recording.
    RecordAudio(crate::audio::Source),
    /// The markup object that was right-clicked.
    DeleteMarkup,
    DuplicateMarkup,
    RecolorMarkup,
    MarkupToFront,
    MarkupToBack,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

/// The waits the delay button offers.
pub(super) const DELAY_STEPS: [u32; 5] = [1, 3, 5, 10, 15];

/// Text field shown at the top of a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuInput {
    None,
    Languages,
    Lifetime,
}

pub(super) struct Menu {
    /// Where it was opened (local pixels).
    pub at: Pt,
    pub items: Vec<Option<Item>>,
    pub hover: Option<usize>,
    /// Pixel under the pointer when the menu opened.
    pub color: Color,
    /// Window under the pointer when the menu opened.
    pub window: Option<Win>,
    /// The button that opened it: the menu hangs off its edges.
    pub anchor: Option<RectF>,
    /// Counts the menus opened, so a menu that replaces another fades in too.
    pub serial: u64,
    pub input: MenuInput,
    pub search: String,
    /// Cursor and selection anchor as byte offsets into `search`.
    pub search_cursor: usize,
    pub search_anchor: usize,
}

impl Menu {
    pub fn has_input(&self) -> bool {
        self.input != MenuInput::None
    }

    /// The choices of the delay button.
    pub fn is_delay(&self) -> bool {
        self.items.iter().any(|i| matches!(i, Some(Item::Delay(_))))
    }

    /// The choices of the lifetime button.
    pub fn is_lifetime(&self) -> bool {
        self.input == MenuInput::Lifetime
    }

    /// The choices of the recording sound button.
    pub fn is_record_audio(&self) -> bool {
        self.items
            .iter()
            .any(|i| matches!(i, Some(Item::RecordAudio(_))))
    }

    fn selection(&self) -> (usize, usize) {
        if self.search_cursor <= self.search_anchor {
            (self.search_cursor, self.search_anchor)
        } else {
            (self.search_anchor, self.search_cursor)
        }
    }

    pub fn insert_search(&mut self, text: &str) {
        let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
        if filtered.is_empty() { return; }
        let (start, end) = self.selection();
        self.search.replace_range(start..end, &filtered);
        self.search_cursor = start + filtered.len();
        self.search_anchor = self.search_cursor;
    }

    pub fn delete_search(&mut self, forward: bool) {
        let (start, end) = self.selection();
        if start != end {
            self.search.replace_range(start..end, "");
            self.search_cursor = start;
        } else if forward {
            if let Some(ch) = self.search[start..].chars().next() {
                self.search.replace_range(start..start + ch.len_utf8(), "");
            }
        } else if start > 0 {
            let prev = self.search[..start].char_indices().next_back().map_or(0, |(i, _)| i);
            self.search.replace_range(prev..start, "");
            self.search_cursor = prev;
        }
        self.search_anchor = self.search_cursor;
    }

    pub fn move_search(&mut self, right: bool, extend: bool) {
        let mut to = self.search_cursor;
        if right {
            to += self.search[to..].chars().next().map_or(0, char::len_utf8);
        } else {
            to = self.search[..to].char_indices().next_back().map_or(0, |(i, _)| i);
        }
        if extend {
            self.search_cursor = to;
        } else {
            let (start, end) = self.selection();
            self.search_cursor = if self.search_cursor != self.search_anchor {
                if right { end } else { start }
            } else { to };
            self.search_anchor = self.search_cursor;
        }
    }

    pub fn select_all_search(&mut self) {
        self.search_anchor = 0;
        self.search_cursor = self.search.len();
    }
}

pub(super) const ITEM_H: f32 = 30.0;
const SEP_H: f32 = 9.0;
pub(super) const PAD: f32 = 5.0;
/// How many languages the list shows at once; typing narrows it down.
const LANGUAGES_SHOWN: usize = 12;

/// The languages matching `query`, the chosen one first.
pub(super) fn language_items(query: &str, current: &str) -> Vec<Option<Item>> {
    let q = query.trim().to_lowercase();
    let mut found: Vec<(&str, &str)> = crate::ocr::LANGUAGES
        .into_iter()
        .filter(|(code, name)| code.to_lowercase().contains(&q) || name.to_lowercase().contains(&q))
        .collect();
    found.sort_by_key(|(code, _)| *code != current);
    found
        .into_iter()
        .take(LANGUAGES_SHOWN)
        .map(|(code, name)| Some(Item::TranslateTo(code, name)))
        .collect()
}

/// The lifetime menu entries for `query`: when typing a custom duration,
/// offers that exact duration on top; otherwise lists Off + presets.
pub(super) fn lifetime_items(
    query: &str,
    current: Option<u32>,
    default_secs: u32,
) -> Vec<Option<Item>> {
    let q = query.trim();
    if !q.is_empty() {
        return match crate::lifetime::parse_duration(q) {
            Some(0) => vec![Some(Item::Lifetime(None))],
            Some(secs) => vec![Some(Item::Lifetime(Some(secs)))],
            None => Vec::new(),
        };
    }
    let mut presets = crate::lifetime::PRESETS.to_vec();
    if !presets.contains(&default_secs) {
        presets.push(default_secs);
    }
    if let Some(c) = current {
        if !presets.contains(&c) {
            presets.push(c);
        }
    }
    presets.sort_unstable();
    let mut items = Vec::with_capacity(presets.len() + 2);
    items.push(Some(Item::Lifetime(None)));
    items.push(None);
    items.extend(presets.into_iter().map(|n| Some(Item::Lifetime(Some(n)))));
    items
}

impl Overlay {
    /// Right click: open the menu for whatever is under the pointer.
    pub(super) fn open_menu(&mut self) {
        self.commit_text();
        let at = self.mouse;
        let p = self.cursor;
        let (x, y) = (p.x as i32, p.y as i32);
        let color = if x >= 0 && y >= 0 && x < self.w as i32 && y < self.h as i32 {
            Color::from_u32(self.px[(y as u32 * self.w + x as u32) as usize])
        } else {
            Color::BLACK
        };
        let window = self
            .window_at(p)
            .filter(|w| self.selection() != Some(w.rect));
        let mut items: Vec<Option<Item>> = Vec::new();
        let has_sel = self.sel.is_some();
        // Right-clicking markup picks it and offers what can be done to it.
        let inside = self.sel.as_ref().is_some_and(|s| s.rect.contains(p));
        let on_picked = self.picked_markup().is_some_and(|a| {
            self.edits_markup() && (self.grip_at(a).is_some() || self.on_picked_body(a, p, inside))
        });
        let markup = if on_picked {
            self.picked
        } else {
            self.markup_at(p)
        };
        if let Some(i) = markup {
            self.picked = Some(i);
            let a = &self.annotations[i];
            items.extend([Some(Item::DeleteMarkup), Some(Item::DuplicateMarkup)]);
            if a.has_style() && a.color != self.color {
                items.push(Some(Item::RecolorMarkup));
            }
            if self.annotations.len() > 1 {
                items.extend([Some(Item::MarkupToFront), Some(Item::MarkupToBack)]);
            }
            items.push(None);
        }
        match (has_sel, self.ui.kind) {
            (true, Kind::Snip) => {
                items.extend([Some(Item::Copy), Some(Item::SaveAs)]);
                if !self.annotations.is_empty() {
                    items.push(Some(Item::SaveDrawing));
                }
                items.extend([
                    Some(Item::Pin),
                    Some(Item::ExtractText),
                    Some(Item::TranslateText),
                    Some(Item::TranslateLanguage),
                    Some(Item::GoogleLens),
                    Some(Item::Upload),
                    Some(Item::Redact),
                    Some(Item::OpenExternal),
                    None,
                ]);
            }
            (true, Kind::Record) => items.extend([Some(Item::StartRecording), None]),
            _ => {}
        }
        if window.is_some() {
            items.push(Some(Item::SnipWindow));
        }
        if !has_sel {
            items.push(Some(Item::SnipScreen));
        }
        items.push(Some(Item::ZoomIn));
        if self.zoom > 1.0 {
            items.extend([Some(Item::ZoomOut), Some(Item::ZoomReset)]);
        }
        items.push(Some(Item::CopyColor));
        items.push(Some(Item::CopyColorRgb));
        items.push(Some(Item::CopyColorHsl));
        items.push(None);
        if has_sel && !self.undo.is_empty() {
            items.push(Some(Item::Undo));
        }
        if has_sel {
            items.push(Some(Item::StartOver));
        }
        items.push(Some(Item::Cancel));
        self.show_menu(Menu {
            at,
            items,
            hover: None,
            color,
            window,
            anchor: None,
            serial: 0,
            input: MenuInput::None,
            search: String::new(),
            search_cursor: 0,
            search_anchor: 0,
        });
    }

    /// The menu behind the "more" button, opened just off `anchor`.
    pub(super) fn open_more_menu(&mut self, anchor: RectF) {
        self.commit_text();
        let mut items = vec![Some(Item::SaveAs)];
        if !self.annotations.is_empty() {
            items.push(Some(Item::SaveDrawing));
        }
        items.extend([
            Some(Item::Pin),
            Some(Item::OpenExternal),
            None,
            Some(Item::ExtractText),
            Some(Item::TranslateText),
            Some(Item::TranslateLanguage),
            Some(Item::GoogleLens),
            Some(Item::Upload),
            Some(Item::Redact),
            Some(Item::Frame),
        ]);
        self.show_menu(Self::button_menu(anchor, items));
    }

    /// How to keep a drawing on the live screen, opened off `anchor`.
    pub(super) fn open_save_menu(&mut self, anchor: RectF) {
        self.commit_text();
        let items = vec![
            Some(Item::SaveWithScreen),
            Some(Item::SaveDrawing),
            None,
            Some(Item::CopyWithScreen),
            Some(Item::CopyDrawing),
        ];
        self.show_menu(Self::button_menu(anchor, items));
    }

    /// The waits to choose from, opened off the delay button at `anchor`.
    pub(super) fn open_delay_menu(&mut self, anchor: RectF) {
        let mut steps = DELAY_STEPS.to_vec();
        // A wait set in the config file is offered too.
        if !steps.contains(&self.ui.delay) {
            steps.push(self.ui.delay);
            steps.sort_unstable();
        }
        let items = steps.into_iter().map(|n| Some(Item::Delay(n))).collect();
        self.show_menu(Self::button_menu(anchor, items));
    }

    /// The lifetime picker (presets + custom seconds input), opened off `anchor`.
    pub(super) fn open_lifetime_menu(&mut self, anchor: RectF) {
        let items = lifetime_items("", self.ui.lifetime, self.opts.lifetime_default_secs);
        let mut menu = Self::button_menu(anchor, items);
        menu.input = MenuInput::Lifetime;
        self.show_menu(menu);
    }

    /// The sound sources to choose from, opened off the sound button at `anchor`.
    pub(super) fn open_audio_menu(&mut self, anchor: RectF) {
        use crate::audio::Source;
        let items = [Source::Off, Source::System, Source::Mic, Source::Both]
            .into_iter()
            .map(|s| Some(Item::RecordAudio(s)))
            .collect();
        self.show_menu(Self::button_menu(anchor, items));
    }

    pub(super) fn button_menu(anchor: RectF, items: Vec<Option<Item>>) -> Menu {
        Menu {
            at: Pt::new(anchor.x, anchor.bottom()),
            items,
            hover: None,
            color: Color::BLACK,
            window: None,
            anchor: Some(anchor),
            serial: 0,
            input: MenuInput::None,
            search: String::new(),
            search_cursor: 0,
            search_anchor: 0,
        }
    }

    pub(super) fn show_menu(&mut self, mut menu: Menu) {
        self.menu_serial += 1;
        menu.serial = self.menu_serial;
        self.menu = Some(menu);
        self.hover_btn = None;
        self.dirty = true;
    }

    /// Right click: the delay button offers its choices, anywhere else the
    /// menu for what is under the pointer opens.
    pub(super) fn context_click(&mut self) {
        // The list of windows has no menu: what lies behind it is not meant.
        if self.menu.is_none() && self.bars().over_apps(self.mouse) {
            return;
        }
        let slot = self
            .bars()
            .iter()
            .flat_map(|b| b.slots.iter())
            .find(|sl| sl.rect.contains(self.mouse))
            .map(|sl| (sl.btn, sl.rect));
        match slot {
            Some((super::Btn::Delay, r)) => {
                // A second right click on the button closes its menu again.
                if self.menu.as_ref().is_some_and(|m| m.is_delay()) {
                    self.menu = None;
                    self.dirty = true;
                } else {
                    self.open_delay_menu(r);
                }
            }
            Some((super::Btn::Lifetime, _)) => {
                self.menu = None;
                self.ui.lifetime = match self.ui.lifetime {
                    Some(_) => None,
                    None => Some(self.opts.lifetime_default_secs),
                };
                self.flash(match self.ui.lifetime {
                    Some(n) => format!("Auto-delete after {}", crate::lifetime::format_long(n)),
                    None => "Auto-delete off".into(),
                });
                self.dirty = true;
            }
            Some((super::Btn::RecordAudio, r)) => {
                if self.menu.as_ref().is_some_and(|m| m.is_record_audio()) {
                    self.menu = None;
                    self.dirty = true;
                } else {
                    self.open_audio_menu(r);
                }
            }
            _ => self.open_menu(),
        }
    }

    fn label(&self, menu: &Menu, item: Item) -> String {
        let has_sel = self.sel.is_some();
        match item {
            Item::Copy => "Copy".into(),
            Item::SaveAs => "Save as...".into(),
            Item::SaveDrawing => "Save only the drawing".into(),
            Item::CopyDrawing => "Copy only the drawing".into(),
            Item::SaveWithScreen => "Save with the background".into(),
            Item::CopyWithScreen => "Copy with the background".into(),
            Item::ExtractText => "Copy text / QR code".into(),
            Item::TranslateText => {
                let name = crate::ocr::language_name(&self.opts.translate_language);
                format!("Translate to {name}")
            }
            Item::TranslateLanguage => "Translate to...".into(),
            Item::TranslateTo(_, name) => name.into(),
            Item::GoogleLens => "Open image in Google Lens".into(),
            Item::Upload => "Upload to tmpfiles.org (3h)".into(),
            Item::OpenExternal => "Open in default app".into(),
            Item::StartRecording => "Start recording".into(),
            Item::Pin => "Pin to screen".into(),
            Item::Redact => "Hide e-mails, numbers and keys".into(),
            Item::Frame if self.opts.frame.is_some() => "Remove the background".into(),
            Item::Frame => "Put on a background".into(),
            Item::CopyColor => format!("Copy colour {}", menu.color.to_hex_string()),
            Item::CopyColorRgb => format!("Copy {}", menu.color.to_rgb_string()),
            Item::CopyColorHsl => format!("Copy {}", menu.color.to_hsl_string()),
            Item::SnipWindow if has_sel => "Select this window instead".into(),
            Item::SnipWindow if self.ui.kind == Kind::Record => "Record this window".into(),
            Item::SnipWindow => "Snip this window".into(),
            Item::SnipScreen if self.ui.kind == Kind::Record => "Record the whole screen".into(),
            Item::SnipScreen => "Snip the whole screen".into(),
            Item::Undo => "Undo".into(),
            Item::StartOver => "Select again".into(),
            Item::Cancel => "Close".into(),
            Item::Delay(1) => "1 second".into(),
            Item::Delay(n) => format!("{n} seconds"),
            Item::Lifetime(None) => "Off (keep)".into(),
            Item::Lifetime(Some(n)) => crate::lifetime::format_long(n),
            Item::RecordAudio(crate::audio::Source::Off) => "No sound".into(),
            Item::RecordAudio(crate::audio::Source::System) => "Computer sound".into(),
            Item::RecordAudio(crate::audio::Source::Mic) => "Microphone".into(),
            Item::RecordAudio(crate::audio::Source::Both) => "Computer & Mic".into(),
            Item::DeleteMarkup => "Delete".into(),
            Item::DuplicateMarkup => "Duplicate".into(),
            Item::RecolorMarkup => "Use the selected colour".into(),
            Item::MarkupToFront => "Bring to front".into(),
            Item::MarkupToBack => "Send to back".into(),
            Item::ZoomIn => "Zoom in".into(),
            Item::ZoomOut => "Zoom out".into(),
            Item::ZoomReset => format!("Actual size ({:.0} %)", self.zoom * 100.0),
        }
    }

    /// The icon in front of an entry; a choice shows a tick when it is the
    /// current one and nothing otherwise.
    fn entry_icon(&self, item: Item) -> Option<Icon> {
        match item {
            Item::Delay(n) => (n == self.ui.delay).then_some(Icon::Check),
            Item::Lifetime(v) => (v == self.ui.lifetime).then_some(Icon::Check),
            Item::RecordAudio(src) => (src == self.opts.record_audio).then_some(Icon::Check),
            Item::TranslateTo(code, _) => {
                (self.opts.translate_language == code).then_some(Icon::Check)
            }
            _ => Some(Self::icon(item)),
        }
    }

    fn icon(item: Item) -> Icon {
        match item {
            Item::Delay(_) | Item::Lifetime(_) | Item::RecordAudio(_) => Icon::Check,
            Item::Copy | Item::CopyWithScreen => Icon::Copy,
            Item::SaveAs | Item::SaveWithScreen => Icon::Save,
            Item::SaveDrawing | Item::CopyDrawing => Icon::Pen,
            Item::ExtractText => Icon::TextScan,
            Item::TranslateText => Icon::TextScan,
            Item::TranslateLanguage => Icon::TextScan,
            Item::TranslateTo(_, _) => Icon::TextScan,
            Item::GoogleLens => Icon::External,
            Item::Upload => Icon::Upload,
            Item::OpenExternal => Icon::External,
            Item::StartRecording => Icon::Video,
            Item::Pin => Icon::Pin,
            Item::Redact => Icon::Redact,
            Item::Frame => Icon::Frame,
            Item::CopyColor | Item::CopyColorRgb | Item::CopyColorHsl => Icon::Pipette,
            Item::SnipWindow => Icon::ModeWindow,
            Item::SnipScreen => Icon::ModeFull,
            Item::Undo => Icon::Undo,
            Item::StartOver => Icon::ModeRect,
            Item::Cancel => Icon::Close,
            Item::DeleteMarkup => Icon::Trash,
            Item::DuplicateMarkup => Icon::Copy,
            Item::RecolorMarkup => Icon::Pipette,
            Item::MarkupToFront => Icon::ToFront,
            Item::MarkupToBack => Icon::ToBack,
            Item::ZoomIn => Icon::ZoomIn,
            Item::ZoomOut => Icon::ZoomOut,
            Item::ZoomReset => Icon::ModeFull,
        }
    }

    fn keys(item: Item) -> &'static [&'static str] {
        let ctrl = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let mac = ctrl == "Cmd";
        match item {
            Item::DeleteMarkup => &["Del"],
            Item::DuplicateMarkup if mac => &["Cmd", "D"],
            Item::DuplicateMarkup => &["Ctrl", "D"],
            Item::ZoomIn if mac => &["Cmd", "+"],
            Item::ZoomIn => &["Ctrl", "+"],
            Item::ZoomOut if mac => &["Cmd", "-"],
            Item::ZoomOut => &["Ctrl", "-"],
            Item::ZoomReset if mac => &["Cmd", "0"],
            Item::ZoomReset => &["Ctrl", "0"],
            Item::Copy | Item::StartRecording => &["Enter"],
            Item::SaveDrawing if mac => &["Cmd", "Shift", "S"],
            Item::SaveDrawing => &["Ctrl", "Shift", "S"],
            // Only where the live screen can be drawn on: Windows.
            Item::CopyDrawing => &["Ctrl", "Shift", "C"],
            Item::CopyWithScreen => &["Ctrl", "C"],
            Item::SaveAs | Item::SaveWithScreen => {
                if ctrl == "Cmd" {
                    &["Cmd", "S"]
                } else {
                    &["Ctrl", "S"]
                }
            }
            Item::Undo => {
                if ctrl == "Cmd" {
                    &["Cmd", "Z"]
                } else {
                    &["Ctrl", "Z"]
                }
            }
            Item::Pin => {
                if ctrl == "Cmd" {
                    &["Cmd", "T"]
                } else {
                    &["Ctrl", "T"]
                }
            }
            Item::Upload if mac => &["Cmd", "U"],
            Item::Upload => &["Ctrl", "U"],
            Item::Cancel => &["Esc"],
            Item::Frame => &["F"],
            _ => &[],
        }
    }

    /// The menu's rectangle and the rectangle of each entry (None for
    /// separators), kept inside the monitor.
    pub(super) fn menu_layout(&self) -> Option<(RectF, Vec<Option<RectF>>)> {
        let menu = self.menu.as_ref()?;
        let s = self.scale;
        let face = text::ui();
        let em = 12.5 * s;
        let key_em = 11.0 * s;
        let mut width: f32 = 0.0;
        for item in menu.items.iter().flatten() {
            let keys: f32 = Self::keys(*item)
                .iter()
                .map(|k| (face.measure(k, key_em) + 10.0 * s).max(18.0 * s) + 3.0 * s)
                .sum();
            let w = 36.0 * s + face.measure(&self.label(menu, *item), em) + 24.0 * s + keys;
            width = width.max(w);
        }
        width = width.max(
            if menu.is_delay() {
                150.0
            } else if menu.is_lifetime() {
                215.0
            } else {
                200.0
            } * s,
        );
        let height: f32 = 2.0 * PAD * s
            + (if menu.has_input() { 38.0 } else { 0.0 }) * s
            + menu
                .items
                .iter()
                .map(|i| if i.is_some() { ITEM_H } else { SEP_H })
                .sum::<f32>()
                * s;
        let b = self.bounds();
        let margin = 6.0 * s;
        // Open to the right and below; flip when that would leave the screen.
        // A menu opened from a button flips around the button, not the point.
        let a = menu
            .anchor
            .unwrap_or(RectF::new(menu.at.x, menu.at.y, 0.0, 0.0));
        let gap = if menu.anchor.is_some() { 6.0 } else { 2.0 } * s;
        let mut x = a.x + 2.0 * s;
        if x + width > b.right() - margin {
            x = a.right() - width - 2.0 * s;
        }
        let mut y = a.bottom() + gap;
        if y + height > b.bottom() - margin {
            y = a.y - height - gap;
        }
        let x = x.clamp(margin, (b.right() - width - margin).max(margin));
        let y = y.clamp(margin, (b.bottom() - height - margin).max(margin));
        let frame = RectF::new(x.round(), y.round(), width, height);
        let mut rows = Vec::with_capacity(menu.items.len());
        let mut ry = frame.y + PAD * s + if menu.has_input() { 38.0 * s } else { 0.0 };
        for item in &menu.items {
            if item.is_some() {
                rows.push(Some(RectF::new(
                    frame.x + PAD * s,
                    ry,
                    width - 2.0 * PAD * s,
                    ITEM_H * s,
                )));
                ry += ITEM_H * s;
            } else {
                rows.push(None);
                ry += SEP_H * s;
            }
        }
        Some((frame, rows))
    }

    pub(super) fn menu_hit(&self, p: Pt) -> Option<usize> {
        let (_, rows) = self.menu_layout()?;
        rows.iter().position(|r| r.is_some_and(|r| r.contains(p)))
    }

    pub(super) fn menu_contains(&self, p: Pt) -> bool {
        self.menu_layout().is_some_and(|(f, _)| f.contains(p))
    }

    /// Carry out the entry at `index` and close the menu.
    pub(super) fn run_menu(&mut self, index: usize) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        self.dirty = true;
        let Some(Some(item)) = menu.items.get(index).copied() else {
            return;
        };
        match item {
            Item::Copy => self.finish(Finish::Copy),
            Item::SaveAs => self.finish(Finish::SaveAs),
            Item::SaveDrawing => self.finish_drawing(Finish::SaveDrawing, false),
            Item::CopyDrawing => self.finish_drawing(Finish::Copy, false),
            Item::SaveWithScreen => self.finish_drawing(Finish::SaveCopy, true),
            Item::CopyWithScreen => self.finish_drawing(Finish::Copy, true),
            Item::ExtractText => self.finish(Finish::ExtractText),
            Item::TranslateText => self.translate(self.opts.translate_language.clone()),
            Item::TranslateLanguage => {
                let mut submenu = Self::button_menu(
                    RectF::new(menu.at.x, menu.at.y, 0.0, 0.0),
                    language_items("", &self.opts.translate_language),
                );
                submenu.input = MenuInput::Languages;
                self.show_menu(submenu)
            }
            Item::TranslateTo(code, _) => {
                self.opts.translate_language = code.into();
                self.translate(code)
            }
            Item::GoogleLens => self.finish(Finish::GoogleLens),
            Item::Upload => self.finish(Finish::Upload),
            Item::OpenExternal => self.finish(Finish::OpenExternal),
            Item::StartRecording => self.confirm(),
            Item::Pin => self.finish(Finish::Pin),
            Item::Redact => self.activate(super::Btn::Redact),
            Item::Frame => self.activate(super::Btn::Frame),
            Item::CopyColor | Item::CopyColorRgb | Item::CopyColorHsl => {
                let text = match item {
                    Item::CopyColorRgb => menu.color.to_rgb_string(),
                    Item::CopyColorHsl => menu.color.to_hsl_string(),
                    _ => menu.color.to_hex_string(),
                };
                self.flash = Some((format!("Copied {text}"), Instant::now()));
                self.outcome = Some(Outcome::CopyText(text));
            }
            Item::SnipWindow => {
                if let Some(w) = menu.window {
                    self.select_window(w);
                }
            }
            Item::SnipScreen => self.select_all(),
            Item::Undo => self.undo(),
            Item::StartOver => self.clear_selection(),
            Item::Cancel => self.request_close(),
            Item::Delay(n) => self.ui.delay = n,
            Item::Lifetime(v) => {
                self.ui.lifetime = v;
                self.flash(match v {
                    Some(n) => format!("Auto-delete after {}", crate::lifetime::format_long(n)),
                    None => "Auto-delete off".into(),
                });
            }
            Item::RecordAudio(src) => self.opts.record_audio = src,
            Item::DeleteMarkup => self.delete_markup(),
            Item::DuplicateMarkup => self.duplicate_markup(),
            Item::RecolorMarkup => self.restyle_markup(true),
            Item::MarkupToFront => self.markup_to_front(),
            Item::MarkupToBack => self.markup_to_back(),
            Item::ZoomIn => self.zoom_by(super::KEY_ZOOM, menu.at),
            Item::ZoomOut => self.zoom_by(1.0 / super::KEY_ZOOM, menu.at),
            Item::ZoomReset => self.reset_zoom(),
        }
    }

    pub(super) fn draw_menu(&self, c: &mut Canvas) {
        let (Some(menu), Some((frame, rows))) = (&self.menu, self.menu_layout()) else {
            return;
        };
        let s = self.scale;
        let face = text::ui();
        let em = 12.5 * s;
        let key_em = 11.0 * s;
        c.panel(frame, 16.0 * s, s);
        if menu.has_input() {
            let search = RectF::new(
                frame.x + 10.0 * s,
                frame.y + 8.0 * s,
                frame.w - 20.0 * s,
                28.0 * s,
            );
            c.fill_rrect(search, search.h / 2.0, Color::rgba(255, 255, 255, 18));
            let placeholder = match menu.input {
                MenuInput::Lifetime => "Seconds (e.g. 30, 5m)...",
                _ => "Search languages...",
            };
            let label = if menu.search.is_empty() {
                placeholder
            } else {
                &menu.search
            };
            let (start, end) = menu.selection();
            if start != end {
                let selected = &menu.search[start..end];
                let before = &menu.search[..start];
                let x = search.x + 10.0 * s + face.measure(before, em);
                let w = face.measure(selected, em).max(1.0);
                c.fill_rect(
                    RectF::new(x, search.y + 4.0 * s, w, search.h - 8.0 * s),
                    theme::ACCENT.alpha(0.45),
                );
            }
            face.draw(
                c,
                label,
                search.x + 10.0 * s,
                face.baseline_for_center(search.y + search.h / 2.0, em),
                em,
                if menu.search.is_empty() {
                    theme::TEXT_DIM
                } else {
                    theme::TEXT
                },
            );
            if menu.has_input() {
                let cursor = menu.search_cursor.min(menu.search.len());
                let before = &menu.search[..cursor];
                let cx = search.x + 10.0 * s + face.measure(before, em);
                c.line(
                    Pt::new(cx, search.y + 6.0 * s),
                    Pt::new(cx, search.bottom() - 6.0 * s),
                    1.0 * s,
                    theme::ACCENT,
                );
            }
        }
        for (i, (item, row)) in menu.items.iter().zip(&rows).enumerate() {
            let (Some(item), Some(r)) = (item, row) else {
                // Separator.
                let y = frame.y
                    + PAD * s
                    + if menu.has_input() { 38.0 * s } else { 0.0 }
                    + menu.items[..i]
                        .iter()
                        .map(|it| if it.is_some() { ITEM_H } else { SEP_H })
                        .sum::<f32>()
                        * s
                    + SEP_H * s / 2.0;
                c.fill_rect(
                    RectF::new(
                        frame.x + 12.0 * s,
                        y.round(),
                        frame.w - 24.0 * s,
                        1.0 * s.max(1.0),
                    ),
                    theme::SEPARATOR,
                );
                continue;
            };
            if menu.hover == Some(i) {
                c.fill_rrect(*r, 11.0 * s, theme::HOVER);
            }
            let cy = r.y + r.h / 2.0;
            let icon_c = Pt::new(r.x + 16.0 * s, cy);
            if let Item::TranslateTo(code, _) = item {
                crate::gfx::draw_language_flag(c, code, icon_c, 16.0 * s);
                if self.opts.translate_language == *code {
                    icons::draw(c, Icon::Check, icon_c, 11.0 * s, theme::TEXT);
                }
            }
            let swatch = match item {
                Item::CopyColor | Item::CopyColorRgb | Item::CopyColorHsl => Some(menu.color),
                Item::RecolorMarkup => Some(self.color),
                _ => None,
            };
            if let Some(color) = swatch {
                c.fill_rrect(
                    RectF::new(icon_c.x - 7.0 * s, cy - 7.0 * s, 14.0 * s, 14.0 * s),
                    4.0 * s,
                    color,
                );
            } else if !matches!(item, Item::TranslateTo(_, _)) {
                if let Some(icon) = self.entry_icon(*item) {
                    icons::draw(c, icon, icon_c, 16.0 * s, theme::ICON);
                }
            }
            let label = self.label(menu, *item);
            face.draw(
                c,
                &label,
                r.x + 34.0 * s,
                face.baseline_for_center(cy, em),
                em,
                theme::TEXT,
            );
            // Shortcut keycaps on the right.
            let keys = Self::keys(*item);
            let mut x = r.right() - 8.0 * s;
            for k in keys.iter().rev() {
                let w = (face.measure(k, key_em) + 10.0 * s).max(18.0 * s);
                x -= w;
                let cap = RectF::new(x, cy - 9.0 * s, w, 18.0 * s);
                c.fill_rrect(cap, 5.0 * s, Color::rgba(255, 255, 255, 26));
                face.draw_centered(c, k, cap.x + w / 2.0, cy, key_em, theme::TEXT_DIM);
                x -= 3.0 * s;
            }
        }
    }
}
