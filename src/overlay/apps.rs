//! The list of open windows below the toolbar, to pick one by its name and
//! icon instead of finding it on the screen.

use super::layout::Bar;
use super::menu::{ITEM_H, PAD};
use super::*;
use crate::gfx::icons::{self, Icon};
use crate::gfx::{text, Canvas};
use crate::hud::ellipsize;
use std::sync::mpsc::{Receiver, TryRecvError};

/// The most rows shown at once; the wheel reaches the rest.
const ROWS: usize = 8;
const WIDTH: f32 = 320.0;

/// An open window as the list shows it.
pub(super) struct App {
    pub id: u64,
    pub title: String,
    /// Other windows cover all of it.
    pub hidden: bool,
    pub icon: Option<WindowImage>,
}

/// Where the list is and which windows its rows show.
pub(super) struct AppList {
    pub rect: RectF,
    /// Index into `Overlay::apps` and the row's place.
    pub rows: Vec<(usize, RectF)>,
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
    Loading(Receiver<(u64, WindowImage)>),
    Loaded,
}

impl Overlay {
    /// The windows worth listing, as indexes into `apps`.
    fn listed_apps(&self) -> Vec<usize> {
        // A window behind others can only be taken where it can be rendered
        // by itself; a recording shows the screen as it is.
        let hidden = self.ui.kind == Kind::Snip && crate::platform::RENDERS_WINDOWS;
        (0..self.apps.len())
            .filter(|i| hidden || !self.apps[*i].hidden)
            .collect()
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
        let shown = apps.len().min(ROWS).min(room.max(0.0) as usize);
        if shown == 0 {
            return None;
        }
        let w = (WIDTH * s).min(self.w as f32 - 16.0 * s);
        let x = (self.w as f32 - w) / 2.0;
        let rect = RectF::new(
            x.round(),
            y.round(),
            w,
            (2.0 * PAD + shown as f32 * ITEM_H) * s,
        );
        let last = apps.len() - shown;
        let first = (self.app_scroll.max(0.0).round() as usize).min(last);
        let scrolls = last > 0;
        let row_w = w - (2.0 * PAD + if scrolls { 7.0 } else { 0.0 }) * s;
        let rows = apps[first..first + shown]
            .iter()
            .enumerate()
            .map(|(n, i)| {
                let y = rect.y + (PAD + n as f32 * ITEM_H) * s;
                (*i, RectF::new(rect.x + PAD * s, y, row_w, ITEM_H * s))
            })
            .collect();
        let thumb = scrolls.then(|| {
            let track = rect.h - 20.0 * s;
            let h = track * shown as f32 / apps.len() as f32;
            let y = rect.y + 10.0 * s + (track - h) * first as f32 / last as f32;
            RectF::new(rect.right() - 8.0 * s, y, 3.0 * s, h)
        });
        Some(AppList { rect, rows, thumb })
    }

    /// Mark a row and light up its window.
    pub(super) fn hover_app(&mut self, app: Option<usize>) {
        self.app_hover = app;
        if let Some(i) = app {
            self.hover_window = self.app_window(i).map(|w| w.rect);
        }
    }

    fn app_window(&self, i: usize) -> Option<Win> {
        let id = self.apps.get(i)?.id;
        self.windows.iter().copied().find(|w| w.id == id)
    }

    pub(super) fn pick_app(&mut self, i: usize) {
        if let Some(win) = self.app_window(i) {
            self.app_hover = None;
            self.select_window(win);
        }
    }

    /// Turn the wheel over the list. False when the pointer is elsewhere.
    pub(super) fn scroll_apps(&mut self, dy: f32) -> bool {
        let m = self.mouse;
        let Some(list) = self.bars().apps.filter(|l| l.rect.contains(m)) else {
            return false;
        };
        let last = self.listed_apps().len() - list.rows.len();
        self.app_scroll = (self.app_scroll - dy).clamp(0.0, last as f32);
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
        let shown = list.rows.len();
        let first = self.app_scroll.round() as usize;
        self.app_scroll = first.clamp((to + 1).saturating_sub(shown), to) as f32;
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
        let ids: Vec<u64> = self.apps.iter().map(|a| a.id).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("krab-icons".into())
            .spawn(move || {
                for id in ids {
                    let Some(img) = icon(id) else { continue };
                    // Nobody is left to show them: the snip is over.
                    if tx.send((id, img)).is_err() {
                        return;
                    }
                }
            });
        if spawned.is_ok() {
            self.icons = Icons::Loading(rx);
        }
    }

    /// Take over the icons that arrived.
    pub(super) fn poll_icons(&mut self) {
        while let Icons::Loading(rx) = &self.icons {
            match rx.try_recv() {
                Ok((id, img)) => {
                    if let Some(app) = self.apps.iter_mut().find(|a| a.id == id) {
                        app.icon = Some(img);
                    }
                }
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
        for (i, r) in &list.rows {
            let app = &self.apps[*i];
            if self.app_hover == Some(*i) {
                c.fill_rrect(*r, 11.0 * s, theme::HOVER);
            }
            let cy = r.y + r.h / 2.0;
            let center = Pt::new(r.x + 16.0 * s, cy);
            match &app.icon {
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
                &ellipsize(&app.title, em, r.w - 42.0 * s),
                r.x + 34.0 * s,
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
