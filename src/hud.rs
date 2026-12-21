//! Small floating status surfaces: the "copied" toast, the delay countdown
//! and the recording indicator. Rendering is pure; windows live in `app`.

use crate::geom::{Pt, RectF};
use crate::gfx::{icons, text, theme, Canvas, Color};
use crate::output::Image;
use crate::record::Control;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where on the screen notifications appear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastPos {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl ToastPos {
    pub const ALL: [ToastPos; 6] = [
        ToastPos::TopLeft,
        ToastPos::TopCenter,
        ToastPos::TopRight,
        ToastPos::BottomLeft,
        ToastPos::BottomCenter,
        ToastPos::BottomRight,
    ];

    /// The name in `config.toml`.
    pub fn key(self) -> &'static str {
        match self {
            ToastPos::TopLeft => "top-left",
            ToastPos::TopCenter => "top-center",
            ToastPos::TopRight => "top-right",
            ToastPos::BottomLeft => "bottom-left",
            ToastPos::BottomCenter => "bottom-center",
            ToastPos::BottomRight => "bottom-right",
        }
    }

    /// Unknown names give the default, bottom right.
    pub fn parse(s: &str) -> ToastPos {
        let s = s.trim().to_ascii_lowercase().replace(['_', ' '], "-");
        Self::ALL
            .into_iter()
            .find(|p| p.key() == s)
            .unwrap_or(ToastPos::BottomRight)
    }

    pub fn top(self) -> bool {
        matches!(
            self,
            ToastPos::TopLeft | ToastPos::TopCenter | ToastPos::TopRight
        )
    }

    /// -1 left, 0 middle, 1 right.
    pub fn column(self) -> i32 {
        match self {
            ToastPos::TopLeft | ToastPos::BottomLeft => -1,
            ToastPos::TopCenter | ToastPos::BottomCenter => 0,
            ToastPos::TopRight | ToastPos::BottomRight => 1,
        }
    }

    /// Top-left corner of a `w` x `h` toast inside `area`, `margin` away
    /// from its edges.
    pub fn place(self, area: crate::geom::RectI, w: i32, h: i32, margin: i32) -> (i32, i32) {
        let x = match self.column() {
            -1 => area.x + margin,
            0 => area.x + (area.w - w) / 2,
            _ => area.right() - w - margin,
        };
        let y = if self.top() {
            area.y + margin
        } else {
            area.bottom() - h - margin
        };
        (x, y)
    }
}

/// How big notifications are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastSize {
    /// A small pill without a picture.
    Small,
    /// A small picture of the snip with the text on it.
    Medium,
    /// A big picture of the snip with the text on it.
    Large,
}

impl ToastSize {
    pub fn key(self) -> &'static str {
        match self {
            ToastSize::Small => "small",
            ToastSize::Medium => "medium",
            ToastSize::Large => "large",
        }
    }

    pub fn parse(s: &str) -> ToastSize {
        match s.trim().to_ascii_lowercase().as_str() {
            "small" => ToastSize::Small,
            "large" => ToastSize::Large,
            _ => ToastSize::Medium,
        }
    }

    /// Largest picture kept for a toast of this size.
    pub fn thumb_size(self) -> (u32, u32) {
        match self {
            ToastSize::Large => (800, 600),
            _ => (600, 450),
        }
    }
}

/// What kind of news a toast brings; picks its icon and colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something worked (copied, saved).
    Done,
    /// Something did not work.
    Problem,
    /// News about Krab itself (running, updated).
    Info,
}

impl Tone {
    /// Guess the tone from a toast's title.
    pub fn guess(title: &str) -> Tone {
        let t = title.to_ascii_lowercase();
        if ["could not", "failed", "no text"]
            .iter()
            .any(|w| t.contains(w))
        {
            Tone::Problem
        } else if t.starts_with("krab ") || t.starts_with("notifications") {
            Tone::Info
        } else {
            Tone::Done
        }
    }

    pub fn color(self) -> Color {
        match self {
            Tone::Done => Color::rgb(0x3D, 0xD6, 0x8C),
            Tone::Problem => theme::DANGER,
            Tone::Info => theme::ACCENT,
        }
    }
}

/// How long a toast stays when the pointer is not on it.
pub const TOAST_TIME: Duration = Duration::from_millis(4000);

/// The round and pill buttons, and how they look under the pointer.
const BUTTON: Color = Color::rgb(0x2C, 0x2D, 0x33);
const BUTTON_OVER: Color = Color::rgb(0x50, 0x52, 0x5C);

/// Height of the countdown, recording and scrolling pills, and where their
/// text starts (logical pixels).
const PILL_H: f32 = 56.0;
const PILL_TEXT_X: f32 = 58.0;

/// Where the parts of a toast go (device pixels).
struct ToastLayout {
    w: f32,
    h: f32,
    /// The picture of the snip is the whole card; without it the toast is a
    /// pill.
    picture: bool,
    /// The ring that shows the time left: centre and radius.
    ring: (Pt, f32),
    text_x: f32,
    /// Where the text has to end.
    text_right: f32,
    title_em: f32,
    detail_em: f32,
    /// Vertical centre of the text block.
    text_cy: f32,
    close: RectF,
    /// Buttons for the saved file, if there is one and room for them.
    edit: Option<RectF>,
    folder: Option<RectF>,
}

pub enum Hud {
    Toast {
        title: String,
        detail: String,
        /// Preview of what was captured.
        thumb: Option<Image>,
        /// Opened when the toast is clicked.
        action: Option<PathBuf>,
        tone: Tone,
        size: ToastSize,
        /// It is at the top of the screen: the text is at the top of the
        /// picture then and the buttons below it.
        top: bool,
        /// How much of its time is left, 1 to 0 (the ring).
        left: f32,
        /// Pointer position (device pixels) while it is over the toast.
        pointer: Option<Pt>,
    },
    Countdown {
        deadline: Instant,
        /// The whole delay (the ring shows how much of it is left).
        total: Duration,
    },
    Recording {
        control: Arc<Control>,
        /// Set once stop was requested and the file is being finalized.
        saving: bool,
        /// Pointer position (device pixels) while it is over the HUD.
        pointer: Option<Pt>,
        /// Markup can be drawn over the recording (`None`: not here), and
        /// whether the user is drawing right now.
        drawing: Option<bool>,
    },
    /// A scrolling capture is collecting rows.
    Scrolling {
        /// Rows collected so far.
        height: Arc<AtomicU32>,
        /// Krab scrolls by itself (otherwise the user scrolls).
        auto: bool,
    },
}

/// What a click on a HUD does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudHit {
    /// Start or stop drawing over the recording.
    Draw,
    Pause,
    Stop,
    /// The close button of a toast.
    Close,
    /// Edit the saved file of a toast.
    Edit,
    /// Show the saved file of a toast in its folder.
    Folder,
    Other,
}

impl Hud {
    pub fn toast(
        title: String,
        detail: String,
        thumb: Option<Image>,
        action: Option<PathBuf>,
        size: ToastSize,
    ) -> Hud {
        Hud::Toast {
            tone: Tone::guess(&title),
            title,
            detail,
            thumb,
            action,
            size,
            top: false,
            left: 1.0,
            pointer: None,
        }
    }

    /// Lay a toast out for the top of the screen, or for the bottom.
    pub fn at_top(mut self, on: bool) -> Hud {
        if let Hud::Toast { top, .. } = &mut self {
            *top = on;
        }
        self
    }

    /// Remember where the pointer is over the HUD (device pixels).
    pub fn set_pointer(&mut self, p: Option<Pt>) {
        if let Hud::Toast { pointer, .. } | Hud::Recording { pointer, .. } = self {
            *pointer = p;
        }
    }

    fn toast_layout(
        title: &str,
        detail: &str,
        thumb: Option<&Image>,
        has_file: bool,
        size: ToastSize,
        top: bool,
        s: f32,
    ) -> ToastLayout {
        // Built in logical pixels, scaled at the end.
        let mut l = match (size, thumb) {
            (ToastSize::Medium | ToastSize::Large, Some(img)) => {
                let large = size == ToastSize::Large;
                let w = if large { 400.0 } else { 300.0 };
                let full = w * img.h as f32 / img.w.max(1) as f32;
                let h = if large {
                    full.clamp(220.0, 280.0)
                } else {
                    full.clamp(160.0, 200.0)
                };
                let (cy, button_y) = if top {
                    (32.0, h - 44.0)
                } else {
                    (h - 32.0, 12.0)
                };
                let button = |right: f32, w: f32| RectF::new(right - w, button_y, w, 32.0);
                let close = button(w - 12.0, 32.0);
                let folder = button(close.x - 8.0, 88.0);
                let edit = button(folder.x - 8.0, 74.0);
                ToastLayout {
                    w,
                    h,
                    picture: true,
                    ring: (Pt::new(32.0, cy), 18.0),
                    text_x: 62.0,
                    text_right: w - 14.0,
                    title_em: 14.0,
                    detail_em: 12.0,
                    text_cy: cy,
                    close,
                    edit: has_file.then_some(edit),
                    folder: has_file.then_some(folder),
                }
            }
            _ => {
                let (h, r, title_em, detail_em) = match size {
                    ToastSize::Small => (48.0, 15.0, 13.0, 11.0),
                    ToastSize::Medium => (56.0, 18.0, 14.0, 12.0),
                    ToastSize::Large => (68.0, 22.0, 15.5, 13.0),
                };
                let face = text::ui();
                let cy = h / 2.0;
                let text_x = cy + r + 12.0;
                let text_w = face
                    .measure(title, title_em)
                    .max(face.measure(detail, detail_em))
                    .ceil();
                let w = (text_x + text_w + cy - 4.0).min(460.0);
                ToastLayout {
                    w,
                    h,
                    picture: false,
                    ring: (Pt::new(cy, cy), r),
                    text_x,
                    text_right: w - cy + 5.0,
                    title_em,
                    detail_em,
                    text_cy: cy,
                    // The ring turns into the close button.
                    close: RectF::new(cy - r, cy - r, 2.0 * r, 2.0 * r),
                    edit: None,
                    folder: None,
                }
            }
        };
        let k = |r: RectF| RectF::new(r.x * s, r.y * s, r.w * s, r.h * s);
        l.w *= s;
        l.h *= s;
        l.ring = (Pt::new(l.ring.0.x * s, l.ring.0.y * s), l.ring.1 * s);
        l.text_x *= s;
        l.text_right *= s;
        l.title_em *= s;
        l.detail_em *= s;
        l.text_cy *= s;
        l.close = k(l.close);
        l.edit = l.edit.map(k);
        l.folder = l.folder.map(k);
        l
    }

    /// Corner radius in logical pixels. [`render`](Self::render) fills the
    /// whole rectangle; whoever shows it cuts the corners.
    pub fn radius(&self) -> f32 {
        match self {
            Hud::Toast { thumb, size, .. } => {
                if thumb.is_some() && *size != ToastSize::Small {
                    16.0
                } else {
                    self.size().1 / 2.0
                }
            }
            _ => self.size().1 / 2.0,
        }
    }

    /// Size in logical pixels.
    pub fn size(&self) -> (f32, f32) {
        match self {
            Hud::Toast {
                title,
                detail,
                thumb,
                action,
                size,
                top,
                ..
            } => {
                let l = Self::toast_layout(
                    title,
                    detail,
                    thumb.as_ref(),
                    action.is_some(),
                    *size,
                    *top,
                    1.0,
                );
                (l.w, l.h)
            }
            Hud::Countdown { .. } => (186.0, PILL_H),
            Hud::Recording { drawing, .. } => {
                (if drawing.is_some() { 290.0 } else { 248.0 }, PILL_H)
            }
            Hud::Scrolling { .. } => (240.0, PILL_H),
        }
    }

    /// The draw, pause and stop buttons of the recording HUD (device pixels).
    fn recording_buttons(w: f32, h: f32, s: f32) -> (RectF, RectF, RectF) {
        let (y, d) = (h / 2.0 - 18.0 * s, 36.0 * s);
        let stop = RectF::new(w - 88.0 * s, y, 78.0 * s, d);
        let pause = RectF::new(stop.x - 42.0 * s, y, d, d);
        let draw = RectF::new(pause.x - 42.0 * s, y, d, d);
        (draw, pause, stop)
    }

    /// What clicking at `p` (device pixels) on a `w` x `h` HUD does.
    pub fn hit(&self, p: Pt, w: f32, h: f32, scale: f32) -> HudHit {
        match self {
            Hud::Recording { drawing, .. } => {
                let (draw, pause, _) = Self::recording_buttons(w, h, scale);
                if drawing.is_some() && draw.contains(p) {
                    HudHit::Draw
                } else if pause.contains(p) {
                    HudHit::Pause
                } else {
                    HudHit::Stop
                }
            }
            Hud::Scrolling { .. } => HudHit::Stop,
            Hud::Toast {
                title,
                detail,
                thumb,
                action,
                size,
                top,
                ..
            } => {
                let l = Self::toast_layout(
                    title,
                    detail,
                    thumb.as_ref(),
                    action.is_some(),
                    *size,
                    *top,
                    scale,
                );
                let on = |r: Option<RectF>| r.is_some_and(|r| r.inflate(3.0 * scale).contains(p));
                if on(Some(l.close)) {
                    HudHit::Close
                } else if on(l.folder) {
                    HudHit::Folder
                } else if on(l.edit) {
                    HudHit::Edit
                } else {
                    HudHit::Other
                }
            }
            _ => HudHit::Other,
        }
    }

    /// How often the content changes (it needs redraws that often), if at all.
    pub fn frame_interval(&self) -> Option<Duration> {
        Some(match self {
            // The rings move smoothly.
            Hud::Toast { .. }
            | Hud::Countdown { .. }
            | Hud::Scrolling { .. }
            | Hud::Recording { saving: true, .. } => Duration::from_millis(33),
            _ => Duration::from_millis(200),
        })
    }

    pub fn render(&self, buf: &mut [u32], w: u32, h: u32, scale: f32, hovered: bool) {
        if w == 0 || h == 0 || buf.len() != (w * h) as usize {
            return;
        }
        let s = scale;
        buf.fill(theme::PANEL_SOLID.to_u32());
        let mut c = Canvas::new(buf, w, h);
        let (fw, fh) = (w as f32, h as f32);
        if hovered {
            c.fill_rect(RectF::new(0.0, 0.0, fw, fh), Color::rgba(255, 255, 255, 12));
        }

        let face = text::ui();

        match self {
            Hud::Toast {
                title,
                detail,
                thumb,
                action,
                tone,
                size,
                top,
                left,
                pointer,
            } => {
                let l = Self::toast_layout(
                    title,
                    detail,
                    thumb.as_ref(),
                    action.is_some(),
                    *size,
                    *top,
                    s,
                );
                let col = tone.color();
                let over = match pointer {
                    Some(p) if hovered => self.hit(*p, fw, fh, s),
                    _ => HudHit::Other,
                };

                let mut detail_col = theme::TEXT_DIM;
                if let (true, Some(img)) = (l.picture, thumb) {
                    // The picture fills the card and darkens towards the
                    // text, so that stays readable on any snip.
                    let all = RectF::new(0.0, 0.0, fw, fh);
                    let (px, iw, ih) = cover(img, fw / fh);
                    c.draw_image(&px, iw, ih, all, 0.0);
                    if let Some(path) = crate::gfx::rrect_path(all, 0.0) {
                        let shade = Color::rgb(0x10, 0x11, 0x14);
                        let (clear, dark) = if *top {
                            (132.0 * s, 54.0 * s)
                        } else {
                            (fh - 132.0 * s, fh - 54.0 * s)
                        };
                        c.fill_path_gradient(
                            &path,
                            Pt::new(0.0, clear),
                            shade.alpha(0.0),
                            Pt::new(0.0, dark),
                            shade.alpha(0.92),
                        );
                    }
                    detail_col = Color::rgb(0xC9, 0xCA, 0xD0);
                }

                // The ring: the sign inside, the time left around it. On a
                // pill it is the close button while the pointer is there.
                let (rc, rr) = l.ring;
                let closes = hovered && !l.picture;
                let disc = if closes && over == HudHit::Close {
                    BUTTON_OVER
                } else {
                    theme::PANEL_SOLID
                };
                draw_ring(&mut c, rc, rr, disc, col, 0.0, *left, s);
                if closes {
                    icons::draw(&mut c, icons::Icon::Close, rc, rr * 0.9, theme::TEXT);
                } else {
                    draw_tone_icon(&mut c, *tone, rc, rr, col);
                }

                // Title and detail, centred as a block on `text_cy`.
                let max_w = l.text_right - l.text_x;
                let gap = 5.0 * s;
                let (title_cy, detail_cy) = if detail.is_empty() {
                    (l.text_cy, l.text_cy)
                } else {
                    let top = l.text_cy - (l.title_em + gap + l.detail_em) / 2.0;
                    (
                        top + l.title_em / 2.0,
                        top + l.title_em + gap + l.detail_em / 2.0,
                    )
                };
                for (text, em, cy, col) in [
                    (title, l.title_em, title_cy, theme::TEXT),
                    (detail, l.detail_em, detail_cy, detail_col),
                ] {
                    if !text.is_empty() {
                        let fit = ellipsize(text, em, max_w);
                        let base = face.baseline_for_center(cy, em);
                        face.draw(&mut c, &fit, l.text_x, base, em, col);
                    }
                }

                // Buttons on the picture, shown while the pointer is on it.
                if hovered && l.picture {
                    for (r, hit, icon, label) in [
                        (l.edit, HudHit::Edit, icons::Icon::Pen, "Edit"),
                        (l.folder, HudHit::Folder, icons::Icon::Folder, "Folder"),
                        (Some(l.close), HudHit::Close, icons::Icon::Close, ""),
                    ] {
                        let Some(r) = r else { continue };
                        let on = over == hit;
                        let (bg, fg) = match (hit, on) {
                            (HudHit::Edit, false) => (theme::TEXT, theme::PANEL_SOLID),
                            (HudHit::Edit, true) => (theme::ACCENT, Color::WHITE),
                            (_, false) => (BUTTON, Color::WHITE),
                            (_, true) => (BUTTON_OVER, Color::WHITE),
                        };
                        c.fill_rrect(r, r.h / 2.0, bg);
                        let cy = r.center().y;
                        if label.is_empty() {
                            icons::draw(&mut c, icon, r.center(), 15.0 * s, fg);
                        } else {
                            icons::draw(&mut c, icon, Pt::new(r.x + 21.0 * s, cy), 16.0 * s, fg);
                            let em = 12.5 * s;
                            let base = face.baseline_for_center(cy, em);
                            face.draw(&mut c, label, r.x + 34.0 * s, base, em, fg);
                        }
                    }
                }
            }
            Hud::Countdown { deadline, total } => {
                let left = deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs_f32();
                let (rc, rr) = pill_ring(fh, s);
                let part = left / total.as_secs_f32().max(0.001);
                draw_ring(
                    &mut c,
                    rc,
                    rr,
                    theme::PANEL_SOLID,
                    theme::ACCENT,
                    0.0,
                    part,
                    s,
                );
                // Clicking anywhere cancels.
                if hovered {
                    icons::draw(&mut c, icons::Icon::Close, rc, rr * 0.9, theme::TEXT);
                } else {
                    let n = format!("{}", left.ceil().max(1.0) as u32);
                    face.draw_centered(&mut c, &n, rc.x, rc.y, 15.0 * s, theme::TEXT);
                }
                draw_pill_text(&mut c, "Snip coming up", "Click to cancel", fh, s);
            }
            Hud::Scrolling { height, auto } => {
                let (rc, rr) = pill_ring(fh, s);
                draw_ring(
                    &mut c,
                    rc,
                    rr,
                    theme::PANEL_SOLID,
                    theme::ACCENT,
                    spin(),
                    0.25,
                    s,
                );
                icons::draw(&mut c, icons::Icon::Scroll, rc, rr, theme::ACCENT);
                let rows = height.load(Ordering::Relaxed);
                let title = if *auto { "Scrolling" } else { "Scroll now" };
                draw_pill_text(&mut c, title, &format!("{rows} px"), fh, s);
                let btn = RectF::new(fw - 76.0 * s, fh / 2.0 - 18.0 * s, 66.0 * s, 36.0 * s);
                let (bg, fg) = if hovered {
                    (theme::ACCENT, Color::WHITE)
                } else {
                    (theme::TEXT, theme::PANEL_SOLID)
                };
                c.fill_rrect(btn, btn.h / 2.0, bg);
                face.draw_centered(&mut c, "Done", btn.center().x, fh / 2.0, 12.5 * s, fg);
            }
            Hud::Recording {
                control,
                saving,
                pointer,
                drawing,
            } => {
                let cy = fh / 2.0;
                let (rc, rr) = pill_ring(fh, s);
                let panel = theme::PANEL_SOLID;
                if *saving {
                    draw_ring(&mut c, rc, rr, panel, theme::ACCENT, spin(), 0.25, s);
                    icons::draw(&mut c, icons::Icon::Video, rc, rr, theme::ACCENT);
                    draw_pill_text(&mut c, "Saving recording...", "", fh, s);
                    return;
                }
                let paused = control.is_paused();
                let elapsed = control.elapsed();
                // The ring fills once a minute. The dot blinks once a second
                // and is held dim while paused.
                let minute = (elapsed.as_secs_f32() % 60.0) / 60.0;
                let on = !paused && elapsed.as_millis() % 1000 < 600;
                let ring = if paused {
                    theme::TEXT_DIM
                } else {
                    theme::DANGER
                };
                draw_ring(&mut c, rc, rr, panel, ring, 0.0, minute, s);
                c.fill_circle(
                    rc,
                    6.5 * s,
                    if on {
                        theme::DANGER
                    } else {
                        theme::DANGER.alpha(0.35)
                    },
                );
                let label = crate::record::format_elapsed(elapsed);
                let em = 15.0 * s;
                let col = if paused { theme::TEXT_DIM } else { theme::TEXT };
                let base = face.baseline_for_center(cy, em);
                face.draw(&mut c, &label, PILL_TEXT_X * s, base, em, col);

                let (draw, pause, stop) = Self::recording_buttons(fw, fh, s);
                let over = |r: RectF| hovered && pointer.is_some_and(|p| r.contains(p));
                let bg = |r: RectF| if over(r) { BUTTON_OVER } else { BUTTON };
                if let Some(on) = *drawing {
                    let fill = if on { theme::ACCENT } else { bg(draw) };
                    c.fill_circle(draw.center(), draw.h / 2.0, fill);
                    let at = draw.center();
                    icons::draw(&mut c, icons::Icon::Pen, at, 17.0 * s, Color::WHITE);
                }
                c.fill_circle(pause.center(), pause.h / 2.0, bg(pause));
                let icon = if paused {
                    icons::Icon::Play
                } else {
                    icons::Icon::Pause
                };
                icons::draw(&mut c, icon, pause.center(), 17.0 * s, Color::WHITE);
                // Anywhere but on the other buttons stops.
                let stops = hovered && !over(pause) && !(drawing.is_some() && over(draw));
                let fill = if stops { theme::DANGER } else { BUTTON };
                c.fill_rrect(stop, stop.h / 2.0, fill);
                let at = Pt::new(stop.x + 22.0 * s, cy);
                icons::draw(&mut c, icons::Icon::Stop, at, 17.0 * s, Color::WHITE);
                let em = 12.5 * s;
                let base = face.baseline_for_center(cy, em);
                face.draw(&mut c, "Stop", stop.x + 35.0 * s, base, em, Color::WHITE);
            }
        }
    }
}

/// Trim `text` with an ellipsis so it fits `max_w`.
pub fn ellipsize(text: &str, em: f32, max_w: f32) -> String {
    let face = text::ui();
    if face.measure(text, em) <= max_w {
        return text.to_string();
    }
    let mut out: String = text.to_string();
    while !out.is_empty() && face.measure(&format!("{out}..."), em) > max_w {
        out.pop();
    }
    format!("{}...", out.trim_end())
}

/// The middle part of `img` with the given width / height ratio, as an
/// `0xAARRGGBB` buffer, so the picture fills its box without bars.
fn cover(img: &Image, aspect: f32) -> (Vec<u32>, u32, u32) {
    let (iw, ih) = (img.w.max(1), img.h.max(1));
    let (cw, ch) = if iw as f32 / ih as f32 > aspect {
        (((ih as f32 * aspect).round() as u32).clamp(1, iw), ih)
    } else {
        (iw, ((iw as f32 / aspect).round() as u32).clamp(1, ih))
    };
    let (x0, y0) = ((iw - cw) / 2, (ih - ch) / 2);
    let mut px = Vec::with_capacity((cw * ch) as usize);
    for y in y0..y0 + ch {
        let row = (y * iw + x0) as usize * 4;
        px.extend(crate::gfx::rgba_to_argb(
            &img.rgba[row..row + cw as usize * 4],
        ));
    }
    (px, cw, ch)
}

/// The ring at the left end of a pill `h` device pixels high: centre, radius.
fn pill_ring(h: f32, s: f32) -> (Pt, f32) {
    (Pt::new(h / 2.0, h / 2.0), h / 2.0 - 10.0 * s)
}

/// Where a ring that keeps turning starts now (in turns).
fn spin() -> f32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32() % 1.2 / 1.2
}

/// A round disc with a ring of which the part `part` (0 to 1), clockwise
/// from `start` (in turns from the top), is lit.
#[allow(clippy::too_many_arguments)]
fn draw_ring(
    c: &mut Canvas,
    at: Pt,
    r: f32,
    disc: Color,
    col: Color,
    start: f32,
    part: f32,
    s: f32,
) {
    let line = 2.5 * s;
    let mid = r - line / 2.0;
    c.fill_circle(at, r, disc);
    c.stroke_circle(at, mid, line, col.alpha(0.25));
    if let Some(arc) = arc_path(at, mid, start, part) {
        c.stroke_path(&arc, line, col);
    }
}

/// Title and detail (or only a title) next to a pill's ring.
fn draw_pill_text(c: &mut Canvas, title: &str, detail: &str, h: f32, s: f32) {
    let face = text::ui();
    let (te, de, gap) = (14.0 * s, 12.0 * s, 5.0 * s);
    let x = PILL_TEXT_X * s;
    if detail.is_empty() {
        let base = face.baseline_for_center(h / 2.0, te);
        face.draw(c, title, x, base, te, theme::TEXT);
        return;
    }
    let top = (h - te - gap - de) / 2.0;
    let base = face.baseline_for_center(top + te / 2.0, te);
    face.draw(c, title, x, base, te, theme::TEXT);
    let base = face.baseline_for_center(top + te + gap + de / 2.0, de);
    face.draw(c, detail, x, base, de, theme::TEXT_DIM);
}

/// The part `part` (0 to 1) of a circle, clockwise from `start` (in turns
/// from the top).
fn arc_path(at: Pt, r: f32, start: f32, part: f32) -> Option<tiny_skia::Path> {
    let part = part.clamp(0.0, 1.0);
    let steps = (part * 72.0).ceil() as usize;
    if steps == 0 {
        return None;
    }
    let mut pb = tiny_skia::PathBuilder::new();
    for i in 0..=steps {
        let a = (start + part * i as f32 / steps as f32) * std::f32::consts::TAU;
        let (x, y) = (at.x + r * a.sin(), at.y - r * a.cos());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.finish()
}

/// The sign inside a toast's round icon: a tick, an exclamation mark or
/// Krab's mark.
fn draw_tone_icon(c: &mut Canvas, tone: Tone, at: Pt, size: f32, col: Color) {
    match tone {
        Tone::Done => icons::draw(c, icons::Icon::Check, at, size, col),
        Tone::Problem => {
            let w = size * 0.13;
            c.line(
                Pt::new(at.x, at.y - size * 0.3),
                Pt::new(at.x, at.y + size * 0.06),
                w,
                col,
            );
            c.fill_circle(Pt::new(at.x, at.y + size * 0.3), w * 0.62, col);
        }
        Tone::Info => {
            let r = size * 0.55;
            let r = RectF::new(at.x - r, at.y - r, 2.0 * r, 2.0 * r);
            crate::brand::draw_sign(c, r, crate::brand::current(), col);
        }
    }
}

/// A made-up snip for the preview toast in the settings.
pub fn sample_image() -> Image {
    let (w, h) = (480u32, 300u32);
    let mut buf = vec![0u32; (w * h) as usize];
    let mut c = Canvas::new(&mut buf, w, h);
    let (fw, fh) = (w as f32, h as f32);
    if let Some(path) = crate::gfx::rrect_path(RectF::new(0.0, 0.0, fw, fh), 0.0) {
        c.fill_path_gradient(
            &path,
            Pt::new(0.0, 0.0),
            Color::rgb(0x2B, 0x3A, 0x67),
            Pt::new(fw, fh),
            Color::rgb(0x7B, 0x2F, 0x87),
        );
    }
    // A window with a title bar, a few lines of text and a chart.
    let win = RectF::new(60.0, 44.0, 360.0, 212.0);
    c.fill_rrect(win, 10.0, Color::rgb(0xF4, 0xF5, 0xF8));
    c.fill_rect(
        RectF::new(win.x, win.y + 30.0, win.w, 1.0),
        Color::rgb(0xDD, 0xDF, 0xE5),
    );
    for (i, col) in [
        theme::DANGER,
        Color::rgb(0xFF, 0xBD, 0x2E),
        Color::rgb(0x28, 0xC8, 0x40),
    ]
    .into_iter()
    .enumerate()
    {
        c.fill_circle(
            Pt::new(win.x + 18.0 + i as f32 * 16.0, win.y + 15.0),
            5.0,
            col,
        );
    }
    for (i, len) in [150.0, 110.0, 130.0].into_iter().enumerate() {
        c.fill_rrect(
            RectF::new(win.x + 20.0, win.y + 50.0 + i as f32 * 20.0, len, 9.0),
            4.5,
            Color::rgb(0xC9, 0xCC, 0xD6),
        );
    }
    for (i, bh) in [50.0, 80.0, 64.0, 110.0, 92.0].into_iter().enumerate() {
        let x = win.x + 200.0 + i as f32 * 28.0;
        let col = if i == 3 {
            theme::ACCENT
        } else {
            Color::rgb(0x6C, 0x7B, 0xF2)
        };
        c.fill_rrect(RectF::new(x, win.bottom() - 22.0 - bh, 18.0, bh), 4.0, col);
    }
    Image {
        w,
        h,
        rgba: crate::gfx::argb_to_rgba(&buf),
    }
}

/// Shrink a capture to a small preview so toasts stay cheap to keep around.
pub fn thumbnail(img: &Image, max_w: u32, max_h: u32) -> Image {
    let k = (max_w as f32 / img.w as f32)
        .min(max_h as f32 / img.h as f32)
        .min(1.0);
    let (w, h) = (
        ((img.w as f32 * k) as u32).max(1),
        ((img.h as f32 * k) as u32).max(1),
    );
    let mut buf = vec![0xFF0E_0F12u32; (w * h) as usize];
    let mut c = Canvas::new(&mut buf, w, h);
    // Composite on the toast's dark frame colour so transparent areas look right.
    let mut flat = Vec::with_capacity(img.rgba.len());
    for p in img.rgba.chunks_exact(4) {
        let a = p[3] as u32;
        let f = |c: u8, bg: u32| ((c as u32 * a + bg * (255 - a)) / 255) as u8;
        flat.extend_from_slice(&[f(p[0], 0x0E), f(p[1], 0x0F), f(p[2], 0x12), 255]);
    }
    c.blit_rgba_fit(
        &flat,
        img.w,
        img.h,
        RectF::new(0.0, 0.0, w as f32, h as f32),
    );
    Image {
        w,
        h,
        rgba: crate::gfx::argb_to_rgba(&buf),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_hud_renders_opaque() {
        let mut huds = Vec::new();
        for size in [ToastSize::Small, ToastSize::Medium, ToastSize::Large] {
            for thumb in [None, Some(thumbnail(&sample_image(), 320, 220))] {
                for title in ["Copied to clipboard", "Could not save", "Krab is running"] {
                    huds.push(Hud::toast(
                        title.into(),
                        "Saved to Screenshots".into(),
                        thumb.clone(),
                        None,
                        size,
                    ));
                }
            }
        }
        huds.extend([
            Hud::Countdown {
                deadline: Instant::now() + Duration::from_secs(3),
                total: Duration::from_secs(3),
            },
            Hud::Recording {
                control: Arc::new(Control::new()),
                saving: false,
                pointer: None,
                drawing: None,
            },
            Hud::Recording {
                control: Arc::new(Control::new()),
                saving: false,
                pointer: None,
                drawing: Some(true),
            },
            Hud::Recording {
                control: Arc::new(Control::new()),
                saving: true,
                pointer: None,
                drawing: Some(false),
            },
            Hud::Scrolling {
                height: Arc::new(AtomicU32::new(2400)),
                auto: true,
            },
        ]);
        for hud in &huds {
            for scale in [1.0f32, 1.5, 2.0] {
                let (lw, lh) = hud.size();
                let (w, h) = ((lw * scale) as u32, (lh * scale) as u32);
                let mut buf = vec![0u32; (w * h) as usize];
                hud.render(&mut buf, w, h, scale, false);
                assert!(buf.iter().all(|p| p >> 24 == 0xFF));
                assert!(buf.iter().any(|p| *p != theme::PANEL_SOLID.to_u32()));
            }
        }
    }

    #[test]
    fn recording_hud_tells_pause_from_stop() {
        for drawing in [None, Some(false)] {
            let hud = Hud::Recording {
                control: Arc::new(Control::new()),
                saving: false,
                pointer: None,
                drawing,
            };
            let (w, h) = hud.size();
            let (draw, pause, stop) = Hud::recording_buttons(w, h, 1.0);
            assert!(pause.right() < stop.x, "buttons overlap");
            if drawing.is_some() {
                assert!(draw.right() < pause.x, "buttons overlap");
                // The time keeps clear of the buttons, also after an hour.
                let time = PILL_TEXT_X + text::ui().measure("100:00", 15.0);
                assert!(draw.x > time, "no room for the time");
            }
            assert_eq!(hud.hit(pause.center(), w, h, 1.0), HudHit::Pause);
            assert_eq!(hud.hit(stop.center(), w, h, 1.0), HudHit::Stop);
            assert_eq!(hud.hit(Pt::new(10.0, 10.0), w, h, 1.0), HudHit::Stop);
            let expect = if drawing.is_some() {
                HudHit::Draw
            } else {
                HudHit::Stop
            };
            assert_eq!(hud.hit(draw.center(), w, h, 1.0), expect);
        }
    }

    #[test]
    fn toast_positions_stay_inside_the_work_area() {
        let area = crate::geom::RectI::new(0, 0, 1920, 1040);
        for pos in ToastPos::ALL {
            assert_eq!(ToastPos::parse(pos.key()), pos);
            let (x, y) = pos.place(area, 360, 84, 16);
            assert!(x >= 16 && x + 360 <= 1920 - 16, "{pos:?}");
            assert!(y >= 16 && y + 84 <= 1040 - 16, "{pos:?}");
            assert_eq!(y == 16, pos.top(), "{pos:?}");
        }
        assert_eq!(ToastPos::parse("Top Left"), ToastPos::TopLeft);
        assert_eq!(ToastPos::parse("nowhere"), ToastPos::BottomRight);
    }

    #[test]
    fn toast_tone_follows_the_title() {
        assert_eq!(Tone::guess("Copied to clipboard"), Tone::Done);
        assert_eq!(Tone::guess("Could not save"), Tone::Problem);
        assert_eq!(Tone::guess("Recording failed"), Tone::Problem);
        assert_eq!(
            Tone::guess("Krab could not open the overlay"),
            Tone::Problem
        );
        assert_eq!(Tone::guess("Krab is running"), Tone::Info);
    }

    #[test]
    fn toast_close_button_is_hit() {
        for size in [ToastSize::Small, ToastSize::Medium, ToastSize::Large] {
            let hud = Hud::toast("Copied".into(), "x".into(), None, None, size);
            let (w, h) = hud.size();
            assert_eq!(hud.hit(Pt::new(h / 2.0, h / 2.0), w, h, 1.0), HudHit::Close);
            assert_eq!(hud.hit(Pt::new(w - 6.0, h / 2.0), w, h, 1.0), HudHit::Other);
        }
    }

    #[test]
    fn picture_toast_buttons_are_hit() {
        for size in [ToastSize::Medium, ToastSize::Large] {
            for file in [None, Some(PathBuf::from("snip.png"))] {
                let saved = file.is_some();
                let img = Some(sample_image());
                let hud = Hud::toast("Copied".into(), "x".into(), img, file, size);
                let (w, h) = hud.size();
                let at = |x: f32| hud.hit(Pt::new(x, 28.0), w, h, 1.0);
                let if_saved = |hit| if saved { hit } else { HudHit::Other };
                assert_eq!(at(w - 28.0), HudHit::Close);
                assert_eq!(at(w - 90.0), if_saved(HudHit::Folder));
                assert_eq!(at(w - 180.0), if_saved(HudHit::Edit));
                assert_eq!(
                    hud.hit(Pt::new(w / 2.0, h - 20.0), w, h, 1.0),
                    HudHit::Other
                );
            }
        }
    }

    #[test]
    fn a_toast_at_the_top_has_its_text_at_the_top() {
        for size in [ToastSize::Medium, ToastSize::Large] {
            let toast = |top| {
                let (img, file) = (Some(sample_image()), Some(PathBuf::from("snip.png")));
                Hud::toast("Copied".into(), "x".into(), img, file, size).at_top(top)
            };
            let (w, h) = toast(true).size();
            assert_eq!((w, h), toast(false).size());
            let hit = |top, y| toast(top).hit(Pt::new(w - 28.0, y), w, h, 1.0);
            assert_eq!(hit(false, 28.0), HudHit::Close);
            assert_eq!(hit(true, h - 28.0), HudHit::Close);
            assert_eq!(hit(true, 28.0), HudHit::Other);
        }
    }

    /// `KRAB_PREVIEW=out cargo test --lib preview_top_toast -- --ignored`
    /// writes out-toast.png.
    #[test]
    #[ignore]
    fn preview_top_toast() {
        let base = std::env::var("KRAB_PREVIEW").unwrap_or_else(|_| "preview".into());
        let (img, file) = (Some(sample_image()), Some(PathBuf::from("snip.png")));
        let (title, detail) = ("Copied to clipboard", "Saved to Screenshots");
        let hud =
            Hud::toast(title.into(), detail.into(), img, file, ToastSize::Medium).at_top(true);
        let (w, h) = hud.size();
        let (w, h) = (w as u32, h as u32);
        let mut buf = vec![0u32; (w * h) as usize];
        hud.render(&mut buf, w, h, 1.0, true);
        let rgba = crate::gfx::argb_to_rgba(&buf);
        let path = format!("{base}-toast.png");
        image::save_buffer(path, &rgba, w, h, image::ColorType::Rgba8).unwrap();
    }

    #[test]
    fn cover_crops_to_the_aspect() {
        let img = Image {
            w: 400,
            h: 100,
            rgba: vec![200; 400 * 100 * 4],
        };
        let (px, w, h) = cover(&img, 2.0);
        assert_eq!((w, h), (200, 100));
        assert_eq!(px.len(), 200 * 100);
    }

    #[test]
    fn thumbnail_keeps_aspect_and_never_upscales() {
        let img = Image {
            w: 400,
            h: 100,
            rgba: vec![200; 400 * 100 * 4],
        };
        let t = thumbnail(&img, 160, 120);
        assert_eq!((t.w, t.h), (160, 40));
        let small = Image {
            w: 20,
            h: 10,
            rgba: vec![200; 20 * 10 * 4],
        };
        let t = thumbnail(&small, 160, 120);
        assert_eq!((t.w, t.h), (20, 10));
    }

    #[test]
    fn long_text_is_ellipsized() {
        let s = ellipsize("A very long file name that will never fit.png", 12.0, 80.0);
        assert!(s.ends_with("...") && text::ui().measure(&s, 12.0) <= 80.0);
        assert_eq!(ellipsize("ok", 12.0, 80.0), "ok");
    }
}
