//! A picture edited in a window of its own instead of over the whole
//! monitor: title bar, edges, and where the picture goes at any size.

use super::*;
use crate::gfx::text;
use crate::titlebar::{self, Control};
use winit::window::ResizeDirection;

/// The smallest window the toolbars and menus fit in (logical pixels).
pub const MIN_WINDOW: (f32, f32) = (720.0, 520.0);
/// Height of the top bar.
const TOP: f32 = 40.0;
/// Free space beside, above (top bar) and below (tools, colours) the picture.
const SIDE: f32 = 48.0;
const ABOVE: f32 = TOP + 24.0;
const BELOW: f32 = 112.0;

/// The answers to "Save your changes?".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Cancel,
    Discard,
    Copy,
    Save,
}

/// What a press on the window itself does, rather than one on the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowHit {
    Control(Control),
    /// Move the window.
    Drag,
    Resize(ResizeDirection),
}

/// How big the window for editing an `iw` x `ih` picture starts on a `mw` x
/// `mh` monitor. `None` if the picture is as big as the monitor, or the
/// monitor is too small for a window.
pub fn window_size(iw: u32, ih: u32, scale: f32, mw: u32, mh: u32) -> Option<(u32, u32)> {
    let px = |v: f32| (v * scale).round() as u32;
    let (min_w, min_h) = (px(MIN_WINDOW.0), px(MIN_WINDOW.1));
    let (max_w, max_h) = (mw * 9 / 10, mh * 9 / 10);
    if (iw >= mw && ih >= mh) || min_w > max_w || min_h > max_h {
        return None;
    }
    Some((
        (iw + px(2.0 * SIDE)).clamp(min_w, max_w),
        (ih + px(ABOVE + BELOW)).clamp(min_h, max_h),
    ))
}

/// Where an `iw` x `ih` picture goes in a `w` x `h` window: (scale, x, y).
fn place(iw: u32, ih: u32, scale: f32, w: u32, h: u32) -> (f32, f32, f32) {
    let room_w = (w as f32 - 2.0 * SIDE * scale).max(1.0);
    let room_h = (h as f32 - (ABOVE + BELOW) * scale).max(1.0);
    let k = (room_w / iw.max(1) as f32)
        .min(room_h / ih.max(1) as f32)
        .min(1.0);
    let x = (SIDE * scale + (room_w - iw as f32 * k) / 2.0).floor();
    let y = (ABOVE * scale + (room_h - ih as f32 * k) / 2.0).floor();
    (k, x.min(w as f32 - 1.0), y.min(h as f32 - 1.0))
}

impl Overlay {
    /// Edit `picture` in a window of its own; `picture.at` is chosen here.
    pub fn set_picture_window(&mut self, mut picture: Picture) {
        self.windowed = true;
        let spot = place(picture.w, picture.h, self.scale, self.w, self.h);
        self.px = picture.placed(self.w, self.h, spot);
        picture.at = picture.rect_at(spot);
        self.set_picture(picture);
        self.restored = None;
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        self.dirty |= self.fullscreen != on;
        self.fullscreen = on;
    }

    /// The window moved to a monitor with another scale.
    pub fn set_scale(&mut self, scale: f32) {
        let scale = scale.max(0.5);
        if self.windowed && scale != self.scale {
            self.scale = scale;
            self.relayout(self.w, self.h);
        }
    }

    /// The window is `w` x `h` now: put the picture and everything drawn on
    /// it, undo steps included, where they belong at that size.
    pub(super) fn relayout(&mut self, w: u32, h: u32) {
        let Some(pic) = &mut self.picture else {
            return;
        };
        let spot = place(pic.w, pic.h, self.scale, w, h);
        let (old, new) = (pic.at, pic.rect_at(spot));
        self.px = pic.placed(w, h, spot);
        pic.at = new;
        (self.w, self.h) = (w, h);

        let k = new.w / old.w.max(1.0);
        let (dx, dy) = (new.x - old.x * k, new.y - old.y * k);
        let pt = |p: Pt| Pt::new(p.x * k + dx, p.y * k + dy);
        let rect = |r: RectF| RectF::new(r.x * k + dx, r.y * k + dy, r.w * k, r.h * k);
        let marks = |list: &mut Vec<Annotation>| {
            for a in list {
                *a = a.mapped(k, dx, dy);
            }
        };
        let strings = |list: &mut Vec<(RectF, String)>| {
            for (r, _) in list {
                *r = rect(*r);
            }
        };
        self.drag = Drag::None;
        self.draft = None;
        self.menu = None;
        self.zoom = 1.0;
        self.view = Pt::new(0.0, 0.0);
        self.prev = None;
        self.layer = None;
        marks(&mut self.annotations);
        strings(&mut self.translated_strings);
        for step in self.undo.iter_mut().chain(&mut self.redo) {
            marks(&mut step.annotations);
            strings(&mut step.translated_strings);
            step.rect = step.rect.map(rect);
        }
        if let Some(edit) = &mut self.text_edit {
            edit.pos = pt(edit.pos);
            edit.tip = edit.tip.map(pt);
        }
        if let Some(sel) = &mut self.sel {
            sel.rect = rect(sel.rect);
            if let Some(mask) = &mut sel.mask {
                let poly: Vec<Pt> = mask.poly.iter().map(|p| pt(*p)).collect();
                sel.mask = Mask::new(poly, &new);
            }
        }
        self.ann_version += 1;
        self.dirty = true;
    }

    /// In a window the picture is never without a selection: there is no
    /// screen to select something else on.
    pub(super) fn keep_picture_selected(&mut self) {
        if !self.windowed || self.sel.is_some() || !matches!(self.drag, Drag::None) {
            return;
        }
        if let Some(at) = self.picture.as_ref().map(|p| p.at) {
            self.set_selection(at, None);
        }
    }

    /// Whether closing now would lose something: markup on a new snip, or any
    /// change to a picture opened for editing.
    pub fn has_changes(&self) -> bool {
        let Some(sel) = self.sel.as_ref().filter(|_| !self.live) else {
            return false;
        };
        let typed = |e: &TextEdit| !e.text.trim().is_empty();
        let typed = self.text_edit.as_ref().is_some_and(typed);
        let Some(before) = &self.baseline else {
            // Before a recording there is nothing to save yet.
            return self.ui.kind == Kind::Snip && (typed || !self.annotations.is_empty());
        };
        // The window may have another size by now.
        let (rect, markup) = match &self.picture {
            Some(pic) => (pic.at, &[][..]),
            None => (before.rect, &before.markup[..]),
        };
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        let r = sel.rect;
        let same_area = near(r.x, rect.x)
            && near(r.y, rect.y)
            && near(r.right(), rect.right())
            && near(r.bottom(), rect.bottom())
            && sel.mask.as_ref().map(|m| &m.poly) == before.lasso.as_ref();
        !same_area
            || self.annotations != markup
            || self.opts.frame.is_some() != before.framed
            || typed
    }

    /// The picture is a file: offer to replace it.
    pub fn set_replaceable(&mut self, on: bool) {
        self.replaceable = on;
    }

    /// Close, after asking if that would lose changes.
    pub fn request_close(&mut self) {
        if !self.has_changes() {
            self.outcome = Some(Outcome::Cancel);
            return;
        }
        self.commit_text();
        self.drag = Drag::None;
        self.draft = None;
        self.menu = None;
        self.hover_btn = None;
        self.asking = true;
        self.dirty = true;
    }

    pub fn is_asking(&self) -> bool {
        self.asking
    }

    fn answer(&mut self, answer: Answer) {
        self.asking = false;
        match answer {
            Answer::Cancel => {}
            Answer::Discard => self.outcome = Some(Outcome::Cancel),
            Answer::Copy => self.finish(Finish::SaveCopy),
            Answer::Save => self.finish(Finish::Save),
        }
    }

    pub(super) fn question_key(&mut self, key: Key) {
        match key {
            Key::Escape => self.answer(Answer::Cancel),
            Key::Enter => self.answer(*self.answers().last().unwrap_or(&Answer::Cancel)),
            _ => {}
        }
    }

    pub(super) fn question_button(&mut self, button: Button, pressed: bool) {
        self.dirty = true;
        // It counts where the button is let go.
        if button == Button::Left && !pressed {
            if let Some(answer) = self.answer_hit() {
                self.answer(answer);
            }
        }
    }

    pub(super) fn question_cursor(&self) -> CursorKind {
        match self.answer_hit() {
            Some(_) => CursorKind::Pointer,
            None => CursorKind::Default,
        }
    }

    fn answer_hit(&self) -> Option<Answer> {
        let (_, buttons) = self.question_layout();
        let on = |(r, _): &(RectF, Answer)| r.contains(self.mouse);
        buttons.into_iter().find(on).map(|(_, a)| a)
    }

    /// What can be answered; the last one is the suggestion.
    fn answers(&self) -> &'static [Answer] {
        const ALL: &[Answer] = &[Answer::Cancel, Answer::Discard, Answer::Copy, Answer::Save];
        if self.replaceable {
            ALL
        } else {
            &ALL[..3]
        }
    }

    /// The question and its buttons, in pixels.
    pub(super) fn question_layout(&self) -> (RectF, Vec<(RectF, Answer)>) {
        let s = self.scale;
        let (w, h) = self.logical_size();
        let answers = self.answers();
        let (fw, fh) = (answers.len() as f32 * 108.0 + 24.0, 122.0);
        let (x, y) = (((w - fw) / 2.0).round(), ((h - fh) / 2.0).round());
        let px = |x: f32, y: f32, w: f32, h: f32| RectF::new(x * s, y * s, w * s, h * s);
        let button = |i: usize| px(x + 16.0 + i as f32 * 108.0, y + fh - 48.0, 100.0, 32.0);
        let buttons = answers.iter().enumerate().map(|(i, a)| (button(i), *a));
        (px(x, y, fw, fh), buttons.collect())
    }

    pub(super) fn draw_question(&self, c: &mut Canvas) {
        if !self.asking {
            return;
        }
        let s = self.scale;
        let face = text::ui();
        let all = RectF::new(0.0, 0.0, self.w as f32, self.h as f32);
        c.fill_rect(all, Color::rgba(0, 0, 0, 120));
        let (frame, buttons) = self.question_layout();
        c.panel(frame, 14.0 * s, s);
        let (x, y) = (frame.x + 18.0 * s, frame.y);
        let title = "Save your changes?";
        face.draw(c, title, x, y + 32.0 * s, 15.0 * s, theme::TEXT);
        let line = if self.replaceable {
            "Save replaces the picture. Save copy keeps the old one too."
        } else {
            "They are lost if you don't save them."
        };
        face.draw(c, line, x, y + 56.0 * s, 12.5 * s, theme::TEXT_DIM);
        let hover = self.answer_hit();
        for (r, answer) in buttons {
            let over = hover == Some(answer);
            let label = match answer {
                Answer::Cancel => "Cancel",
                Answer::Discard => "Don't save",
                // A new snip is no copy of anything.
                Answer::Copy if self.baseline.is_none() => "Save",
                Answer::Copy => "Save copy",
                Answer::Save => "Save",
            };
            let fill = (self.answers().last() == Some(&answer)).then_some(if over {
                theme::ACCENT_HOVER
            } else {
                theme::ACCENT
            });
            let quiet = if over {
                titlebar::HOVER
            } else {
                Color::rgba(255, 255, 255, 16)
            };
            c.fill_rrect(r, r.h / 2.0, fill.unwrap_or(quiet));
            let m = r.center();
            face.draw_centered(c, label, m.x, m.y, 12.5 * s, theme::TEXT);
        }
    }

    /// The size of `r` on the picture, which may be shown smaller than it is.
    pub(super) fn shown_size(&self, r: RectF) -> (i32, i32) {
        let k = self.picture.as_ref().map_or(1.0, |p| p.w as f32 / p.at.w);
        let size = |v: f32| (v * k).round() as i32;
        (size(r.w), size(r.h))
    }

    pub(super) fn window_controls(&self) -> [(RectF, Control); 3] {
        titlebar::controls(self.w as f32 / self.scale, TOP)
    }

    fn logical_size(&self) -> (f32, f32) {
        (self.w as f32 / self.scale, self.h as f32 / self.scale)
    }

    /// What the pointer is on, if that belongs to the window.
    pub fn window_hit(&self) -> Option<WindowHit> {
        let free = self.windowed && self.menu.is_none() && matches!(self.drag, Drag::None);
        if !free || !self.cursor_inside {
            return None;
        }
        let p = Pt::new(self.mouse.x / self.scale, self.mouse.y / self.scale);
        let (w, h) = self.logical_size();
        if !self.fullscreen {
            if let Some(edge) = titlebar::edge_at(p, w, h) {
                return Some(WindowHit::Resize(edge));
            }
        }
        let on = |(r, _): &(RectF, Control)| r.contains(p);
        if let Some((_, control)) = self.window_controls().into_iter().find(on) {
            return Some(WindowHit::Control(control));
        }
        let bar = p.y < TOP && !self.bars().contains(self.mouse);
        (bar || self.beside_picture()).then_some(WindowHit::Drag)
    }

    /// Whether the pointer is on the empty space around the picture, with
    /// nothing open or picked that a click there would end.
    fn beside_picture(&self) -> bool {
        // Near the edge are the handles of the selection.
        let near = |pic: &Picture| pic.at.inflate(16.0 * self.scale).contains(self.cursor);
        self.zoom <= 1.0
            && !self.asking
            && !self.palette
            && self.text_edit.is_none()
            && self.picked.is_none()
            && !self.picture.as_ref().is_some_and(near)
            && !self.bars().contains(self.mouse)
    }

    /// Height of the title bar in pixels; nothing else goes there.
    pub(super) fn title_height(&self) -> f32 {
        if self.windowed {
            TOP * self.scale
        } else {
            0.0
        }
    }

    /// The top bar: it has the colour of the window, so that only what is on
    /// it stands out.
    pub(super) fn draw_title(&self, c: &mut Canvas, bars: &layout::Bars) {
        if !self.windowed {
            return;
        }
        let s = self.scale;
        let strip = RectF::new(0.0, 0.0, self.w as f32, self.title_height());
        c.fill_rect(
            strip,
            Color::from_u32(render::dim(theme::PANEL_SOLID.to_u32())),
        );
        if let Some(r) = self.sel.as_ref().map(|s| s.rect) {
            let (w, h) = self.shown_size(r);
            let label = format!("{w} \u{00D7} {h}");
            let width = self.w as f32 / s;
            titlebar::draw_title(c, s, width, TOP, &label);
        }
        for bar in &bars.top {
            for slot in &bar.slots {
                self.draw_slot(c, slot.btn, slot.rect);
            }
        }
        let hover = match self.window_hit() {
            Some(WindowHit::Control(control)) => Some(control),
            _ => None,
        };
        titlebar::draw_controls(c, s, &self.window_controls(), hover, self.fullscreen);
    }
}

pub(super) fn hit_cursor(hit: WindowHit) -> CursorKind {
    use ResizeDirection::*;
    match hit {
        WindowHit::Control(_) => CursorKind::Pointer,
        WindowHit::Drag => CursorKind::Default,
        WindowHit::Resize(edge) => match edge {
            North | South => CursorKind::ResizeNs,
            East | West => CursorKind::ResizeEw,
            NorthEast | SouthWest => CursorKind::ResizeNesw,
            NorthWest | SouthEast => CursorKind::ResizeNwse,
        },
    }
}
