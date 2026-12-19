//! The "Captures" page: every snip and recording as a grid or a list, the
//! screens and windows of a full capture, and the menus and questions that
//! open on top of the window.

use super::*;
use crate::full::{Part, PartInfo};
use crate::gallery::{self, Item, Thumb, ThumbKey};
use std::collections::HashMap;

/// The line above the captures.
const BAR: f32 = 48.0;
const GAP: f32 = 12.0;
/// Space around the picture in its tile.
const INSET: f32 = 6.0;
const LIST_ROW: f32 = 56.0;
const MENU_ROW: f32 = 32.0;
/// Previews kept at once, and their pixels; what is off screen is dropped
/// beyond that.
const MAX_THUMBS: usize = 300;
const MAX_PIXELS: usize = MAX_THUMBS * (gallery::THUMB.0 * gallery::THUMB.1) as usize;
/// Height of the search field on top of a long list of options.
const FIND: f32 = 34.0;
const POPUP_FADE: Duration = Duration::from_millis(130);

/// What can be done with a capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Edit,
    Parts,
    Open,
    Copy,
    Reveal,
    Delete,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::Edit => "Edit",
            Act::Parts => "Screens and windows",
            Act::Open => "Open",
            Act::Copy => "Copy",
            Act::Reveal => "Show in folder",
            Act::Delete => "Delete",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Act::Edit => Icon::Pen,
            Act::Parts => Icon::Layers,
            Act::Open => Icon::External,
            Act::Copy => Icon::Copy,
            Act::Reveal => Icon::Folder,
            Act::Delete => Icon::Trash,
        }
    }
}

/// A change of how big the pictures in the grid are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zoom {
    In,
    Out,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CapHit {
    /// Show a list instead of a grid.
    View(bool),
    /// Make the pictures in the grid bigger or smaller.
    Zoom(Zoom),
    /// A capture, or a button on it (index into the shown items).
    Tile(usize),
    Do(Act, usize),
    /// A screen or window of a full capture.
    Part(usize),
    /// Back from the screens and windows.
    Back,
    /// An entry of the open menu.
    Entry(usize),
    /// The search field of a list of options, or the space around them.
    Find,
    ClearFind,
    Confirm,
    /// Anywhere that closes what is open on top.
    Dismiss,
}

/// What is open on top of the window.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Popup {
    /// The right-click menu of a capture.
    Menu { item: Item, at: Pt },
    /// The options of a choice with too many for one line.
    Options { choice: Choice, under: RectF },
    /// Really delete this one?
    Delete(Item),
    /// Really delete all full captures?
    ClearFull,
}

#[derive(Default)]
pub(super) struct Captures {
    items: Vec<Item>,
    /// The list was read at least once.
    loaded: bool,
    /// Bytes all full captures take up.
    pub full_bytes: u64,
    /// `None` while a preview is being made, or if there is none.
    thumbs: HashMap<ThumbKey, Option<Thumb>>,
    wanted: Vec<ThumbKey>,
    /// Previews the frame being drawn shows.
    shown: Vec<ThumbKey>,
    /// The picture whose screens and windows are shown, and those.
    parts: Option<(PathBuf, Vec<PartInfo>)>,
    /// Where to go once the parts asked for arrive.
    parts_of: Option<PathBuf>,
    pub popup: Option<Popup>,
    popup_at: Option<Instant>,
    popup_hits: Vec<(RectF, Hit)>,
    /// First line shown of a long list of options.
    popup_first: usize,
    /// What is typed to narrow the list down.
    find: String,
    /// The line picked with the keyboard (index into the found ones).
    pick: Option<usize>,
    /// How far the wheel turned towards the next zoom step.
    wheel: f32,
    /// A short message at the bottom, until the next click.
    notice: Option<String>,
}

use std::path::PathBuf;

/// "1.2 GB"
pub(super) fn bytes(n: u64) -> String {
    match n {
        0..=999_999 => format!("{} KB", n.div_ceil(1000)),
        1_000_000..=999_999_999 => format!("{} MB", n / 1_000_000),
        _ => format!("{:.1} GB", n as f64 / 1e9),
    }
}

/// How many tiles of at least `size` fit next to each other.
fn columns(width: f32, size: u32) -> usize {
    (((width + GAP) / (size as f32 + GAP)) as usize).max(1)
}

/// The fewest and the most columns zooming can lead to.
fn column_range(width: f32) -> (usize, usize) {
    let (min, max) = TILE_SIZES;
    let fewest = ((width + GAP) / (max as f32 + GAP)).ceil() as usize;
    (fewest.max(1), columns(width, min))
}

/// Width and height of the pictures, and from one row to the next.
fn tile(width: f32, cols: usize, parts: bool) -> (f32, f32, f32) {
    let w = (width - GAP * (cols - 1) as f32) / cols as f32;
    let h = (w * 0.625).round();
    (w, h, h + if parts { 36.0 } else { 52.0 })
}

impl Settings {
    // ---- what the app provides --------------------------------------------

    pub fn set_captures(&mut self, items: Vec<Item>, full_bytes: u64) {
        let c = &mut self.captures;
        c.items = items;
        c.full_bytes = full_bytes;
        c.loaded = true;
        self.dirty = true;
    }

    pub fn set_thumb(&mut self, key: ThumbKey, thumb: Option<Thumb>) {
        self.captures.thumbs.insert(key, thumb);
        self.dirty = true;
    }

    /// The picture at `path` changed: its previews are made again.
    pub fn forget_thumbs(&mut self, path: &std::path::Path) {
        self.captures.thumbs.retain(|key, _| key.path != path);
        self.dirty = true;
    }

    /// Previews the last frame would have liked to show.
    pub fn take_wanted(&mut self) -> Vec<ThumbKey> {
        std::mem::take(&mut self.captures.wanted)
    }

    /// The screens and windows asked for with [`Action::ShowParts`].
    pub fn show_parts(&mut self, parts: Vec<PartInfo>) {
        if let Some(path) = self.captures.parts_of.take() {
            if parts.is_empty() {
                self.notice("The full capture is gone".into());
            } else {
                self.captures.parts = Some((path, parts));
                self.page_scroll.pos = 0.0;
            }
        }
        self.dirty = true;
    }

    /// Say something short until the next click.
    pub fn notice(&mut self, text: String) {
        self.captures.notice = Some(text);
        self.dirty = true;
    }

    // ---- input -------------------------------------------------------------

    pub(super) fn open_popup(&mut self, popup: Popup) {
        let c = &mut self.captures;
        c.popup_first = 0;
        c.find.clear();
        c.pick = None;
        if let Popup::Options { choice, .. } = &popup {
            // Start with the chosen one in view.
            let now = choice.value(&self.cfg);
            let at = choice.options().iter().position(|o| o.0 == now);
            c.popup_first = at.unwrap_or(0).saturating_sub(3);
        }
        c.popup = Some(popup);
        c.popup_hits.clear();
        c.popup_at = self.animate.then(Instant::now);
        self.dirty = true;
    }

    pub(super) fn close_popup(&mut self) -> bool {
        self.captures.popup_hits.clear();
        self.captures.popup_at = None;
        self.dirty = true;
        self.captures.popup.take().is_some()
    }

    pub(super) fn close_parts(&mut self) -> bool {
        self.dirty = true;
        self.captures.parts_of = None;
        self.captures.parts.take().is_some()
    }

    pub(super) fn popup_fading(&self) -> bool {
        self.captures.popup_at.is_some()
    }

    /// What the pointer is over while something is open on top.
    pub(super) fn popup_hover(&self, p: Pt) -> Option<Hit> {
        self.captures.popup.as_ref()?;
        self.captures
            .popup_hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(p))
            .map(|(_, h)| *h)
            .or((p.y >= HEADER).then_some(Hit::Capture(CapHit::Dismiss)))
    }

    /// The options of the open list the search finds (index into all).
    fn found_options(&self) -> Vec<usize> {
        let Some(Popup::Options { choice, .. }) = &self.captures.popup else {
            return Vec::new();
        };
        let find = self.captures.find.trim().to_lowercase();
        let options = choice.options().iter().enumerate();
        let mut found: Vec<usize> = options
            .filter(|(_, (value, label))| {
                label.to_lowercase().contains(&find) || value.to_lowercase() == find
            })
            .map(|(i, _)| i)
            .collect();
        // Names that begin with it are the likely ones.
        found.sort_by_key(|i| !choice.options()[*i].1.to_lowercase().starts_with(&find));
        found
    }

    /// Whether keys go to the search of a list of options.
    pub(super) fn is_finding(&self) -> bool {
        matches!(self.captures.popup, Some(Popup::Options { .. }))
    }

    /// Narrow the list of options down to `find`.
    fn set_find(&mut self, find: String) {
        let c = &mut self.captures;
        c.pick = (!find.trim().is_empty()).then_some(0);
        c.find = find;
        c.popup_first = 0;
        self.dirty = true;
    }

    pub(super) fn find_input(&mut self, text: &str) {
        let find = format!("{}{text}", self.captures.find);
        self.set_find(find.trim_start().into());
    }

    /// The pointer takes over from the keyboard.
    pub(super) fn drop_pick(&mut self) {
        if self.captures.pick.take().is_some() {
            self.dirty = true;
        }
    }

    /// A key while something is open on top.
    pub(super) fn popup_key(&mut self, code: KeyCode, ctrl: bool) -> Vec<Action> {
        if !self.is_finding() {
            return Vec::new();
        }
        let found = self.found_options();
        let hovered = match self.hover() {
            Some(Hit::Capture(CapHit::Entry(i))) => found.iter().position(|f| *f == i),
            _ => None,
        };
        let at = self.captures.pick.or(hovered);
        let last = found.len().saturating_sub(1);
        match code {
            KeyCode::Backspace => {
                let mut find = std::mem::take(&mut self.captures.find);
                if ctrl {
                    find.clear();
                } else {
                    find.pop();
                }
                self.set_find(find);
            }
            KeyCode::ArrowDown | KeyCode::ArrowUp if !found.is_empty() => {
                let rows = self.option_rows();
                let c = &mut self.captures;
                let to = match at {
                    Some(at) if code == KeyCode::ArrowDown => (at + 1).min(last),
                    Some(at) => at.saturating_sub(1),
                    None => c.popup_first.min(last),
                };
                c.pick = Some(to);
                c.popup_first = c.popup_first.clamp((to + 1).saturating_sub(rows), to);
                self.dirty = true;
            }
            KeyCode::Enter | KeyCode::NumpadEnter => {
                if let Some(i) = at.and_then(|at| found.get(at)) {
                    return self.click_capture(CapHit::Entry(*i));
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// Scroll a long list of options. True if there is one.
    pub(super) fn scroll_popup(&mut self, lines: f32) -> bool {
        if self.captures.popup.is_none() {
            return false;
        }
        if self.is_finding() {
            self.captures.pick = None;
            let max = self
                .found_options()
                .len()
                .saturating_sub(self.option_rows());
            let to = self.captures.popup_first as f32 - lines.signum() * lines.abs().ceil() * 2.0;
            self.captures.popup_first = to.clamp(0.0, max as f32) as usize;
            self.dirty = true;
        }
        true
    }

    /// Right click: the menu of the capture under the pointer.
    pub fn right_click(&mut self) {
        let at = self.pointer.unwrap_or_default();
        let hit = self.hover();
        self.close_popup();
        if let Some(Hit::Capture(CapHit::Tile(i) | CapHit::Do(_, i))) = hit {
            if let Some(item) = self.captures.items.get(i).cloned() {
                self.open_popup(Popup::Menu { item, at });
            }
        }
    }

    /// Whether the page shows pictures that can be made bigger or smaller.
    pub fn can_zoom(&self) -> bool {
        let c = &self.captures;
        self.nav == CAPTURES
            && self.query.trim().is_empty()
            && c.popup.is_none()
            && (self.cfg.captures_view != "list" || c.parts.is_some())
    }

    /// Make the pictures bigger or smaller: every step changes how many are
    /// next to each other.
    pub fn zoom(&mut self, zoom: Zoom) -> Vec<Action> {
        if !self.can_zoom() {
            return Vec::new();
        }
        let width = self.view.0 - self.side() - MARGIN - 32.0;
        let (fewest, most) = column_range(width);
        let was = columns(width, self.cfg.captures_size);
        let size = match zoom {
            Zoom::Reset => Config::default().captures_size,
            _ => {
                // Bigger steps when there are many.
                let cols = match zoom {
                    Zoom::In => (was * 4 / 5).min(was - 1).max(fewest),
                    _ => (was * 5).div_ceil(4).max(was + 1).min(most),
                };
                if cols == was || (cols > was) == (zoom == Zoom::In) {
                    return Vec::new();
                }
                let (min, max) = TILE_SIZES;
                (tile(width, cols, false).0 as u32).clamp(min, max)
            }
        };
        if size == self.cfg.captures_size {
            return Vec::new();
        }
        self.cfg.captures_size = size;
        // What is on top stays there.
        let cols = columns(width, size);
        let parts = self.captures.parts.is_some();
        let row = self.page_scroll.pos / tile(width, was, parts).2;
        let first = (row as usize * was) as f32 + row.fract() * was as f32;
        self.page_scroll.pos = first / cols as f32 * tile(width, cols, parts).2;
        self.dirty = true;
        vec![Action::Save]
    }

    /// The wheel with Ctrl held down.
    pub fn zoom_wheel(&mut self, lines: f32) -> Vec<Action> {
        let wheel = &mut self.captures.wheel;
        if *wheel * lines < 0.0 {
            *wheel = 0.0;
        }
        *wheel += lines;
        // A touchpad sends many small turns.
        if wheel.abs() < 1.0 {
            return Vec::new();
        }
        *wheel = 0.0;
        self.zoom(if lines > 0.0 { Zoom::In } else { Zoom::Out })
    }

    pub(super) fn clear_notice(&mut self) {
        if self.captures.notice.take().is_some() {
            self.dirty = true;
        }
    }

    pub(super) fn click_capture(&mut self, hit: CapHit) -> Vec<Action> {
        match hit {
            CapHit::View(list) => {
                let view = if list { "list" } else { "grid" };
                if self.cfg.captures_view != view {
                    self.cfg.captures_view = view.into();
                    self.page_scroll.pos = 0.0;
                    return vec![Action::Save];
                }
            }
            CapHit::Zoom(zoom) => return self.zoom(zoom),
            CapHit::Tile(i) | CapHit::Do(_, i) => {
                if let Some(item) = self.captures.items.get(i).cloned() {
                    let act = match hit {
                        CapHit::Do(act, _) => act,
                        _ if item.video => Act::Open,
                        _ => Act::Edit,
                    };
                    return self.act(act, item);
                }
            }
            CapHit::Part(i) => {
                if let Some((path, parts)) = &self.captures.parts {
                    if let Some(p) = parts.get(i) {
                        return vec![Action::EditCapture(path.clone(), Some(p.part))];
                    }
                }
            }
            CapHit::Back => {
                self.close_parts();
                self.page_scroll.pos = 0.0;
            }
            CapHit::Entry(i) => match self.captures.popup.clone() {
                Some(Popup::Menu { item, .. }) => {
                    self.close_popup();
                    if let Some(act) = entries(&item).get(i) {
                        return self.act(*act, item);
                    }
                }
                Some(Popup::Options { choice, .. }) => {
                    self.close_popup();
                    return self.choose(choice, i);
                }
                _ => {}
            },
            CapHit::Confirm => {
                let popup = self.captures.popup.clone();
                self.close_popup();
                match popup {
                    Some(Popup::Delete(item)) => {
                        self.captures.items.retain(|i| i.path != item.path);
                        return vec![Action::DeleteCapture(item.path)];
                    }
                    Some(Popup::ClearFull) => {
                        self.captures.full_bytes = 0;
                        return vec![Action::ClearFull];
                    }
                    _ => {}
                }
            }
            CapHit::Find => {}
            CapHit::ClearFind => self.set_find(String::new()),
            CapHit::Dismiss => {
                self.close_popup();
            }
        }
        Vec::new()
    }

    fn act(&mut self, act: Act, item: Item) -> Vec<Action> {
        vec![match act {
            Act::Edit => Action::EditCapture(item.path, None),
            Act::Open => Action::OpenFile(item.path),
            Act::Copy => Action::CopyCapture(item.path),
            Act::Reveal => Action::Reveal(item.path),
            Act::Parts => {
                let Some(dir) = item.full else {
                    return Vec::new();
                };
                self.captures.parts_of = Some(item.path);
                Action::ShowParts(dir)
            }
            Act::Delete => {
                self.open_popup(Popup::Delete(item));
                return Vec::new();
            }
        }]
    }

    // ---- the page ----------------------------------------------------------

    /// Draw the page into `panel`.
    pub(super) fn draw_captures(
        &mut self,
        p: &mut Painter,
        panel: RectF,
        hits: &mut Vec<(RectF, Hit)>,
    ) {
        let view = RectF::new(panel.x, panel.y + BAR, panel.w, (panel.h - BAR).max(0.0));
        self.captures.shown.clear();
        let list = self.cfg.captures_view == "list";
        let parts = self.captures.parts.as_ref().map_or(0, |(_, p)| p.len());
        let showing_parts = parts > 0;
        let n = if showing_parts {
            parts
        } else {
            self.captures.items.len()
        };

        let inner = RectF::new(view.x + 16.0, view.y, view.w - 32.0, view.h);
        let cols = if list && !showing_parts {
            1
        } else {
            columns(inner.w, self.cfg.captures_size)
        };
        let (tw, picture_h, step) = tile(inner.w, cols, showing_parts);
        let step = if list && !showing_parts {
            LIST_ROW
        } else {
            step
        };
        let rows = n.div_ceil(cols);
        self.page_scroll.set(rows as f32 * step + 8.0, view.h);

        let pos = self.page_scroll.pos;
        let first = (pos / step) as usize * cols;
        let last = (((pos + view.h) / step) as usize + 1) * cols;
        let mut tiles = Vec::new();
        for i in first..last.min(n) {
            let x = inner.x + (i % cols) as f32 * (tw + GAP);
            let y = view.y + (i / cols) as f32 * step - pos;
            if showing_parts {
                let r = RectF::new(x, y, tw, step - 4.0);
                self.draw_part(p, i, r, picture_h, &mut tiles);
            } else if list {
                let r = RectF::new(view.x + 8.0, y, view.w - 16.0, LIST_ROW);
                self.draw_line(p, i, r, &mut tiles);
            } else {
                let r = RectF::new(x, y, tw, step - 8.0);
                self.draw_tile(p, i, r, picture_h, &mut tiles);
            }
        }
        for (r, hit) in tiles {
            push_clipped(hits, r, hit, view);
        }
        if n == 0 && self.captures.loaded {
            let middle = RectF::new(view.x, view.y, view.w, view.h - BAR / 2.0);
            p.centered("No captures yet", middle, 13.5, theme::TEXT_DIM);
        }
        let c = &mut self.captures;
        let pixels: usize = c.thumbs.values().flatten().map(|t| t.px.len()).sum();
        if c.thumbs.len() > MAX_THUMBS || pixels > MAX_PIXELS {
            let shown = std::mem::take(&mut c.shown);
            c.thumbs.retain(|k, _| shown.contains(k));
        }

        // The line on top stays put.
        p.fades(view, &self.page_scroll, CARD);
        p.c.fill_rect(p.r(RectF::new(panel.x, panel.y, panel.w, BAR)), CARD);
        let cy = panel.y + BAR / 2.0;
        if showing_parts {
            let back = RectF::new(panel.x + 10.0, cy - 14.0, 28.0, 28.0);
            let hit = Hit::Capture(CapHit::Back);
            p.icon_button(back, Icon::Back, hit, None);
            hits.push((back, hit));
            p.text(
                Act::Parts.label(),
                back.right() + 8.0,
                cy + 5.0,
                13.5,
                theme::TEXT,
            );
            draw_zoom(p, inner.right(), cy, cols, column_range(inner.w), hits);
            return;
        }
        if self.captures.loaded && n > 0 {
            let count = if n == 1 {
                "1 capture".to_string()
            } else {
                format!("{n} captures")
            };
            p.text(&count, inner.x, cy + 5.0, 13.5, theme::TEXT_DIM);
        }
        let seg = RectF::new(inner.right() - 70.0, cy - 16.0, 70.0, 32.0);
        p.c.fill_rrect(p.r(seg), seg.h / 2.0 * p.s, CONTROL);
        for (k, (icon, is_list)) in [(Icon::Grid, false), (Icon::List, true)]
            .into_iter()
            .enumerate()
        {
            let cell = RectF::new(seg.x + 3.0 + 32.0 * k as f32, seg.y + 3.0, 32.0, 26.0);
            let hit = Hit::Capture(CapHit::View(is_list));
            let fill = if list == is_list {
                Some(SELECTED)
            } else {
                (p.hover == Some(hit)).then_some(CONTROL)
            };
            if let Some(fill) = fill {
                p.c.fill_rrect(p.r(cell), cell.h / 2.0 * p.s, fill);
            }
            icons::draw(p.c, icon, p.pt(cell.center()), 16.0 * p.s, theme::TEXT);
            hits.push((cell, hit));
        }
        if !list {
            let range = column_range(inner.w);
            draw_zoom(p, seg.x - 8.0, cy, cols, range, hits);
        }
    }

    /// Draw a preview into `r`, as big as it fits, or ask for it.
    fn draw_thumb(&mut self, p: &mut Painter, mut key: ThumbKey, r: RectF, radius: f32) {
        let c = &mut self.captures;
        key.big = r.w * p.s > gallery::THUMB.0 as f32;
        // The other size has to do until this one is there.
        let other = ThumbKey {
            big: !key.big,
            ..key.clone()
        };
        if !c.thumbs.contains_key(&key) {
            c.thumbs.insert(key.clone(), None);
            c.wanted.push(key.clone());
        }
        let ready = |k: &ThumbKey| c.thumbs.get(k).and_then(|t| t.as_ref());
        let found = ready(&key).map(|t| (t, key.big));
        if let Some((t, big)) = found.or_else(|| ready(&other).map(|t| (t, other.big))) {
            let (w, h) = (t.w as f32 / p.s, t.h as f32 / p.s);
            // Small pictures stay small, ones made small for a preview do not.
            let times = if big { 2 } else { 1 };
            let cut = t.w >= gallery::THUMB.0 * times || t.h >= gallery::THUMB.1 * times;
            let most = if cut { f32::MAX } else { 1.0 };
            let k = (r.w / w).min(r.h / h).min(most);
            let m = r.center();
            let dst = RectF::new(m.x - w * k / 2.0, m.y - h * k / 2.0, w * k, h * k);
            let dst = p.r(dst).round().to_f();
            p.c.draw_image(&t.px, t.w, t.h, dst, radius * p.s);
        }
        c.shown.extend([key, other]);
    }

    fn draw_preview(&mut self, p: &mut Painter, item: &Item, r: RectF, inset: f32) {
        match item.thumb() {
            Some(key) => {
                self.draw_thumb(p, key, r.inflate(-inset), (RADIUS - INSET).min(4.0));
            }
            None => icons::draw(
                p.c,
                Icon::Play,
                p.pt(r.center()),
                (r.h * 0.4).min(28.0) * p.s,
                theme::TEXT_DIM,
            ),
        }
    }

    fn draw_tile(
        &mut self,
        p: &mut Painter,
        i: usize,
        r: RectF,
        picture_h: f32,
        hits: &mut Vec<(RectF, Hit)>,
    ) {
        let item = self.captures.items[i].clone();
        let hover = on_item(p.hover, i);
        let pic = RectF::new(r.x, r.y, r.w, picture_h);
        let bg = if hover { CONTROL_HOVER } else { CONTROL };
        p.c.fill_rrect(p.r(pic), RADIUS * p.s, bg);
        self.draw_preview(p, &item, pic, INSET);
        hits.push((r, Hit::Capture(CapHit::Tile(i))));

        let text = |t: &str, em: f32| ellipsize(t, em * p.s, r.w * p.s);
        let (when, details) = (text(&gallery::when(item.time), 12.5), item.details());
        let details = text(&details, 11.5);
        p.text(&when, r.x + 2.0, pic.bottom() + 17.0, 12.5, theme::TEXT);
        p.text(
            &details,
            r.x + 2.0,
            pic.bottom() + 33.0,
            11.5,
            theme::TEXT_DIM,
        );
        // Two rows of buttons just fit on the smallest pictures.
        let edge = if picture_h < 72.0 { 4.0 } else { 6.0 };
        if hover {
            let right = pic.right() - edge;
            actions(p, &item, i, right, pic.y + edge + 14.0, true, hits);
        }
        if item.full.is_some() {
            let b = RectF::new(
                pic.right() - edge - 28.0,
                pic.bottom() - edge - 28.0,
                28.0,
                28.0,
            );
            let hit = Hit::Capture(CapHit::Do(Act::Parts, i));
            p.icon_button(b, Icon::Layers, hit, Some(TIP));
            hits.push((b, hit));
        }
    }

    fn draw_line(&mut self, p: &mut Painter, i: usize, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let item = self.captures.items[i].clone();
        let hover = on_item(p.hover, i);
        let cy = r.center().y;
        if hover {
            p.c.fill_rrect(p.r(r.inflate(-1.0)), RADIUS * p.s, CONTROL);
        }
        let pic = RectF::new(r.x + 8.0, cy - 22.0, 70.0, 44.0);
        p.c.fill_rrect(p.r(pic), RADIUS_SM * p.s, CONTROL);
        self.draw_preview(p, &item, pic, 2.0);
        hits.push((r, Hit::Capture(CapHit::Tile(i))));

        let mut right = r.right() - 8.0;
        if hover {
            right = actions(p, &item, i, right, cy, false, hits);
        }
        if item.full.is_some() {
            let b = RectF::new(right - 28.0, cy - 14.0, 28.0, 28.0);
            let hit = Hit::Capture(CapHit::Do(Act::Parts, i));
            p.icon_button(b, Icon::Layers, hit, None);
            hits.push((b, hit));
            right = b.x - 4.0;
        }
        let x = pic.right() + 12.0;
        let room = (right - x - 8.0) * p.s;
        let name = ellipsize(&item.name(), 13.0 * p.s, room);
        p.text(&name, x, cy - 3.0, 13.0, theme::TEXT);
        let sub = [gallery::when(item.time), item.details()];
        let sub: Vec<String> = sub.into_iter().filter(|s| !s.is_empty()).collect();
        let sub = ellipsize(&sub.join("  \u{00B7}  "), 11.5 * p.s, room);
        p.text(&sub, x, cy + 14.0, 11.5, theme::TEXT_DIM);
    }

    fn draw_part(
        &mut self,
        p: &mut Painter,
        i: usize,
        r: RectF,
        picture_h: f32,
        hits: &mut Vec<(RectF, Hit)>,
    ) {
        let Some(part) = self
            .captures
            .parts
            .as_ref()
            .and_then(|(_, l)| l.get(i))
            .cloned()
        else {
            return;
        };
        let hit = Hit::Capture(CapHit::Part(i));
        let pic = RectF::new(r.x, r.y, r.w, picture_h);
        p.control(pic, RADIUS, hit);
        let key = ThumbKey {
            path: part.image,
            crop: part.crop,
            big: false,
        };
        self.draw_thumb(p, key, pic.inflate(-INSET), RADIUS - INSET);
        let icon = match part.part {
            Part::Monitor(_) => Icon::ModeFull,
            Part::Window(_) => Icon::ModeWindow,
        };
        let cy = pic.bottom() + 14.0;
        let at = p.pt(Pt::new(r.x + 9.0, cy));
        icons::draw(p.c, icon, at, 15.0 * p.s, theme::TEXT_DIM);
        let label = ellipsize(&part.label, 12.5 * p.s, (r.w - 24.0) * p.s);
        p.text(&label, r.x + 22.0, cy + 4.5, 12.5, theme::TEXT);
        hits.push((r, hit));
    }

    // ---- on top of the window ----------------------------------------------

    /// How many options fit at once.
    fn option_rows(&self) -> usize {
        (((self.view.1 - HEADER - MARGIN - 12.0 - FIND) / MENU_ROW) as usize).clamp(1, 10)
    }

    pub(super) fn draw_popup(&mut self, p: &mut Painter) {
        let (vw, vh) = self.view;
        if let Some(text) = &self.captures.notice {
            let w = text::ui().measure(text, 12.5 * p.s) / p.s + 28.0;
            let r = RectF::new(
                (vw + self.side() - MARGIN - w) / 2.0,
                vh - MARGIN - 46.0,
                w,
                34.0,
            );
            p.c.fill_rrect(p.r(r), RADIUS * p.s, TIP);
            p.centered(text, r, 12.5, theme::TEXT);
        }
        let Some(popup) = self.captures.popup.clone() else {
            return;
        };
        let alpha = match self.captures.popup_at {
            Some(at) => at.elapsed().as_secs_f32() / POPUP_FADE.as_secs_f32(),
            None => 1.0,
        };
        if alpha >= 1.0 {
            self.captures.popup_at = None;
        }
        let keep = |w: f32, h: f32, x: f32, y: f32| {
            let x = x.min(vw - 8.0 - w).max(8.0);
            let y = y.min(vh - 8.0 - h).max(HEADER);
            RectF::new(x.round(), y.round(), w, h)
        };
        let (s, hover) = (p.s, p.hover);
        let measure = |t: &str| text::ui().measure(t, 13.0 * s) / s;
        let entry = |i: usize| Hit::Capture(CapHit::Entry(i));
        let mut hits = Vec::new();
        match &popup {
            Popup::Menu { item, at } => {
                let acts = entries(item);
                let w = acts.iter().map(|a| measure(a.label())).fold(0.0, f32::max) + 60.0;
                // Deleting stands apart from the rest.
                let h = acts.len() as f32 * MENU_ROW + 8.0 + 12.0;
                let frame = keep(w, h, at.x, at.y);
                let rows: Vec<RectF> = (0..acts.len())
                    .map(|i| {
                        let apart = if acts[i] == Act::Delete { 8.0 } else { 0.0 };
                        let y = frame.y + 6.0 + i as f32 * MENU_ROW + apart;
                        RectF::new(frame.x + 6.0, y, w - 12.0, MENU_ROW)
                    })
                    .collect();
                p.c.layer(alpha, 0.0, 0.0, |c| {
                    let mut p = Painter { c, s, hover };
                    p.popup(frame);
                    for (i, (act, r)) in acts.iter().zip(&rows).enumerate() {
                        let col = if *act == Act::Delete {
                            theme::DANGER
                        } else {
                            theme::TEXT
                        };
                        p.entry(*r, act.label(), Some(act.icon()), col, entry(i));
                    }
                });
                hits.push((frame, Hit::Capture(CapHit::Entry(usize::MAX))));
                hits.extend(rows.into_iter().enumerate().map(|(i, r)| (r, entry(i))));
            }
            Popup::Options { choice, under } => {
                let options = choice.options();
                let now = choice.value(&self.cfg).to_string();
                let found = self.found_options();
                let rows = options.len().min(self.option_rows());
                let n = found.len().min(rows);
                let first = self.captures.popup_first.min(found.len() - n);
                let shown = &found[first..first + n];
                let picked = self.captures.pick.and_then(|k| found.get(k));
                // The pointer and the keyboard never light up two lines.
                let lit = picked.map(|i| entry(*i)).or(hover);
                let widest = options.iter().map(|o| measure(o.1)).fold(0.0, f32::max);
                let w = (widest + 60.0).max(under.w);
                // It keeps its size while the search narrows it down.
                let h = FIND + rows as f32 * MENU_ROW + 12.0;
                let frame = keep(w, h, under.right() - w, under.bottom() + 4.0);
                let field = RectF::new(frame.x + 6.0, frame.y + 6.0, w - 12.0, FIND - 6.0);
                let list = RectF::new(frame.x, frame.y + FIND, w, h - FIND);
                let row = |k: usize| {
                    let y = list.y + 6.0 + k as f32 * MENU_ROW;
                    RectF::new(frame.x + 6.0, y, w - 12.0, MENU_ROW)
                };
                let bar = Scroll {
                    pos: first as f32,
                    content: found.len() as f32,
                    view: rows as f32,
                };
                let find = &self.captures.find;
                let clear_hit = Hit::Capture(CapHit::ClearFind);
                let clear = std::cell::Cell::new(None);
                p.c.layer(alpha, 0.0, 0.0, |c| {
                    let mut p = Painter { c, s, hover };
                    p.popup(frame);
                    p.c.fill_rrect(p.r(field), field.h / 2.0 * s, CONTROL);
                    let at = p.pt(Pt::new(field.x + 17.0, field.center().y));
                    icons::draw(p.c, Icon::Search, at, 16.0 * s, theme::TEXT_DIM);
                    let b = p.search_text(field, 34.0, 13.0, find, true, 1.0, clear_hit);
                    clear.set(b);
                    p.hover = lit;
                    for (k, i) in shown.iter().enumerate() {
                        let (value, label) = options[*i];
                        let icon = (value == now).then_some(Icon::Check);
                        p.entry(row(k), label, icon, theme::TEXT, entry(*i));
                    }
                    if shown.is_empty() {
                        p.centered("Nothing found", row(0), 13.0, theme::TEXT_DIM);
                    }
                    p.scrollbar(list, &bar);
                });
                hits.push((frame, Hit::Capture(CapHit::Find)));
                hits.extend(clear.get().map(|r| (r, clear_hit)));
                hits.extend(shown.iter().enumerate().map(|(k, i)| (row(k), entry(*i))));
            }
            Popup::Delete(_) | Popup::ClearFull => {
                let (title, lines) = match &popup {
                    Popup::Delete(item) => {
                        let bin = if cfg!(windows) {
                            "It goes to the recycle bin."
                        } else {
                            "It goes to the trash."
                        };
                        let full = item
                            .full
                            .is_some()
                            .then_some("Its full capture is deleted for good.");
                        ("Delete this capture?", vec![Some(bin), full])
                    }
                    _ => (
                        "Delete all full captures?",
                        vec![
                            Some("Your pictures stay, but the windows and"),
                            Some("screens kept with them are gone for good."),
                        ],
                    ),
                };
                let lines: Vec<&str> = lines.into_iter().flatten().collect();
                let (w, h) = (320.0, 104.0 + 18.0 * lines.len() as f32);
                let frame = keep(w, h, (vw - w) / 2.0, (vh - h) / 2.0);
                let ok = RectF::new(
                    frame.right() - 16.0 - 88.0,
                    frame.bottom() - 48.0,
                    88.0,
                    32.0,
                );
                let cancel = RectF::new(ok.x - 8.0 - 88.0, ok.y, 88.0, 32.0);
                let (yes, no) = (Hit::Capture(CapHit::Confirm), Hit::Capture(CapHit::Dismiss));
                p.c.layer(alpha, 0.0, 0.0, |c| {
                    let mut p = Painter { c, s, hover };
                    let all = p.r(RectF::new(0.0, 0.0, vw, vh));
                    p.c.fill_rect(all, Color::rgba(0, 0, 0, 120));
                    p.popup(frame);
                    let x = frame.x + 18.0;
                    p.text(title, x, frame.y + 32.0, 15.0, theme::TEXT);
                    for (i, line) in lines.iter().enumerate() {
                        let y = frame.y + 56.0 + 18.0 * i as f32;
                        p.text(line, x, y, 12.5, theme::TEXT_DIM);
                    }
                    let fill = if hover == Some(no) {
                        CONTROL_HOVER
                    } else {
                        CONTROL
                    };
                    p.c.fill_rrect(p.r(cancel), cancel.h / 2.0 * s, fill);
                    p.centered("Cancel", cancel, 12.5, theme::TEXT);
                    let red = if hover == Some(yes) { 1.0 } else { 0.85 };
                    p.c.fill_rrect(p.r(ok), ok.h / 2.0 * s, theme::DANGER.alpha(red));
                    p.centered("Delete", ok, 12.5, Color::WHITE);
                });
                hits.push((frame, Hit::Capture(CapHit::Entry(usize::MAX))));
                hits.push((cancel, no));
                hits.push((ok, yes));
            }
        }
        self.captures.popup_hits = hits;
    }
}

/// Whether the pointer is on capture `i` or a button on it.
fn on_item(hover: Option<Hit>, i: usize) -> bool {
    matches!(hover, Some(Hit::Capture(CapHit::Tile(n) | CapHit::Do(_, n))) if n == i)
}

/// What the menu of a capture offers.
fn entries(item: &Item) -> Vec<Act> {
    let mut acts = Vec::new();
    if !item.video {
        acts.push(Act::Edit);
        if item.full.is_some() {
            acts.push(Act::Parts);
        }
    }
    acts.push(Act::Open);
    if !item.video {
        acts.push(Act::Copy);
    }
    acts.extend([Act::Reveal, Act::Delete]);
    acts
}

/// The buttons on a capture, ending at `right`. Returns where they begin.
fn actions(
    p: &mut Painter,
    item: &Item,
    i: usize,
    right: f32,
    cy: f32,
    solid: bool,
    hits: &mut Vec<(RectF, Hit)>,
) -> f32 {
    let mut x = right;
    for act in [Act::Delete, Act::Open, Act::Edit] {
        if act == Act::Edit && item.video {
            continue;
        }
        let r = RectF::new(x - 28.0, cy - 14.0, 28.0, 28.0);
        let hit = Hit::Capture(CapHit::Do(act, i));
        let back = match act {
            Act::Delete => Some(theme::DANGER),
            _ => solid.then_some(TIP),
        };
        p.icon_button(r, act.icon(), hit, back);
        hits.push((r, hit));
        x = r.x - 4.0;
    }
    x
}

/// The buttons that make the pictures smaller and bigger, ending at `right`.
fn draw_zoom(
    p: &mut Painter,
    right: f32,
    cy: f32,
    cols: usize,
    (fewest, most): (usize, usize),
    hits: &mut Vec<(RectF, Hit)>,
) {
    let seg = RectF::new(right - 70.0, cy - 16.0, 70.0, 32.0);
    p.c.fill_rrect(p.r(seg), seg.h / 2.0 * p.s, CONTROL);
    for (k, (icon, zoom, on)) in [
        (Icon::ZoomOut, Zoom::Out, cols < most),
        (Icon::ZoomIn, Zoom::In, cols > fewest),
    ]
    .into_iter()
    .enumerate()
    {
        let cell = RectF::new(seg.x + 3.0 + 32.0 * k as f32, seg.y + 3.0, 32.0, 26.0);
        let hit = Hit::Capture(CapHit::Zoom(zoom));
        if on && p.hover == Some(hit) {
            p.c.fill_rrect(p.r(cell), cell.h / 2.0 * p.s, CONTROL);
        }
        let col = if on {
            theme::TEXT
        } else {
            theme::ICON_DISABLED
        };
        icons::draw(p.c, icon, p.pt(cell.center()), 16.0 * p.s, col);
        if on {
            hits.push((cell, hit));
        }
    }
}

impl Painter<'_, '_> {
    /// An icon that lights up under the pointer, on `back` if it has to
    /// stand out from a picture.
    pub(super) fn icon_button(&mut self, r: RectF, icon: Icon, hit: Hit, back: Option<Color>) {
        let radius = r.h / 2.0 * self.s;
        if let Some(back) = back {
            self.c.fill_rrect(self.r(r), radius, back);
        }
        if self.hover == Some(hit) {
            self.c.fill_rrect(self.r(r), radius, CONTROL_HOVER);
        }
        icons::draw(
            self.c,
            icon,
            self.pt(r.center()),
            16.0 * self.s,
            theme::TEXT,
        );
    }

    /// What is typed into the search field `r`, from `x` in it, with a
    /// button to clear it (returns where that is).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn search_text(
        &mut self,
        r: RectF,
        x: f32,
        em: f32,
        query: &str,
        caret: bool,
        alpha: f32,
        clear_hit: Hit,
    ) -> Option<RectF> {
        let (x, cy) = (r.x + x, r.center().y);
        let mut end = x;
        let mut clear = None;
        if query.is_empty() {
            self.text("Search", x, cy + 4.8, em, theme::TEXT_DIM.alpha(alpha));
        } else {
            let d = (r.h - 6.0).min(28.0);
            let b = RectF::new(r.right() - d - 4.0, cy - d / 2.0, d, d);
            // The end of a long search stays in view.
            let room = (b.x - x - 4.0) * self.s;
            let mut shown = query;
            while text::ui().measure(shown, em * self.s) > room {
                let mut rest = shown.chars();
                rest.next();
                shown = rest.as_str();
            }
            self.text(shown, x, cy + 4.8, em, theme::TEXT.alpha(alpha));
            end += text::ui().measure(shown, em * self.s) / self.s + 1.5;
            self.icon_button(b, Icon::Close, clear_hit, None);
            clear = Some(b);
        }
        if caret {
            // Beside the first letter of "Search", not on it.
            let end = if query.is_empty() { x - 2.5 } else { end };
            let caret = RectF::new(end, cy - 8.0, 1.5, 16.0);
            self.c.fill_rect(self.r(caret), theme::ACCENT.alpha(alpha));
        }
        clear
    }

    /// The surface of a menu or question.
    fn popup(&mut self, r: RectF) {
        let r = self.r(r);
        self.c.shadow(r, PANEL_RADIUS * self.s, 14.0 * self.s, 0.5);
        self.c.fill_rrect(r, PANEL_RADIUS * self.s, POPUP);
    }

    fn entry(&mut self, r: RectF, label: &str, icon: Option<Icon>, col: Color, hit: Hit) {
        if self.hover == Some(hit) {
            self.c.fill_rrect(self.r(r), RADIUS * self.s, CONTROL_HOVER);
        }
        let cy = r.center().y;
        if let Some(icon) = icon {
            let at = self.pt(Pt::new(r.x + 17.0, cy));
            icons::draw(self.c, icon, at, 16.0 * self.s, col);
        }
        self.text(label, r.x + 34.0, cy + 4.8, 13.0, col);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Status;

    fn item(n: i64, full: bool, video: bool) -> Item {
        Item {
            path: format!("Krab_{n}.{}", if video { "mp4" } else { "png" }).into(),
            time: n,
            w: if video { 0 } else { 100 },
            h: if video { 0 } else { 50 },
            video,
            full: full.then(|| "full".into()),
        }
    }

    fn page(items: Vec<Item>) -> Settings {
        let status = std::array::from_fn(|_| Status::Off);
        let mut s = Settings::new(Config::default(), status, false, false);
        s.set_captures(items, 0);
        s.show(CAPTURES);
        frame(&mut s);
        s
    }

    fn frame(s: &mut Settings) {
        let (w, h) = (SIZE.0 as u32, SIZE.1 as u32);
        s.render(&mut vec![0u32; (w * h) as usize], w, h, 1.0);
    }

    fn point_at(s: &mut Settings, hit: CapHit) {
        frame(s);
        let hit = Hit::Capture(hit);
        let all = s.captures.popup_hits.iter().chain(&s.hits);
        let found = all.filter(|(_, h)| *h == hit).map(|(r, _)| *r).next();
        let c = found.unwrap_or_else(|| panic!("no {hit:?}")).center();
        s.pointer_moved(c.x, c.y);
        frame(s);
    }

    fn click(s: &mut Settings, hit: CapHit) -> Vec<Action> {
        point_at(s, hit);
        s.click()
    }

    #[test]
    fn a_click_edits_a_picture_and_plays_a_recording() {
        for view in [false, true] {
            let mut s = page(vec![item(1, false, false), item(2, false, true)]);
            click(&mut s, CapHit::View(view));
            // Away from the buttons that show up under the pointer.
            frame(&mut s);
            let at = |s: &Settings, i| {
                let hit = Hit::Capture(CapHit::Tile(i));
                let r = s.hits.iter().find(|(_, h)| *h == hit).unwrap().0;
                (r.x + 10.0, r.bottom() - 10.0)
            };
            let (x, y) = at(&s, 0);
            s.pointer_moved(x, y);
            let edit = Action::EditCapture("Krab_1.png".into(), None);
            assert_eq!(s.click(), vec![edit]);
            let (x, y) = at(&s, 1);
            s.pointer_moved(x, y);
            assert_eq!(s.click(), vec![Action::OpenFile("Krab_2.mp4".into())]);
        }
    }

    #[test]
    fn deleting_asks_first() {
        let mut s = page(vec![item(1, false, false), item(2, false, false)]);
        point_at(&mut s, CapHit::Tile(0));
        assert!(click(&mut s, CapHit::Do(Act::Delete, 0)).is_empty());
        // Nothing behind the question reacts.
        s.pointer_moved(30.0, 120.0);
        assert!(s.click().is_empty());
        assert!(s.captures.popup.is_none() && s.captures.items.len() == 2);

        point_at(&mut s, CapHit::Tile(0));
        click(&mut s, CapHit::Do(Act::Delete, 0));
        assert_eq!(
            click(&mut s, CapHit::Confirm),
            vec![Action::DeleteCapture("Krab_1.png".into())]
        );
        assert_eq!(s.captures.items, [item(2, false, false)]);
    }

    #[test]
    fn the_right_click_menu_offers_what_fits_the_capture() {
        use Act::*;
        let all = [Edit, Parts, Open, Copy, Reveal, Delete];
        assert_eq!(entries(&item(1, true, false)), all);
        assert_eq!(entries(&item(1, false, true)), [Open, Reveal, Delete]);
        let mut s = page(vec![item(1, false, false)]);
        point_at(&mut s, CapHit::Tile(0));
        s.right_click();
        assert_eq!(
            click(&mut s, CapHit::Entry(3)),
            vec![Action::Reveal("Krab_1.png".into())]
        );
        assert!(s.captures.popup.is_none());
        // Escape closes a menu before it closes the window.
        point_at(&mut s, CapHit::Tile(0));
        s.right_click();
        assert!(s.step_back());
        assert!(!s.step_back());
    }

    #[test]
    fn one_window_of_a_full_capture_can_be_edited() {
        let mut s = page(vec![item(1, true, false)]);
        let asked = click(&mut s, CapHit::Do(Act::Parts, 0));
        assert_eq!(asked, vec![Action::ShowParts("full".into())]);
        let part = |part| PartInfo {
            part,
            label: "A".into(),
            image: "a.png".into(),
            crop: None,
        };
        s.show_parts(vec![part(Part::Monitor(0)), part(Part::Window(5))]);
        assert_eq!(
            click(&mut s, CapHit::Part(1)),
            vec![Action::EditCapture(
                "Krab_1.png".into(),
                Some(Part::Window(5))
            )]
        );
        click(&mut s, CapHit::Back);
        frame(&mut s);
        assert!(s.captures.parts.is_none());
    }

    #[test]
    fn only_previews_in_view_are_asked_for_and_once() {
        let mut s = page((0..500).map(|n| item(n, false, false)).collect());
        let wanted = s.take_wanted();
        assert!((3..30).contains(&wanted.len()), "{}", wanted.len());
        frame(&mut s);
        assert!(s.take_wanted().is_empty());
        s.pointer_moved(400.0, 300.0);
        s.scroll(-10_000.0);
        frame(&mut s);
        let last = s.take_wanted();
        assert!(last.iter().any(|k| k.path.as_os_str() == "Krab_499.png"));
    }

    #[test]
    fn the_pictures_get_bigger_and_smaller() {
        let mut s = page((0..60).map(|n| item(n, true, false)).collect());
        let width = |s: &Settings| {
            let tile = |h: &Hit| matches!(h, Hit::Capture(CapHit::Tile(_)));
            s.hits.iter().find(|(_, h)| tile(h)).unwrap().0.w
        };
        let has = |s: &Settings, zoom| {
            let hit = Hit::Capture(CapHit::Zoom(zoom));
            s.hits.iter().any(|(_, h)| *h == hit)
        };
        let normal = width(&s);
        // Each step shows, up to one picture in a row.
        let mut last = normal;
        while has(&s, Zoom::In) {
            assert_eq!(click(&mut s, CapHit::Zoom(Zoom::In)), [Action::Save]);
            frame(&mut s);
            assert!(width(&s) > last);
            last = width(&s);
        }
        assert!(last > 400.0);
        assert!(s.zoom(Zoom::In).is_empty());
        while has(&s, Zoom::Out) {
            assert_eq!(click(&mut s, CapHit::Zoom(Zoom::Out)), [Action::Save]);
            frame(&mut s);
            assert!(width(&s) < last);
            last = width(&s);
        }
        assert!(last < normal);
        assert!(s.zoom(Zoom::Out).is_empty());
        // The buttons on the smallest picture stay apart.
        point_at(&mut s, CapHit::Tile(0));
        let on = |h: &Hit| matches!(h, Hit::Capture(CapHit::Do(_, 0)));
        let buttons: Vec<RectF> = s.hits.iter().filter(|h| on(&h.1)).map(|h| h.0).collect();
        assert_eq!(buttons.len(), 4);
        for (i, a) in buttons.iter().enumerate() {
            for b in &buttons[i + 1..] {
                let apart =
                    a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y;
                assert!(apart, "{a:?} {b:?}");
            }
        }
        assert_eq!(s.zoom(Zoom::Reset), [Action::Save]);
        frame(&mut s);
        assert_eq!(width(&s), normal);

        // A touchpad turns the wheel in small bits.
        assert!(s.zoom_wheel(0.5).is_empty());
        assert_eq!(s.zoom_wheel(0.5), [Action::Save]);
        // A list has no pictures to zoom.
        click(&mut s, CapHit::View(true));
        frame(&mut s);
        assert!(!has(&s, Zoom::In) && !s.can_zoom());
    }

    #[test]
    fn zooming_keeps_the_place_and_asks_for_sharp_previews() {
        let mut s = page((0..500).map(|n| item(n, false, false)).collect());
        s.take_wanted();
        s.pointer_moved(400.0, 300.0);
        s.scroll(-60.0);
        frame(&mut s);
        let first = |s: &Settings| {
            s.hits.iter().find_map(|(_, h)| match h {
                Hit::Capture(CapHit::Tile(i)) => Some(*i),
                _ => None,
            })
        };
        let before = first(&s).unwrap();
        assert!(before > 20);
        s.zoom(Zoom::In);
        s.zoom(Zoom::In);
        s.take_wanted();
        let (w, h) = (SIZE.0 as u32 * 2, SIZE.1 as u32 * 2);
        s.render(&mut vec![0u32; (w * h) as usize], w, h, 2.0);
        assert!(first(&s).unwrap().abs_diff(before) <= 3);
        let wanted = s.take_wanted();
        assert!(!wanted.is_empty() && wanted.iter().all(|k| k.big));
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(bytes(0), "0 KB");
        assert_eq!(bytes(1_500), "2 KB");
        assert_eq!(bytes(34_900_000), "34 MB");
        assert_eq!(bytes(1_250_000_000), "1.2 GB");
    }
}
