//! Command line parsing. Hand-rolled: it runs on every launch, before the
//! first pixel is captured, so it stays allocation-light and dependency-free.

use crate::geom::RectI;
use crate::ipc::Request;
use crate::overlay::{Kind, Mode};
use std::path::PathBuf;

/// Subcommands for `krab lifetime ...`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LifetimeCmd {
    /// Print the current auto-delete settings.
    Show,
    /// Set the default lifetime in seconds.
    Set(u32),
    /// Turn auto-delete for every snip on or off by default.
    Default(bool),
    /// Turn deleting the saved file on expiry on or off.
    File(bool),
    /// Turn clearing the clipboard on expiry on or off.
    Clipboard(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Take a snip (the default).
    Snip(Request),
    /// Stay in the background with a tray icon and global hotkey.
    Daemon,
    Quit,
    OpenConfig,
    /// Open the settings window (starting the background instance if needed).
    Settings,
    /// Start or stop drawing on the live screen.
    Draw,
    /// Immediately expire all pending timed snips in the running daemon.
    Expire,
    /// Show or change auto-delete (lifetime) settings from the terminal.
    Lifetime(LifetimeCmd),
    /// List visible top-level windows (ID, size, position, title).
    Windows,
    /// List connected monitors / screens (index, size, position, scale, name).
    Screens,
    /// List recent captures, or clear the history list.
    History {
        clear: bool,
    },
    /// Show daemon status and key configuration.
    Status,
    Autostart(bool),
    /// Check for a new version and install it.
    Update,
    /// Install as a desktop application.
    Install,
    /// Remove the installed application.
    Uninstall,
    Help,
    Version,
    /// Internal: keep clipboard contents alive on Linux.
    HoldClipboard {
        kind: String,
        path: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub command: Command,
    /// Save the result to this file.
    pub output: Option<PathBuf>,
    /// Capture the whole screen immediately, without the overlay.
    pub now: bool,
    /// Capture or record a specific window directly (ID or title substring).
    pub window: Option<String>,
    /// Capture or record a specific monitor directly (index, "primary", or name).
    pub screen: Option<String>,
    /// Capture or record a specific pixel rectangle (`x,y,w,h` or `WxH+X+Y`).
    pub region: Option<RectI>,
    /// Recording duration in seconds for headless recordings (`--duration 10s`).
    pub duration: Option<u32>,
    /// Override recording FPS (`--fps 60`).
    pub fps: Option<u32>,
    /// Override recording audio (`off`, `system`, `mic`, `both`).
    pub audio: Option<String>,
    /// Override output format (`png`, `jpg`, `bmp`, `gif`, `mp4`).
    pub format: Option<String>,
    /// Upload the captured image to tmpfiles.org and print the link.
    pub upload: bool,
    /// Print JSON output (for `windows`, `screens`, `history`, `status`).
    pub json: bool,
    /// Never hand the request to an already running instance.
    pub standalone: bool,
    /// Suppress the "Krab is running" toast when starting the daemon.
    pub quiet: bool,
    /// Print startup timings to stderr.
    pub trace: bool,
    /// Testing aid: close the overlay automatically after this many ms.
    pub exit_after_ms: Option<u64>,
    /// `--update` started automatically: no output, no restart prompts.
    pub background: bool,
    /// Started from the jump list, which first has to fade out.
    pub from_menu: bool,
    /// This daemon replaces one that just installed an update.
    pub updated: bool,
    /// This daemon was just installed as an application.
    pub installed: bool,
    /// This daemon replaces one that crashed.
    pub restarted: bool,
}

impl Args {
    /// Whether this invocation captures/records directly without opening the overlay.
    pub fn is_headless(&self) -> bool {
        self.now
            || self.window.is_some()
            || self.screen.is_some()
            || self.region.is_some()
            || self.duration.is_some()
    }
}

pub const HELP: &str = "\
Krab - a lightweight snipping tool that opens in milliseconds

Examples:
    krab -n                    capture the current screen now
    krab -n -a -o app.png      save the active window
    krab record --duration 10s -o clip.mp4  # record for ten seconds

Usage:
    krab [MODE] [OPTIONS]      take a snip
    krab timed [TIME] [OPTS]   take an auto-deleting snip (default lifetime or TIME)
    krab record [OPTIONS]      record the screen or a specific window/screen/region
    krab windows [--json]      list open windows (ID, size, position, title)
    krab screens [--json]      list connected screens/monitors
    krab history [clear]       list recent captures or clear history
    krab status [--json]       show daemon status and current settings
    krab expire                immediately delete/clear all pending timed snips
    krab lifetime [SUBCMD]     view or configure auto-delete settings
    krab draw                  toggle drawing on the live screen (Windows)
    krab daemon                run in the background (tray icon + global hotkey)

Modes:
    rect          drag a rectangle (default)
    window        click a window
    full          the whole screen
    freeform      draw any shape

Direct capture and recording:
    -w, --window <TITLE|ID>    capture/record a specific window directly (no overlay)
    -s, --screen <IDX|NAME>    capture/record a specific screen (0, 1, primary, name)
        --region <X,Y,W,H>     capture/record an exact rectangle (or WxH+X+Y)
    -n, --now                  capture immediately without the overlay
        --duration <TIME>      record for TIME (e.g. 10s, 1m) and stop automatically
        --fps <N>              recording frame rate (1-60)
        --audio <SRC>          recording sound: off | system | mic | both
        --format <FMT>         output format: png | jpg | bmp | gif | mp4
        --upload               upload captured image to tmpfiles.org and print URL
        --json                 machine-readable JSON output

Options:
    -a, --active               start with the active window selected
    -d, --delay <SECONDS>      wait before capturing (menus, hover states...)
    -l, --lifetime <TIME>      auto-delete the capture after TIME (e.g. 30, 5m, 0=off)
        --delete-file          delete the saved file when the lifetime expires
        --keep-file            keep the saved file when the lifetime expires
        --clear-clipboard      remove from clipboard when the lifetime expires
        --keep-clipboard       keep on clipboard when the lifetime expires
    -r, --record               record the screen instead of taking a picture
    -t, --text                 copy the text in the selected area (OCR; prints in CLI)
        --scroll               scroll the selected area and stitch one tall image
    -c, --copy                 copy as soon as the area is selected
    -e, --edit                 always open the markup tools after selecting
    -o, --output <FILE>        also save the result to FILE (png, jpg, bmp, gif, mp4)
        --standalone           do not reuse the background instance

Auto-delete settings (`krab lifetime`):
    krab lifetime                      show current auto-delete settings
    krab lifetime set <TIME>           set default lifetime (e.g. 30s, 2m, 1h)
    krab lifetime default <on|off>     auto-delete every snip by default
    krab lifetime file <on|off>        delete saved file when expired
    krab lifetime clipboard <on|off>   remove from clipboard when expired

Background and installation:
        --daemon               start it
        --quit                 stop it
        --autostart <on|off>   start Krab when you log in
        --settings             open the settings window
        --config               open the configuration file
        --update               install the newest version now
        --install              install Krab as an app (and add `krab` to PATH)
        --uninstall            remove the installed app

Output and help:
        --color, --no-color    enable or disable terminal colors
    -h, --help                 show this help
    -V, --version              show the version
";

/// Parse `x,y,w,h` or `WxH+X+Y` (with optional negative offsets) into a [`RectI`].
pub fn parse_region(s: &str) -> Result<RectI, String> {
    let s = s.trim();
    if s.contains(',') {
        let parts: Vec<&str> = s.split(',').collect();
        if parts.len() != 4 {
            return Err(format!("--region expects x,y,w,h or WxH+X+Y, got '{s}'"));
        }
        let n = |i: usize| {
            parts[i]
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("--region has invalid number '{}'", parts[i]))
        };
        let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
        if w <= 0 || h <= 0 {
            return Err("--region width and height must be positive".into());
        }
        return Ok(RectI::new(x, y, w, h));
    }
    // WxH+X+Y form (e.g. 800x600+100+200 or 800x600-100+50)
    let lower = s.to_ascii_lowercase();
    let (w_str, rest) = lower
        .split_once('x')
        .ok_or_else(|| format!("--region expects x,y,w,h or WxH+X+Y, got '{s}'"))?;
    let w: i32 = w_str
        .parse()
        .map_err(|_| format!("--region has invalid width '{w_str}'"))?;
    let sign1 = rest
        .find(['+', '-'])
        .ok_or_else(|| format!("--region expects x,y,w,h or WxH+X+Y, got '{s}'"))?;
    let h: i32 = rest[..sign1]
        .parse()
        .map_err(|_| format!("--region has invalid height '{}'", &rest[..sign1]))?;
    let coords = &rest[sign1..];
    let sign2 = coords[1..]
        .find(['+', '-'])
        .map(|i| i + 1)
        .ok_or_else(|| format!("--region expects x,y,w,h or WxH+X+Y, got '{s}'"))?;
    let x: i32 = coords[..sign2]
        .parse()
        .map_err(|_| format!("--region has invalid x '{}'", &coords[..sign2]))?;
    let y: i32 = coords[sign2..]
        .parse()
        .map_err(|_| format!("--region has invalid y '{}'", &coords[sign2..]))?;
    if w <= 0 || h <= 0 {
        return Err("--region width and height must be positive".into());
    }
    Ok(RectI::new(x, y, w, h))
}

fn parse_bool(flag: &str, v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        _ => Err(format!("{flag} expects on or off, got '{v}'")),
    }
}

pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut req = Request::default();
    let mut command: Option<Command> = None;
    let mut out = Args {
        command: Command::Help,
        output: None,
        now: false,
        window: None,
        screen: None,
        region: None,
        duration: None,
        fps: None,
        audio: None,
        format: None,
        upload: false,
        json: false,
        standalone: false,
        quiet: false,
        trace: false,
        exit_after_ms: None,
        background: false,
        from_menu: false,
        updated: false,
        installed: false,
        restarted: false,
    };
    let mut it = args.into_iter().peekable();
    let value = |it: &mut std::iter::Peekable<I::IntoIter>, flag: &str| -> Result<String, String> {
        it.next().ok_or_else(|| format!("{flag} needs a value"))
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" | "help" => return Ok(out),
            "-V" | "--version" | "version" => command = Some(Command::Version),
            "--daemon" | "daemon" | "--tray" | "tray" => command = Some(Command::Daemon),
            "--quit" | "quit" => command = Some(Command::Quit),
            "--config" | "config" => command = Some(Command::OpenConfig),
            "--settings" | "settings" => command = Some(Command::Settings),
            "--draw" | "draw" => command = Some(Command::Draw),
            "--expire" | "expire" => command = Some(Command::Expire),
            "--windows" | "windows" => command = Some(Command::Windows),
            "--screens" | "screens" | "--monitors" | "monitors" => command = Some(Command::Screens),
            "--status" | "status" => command = Some(Command::Status),
            "--history" | "history" => {
                let clear = if it.peek().is_some_and(|s| s.eq_ignore_ascii_case("clear")) {
                    it.next();
                    true
                } else {
                    false
                };
                command = Some(Command::History { clear });
            }
            "lifetime" => {
                let sub = match it.next_if(|v| !v.starts_with('-')).as_deref() {
                    None | Some("show") | Some("status") => LifetimeCmd::Show,
                    Some("set") => {
                        let v = value(&mut it, "lifetime set")?;
                        let secs = crate::lifetime::parse_positive(&v).ok_or_else(|| {
                            format!(
                                "lifetime set expects a positive duration (e.g. 30s, 2m), got '{v}'"
                            )
                        })?;
                        LifetimeCmd::Set(secs)
                    }
                    Some("default") => {
                        let v = value(&mut it, "lifetime default")?;
                        LifetimeCmd::Default(parse_bool("lifetime default", &v)?)
                    }
                    Some("file") => {
                        let v = value(&mut it, "lifetime file")?;
                        LifetimeCmd::File(parse_bool("lifetime file", &v)?)
                    }
                    Some("clipboard") => {
                        let v = value(&mut it, "lifetime clipboard")?;
                        LifetimeCmd::Clipboard(parse_bool("lifetime clipboard", &v)?)
                    }
                    Some("expire") => {
                        command = Some(Command::Expire);
                        continue;
                    }
                    Some(other) => {
                        return Err(format!(
                            "unknown lifetime subcommand '{other}' (use show, set, default, file, or clipboard)"
                        ));
                    }
                };
                command = Some(Command::Lifetime(sub));
            }
            "--update" | "update" => command = Some(Command::Update),
            "--background" => out.background = true,
            "--from-menu" => out.from_menu = true,
            "--updated" => out.updated = true,
            "--installed" => out.installed = true,
            "--restarted" => out.restarted = true,
            "--install" | "install" => command = Some(Command::Install),
            "--uninstall" | "uninstall" => command = Some(Command::Uninstall),
            "--autostart" => {
                let v = value(&mut it, "--autostart")?;
                command = Some(Command::Autostart(parse_bool("--autostart", &v)?));
            }
            "--hold-clipboard" => {
                let kind = value(&mut it, "--hold-clipboard")?;
                let path = PathBuf::from(value(&mut it, "--hold-clipboard")?);
                command = Some(Command::HoldClipboard { kind, path });
            }
            "-m" | "--mode" => {
                let v = value(&mut it, "--mode")?;
                req.mode = Some(Mode::parse(&v).ok_or_else(|| format!("unknown mode '{v}'"))?);
            }
            "-d" | "--delay" => {
                let v = value(&mut it, "--delay")?;
                req.delay = v
                    .parse::<u32>()
                    .map_err(|_| format!("--delay expects seconds, got '{v}'"))?
                    .min(3600);
            }
            "--timed" | "timed" => {
                req.timed = true;
                if let Some(next) = it.peek() {
                    if !next.starts_with('-') && Mode::parse(next).is_none() {
                        if let Some(secs) = crate::lifetime::parse_positive(next) {
                            req.lifetime = Some(secs);
                            it.next();
                        }
                    }
                }
            }
            "-l" | "--lifetime" | "--ttl" => {
                let v = value(&mut it, "--lifetime")?;
                let secs = crate::lifetime::parse_duration(&v).ok_or_else(|| {
                    format!("--lifetime expects a duration (e.g. 30, 5m, 0), got '{v}'")
                })?;
                req.lifetime = Some(secs);
            }
            "--delete-file" => req.delete_file = Some(true),
            "--keep-file" => req.delete_file = Some(false),
            "--clear-clipboard" => req.clear_clipboard = Some(true),
            "--keep-clipboard" => req.clear_clipboard = Some(false),
            "-r" | "--record" | "record" => req.kind = Kind::Record,
            "-t" | "--text" | "text" => req.text = true,
            "--scroll" | "scroll" => req.scroll = true,
            "-a" | "--active" => req.active = true,
            "-c" | "--copy" => req.quick = Some(true),
            "-e" | "--edit" => req.quick = Some(false),
            "-o" | "--output" => out.output = Some(PathBuf::from(value(&mut it, "--output")?)),
            "-w" | "--window" => out.window = Some(value(&mut it, "--window")?),
            "-s" | "--screen" | "--monitor" => out.screen = Some(value(&mut it, "--screen")?),
            "--region" => out.region = Some(parse_region(&value(&mut it, "--region")?)?),
            "--duration" => {
                let v = value(&mut it, "--duration")?;
                let secs = crate::lifetime::parse_positive(&v).ok_or_else(|| {
                    format!("--duration expects a positive time (e.g. 10s, 1m), got '{v}'")
                })?;
                out.duration = Some(secs);
                req.kind = Kind::Record;
            }
            "--fps" => {
                let v = value(&mut it, "--fps")?;
                let n = v
                    .parse::<u32>()
                    .map_err(|_| format!("--fps expects a number (1-60), got '{v}'"))?;
                if !(1..=60).contains(&n) {
                    return Err("--fps must be between 1 and 60".into());
                }
                out.fps = Some(n);
            }
            "--audio" => {
                let v = value(&mut it, "--audio")?;
                let low = v.to_ascii_lowercase();
                if !matches!(low.as_str(), "off" | "system" | "mic" | "both") {
                    return Err(format!(
                        "--audio expects off, system, mic, or both, got '{v}'"
                    ));
                }
                out.audio = Some(low);
            }
            "--format" => {
                let v = value(&mut it, "--format")?;
                let low = v.to_ascii_lowercase();
                if !matches!(low.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "mp4") {
                    return Err(format!(
                        "--format expects png, jpg, bmp, gif, or mp4, got '{v}'"
                    ));
                }
                out.format = Some(if low == "jpeg" { "jpg".into() } else { low });
            }
            "--upload" => out.upload = true,
            "--color" | "--no-color" => {}
            "--json" => out.json = true,
            "-n" | "-now" | "--now" | "now" => out.now = true,
            "--standalone" => out.standalone = true,
            "--quiet" => out.quiet = true,
            "--trace" => out.trace = true,
            "--exit-after-ms" => {
                let v = value(&mut it, "--exit-after-ms")?;
                out.exit_after_ms = Some(
                    v.parse()
                        .map_err(|_| "--exit-after-ms expects a number".to_string())?,
                );
            }
            other => match Mode::parse(other) {
                Some(m) if !other.starts_with('-') => req.mode = Some(m),
                _ => return Err(format!("unknown argument '{other}' (try krab --help)")),
            },
        }
    }
    if req.active {
        req.mode = Some(Mode::Window);
    } else if out.now {
        req.mode = Some(Mode::Fullscreen);
    }
    if req.kind == Kind::Record && req.mode == Some(Mode::Freeform) {
        return Err("freeform areas cannot be recorded".into());
    }
    out.command = command.unwrap_or(Command::Snip(req));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(s.split_whitespace().map(String::from))
    }

    fn snip(s: &str) -> Request {
        match p(s).unwrap().command {
            Command::Snip(r) => r,
            other => panic!("expected snip, got {other:?}"),
        }
    }

    #[test]
    fn no_arguments_means_default_snip() {
        assert_eq!(snip(""), Request::default());
    }

    #[test]
    fn modes_and_flags_combine() {
        let r = snip("window --delay 5 --lifetime 2m --copy");
        assert_eq!(
            (r.mode, r.delay, r.lifetime, r.quick),
            (Some(Mode::Window), 5, Some(120), Some(true))
        );
        let r = snip("-l 0");
        assert_eq!(r.lifetime, Some(0));
        let r = snip("-m full -r");
        assert_eq!((r.mode, r.kind), (Some(Mode::Fullscreen), Kind::Record));
        let a = p("rect -o shot.png --standalone").unwrap();
        assert_eq!(a.output, Some(PathBuf::from("shot.png")));
        assert!(a.standalone);
    }

    #[test]
    fn now_implies_fullscreen() {
        assert_eq!(snip("--now").mode, Some(Mode::Fullscreen));
        assert!(p("--now").unwrap().now);
        for alias in ["-n", "-now", "now"] {
            assert_eq!(p(alias), p("--now"));
            assert_eq!(
                p(&format!("{alias} -a -o shot.png")),
                p("--now -a -o shot.png")
            );
        }
        assert_eq!(p("status --no-color"), p("--color status"));
        assert_eq!(p("lifetime --no-color"), p("lifetime"));
    }

    #[test]
    fn active_snips_a_window_with_or_without_the_overlay() {
        let r = snip("--active");
        assert!(r.active);
        assert_eq!(r.mode, Some(Mode::Window));
        let r = snip("--now -a");
        assert!(r.active);
        assert_eq!(r.mode, Some(Mode::Window));
    }

    #[test]
    fn subcommands() {
        assert_eq!(p("help install").unwrap().command, Command::Help);
        assert_eq!(p("lifetime --help").unwrap().command, Command::Help);
        assert_eq!(p("--daemon").unwrap().command, Command::Daemon);
        assert_eq!(p("--quit").unwrap().command, Command::Quit);
        assert_eq!(
            p("--autostart on").unwrap().command,
            Command::Autostart(true)
        );
        assert_eq!(
            p("--autostart off").unwrap().command,
            Command::Autostart(false)
        );
        assert_eq!(p("-V").unwrap().command, Command::Version);
        assert_eq!(p("--update").unwrap().command, Command::Update);
        assert_eq!(p("--settings").unwrap().command, Command::Settings);
        assert_eq!(p("--draw").unwrap().command, Command::Draw);
        assert_eq!(p("expire").unwrap().command, Command::Expire);
        assert_eq!(p("windows").unwrap().command, Command::Windows);
        assert!(p("windows --json").unwrap().json);
        assert_eq!(p("screens").unwrap().command, Command::Screens);
        assert_eq!(p("monitors").unwrap().command, Command::Screens);
        assert_eq!(p("status").unwrap().command, Command::Status);
        assert_eq!(
            p("history").unwrap().command,
            Command::History { clear: false }
        );
        assert_eq!(
            p("history clear").unwrap().command,
            Command::History { clear: true }
        );
        assert_eq!(
            p("lifetime").unwrap().command,
            Command::Lifetime(LifetimeCmd::Show)
        );
        assert_eq!(
            p("lifetime set 45s").unwrap().command,
            Command::Lifetime(LifetimeCmd::Set(45))
        );
        assert_eq!(
            p("lifetime default on").unwrap().command,
            Command::Lifetime(LifetimeCmd::Default(true))
        );
        assert_eq!(
            p("lifetime file off").unwrap().command,
            Command::Lifetime(LifetimeCmd::File(false))
        );
        assert_eq!(
            p("lifetime clipboard on").unwrap().command,
            Command::Lifetime(LifetimeCmd::Clipboard(true))
        );
        let a = p("--daemon --updated").unwrap();
        assert!(a.updated && a.command == Command::Daemon);
    }

    #[test]
    fn timed_command_and_overrides_parse() {
        let r = snip("timed");
        assert!(r.timed && r.lifetime.is_none());

        let r = snip("timed 45s --keep-file --clear-clipboard");
        assert_eq!(
            (r.timed, r.lifetime, r.delete_file, r.clear_clipboard),
            (true, Some(45), Some(false), Some(true))
        );

        let r = snip("timed window -c");
        assert_eq!(
            (r.timed, r.lifetime, r.mode, r.quick),
            (true, None, Some(Mode::Window), Some(true))
        );

        let r = snip("timed 2m --delete-file --keep-clipboard");
        assert_eq!(
            (r.lifetime, r.delete_file, r.clear_clipboard),
            (Some(120), Some(true), Some(false))
        );
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(p("--delay").is_err());
        assert!(p("--delay soon").is_err());
        assert!(p("--mode sideways").is_err());
        assert!(p("--frobnicate").is_err());
        assert!(p("--autostart maybe").is_err());
        assert!(p("freeform --record").is_err());
        assert!(p("lifetime set 0").is_err());
        assert!(p("lifetime bogus").is_err());
        assert!(p("--region 10,20,0,50").is_err());
        assert!(p("--fps 999").is_err());
        assert!(p("--audio stereo").is_err());
        assert!(p("--format webp").is_err());
    }

    #[test]
    fn targeted_capture_and_recording_flags_parse() {
        let a = p("--window Firefox --lifetime 30s --upload").unwrap();
        assert_eq!(a.window.as_deref(), Some("Firefox"));
        assert!(a.upload && a.is_headless());

        let a = p("record --screen 1 --duration 15s --fps 60 --audio system --format mp4").unwrap();
        assert_eq!(a.screen.as_deref(), Some("1"));
        assert_eq!(a.duration, Some(15));
        assert_eq!(a.fps, Some(60));
        assert_eq!(a.audio.as_deref(), Some("system"));
        assert_eq!(a.format.as_deref(), Some("mp4"));
        assert!(a.is_headless());

        let a = p("--region 100,200,800,600").unwrap();
        assert_eq!(a.region, Some(RectI::new(100, 200, 800, 600)));

        let a = p("--region 800x600+100-50").unwrap();
        assert_eq!(a.region, Some(RectI::new(100, -50, 800, 600)));
    }
}
