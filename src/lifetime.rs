//! Timed snips and clips: auto-deleting saved files and clearing the clipboard
//! once a capture's lifetime expires.

use crate::output::ClipboardToken;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Minimum and maximum configurable lifetime (1 second to 24 hours).
pub const MIN_SECONDS: u32 = 1;
pub const MAX_SECONDS: u32 = 86_400;

/// Presets offered in the overlay menu and scroll wheel.
pub const PRESETS: [u32; 6] = [10, 30, 60, 300, 600, 3600];

/// Presets offered as quick buttons in the settings window.
pub const SETTINGS_PRESETS: [u32; 4] = [10, 30, 60, 300];

/// Compact label for buttons and badges: `"30s"`, `"5m"`, `"1h"`, `"90s"`.
pub fn format_short(secs: u32) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Readable label for menus and notifications: `"30 seconds"`, `"5 minutes"`.
pub fn format_long(secs: u32) -> String {
    if secs == 1 {
        "1 second".into()
    } else if secs < 60 {
        format!("{secs} seconds")
    } else if secs == 60 {
        "1 minute".into()
    } else if secs.is_multiple_of(3600) {
        let h = secs / 3600;
        if h == 1 {
            "1 hour".into()
        } else {
            format!("{h} hours")
        }
    } else if secs.is_multiple_of(60) {
        format!("{} minutes", secs / 60)
    } else {
        format!("{secs} seconds")
    }
}

/// Parse a user-entered duration into seconds.
///
/// Accepts plain seconds (`"45"`), suffixed values (`"45s"`, `"2m"`, `"1h"`),
/// and combinations (`"1m30s"`, `"1h 5m"`). Returns `Some(0)` for `"0"` or
/// `"off"` so callers can distinguish "turn off" from invalid text; nonzero
/// results are clamped to [`MIN_SECONDS`]..=[`MAX_SECONDS`].
pub fn parse_duration(input: &str) -> Option<u32> {
    let s = input.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if matches!(s.as_str(), "off" | "none") {
        return Some(0);
    }
    if let Ok(n) = s.parse::<u64>() {
        return Some(if n == 0 {
            0
        } else {
            n.clamp(MIN_SECONDS as u64, MAX_SECONDS as u64) as u32
        });
    }
    // Compound form like "1m30s", "2m 15s", "1h".
    let mut total: u64 = 0;
    let mut num: Option<u64> = None;
    let mut any = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            let d = (ch as u8 - b'0') as u64;
            num = Some(num.unwrap_or(0).saturating_mul(10).saturating_add(d));
        } else if ch.is_whitespace() {
            continue;
        } else {
            let n = num.take()?;
            let mult = match ch {
                's' => 1,
                'm' => 60,
                'h' => 3600,
                _ => return None,
            };
            total = total.saturating_add(n.saturating_mul(mult));
            any = true;
        }
    }
    if let Some(n) = num {
        // Trailing bare number after a unit, e.g. "1m 30".
        total = total.saturating_add(n);
        any = true;
    }
    if !any {
        return None;
    }
    Some(if total == 0 {
        0
    } else {
        total.clamp(MIN_SECONDS as u64, MAX_SECONDS as u64) as u32
    })
}

/// Parse a positive duration (rejects `0` / `"off"`).
pub fn parse_positive(input: &str) -> Option<u32> {
    parse_duration(input).filter(|&n| n >= MIN_SECONDS)
}

/// Step to the next (`up = true`) or previous (`up = false`) preset lifetime.
/// `None` represents Off and sits below the smallest preset.
pub fn step(current: Option<u32>, up: bool) -> Option<u32> {
    if up {
        match current {
            None => Some(PRESETS[0]),
            Some(v) => Some(
                PRESETS
                    .iter()
                    .copied()
                    .find(|&p| p > v)
                    .unwrap_or(*PRESETS.last().unwrap()),
            ),
        }
    } else {
        match current {
            None => None,
            Some(v) => PRESETS.iter().rev().copied().find(|&p| p < v),
        }
    }
}

/// A capture scheduled to self-destruct at `deadline`.
pub struct Expiring {
    pub deadline: Instant,
    pub path: Option<PathBuf>,
    pub clipboard: Option<ClipboardToken>,
    pub delete_file: bool,
    pub clear_clipboard: bool,
}

/// What was actually removed when an [`Expiring`] entry fired.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Expired {
    pub file_deleted: bool,
    pub clipboard_cleared: bool,
}

impl Expiring {
    pub fn new(
        seconds: u32,
        path: Option<PathBuf>,
        clipboard: Option<ClipboardToken>,
        delete_file: bool,
        clear_clipboard: bool,
    ) -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(seconds as u64),
            path,
            clipboard,
            delete_file,
            clear_clipboard,
        }
    }

    /// Execute the configured cleanup actions now.
    pub fn expire(self) -> Expired {
        let mut out = Expired::default();
        if self.delete_file {
            if let Some(path) = &self.path {
                match std::fs::remove_file(path) {
                    Ok(()) => out.file_deleted = true,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => eprintln!(
                        "krab: could not delete expired file {}: {e}",
                        path.display()
                    ),
                }
                crate::history::forget(path);
                crate::full::remove(&crate::full::root(), path);
            }
        }
        if self.clear_clipboard {
            if let Some(token) = &self.clipboard {
                out.clipboard_cleared = crate::output::clear_clipboard_if_unchanged(token);
            }
        }
        out
    }
}

/// Describe what will happen when a timed capture expires (for the initial toast).
pub fn expiry_detail(secs: u32, delete_file: bool, clear_clipboard: bool) -> Option<String> {
    let t = format_short(secs);
    match (delete_file, clear_clipboard) {
        (true, true) => Some(format!("Expires in {t} (file & clipboard)")),
        (true, false) => Some(format!("File deletes in {t}")),
        (false, true) => Some(format!("Clipboard clears in {t}")),
        (false, false) => None,
    }
}

/// Describe what happened when an expiring capture fired (for the expiry toast).
pub fn expired_detail(res: Expired) -> Option<String> {
    match (res.file_deleted, res.clipboard_cleared) {
        (true, true) => Some("File deleted and clipboard cleared".into()),
        (true, false) => Some("File deleted".into()),
        (false, true) => Some("Clipboard cleared".into()),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_short_and_long_durations() {
        assert_eq!(format_short(1), "1s");
        assert_eq!(format_short(30), "30s");
        assert_eq!(format_short(60), "1m");
        assert_eq!(format_short(90), "90s");
        assert_eq!(format_short(300), "5m");
        assert_eq!(format_short(3600), "1h");

        assert_eq!(format_long(1), "1 second");
        assert_eq!(format_long(45), "45 seconds");
        assert_eq!(format_long(60), "1 minute");
        assert_eq!(format_long(300), "5 minutes");
        assert_eq!(format_long(3600), "1 hour");
        assert_eq!(format_long(7200), "2 hours");
    }

    #[test]
    fn parses_plain_and_unit_durations() {
        assert_eq!(parse_duration("45"), Some(45));
        assert_eq!(parse_duration("45s"), Some(45));
        assert_eq!(parse_duration("2m"), Some(120));
        assert_eq!(parse_duration("1h"), Some(3600));
        assert_eq!(parse_duration("1m30s"), Some(90));
        assert_eq!(parse_duration("1m 30s"), Some(90));
        assert_eq!(parse_duration("0"), Some(0));
        assert_eq!(parse_duration("off"), Some(0));
        assert_eq!(parse_positive("0"), None);
        assert_eq!(parse_positive("off"), None);
        assert_eq!(parse_positive("15"), Some(15));
        assert_eq!(parse_duration("999999"), Some(MAX_SECONDS));
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("abc"), None);
        assert_eq!(parse_duration("10x"), None);
    }

    #[test]
    fn steps_through_presets_and_off() {
        assert_eq!(step(None, true), Some(10));
        assert_eq!(step(Some(10), true), Some(30));
        assert_eq!(step(Some(45), true), Some(60));
        assert_eq!(step(Some(3600), true), Some(3600));

        assert_eq!(step(Some(30), false), Some(10));
        assert_eq!(step(Some(10), false), None);
        assert_eq!(step(None, false), None);
    }

    #[test]
    fn expire_deletes_file_when_enabled() {
        let dir = std::env::temp_dir().join(format!("krab-expire-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("temp_snip.png");
        std::fs::write(&file, b"hello").unwrap();

        let kept = Expiring::new(1, Some(file.clone()), None, false, false).expire();
        assert_eq!(kept, Expired::default());
        assert!(file.exists());

        let gone = Expiring::new(1, Some(file.clone()), None, true, false).expire();
        assert!(gone.file_deleted);
        assert!(!gone.clipboard_cleared);
        assert!(!file.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
