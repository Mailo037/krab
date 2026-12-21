//! Full captures (beta): everything that was on screen when a snip was taken.
//!
//! Next to the finished picture, Krab can keep all monitors and all windows
//! as they were, plus what was selected and drawn. Opened again, the overlay
//! then looks exactly as it did: another area, another window or other markup
//! can be picked long after the moment is gone.
//!
//! Every capture is a folder of PNGs with a `capture.json`. It belongs to the
//! picture that was made from it and disappears together with it.

use crate::capture::{Capture, Shot, WinInfo, WindowCache, WindowImage};
use crate::geom::RectI;
use crate::overlay::Edit;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const INDEX: &str = "capture.json";
/// Folders still being written start with this.
const PARTIAL: &str = "partial-";

#[derive(Serialize, Deserialize)]
struct Monitor {
    native: RectI,
    w: u32,
    h: u32,
    scale: f32,
    primary: bool,
    name: String,
}

#[derive(Serialize, Deserialize)]
struct Window {
    rect: RectI,
    title: String,
    id: u64,
    /// Rendered on its own, because something lay on top of it.
    image: bool,
}

#[derive(Serialize, Deserialize)]
struct Index {
    /// The picture made from this capture.
    picture: PathBuf,
    monitors: Vec<Monitor>,
    /// Top-most first.
    windows: Vec<Window>,
    edit: Edit,
}

/// The pixels of a capture that is about to be kept.
pub enum Pixels {
    Fresh {
        shots: Vec<Shot>,
        windows: Vec<WinInfo>,
        cache: Option<WindowCache>,
        icons: WindowCache,
    },
    /// The same as in this folder: an old capture was edited again.
    Same(PathBuf),
}

/// What to keep once the snip is finished.
pub struct Pending {
    pub pixels: Pixels,
    pub edit: Edit,
}

/// A screen or window of a capture, offered for editing on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Monitor(usize),
    Window(u64),
}

/// One entry of the list of screens and windows.
#[derive(Clone, Debug, PartialEq)]
pub struct PartInfo {
    pub part: Part,
    pub label: String,
    /// The picture to show, and the part of it when it is a whole screen's.
    pub image: PathBuf,
    pub crop: Option<RectI>,
}

pub fn root() -> PathBuf {
    crate::history::dir().join("full")
}

fn monitor_file(i: usize) -> String {
    format!("monitor-{i}.png")
}

fn window_file(id: u64) -> String {
    format!("window-{id}.png")
}

pub(crate) fn icon_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("icon-{id}.png"))
}

/// Only one thread at a time writes or cleans up.
static LOCK: Mutex<()> = Mutex::new(());

fn read(dir: &Path) -> Option<Index> {
    serde_json::from_slice(&std::fs::read(dir.join(INDEX)).ok()?).ok()
}

fn name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// All capture folders, oldest first.
fn folders(root: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(INDEX).is_file())
        .filter(|p| !name(p).starts_with(PARTIAL))
        .collect();
    all.sort();
    all
}

/// Which pictures have a full capture, and where it is.
pub fn index(root: &Path) -> HashMap<PathBuf, PathBuf> {
    folders(root)
        .into_iter()
        .filter_map(|dir| Some((read(&dir)?.picture, dir)))
        .collect()
}

/// Rename a picture and point its full capture at the new name.
///
/// Both under the lock: a cleanup in between would see a capture whose
/// picture is gone, and delete it.
pub fn rename_picture(root: &Path, old: &Path, new: &Path) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if new.exists() {
        return Err("A capture with that name already exists".into());
    }
    std::fs::rename(old, new).map_err(|e| format!("{}: {e}", old.display()))?;
    for dir in folders(root) {
        let Some(mut index) = read(&dir) else { continue };
        if index.picture != old {
            continue;
        }
        index.picture = new.to_path_buf();
        if let Ok(bytes) = serde_json::to_vec(&index) {
            let _ = std::fs::write(dir.join(INDEX), bytes);
        }
    }
    Ok(())
}

fn size_of(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Bytes used by all full captures.
pub fn size(root: &Path) -> u64 {
    folders(root).iter().map(|d| size_of(d)).sum()
}

fn write_png(path: &Path, w: u32, h: u32, bytes: &[u8], alpha: bool) -> Result<(), String> {
    use image::ImageEncoder;
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let color = if alpha {
        image::ExtendedColorType::Rgba8
    } else {
        image::ExtendedColorType::Rgb8
    };
    image::codecs::png::PngEncoder::new_with_quality(
        std::io::BufWriter::new(file),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(bytes, w, h, color)
    .map_err(|e| e.to_string())
}

/// Keep a capture for `picture`, then drop the oldest ones until all of them
/// fit into `limit` bytes.
pub fn save(root: &Path, picture: &Path, p: Pending, limit: u64) -> Result<PathBuf, String> {
    // Waits for the last windows to be rendered, so before taking the lock.
    let (rendered, icons) = match &p.pixels {
        Pixels::Fresh { cache, icons, .. } => (
            cache.as_ref().map(WindowCache::all).unwrap_or_default(),
            icons.all(),
        ),
        Pixels::Same(_) => (HashMap::new(), HashMap::new()),
    };
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The name is the time, so two in one millisecond must not share it.
    let (stamp, dir) = loop {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
        let dir = root.join(&stamp);
        if !dir.exists() {
            break (stamp, dir);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    let tmp = root.join(format!("{PARTIAL}{stamp}"));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let done = fill(&tmp, picture, p, rendered, icons)
        .and_then(|()| std::fs::rename(&tmp, &dir).map_err(|e| e.to_string()));
    if let Err(e) = done {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    // The picture was replaced: what it looked like before is out of date.
    for old in folders(root).into_iter().filter(|d| *d != dir) {
        if read(&old).is_some_and(|i| i.picture == picture) {
            let _ = std::fs::remove_dir_all(old);
        }
    }
    tidy(root, limit);
    Ok(dir)
}

fn fill(
    dir: &Path,
    picture: &Path,
    p: Pending,
    rendered: HashMap<u64, Arc<WindowImage>>,
    icons: HashMap<u64, Arc<WindowImage>>,
) -> Result<(), String> {
    let index = match p.pixels {
        Pixels::Same(from) => copy_from(dir, picture, &from, p.edit)?,
        Pixels::Fresh { shots, windows, .. } => {
            let mut monitors = Vec::with_capacity(shots.len());
            for (i, s) in shots.into_iter().enumerate() {
                let mut rgb = Vec::with_capacity(s.px.len() * 3);
                for p in &s.px {
                    rgb.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
                }
                write_png(&dir.join(monitor_file(i)), s.w, s.h, &rgb, false)?;
                monitors.push(Monitor {
                    native: s.native,
                    w: s.w,
                    h: s.h,
                    scale: s.scale,
                    primary: s.primary,
                    name: s.name,
                });
            }
            let mut list = Vec::with_capacity(windows.len());
            for w in windows {
                // Optional sidecars keep old captures readable. Re-edits copy
                // them along with the window images, even after the app exits.
                if let Some(icon) = icons.get(&w.id) {
                    let rgba = crate::gfx::premul_argb_to_rgba(&icon.px);
                    let _ = write_png(&icon_path(dir, w.id), icon.w, icon.h, &rgba, true);
                }
                let image = rendered.get(&w.id).is_some_and(|img| {
                    // Premultiplied, exactly as rendered.
                    let mut rgba = Vec::with_capacity(img.px.len() * 4);
                    for p in &img.px {
                        let [a, r, g, b] = p.to_be_bytes();
                        rgba.extend_from_slice(&[r, g, b, a]);
                    }
                    write_png(&dir.join(window_file(w.id)), img.w, img.h, &rgba, true).is_ok()
                });
                list.push(Window {
                    rect: w.rect,
                    title: w.title,
                    id: w.id,
                    image,
                });
            }
            Index {
                picture: picture.to_path_buf(),
                monitors,
                windows: list,
                edit: p.edit,
            }
        }
    };
    let json = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(INDEX), json).map_err(|e| e.to_string())
}

fn copy_from(dir: &Path, picture: &Path, from: &Path, edit: Edit) -> Result<Index, String> {
    let old = read(from).ok_or("the full capture is gone")?;
    let files = std::fs::read_dir(from).map_err(|e| e.to_string())?;
    for e in files.flatten().filter(|e| e.file_name() != INDEX) {
        let to = dir.join(e.file_name());
        // The same pixels need not take up space twice.
        if std::fs::hard_link(e.path(), &to).is_err() {
            std::fs::copy(e.path(), &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(Index {
        picture: picture.to_path_buf(),
        edit,
        ..old
    })
}

/// Drop captures whose picture was deleted, leftovers of interrupted writes,
/// and the oldest ones beyond `limit` bytes (the newest always stays).
fn tidy(root: &Path, limit: u64) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if name(&e.path()).starts_with(PARTIAL) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let mut kept = Vec::new();
    for dir in folders(root) {
        let gone = read(&dir).is_none_or(|i| {
            // A whole folder that is missing may be on a drive that is not
            // plugged in right now.
            !i.picture.exists() && i.picture.parent().is_some_and(Path::exists)
        });
        if gone {
            let _ = std::fs::remove_dir_all(&dir);
        } else {
            kept.push((size_of(&dir), dir));
        }
    }
    let mut total: u64 = kept.iter().map(|(n, _)| n).sum();
    let newest = kept.len().saturating_sub(1);
    for (n, dir) in kept.into_iter().take(newest) {
        if total <= limit {
            break;
        }
        let _ = std::fs::remove_dir_all(&dir);
        total -= n;
    }
}

/// Clean up after pictures were deleted.
pub fn clean(root: &Path, limit: u64) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    tidy(root, limit);
}

/// Delete the full capture of one picture.
pub fn remove(root: &Path, picture: &Path) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(dir) = index(root).get(picture) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Delete every full capture; the pictures stay.
pub fn clear(root: &Path) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_dir_all(root);
}

/// Read a capture back, ready for the overlay.
pub fn load(dir: &Path) -> Result<(Capture, Edit), String> {
    let index = read(dir).ok_or("the full capture could not be read")?;
    let open = |file: String| {
        image::open(dir.join(file))
            .map(|i| i.into_rgba8())
            .map_err(|e| e.to_string())
    };
    let mut shots = Vec::with_capacity(index.monitors.len());
    for (i, m) in index.monitors.into_iter().enumerate() {
        let img = open(monitor_file(i))?;
        if (img.width(), img.height()) != (m.w, m.h) {
            return Err("the full capture is damaged".into());
        }
        shots.push(Shot {
            native: m.native,
            w: m.w,
            h: m.h,
            px: crate::gfx::rgba_to_argb(&img),
            scale: m.scale,
            primary: m.primary,
            name: m.name,
        });
    }
    if shots.is_empty() {
        return Err("the full capture is empty".into());
    }
    let mut images = HashMap::new();
    for w in index.windows.iter().filter(|w| w.image) {
        let Ok(img) = open(window_file(w.id)) else {
            continue;
        };
        let px = img
            .chunks_exact(4)
            .map(|c| u32::from_be_bytes([c[3], c[0], c[1], c[2]]))
            .collect();
        let img = WindowImage {
            w: img.width(),
            h: img.height(),
            px,
        };
        images.insert(w.id, Arc::new(img));
    }
    let windows = index
        .windows
        .into_iter()
        .map(|w| WinInfo {
            rect: w.rect,
            title: w.title,
            id: w.id,
        })
        .collect();
    let cap = Capture {
        shots,
        windows,
        cursor: None,
        active: None,
        precaptured: Some(WindowCache::ready(images)),
    };
    Ok((cap, index.edit))
}

/// The screens and windows in a capture, to choose one for editing.
pub fn parts(dir: &Path) -> Vec<PartInfo> {
    let Some(index) = read(dir) else {
        return Vec::new();
    };
    let one = index.monitors.len() == 1;
    let mut out: Vec<PartInfo> = (0..index.monitors.len())
        .map(|i| PartInfo {
            part: Part::Monitor(i),
            label: if one {
                "Screen".into()
            } else {
                format!("Screen {}", i + 1)
            },
            image: dir.join(monitor_file(i)),
            crop: None,
        })
        .collect();
    for w in &index.windows {
        // The monitor that shows most of it.
        let best = index
            .monitors
            .iter()
            .enumerate()
            .max_by_key(|(_, m)| m.native.intersect(&w.rect).area());
        let Some((i, m)) = best else {
            continue;
        };
        let seen = m.native.intersect(&w.rect);
        if seen.w < 9 || seen.h < 9 {
            continue;
        }
        let k = m.w as f32 / m.native.w.max(1) as f32;
        let f = |v: i32| (v as f32 * k).round() as i32;
        let crop = RectI::new(
            f(seen.x - m.native.x),
            f(seen.y - m.native.y),
            f(seen.w),
            f(seen.h),
        );
        let (image, crop) = if w.image {
            (dir.join(window_file(w.id)), None)
        } else {
            (dir.join(monitor_file(i)), Some(crop))
        };
        let label = w.title.trim();
        out.push(PartInfo {
            part: Part::Window(w.id),
            label: if label.is_empty() { "Window" } else { label }.into(),
            image,
            crop,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::RectF;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("krab-full-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn edit(x: f32) -> Edit {
        Edit {
            monitor: 0,
            rect: RectF::new(x, 1.0, 3.0, 2.0),
            window: Some(7),
            lasso: None,
            framed: false,
            markup: Vec::new(),
        }
    }

    fn shot() -> Shot {
        Shot {
            native: RectI::new(0, 0, 40, 20),
            w: 40,
            h: 20,
            px: (0..800).map(|i| 0xFF00_0000 | (i * 77)).collect(),
            scale: 1.25,
            primary: true,
            name: "one".into(),
        }
    }

    fn pending(x: f32) -> Pending {
        let win = |id, title: &str, rect| WinInfo {
            rect,
            title: title.into(),
            id,
        };
        let img = WindowImage {
            w: 2,
            h: 1,
            px: vec![0x8040_2010, 0xFF01_0203],
        };
        Pending {
            pixels: Pixels::Fresh {
                shots: vec![shot()],
                windows: vec![
                    win(6, "Top", RectI::new(0, 0, 10, 10)),
                    win(7, "Below", RectI::new(5, 5, 20, 10)),
                ],
                cache: Some(WindowCache::ready(HashMap::from([(7, Arc::new(img))]))),
                icons: WindowCache::ready(HashMap::from([(
                    7,
                    Arc::new(WindowImage {
                        w: 2,
                        h: 1,
                        px: vec![0x8040_2010, 0xFF11_2233],
                    }),
                )])),
            },
            edit: edit(x),
        }
    }

    #[test]
    fn a_capture_comes_back_exactly_as_it_was() {
        let dir = temp("roundtrip");
        let picture = dir.join("a.png");
        std::fs::write(&picture, "x").unwrap();
        let root = dir.join("full");
        let saved = save(&root, &picture, pending(4.0), u64::MAX).unwrap();
        assert_eq!(index(&root)[&picture], saved);

        let (cap, e) = load(&saved).unwrap();
        assert_eq!(cap.shots[0].px, shot().px);
        assert_eq!(cap.shots[0].scale, 1.25);
        assert_eq!(cap.windows[1].title, "Below");
        let win = cap.precaptured.unwrap().get(7).unwrap();
        assert_eq!(win.px, vec![0x8040_2010, 0xFF01_0203]);
        assert_eq!(e, edit(4.0));

        let parts = parts(&saved);
        let labels: Vec<&str> = parts.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["Screen", "Top", "Below"]);
        assert_eq!(parts[1].crop, Some(RectI::new(0, 0, 10, 10)));
        assert_eq!(parts[2].crop, None, "rendered on its own");
        let saved_icon = |dir: &Path| {
            let icons = crate::gallery::part_icons(dir, vec![(7, "Below".into())]);
            assert_eq!(icons[&7].px, [0x8040_2010, 0xFF11_2233]);
        };
        saved_icon(&saved);
        assert!(!icon_path(&saved, 6).exists());

        // Edited again: a second picture with the same pixels.
        let second = dir.join("b.png");
        std::fs::write(&second, "x").unwrap();
        let again = Pending {
            pixels: Pixels::Same(saved.clone()),
            edit: edit(9.0),
        };
        let other = save(&root, &second, again, u64::MAX).unwrap();
        remove(&root, &picture);
        assert!(!saved.exists());
        saved_icon(&other);
        let (cap, e) = load(&other).unwrap();
        assert_eq!(cap.shots[0].px, shot().px);
        assert_eq!(e.rect.x, 9.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn captures_go_with_their_picture_and_the_oldest_go_first() {
        let dir = temp("tidy");
        let root = dir.join("full");
        let mut made = Vec::new();
        for n in ["a", "b", "c"] {
            let picture = dir.join(n);
            std::fs::write(&picture, "x").unwrap();
            made.push(save(&root, &picture, pending(0.0), u64::MAX).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        std::fs::remove_file(dir.join("b")).unwrap();
        clean(&root, u64::MAX);
        assert_eq!(folders(&root), [made[0].clone(), made[2].clone()]);
        // Even the newest is too big for the limit, but it stays.
        clean(&root, 1);
        assert_eq!(folders(&root), [made[2].clone()]);
        assert!(size(&root) > 0);
        clear(&root);
        assert_eq!(size(&root), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cleanup_during_a_rename_keeps_the_capture() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = temp("rename");
        let root = dir.join("full");
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        std::fs::write(&a, "x").unwrap();
        let saved = save(&root, &a, pending(0.0), u64::MAX).unwrap();
        let done = AtomicBool::new(false);
        let kept = std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    clean(&root, u64::MAX);
                }
            });
            let kept = (0..200).all(|i| {
                let (old, new) = if i % 2 == 0 { (&a, &b) } else { (&b, &a) };
                rename_picture(&root, old, new).is_ok() && saved.exists()
            });
            done.store(true, Ordering::Relaxed);
            kept
        });
        assert!(kept);
        assert_eq!(index(&root)[&a], saved);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
