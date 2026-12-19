//! Editing a snip again: what was selected and drawn, and pictures opened
//! in the overlay.

use super::*;
use serde::{Deserialize, Serialize};

/// What made a snip out of a capture, in pixels of the monitor it is on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    /// Index of the monitor in the capture.
    pub monitor: usize,
    pub rect: RectF,
    /// The window that was picked out from under others.
    pub window: Option<u64>,
    /// The outline of a freeform snip.
    pub lasso: Option<Vec<Pt>>,
    /// Put on a background.
    pub framed: bool,
    pub markup: Vec<Annotation>,
}

impl Edit {
    /// Everything scaled by `k`, then moved by (`dx`, `dy`).
    pub fn mapped(&self, k: f32, dx: f32, dy: f32) -> Edit {
        let pt = |p: &Pt| Pt::new(p.x * k + dx, p.y * k + dy);
        let r = self.rect;
        Edit {
            rect: RectF::new(r.x * k + dx, r.y * k + dy, r.w * k, r.h * k),
            lasso: self.lasso.as_ref().map(|l| l.iter().map(pt).collect()),
            markup: self.markup.iter().map(|a| a.mapped(k, dx, dy)).collect(),
            ..self.clone()
        }
    }
}

/// A picture opened for editing. The overlay shows it at `at`, possibly
/// smaller than it is; the result is made from the full picture.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    /// `0xFFRRGGBB`
    pub px: Vec<u32>,
    /// Its transparency, if it has any.
    pub alpha: Option<Vec<u8>>,
    pub at: RectF,
}

impl Picture {
    /// Its pixels as shown: see-through parts let the empty window through.
    fn shown(&self) -> std::borrow::Cow<'_, [u32]> {
        let Some(alpha) = &self.alpha else {
            return (&self.px).into();
        };
        let back = theme::PANEL_SOLID.to_u32();
        let mix = |p: u32, a: u32, shift: u32| {
            (((p >> shift & 255) * a + (back >> shift & 255) * (255 - a)) / 255) << shift
        };
        let px = self.px.iter().zip(alpha);
        px.map(|(p, a)| {
            let a = *a as u32;
            0xFF00_0000 | mix(*p, a, 16) | mix(*p, a, 8) | mix(*p, a, 0)
        })
        .collect()
    }

    /// On an otherwise empty `w` x `h` screen, at `spot` (scale, x, y).
    pub fn placed(&self, w: u32, h: u32, spot: (f32, f32, f32)) -> Vec<u32> {
        placed(&self.shown(), self.w, self.h, w, h, spot)
    }

    pub fn rect_at(&self, (k, x, y): (f32, f32, f32)) -> RectF {
        RectF::new(x, y, self.w as f32 * k, self.h as f32 * k)
    }
}

impl Overlay {
    /// What a finished snip was made of, to be able to change it later.
    pub fn edit_state(&self, monitor: usize) -> Option<Edit> {
        let sel = self.sel.as_ref()?;
        let window = self.patch.as_ref().and_then(|(r, _)| {
            let same = |w: &&Win| w.covered && w.rect == *r;
            self.windows.iter().find(same).map(|w| w.id)
        });
        let edit = Edit {
            monitor,
            rect: sel.rect,
            window,
            lasso: sel.mask.as_ref().map(|m| m.poly.clone()),
            framed: self.opts.frame.is_some(),
            markup: self.annotations.clone(),
        };
        // Pixels of the capture, if it is shown at another size.
        let k = match &self.original {
            Some((_, w, _)) => *w as f32 / self.w.max(1) as f32,
            None => 1.0,
        };
        Some(edit.mapped(k, 0.0, 0.0))
    }

    /// Select and draw what `edit` says, as if it had just been done.
    pub fn restore_edit(&mut self, edit: Edit) {
        if !edit.window.is_some_and(|id| self.select_window_id(id)) {
            self.set_selection(edit.rect, None);
        }
        if let Some(pts) = edit.lasso.clone() {
            self.finish_lasso(pts);
        } else if let Some(sel) = &mut self.sel {
            sel.rect = edit.rect;
        }
        self.annotations = edit.markup.clone();
        self.opts.frame = edit.framed.then_some(self.opts.frame_colors);
        self.ann_version += 1;
        self.baseline = Some(edit.clone());
        self.restored = Some(edit);
    }

    /// The window changed size before anything was done: start over from the
    /// restored state, `k` times as big as before.
    pub(super) fn restore_again(&mut self, k: f32) {
        if let Some(edit) = self.restored.take() {
            if let Some(pic) = &mut self.picture {
                let r = pic.at;
                pic.at = RectF::new(r.x * k, r.y * k, r.w * k, r.h * k);
            }
            self.restore_edit(edit.mapped(k, 0.0, 0.0));
        }
    }

    /// Edit `picture` instead of the screen.
    pub fn set_picture(&mut self, picture: Picture) {
        let at = picture.at;
        self.picture = Some(picture);
        // It already has whatever border and background it was given.
        self.opts.border = None;
        self.restore_edit(Edit {
            monitor: 0,
            rect: at,
            window: None,
            lasso: None,
            framed: false,
            markup: Vec::new(),
        });
    }

    /// Hand out the screen as it was captured. The overlay is finished.
    pub fn take_screen(&mut self) -> (Vec<u32>, u32, u32) {
        self.restore_patch();
        match self.original.take() {
            Some(original) => original,
            None => (std::mem::take(&mut self.px), self.w, self.h),
        }
    }

    /// The finished snip: [`Overlay::compose`], or the edited picture at its
    /// own size.
    pub(super) fn export(&self) -> Option<Image> {
        let Some(pic) = &self.picture else {
            return self.compose();
        };
        let sel = self.sel.as_ref()?;
        let k = pic.w as f32 / pic.at.w.max(1.0);
        let r = RectF::new(
            (sel.rect.x - pic.at.x) * k,
            (sel.rect.y - pic.at.y) * k,
            sel.rect.w * k,
            sel.rect.h * k,
        )
        .round();
        let seen = r.intersect(&RectI::new(0, 0, pic.w as i32, pic.h as i32));
        if seen.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity((seen.w * seen.h) as usize);
        for y in seen.y..seen.bottom() {
            let row = y as usize * pic.w as usize;
            out.extend_from_slice(&pic.px[row + seen.x as usize..row + seen.right() as usize]);
        }
        {
            let src = Source {
                px: &pic.px,
                w: pic.w,
                h: pic.h,
            };
            let mut c = Canvas::new(&mut out, seen.w as u32, seen.h as u32)
                .with_offset(-seen.x as f32, -seen.y as f32);
            for a in &self.annotations {
                a.mapped(k, -pic.at.x * k, -pic.at.y * k)
                    .draw(&mut c, &src, self.scale * k);
            }
        }
        let mut rgba = Vec::with_capacity(out.len() * 4);
        for (i, p) in out.iter().enumerate() {
            let (x, y) = (seen.x + i as i32 % seen.w, seen.y + i as i32 / seen.w);
            let own = pic
                .alpha
                .as_ref()
                .map_or(255, |a| a[(y * pic.w as i32 + x) as usize] as u32);
            let mask = sel.mask.as_ref().map_or(255, |m| {
                let (mx, my) = ((x - r.x) * m.rect.w / r.w, (y - r.y) * m.rect.h / r.h);
                m.a[(my * m.rect.w + mx) as usize] as u32
            });
            let a = (own * mask / 255) as u8;
            rgba.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, a]);
        }
        let img = Image {
            w: seen.w as u32,
            h: seen.h as u32,
            rgba,
        };
        Some(match self.opts.frame {
            Some((a, b)) => crate::output::frame(&img, a, b, self.scale * k),
            None => img,
        })
    }
}

/// How a picture is shown on a `w` x `h` monitor: as it is if it fits, or
/// else smaller, in the middle. Returns (scale, x, y).
pub fn fit(iw: u32, ih: u32, w: u32, h: u32) -> (f32, f32, f32) {
    let k = (w as f32 / iw.max(1) as f32)
        .min(h as f32 / ih.max(1) as f32)
        .min(1.0);
    let off = |outer: u32, inner: u32| ((outer as f32 - inner as f32 * k) / 2.0).floor().max(0.0);
    (k, off(w, iw), off(h, ih))
}

/// `px` (`iw` x `ih`) placed on an otherwise empty `w` x `h` screen by [`fit`].
pub fn fitted(px: &[u32], iw: u32, ih: u32, w: u32, h: u32) -> Vec<u32> {
    placed(px, iw, ih, w, h, fit(iw, ih, w, h))
}

fn placed(px: &[u32], iw: u32, ih: u32, w: u32, h: u32, (k, x, y): (f32, f32, f32)) -> Vec<u32> {
    let mut out = vec![theme::PANEL_SOLID.to_u32(); (w * h) as usize];
    if k >= 1.0 {
        blit(&mut out, w, px, iw, x, y);
        return out;
    }
    // Averages the pixels, which keeps small text readable.
    let size = |v: u32, max: u32| ((v as f32 * k).round() as u32).clamp(1, max);
    let (tw, th) = (size(iw, w), size(ih, h));
    if let Some(img) = image::RgbaImage::from_raw(iw, ih, crate::gfx::argb_to_rgba(px)) {
        let small = image::imageops::resize(&img, tw, th, image::imageops::FilterType::Triangle);
        blit(&mut out, w, &crate::gfx::rgba_to_argb(&small), tw, x, y);
    }
    out
}

fn blit(out: &mut [u32], w: u32, px: &[u32], iw: u32, x: f32, y: f32) {
    let (w, iw, x, y) = (w as usize, iw as usize, x as usize, y as usize);
    let n = iw.min(w - x);
    for (row, line) in px.chunks_exact(iw).enumerate() {
        let o = (y + row) * w + x;
        if let Some(to) = out.get_mut(o..o + n) {
            to.copy_from_slice(&line[..n]);
        }
    }
}
