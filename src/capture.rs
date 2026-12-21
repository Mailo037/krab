//! Screen capture front-end. The heavy lifting lives in `platform`.

use crate::geom::RectI;
use crate::platform;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// One monitor's frozen contents.
pub struct Shot {
    /// Monitor bounds in the platform's native desktop units (physical pixels
    /// on Windows/X11, points on macOS).
    pub native: RectI,
    /// Pixel dimensions of `px`.
    pub w: u32,
    pub h: u32,
    /// `0xFFRRGGBB` pixels, row-major.
    pub px: Vec<u32>,
    /// UI scale factor of the monitor (1.0 = 96 dpi).
    pub scale: f32,
    pub primary: bool,
    pub name: String,
}

impl Shot {
    /// Pixels per native desktop unit.
    pub fn px_per_unit(&self) -> f32 {
        if self.native.w > 0 {
            self.w as f32 / self.native.w as f32
        } else {
            1.0
        }
    }

    /// Convert a rect in native desktop units to pixels relative to this shot.
    pub fn native_to_local(&self, r: RectI) -> RectI {
        let k = self.px_per_unit();
        let f = |v: i32| (v as f32 * k).round() as i32;
        RectI::new(
            f(r.x - self.native.x),
            f(r.y - self.native.y),
            f(r.w),
            f(r.h),
        )
    }

    /// Convert a pixel rect relative to this shot back to native desktop units.
    pub fn local_to_native(&self, r: RectI) -> RectI {
        let k = self.px_per_unit();
        let f = |v: i32| (v as f32 / k).round() as i32;
        RectI::new(
            f(r.x) + self.native.x,
            f(r.y) + self.native.y,
            f(r.w),
            f(r.h),
        )
    }
}

/// A top-level window, in native desktop units.
#[derive(Clone, Debug)]
pub struct WinInfo {
    pub rect: RectI,
    pub title: String,
    /// The platform's handle for the window (HWND, CGWindowID, X11 id).
    pub id: u64,
}

/// One window rendered on its own, without whatever lies on top of it.
///
/// Covers the window's `WinInfo::rect`. Pixels are `0xAARRGGBB` with
/// premultiplied alpha; alpha 0 marks pixels the window did not draw (rounded
/// corners), where the screen as captured shows through.
pub struct WindowImage {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// Render window `id` on its own. `None` when the platform cannot do that
/// for this window (Linux, hung or minimized windows, protected content).
pub fn grab_window(id: u64) -> Option<WindowImage> {
    let img = platform::capture_window(id)?;
    let drawn = img.px.iter().any(|p| p & 0x00FF_FFFF != 0);
    (img.w > 0 && img.h > 0 && img.px.len() == (img.w * img.h) as usize && drawn).then_some(img)
}

/// Looks up the icon of a window's app (see [`window_icon`]).
pub type IconLoader = fn(u64) -> Option<WindowImage>;

/// The icon of the app window `id` belongs to. `None` when the platform does
/// not tell.
pub fn window_icon(id: u64) -> Option<WindowImage> {
    platform::window_icon(id)
        .filter(|i| i.w > 0 && i.h > 0 && i.px.len() == (i.w * i.h) as usize)
        .filter(|i| i.px.iter().any(|p| p >> 24 != 0))
}

pub struct Capture {
    pub shots: Vec<Shot>,
    /// Top-most first.
    pub windows: Vec<WinInfo>,
    /// Pointer position in native desktop units, when the platform exposes it.
    pub cursor: Option<(i32, i32)>,
    /// The window that had the focus, when asked for and found in `windows`.
    pub active: Option<u64>,
    /// Covered windows being rendered since the capture (see [`Capture::precapture`]).
    pub precaptured: Option<WindowCache>,
}

impl Capture {
    /// Start rendering the covered windows in the background. Called on the
    /// capturing thread right after the capture, before the overlay exists
    /// and takes the focus.
    pub fn precapture(mut self) -> Self {
        self.precaptured = WindowCache::start(&self, false);
        self
    }

    /// Like [`Capture::precapture`], but for every window that is open, also
    /// those hidden behind others, to keep them all (see `full`).
    pub fn precapture_all(mut self) -> Self {
        self.precaptured = WindowCache::start(&self, true);
        self
    }
}

/// Find a window by numeric ID or case-insensitive title match (exact first,
/// then top-most substring match).
pub fn find_window<'a>(windows: &'a [WinInfo], query: &str) -> Option<&'a WinInfo> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Ok(id) = q.parse::<u64>() {
        if let Some(w) = windows.iter().find(|w| w.id == id) {
            return Some(w);
        }
    }
    let lower = q.to_ascii_lowercase();
    windows
        .iter()
        .find(|w| w.title.to_ascii_lowercase() == lower)
        .or_else(|| {
            windows
                .iter()
                .find(|w| w.title.to_ascii_lowercase().contains(&lower))
        })
}

/// Find a monitor by 0-based index, `"primary"`, or case-insensitive name match.
pub fn find_screen<'a>(shots: &'a [Shot], query: &str) -> Option<(usize, &'a Shot)> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if q.eq_ignore_ascii_case("primary") {
        return shots
            .iter()
            .enumerate()
            .find(|(_, s)| s.primary)
            .or_else(|| shots.first().map(|s| (0, s)));
    }
    if let Ok(idx) = q.parse::<usize>() {
        return shots.get(idx).map(|s| (idx, s));
    }
    let lower = q.to_ascii_lowercase();
    shots
        .iter()
        .enumerate()
        .find(|(_, s)| s.name.to_ascii_lowercase() == lower)
        .or_else(|| {
            shots
                .iter()
                .enumerate()
                .find(|(_, s)| s.name.to_ascii_lowercase().contains(&lower))
        })
}

/// Grab every monitor plus the window list; with `active`, also note which
/// window has the focus.
pub fn capture_all(active: bool) -> Result<Capture, String> {
    // Windows are listed first: it is quick, and it must happen before our own
    // overlay exists (and takes the focus).
    let windows = platform::list_windows();
    let active = active
        .then(|| {
            platform::foreground_windows()
                .into_iter()
                .find(|id| windows.iter().any(|w| w.id == *id))
        })
        .flatten();
    let cursor = platform::cursor_pos();
    let shots = platform::capture_monitors()?;
    if shots.is_empty() {
        return Err("no monitors found".into());
    }
    Ok(Capture {
        shots,
        windows,
        cursor,
        active,
        precaptured: None,
    })
}

/// Renders one window on its own (see [`grab_window`]).
pub type WindowGrabber = fn(u64) -> Option<WindowImage>;

/// At most this many windows are rendered in advance...
const PRECAPTURE_MAX: usize = 12;
/// ...holding at most this many times the pixels of all monitors together.
const PRECAPTURE_BUDGET: i64 = 3;
/// The same two limits when all windows are kept.
const KEEP_MAX: usize = 40;
const KEEP_BUDGET: i64 = 8;
/// How long a pick waits for a window that is still being rendered before
/// rendering it again by itself.
const PRECAPTURE_WAIT: Duration = Duration::from_millis(1000);

/// Covered windows, rendered on their own in the background as soon as a
/// snip starts.
///
/// A window that other windows lie on is shown - and captured - rendered by
/// itself. Rendering it only once it is picked shows its content as it is by
/// then: a video, a chat or a progress bar has moved on and no longer matches
/// the frozen screen around it. The cache renders every window that could be
/// picked right away, the one under the pointer first, so a pick shows the
/// window as it was when the snip started. Clones share the images; the work
/// stops once the last clone is gone.
#[derive(Clone)]
pub struct WindowCache(Arc<CacheInner>);

struct CacheInner {
    state: Mutex<CacheState>,
    ready: Condvar,
}

#[derive(Default)]
struct CacheState {
    queue: VecDeque<u64>,
    busy: Option<u64>,
    /// `None` for windows the platform could not render.
    done: HashMap<u64, Option<Arc<WindowImage>>>,
}

impl std::fmt::Debug for WindowCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WindowCache")
    }
}

impl WindowCache {
    /// Start rendering the windows of `cap` that might be picked. `None`
    /// when there are none, or the platform cannot render windows by
    /// themselves.
    pub fn start(cap: &Capture, all: bool) -> Option<WindowCache> {
        if !platform::RENDERS_WINDOWS {
            return None;
        }
        let ids = precapture_order(cap, all);
        (!ids.is_empty()).then(|| Self::with_grabber(ids, grab_window))
    }

    /// Render `ids` in this order with `grab` on a worker thread.
    pub(crate) fn with_grabber(ids: Vec<u64>, grab: WindowGrabber) -> WindowCache {
        let cache = WindowCache(Arc::new(CacheInner {
            state: Mutex::new(CacheState {
                queue: ids.into(),
                ..CacheState::default()
            }),
            ready: Condvar::new(),
        }));
        let inner = cache.0.clone();
        let spawned = std::thread::Builder::new()
            .name("krab-windows".into())
            .spawn(move || precapture(&inner, grab));
        if spawned.is_err() {
            // Nothing will render them: picks fall back at once.
            if let Ok(mut st) = cache.0.state.lock() {
                st.queue.clear();
            }
        }
        cache
    }

    /// Windows that were rendered before.
    pub fn ready(images: HashMap<u64, Arc<WindowImage>>) -> WindowCache {
        WindowCache(Arc::new(CacheInner {
            state: Mutex::new(CacheState {
                done: images.into_iter().map(|(id, i)| (id, Some(i))).collect(),
                ..CacheState::default()
            }),
            ready: Condvar::new(),
        }))
    }

    /// Every window, once the last one is rendered (or a hung one has taken
    /// long enough).
    pub fn all(&self) -> HashMap<u64, Arc<WindowImage>> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let Ok(mut st) = self.0.state.lock() else {
            return HashMap::new();
        };
        while !st.queue.is_empty() || st.busy.is_some() {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            st = match self.0.ready.wait_timeout(st, left) {
                Ok((st, _)) => st,
                Err(_) => return HashMap::new(),
            };
        }
        st.done
            .iter()
            .filter_map(|(id, img)| Some((*id, img.clone()?)))
            .collect()
    }

    /// Already rendered pixels, without waiting for a queued window.
    pub(crate) fn ready_image(&self, id: u64) -> Option<Arc<WindowImage>> {
        self.0.state.lock().ok()?.done.get(&id)?.clone()
    }

    /// Window `id` as it was rendered in advance. Waits while it is still
    /// queued or being rendered (moving it to the front of the queue).
    /// `None` when it was not planned, could not be rendered, or takes too
    /// long - the caller then renders it now.
    pub fn get(&self, id: u64) -> Option<Arc<WindowImage>> {
        let deadline = Instant::now() + PRECAPTURE_WAIT;
        let mut st = self.0.state.lock().ok()?;
        loop {
            if let Some(img) = st.done.get(&id) {
                return img.clone();
            }
            match st.queue.iter().position(|q| *q == id) {
                Some(0) => {}
                Some(i) => {
                    st.queue.remove(i);
                    st.queue.push_front(id);
                }
                None if st.busy == Some(id) => {}
                None => return None,
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            st = self.0.ready.wait_timeout(st, left).ok()?.0;
        }
    }
}

fn precapture(inner: &Arc<CacheInner>, grab: WindowGrabber) {
    let mut rendered = 0;
    loop {
        let id = {
            let Ok(mut st) = inner.state.lock() else {
                return;
            };
            // Nobody is left to ask for the images: the snip is over.
            if Arc::strong_count(inner) == 1 {
                st.queue.clear();
                return;
            }
            let Some(id) = st.queue.pop_front() else {
                break;
            };
            st.busy = Some(id);
            id
        };
        let img = grab(id).map(Arc::new);
        let Ok(mut st) = inner.state.lock() else {
            return;
        };
        st.busy = None;
        st.done.insert(id, img);
        inner.ready.notify_all();
        rendered += 1;
        if rendered == 1 {
            crate::trace::mark("first covered window rendered");
        }
    }
    crate::trace::mark(&format!("{rendered} covered windows rendered"));
}

/// The windows worth rendering in advance: the active window of an
/// active-window snip or else the one under the pointer first, then top-most
/// first. Only covered windows count - an uncovered one is
/// taken from the screen as captured - and only those that show on a
/// monitor somewhere, so that they can be picked at all. With `all`, the
/// ones hidden completely follow after those.
fn precapture_order(cap: &Capture, all: bool) -> Vec<u64> {
    let k = cap
        .shots
        .iter()
        .map(Shot::px_per_unit)
        .fold(1.0f32, f32::max);
    // Window shadows reach 16 logical pixels past the frame (as in the overlay).
    let shadow = cap
        .shots
        .iter()
        .map(|s| (16.0 * s.scale / s.px_per_unit()).ceil() as i32)
        .max()
        .unwrap_or(16);
    let (max, times) = if all {
        (KEEP_MAX, KEEP_BUDGET)
    } else {
        (PRECAPTURE_MAX, PRECAPTURE_BUDGET)
    };
    let mut budget = times
        * cap
            .shots
            .iter()
            .map(|s| s.w as i64 * s.h as i64)
            .sum::<i64>();
    let first = match cap.active {
        Some(id) => cap.windows.iter().position(|w| w.id == id),
        None => cap
            .cursor
            .and_then(|(x, y)| cap.windows.iter().position(|w| w.rect.contains(x, y))),
    };

    let wins = &cap.windows;
    let mut order: Vec<usize> = (0..wins.len()).collect();
    if let Some(i) = first {
        order.retain(|j| *j != i);
        order.insert(0, i);
    }
    let hidden = |i: usize| !shows_somewhere(wins[i].rect, &cap.shots, &wins[..i]);
    if all {
        // Stable: otherwise the order stays.
        order.sort_by_cached_key(|i| hidden(*i));
    }
    let mut ids = Vec::new();
    for i in order {
        if ids.len() >= max {
            break;
        }
        let r = wins[i].rect;
        let above = &wins[..i];
        let covered = above
            .iter()
            .any(|a| !a.rect.inflate(shadow).intersect(&r).is_empty());
        if !covered || (hidden(i) && !(all && on_a_monitor(r, &cap.shots))) {
            continue;
        }
        let px = (r.area() as f32 * k * k) as i64;
        if px > budget {
            continue;
        }
        budget -= px;
        ids.push(wins[i].id);
    }
    ids
}

fn on_a_monitor(r: RectI, shots: &[Shot]) -> bool {
    shots.iter().any(|s| !r.intersect(&s.native).is_empty())
}

/// Whether part of `r` lies on a monitor and is not hidden by `above`.
pub(crate) fn shows_somewhere(r: RectI, shots: &[Shot], above: &[WinInfo]) -> bool {
    let mut parts: Vec<RectI> = shots
        .iter()
        .map(|s| r.intersect(&s.native))
        .filter(|p| !p.is_empty())
        .collect();
    for a in above {
        parts = parts.iter().flat_map(|p| p.subtract(&a.rect)).collect();
        if parts.is_empty() || parts.len() > 64 {
            break;
        }
    }
    !parts.is_empty()
}

/// Repeatedly grabs one screen region (used for recordings).
pub struct RegionGrabber {
    inner: platform::Grabber,
    pub w: u32,
    pub h: u32,
}

impl RegionGrabber {
    /// `monitor` is the index of the shot the region was selected on and
    /// `local` the region in that shot's pixels.
    /// With `cursor`, the mouse pointer is drawn into every frame where the
    /// platform supports it.
    pub fn new(
        monitor: usize,
        monitor_native: RectI,
        local: RectI,
        cursor: bool,
    ) -> Result<Self, String> {
        let inner = platform::Grabber::new(monitor, monitor_native, local, cursor)?;
        Ok(Self {
            inner,
            w: local.w as u32,
            h: local.h as u32,
        })
    }

    /// Fills `out` with `w * h` pixels.
    pub fn grab(&mut self, out: &mut Vec<u32>) -> Result<(), String> {
        self.inner.grab(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(native: RectI, w: u32, h: u32) -> Shot {
        Shot {
            native,
            w,
            h,
            px: Vec::new(),
            scale: 1.0,
            primary: true,
            name: String::new(),
        }
    }

    #[test]
    fn native_local_roundtrip_on_scaled_monitor() {
        // A 2x display placed to the right of a 1440-point-wide one.
        let s = shot(RectI::new(1440, 0, 1280, 800), 2560, 1600);
        let win = RectI::new(1500, 100, 400, 300);
        let local = s.native_to_local(win);
        assert_eq!(local, RectI::new(120, 200, 800, 600));
        assert_eq!(s.local_to_native(local), win);
    }

    fn win(id: u64, x: i32, y: i32, w: i32, h: i32) -> WinInfo {
        WinInfo {
            rect: RectI::new(x, y, w, h),
            title: String::new(),
            id,
        }
    }

    fn desktop(windows: Vec<WinInfo>, cursor: Option<(i32, i32)>) -> Capture {
        Capture {
            shots: vec![shot(RectI::new(0, 0, 1000, 800), 1000, 800)],
            windows,
            cursor,
            active: None,
            precaptured: None,
        }
    }

    #[test]
    fn covered_windows_are_rendered_in_advance_the_one_under_the_pointer_first() {
        let cap = desktop(
            vec![
                win(1, 100, 100, 300, 200),  // on top: taken from the screen
                win(2, 350, 250, 300, 200),  // partly under 1
                win(3, 120, 120, 100, 100),  // entirely under 1: cannot be picked
                win(4, 600, 600, 100, 100),  // nothing on it
                win(5, 710, 690, 400, 400),  // under 4's shadow, partly off screen
                win(6, 1005, 690, 300, 100), // under 5, but off every monitor
                win(7, 0, 0, 1000, 800),     // a maximized window behind it all
            ],
            Some((5, 5)),
        );
        assert_eq!(precapture_order(&cap, false), vec![7, 2, 5]);
        // Keeping everything also takes the hidden ones, after the others.
        assert_eq!(precapture_order(&cap, true), vec![7, 2, 5, 3]);

        // Snipping the active window: that one comes first instead.
        let cap = Capture {
            active: Some(5),
            ..cap
        };
        assert_eq!(precapture_order(&cap, false), vec![5, 2, 7]);
    }

    #[test]
    fn windows_beyond_the_memory_budget_are_left_to_render_on_pick() {
        // Big windows, each peeking out a little to the right of the one
        // above it, so all of them could be picked.
        let windows = (0..6)
            .map(|i| win(i + 1, 20 * i as i32, 0, 900, 800))
            .collect();
        // Three of them hold three monitors' worth of pixels.
        assert_eq!(
            precapture_order(&desktop(windows, None), false),
            vec![2, 3, 4]
        );
    }

    static RENDERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// A window whose content moves on every time it is rendered.
    fn ticking_window(id: u64) -> Option<WindowImage> {
        let n = RENDERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (id != 9).then(|| WindowImage {
            w: 2,
            h: 1,
            px: vec![0xFF00_0000 | n; 2],
        })
    }

    #[test]
    fn a_pick_gets_the_window_as_it_was_rendered_at_the_start() {
        let cache = WindowCache::with_grabber(vec![1, 2, 9], ticking_window);
        let first = cache.get(2).expect("rendered");
        let again = cache.get(2).expect("still there");
        assert!(Arc::ptr_eq(&first, &again), "not rendered a second time");
        assert!(cache.get(1).is_some());
        // Planned but not renderable, and never planned: render on pick.
        assert!(cache.get(9).is_none());
        assert!(cache.get(42).is_none());
    }

    #[test]
    fn unscaled_monitor_is_a_plain_translation() {
        let s = shot(RectI::new(-1920, 0, 1920, 1080), 1920, 1080);
        assert_eq!(
            s.native_to_local(RectI::new(-1900, 10, 100, 50)),
            RectI::new(20, 10, 100, 50)
        );
    }

    #[test]
    fn find_window_matches_id_exact_and_substring() {
        let wins = vec![
            WinInfo {
                rect: RectI::new(0, 0, 800, 600),
                title: "Firefox — GitHub".into(),
                id: 101,
            },
            WinInfo {
                rect: RectI::new(10, 10, 900, 700),
                title: "Firefox".into(),
                id: 202,
            },
            WinInfo {
                rect: RectI::new(20, 20, 1000, 800),
                title: "Visual Studio Code".into(),
                id: 303,
            },
        ];
        assert_eq!(find_window(&wins, "303").map(|w| w.id), Some(303));
        // Exact title match beats an earlier substring match.
        assert_eq!(find_window(&wins, "firefox").map(|w| w.id), Some(202));
        // Substring match picks the top-most window.
        assert_eq!(find_window(&wins, "github").map(|w| w.id), Some(101));
        assert!(find_window(&wins, "nonexistent").is_none());
    }

    #[test]
    fn find_screen_matches_index_primary_and_name() {
        let mut s0 = shot(RectI::new(0, 0, 1920, 1080), 1920, 1080);
        s0.name = r"\\.\DISPLAY1".into();
        s0.primary = false;
        let mut s1 = shot(RectI::new(1920, 0, 2560, 1440), 2560, 1440);
        s1.name = r"\\.\DISPLAY2".into();
        s1.primary = true;
        let shots = [s0, s1];

        assert_eq!(find_screen(&shots, "0").map(|(i, _)| i), Some(0));
        assert_eq!(find_screen(&shots, "1").map(|(i, _)| i), Some(1));
        assert_eq!(find_screen(&shots, "primary").map(|(i, _)| i), Some(1));
        assert_eq!(find_screen(&shots, "display1").map(|(i, _)| i), Some(0));
        assert!(find_screen(&shots, "9").is_none());
    }
}
