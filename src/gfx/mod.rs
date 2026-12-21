//! Software rendering primitives.
//!
//! Everything is drawn on the CPU straight into a `0xAARRGGBB` `u32` buffer -
//! the exact format `softbuffer` presents - so there is no GPU context to spin
//! up and no intermediate copies. tiny-skia does the anti-aliased vector work;
//! it expects RGBA byte order, so colours are handed to it with red and blue
//! swapped (see [`Canvas::paint`]).

pub mod icons;
pub mod text;
pub mod theme;

use crate::geom::{Pt, RectF, RectI};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tiny_skia::{
    BlendMode, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapMut, Rect, Stroke,
    Transform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// Draw a small flag badge for a language picker. It stays crisp with the
/// software renderer and does not depend on an emoji font being installed.
pub fn draw_language_flag(c: &mut Canvas, code: &str, center: Pt, size: f32) {
    let r = RectF::new(center.x - size / 2.0, center.y - size * 0.36, size, size * 0.72);
    let (a, b, d) = match code {
        "en" => (Color::rgb(20, 54, 120), Color::WHITE, Color::rgb(190, 35, 55)),
        "de" => (Color::BLACK, Color::rgb(220, 30, 45), Color::rgb(245, 205, 55)),
        "fr" => (Color::rgb(35, 75, 170), Color::WHITE, Color::rgb(235, 55, 65)),
        "es" => (Color::rgb(205, 35, 45), Color::rgb(245, 200, 55), Color::rgb(205, 35, 45)),
        "it" => (Color::rgb(35, 145, 75), Color::WHITE, Color::rgb(220, 45, 50)),
        "pt" => (Color::rgb(30, 125, 75), Color::rgb(220, 45, 50), Color::rgb(245, 205, 55)),
        "ja" => (Color::WHITE, Color::rgb(205, 45, 50), Color::WHITE),
        "ko" => (Color::WHITE, Color::rgb(200, 45, 55), Color::rgb(30, 65, 145)),
        "zh-CN" => (Color::rgb(220, 35, 45), Color::rgb(245, 205, 55), Color::rgb(220, 35, 45)),
        "zh-TW" => (Color::rgb(220, 35, 45), Color::rgb(30, 65, 145), Color::WHITE),
        "nl" => (Color::rgb(190, 35, 50), Color::WHITE, Color::rgb(30, 65, 145)),
        "pl" => (Color::WHITE, Color::rgb(220, 45, 55), Color::WHITE),
        "ru" => (Color::WHITE, Color::rgb(40, 75, 160), Color::rgb(220, 45, 55)),
        "tr" => (Color::rgb(220, 45, 55), Color::WHITE, Color::rgb(220, 45, 55)),
        "ar" => (Color::rgb(30, 145, 80), Color::WHITE, Color::BLACK),
        "hi" => (Color::rgb(240, 145, 35), Color::WHITE, Color::rgb(35, 135, 80)),
        "sv" | "da" | "fi" | "no" => (Color::rgb(35, 90, 175), Color::rgb(235, 195, 50), Color::rgb(35, 90, 175)),
        "el" => (Color::rgb(35, 85, 165), Color::WHITE, Color::rgb(35, 85, 165)),
        "uk" => (Color::rgb(45, 125, 205), Color::rgb(245, 205, 55), Color::rgb(45, 125, 205)),
        "vi" => (Color::rgb(220, 35, 45), Color::rgb(245, 205, 55), Color::rgb(220, 35, 45)),
        _ => (Color::rgb(80, 95, 125), Color::WHITE, Color::rgb(80, 95, 125)),
    };
    c.fill_rrect(r, size * 0.12, a);
    c.fill_rect(RectF::new(r.x, r.y + r.h / 3.0, r.w, r.h / 3.0), b);
    c.fill_rect(RectF::new(r.x + r.w * 0.35, r.y, r.w * 0.3, r.h), d);
}

impl Color {
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const BLACK: Color = Color::rgb(0, 0, 0);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    /// `0xRRGGBB`
    pub const fn hex(v: u32) -> Self {
        Self::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    /// Scale the alpha channel by `f` (0..=1).
    pub fn alpha(self, f: f32) -> Self {
        Self {
            a: (self.a as f32 * f.clamp(0.0, 1.0)).round() as u8,
            ..self
        }
    }
    pub fn to_u32(self) -> u32 {
        0xFF00_0000 | (self.r as u32) << 16 | (self.g as u32) << 8 | self.b as u32
    }
    pub fn from_u32(p: u32) -> Self {
        Self::rgb((p >> 16) as u8, (p >> 8) as u8, p as u8)
    }
    pub fn to_hex_string(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
    pub fn to_rgb_string(self) -> String {
        format!("rgb({}, {}, {})", self.r, self.g, self.b)
    }
    pub fn to_hsl_string(self) -> String {
        let (r, g, b) = (
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
        );
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let l = (max + min) / 2.0;
        let d = max - min;
        let (h, s) = if d < 1e-6 {
            (0.0, 0.0)
        } else {
            let s = d / (1.0 - (2.0 * l - 1.0).abs());
            let h = if max == r {
                ((g - b) / d).rem_euclid(6.0)
            } else if max == g {
                (b - r) / d + 2.0
            } else {
                (r - g) / d + 4.0
            };
            (h * 60.0, s)
        };
        format!(
            "hsl({}, {}%, {}%)",
            h.round() as u32 % 360,
            (s * 100.0).round() as u32,
            (l * 100.0).round() as u32
        )
    }
    /// In the notation `fmt` names: "hex", "rgb" or "hsl".
    pub fn format(self, fmt: &str) -> String {
        match fmt {
            "rgb" => self.to_rgb_string(),
            "hsl" => self.to_hsl_string(),
            _ => self.to_hex_string(),
        }
    }
    pub fn parse(s: &str) -> Option<Color> {
        let s = s.trim().trim_start_matches('#');
        if s.len() != 6 {
            return None;
        }
        u32::from_str_radix(s, 16).ok().map(Color::hex)
    }
    /// Perceived brightness, 0..=255.
    pub fn luma(self) -> f32 {
        0.299 * self.r as f32 + 0.587 * self.g as f32 + 0.114 * self.b as f32
    }
}

/// A drawing surface over a borrowed pixel buffer.
pub struct Canvas<'a> {
    pub buf: &'a mut [u32],
    pub w: u32,
    pub h: u32,
    /// Translation applied to everything drawn (used when rendering a crop).
    pub ox: f32,
    pub oy: f32,
    /// Measuring canvas: nothing is painted, every primitive only records
    /// the device pixels it would touch (used to find what must be redrawn).
    rec: Option<&'a mut Vec<RectI>>,
}

impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut [u32], w: u32, h: u32) -> Self {
        debug_assert_eq!(buf.len(), (w * h) as usize);
        Self {
            buf,
            w,
            h,
            ox: 0.0,
            oy: 0.0,
            rec: None,
        }
    }

    /// A canvas of size `w` x `h` that records, instead of painting, a
    /// conservative bounding rect of everything drawn on it into `rec`.
    pub fn measure(w: u32, h: u32, rec: &'a mut Vec<RectI>) -> Self {
        Self {
            buf: &mut [],
            w,
            h,
            ox: 0.0,
            oy: 0.0,
            rec: Some(rec),
        }
    }

    pub fn is_measuring(&self) -> bool {
        self.rec.is_some()
    }

    /// Record device pixels (already offset). Returns true when measuring.
    pub(crate) fn record_px(&mut self, r: RectI) -> bool {
        match &mut self.rec {
            Some(rec) => {
                let r = r.intersect(&RectI::new(0, 0, self.w as i32, self.h as i32));
                if !r.is_empty() {
                    rec.push(r);
                }
                true
            }
            None => false,
        }
    }

    /// Record a canvas-space rect (before the offset), padded for
    /// anti-aliasing. Returns true when measuring.
    fn record(&mut self, r: RectF, pad: f32) -> bool {
        if self.rec.is_none() {
            return false;
        }
        let r = RectF::new(r.x + self.ox, r.y + self.oy, r.w, r.h).inflate(pad + 1.5);
        self.record_px(r.round_out())
    }

    /// Record the device-space footprint of `path` under `ts` (which
    /// already includes the offset), grown by `pad` on every side. Long
    /// strokes are recorded segment by segment, so the outline of a large
    /// rectangle does not mark its whole inside as changed.
    fn record_path(&mut self, path: &Path, ts: Transform, pad: f32, segmentwise: bool) -> bool {
        if self.rec.is_none() {
            return false;
        }
        let map = |x: f32, y: f32| (ts.sx * x + ts.kx * y + ts.tx, ts.ky * x + ts.sy * y + ts.ty);
        let bounds_of = |pts: &[(f32, f32)]| {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for &(x, y) in pts {
                let (x, y) = map(x, y);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            RectF::new(x0, y0, x1 - x0, y1 - y0)
                .inflate(pad + 1.5)
                .round_out()
        };
        let b = path.bounds();
        let whole = bounds_of(&[
            (b.left(), b.top()),
            (b.right(), b.top()),
            (b.left(), b.bottom()),
            (b.right(), b.bottom()),
        ]);
        if !segmentwise || whole.w.min(whole.h) < 96 {
            return self.record_px(whole);
        }
        use tiny_skia::PathSegment;
        let mut last = (0.0, 0.0);
        let mut start = (0.0, 0.0);
        for seg in path.segments() {
            let r = match seg {
                PathSegment::MoveTo(p) => {
                    last = (p.x, p.y);
                    start = last;
                    continue;
                }
                PathSegment::LineTo(p) => bounds_of(&[last, (p.x, p.y)]),
                PathSegment::QuadTo(c, p) => bounds_of(&[last, (c.x, c.y), (p.x, p.y)]),
                PathSegment::CubicTo(c1, c2, p) => {
                    bounds_of(&[last, (c1.x, c1.y), (c2.x, c2.y), (p.x, p.y)])
                }
                PathSegment::Close => bounds_of(&[last, start]),
            };
            last = match seg {
                PathSegment::LineTo(p)
                | PathSegment::QuadTo(_, p)
                | PathSegment::CubicTo(_, _, p) => (p.x, p.y),
                _ => start,
            };
            self.record_px(r);
        }
        true
    }

    pub fn with_offset(mut self, ox: f32, oy: f32) -> Self {
        self.ox = ox;
        self.oy = oy;
        self
    }

    /// Draw what `draw` paints as one layer with opacity `alpha`, moved by
    /// (`dx`, `dy`): used to fade and slide things in as they appear.
    /// Overlapping shapes inside the layer do not show through each other.
    pub fn layer(&mut self, alpha: f32, dx: f32, dy: f32, draw: impl Fn(&mut Canvas)) {
        let (ox, oy) = (self.ox, self.oy);
        self.ox += dx;
        self.oy += dy;
        if self.is_measuring() || alpha >= 1.0 {
            draw(self);
        } else if alpha > 0.0 {
            // Find what the layer covers, keep what is there, paint the
            // layer, then mix the two.
            let mut rects = Vec::new();
            {
                let mut m =
                    Canvas::measure(self.w, self.h, &mut rects).with_offset(self.ox, self.oy);
                draw(&mut m);
            }
            if let Some(area) = rects.iter().copied().reduce(|a, b| a.union(&b)) {
                let w = self.w as usize;
                let n = area.w as usize;
                let mut behind = Vec::with_capacity(n * area.h as usize);
                for y in area.y..area.bottom() {
                    let o = y as usize * w + area.x as usize;
                    behind.extend_from_slice(&self.buf[o..o + n]);
                }
                draw(self);
                let k = (alpha * 256.0).round() as u32;
                for (i, y) in (area.y..area.bottom()).enumerate() {
                    let o = y as usize * w + area.x as usize;
                    let row = &mut self.buf[o..o + n];
                    for (d, b) in row.iter_mut().zip(&behind[i * n..(i + 1) * n]) {
                        *d = lerp_px(*b, *d, k);
                    }
                }
            }
        }
        self.ox = ox;
        self.oy = oy;
    }

    fn paint(c: Color) -> Paint<'static> {
        let mut p = Paint::default();
        // Buffer bytes are B,G,R,A - swap so tiny-skia writes the right channels.
        p.set_color_rgba8(c.b, c.g, c.r, c.a);
        p.anti_alias = true;
        p
    }

    fn ts(&self) -> Transform {
        Transform::from_translate(self.ox, self.oy)
    }

    fn pixmap(&mut self) -> Option<PixmapMut<'_>> {
        PixmapMut::from_bytes(bytemuck::cast_slice_mut(self.buf), self.w, self.h)
    }

    pub fn fill_path(&mut self, path: &Path, c: Color) {
        self.fill_path_ex(path, c, FillRule::Winding, Transform::identity());
    }

    pub fn fill_path_ex(&mut self, path: &Path, c: Color, rule: FillRule, extra: Transform) {
        let ts = extra.post_concat(self.ts());
        if self.record_path(path, ts, 0.0, false) {
            return;
        }
        let paint = Self::paint(c);
        if let Some(mut pm) = self.pixmap() {
            pm.fill_path(path, &paint, rule, ts, None);
        }
    }

    /// Stroke with round caps and joins.
    pub fn stroke_path(&mut self, path: &Path, width: f32, c: Color) {
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        self.stroke_path_ex(
            path,
            &stroke,
            c,
            BlendMode::SourceOver,
            Transform::identity(),
        );
    }

    pub fn stroke_path_ex(
        &mut self,
        path: &Path,
        stroke: &Stroke,
        c: Color,
        blend: BlendMode,
        extra: Transform,
    ) {
        let ts = extra.post_concat(self.ts());
        let k = (ts.sx.abs() + ts.kx.abs()).max(ts.ky.abs() + ts.sy.abs());
        if self.record_path(path, ts, stroke.width * k * 0.5 + 1.0, true) {
            return;
        }
        let mut paint = Self::paint(c);
        paint.blend_mode = blend;
        if let Some(mut pm) = self.pixmap() {
            pm.stroke_path(path, &paint, stroke, ts, None);
        }
    }

    /// Fill with a two-stop linear gradient running from `a` to `b`.
    pub fn fill_path_gradient(&mut self, path: &Path, a: Pt, ca: Color, b: Pt, cb: Color) {
        if self.record_path(path, self.ts(), 0.0, false) {
            return;
        }
        let stop = |t: f32, c: Color| {
            tiny_skia::GradientStop::new(t, tiny_skia::Color::from_rgba8(c.b, c.g, c.r, c.a))
        };
        let Some(shader) = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(a.x, a.y),
            tiny_skia::Point::from_xy(b.x, b.y),
            vec![stop(0.0, ca), stop(1.0, cb)],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let ts = self.ts();
        if let Some(mut pm) = self.pixmap() {
            pm.fill_path(path, &paint, FillRule::Winding, ts, None);
        }
    }

    /// Fill with a radial gradient from `inner` at `center` to `outer` at `radius`.
    pub fn fill_path_radial(
        &mut self,
        path: &Path,
        center: Pt,
        radius: f32,
        inner: Color,
        outer: Color,
    ) {
        if self.record_path(path, self.ts(), 0.0, false) {
            return;
        }
        let stop = |t: f32, c: Color| {
            tiny_skia::GradientStop::new(t, tiny_skia::Color::from_rgba8(c.b, c.g, c.r, c.a))
        };
        let p = tiny_skia::Point::from_xy(center.x, center.y);
        let Some(shader) = tiny_skia::RadialGradient::new(
            p,
            p,
            radius,
            vec![stop(0.0, inner), stop(1.0, outer)],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let ts = self.ts();
        if let Some(mut pm) = self.pixmap() {
            pm.fill_path(path, &paint, FillRule::Winding, ts, None);
        }
    }

    /// Draw another `0xAARRGGBB` buffer scaled into `dst` with rounded corners.
    pub fn draw_image(&mut self, px: &[u32], iw: u32, ih: u32, dst: RectF, radius: f32) {
        if self.record(dst, 0.0) {
            return;
        }
        let Some(src) = tiny_skia::PixmapRef::from_bytes(bytemuck::cast_slice(px), iw, ih) else {
            return;
        };
        let Some(path) = rrect_path(dst, radius) else {
            return;
        };
        let (sx, sy) = (dst.w / iw as f32, dst.h / ih as f32);
        let shader = tiny_skia::Pattern::new(
            src,
            tiny_skia::SpreadMode::Pad,
            tiny_skia::FilterQuality::Bilinear,
            1.0,
            Transform::from_scale(sx, sy).post_translate(dst.x, dst.y),
        );
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let ts = self.ts();
        if let Some(mut pm) = self.pixmap() {
            pm.fill_path(&path, &paint, FillRule::Winding, ts, None);
        }
    }

    pub fn fill_rect(&mut self, r: RectF, c: Color) {
        if r.is_empty() || self.record(r, 0.0) {
            return;
        }
        if c.a == 255 {
            // Opaque, pixel-aligned fills skip the rasterizer entirely.
            let ri = RectF::new(r.x + self.ox, r.y + self.oy, r.w, r.h).round();
            self.fill_rect_px(ri, c.to_u32());
            return;
        }
        if let Some(rect) = Rect::from_xywh(r.x, r.y, r.w, r.h) {
            let paint = Self::paint(c);
            let ts = self.ts();
            if let Some(mut pm) = self.pixmap() {
                pm.fill_rect(rect, &paint, ts, None);
            }
        }
    }

    /// Fill device pixels directly (no offset, no blending).
    pub fn fill_rect_px(&mut self, r: RectI, px: u32) {
        let r = r.intersect(&RectI::new(0, 0, self.w as i32, self.h as i32));
        if r.is_empty() || self.record_px(r) {
            return;
        }
        let w = self.w as usize;
        for y in r.y..r.bottom() {
            let row = y as usize * w;
            self.buf[row + r.x as usize..row + r.right() as usize].fill(px);
        }
    }

    pub fn fill_rrect(&mut self, r: RectF, radius: f32, c: Color) {
        if let Some(p) = rrect_path(r, radius) {
            self.fill_path(&p, c);
        }
    }

    pub fn fill_squircle(&mut self, r: RectF, c: Color) {
        if let Some(p) = squircle_path(r) {
            self.fill_path(&p, c);
        }
    }

    pub fn stroke_rrect(&mut self, r: RectF, radius: f32, width: f32, c: Color) {
        if let Some(p) = rrect_path(r, radius) {
            self.stroke_path(&p, width, c);
        }
    }

    pub fn fill_circle(&mut self, center: Pt, radius: f32, c: Color) {
        if let Some(p) = PathBuilder::from_circle(center.x, center.y, radius.max(0.01)) {
            self.fill_path(&p, c);
        }
    }

    pub fn stroke_circle(&mut self, center: Pt, radius: f32, width: f32, c: Color) {
        if let Some(p) = PathBuilder::from_circle(center.x, center.y, radius.max(0.01)) {
            self.stroke_path(&p, width, c);
        }
    }

    pub fn line(&mut self, a: Pt, b: Pt, width: f32, c: Color) {
        let mut pb = PathBuilder::new();
        pb.move_to(a.x, a.y);
        pb.line_to(b.x, b.y);
        if let Some(p) = pb.finish() {
            self.stroke_path(&p, width, c);
        }
    }

    /// Soft drop shadow approximated with many stacked translucent shapes.
    ///
    /// The layers are rendered once per size into a cached alpha sprite, so
    /// a shadow costs a single blend pass per frame instead of 24 path fills
    /// (which made the toolbars the most expensive part of a 4K frame).
    pub fn shadow(&mut self, r: RectF, radius: f32, spread: f32, strength: f32) {
        if r.is_empty() {
            return;
        }
        let outer = RectF::new(
            r.x - spread,
            r.y - spread + spread * 0.3,
            r.w + 2.0 * spread,
            r.h + 2.0 * spread,
        );
        if self.record(outer, 1.0) {
            return;
        }
        // Whole device pixels go into the blit position; the fraction is
        // part of the sprite, so positions stay sub-pixel exact.
        let (dx, dy) = (r.x + self.ox, r.y + self.oy);
        let (ix, iy) = (dx.floor(), dy.floor());
        let sprite = shadow_sprite(
            RectF::new(dx - ix, dy - iy, r.w, r.h),
            radius,
            spread,
            strength,
        );
        let (cw, ch) = (self.w as i32, self.h as i32);
        let (x0, y0) = (ix as i32 + sprite.x, iy as i32 + sprite.y);
        for row in 0..sprite.h {
            let y = y0 + row;
            if y < 0 || y >= ch {
                continue;
            }
            let xa = x0.max(0);
            let xb = (x0 + sprite.w).min(cw);
            if xa >= xb {
                continue;
            }
            let src =
                &sprite.a[(row * sprite.w + xa - x0) as usize..(row * sprite.w + xb - x0) as usize];
            let dst = &mut self.buf[(y * cw + xa) as usize..(y * cw + xb) as usize];
            for (d, &a) in dst.iter_mut().zip(src) {
                if a == 0 {
                    continue;
                }
                // Premultiplied black over the destination.
                let inv = 255 - a as u32;
                let ch = |shift: u32| (((*d >> shift) & 0xFF) * inv + 127) / 255;
                let da = (*d >> 24) & 0xFF;
                *d = (a as u32 + (da * inv + 127) / 255).min(255) << 24
                    | ch(16) << 16
                    | ch(8) << 8
                    | ch(0);
            }
        }
    }

    /// Floating panel: shadow and fill, no outline.
    pub fn panel(&mut self, r: RectF, radius: f32, s: f32) {
        self.shadow(r, radius, 14.0 * s, 0.55);
        self.fill_rrect(r, radius, theme::PANEL);
    }

    /// A toolbar: a panel with soft square ends, like its buttons.
    pub fn bar_panel(&mut self, r: RectF, s: f32) {
        self.shadow(r, r.h / 2.0, 14.0 * s, 0.55);
        self.fill_squircle(r, theme::PANEL);
    }

    /// Mosaic the area `r` (in canvas space) using pixels from `src`, which
    /// shares this canvas' coordinate space before the offset is applied.
    pub fn pixelate(&mut self, src: &[u32], sw: u32, sh: u32, r: RectI, block: i32) {
        let block = block.max(2);
        let r = r.intersect(&RectI::new(0, 0, sw as i32, sh as i32));
        if r.is_empty() {
            return;
        }
        if self.record(r.to_f(), 0.0) {
            return;
        }
        let (ox, oy) = (self.ox.round() as i32, self.oy.round() as i32);
        // Anchor the grid globally so blocks stay put while the area is resized.
        let mut by = r.y - r.y.rem_euclid(block);
        while by < r.bottom() {
            let mut bx = r.x - r.x.rem_euclid(block);
            while bx < r.right() {
                let cell = RectI::new(bx, by, block, block)
                    .intersect(&RectI::new(0, 0, sw as i32, sh as i32));
                if !cell.is_empty() {
                    let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
                    for y in cell.y..cell.bottom() {
                        let row = y as usize * sw as usize;
                        for p in &src[row + cell.x as usize..row + cell.right() as usize] {
                            sr += (p >> 16) & 0xFF;
                            sg += (p >> 8) & 0xFF;
                            sb += p & 0xFF;
                            n += 1;
                        }
                    }
                    let px = 0xFF00_0000 | (sr / n) << 16 | (sg / n) << 8 | (sb / n);
                    let vis = cell.intersect(&r).translate(ox, oy);
                    self.fill_rect_px(vis, px);
                }
                bx += block;
            }
            by += block;
        }
    }

    /// Blur the area `r` (in canvas space) using pixels from `src`, which
    /// shares this canvas' coordinate space before the offset is applied.
    /// Three box blurs approximate a Gaussian; the surroundings are blurred
    /// in, so the edges of the area stay soft instead of darkening.
    pub fn blur(&mut self, src: &[u32], sw: u32, sh: u32, r: RectI, radius: i32) {
        let screen = RectI::new(0, 0, sw as i32, sh as i32);
        let r = r.intersect(&screen);
        if r.is_empty() || self.record(r.to_f(), 0.0) {
            return;
        }
        let radius = radius.max(1);
        let area = r.inflate(radius * 3).intersect(&screen);
        let (w, h) = (area.w as usize, area.h as usize);
        let mut a: Vec<u32> = Vec::with_capacity(w * h);
        for y in area.y..area.bottom() {
            let o = y as usize * sw as usize;
            a.extend_from_slice(&src[o + area.x as usize..o + area.right() as usize]);
        }
        let mut b = vec![0u32; w * h];
        for _ in 0..3 {
            box_blur(&a, &mut b, w, h, 1, w, radius as usize);
            box_blur(&b, &mut a, h, w, w, 1, radius as usize);
        }
        let (ox, oy) = (self.ox.round() as i32, self.oy.round() as i32);
        let (cw, ch) = (self.w as i32, self.h as i32);
        for y in r.y..r.bottom() {
            let dy = y + oy;
            if dy < 0 || dy >= ch {
                continue;
            }
            for x in r.x..r.right() {
                let dx = x + ox;
                if dx >= 0 && dx < cw {
                    let v = a[(y - area.y) as usize * w + (x - area.x) as usize];
                    self.buf[(dy * cw + dx) as usize] = v | 0xFF00_0000;
                }
            }
        }
    }

    /// Fill the ellipse in `r` (canvas space) with what `src` shows around
    /// its middle, `zoom` times bigger. `src` shares this canvas' coordinate
    /// space before the offset is applied.
    pub fn magnify(&mut self, src: &[u32], sw: u32, sh: u32, r: RectF, zoom: f32) {
        if r.w < 1.0 || r.h < 1.0 || sw == 0 || sh == 0 || self.record(r, 0.0) {
            return;
        }
        let zoom = zoom.max(1.0);
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (rx, ry) = (r.w / 2.0, r.h / 2.0);
        let (ox, oy) = (self.ox, self.oy);
        let dev = RectF::new(r.x + ox, r.y + oy, r.w, r.h)
            .round_out()
            .intersect(&RectI::new(0, 0, self.w as i32, self.h as i32));
        let cw = self.w as usize;
        for dy in dev.y..dev.bottom() {
            for dx in dev.x..dev.right() {
                // This pixel's middle in canvas space.
                let (px, py) = (dx as f32 + 0.5 - ox, dy as f32 + 0.5 - oy);
                let (nx, ny) = ((px - cx) / rx, (py - cy) / ry);
                let d = (nx * nx + ny * ny).sqrt();
                // Soft edge, one pixel wide.
                let cov = ((1.0 - d) * rx.min(ry) + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let s = bilinear(
                    src,
                    sw,
                    sh,
                    cx + (px - cx) / zoom - 0.5,
                    cy + (py - cy) / zoom - 0.5,
                );
                let i = dy as usize * cw + dx as usize;
                self.buf[i] = if cov >= 1.0 {
                    s
                } else {
                    blend(self.buf[i], s, cov)
                };
            }
        }
    }

    /// Draw an opaque RGBA image scaled to fit `dst` (box-sampled, for thumbnails).
    pub fn blit_rgba_fit(&mut self, rgba: &[u8], iw: u32, ih: u32, dst: RectF) {
        if iw == 0 || ih == 0 || dst.is_empty() || self.record(dst, 0.0) {
            return;
        }
        let scale = (dst.w / iw as f32).min(dst.h / ih as f32);
        let (tw, th) = ((iw as f32 * scale).max(1.0), (ih as f32 * scale).max(1.0));
        let x0 = (dst.x + (dst.w - tw) / 2.0 + self.ox).round() as i32;
        let y0 = (dst.y + (dst.h - th) / 2.0 + self.oy).round() as i32;
        let (tw, th) = (tw.round() as i32, th.round() as i32);
        for ty in 0..th {
            let y = y0 + ty;
            if y < 0 || y >= self.h as i32 {
                continue;
            }
            let sy0 = (ty as f32 / scale) as u32;
            let sy1 = (((ty + 1) as f32 / scale) as u32)
                .clamp(sy0 + 1, ih.max(sy0 + 1))
                .min(ih);
            for tx in 0..tw {
                let x = x0 + tx;
                if x < 0 || x >= self.w as i32 {
                    continue;
                }
                let sx0 = (tx as f32 / scale) as u32;
                let sx1 = (((tx + 1) as f32 / scale) as u32)
                    .clamp(sx0 + 1, iw.max(sx0 + 1))
                    .min(iw);
                // Sample at most a 4x4 grid inside the source footprint.
                let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
                let stepy = ((sy1 - sy0) / 4).max(1);
                let stepx = ((sx1 - sx0) / 4).max(1);
                let mut sy = sy0.min(ih - 1);
                while sy < sy1.max(sy0 + 1).min(ih) {
                    let mut sx = sx0.min(iw - 1);
                    while sx < sx1.max(sx0 + 1).min(iw) {
                        let i = ((sy * iw + sx) * 4) as usize;
                        r += rgba[i] as u32;
                        g += rgba[i + 1] as u32;
                        b += rgba[i + 2] as u32;
                        n += 1;
                        sx += stepx;
                    }
                    sy += stepy;
                }
                let n = n.max(1);
                self.buf[(y as u32 * self.w + x as u32) as usize] =
                    0xFF00_0000 | (r / n) << 16 | (g / n) << 8 | (b / n);
            }
        }
    }
}

/// One box-blur pass along `lines` lines of `len` pixels each. `step` is the
/// distance between neighbouring pixels of a line, `stride` between lines,
/// so the same code runs horizontally (1, w) and vertically (w, 1).
fn box_blur(
    src: &[u32],
    dst: &mut [u32],
    lines: usize,
    len: usize,
    stride: usize,
    step: usize,
    r: usize,
) {
    if len == 0 {
        return;
    }
    let d = (2 * r + 1) as u32;
    for line in 0..lines {
        let base = line * stride;
        let at = |i: isize| -> u32 { src[base + i.clamp(0, len as isize - 1) as usize * step] };
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        for i in -(r as isize)..=r as isize {
            let p = at(i);
            sr += (p >> 16) & 0xFF;
            sg += (p >> 8) & 0xFF;
            sb += p & 0xFF;
        }
        for i in 0..len {
            dst[base + i * step] = 0xFF00_0000 | (sr / d) << 16 | (sg / d) << 8 | (sb / d);
            let (add, sub) = (at(i as isize + r as isize + 1), at(i as isize - r as isize));
            sr = sr + ((add >> 16) & 0xFF) - ((sub >> 16) & 0xFF);
            sg = sg + ((add >> 8) & 0xFF) - ((sub >> 8) & 0xFF);
            sb = sb + (add & 0xFF) - (sub & 0xFF);
        }
    }
}

/// A pre-rendered shadow: coverage of the stacked layers, relative to the
/// whole-pixel position of the shadowed rect.
struct ShadowSprite {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    a: Vec<u8>,
}

/// The shadow for `r` (whose position only carries the sub-pixel fraction),
/// rendered on first use and cached by size.
fn shadow_sprite(r: RectF, radius: f32, spread: f32, strength: f32) -> Arc<ShadowSprite> {
    type Key = [i32; 7];
    static CACHE: OnceLock<Mutex<HashMap<Key, Arc<ShadowSprite>>>> = OnceLock::new();
    let q = |v: f32| (v * 16.0).round() as i32;
    let key = [
        q(r.x),
        q(r.y),
        q(r.w),
        q(r.h),
        q(radius),
        q(spread),
        q(strength * 100.0),
    ];
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(s) = cache.lock().unwrap().get(&key) {
        return s.clone();
    }
    let outer = RectF::new(
        r.x - spread,
        r.y - spread + spread * 0.3,
        r.w + 2.0 * spread,
        r.h + 2.0 * spread,
    )
    .inflate(2.0)
    .round_out();
    let mut px = vec![0u32; (outer.w.max(1) * outer.h.max(1)) as usize];
    {
        let mut c = Canvas::new(&mut px, outer.w.max(1) as u32, outer.h.max(1) as u32)
            .with_offset(-outer.x as f32, -outer.y as f32);
        // Many faint layers: each one is below the threshold where a band
        // would be visible, together they fall off smoothly.
        const STEPS: usize = 24;
        for i in 0..STEPS {
            let t = (i as f32 + 0.5) / STEPS as f32;
            let d = spread * t;
            let rr = RectF::new(
                r.x - d,
                r.y - d + spread * 0.3,
                r.w + 2.0 * d,
                r.h + 2.0 * d,
            );
            let a = strength * 0.075 * (1.0 - t).powf(1.5);
            c.fill_rrect(
                rr,
                radius + d,
                Color::rgba(0, 0, 0, (a * 255.0).round().min(255.0) as u8),
            );
        }
    }
    let sprite = Arc::new(ShadowSprite {
        x: outer.x,
        y: outer.y,
        w: outer.w.max(1),
        h: outer.h.max(1),
        a: px.iter().map(|p| (p >> 24) as u8).collect(),
    });
    let mut map = cache.lock().unwrap();
    // Tooltips and toasts come in many sizes; keep the cache small.
    if map.len() >= 96 {
        map.clear();
    }
    map.insert(key, sprite.clone());
    sprite
}

/// `a` mixed towards `b` by `k`/256, every channel including alpha.
#[inline]
fn lerp_px(a: u32, b: u32, k: u32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = ((a >> s) & 0xFF, (b >> s) & 0xFF);
        ((x * (256 - k) + y * k) >> 8) << s
    };
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// Rounded rectangle path (cubic corner approximation).
/// The colour of `src` at (`x`, `y`), between pixel centres (edges clamped).
fn bilinear(src: &[u32], sw: u32, sh: u32, x: f32, y: f32) -> u32 {
    let (fx, fy) = (x.floor(), y.floor());
    let (tx, ty) = (x - fx, y - fy);
    let clamp = |v: f32, max: u32| (v as i64).clamp(0, max as i64 - 1) as usize;
    let (x0, y0) = (clamp(fx, sw), clamp(fy, sh));
    let (x1, y1) = (clamp(fx + 1.0, sw), clamp(fy + 1.0, sh));
    let w = sw as usize;
    let top = blend(src[y0 * w + x0], src[y0 * w + x1], tx);
    let bottom = blend(src[y1 * w + x0], src[y1 * w + x1], tx);
    blend(top, bottom, ty)
}

/// `a` mixed with `b` by `t` (0 = `a`, 1 = `b`), opaque.
fn blend(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (ca, cb) = (((a >> s) & 0xFF) as f32, ((b >> s) & 0xFF) as f32);
        ((ca + (cb - ca) * t).round() as u32).min(255) << s
    };
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

pub fn rrect_path(r: RectF, radius: f32) -> Option<Path> {
    if r.w <= 0.0 || r.h <= 0.0 {
        return None;
    }
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0);
    if rad <= 0.05 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(r.x, r.y, r.w, r.h)?));
    }
    let mut pb = PathBuilder::new();
    push_rrect(&mut pb, r, rad);
    pb.finish()
}

pub fn push_rrect(pb: &mut PathBuilder, r: RectF, rad: f32) {
    push_rounded(pb, r, rad, 0.447_715_25); // 1 - 0.5522847: a circle
}

/// A soft square: the corners reach as far as a pill's, but curve less
/// sharply at the tip, so a square one is round without being a circle.
pub fn squircle_path(r: RectF) -> Option<Path> {
    if r.w <= 0.0 || r.h <= 0.0 {
        return None;
    }
    let mut pb = PathBuilder::new();
    push_rounded(&mut pb, r, r.w.min(r.h) / 2.0, 0.25);
    pb.finish()
}

/// Corners of size `rad` whose curve handles stay `rad * k` from the tip.
fn push_rounded(pb: &mut PathBuilder, r: RectF, rad: f32, k: f32) {
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let k = rad * k;
    let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - k, y0, x1, y0 + k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - k, x1 - k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + k, y1, x0, y1 - k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + k, x0 + k, y0, x0 + rad, y0);
    pb.close();
}

/// Convert a `0xAARRGGBB` buffer (alpha ignored) to tightly packed RGBA bytes.
pub fn argb_to_rgba(px: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]);
    }
    out
}

/// Convert a buffer rendered on a transparent background (premultiplied) to
/// straight-alpha RGBA bytes.
pub fn premul_argb_to_rgba(px: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        let a = (p >> 24) & 0xFF;
        let un = |c: u32| -> u8 {
            if a == 0 {
                0
            } else {
                ((c * 255 + a / 2) / a).min(255) as u8
            }
        };
        out.extend_from_slice(&[
            un((p >> 16) & 0xFF),
            un((p >> 8) & 0xFF),
            un(p & 0xFF),
            a as u8,
        ]);
    }
    out
}

/// Convert RGBA bytes to an opaque `0xFFRRGGBB` buffer.
pub fn rgba_to_argb(rgba: &[u8]) -> Vec<u32> {
    rgba.chunks_exact(4)
        .map(|c| 0xFF00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_roundtrip() {
        let c = Color::parse("#F46623").unwrap();
        assert_eq!(c, Color::rgb(0xF4, 0x66, 0x23));
        assert_eq!(c.to_hex_string(), "#F46623");
        assert_eq!(Color::from_u32(c.to_u32()), c);
        assert!(Color::parse("nope").is_none());
    }

    #[test]
    fn colour_notations() {
        let c = Color::rgb(0xF4, 0x66, 0x23);
        assert_eq!(c.format("rgb"), "rgb(244, 102, 35)");
        assert_eq!(c.format("hsl"), "hsl(19, 90%, 55%)");
        assert_eq!(c.format("hex"), "#F46623");
        assert_eq!(Color::rgb(128, 128, 128).format("hsl"), "hsl(0, 0%, 50%)");
        assert_eq!(Color::rgb(0, 0, 255).format("hsl"), "hsl(240, 100%, 50%)");
    }

    #[test]
    fn opaque_fill_respects_offset_and_bounds() {
        let mut buf = vec![0u32; 16];
        let mut c = Canvas::new(&mut buf, 4, 4).with_offset(-1.0, -1.0);
        c.fill_rect(RectF::new(0.0, 0.0, 3.0, 3.0), Color::WHITE);
        // Only the 2x2 block that survives the -1,-1 shift is painted.
        let painted = buf.iter().filter(|p| **p == 0xFFFF_FFFF).count();
        assert_eq!(painted, 4);
        assert_eq!(buf[0], 0xFFFF_FFFF);
        assert_eq!(buf[2], 0);
    }

    #[test]
    fn channel_order_matches_buffer_format() {
        let mut buf = vec![0xFF00_0000u32; 64];
        let mut c = Canvas::new(&mut buf, 8, 8);
        c.fill_rrect(RectF::new(0.0, 0.0, 8.0, 8.0), 0.0, Color::rgb(255, 0, 0));
        assert_eq!(buf[8 * 4 + 4], 0xFFFF_0000);
    }

    #[test]
    fn pixelate_averages_blocks() {
        let src: Vec<u32> = (0..16)
            .map(|i| if i % 2 == 0 { 0xFF00_0000 } else { 0xFFFF_FFFF })
            .collect();
        let mut buf = src.clone();
        let mut c = Canvas::new(&mut buf, 4, 4);
        c.pixelate(&src, 4, 4, RectI::new(0, 0, 4, 4), 2);
        assert!(buf.iter().all(|p| *p == 0xFF7F_7F7F));
    }
}
