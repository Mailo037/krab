//! The list of open windows below the toolbar, to pick one by its name and
//! icon instead of finding it on the screen.

use super::layout::Bar;
use super::menu::{ITEM_H, PAD};
use super::*;
use crate::gfx::icons::{self, Icon};
use crate::gfx::{text, Canvas};
use crate::hud::ellipsize;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::OnceLock;

/// The most rows shown at once; the wheel reaches the rest.
const ROWS: usize = 8;
const GROUPED_ROWS: usize = 14;
const WIDTH: f32 = 320.0;

/// An open window as the list shows it.
#[derive(Clone)]
pub(super) struct App {
    pub id: u64,
    pub title: String,
    pub screen: usize,
    /// Intersection in desktop units, independent of display scaling.
    pub area: i64,
    /// Other windows cover all of it.
    pub hidden: bool,
    /// All copies of the list share one lookup, including missing icons.
    pub icon: Arc<OnceLock<Option<WindowImage>>>,
}

/// Where the list is and which windows its rows show.
pub(super) struct AppList {
    pub rect: RectF,
    /// Index into `Overlay::apps` and the row's place.
    pub rows: Vec<(usize, RectF)>,
    pub headers: Vec<(usize, RectF)>,
    /// Number of slots for headers and rows, and last valid scroll offset.
    slots: usize,
    last: usize,
    /// The scroll bar's thumb, when not everything fits.
    pub thumb: Option<RectF>,
}

impl AppList {
    pub fn hit(&self, p: Pt) -> Option<usize> {
        self.rows
            .iter()
            .find(|(_, r)| r.contains(p))
            .map(|(i, _)| *i)
    }
}

#[derive(Default)]
pub(super) enum Icons {
    #[default]
    NotLoaded,
    Loading(Receiver<()>),
    Loaded,
}

pub(super) struct Preview {
    pub win: Win,
    /// Remember a failed lookup until the pointer leaves this row.
    pub pixels: Option<Vec<u32>>,
}

pub(super) struct PreviewJob {
    id: u64,
    result: Receiver<Option<Arc<WindowImage>>>,
}

impl Overlay {
    /// Link only the screens whose overlay windows actually opened. Keep
    /// each overlay's local geometry for hit testing and taking the snip.
    pub(crate) fn link_apps<'a>(screens: impl Iterator<Item = &'a mut Self>) {
        let mut screens: Vec<_> = screens.collect();
        if screens.len() < 2 {
            return;
        }
        let mut apps = Vec::new();
        let mut owners = std::collections::HashMap::new();
        for (screen, overlay) in screens.iter_mut().enumerate() {
            overlay.grouped_apps = true;
            overlay.app_screen = screen;
            for mut app in std::mem::take(&mut overlay.apps) {
                app.screen = screen;
                // Prefer a visible part for recording, then the largest part.
                let rank = (!app.hidden, app.area);
                let best = owners.entry(app.id).or_insert((rank, screen));
                if rank > best.0 {
                    *best = (rank, screen);
                }
                apps.push(app);
            }
        }
        apps.retain(|app| owners[&app.id].1 == app.screen);
        for overlay in screens {
            overlay.apps.clone_from(&apps);
        }
    }

    /// The windows worth listing, as indexes into `apps`.
    fn listed_apps(&self) -> Vec<usize> {
        // A window behind others can only be taken where it can be rendered
        // by itself; a recording shows the screen as it is.
        let hidden = self.ui.kind == Kind::Snip && crate::platform::RENDERS_WINDOWS;
        (0..self.apps.len())
            .filter(|i| hidden || !self.apps[*i].hidden)
            .collect()
    }

    /// Fit as many apps as possible ending at `end`, reserving a heading
    /// for each screen, even when scrolled halfway through a group.
    fn first_app(&self, apps: &[usize], end: usize, mut slots: usize) -> usize {
        let mut first = end;
        let mut screen = None;
        for &i in apps[..end].iter().rev() {
            let next = Some(self.apps[i].screen);
            let cost = 1 + usize::from(self.grouped_apps && screen != next);
            if slots < cost {
                break;
            }
            slots -= cost;
            first -= 1;
            screen = next;
        }
        first
    }

    /// The list below the toolbar `bar`, in window mode.
    pub(super) fn app_list(&self, bar: &Bar) -> Option<AppList> {
        if self.ui.mode != Mode::Window || self.sel.is_some() {
            return None;
        }
        let apps = self.listed_apps();
        let s = self.scale;
        let y = bar.rect.bottom() + 8.0 * s;
        // Stay clear of the hint at the bottom of the screen.
        let room = (self.h as f32 - 80.0 * s - y - 2.0 * PAD * s) / (ITEM_H * s);
        let limit = if self.grouped_apps {
            GROUPED_ROWS
        } else {
            ROWS
        };
        let slots = limit.min(room.max(0.0) as usize);
        if apps.is_empty() || slots <= usize::from(self.grouped_apps) {
            return None;
        }
        let w = (WIDTH * s).min(self.w as f32 - 16.0 * s);
        let x = (self.w as f32 - w) / 2.0;
        let last = self.first_app(&apps, apps.len(), slots);
        let first = (self.app_scroll.max(0.0).round() as usize).min(last);
        let scrolls = last > 0;
        let row_w = w - (2.0 * PAD + if scrolls { 7.0 } else { 0.0 }) * s;
        let row = |n: usize| {
            let top = y.round() + (PAD + n as f32 * ITEM_H) * s;
            RectF::new(x.round() + PAD * s, top, row_w, ITEM_H * s)
        };
        let mut rows = Vec::new();
        let mut headers = Vec::new();
        let mut used = 0;
        let mut screen = None;
        for &i in &apps[first..] {
            let next = self.apps[i].screen;
            let header = self.grouped_apps && screen != Some(next);
            if used + usize::from(header) >= slots {
                break;
            }
            if header {
                headers.push((next, row(used)));
                used += 1;
                screen = Some(next);
            }
            rows.push((i, row(used)));
            used += 1;
        }
        let height = if scrolls { slots } else { used };
        let rect = RectF::new(
            x.round(),
            y.round(),
            w,
            (2.0 * PAD + height as f32 * ITEM_H) * s,
        );
        let thumb = scrolls.then(|| {
            let track = rect.h - 20.0 * s;
            let h = track * (apps.len() - last) as f32 / apps.len() as f32;
            let y = rect.y + 10.0 * s + (track - h) * first as f32 / last as f32;
            RectF::new(rect.right() - 8.0 * s, y, 3.0 * s, h)
        });
        Some(AppList {
            rect,
            rows,
            headers,
            slots,
            last,
            thumb,
        })
    }

    /// Mark a row and light up its window.
    pub(super) fn hover_app(&mut self, app: Option<usize>) {
        self.app_hover = app;
        if let Some(i) = app {
            self.hover_window = self.app_window(i).map(|w| w.rect);
        }
    }

    fn app_window(&self, i: usize) -> Option<Win> {
        let id = self.apps.get(i).filter(|a| a.screen == self.app_screen)?.id;
        self.windows.iter().copied().find(|w| w.id == id)
    }

    pub(super) fn pick_app(&mut self, i: usize) {
        self.app_hover = None;
        self.hover_window = None;
        if let Some(app) = self.apps.get(i) {
            if app.screen == self.app_screen {
                self.select_window_id(app.id);
            } else {
                self.remote_pick = Some((app.screen, app.id));
            }
        }
    }

    pub(crate) fn take_remote_pick(&mut self) -> Option<(usize, u64)> {
        self.remote_pick.take()
    }

    pub(crate) fn app_preview(&self) -> Option<(usize, u64)> {
        let app = self.apps.get(self.app_hover?)?;
        (self.sel.is_none() && self.ui.mode == Mode::Window).then_some((app.screen, app.id))
    }

    pub(crate) fn set_remote_preview(&mut self, id: Option<u64>) {
        if self.remote_preview != id {
            self.remote_preview = id;
            self.dirty = true;
        }
    }

    fn preview_target(&self) -> Option<Win> {
        if self.ui.kind != Kind::Snip
            || self.ui.mode != Mode::Window
            || self.sel.is_some()
            || self.menu.is_some()
        {
            return None;
        }
        let win = match self.remote_preview {
            Some(id) => self.windows.iter().copied().find(|win| win.id == id)?,
            None => self.app_window(self.app_hover?)?,
        };
        win.covered.then_some(win)
    }

    /// Use the frozen image immediately if possible. A slow window must
    /// never hold up pointer motion or start a new grab on every frame.
    pub(super) fn update_preview(&mut self) {
        let Some(win) = self.preview_target() else {
            self.preview = None;
            return;
        };
        if self.preview.as_ref().is_some_and(|p| p.win == win) {
            return;
        }
        self.preview = None;
        if self
            .preview_job
            .as_ref()
            .is_some_and(|job| job.id == win.id)
        {
            return;
        }
        let cache = self.opts.precaptured.as_ref();
        if let Some(img) = cache.and_then(|c| c.ready_image(win.id)) {
            self.preview = Some(Preview {
                win,
                pixels: self.window_pixels(win, &img),
            });
            return;
        }
        let grab = self.opts.grab_window;
        if self.preview_job.is_some() || (cache.is_none() && grab.is_none()) {
            return;
        }
        let cache = cache.cloned();
        let id = win.id;
        let (tx, result) = std::sync::mpsc::channel();
        if std::thread::Builder::new()
            .name("krab-window-preview".into())
            .spawn(move || {
                let _ = tx.send(window_image(id, cache.as_ref(), grab));
            })
            .is_ok()
        {
            self.preview_job = Some(PreviewJob { id, result });
        }
    }

    pub(super) fn poll_preview(&mut self) {
        let Some(job) = &self.preview_job else { return };
        let img = match job.result.try_recv() {
            Ok(img) => img,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let id = job.id;
        self.preview_job = None;
        // A fast sweep through the list may have landed on another app.
        if let Some(win) = self.preview_target().filter(|w| w.id == id) {
            self.preview = Some(Preview {
                win,
                pixels: img.and_then(|img| self.window_pixels(win, &img)),
            });
        }
        self.dirty = true;
    }

    /// Turn the wheel over the list. False when the pointer is elsewhere.
    pub(super) fn scroll_apps(&mut self, dy: f32) -> bool {
        let m = self.mouse;
        let Some(list) = self.bars().apps.filter(|l| l.rect.contains(m)) else {
            return false;
        };
        self.app_scroll = (self.app_scroll.min(list.last as f32) - dy).clamp(0.0, list.last as f32);
        let under = self.bars().apps.and_then(|l| l.hit(m));
        self.hover_window = None;
        self.hover_app(under);
        self.dirty = true;
        true
    }

    /// Up and down in the list.
    pub(super) fn step_app(&mut self, down: bool) {
        let Some(list) = self.bars().apps else {
            return;
        };
        let apps = self.listed_apps();
        let n = apps.len();
        let at = self
            .app_hover
            .and_then(|h| apps.iter().position(|i| *i == h));
        let to = match (at, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        // Bring it into view.
        let first = (self.app_scroll.round() as usize).min(list.last);
        self.app_scroll = first.clamp(self.first_app(&apps, to + 1, list.slots), to) as f32;
        self.hover_app(Some(apps[to]));
    }

    /// Fetch the icons in the background, once the list shows.
    pub(super) fn load_icons(&mut self) {
        if !matches!(self.icons, Icons::NotLoaded) {
            return;
        }
        self.icons = Icons::Loaded;
        let Some(icon) = self.opts.window_icon else {
            return;
        };
        let jobs: Vec<_> = self.apps.iter().map(|a| (a.id, a.icon.clone())).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("krab-icons".into())
            .spawn(move || {
                for (id, slot) in jobs {
                    slot.get_or_init(|| icon(id));
                    // Nobody is left to show them: the snip is over.
                    if tx.send(()).is_err() {
                        return;
                    }
                }
            });
        if spawned.is_ok() {
            self.icons = Icons::Loading(rx);
        }
    }

    /// Redraw as icons become available.
    pub(super) fn poll_icons(&mut self) {
        while let Icons::Loading(rx) = &self.icons {
            match rx.try_recv() {
                Ok(()) => {}
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.icons = Icons::Loaded,
            }
            self.dirty = true;
        }
    }

    pub(super) fn draw_app_list(&self, c: &mut Canvas, list: &AppList) {
        let s = self.scale;
        let em = theme::FONT * s;
        let face = text::ui();
        c.panel(list.rect, 16.0 * s, s);
        for (n, &(screen, r)) in list.headers.iter().enumerate() {
            let cy = r.center().y;
            let local = screen == self.app_screen;
            // One continuous guide, ending at the last visible app in the group.
            let bottom = match list.headers.get(n + 1) {
                Some((_, next)) => next.y,
                None => list.rows.last().unwrap().1.bottom(),
            };
            let x = r.x + 16.0 * s;
            c.fill_rect(
                RectF::new(
                    (x - s / 2.0).round(),
                    r.bottom() + 2.0 * s,
                    s.round().max(1.0),
                    bottom - r.bottom() - 4.0 * s,
                ),
                theme::SEPARATOR,
            );
            icons::draw(
                c,
                Icon::ModeFull,
                Pt::new(x, cy),
                17.0 * s,
                if local {
                    theme::ACCENT
                } else {
                    theme::TEXT_DIM
                },
            );
            face.draw(
                c,
                &format!("Screen {}", screen + 1),
                r.x + 34.0 * s,
                face.baseline_for_center(cy, em),
                em,
                theme::TEXT_DIM,
            );
        }
        let indent = if self.grouped_apps { 22.0 * s } else { 0.0 };
        for (i, r) in &list.rows {
            let app = &self.apps[*i];
            if self.app_hover == Some(*i) {
                c.fill_rrect(*r, 11.0 * s, theme::HOVER);
            }
            let cy = r.y + r.h / 2.0;
            let center = Pt::new(r.x + indent + 16.0 * s, cy);
            match app.icon.get().and_then(Option::as_ref) {
                Some(img) => {
                    let side = (18.0 * s).round();
                    let at = RectF::new(
                        (center.x - side / 2.0).round(),
                        (cy - side / 2.0).round(),
                        side,
                        side,
                    );
                    c.draw_image(&img.px, img.w, img.h, at, 0.0);
                }
                // Not while its own icon may still come.
                None if matches!(self.icons, Icons::Loading(_)) => {}
                None => icons::draw(c, Icon::ModeWindow, center, 16.0 * s, theme::ICON),
            }
            face.draw(
                c,
                &ellipsize(&app.title, em, r.w - indent - 42.0 * s),
                r.x + indent + 34.0 * s,
                face.baseline_for_center(cy, em),
                em,
                theme::TEXT,
            );
        }
        if let Some(thumb) = list.thumb {
            c.fill_rrect(thumb, thumb.w / 2.0, theme::PRESSED);
        }
    }
}
