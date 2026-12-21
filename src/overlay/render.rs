//! Drawing the overlay: dimmed screenshot, selection, markup and toolbars.

use super::layout::{Bar, Bars};
use super::{edit_size, Btn, Drag, Kind, Mode, Overlay, Win};
use crate::annotate::{Annotation, Shape, Source, Tool};
use crate::geom::{merge_rects, Pt, RectF, RectI};
use crate::gfx::{icons, text, theme, Canvas, Color};
use std::time::{Duration, Instant};
use tiny_skia::{BlendMode, LineCap, LineJoin, PathBuilder, Stroke, StrokeDash, Transform};

/// How long something takes to fade in.
pub(super) const FADE: Duration = Duration::from_millis(130);
/// How long the message at the top takes to fade out.
pub(super) const FADE_OUT: Duration = Duration::from_millis(220);
/// Time between the frames of a fade.
pub(super) const FRAME: Duration = Duration::from_millis(12);

/// Chrome that fades in when it appears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// The toolbar; `true` is the one shown once an area is selected.
    Toolbar(bool),
    Props,
    Palette,
    Apps,
    Tooltip,
    /// A menu, by its serial number.
    Menu(u64),
}

/// Fade-in progress `age` into it, eased out (fast start, soft landing).
fn ease(age: Duration) -> f32 {
    let t = (age.as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Darken a row of pixels to ~44% brightness. Branch-free, so the compiler
/// vectorizes it; a 4K frame takes a couple of milliseconds.
#[inline]
fn dim_row(dst: &mut [u32], src: &[u32]) {
    for (d, s) in dst.iter_mut().zip(src) {
        *d = dim(*s);
    }
}

#[inline(always)]
pub(super) fn dim(p: u32) -> u32 {
    let half = (p >> 1) & 0x007F_7F7F;
    let sixteenth = (p >> 4) & 0x000F_0F0F;
    0xFF00_0000 | (half - sixteenth)
}

#[inline]
fn mix(a: u32, b: u32, t: u32) -> u32 {
    // a * (255 - t) + b * t, per channel
    let inv = 255 - t;
    let ch =
        |shift: u32| ((((a >> shift) & 0xFF) * inv + ((b >> shift) & 0xFF) * t) / 255) << shift;
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

/// The parts of a frame that decide what the next frame must repaint.
pub(super) struct PrevFrame {
    size: (u32, u32),
    bright: Option<RectI>,
    preview: Option<u64>,
    masked: bool,
    version: u64,
    draft: Option<RectI>,
    chrome: Vec<RectI>,
}

/// The selection with its finished markup, rendered once.
pub(super) struct Layer {
    rect: RectI,
    version: u64,
    px: Vec<u32>,
}

struct FrameInfo {
    bars: Bars,
    over_bar: bool,
    full: RectI,
    idle: bool,
    dragging_rect: Option<RectI>,
    hover_target: Option<RectI>,
    sel_rect: Option<RectI>,
    /// Shown undimmed.
    bright: Option<RectI>,
    /// A freeform mask shapes the bright area.
    masked: bool,
    /// Where the markup being drawn right now can paint.
    draft_rect: Option<RectI>,
}

impl Overlay {
    /// Adapt to a surface whose size differs from the captured image (rare:
    /// fractional scaling on some compositors, or a window that is still
    /// settling into full screen). The capture itself is never degraded: the
    /// original pixels are kept and every size is resampled from them, so the
    /// overlay is pixel-exact again as soon as the sizes match.
    fn ensure_size(&mut self, w: u32, h: u32) {
        if (w, h) == (self.w, self.h) {
            return;
        }
        if self.windowed {
            return self.relayout(w, h);
        }
        // Resampling starts from the capture as taken, not an isolated window.
        self.restore_patch();
        let (src, sw, sh) = match self.original.take() {
            Some(original) => original,
            None => (std::mem::take(&mut self.px), self.w, self.h),
        };
        if (w, h) == (sw, sh) {
            self.px = src;
        } else {
            let mut px = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                let sy = (y as u64 * sh as u64 / h as u64) as u32;
                let row = (sy * sw) as usize;
                for x in 0..w {
                    let sx = (x as u64 * sw as u64 / w as u64) as usize;
                    px.push(src[row + sx]);
                }
            }
            self.px = px;
            self.original = Some((src, sw, sh));
        }
        self.app_hover = None;
        let before = self.w;
        let (kx, ky) = (w as f32 / sw as f32, h as f32 / sh as f32);
        let scale = |r: RectI| {
            RectF::new(
                r.x as f32 * kx,
                r.y as f32 * ky,
                r.w as f32 * kx,
                r.h as f32 * ky,
            )
            .round()
        };
        self.windows = self
            .captured_windows
            .iter()
            .map(|win| Win {
                rect: scale(win.rect),
                full: scale(win.full),
                ..*win
            })
            .collect();
        self.w = w;
        self.h = h;
        self.prev = None;
        self.layer = None;
        self.zoom = 1.0;
        self.view = Pt::new(0.0, 0.0);
        self.clear_selection();
        if before > 0 {
            self.restore_again(w as f32 / before as f32);
        }
    }

    /// Everything the frame depends on, computed once per frame.
    fn frame_info(&self) -> FrameInfo {
        let bars = self.bars();
        let over_bar = bars.contains(self.mouse);
        let full = RectI::new(0, 0, self.w as i32, self.h as i32);
        let idle = matches!(self.drag, Drag::None | Drag::Button(_));
        let dragging_rect = match self.drag {
            Drag::NewRect { start } => Some(
                RectF::from_points(start, self.cursor)
                    .round()
                    .intersect(&self.area().round()),
            ),
            _ => None,
        };
        let pointed = self.cursor_inside && !over_bar;
        let hover_target = (self.sel.is_none() && idle)
            .then(|| match self.ui.mode {
                Mode::Window if self.remote_preview.is_some() => self
                    .windows
                    .iter()
                    .find(|win| Some(win.id) == self.remote_preview)
                    .map(|win| win.rect),
                Mode::Window if self.app_hover.is_some() => self.hover_window,
                Mode::Window if pointed => Some(self.hover_window.unwrap_or(full)),
                Mode::Fullscreen if pointed => Some(full),
                _ => None,
            })
            .flatten();
        let sel_rect = self
            .sel
            .as_ref()
            .map(|sel| sel.rect.round().intersect(&full));
        let bright = sel_rect
            .or(dragging_rect)
            .or(hover_target)
            .filter(|r| !r.is_empty());
        let masked = bright.is_some()
            && self
                .sel
                .as_ref()
                .and_then(|s| s.mask.as_ref())
                .is_some_and(|m| Some(m.rect) == bright);
        let draft_rect = match (&self.draft, bright) {
            (Some(d), Some(b)) => {
                let r = d
                    .bounds()
                    .inflate(d.width * 2.0 + 12.0 * self.scale)
                    .round_out()
                    .intersect(&b);
                (!r.is_empty()).then_some(r)
            }
            _ => None,
        };
        FrameInfo {
            bars,
            over_bar,
            full,
            idle,
            dragging_rect,
            hover_target,
            sel_rect,
            bright,
            masked,
            draft_rect,
        }
    }

    /// Note which parts this frame shows and since when, so the ones that
    /// just appeared fade in.
    fn track_fades(&mut self, f: &FrameInfo) {
        let now = self.now();
        self.frame_time = now;
        let mut parts = Vec::new();
        if f.bars.main.is_some() {
            parts.push(Part::Toolbar(self.sel.is_some()));
        }
        if f.bars.props.is_some() {
            parts.push(Part::Props);
        }
        if !f.bars.palette.is_empty() {
            parts.push(Part::Palette);
        }
        if f.bars.apps.is_some() {
            parts.push(Part::Apps);
        }
        if f.idle && self.menu.is_none() && self.hover_btn.is_some() {
            parts.push(Part::Tooltip);
        }
        if let Some(m) = &self.menu {
            parts.push(Part::Menu(m.serial));
        }
        let prev = self.shown.take();
        let shown: Vec<(Part, Option<Instant>)> = parts
            .into_iter()
            .map(|p| {
                let since = match &prev {
                    // What the first frame shows is simply there.
                    None => None,
                    Some(prev) => match prev.iter().find(|(q, _)| *q == p) {
                        Some((_, t)) => *t,
                        // Something new starts one frame into its fade, so
                        // it shows at once.
                        None => Some(now.checked_sub(FRAME).unwrap_or(now)),
                    },
                };
                (p, since)
            })
            .collect();
        let ends = shown
            .iter()
            .filter_map(|(_, t)| *t)
            .chain(self.flash.as_ref().map(|(_, t)| *t))
            .map(|t| t + FADE)
            .filter(|end| *end > now)
            .max();
        self.fade_until = ends.filter(|_| self.opts.animate);
        self.shown = Some(shown);
    }

    /// How far `part` has faded in this frame, 0..=1.
    fn fade(&self, part: Part) -> f32 {
        if !self.opts.animate {
            return 1.0;
        }
        self.shown
            .iter()
            .flatten()
            .find(|(p, _)| *p == part)
            .and_then(|(_, t)| *t)
            .map_or(1.0, |t| ease(self.frame_time.saturating_duration_since(t)))
    }

    /// Keep the selection with its finished markup rendered in one buffer,
    /// so frames copy it instead of redrawing every annotation.
    fn update_layer(&mut self, f: &FrameInfo) {
        let rect = match (self.sel.is_some(), f.bright) {
            (true, Some(b)) if !self.annotations.is_empty() => b,
            _ => {
                self.layer = None;
                return;
            }
        };
        if self
            .layer
            .as_ref()
            .is_some_and(|l| l.rect == rect && l.version == self.ann_version)
        {
            return;
        }
        let mut px = self.layer.take().map(|l| l.px).unwrap_or_default();
        px.clear();
        px.reserve((rect.w * rect.h) as usize);
        let w = self.w as usize;
        for y in rect.y..rect.bottom() {
            let o = y as usize * w;
            px.extend_from_slice(&self.px[o + rect.x as usize..o + rect.right() as usize]);
        }
        {
            let src = Source {
                px: &self.px,
                w: self.w,
                h: self.h,
            };
            let mut c = Canvas::new(&mut px, rect.w as u32, rect.h as u32)
                .with_offset(-rect.x as f32, -rect.y as f32);
            for a in &self.annotations {
                a.draw(&mut c, &src, self.scale);
            }
        }
        self.layer = Some(Layer {
            rect,
            version: self.ann_version,
            px,
        });
    }

    /// Paint the screenshot part of the frame (bright inside the selection,
    /// dimmed elsewhere, markup on top) for `region` into `dst`, whose first
    /// pixel is the region's top-left corner and whose rows are `stride`
    /// pixels apart.
    fn paint_base(&self, dst: &mut [u32], stride: usize, region: RectI, f: &FrameInfo) {
        let w = self.w as usize;
        let at = |y: i32, x: i32| (y - region.y) as usize * stride + (x - region.x) as usize;
        let inside = f
            .bright
            .map(|b| b.intersect(&region))
            .filter(|b| !b.is_empty());
        if let Some(b) = inside {
            let layer = self
                .preview
                .as_ref()
                .and_then(|p| p.pixels.as_deref().map(|px| (p.win.rect, px)))
                .or_else(|| self.layer.as_ref().map(|l| (l.rect, l.px.as_slice())))
                .filter(|(rect, _)| Some(*rect) == f.bright);
            let n = b.w as usize;
            for y in b.y..b.bottom() {
                let d = at(y, b.x);
                match layer {
                    Some((rect, px)) => {
                        let o = (y - rect.y) as usize * rect.w as usize + (b.x - rect.x) as usize;
                        dst[d..d + n].copy_from_slice(&px[o..o + n]);
                    }
                    None => {
                        let o = y as usize * w + b.x as usize;
                        dst[d..d + n].copy_from_slice(&self.px[o..o + n]);
                    }
                }
            }
            if let (Some(draft), Some(dr)) = (&self.draft, f.draft_rect) {
                if !dr.intersect(&region).is_empty() {
                    let src = Source {
                        px: &self.px,
                        w: self.w,
                        h: self.h,
                    };
                    let rows = region.h as usize;
                    let mut c = Canvas::new(&mut dst[..stride * rows], stride as u32, rows as u32)
                        .with_offset(-region.x as f32, -region.y as f32);
                    draft.draw(&mut c, &src, self.scale);
                }
            }
        }
        // Dim everything outside the bright rect; this also clips the draft.
        let (x0, x1) = (region.x, region.right());
        for y in region.y..region.bottom() {
            let s = y as usize * w;
            let d = at(y, x0);
            let mut dim_span = |a: i32, b: i32| {
                if a < b {
                    let n = (b - a) as usize;
                    let (da, sa) = (d + (a - x0) as usize, s + a as usize);
                    if self.live {
                        // Nothing to dim on a transparent layer.
                        dst[da..da + n].fill(0);
                    } else {
                        dim_row(&mut dst[da..da + n], &self.px[sa..sa + n]);
                    }
                }
            };
            match f.bright {
                Some(b) if y >= b.y && y < b.bottom() => {
                    dim_span(x0, b.x.clamp(x0, x1));
                    dim_span(b.right().clamp(x0, x1), x1);
                }
                _ => dim_span(x0, x1),
            }
        }
        if f.masked {
            if let Some(m) = self.sel.as_ref().and_then(|s| s.mask.as_ref()) {
                let r = m.rect.intersect(&region);
                for y in r.y..r.bottom() {
                    let mrow = (y - m.rect.y) as usize * m.rect.w as usize;
                    for x in r.x..r.right() {
                        let cov = m.a[mrow + (x - m.rect.x) as usize];
                        if cov != 255 {
                            let dimmed = dim(self.px[y as usize * w + x as usize]);
                            let px = &mut dst[at(y, x)];
                            *px = if cov == 0 {
                                dimmed
                            } else {
                                mix(dimmed, *px, cov as u32)
                            };
                        }
                    }
                }
            }
        }
    }

    /// Render the whole frame into `buf`.
    pub fn render(&mut self, buf: &mut [u32], w: u32, h: u32) {
        self.render_frame(buf, w, h, false);
    }

    /// Render a frame. With `incremental`, `buf` must still hold the frame
    /// this overlay rendered last; only what changed since is repainted and
    /// the changed rects are returned (to present just those). `None` means
    /// the whole buffer was repainted.
    pub fn render_frame(
        &mut self,
        buf: &mut [u32],
        w: u32,
        h: u32,
        incremental: bool,
    ) -> Option<Vec<RectI>> {
        if w == 0 || h == 0 || buf.len() != (w * h) as usize {
            return None;
        }
        self.ensure_size(w, h);
        self.keep_picture_selected();
        self.update_preview();
        let f = self.frame_info();
        if f.bars.apps.is_some() {
            self.load_icons();
        }
        self.track_fades(&f);
        self.update_layer(&f);
        if self.zoom > 1.0 {
            self.render_zoomed(buf, w, h, &f);
            return None;
        }

        // Where the toolbars, loupe, labels and menu land this frame.
        let mut chrome = Vec::new();
        self.draw_chrome(&mut Canvas::measure(w, h, &mut chrome), &f);
        let chrome = merge_rects(&chrome, f.full, 48);

        let preview = self
            .preview
            .as_ref()
            .filter(|p| p.pixels.is_some())
            .map(|p| p.win.id);
        let prev = self.prev.take().filter(|p| incremental && p.size == (w, h));
        let damage = prev.map(|p| {
            let mut d: Vec<RectI> = Vec::new();
            d.extend(&p.chrome);
            d.extend(&chrome);
            if p.version != self.ann_version || p.preview != preview {
                d.extend(p.bright);
                d.extend(f.bright);
            } else if p.bright != f.bright || p.masked != f.masked {
                match (p.bright, f.bright) {
                    // The overlap of both looks the same in both frames.
                    (Some(a), Some(b)) if !p.masked && !f.masked => {
                        d.extend(a.subtract(&b));
                        d.extend(b.subtract(&a));
                    }
                    (a, b) => {
                        d.extend(a);
                        d.extend(b);
                    }
                }
            }
            d.extend(p.draft);
            d.extend(f.draft_rect);
            merge_rects(&d, f.full, 12)
        });

        match &damage {
            None => self.paint_base(buf, w as usize, f.full, &f),
            Some(rects) => {
                let mut tmp = std::mem::take(&mut self.scratch);
                for r in rects {
                    let n = (r.w * r.h) as usize;
                    tmp.clear();
                    tmp.resize(n, 0);
                    self.paint_base(&mut tmp, r.w as usize, *r, &f);
                    for (i, y) in (r.y..r.bottom()).enumerate() {
                        let o = y as usize * w as usize + r.x as usize;
                        let rw = r.w as usize;
                        buf[o..o + rw].copy_from_slice(&tmp[i * rw..(i + 1) * rw]);
                    }
                }
                self.scratch = tmp;
            }
        }
        // Every chrome pixel lies inside the damage, which was just
        // restored to the plain screenshot, so drawing it over is exact.
        self.draw_chrome(&mut Canvas::new(buf, w, h), &f);
        self.prev = Some(PrevFrame {
            size: (w, h),
            bright: f.bright,
            preview,
            masked: f.masked,
            version: self.ann_version,
            draft: f.draft_rect,
            chrome,
        });
        damage
    }

    /// A zoomed-in frame: the visible part of the screenshot with its markup
    /// is painted at its own size, magnified into `buf` pixel for pixel, and
    /// the chrome is drawn on top at its normal size. Always a full repaint.
    fn render_zoomed(&mut self, buf: &mut [u32], w: u32, h: u32, f: &FrameInfo) {
        let z = self.zoom;
        let vis = RectF::new(self.view.x, self.view.y, w as f32 / z, h as f32 / z)
            .round_out()
            .intersect(&f.full);
        if vis.is_empty() {
            return;
        }
        let (vw, vh) = (vis.w as usize, vis.h as usize);
        let mut tmp = std::mem::take(&mut self.scratch);
        tmp.clear();
        tmp.resize(vw * vh, 0);
        self.paint_base(&mut tmp, vw, vis, f);
        if self.text_edit.is_some() {
            let mut c = Canvas::new(&mut tmp, vw as u32, vh as u32)
                .with_offset(-vis.x as f32, -vis.y as f32);
            self.draw_text_edit(&mut c);
        }
        let column = |x: u32| {
            let sx = (self.view.x + (x as f32 + 0.5) / z).floor() as i32 - vis.x;
            sx.clamp(0, vis.w - 1) as usize
        };
        let cols: Vec<usize> = (0..w).map(column).collect();
        let (w, h) = (w as usize, h as usize);
        let mut last: Option<usize> = None;
        for y in 0..h {
            let sy = ((self.view.y + (y as f32 + 0.5) / z).floor() as i32 - vis.y)
                .clamp(0, vis.h - 1) as usize;
            let row = y * w;
            if last == Some(sy) {
                // The same screenshot row again: copy the row above.
                buf.copy_within(row - w..row, row);
            } else {
                let src = &tmp[sy * vw..(sy + 1) * vw];
                for (d, x) in buf[row..row + w].iter_mut().zip(&cols) {
                    *d = src[*x];
                }
            }
            last = Some(sy);
        }
        self.scratch = tmp;
        self.draw_chrome(&mut Canvas::new(buf, w as u32, h as u32), f);
        // The next frame at actual size must repaint everything.
        self.prev = None;
    }

    /// Selection outlines, toolbars, loupe, labels and menus: everything
    /// drawn on top of the screenshot, at its normal size even while zoomed.
    fn draw_chrome(&self, c: &mut Canvas, f: &FrameInfo) {
        if self.live_idle {
            return;
        }
        let s = self.scale;
        let bars = &f.bars;
        let (sel_rect, dragging_rect) = (f.sel_rect, f.dragging_rect);
        let mask = self.sel.as_ref().and_then(|sel| sel.mask.as_ref());
        let idle = f.idle;

        if matches!(self.drag, Drag::None) {
            for (bounds, _) in self.qr_targets() {
                let r = self.rect_to_screen(bounds).inflate(5.0 * s);
                let arm = (18.0 * s).min(r.w.min(r.h) * 0.25);
                let color = if bounds.contains(self.cursor) {
                    Color::WHITE
                } else {
                    theme::ACCENT
                };
                for (x, dx) in [(r.x, arm), (r.right(), -arm)] {
                    for (y, dy) in [(r.y, arm), (r.bottom(), -arm)] {
                        let corner = Pt::new(x, y);
                        for (width, ink) in [(5.0, Color::rgba(0, 0, 0, 180)), (3.0, color)] {
                            c.line(corner, Pt::new(x + dx, y), width * s, ink);
                            c.line(corner, Pt::new(x, y + dy), width * s, ink);
                        }
                    }
                }
            }
        }
        // --- selection chrome -----------------------------------------------
        if let Some(r) = f
            .hover_target
            .filter(|_| sel_rect.is_none() && dragging_rect.is_none())
        {
            let inset = self.rect_to_screen(r.to_f()).inflate(-s);
            c.stroke_rrect(inset, 0.0, 2.0 * s, theme::ACCENT);
        }
        let framed = sel_rect.or(dragging_rect).filter(|_| !self.quick);
        if let Some(r) = framed.filter(|r| !r.is_empty()) {
            let rf = self.rect_to_screen(r.to_f());
            match mask {
                Some(m) => self.draw_lasso(c, &m.poly, true),
                None => {
                    c.stroke_rrect(rf.inflate(0.5 * s), 0.0, 1.0 * s, Color::rgba(0, 0, 0, 90));
                    c.stroke_rrect(rf.inflate(0.75 * s), 0.0, 1.5 * s, theme::ACCENT);
                }
            }
            if self.adjustable() && self.picked.is_none() && !matches!(self.drag, Drag::Move { .. })
            {
                for (_, hp) in Self::handle_points(rf) {
                    c.fill_circle(hp, 4.6 * s, theme::ACCENT);
                    c.fill_circle(hp, 3.0 * s, Color::WHITE);
                }
            }
            // An edit window has it in its top bar.
            if !self.live && !self.windowed {
                self.draw_size_label(c, rf, self.shown_size(r.to_f()), bars.above);
            }
        }
        if let Drag::Lasso { pts } = &self.drag {
            self.draw_lasso(c, pts, false);
        }
        self.draw_markup_chrome(c, idle);
        // --- text being typed (part of the picture while zoomed) --------------
        if self.zoom == 1.0 {
            self.draw_text_edit(c);
        }

        self.draw_title(c, bars);
        self.draw_toolbars(c, f);
        self.draw_question(c);
    }

    /// The picked object's frame and handles, and an outline on the object
    /// the select tool would pick.
    fn draw_markup_chrome(&self, c: &mut Canvas, idle: bool) {
        if self.sel.is_none() {
            return;
        }
        let s = self.scale;
        let hovered = self
            .hover_markup
            .filter(|i| idle && Some(*i) != self.picked)
            .and_then(|i| self.annotations.get(i));
        if let Some(a) = hovered {
            match a.ends() {
                Some((p, q)) => c.line(
                    self.to_screen(p),
                    self.to_screen(q),
                    1.5 * s,
                    theme::ACCENT.alpha(0.8),
                ),
                None => {
                    let r = self.rect_to_screen(a.frame()).inflate(3.0 * s);
                    c.stroke_rrect(r, 3.0 * s, 1.5 * s, theme::ACCENT.alpha(0.8));
                }
            }
        }
        let Some(a) = self.picked_markup() else {
            return;
        };
        if a.ends().is_none() {
            let r = self.rect_to_screen(a.frame()).inflate(4.0 * s);
            dashed_rect(c, r, 2.6 * s, s, Color::rgba(0, 0, 0, 90));
            dashed_rect(c, r, 1.2 * s, s, theme::ACCENT);
        }
        for (_, q) in a.grips() {
            let q = self.to_screen(q);
            let r = RectF::new(q.x - 4.5 * s, q.y - 4.5 * s, 9.0 * s, 9.0 * s);
            c.fill_rrect(r, 2.5 * s, Color::WHITE);
            c.stroke_rrect(r, 2.5 * s, 1.5 * s, theme::ACCENT);
        }
    }

    /// The text being typed, with its frame and caret.
    fn draw_text_edit(&self, c: &mut Canvas) {
        let s = self.scale;
        if let Some(edit) = &self.text_edit {
            let em = self.text_em();
            let (tw, th) = edit_size(edit, em);
            let src = Source {
                px: &self.px,
                w: self.w,
                h: self.h,
            };
            let (sel_start, sel_end) = if edit.cursor <= edit.anchor {
                (edit.cursor, edit.anchor)
            } else {
                (edit.anchor, edit.cursor)
            };
            if sel_start != sel_end {
                let metrics = text::ui().metrics(em);
                let mut line_start = 0;
                for (line_no, line) in edit.text.split('\n').enumerate() {
                    let line_end = line_start + line.len();
                    let a = sel_start.max(line_start).min(line_end);
                    let b = sel_end.max(line_start).min(line_end);
                    if a < b {
                        let before = &edit.text[line_start..a];
                        let selected = &edit.text[a..b];
                        let x = edit.pos.x + text::ui().measure(before, em);
                        let y = edit.pos.y + line_no as f32 * metrics.line_height;
                        c.fill_rect(
                            RectF::new(
                                x,
                                y,
                                text::ui().measure(selected, em).max(2.0),
                                metrics.line_height,
                            ),
                            theme::ACCENT.alpha(0.45),
                        );
                    }
                    line_start = line_end.saturating_add(1);
                }
            }
            let shape = match edit.tip {
                Some(tip) => Shape::Callout {
                    tip,
                    pos: edit.pos,
                    text: edit.text.clone(),
                    size: em,
                },
                None => Shape::Text {
                    pos: edit.pos,
                    text: edit.text.clone(),
                    size: em,
                },
            };
            Annotation {
                shape,
                color: self.color,
                width: 0.0,
            }
            .draw(c, &src, s);
            let frame = RectF::new(
                edit.pos.x - 5.0 * s,
                edit.pos.y - 3.0 * s,
                tw.max(6.0 * s) + 10.0 * s,
                th + 6.0 * s,
            );
            // A callout's bubble already shows where the text goes.
            if let Some(p) = crate::gfx::rrect_path(frame, 3.0 * s).filter(|_| edit.tip.is_none()) {
                let stroke = Stroke {
                    width: 1.0 * s,
                    line_cap: LineCap::Butt,
                    line_join: LineJoin::Round,
                    dash: StrokeDash::new(vec![4.0 * s, 3.0 * s], 0.0),
                    ..Stroke::default()
                };
                c.stroke_path_ex(
                    &p,
                    &stroke,
                    Color::rgba(255, 255, 255, 200),
                    BlendMode::SourceOver,
                    Transform::identity(),
                );
            }
            let m = text::ui().metrics(em);
            let before = &edit.text[..edit.cursor.min(edit.text.len())];
            let line_start = before.rfind('\n').map_or(0, |i| i + 1);
            let line = &before[line_start..];
            let line_no = before.bytes().filter(|b| *b == b'\n').count();
            let cx = edit.pos.x + text::ui().measure(line, em) + 1.5 * s;
            let cy = edit.pos.y + line_no as f32 * m.line_height;
            // Inside a callout the caret sits on the bubble's colour.
            let caret = match edit.tip {
                Some(_) if self.color.luma() > 170.0 => Color::rgb(0x1C, 0x1C, 0x1E),
                Some(_) => Color::WHITE,
                None => self.color,
            };
            c.line(
                Pt::new(cx, cy + 2.0 * s),
                Pt::new(cx, cy + m.line_height - 2.0 * s),
                1.6 * s,
                caret,
            );
        }
    }

    /// Toolbars, tooltips, loupe, messages and menus.
    fn draw_toolbars(&self, c: &mut Canvas, f: &FrameInfo) {
        let s = self.scale;
        let bars = &f.bars;
        let idle = f.idle;
        // --- toolbars ---------------------------------------------------------
        // Each fades in as it appears; the palette also slides out of the
        // toolbar.
        c.layer(
            self.fade(Part::Toolbar(self.sel.is_some())),
            0.0,
            0.0,
            |c| {
                for bar in bars.main.iter().chain(&bars.main2) {
                    self.draw_bar(c, bar);
                }
            },
        );
        if let Some(bar) = &bars.props {
            c.layer(self.fade(Part::Props), 0.0, 0.0, |c| self.draw_bar(c, bar));
        }
        if let Some(first) = bars.palette.first() {
            let a = self.fade(Part::Palette);
            let below = bars.main.as_ref().is_some_and(|m| first.rect.y > m.rect.y);
            let dy = (1.0 - a) * 6.0 * s * if below { -1.0 } else { 1.0 };
            c.layer(a, 0.0, dy, |c| {
                for bar in &bars.palette {
                    self.draw_bar(c, bar);
                }
            });
        }
        if let Some(list) = &bars.apps {
            // It drops out of the toolbar.
            let a = self.fade(Part::Apps);
            c.layer(a, 0.0, (a - 1.0) * 6.0 * s, |c| self.draw_app_list(c, list));
        }
        if idle && self.menu.is_none() {
            // The list already tells what the window button does.
            let told = |b: &Btn| bars.apps.is_some() && *b == Btn::Mode(Mode::Window);
            if let Some(btn) = self.hover_btn.filter(|b| !told(b)) {
                c.layer(self.fade(Part::Tooltip), 0.0, 0.0, |c| {
                    self.draw_tooltip(c, bars, btn)
                });
            }
        }

        // --- helpers ----------------------------------------------------------
        let picking = self.tool == Tool::Pipette
            && self
                .sel
                .as_ref()
                .is_some_and(|sel| sel.rect.contains(self.cursor));
        let selecting = self.sel.is_none()
            && self.ui.mode == Mode::Rect
            && matches!(self.drag, Drag::None | Drag::NewRect { .. });
        let resizing = matches!(self.drag, Drag::Resize { .. });
        if self.cursor_inside
            && !f.over_bar
            && self.menu.is_none()
            && (picking || ((selecting || resizing) && self.opts.loupe))
        {
            self.draw_loupe(c);
        }
        if self.sel.is_none() && matches!(self.drag, Drag::None) {
            let hint = match (self.ui.kind, self.ui.mode) {
                (Kind::Snip, Mode::Rect | Mode::Freeform) if self.opts.scroll => {
                    "Drag around the area that scrolls"
                }
                (Kind::Snip, Mode::Rect | Mode::Freeform) if self.opts.quick_text => {
                    "Drag around the text to copy"
                }
                (Kind::Record, Mode::Window) => "Click the window to record",
                (Kind::Record, Mode::Fullscreen) => "Click to record this screen",
                (Kind::Record, _) => "Drag to choose the area to record",
                (_, Mode::Rect) => "Drag to select an area",
                (_, Mode::Freeform) => "Draw around what you want to capture",
                (_, Mode::Window) if bars.apps.is_some() => "Click a window or choose it above",
                (_, Mode::Window) => "Click a window",
                (_, Mode::Fullscreen) => "Click to capture this screen",
            };
            self.draw_pill(
                c,
                &format!("{hint}   \u{00B7}   Esc to cancel"),
                self.h as f32 - 64.0 * s,
                false,
            );
        }
        if self.zoom > 1.0 {
            self.draw_zoom_badge(c);
        }
        if let Some((msg, since)) = &self.flash {
            let (a, dy) = self.flash_fade(*since);
            c.layer(a, 0.0, dy, |c| self.draw_pill(c, msg, 70.0 * s, true));
        }
        if let (Some(m), Some((frame, _))) = (&self.menu, self.menu_layout()) {
            // The menu drops out of what opened it.
            let a = self.fade(Part::Menu(m.serial));
            let from = m.anchor.map_or(m.at, |r| r.center());
            let dir = if frame.center().y >= from.y {
                -1.0
            } else {
                1.0
            };
            c.layer(a, 0.0, dir * (1.0 - a) * 5.0 * s, |c| self.draw_menu(c));
        }
    }

    /// Opacity and vertical offset of the message at the top: it drops in
    /// and fades out at the end.
    fn flash_fade(&self, since: Instant) -> (f32, f32) {
        if !self.opts.animate {
            return (1.0, 0.0);
        }
        let age = self.frame_time.saturating_duration_since(since) + FRAME;
        let shown = ease(age);
        let left = super::FLASH_TIME.saturating_sub(age).as_secs_f32() / FADE_OUT.as_secs_f32();
        (
            shown.min(left.clamp(0.0, 1.0)),
            -(1.0 - shown) * 8.0 * self.scale,
        )
    }

    /// How far the view is zoomed in, in a corner at the top.
    fn draw_zoom_badge(&self, c: &mut Canvas) {
        let s = self.scale;
        let em = theme::FONT * s;
        let face = text::ui();
        let label = format!("{:.0} %", self.zoom * 100.0);
        let hint = if cfg!(target_os = "macos") {
            "Cmd+0 for actual size"
        } else {
            "Ctrl+0 for actual size"
        };
        let (lw, hw) = (face.measure(&label, em), face.measure(hint, em));
        let icon = 16.0 * s;
        let pw = 10.0 * s + icon + 6.0 * s + lw + 14.0 * s + hw + 12.0 * s;
        // In an edit window on the right, clear of the tooltips on the left.
        let x = if self.windowed {
            self.w as f32 - pw - 12.0 * s
        } else {
            12.0 * s
        };
        let r = RectF::new(
            x.round(),
            (self.title_height() + 12.0 * s).round(),
            pw,
            28.0 * s,
        );
        c.shadow(r, r.h / 2.0, 8.0 * s, 0.4);
        c.fill_rrect(r, r.h / 2.0, theme::PANEL);
        let cy = r.y + r.h / 2.0;
        let mut x = r.x + 10.0 * s;
        icons::draw(
            c,
            icons::Icon::ZoomIn,
            Pt::new(x + icon / 2.0, cy),
            icon,
            theme::ICON,
        );
        x += icon + 6.0 * s;
        x += face.draw(
            c,
            &label,
            x,
            face.baseline_for_center(cy, em),
            em,
            theme::TEXT,
        );
        c.fill_circle(Pt::new(x + 7.0 * s, cy), 1.6 * s, theme::TEXT_DIM);
        face.draw(
            c,
            hint,
            x + 14.0 * s,
            face.baseline_for_center(cy, em),
            em,
            theme::TEXT_DIM,
        );
    }

    fn draw_lasso(&self, c: &mut Canvas, pts: &[Pt], closed: bool) {
        if pts.len() < 2 {
            return;
        }
        let pts: Vec<Pt> = pts.iter().map(|p| self.to_screen(*p)).collect();
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].x, pts[0].y);
        for p in &pts[1..] {
            pb.line_to(p.x, p.y);
        }
        if closed {
            pb.close();
        }
        if let Some(path) = pb.finish() {
            c.stroke_path(&path, 3.0 * self.scale, Color::rgba(0, 0, 0, 70));
            c.stroke_path(&path, 1.6 * self.scale, theme::ACCENT);
        }
    }

    /// `sel` in window pixels, `size` the selection's size in screenshot pixels.
    fn draw_size_label(&self, c: &mut Canvas, sel: RectF, size: (i32, i32), bar_above: bool) {
        let s = self.scale;
        let label = format!("{} \u{00D7} {}", size.0, size.1);
        let em = theme::FONT * s;
        let tw = text::ui().measure(&label, em);
        let (pw, ph) = (tw + 20.0 * s, 24.0 * s);
        let outside_y = sel.y - ph - 7.0 * s;
        let y = if outside_y < 4.0 * s || bar_above {
            sel.y + 7.0 * s
        } else {
            outside_y
        };
        let x = (sel.x + if y > sel.y { 7.0 * s } else { 0.0 })
            .clamp(4.0 * s, (self.w as f32 - pw - 4.0 * s).max(4.0 * s));
        let r = RectF::new(x.round(), y.round(), pw, ph);
        c.fill_rrect(r, r.h / 2.0, theme::PANEL);
        text::ui().draw_centered(c, &label, r.x + r.w / 2.0, r.y + r.h / 2.0, em, theme::TEXT);
    }

    fn draw_pill(&self, c: &mut Canvas, msg: &str, y: f32, accent: bool) {
        let s = self.scale;
        let em = theme::FONT * s;
        let tw = text::ui().measure(msg, em);
        let (pw, ph) = (tw + 28.0 * s, 30.0 * s);
        let r = RectF::new(((self.w as f32 - pw) / 2.0).round(), y.round(), pw, ph);
        c.shadow(r, ph / 2.0, 10.0 * s, 0.45);
        c.fill_rrect(
            r,
            ph / 2.0,
            if accent { theme::ACCENT } else { theme::PANEL },
        );

        let color = if accent {
            Color::WHITE
        } else {
            theme::TEXT_DIM
        };
        text::ui().draw_centered(c, msg, r.x + r.w / 2.0, r.y + r.h / 2.0, em, color);
    }

    fn draw_bar(&self, c: &mut Canvas, bar: &Bar) {
        let s = self.scale;
        c.bar_panel(bar.rect, s);
        for x in &bar.seps {
            let (y0, y1) = (bar.rect.y + 11.0 * s, bar.rect.bottom() - 11.0 * s);
            c.fill_rect(
                RectF::new(x.round(), y0, 1.0f32.max(s.round()), y1 - y0),
                theme::SEPARATOR,
            );
        }
        for slot in &bar.slots {
            self.draw_slot(c, slot.btn, slot.rect);
        }
    }

    pub(super) fn draw_slot(&self, c: &mut Canvas, btn: Btn, r: RectF) {
        let s = self.scale;
        let hovered =
            self.hover_btn == Some(btn) && matches!(self.drag, Drag::None | Drag::Button(_));
        let pressed = hovered && matches!(self.drag, Drag::Button(b) if b == btn);
        let active = self.btn_active(btn);
        let enabled = self.btn_enabled(btn);
        let center = r.center();
        match btn {
            Btn::Color(i) => {
                let col = theme::PALETTE[i as usize];
                if active {
                    c.stroke_circle(center, 10.0 * s, 1.8 * s, Color::WHITE);
                } else if hovered {
                    c.stroke_circle(center, 10.0 * s, 1.5 * s, Color::rgba(255, 255, 255, 90));
                }
                c.fill_circle(center, 7.0 * s, col);
                if col.luma() < 60.0 {
                    c.stroke_circle(center, 7.0 * s, 1.0 * s, Color::rgba(255, 255, 255, 80));
                }
                return;
            }
            Btn::Width(i) => {
                let side = r.w.min(r.h);
                let back = RectF::new(center.x - side / 2.0, center.y - side / 2.0, side, side);
                if active {
                    c.fill_squircle(back, theme::PRESSED);
                } else if hovered {
                    c.fill_squircle(back, theme::HOVER);
                }
                let dot = (2.0 + i as f32 * 1.7) * s;
                c.fill_circle(center, dot, if active { Color::WHITE } else { theme::ICON });
                return;
            }
            _ => {}
        }

        let primary = matches!(btn, Btn::Copy | Btn::Record | Btn::Done);
        let fill = if primary {
            let base = if btn == Btn::Record {
                theme::DANGER
            } else {
                theme::ACCENT
            };
            Some(if pressed {
                theme::ACCENT_DEEP
            } else if hovered && btn == Btn::Copy {
                theme::ACCENT_HOVER
            } else {
                base
            })
        } else if active {
            Some(theme::ACCENT)
        } else if pressed {
            Some(theme::PRESSED)
        } else if hovered && enabled {
            Some(theme::HOVER)
        } else {
            None
        };
        if let Some(f) = fill {
            c.fill_squircle(r, f);
        }
        let ink = if !enabled {
            theme::ICON_DISABLED
        } else if primary || active {
            Color::WHITE
        } else {
            theme::ICON
        };

        let label = self.btn_label(btn);
        let icon_x = if label.is_some() || btn == Btn::Tools {
            r.x + theme::BTN * s / 2.0
        } else {
            center.x
        };
        if btn == Btn::Tools {
            // Small arrow: this button opens the tool palette.
            let chevron = if self.palette {
                icons::Icon::ChevronUp
            } else {
                icons::Icon::Chevron
            };
            icons::draw(
                c,
                chevron,
                Pt::new(r.right() - 9.0 * s, center.y),
                11.0 * s,
                ink,
            );
        }
        if let Some(icon) = self.btn_icon(btn) {
            icons::draw(
                c,
                icon,
                Pt::new(icon_x, center.y),
                theme::ICON_SIZE * s,
                ink,
            );
        }
        if let Some(label) = label {
            let em = theme::FONT * s;
            let x = r.x + theme::BTN * s - 2.0 * s;
            text::ui().draw(
                c,
                &label,
                x,
                text::ui().baseline_for_center(center.y, em),
                em,
                ink,
            );
        }
    }

    fn draw_tooltip(&self, c: &mut Canvas, bars: &Bars, btn: Btn) {
        let s = self.scale;
        let Some((bar, slot)) = bars
            .iter()
            .find_map(|b| b.slots.iter().find(|sl| sl.btn == btn).map(|sl| (b, sl)))
        else {
            return;
        };
        let tip = self.btn_tip(btn);
        let em = 12.0 * s;
        let face = text::ui();
        // "Label   Keys": the keys are drawn as keycaps after a dot, followed
        // by a mouse for what the wheel or a right click does.
        let (label, keys): (&str, Vec<&str>) = match tip.split_once("   ") {
            Some((l, k)) => (l, k.split('+').collect()),
            None => (tip.as_str(), Vec::new()),
        };
        let mouse = self.btn_mouse(btn);
        let key_em = 11.0 * s;
        let cap_h = 18.0 * s;
        let cap_w = |k: &str| (face.measure(k, key_em) + 10.0 * s).max(cap_h);
        // The mouse is narrow: it takes less room than its icon box.
        let (mouse_size, mouse_w) = (21.0 * s, 13.0 * s);
        let dot_w = 14.0 * s;
        let hints = keys.len() + mouse.len();
        let hints_w: f32 = if hints == 0 {
            0.0
        } else {
            dot_w
                + keys.iter().map(|k| cap_w(k)).sum::<f32>()
                + mouse_w * mouse.len() as f32
                + 3.0 * s * (hints - 1) as f32
        };
        let tw = face.measure(label, em) + hints_w;
        let (pw, ph) = (tw + 18.0 * s, 28.0 * s);
        let gap = 7.0 * s;

        // Keep the tooltip off the neighbouring bar.
        let other = bars.iter().find(|b| !std::ptr::eq(*b, bar));
        let below_blocked = other.is_some_and(|o| o.rect.y > bar.rect.y);
        let above_blocked = other.is_some_and(|o| o.rect.y < bar.rect.y);
        let below_y = bar.rect.bottom() + gap;
        let above_y = bar.rect.y - gap - ph;
        let y = if self.windowed {
            if bar.rect.y < self.title_height() {
                below_y
            } else {
                // Above the colours too, if they show.
                let top = bars.props.as_ref().map_or(bar.rect.y, |b| b.rect.y);
                top - gap - ph
            }
        } else if (below_blocked || below_y + ph > self.h as f32 - 4.0 * s)
            && !above_blocked
            && above_y >= 4.0 * s
        {
            above_y
        } else {
            below_y
        };
        let x = (slot.rect.center().x - pw / 2.0)
            .clamp(4.0 * s, (self.w as f32 - pw - 4.0 * s).max(4.0 * s));
        let r = RectF::new(x.round(), y.round(), pw, ph);
        c.fill_rrect(r, 8.0 * s, Color::rgb(0x0F, 0x10, 0x13));
        let cy = r.y + r.h / 2.0;
        let mut x = r.x + 9.0 * s;
        x += face.draw(
            c,
            label,
            x,
            face.baseline_for_center(cy, em),
            em,
            theme::TEXT,
        );
        if hints > 0 {
            c.fill_circle(Pt::new(x + dot_w / 2.0, cy), 1.6 * s, theme::TEXT_DIM);
            x += dot_w;
            for k in &keys {
                let w = cap_w(k);
                let cap = RectF::new(x, cy - cap_h / 2.0, w, cap_h);
                c.fill_rrect(cap, 5.0 * s, Color::rgba(255, 255, 255, 30));
                face.draw_centered(c, k, cap.x + w / 2.0, cy, key_em, theme::TEXT);
                x += w + 3.0 * s;
            }
            for icon in mouse {
                // The part of the mouse that does it lights up.
                icons::draw_two_tone(
                    c,
                    *icon,
                    Pt::new(x + mouse_w / 2.0, cy),
                    mouse_size,
                    theme::TEXT_DIM,
                    theme::ACCENT,
                );
                x += mouse_w + 3.0 * s;
            }
        }
    }

    /// Pixel magnifier with the colour and position under the pointer.
    fn draw_loupe(&self, c: &mut Canvas) {
        const CELLS: i32 = 13;
        let s = self.scale;
        let (px, py) = (self.cursor.x.floor() as i32, self.cursor.y.floor() as i32);
        // The loupe sits next to the pointer, wherever the view is zoomed to.
        let p = self.mouse;
        let cell = (9.0 * s).round().max(4.0);
        let side = CELLS as f32 * cell;
        let pad = (5.0 * s).round();
        let label_h = (40.0 * s).round();
        let (pw, ph) = (side + 2.0 * pad, side + pad + label_h);
        let off = 22.0 * s;
        let mut x = p.x + off;
        let mut y = p.y + off;
        if x + pw > self.w as f32 - 4.0 {
            x = p.x - off - pw;
        }
        if y + ph > self.h as f32 - 4.0 {
            y = p.y - off - ph;
        }
        let panel = RectF::new(x.round().max(2.0), y.round().max(2.0), pw, ph);
        c.panel(panel, 9.0 * s, s);

        let (gx, gy) = (panel.x + pad, panel.y + pad);
        let half = CELLS / 2;
        let mut center_color = Color::BLACK;
        for j in 0..CELLS {
            for i in 0..CELLS {
                let (sx, sy) = (px + i - half, py + j - half);
                let inside = sx >= 0 && sy >= 0 && sx < self.w as i32 && sy < self.h as i32;
                let v = if inside {
                    self.px[(sy as u32 * self.w + sx as u32) as usize]
                } else {
                    0xFF10_1114
                };
                if i == half && j == half {
                    center_color = Color::from_u32(v);
                }
                let cell_rect = RectI::new(
                    (gx + i as f32 * cell) as i32,
                    (gy + j as f32 * cell) as i32,
                    cell as i32,
                    cell as i32,
                );
                c.fill_rect_px(cell_rect, v);
            }
        }
        // Crosshair cell.
        let cr = RectF::new(gx + half as f32 * cell, gy + half as f32 * cell, cell, cell);
        c.stroke_rrect(cr.inflate(1.0), 0.0, 1.0, Color::BLACK);
        c.stroke_rrect(cr.inflate(0.0), 0.0, 1.0, Color::WHITE);

        // Two lines: colour, then position.
        let em = 11.5 * s;
        let line1 = gy + side + label_h * 0.30;
        let line2 = gy + side + label_h * 0.70;
        let sw = 10.0 * s;
        let sw_rect = RectF::new(gx + 1.0 * s, line1 - sw / 2.0, sw, sw);
        c.fill_rrect(sw_rect, 2.5 * s, center_color);
        c.stroke_rrect(sw_rect, 2.5 * s, 1.0, theme::PANEL_BORDER);
        let hex = center_color.format(&self.opts.color_format);
        text::ui().draw(
            c,
            &hex,
            gx + sw + 7.0 * s,
            text::ui().baseline_for_center(line1, em),
            em,
            theme::TEXT,
        );
        let pos = format!("{px}, {py} px");
        text::ui().draw(
            c,
            &pos,
            gx + 1.0 * s,
            text::ui().baseline_for_center(line2, em),
            em,
            theme::TEXT_DIM,
        );
    }
}

/// A dashed outline of `r`, `width` thick, with dashes sized for `scale`.
fn dashed_rect(c: &mut Canvas, r: RectF, width: f32, scale: f32, color: Color) {
    let Some(p) = crate::gfx::rrect_path(r, 2.0 * scale) else {
        return;
    };
    let stroke = Stroke {
        width,
        line_cap: LineCap::Butt,
        line_join: LineJoin::Round,
        dash: StrokeDash::new(vec![5.0 * scale, 3.0 * scale], 0.0),
        ..Stroke::default()
    };
    c.stroke_path_ex(
        &p,
        &stroke,
        color,
        BlendMode::SourceOver,
        Transform::identity(),
    );
}
