//! The fill tool: a click colours everything around it up to the next edge,
//! like the paint bucket of a drawing program.

use super::*;

/// How much a colour channel may differ from the clicked pixel and still
/// count as the same area.
const TOLERANCE: u8 = 24;
/// How far the colour reaches under the markup around it, so that no gap
/// shows along soft edges.
const TUCK: usize = 2;

impl Overlay {
    /// Fill the area around `p` with the current colour.
    pub(super) fn fill_at(&mut self, p: Pt) {
        let Some(sel) = self.selection() else {
            return;
        };
        let r = sel.intersect(&self.bounds().round());
        let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
        if !r.contains(x, y) {
            return;
        }
        let (w, h) = (r.w as usize, r.h as usize);
        let seed = ((x - r.x) as usize, (y - r.y) as usize);
        let at = seed.1 * w + seed.0;

        // Over the live screen only the drawing itself has edges.
        let blank = self.live_tools_only();
        let base: Vec<u32> = if blank {
            vec![0; w * h]
        } else {
            (r.y..r.bottom())
                .flat_map(|y| {
                    let o = y as usize * self.w as usize;
                    &self.px[o + r.x as usize..o + r.right() as usize]
                })
                .copied()
                .collect()
        };
        let mut px = base.clone();
        // The colour goes right above what is visible at the clicked spot,
        // and so below the lines that surround it.
        let mut above = 0;
        {
            let src = Source {
                px: &self.px,
                w: self.w,
                h: self.h,
            };
            for (i, a) in self.annotations.iter().enumerate() {
                let before = px[at];
                let mut c =
                    Canvas::new(&mut px, w as u32, h as u32).with_offset(-r.x as f32, -r.y as f32);
                a.draw(&mut c, &src, self.scale);
                if px[at] != before {
                    above = i + 1;
                }
            }
        }
        if px[at] == self.color.to_u32() {
            return;
        }
        let mut inside = flood(&px, w, h, seed);
        if blank && touches_every_side(&inside, w, h) {
            // It would cover the whole screen.
            self.flash("Click inside a closed shape to fill it");
            return;
        }
        let ink: Vec<bool> = px.iter().zip(&base).map(|(a, b)| a != b).collect();
        tuck_under(&mut inside, &ink, w, h);
        let mut loops = outline(&inside, w, h);
        for p in loops.iter_mut().flatten() {
            *p = Pt::new(p.x + r.x as f32, p.y + r.y as f32);
        }
        self.checkpoint();
        let fill = Annotation {
            shape: Shape::Area(loops),
            color: self.color,
            width: self.stroke_width(),
        };
        self.annotations.insert(above, fill);
    }
}

fn similar(a: u32, b: u32) -> bool {
    a.to_ne_bytes()
        .iter()
        .zip(b.to_ne_bytes())
        .all(|(a, b)| a.abs_diff(b) <= TOLERANCE)
}

/// The pixels connected to `seed` that look like it.
fn flood(px: &[u32], w: usize, h: usize, seed: (usize, usize)) -> Vec<bool> {
    let want = px[seed.1 * w + seed.0];
    let mut inside = vec![false; w * h];
    let mut todo = vec![seed];
    while let Some((x, y)) = todo.pop() {
        let row = y * w;
        let open = |x: usize| !inside[row + x] && similar(px[row + x], want);
        if !open(x) {
            continue;
        }
        let (mut a, mut b) = (x, x + 1);
        while a > 0 && open(a - 1) {
            a -= 1;
        }
        while b < w && open(b) {
            b += 1;
        }
        inside[row + a..row + b].fill(true);
        for next in [y.wrapping_sub(1), y + 1] {
            if next >= h {
                continue;
            }
            // One start per stretch is enough.
            let mut run = false;
            for x in a..b {
                let i = next * w + x;
                let open = !inside[i] && similar(px[i], want);
                if open && !run {
                    todo.push((x, next));
                }
                run = open;
            }
        }
    }
    inside
}

fn touches_every_side(inside: &[bool], w: usize, h: usize) -> bool {
    inside[..w].contains(&true)
        && inside[(h - 1) * w..].contains(&true)
        && (0..h).any(|y| inside[y * w])
        && (0..h).any(|y| inside[y * w + w - 1])
}

/// Grow the area a little, but only where there is markup to hide it.
fn tuck_under(inside: &mut [bool], ink: &[bool], w: usize, h: usize) {
    for _ in 0..TUCK {
        let grown: Vec<usize> = (0..w * h)
            .filter(|&i| {
                let (x, y) = (i % w, i / w);
                !inside[i]
                    && ink[i]
                    && ((x > 0 && inside[i - 1])
                        || (x + 1 < w && inside[i + 1])
                        || (y > 0 && inside[i - w])
                        || (y + 1 < h && inside[i + w]))
            })
            .collect();
        for i in grown {
            inside[i] = true;
        }
    }
}

/// The edges of the area as closed loops along the pixel borders; holes are
/// loops of their own.
fn outline(inside: &[bool], w: usize, h: usize) -> Vec<Vec<Pt>> {
    // For every pixel corner, the borders leaving it with the area on their
    // right-hand side: bit 0 right, 1 down, 2 left, 3 up.
    let vw = w + 1;
    let mut out = vec![0u8; vw * (h + 1)];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !inside[i] {
                continue;
            }
            let v = y * vw + x;
            if y == 0 || !inside[i - w] {
                out[v] |= 1;
            }
            if x + 1 == w || !inside[i + 1] {
                out[v + 1] |= 2;
            }
            if y + 1 == h || !inside[i + w] {
                out[v + vw + 1] |= 4;
            }
            if x == 0 || !inside[i - 1] {
                out[v + vw] |= 8;
            }
        }
    }
    let pt = |v: usize| Pt::new((v % vw) as f32, (v / vw) as f32);
    let mut loops = Vec::new();
    // Every loop goes right somewhere.
    for start in 0..out.len() {
        while out[start] & 1 != 0 {
            let (mut at, mut dir) = (start, 0);
            let mut pts = vec![pt(start)];
            loop {
                out[at] &= !(1 << dir);
                at = match dir {
                    0 => at + 1,
                    1 => at + vw,
                    2 => at - 1,
                    _ => at - vw,
                };
                if at == start {
                    break;
                }
                // Where two pixels only touch at a corner, stay on this one.
                let ways = [(dir + 1) % 4, dir, (dir + 3) % 4];
                let Some(next) = ways.into_iter().find(|d| out[at] & (1 << d) != 0) else {
                    break;
                };
                if next != dir {
                    pts.push(pt(at));
                }
                dir = next;
            }
            loops.push(pts);
        }
    }
    loops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_follow_the_pixels_and_keep_holes() {
        // A 3 x 3 block without its middle, and a pixel touching its corner.
        let rows = ["###.", "#.#.", "###.", "...#"];
        let inside: Vec<bool> = rows
            .iter()
            .flat_map(|r| r.bytes())
            .map(|b| b == b'#')
            .collect();
        let loops = outline(&inside, 4, 4);
        assert_eq!(loops.len(), 3, "{loops:?}");
        assert!(loops.iter().all(|l| l.len() == 4), "{loops:?}");
    }

    #[test]
    fn flooding_stops_at_edges_and_corners() {
        let rows = ["..#..", "..#..", "##...", "....."];
        let px: Vec<u32> = rows
            .iter()
            .flat_map(|r| r.bytes())
            .map(|b| if b == b'#' { 0xFF00_0000 } else { 0xFFFF_FFFF })
            .collect();
        let count = |seed| flood(&px, 5, 4, seed).iter().filter(|i| **i).count();
        assert_eq!(count((0, 0)), 4);
        assert_eq!(count((4, 3)), 12);
    }
}
