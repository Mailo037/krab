//! User configuration (`config.toml`).

use crate::brand::Mark;
use crate::gfx::{theme, Color};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Global hotkey that starts a snip while Krab runs in the background.
    pub hotkey: String,
    /// Second global hotkey (used when the first one is taken by the system).
    pub hotkey_alt: String,
    /// Global hotkey that snips the window that has the focus.
    pub hotkey_active: String,
    /// Global hotkey that starts a timed (auto-deleting) snip.
    pub hotkey_timed: String,
    /// Global hotkey that starts a screen recording.
    pub hotkey_record: String,
    /// Global hotkey that copies the text in a selected area.
    pub hotkey_text: String,
    /// Global hotkey that starts and stops drawing on the live screen.
    pub hotkey_draw: String,
    /// Held down, it draws on the live screen; let go, the drawing is gone.
    pub hotkey_quick_draw: String,
    /// Global hotkey that takes every drawing off the live screen.
    pub hotkey_clear_drawings: String,
    /// Global hotkey that opens the settings window.
    pub hotkey_settings: String,
    /// Stay in the tray / menu bar after the first snip, so the next one
    /// opens instantly and the hotkeys work.
    pub run_in_background: bool,
    /// Snip mode used when none is given: rect, freeform, window or full.
    pub default_mode: String,
    /// What happens once an area is selected: "edit" keeps the overlay open
    /// for annotations, "copy" copies immediately like Win+Shift+S.
    pub after_capture: String,
    /// Put finished snips on the clipboard.
    pub copy_to_clipboard: bool,
    /// Also save every finished snip to `save_dir`.
    pub auto_save: bool,
    /// Folder for automatic saves. Empty = Pictures/Screenshots.
    pub save_dir: String,
    /// png, jpg, bmp or gif.
    pub file_format: String,
    pub jpeg_quality: u8,
    /// Show a confirmation after capturing.
    pub notifications: bool,
    /// Where notifications appear: top-left, top-center, top-right,
    /// bottom-left, bottom-center or bottom-right.
    pub toast_position: String,
    /// How big notifications are: small, medium or large.
    pub toast_size: String,
    /// Draw a border around every snip.
    pub border: bool,
    pub border_color: String,
    pub border_width: u32,
    /// Show the pixel magnifier while selecting.
    pub loupe: bool,
    /// Render covered windows in the background as a snip starts, so a
    /// window snip shows them as they were then, not as they are once picked.
    pub precapture_windows: bool,
    /// Seconds used by the delay button.
    pub delay_seconds: u32,
    /// Default lifetime in seconds for timed snips (auto-delete).
    pub lifetime_seconds: u32,
    /// Apply the default lifetime to every snip automatically.
    pub lifetime_default: bool,
    /// Delete the saved file when a timed snip expires.
    pub lifetime_delete_file: bool,
    /// Clear the clipboard when a timed snip expires (only if it still holds the snip).
    pub lifetime_clear_clipboard: bool,
    /// Recording format: mp4 or gif (MP4 supports sound).
    pub record_format: String,
    /// Frames per second for screen recordings.
    pub record_fps: u32,
    /// Sound in recordings: off, system, mic or both (MP4 only).
    pub record_audio: String,
    /// Show the mouse pointer in recordings.
    pub record_cursor: bool,
    /// Highlight the pointer and its clicks in recordings.
    pub record_clicks: bool,
    /// "auto" encodes on the graphics card when possible, "software" never.
    pub record_encoder: String,
    /// What the colour picker copies: hex, rgb or hsl.
    pub color_format: String,
    /// What text in a snip is translated to (a code from `ocr::LANGUAGES`).
    pub translate_language: String,
    /// Which icon Krab shows (a key of `brand::Mark`).
    pub app_icon: String,
    /// The settings window shows its navigation as icons only.
    pub settings_rail: bool,
    /// Show the captures as "grid" or "list".
    pub captures_view: String,
    /// How wide the pictures in the grid are, at least.
    pub captures_size: u32,
    /// Beta: keep all monitors and windows with every snip.
    pub full_captures: bool,
    /// How many gigabytes they may take up.
    pub full_captures_gb: u32,
    /// Keep a list of recent snips in the tray menu.
    pub history: bool,
    /// Put new snips on a background with padding and a shadow.
    pub frame: bool,
    /// Two background colours for framed snips (a gradient).
    pub frame_colors: String,
    /// Default annotation colour.
    pub color: String,
    /// Install new versions automatically (checked once a day).
    pub auto_update: bool,
    /// Restart the background instance after an unexpected Rust panic.
    /// Start the background instance again when it crashed.
    pub restart_on_crash: bool,
    /// Hide all Krab windows from screen recordings, screen sharing and screenshots.
    pub hide_from_capture: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey().into(),
            hotkey_alt: default_hotkey_alt().into(),
            hotkey_active: default_hotkey_active().into(),
            hotkey_timed: default_hotkey_timed().into(),
            hotkey_record: default_hotkey_record().into(),
            hotkey_text: default_hotkey_text().into(),
            hotkey_draw: default_hotkey_draw().into(),
            hotkey_quick_draw: default_hotkey_quick_draw().into(),
            hotkey_clear_drawings: default_hotkey_clear_drawings().into(),
            hotkey_settings: default_hotkey_settings().into(),
            run_in_background: true,
            default_mode: "rect".into(),
            after_capture: "edit".into(),
            copy_to_clipboard: true,
            auto_save: true,
            save_dir: String::new(),
            file_format: "png".into(),
            jpeg_quality: 92,
            notifications: true,
            toast_position: "bottom-right".into(),
            toast_size: "medium".into(),
            border: false,
            border_color: theme::ACCENT.to_hex_string(),
            border_width: 2,
            loupe: true,
            precapture_windows: true,
            delay_seconds: 3,
            lifetime_seconds: 30,
            lifetime_default: false,
            lifetime_delete_file: true,
            lifetime_clear_clipboard: true,
            record_format: "mp4".into(),
            record_fps: 30,
            record_audio: "off".into(),
            record_cursor: true,
            record_clicks: false,
            record_encoder: "auto".into(),
            color_format: "hex".into(),
            translate_language: "en".into(),
            app_icon: Mark::ALL[0].key().into(),
            settings_rail: false,
            captures_view: "grid".into(),
            captures_size: 140,
            full_captures: false,
            full_captures_gb: 5,
            history: true,
            frame: false,
            frame_colors: "#F46623, #7B2FF7".into(),
            color: theme::PALETTE[0].to_hex_string(),
            auto_update: true,
            restart_on_crash: true,
            hide_from_capture: false,
        }
    }
}

fn default_hotkey() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd+Shift+2"
    } else {
        "PrintScreen"
    }
}

fn default_hotkey_alt() -> &'static str {
    if cfg!(target_os = "macos") {
        ""
    } else {
        "Alt+Shift+S"
    }
}

/// Alt+Print Screen is where Windows and most Linux desktops put "snip the
/// active window".
fn default_hotkey_active() -> &'static str {
    if cfg!(target_os = "macos") {
        ""
    } else {
        "Alt+PrintScreen"
    }
}

fn default_hotkey_timed() -> &'static str {
    if cfg!(target_os = "macos") {
        ""
    } else {
        "Alt+Shift+L"
    }
}

fn default_hotkey_text() -> &'static str {
    if cfg!(target_os = "macos") {
        ""
    } else {
        "Alt+Shift+T"
    }
}

/// Only where [`crate::platform::DRAWS_ON_SCREEN`]: elsewhere the keys stay
/// free for other programs.
fn default_hotkey_draw() -> &'static str {
    if crate::platform::DRAWS_ON_SCREEN {
        "Alt+Shift+D"
    } else {
        ""
    }
}

/// Only where drawing works, like [`default_hotkey_draw`].
fn default_hotkey_quick_draw() -> &'static str {
    if crate::platform::DRAWS_ON_SCREEN {
        "Alt+Shift+Q"
    } else {
        ""
    }
}

/// Only where there are drawings to remove, like [`default_hotkey_draw`].
fn default_hotkey_clear_drawings() -> &'static str {
    if crate::platform::DRAWS_ON_SCREEN {
        "Alt+Shift+C"
    } else {
        ""
    }
}

fn default_hotkey_record() -> &'static str {
    if cfg!(target_os = "macos") {
        ""
    } else {
        "Alt+Shift+V"
    }
}

fn default_hotkey_settings() -> &'static str {
    if cfg!(target_os = "macos") {
        ""
    } else {
        "Alt+Shift+K"
    }
}

impl Config {
    /// Write the configuration to its file.
    pub fn save(&self) -> std::io::Result<PathBuf> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, self.to_commented_toml())?;
        Ok(path)
    }

    /// `KRAB_CONFIG` overrides the default location.
    pub fn path() -> PathBuf {
        if let Some(p) = std::env::var_os("KRAB_CONFIG").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("krab")
            .join("config.toml")
    }

    /// Load the config; any problem silently falls back to defaults so a
    /// broken file can never stop a screenshot from being taken.
    pub fn load() -> Config {
        match std::fs::read_to_string(Self::path()) {
            Ok(s) => Self::parse(&s),
            Err(_) => Config::default(),
        }
    }

    pub fn parse(s: &str) -> Config {
        toml::from_str::<Config>(s).unwrap_or_default().sanitized()
    }

    fn sanitized(mut self) -> Config {
        self.jpeg_quality = self.jpeg_quality.clamp(10, 100);
        self.border_width = self.border_width.clamp(1, 32);
        self.delay_seconds = self.delay_seconds.clamp(1, 60);
        self.lifetime_seconds = self
            .lifetime_seconds
            .clamp(crate::lifetime::MIN_SECONDS, crate::lifetime::MAX_SECONDS);
        self.record_format = crate::record::Format::parse(&self.record_format)
            .as_str()
            .into();
        self.record_fps = self.record_fps.clamp(1, 60);
        self.record_audio = crate::audio::Source::parse(&self.record_audio)
            .as_str()
            .into();
        self.record_encoder = if self.record_encoder.eq_ignore_ascii_case("software") {
            "software".into()
        } else {
            "auto".into()
        };
        self.color_format = match self.color_format.to_ascii_lowercase().as_str() {
            "rgb" => "rgb".into(),
            "hsl" => "hsl".into(),
            _ => "hex".into(),
        };
        let language = self.translate_language.trim();
        self.translate_language = crate::ocr::LANGUAGES
            .iter()
            .find(|(code, _)| code.eq_ignore_ascii_case(language))
            .map_or("en", |(code, _)| code)
            .into();
        self.app_icon = self.mark().key().into();
        if self.captures_view != "list" {
            self.captures_view = "grid".into();
        }
        let (min, max) = crate::settings::TILE_SIZES;
        self.captures_size = self.captures_size.clamp(min, max);
        self.full_captures_gb = self.full_captures_gb.clamp(1, 1000);
        self.toast_position = crate::hud::ToastPos::parse(&self.toast_position)
            .key()
            .into();
        self.toast_size = crate::hud::ToastSize::parse(&self.toast_size).key().into();
        self.file_format = match self.file_format.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => "jpg".into(),
            "bmp" => "bmp".into(),
            "gif" => "gif".into(),
            _ => "png".into(),
        };
        self
    }

    /// Write the file (with defaults) if it does not exist yet; returns its path.
    pub fn ensure_file() -> std::io::Result<PathBuf> {
        let path = Self::path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&path, Config::default().to_commented_toml())?;
        }
        Ok(path)
    }

    pub fn to_commented_toml(&self) -> String {
        let body = toml::to_string_pretty(self).unwrap_or_default();
        format!(
            "# Krab configuration. Most of it can be changed in the settings window (tray > Settings).\n\
             # After editing this file by hand, restart Krab (tray > Quit, then start it again).\n\
             # hotkey examples: \"PrintScreen\", \"Alt+Shift+S\", \"Ctrl+Shift+KeyX\", \"\" to disable\n\
             # after_capture:   \"edit\" (annotate in place) or \"copy\" (copy immediately)\n\
             # default_mode:    rect | freeform | window | full\n\
             # file_format:     png | jpg | bmp | gif\n\
             # record_format:   mp4 | gif (MP4 supports sound)\n\
             # record_audio:    off | system | mic | both (MP4 recordings)\n\
             # record_encoder:  auto (graphics card when possible) | software\n\
             # color_format:    hex | rgb | hsl (what the colour picker copies)\n\
             # translate_language: en | de | fr | es | zh-CN ... (what text is translated to)\n\
             # toast_position:  top-left | top-center | top-right | bottom-left | bottom-center | bottom-right\n\
             # toast_size:      small | medium | large (how big notifications are)\n\
             # frame_colors:   two colours for the background of framed snips\n\
             # precapture_windows: true keeps covered windows as they were when the snip started\n\
             # lifetime_seconds: default auto-delete lifetime in seconds for timed snips\n\
             # lifetime_default: true auto-deletes every snip after lifetime_seconds by default\n\
             # lifetime_delete_file: true deletes the saved file when a timed snip expires\n\
             # lifetime_clear_clipboard: true removes the snip from the clipboard when it expires\n\
             # auto_update:     true installs new versions automatically, false only via `krab --update`\n\
             # app_icon:        frame-orange | frame-dark | frame-light | crab-orange | crab-dark | crab-light\n\
             # captures_view:   grid | list (the Captures page in the settings)\n\
             # captures_size:   104 to 600, how wide the pictures in the grid are\n\
             # full_captures:   true keeps everything on screen with every snip, to edit it again (beta)\n\
             # full_captures_gb: how much space that may take up\n\
             # restart_on_crash: true restarts Krab after an unexpected crash\n\
             # hide_from_capture: true hides all Krab windows from screen recordings and captures\n\n{body}"
        )
    }

    pub fn save_dir(&self) -> PathBuf {
        if !self.save_dir.trim().is_empty() {
            return expand_home(self.save_dir.trim());
        }
        dirs::picture_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Pictures")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Screenshots")
    }

    pub fn video_dir(&self) -> PathBuf {
        if !self.save_dir.trim().is_empty() {
            return expand_home(self.save_dir.trim());
        }
        dirs::video_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Videos")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Screen Recordings")
    }

    /// The icon Krab shows.
    pub fn mark(&self) -> Mark {
        Mark::parse(&self.app_icon)
    }

    pub fn quick_copy(&self) -> bool {
        self.after_capture.eq_ignore_ascii_case("copy")
    }

    pub fn annotation_color(&self) -> Color {
        Color::parse(&self.color).unwrap_or(theme::PALETTE[0])
    }

    pub fn border_color(&self) -> Color {
        Color::parse(&self.border_color).unwrap_or(theme::ACCENT)
    }

    /// The two gradient colours behind framed snips.
    pub fn frame_colors(&self) -> (Color, Color) {
        let mut it = self.frame_colors.split(',').filter_map(Color::parse);
        let a = it.next().unwrap_or(theme::ACCENT);
        let b = it.next().unwrap_or(a);
        (a, b)
    }
}

fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip_through_commented_toml() {
        let c = Config::default();
        assert_eq!(Config::parse(&c.to_commented_toml()), c);
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let c = Config::parse("auto_save = false\nfile_format = \"JPEG\"\njpeg_quality = 3");
        assert!(!c.auto_save);
        assert_eq!(c.file_format, "jpg");
        assert_eq!(c.jpeg_quality, 10);
        assert_eq!(c.default_mode, "rect");
    }

    #[test]
    fn unknown_toast_values_fall_back() {
        let c = Config::parse("toast_position = \"middle\"\ntoast_size = \"LARGE\"");
        assert_eq!(c.toast_position, "bottom-right");
        assert_eq!(c.toast_size, "large");
    }

    #[test]
    fn garbage_falls_back_to_defaults() {
        assert_eq!(Config::parse("this is = = not toml"), Config::default());
    }

    #[test]
    fn custom_save_dir_is_used_verbatim() {
        let c = Config::parse("save_dir = \"/tmp/shots\"");
        assert_eq!(c.save_dir(), PathBuf::from("/tmp/shots"));
    }
}
