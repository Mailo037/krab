//! Krab's icon, drawn as vectors so it scales from a 16px tray icon to a
//! banner without shipping any bitmap assets.
//!
//! There are two drawings, each in three colours; `app_icon` in the config
//! picks one. All share one look: a smooth tile with a thin light edge, a
//! simple round-ended sign on it and a soft shadow below the sign.

use crate::geom::RectF;
use crate::gfx::{premul_argb_to_rgba, push_rrect, rrect_path, Canvas, Color};
use std::sync::atomic::{AtomicU8, Ordering};
use tiny_skia::{BlendMode, FillRule, LineCap, LineJoin, Path, PathBuilder, Stroke, Transform};

/// Everything is authored on a grid of this size.
const GRID: f32 = 1024.0;
/// How much bigger the sign is on its tile where the icon is shown tiny.
const SMALL: f32 = 1.2;

/// One of the icons to choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    FrameOrange,
    FrameDark,
    FrameLight,
    CrabOrange,
    CrabDark,
    CrabLight,
}

impl Mark {
    /// The first one is the default.
    pub const ALL: [Mark; 6] = [
        Mark::FrameOrange,
        Mark::FrameDark,
        Mark::FrameLight,
        Mark::CrabOrange,
        Mark::CrabDark,
        Mark::CrabLight,
    ];

    /// Its name in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Mark::FrameOrange => "frame-orange",
            Mark::FrameDark => "frame-dark",
            Mark::FrameLight => "frame-light",
            Mark::CrabOrange => "crab-orange",
            Mark::CrabDark => "crab-dark",
            Mark::CrabLight => "crab-light",
        }
    }

    /// Anything unknown is the default.
    pub fn parse(s: &str) -> Mark {
        let s = s.trim();
        let found = Mark::ALL.iter().find(|m| m.key().eq_ignore_ascii_case(s));
        *found.unwrap_or(&Mark::ALL[0])
    }

    fn parts(self) -> Vec<Part> {
        match self {
            Mark::FrameOrange | Mark::FrameDark | Mark::FrameLight => frame(),
            Mark::CrabOrange | Mark::CrabDark | Mark::CrabLight => crab(),
        }
    }

    fn colors(self) -> Colors {
        let dark_tile = (0x1A1A1B, 0x000000);
        let dark_edge = (0x5A5A5D, 0x1C1C1D);
        match self {
            Mark::FrameOrange | Mark::CrabOrange => Colors {
                tile: dark_tile,
                tile_edge: dark_edge,
                sign: (0xFF8A4D, 0xD9480F),
                sign_edge: (0xFFC7A6, 0xFF8A4D),
                shadow: 0.5,
            },
            Mark::FrameDark | Mark::CrabDark => Colors {
                tile: dark_tile,
                tile_edge: dark_edge,
                sign: (0xE6E6E8, 0x939398),
                sign_edge: (0xFFFFFF, 0xE8E8EA),
                shadow: 0.5,
            },
            Mark::FrameLight | Mark::CrabLight => Colors {
                tile: (0xFFFFFF, 0xE6E5E1),
                tile_edge: (0xF4F3F0, 0xCFCEC9),
                sign: (0x3B3B3D, 0x060606),
                sign_edge: (0x8C8C90, 0x3A3A3C),
                shadow: 0.22,
            },
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The icon Krab shows right now.
pub fn current() -> Mark {
    Mark::ALL[CURRENT.load(Ordering::Relaxed) as usize]
}

/// Use another icon from now on. False when it is the one in use.
pub fn set_current(mark: Mark) -> bool {
    CURRENT.swap(mark as u8, Ordering::Relaxed) != mark as u8
}

/// Gradients from the top left to the bottom right, as `0xRRGGBB`.
struct Colors {
    tile: (u32, u32),
    tile_edge: (u32, u32),
    sign: (u32, u32),
    sign_edge: (u32, u32),
    shadow: f32,
}

/// A piece of a sign, drawn with a round pen. `fill` also paints the inside:
/// the pen then makes its corners round.
struct Part {
    path: Path,
    pen: f32,
    fill: bool,
}

impl Part {
    fn new(pen: f32, fill: bool, draw: impl FnOnce(&mut PathBuilder)) -> Option<Part> {
        let mut pb = PathBuilder::new();
        draw(&mut pb);
        let path = pb.finish()?;
        Some(Part { path, pen, fill })
    }
}

/// Two eyes (or eye stalks): upright strokes at the same height.
fn eyes(x: f32, top: f32, bottom: f32, pen: f32) -> Option<Part> {
    Part::new(pen, false, |pb| {
        for x in [x, GRID - x] {
            pb.move_to(x, top);
            pb.line_to(x, bottom);
        }
    })
}

/// A claw: a disc with a wedge cut out, opening towards `open` (degrees,
/// clockwise from +x).
fn claw(cx: f32, cy: f32, r: f32, open: f32, gap: f32) -> Option<Part> {
    const STEPS: usize = 48;
    let pen = 44.0;
    let q = r - pen / 2.0;
    Part::new(pen, true, |pb| {
        let (s, c) = open.to_radians().sin_cos();
        pb.move_to(cx - r * 0.12 * c, cy - r * 0.12 * s);
        for i in 0..=STEPS {
            let a = open + gap / 2.0 + (360.0 - gap) * i as f32 / STEPS as f32;
            let (s, c) = a.to_radians().sin_cos();
            pb.line_to(cx + q * c, cy + q * s);
        }
        pb.close();
    })
}

/// The four corners of a selection, with two eyes looking out of it.
fn frame() -> Vec<Part> {
    let corners = Part::new(88.0, false, |pb| {
        let (near, far) = (218.0, GRID - 218.0);
        let (arm, bend) = (184.0, 116.0);
        // How far the curve's handles stay from the corner, for a circle.
        let k = bend * 0.447_715_25;
        for (x, y) in [(near, near), (far, near), (far, far), (near, far)] {
            let dx = if x == near { 1.0 } else { -1.0 };
            let dy = if y == near { 1.0 } else { -1.0 };
            pb.move_to(x, y + arm * dy);
            pb.line_to(x, y + bend * dy);
            pb.cubic_to(x, y + k * dy, x + k * dx, y, x + bend * dx, y);
            pb.line_to(x + arm * dx, y);
        }
    });
    [corners, eyes(424.0, 446.0, 578.0, 92.0)]
        .into_iter()
        .flatten()
        .collect()
}

/// The crab: a body with two eye stalks and two raised claws.
fn crab() -> Vec<Part> {
    let arms = Part::new(76.0, false, |pb| {
        pb.move_to(360.0, 640.0);
        pb.cubic_to(276.0, 610.0, 254.0, 540.0, 274.0, 430.0);
        pb.move_to(664.0, 640.0);
        pb.cubic_to(748.0, 610.0, 770.0, 540.0, 750.0, 430.0);
    });
    let body = Part::new(80.0, true, |pb| {
        let r = RectF::new(296.0, 508.0, 432.0, 280.0).inflate(-40.0);
        push_rrect(pb, r, r.h / 2.0);
    });
    [
        arms,
        eyes(440.0, 416.0, 560.0, 72.0),
        body,
        claw(276.0, 336.0, 118.0, -60.0, 66.0),
        claw(748.0, 336.0, 118.0, -120.0, 66.0),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Paint the parts in one colour, `inset` grid units thinner on every side.
fn paint(c: &mut Canvas, parts: &[Part], inset: f32, col: Color, ts: Transform) {
    for part in parts {
        if part.fill {
            c.fill_path_ex(&part.path, col, FillRule::Winding, ts);
        }
        let pen = Stroke {
            width: part.pen - 2.0 * inset,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        c.stroke_path_ex(&part.path, &pen, col, BlendMode::SourceOver, ts);
    }
}

/// How much of each pixel `draw` covers, 0 to 1.
fn coverage(n: u32, draw: impl FnOnce(&mut Canvas)) -> Vec<f32> {
    let mut buf = vec![0u32; (n * n) as usize];
    draw(&mut Canvas::new(&mut buf, n, n));
    buf.iter().map(|p| (p >> 24) as f32 / 255.0).collect()
}

/// Gaussian blur of an `n` x `n` mask, moved down by `dy` pixels.
fn blurred(mask: &[f32], n: usize, sigma: f32, dy: f32) -> Vec<f32> {
    let reach = (sigma * 3.0 + dy).ceil() as isize;
    let pass = |src: &[f32], step: usize, stride: usize, shift: f32| {
        let mut kernel: Vec<f32> = (-reach..=reach)
            .map(|d| (-(d as f32 + shift).powi(2) / (2.0 * sigma * sigma)).exp())
            .collect();
        let sum: f32 = kernel.iter().sum();
        kernel.iter_mut().for_each(|k| *k /= sum);
        let mut out = vec![0.0; n * n];
        for line in 0..n {
            for i in 0..n {
                let from = (i as isize - reach).max(0);
                let to = (i as isize + reach).min(n as isize - 1);
                out[line * stride + i * step] = (from..=to)
                    .map(|j| {
                        let k = kernel[(j - i as isize + reach) as usize];
                        k * src[line * stride + j as usize * step]
                    })
                    .sum();
            }
        }
        out
    };
    pass(&pass(mask, 1, n, 0.0), n, 1, dy)
}

/// The icon as premultiplied `0xAARRGGBB` pixels.
fn render(mark: Mark, n: u32, small: bool) -> Vec<u32> {
    let k = n as f32 / GRID;
    let grow = if small { SMALL } else { 1.0 };
    let middle = GRID / 2.0 * (1.0 - grow);
    let ts = Transform::from_scale(grow, grow)
        .post_translate(middle, middle)
        .post_scale(k, k);
    let parts = mark.parts();
    let colors = mark.colors();
    let sign = |inset: f32| coverage(n, |c| paint(c, &parts, inset, Color::WHITE, ts));
    let tile = |inset: f32| {
        coverage(n, |c| {
            let r = RectF::new(0.0, 0.0, GRID, GRID).inflate(-inset);
            if let Some(p) = rrect_path(r, 230.0 - inset) {
                let ts = Transform::from_scale(k, k);
                c.fill_path_ex(&p, Color::WHITE, FillRule::Winding, ts);
            }
        })
    };

    // Colour and opacity per pixel, premultiplied.
    let mut px = vec![[0.0f32; 4]; (n * n) as usize];
    let mut put = |mask: &[f32], alpha: f32, cols: (u32, u32), a: (f32, f32), b: (f32, f32)| {
        let ch = |c: u32| [16, 8, 0].map(|s| ((c >> s) & 0xFF) as f32 / 255.0);
        let (ca, cb) = (ch(cols.0), ch(cols.1));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        for (i, (p, m)) in px.iter_mut().zip(mask).enumerate() {
            let m = m * alpha;
            if m <= 0.0 {
                continue;
            }
            let x = ((i as u32 % n) as f32 + 0.5) / k - a.0;
            let y = ((i as u32 / n) as f32 + 0.5) / k - a.1;
            let t = ((x * dx + y * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            for j in 0..3 {
                p[j] = p[j] * (1.0 - m) + (ca[j] + (cb[j] - ca[j]) * t) * m;
            }
            p[3] = p[3] * (1.0 - m) + m;
        }
    };
    let (ta, tb) = ((330.0, 0.0), (694.0, GRID));
    let (sa, sb) = ((390.0, 170.0), (634.0, 850.0));
    put(&tile(0.0), 1.0, colors.tile_edge, ta, tb);
    put(&tile(7.0), 1.0, colors.tile, ta, tb);
    let whole = sign(0.0);
    let shadow = blurred(&whole, n as usize, (20.0 * k).max(0.3), 18.0 * k);
    put(&shadow, colors.shadow, (0, 0), sa, sb);
    // From the light edge to the face in a few steps, so it looks bent.
    put(&whole, 1.0, colors.sign_edge, sa, sb);
    for inset in [1.8, 3.6, 5.4, 7.2] {
        put(&sign(inset), 0.4, colors.sign, sa, sb);
    }
    put(&sign(9.0), 1.0, colors.sign, sa, sb);

    px.iter()
        .map(|p| {
            let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u32;
            byte(p[3]) << 24 | byte(p[0]) << 16 | byte(p[1]) << 8 | byte(p[2])
        })
        .collect()
}

/// Draw the icon into `r`. `small` leaves less room around the sign, for
/// places where the icon is only a few pixels wide.
pub fn draw_mark(c: &mut Canvas, r: RectF, mark: Mark, small: bool) {
    let n = r.w.min(r.h).round().max(1.0);
    let (x, y) = (r.x + (r.w - n) / 2.0, r.y + (r.h - n) / 2.0);
    let dst = RectF::new(x.round(), y.round(), n, n);
    let px = if c.is_measuring() {
        Vec::new()
    } else {
        render(mark, n as u32, small)
    };
    c.draw_image(&px, n as u32, n as u32, dst, 0.0);
}

/// Draw only the sign of the icon, without its tile, in one colour.
pub fn draw_sign(c: &mut Canvas, r: RectF, mark: Mark, col: Color) {
    // The signs leave this much of the grid free on each side.
    let free = 160.0;
    let k = r.w.min(r.h) / (GRID - 2.0 * free);
    let at = r.center();
    let half = GRID / 2.0 * k;
    let ts = Transform::from_scale(k, k).post_translate(at.x - half, at.y - half);
    paint(c, &mark.parts(), 0.0, col, ts);
}

/// Render the icon to straight-alpha RGBA (for tray and window icons).
pub fn mark_rgba(mark: Mark, size: u32, small: bool) -> Vec<u8> {
    premul_argb_to_rgba(&render(mark, size, small))
}

/// The icon as a PNG file.
pub fn png(mark: Mark, size: u32, small: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = image::write_buffer_with_format(
        &mut std::io::Cursor::new(&mut out),
        &mark_rgba(mark, size, small),
        size,
        size,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    );
    out
}

/// The icon as a Windows `.ico` file: PNG images in the usual sizes.
pub fn ico(mark: Mark) -> Vec<u8> {
    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    let pngs = sizes.map(|s| png(mark, s, s < 32));
    let mut ico = vec![0, 0, 1, 0];
    ico.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, png) in sizes.iter().zip(&pngs) {
        // 256 becomes 0, which is how the format writes it.
        let dim = *s as u8;
        ico.extend_from_slice(&[dim, dim, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    ico.extend(pngs.into_iter().flatten());
    ico
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_tile_with_clear_corners_and_a_sign() {
        for mark in Mark::ALL {
            for (size, small) in [(16, true), (64, true), (128, false)] {
                let px = mark_rgba(mark, size, small);
                assert_eq!(px.len(), (size * size * 4) as usize);
                assert!(px[3] < 40, "{mark:?}: the corner is clear");
                let opaque = px.chunks_exact(4).filter(|p| p[3] == 255);
                let luma: Vec<u32> = opaque
                    .map(|p| p[..3].iter().map(|v| *v as u32).sum())
                    .collect();
                assert!(luma.len() > (size * size / 2) as usize);
                let (min, max) = (luma.iter().min().unwrap(), luma.iter().max().unwrap());
                assert!(max - min > 250, "{mark:?}: the sign stands out");
            }
        }
    }

    #[test]
    fn names_are_read_back() {
        for (i, mark) in Mark::ALL.into_iter().enumerate() {
            assert_eq!(Mark::parse(mark.key()), mark);
            assert_eq!(mark as usize, i);
        }
        assert_eq!(Mark::parse(" Crab-Dark "), Mark::CrabDark);
        assert_eq!(Mark::parse("lobster"), Mark::FrameOrange);
    }

    #[test]
    fn an_ico_file_points_at_its_pictures() {
        let ico = ico(Mark::FrameOrange);
        let u32_at = |i: usize| u32::from_le_bytes(ico[i..i + 4].try_into().unwrap()) as usize;
        for i in 0..7 {
            let (len, at) = (u32_at(6 + i * 16 + 8), u32_at(6 + i * 16 + 12));
            assert_eq!(&ico[at..at + 4], b"\x89PNG");
            assert!(at + len <= ico.len());
        }
    }
}
