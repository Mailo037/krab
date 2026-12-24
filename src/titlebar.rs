//! The title bar Krab draws itself, for the settings and the edit window:
//! the window buttons on the right, the title of the edit window in the middle, and the edges that
//! resize the window. Sizes are logical pixels.

use crate::geom::{Pt, RectF};
use crate::gfx::icons::{self, Icon};
use crate::gfx::{text, theme, Canvas, Color};
use winit::window::ResizeDirection;

/// Height of the title bar of the settings.
pub const HEIGHT: f32 = 44.0;
/// How close to the window edge a press resizes the window.
pub const EDGE: f32 = 5.0;
/// Behind a button under the pointer.
pub const HOVER: Color = Color::rgba(255, 255, 255, 30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Minimize,
    Fullscreen,
    Close,
}

/// The window buttons in a title bar `w` x `h`: at the top right, each as wide
/// as it is high, so that what lights up under the pointer is a circle.
pub fn controls(w: f32, h: f32) -> [(RectF, Control); 3] {
    const SIZE: f32 = 28.0;
    let y = (h - SIZE) / 2.0;
    let at = |i: f32| RectF::new(w - y - SIZE - i * (SIZE + 4.0), y, SIZE, SIZE);
    [
        (at(2.0), Control::Minimize),
        (at(1.0), Control::Fullscreen),
        (at(0.0), Control::Close),
    ]
}

/// The edge of a `w` x `h` window that is under `p`, if any.
pub fn edge_at(p: Pt, w: f32, h: f32) -> Option<ResizeDirection> {
    use ResizeDirection::*;
    let near = |d: f32| d < EDGE;
    // Corners are easier to hit than edges.
    let corner = |dx: f32, dy: f32| dx.max(dy) < 2.0 * EDGE && dx.min(dy) < EDGE;
    let (l, r, t, b) = (p.x, w - p.x, p.y, h - p.y);
    if corner(l, t) {
        Some(NorthWest)
    } else if corner(r, t) {
        Some(NorthEast)
    } else if corner(l, b) {
        Some(SouthWest)
    } else if corner(r, b) {
        Some(SouthEast)
    } else if near(l) {
        Some(West)
    } else if near(r) {
        Some(East)
    } else if near(t) {
        Some(North)
    } else if near(b) {
        Some(South)
    } else {
        None
    }
}

/// The quiet title in the middle of a bar `w` x `h`.
pub fn draw_title(c: &mut Canvas, s: f32, w: f32, h: f32, title: &str) {
    let m = Pt::new(w / 2.0 * s, h / 2.0 * s);
    text::ui().draw_centered(c, title, m.x, m.y, 12.5 * s, theme::TEXT_DIM);
}

/// Draw the window buttons placed by [`controls`].
pub fn draw_controls(
    c: &mut Canvas,
    s: f32,
    buttons: &[(RectF, Control)],
    hover: Option<Control>,
    fullscreen: bool,
) {
    let pt = |p: Pt| Pt::new(p.x * s, p.y * s);
    let px = |r: RectF| RectF::new(r.x * s, r.y * s, r.w * s, r.h * s);
    for &(r, control) in buttons {
        let over = hover == Some(control);
        if over {
            let col = match control {
                Control::Close => theme::DANGER,
                _ => HOVER,
            };
            c.fill_squircle(px(r), col);
        }
        // Out of the way until they are needed.
        let ink = if over { theme::TEXT } else { theme::TEXT_DIM };
        let m = r.center();
        match control {
            Control::Minimize => c.line(
                pt(Pt::new(m.x - 4.5, m.y)),
                pt(Pt::new(m.x + 4.5, m.y)),
                1.3 * s,
                ink,
            ),
            Control::Fullscreen => {
                let icon = if fullscreen {
                    Icon::Shrink
                } else {
                    Icon::Expand
                };
                icons::draw(c, icon, pt(m), 13.0 * s, ink);
            }
            Control::Close => icons::draw(c, Icon::Close, pt(m), 12.0 * s, ink),
        }
    }
}
