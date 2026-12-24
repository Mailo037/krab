//! What the "Captures" page shows: every snip and recording Krab made that
//! still exists, newest first, with small preview pictures.

use crate::config::Config;
use crate::geom::RectI;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// More than this are not listed.
const MAX: usize = 2000;
/// Previews are made to fit this many pixels, the big ones twice as many.
pub const THUMB: (u32, u32) = (480, 300);

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    /// Seconds since the Unix epoch.
    pub time: i64,
    /// 0 x 0 when not known (recordings).
    pub w: u32,
    pub h: u32,
    /// A recording: it can be played, not edited.
    pub video: bool,
    /// Where everything that was on screen is kept, if it is (see `full`).
    pub full: Option<PathBuf>,
}

/// A small `0xAARRGGBB` picture, premultiplied.
pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// Window IDs are scoped to a single full capture.
pub type PartIcons = HashMap<u64, Thumb>;

/// Window handles can be reused. For older captures require an exact title
/// and, when several windows share it, the original handle as well.
fn matching_window(windows: &[crate::capture::WinInfo], id: u64, title: &str) -> Option<u64> {
    if title.is_empty() || title == "Window" {
        return None;
    }
    let mut matching = windows.iter().filter(|w| w.title.trim() == title);
    let first = matching.next()?;
    if first.id == id {
        return Some(id);
    }
    let Some(second) = matching.next() else {
        return Some(first.id);
    };
    (second.id == id || matching.any(|w| w.id == id)).then_some(id)
}

/// Read saved icons off the UI thread. Only consult live windows when an
/// icon is missing, and enumerate them at most once per capture.
pub(crate) fn part_icons(dir: &Path, windows: Vec<(u64, String)>) -> PartIcons {
    let mut live = None;
    let mut icons = PartIcons::new();
    for (id, title) in windows {
        let key = ThumbKey {
            path: crate::full::icon_path(dir, id),
            crop: None,
            big: false,
        };
        let icon = thumb(&key).or_else(|| {
            let current = live.get_or_insert_with(crate::platform::list_windows);
            let handle = matching_window(current, id, &title)?;
            let img = crate::capture::window_icon(handle)?;
            Some(Thumb {
                w: img.w,
                h: img.h,
                px: img.px,
            })
        });
        if let Some(icon) = icon {
            icons.insert(id, icon);
        }
    }
    icons
}

/// Which preview: a picture, or part of one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    pub path: PathBuf,
    pub crop: Option<RectI>,
    pub big: bool,
}

/// Everything there is to list. Reads the disk, so not for the UI thread.
pub fn list(cfg: &Config) -> Vec<Item> {
    // Recordings have a folder of their own unless one was chosen for both.
    let saved = [cfg.save_dir(), cfg.video_dir()];
    list_in(&saved, &crate::history::dir())
}

fn list_in(saved: &[PathBuf], history: &Path) -> Vec<Item> {
    let full = crate::full::index(&history.join("full"));
    let mut seen = HashSet::new();
    let mut items: Vec<Item> = crate::history::list_in(history)
        .into_iter()
        .filter(|e| seen.insert(e.path.clone()))
        .map(|e| Item {
            full: full.get(&e.path).cloned(),
            path: e.path,
            time: e.time,
            w: e.w,
            h: e.h,
            video: false,
        })
        .collect();
    let files = saved.iter().filter_map(|dir| std::fs::read_dir(dir).ok());
    for e in files.flatten().flatten() {
        let path = e.path();
        // The folder may hold other programs' pictures too.
        if !e.file_name().to_string_lossy().starts_with("Krab_") || !seen.insert(path.clone()) {
            continue;
        }
        let video = match extension(&path).as_str() {
            "png" | "jpg" | "jpeg" | "bmp" => false,
            // Snips saved as GIF are remembered; this one is a recording.
            "gif" | "mp4" => true,
            _ => continue,
        };
        let time = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64);
        items.push(Item {
            full: full.get(&path).cloned(),
            path,
            time,
            w: 0,
            h: 0,
            video,
        });
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.time));
    items.truncate(MAX);
    for i in items.iter_mut().filter(|i| i.w == 0 && !i.video) {
        // Only the header is read.
        (i.w, i.h) = image::image_dimensions(&i.path).unwrap_or_default();
    }
    items
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

impl Item {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// "1280 x 720", or the kind of recording.
    pub fn details(&self) -> String {
        if self.w > 0 {
            format!("{} \u{00D7} {}", self.w, self.h)
        } else if self.video {
            format!("{} recording", extension(&self.path).to_uppercase())
        } else {
            String::new()
        }
    }

    /// The preview to show; MP4s have none.
    pub fn thumb(&self) -> Option<ThumbKey> {
        (extension(&self.path) != "mp4").then(|| ThumbKey {
            path: self.path.clone(),
            crop: None,
            big: false,
        })
    }
}

/// Rename a capture's file and everything that refers to it. May wait for a
/// full capture to be written, so not for the UI thread.
pub fn rename(old: &Path, requested: &str) -> Result<(), String> {
    rename_in(&crate::history::dir(), old, requested)
}

fn rename_in(history: &Path, old: &Path, requested: &str) -> Result<(), String> {
    let new = renamed(old, requested)?;
    if new == old {
        return Ok(());
    }
    crate::full::rename_picture(&history.join("full"), old, &new)?;
    crate::history::rename_in(history, old, &new);
    Ok(())
}

/// Where a capture goes when it is renamed. It always keeps its extension:
/// the contents stay the same, and pictures are read back by it.
fn renamed(old: &Path, requested: &str) -> Result<PathBuf, String> {
    let name = requested.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err("Choose a valid filename".into());
    }
    let mut filename = std::ffi::OsString::from(name);
    if let Some(ext) = old.extension() {
        // Any other dot is part of the name, as in "v1.2".
        let typed = Path::new(name).extension();
        if !typed.is_some_and(|t| t.eq_ignore_ascii_case(ext)) {
            filename.push(".");
            filename.push(ext);
        }
    }
    let parent = old.parent().ok_or("The capture has no folder")?;
    Ok(parent.join(filename))
}

/// "Today 14:35", "Yesterday 09:12", "14 Nov 14:35" or "14 Nov 2025".
pub fn when(time: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(time, 0).single() {
        Some(t) => when_from(t.naive_local(), chrono::Local::now().naive_local()),
        None => String::new(),
    }
}

fn when_from(t: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    use chrono::Datelike;
    match (now.date() - t.date()).num_days() {
        0 => t.format("Today %H:%M"),
        1 => t.format("Yesterday %H:%M"),
        _ if t.year() == now.year() => t.format("%-d %b %H:%M"),
        _ => t.format("%-d %b %Y"),
    }
    .to_string()
}

/// Make a preview. Decodes the whole picture, so not for the UI thread.
pub fn thumb(key: &ThumbKey) -> Option<Thumb> {
    let mut img = image::open(&key.path).ok()?.into_rgba8();
    if let Some(r) = key.crop {
        let r = r.intersect(&RectI::new(0, 0, img.width() as i32, img.height() as i32));
        if r.is_empty() {
            return None;
        }
        img = image::imageops::crop_imm(&img, r.x as u32, r.y as u32, r.w as u32, r.h as u32)
            .to_image();
    }
    let times = if key.big { 2.0 } else { 1.0 };
    let k = (THUMB.0 as f32 * times / img.width() as f32)
        .min(THUMB.1 as f32 * times / img.height() as f32)
        .min(1.0);
    if k < 1.0 {
        let size = |v: u32| ((v as f32 * k).round() as u32).max(1);
        img = image::imageops::thumbnail(&img, size(img.width()), size(img.height()));
    }
    let px = img
        .chunks_exact(4)
        .map(|c| {
            let a = c[3] as u32;
            let m = |v: u8| (v as u32 * a + 127) / 255;
            a << 24 | m(c[0]) << 16 | m(c[1]) << 8 | m(c[2])
        })
        .collect();
    Some(Thumb {
        w: img.width(),
        h: img.height(),
        px,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::Image;

    #[test]
    fn older_captures_do_not_trust_reused_window_handles_or_ambiguous_titles() {
        let window = |id, title: &str| crate::capture::WinInfo {
            id,
            title: title.into(),
            rect: RectI::new(0, 0, 100, 100),
        };
        let live = [window(1, "Other"), window(2, "Mail"), window(3, "Mail")];
        assert_eq!(matching_window(&live, 1, "Closed"), None);
        assert_eq!(matching_window(&live, 1, "Mail"), None);
        assert_eq!(matching_window(&live, 3, "Mail"), Some(3));
        assert_eq!(matching_window(&live, 4, "Other"), Some(1));
    }

    #[test]
    fn lists_saved_and_remembered_captures_once() {
        let dir = std::env::temp_dir().join(format!("krab-gallery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (saved, history) = (dir.join("saved"), dir.join("history"));
        let img = |w, h| Image {
            w,
            h,
            rgba: vec![200; (w * h * 4) as usize],
        };
        let snip = saved.join("Krab_1.png");
        img(8, 4).save(&snip, 100).unwrap();
        crate::history::add_in(&history, &img(8, 4), Some(&snip)).unwrap();
        crate::history::add_in(&history, &img(5, 5), None).unwrap();
        img(6, 3).save(&saved.join("Krab_2.jpg"), 90).unwrap();
        img(6, 3).save(&saved.join("Holiday.png"), 90).unwrap();
        std::fs::write(saved.join("Krab_3.mp4"), "video").unwrap();
        std::fs::write(saved.join("Krab_4.txt"), "text").unwrap();

        let videos = dir.join("videos");
        std::fs::create_dir_all(&videos).unwrap();
        std::fs::write(videos.join("Krab_5.mp4"), "video").unwrap();
        std::fs::write(videos.join("Holiday.mp4"), "video").unwrap();

        // One folder for both does not list anything twice.
        let both = [saved.clone(), saved.clone()];
        assert_eq!(list_in(&both, &history).len(), 4);
        // Nor does a missing one hide the other.
        let missing = [dir.join("missing"), videos.clone()];
        assert!(list_in(&missing, &history)
            .iter()
            .any(|i| i.name() == "Krab_5.mp4"));

        let items = list_in(&[saved, videos], &history);
        assert_eq!(items.len(), 5);
        let find = |n: &str| items.iter().find(|i| i.name() == n).unwrap();
        assert_eq!(find("Krab_1.png").details(), "8 \u{00D7} 4");
        assert_eq!(find("Krab_2.jpg").details(), "6 \u{00D7} 3");
        assert_eq!(find("Krab_3.mp4").details(), "MP4 recording");
        assert!(find("Krab_3.mp4").thumb().is_none());
        assert!(find("Krab_5.mp4").video);
        let t = thumb(&ThumbKey {
            path: snip,
            crop: Some(RectI::new(6, 0, 9, 9)),
            big: false,
        })
        .unwrap();
        assert_eq!((t.w, t.h), (2, 4));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_renamed_capture_keeps_its_extension() {
        let to = |old: &str, name: &str| renamed(&Path::new("pics").join(old), name);
        let is = |name: &str| Ok(Path::new("pics").join(name));
        assert_eq!(to("a.png", "v1.2"), is("v1.2.png"));
        assert_eq!(to("a.png", " Login "), is("Login.png"));
        assert_eq!(to("a.png", "b.png"), is("b.png"));
        assert_eq!(to("a.png", "b.PNG"), is("b.PNG"));
        // Still a PNG inside, so it could not be opened as a JPEG.
        assert_eq!(to("a.png", "b.jpg"), is("b.jpg.png"));
        assert_eq!(to("a.mp4", "take 2.1"), is("take 2.1.mp4"));
        assert_eq!(to("a", "b"), is("b"));
        for bad in ["", "  ", ".", "..", "x/y", "x\\y"] {
            assert!(to("a.png", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_renamed_capture_stays_remembered() {
        let dir = std::env::temp_dir().join(format!("krab-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = Image {
            w: 5,
            h: 5,
            rgba: vec![200; 100],
        };
        let old = crate::history::add_in(&dir, &img, None).unwrap();
        rename_in(&dir, &old, "v1.2").unwrap();
        let list = crate::history::list_in(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].path, dir.join("v1.2.png"));
        assert_eq!(crate::history::load(&list[0].path).unwrap().w, 5);

        // Never over another capture.
        let other = crate::history::add_in(&dir, &img, None).unwrap();
        assert!(rename_in(&dir, &other, "v1.2").is_err());
        assert!(other.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dates_are_short() {
        let at = |s: &str| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        let now = at("2026-12-19 12:00");
        assert_eq!(when_from(at("2026-12-19 09:05"), now), "Today 09:05");
        assert_eq!(when_from(at("2026-12-18 23:59"), now), "Yesterday 23:59");
        assert_eq!(when_from(at("2026-11-04 08:00"), now), "4 Nov 08:00");
        assert_eq!(when_from(at("2025-11-04 08:00"), now), "4 Nov 2025");
    }
}
