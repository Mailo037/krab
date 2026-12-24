// A GUI-subsystem binary: no console window flashes up when Krab is launched
// from a hotkey or the Start menu.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod terminal;
use terminal as term;

use krab::app::{self, Launch, UserEvent};
use krab::cli::{self, Args, Command, LifetimeCmd};
use krab::config::Config;
use krab::install;
use krab::ipc::{self, Message, Request};
use krab::output::{self, Image};
use krab::update::{self, Outcome};
use krab::{capture, platform, trace};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

/// When the background instance started, if it restarts after a crash.
static RESTART: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn main() -> ExitCode {
    trace::init();
    term::init();
    platform::init_process();

    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            platform::attach_console();
            term::error(&e);
            return ExitCode::from(2);
        }
    };
    if args.trace {
        platform::attach_console();
        trace::enable();
    }
    trace::mark("started");
    // Started by double-click / from a file manager, without arguments.
    let plain_launch = std::env::args_os().len() == 1;

    let result = match args.command.clone() {
        Command::Help => {
            platform::attach_console();
            term::help(cli::HELP);
            Ok(())
        }
        Command::Version => {
            platform::attach_console();
            term::line(term::title(concat!("krab ", env!("CARGO_PKG_VERSION"))));
            Ok(())
        }
        Command::HoldClipboard { kind, path } => hold_clipboard(&kind, &path),
        Command::Quit => {
            platform::attach_console();
            // It may have to ask about unsaved changes.
            platform::allow_foreground_handoff();
            match ipc::send(&Message::Quit) {
                Ok(()) => term::line(term::state(true, "Krab stopped.")),
                Err(_) => term::line(term::state(false, "Krab is not running in the background.")),
            }
            Ok(())
        }
        Command::OpenConfig => {
            platform::attach_console();
            Config::ensure_file()
                .map_err(|e| e.to_string())
                .map(|path| {
                    term::result("Config:", path.display());
                    output::open_path(&path);
                })
        }
        Command::Autostart(on) => {
            platform::attach_console();
            platform::autostart::set(on)
                .map_err(|e| e.to_string())
                .map(|()| {
                    println!("Start with system: {}", if on { "on" } else { "off" });
                })
        }
        Command::Update => run_update(&args),
        Command::Install => {
            platform::attach_console();
            install_and_start().map(|exe| {
                term::line(format_args!(
                    "{} {}",
                    term::state(true, "Installed to"),
                    exe.display()
                ))
            })
        }
        Command::Uninstall => uninstall_app(),
        Command::Daemon => {
            if args.updated || args.restarted {
                // The instance that installed the update (or crashed) is
                // shutting down; wait until it has let go of the
                // single-instance socket.
                let deadline = std::time::Instant::now() + Duration::from_secs(15);
                while ipc::send(&Message::Ping).is_ok() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            if ipc::send(&Message::Ping).is_ok() {
                platform::attach_console();
                term::line(term::state(
                    true,
                    "Krab is already running in the background.",
                ));
                Ok(())
            } else {
                run_app(
                    Config::load(),
                    Launch {
                        daemon: true,
                        pending_capture: None,
                        initial: None,
                        output: None,
                        quiet: args.quiet || args.restarted,
                        updated: args.updated,
                        installed: args.installed,
                        open_settings: false,
                        draw: false,
                        exit_after: args.exit_after_ms.map(Duration::from_millis),
                    },
                )
            }
        }
        Command::Settings => {
            platform::allow_foreground_handoff();
            if ipc::send(&Message::Settings).is_ok() {
                Ok(())
            } else {
                run_app(
                    Config::load(),
                    Launch {
                        daemon: true,
                        pending_capture: None,
                        initial: None,
                        output: None,
                        quiet: true,
                        updated: false,
                        installed: false,
                        open_settings: true,
                        draw: false,
                        exit_after: None,
                    },
                )
            }
        }
        Command::Draw if !platform::DRAWS_ON_SCREEN => {
            Err("drawing on the live screen works on Windows only".into())
        }
        Command::Draw => {
            platform::allow_foreground_handoff();
            if !args.standalone && ipc::send(&Message::Draw).is_ok() {
                Ok(())
            } else {
                let cfg = Config::load();
                let stay = cfg.run_in_background && !args.standalone;
                run_app(
                    cfg,
                    Launch {
                        daemon: stay,
                        pending_capture: None,
                        initial: None,
                        output: None,
                        quiet: true,
                        updated: false,
                        installed: false,
                        open_settings: false,
                        draw: true,
                        exit_after: None,
                    },
                )
            }
        }
        Command::Expire => {
            platform::attach_console();
            match ipc::send(&Message::Expire) {
                Ok(()) => term::line(term::state(true, "Expired all pending timed snips.")),
                Err(_) => term::line(term::state(false, "Krab is not running in the background.")),
            }
            Ok(())
        }
        Command::Lifetime(sub) => run_lifetime_cmd(sub),
        Command::Windows => run_windows(args.json),
        Command::Screens => run_screens(args.json),
        Command::History { clear } => run_history(clear, args.json),
        Command::Status => run_status(args.json),
        Command::Snip(req) => {
            // The downloaded program installs itself on its first plain launch.
            if plain_launch && install::should_install() {
                match install_and_start() {
                    Ok(_) => {
                        trace::flush();
                        return ExitCode::SUCCESS;
                    }
                    Err(e) => eprintln!("krab: could not install: {e}"),
                }
            }
            snip(&args, req)
        }
    };

    trace::flush();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            platform::attach_console();
            term::error(&e);
            ExitCode::FAILURE
        }
    }
}

fn snip(args: &Args, req: Request) -> Result<(), String> {
    if args.is_headless() {
        return capture_now(args, &req);
    }
    if args.from_menu {
        // Keep the closing menu out of the picture.
        std::thread::sleep(Duration::from_millis(220));
    }
    // If Krab already runs in the background, let it do the work: its
    // process is warm, so this path is the fastest of all.
    let handoff = !args.standalone && args.output.is_none() && args.exit_after_ms.is_none();
    if handoff {
        platform::allow_foreground_handoff();
        if ipc::send(&Message::Snip(req.clone())).is_ok() {
            trace::mark("handed to the running instance");
            return Ok(());
        }
    }

    // Cold start: grab the screen on a worker thread right away, while the
    // main thread loads the config and brings up the event loop in parallel.
    let (pending_capture, initial) = if req.delay == 0 {
        let (tx, rx) = mpsc::channel();
        let req = req.clone();
        std::thread::spawn(move || {
            let mut result = capture::capture_all(req.active);
            trace::mark("screen captured");
            // The main thread loads the config too; this copy only decides
            // whether to render the covered windows before the overlay is up.
            if req.kind == krab::overlay::Kind::Snip && Config::load().precapture_windows {
                result = result.map(capture::Capture::precapture);
            }
            if let Ok(proxy) = rx.recv() {
                let proxy: winit::event_loop::EventLoopProxy<UserEvent> = proxy;
                let _ = proxy.send_event(UserEvent::Captured(Box::new(result), req));
            }
        });
        (Some(tx), None)
    } else {
        (None, Some(req))
    };

    let cfg = Config::load();
    // An interactive snip with nothing running in the background becomes the
    // background instance, so Krab shows up in the tray and the shortcuts work.
    let stay = cfg.run_in_background
        && !args.standalone
        && args.output.is_none()
        && args.exit_after_ms.is_none();
    let auto_update = cfg.auto_update;
    run_app(
        cfg,
        Launch {
            daemon: stay,
            pending_capture,
            initial,
            output: args.output.clone(),
            quiet: true,
            updated: false,
            installed: false,
            open_settings: false,
            draw: false,
            exit_after: args.exit_after_ms.map(Duration::from_millis),
        },
    )?;
    // Without a background instance nobody else looks for updates. The check
    // runs in its own process once a day, after the snip is done.
    if !stay && args.exit_after_ms.is_none() && update::due() && auto_update {
        update::mark_checked();
        update::spawn_background_check();
    }
    Ok(())
}

/// Stop a running background instance and wait until it is gone.
fn stop_daemon() {
    if ipc::send(&Message::Quit).is_ok() {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while ipc::send(&Message::Ping).is_ok() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Install this program as an app and start the installed copy.
fn install_and_start() -> Result<std::path::PathBuf, String> {
    stop_daemon();
    let exe = install::install()?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["--daemon", "--installed"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    platform::hide_console(&mut cmd);
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(exe)
}

/// `krab --uninstall`, also what Settings > Apps runs on Windows.
fn uninstall_app() -> Result<(), String> {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    let answer = MessageDialog::new()
        .set_title("Uninstall Krab")
        .set_description(
            "Remove Krab from this computer?\n\nYour settings and screenshots are kept.",
        )
        .set_level(MessageLevel::Info)
        .set_buttons(MessageButtons::YesNo)
        .show();
    if answer != MessageDialogResult::Yes {
        return Ok(());
    }
    stop_daemon();
    let result = install::uninstall();
    let (level, text) = match &result {
        Ok(()) => (MessageLevel::Info, "Krab was removed.".to_string()),
        Err(e) => (
            MessageLevel::Error,
            format!("Krab could not be removed completely:\n{e}"),
        ),
    };
    MessageDialog::new()
        .set_title("Uninstall Krab")
        .set_description(text)
        .set_level(level)
        .set_buttons(MessageButtons::Ok)
        .show();
    result
}

/// Run the event loop; if it stopped to make way for an update, start the
/// new version as the background instance.
fn run_app(cfg: Config, launch: Launch) -> Result<(), String> {
    if launch.daemon {
        #[cfg(windows)]
        platform::release_launcher();
        restart_after_crash(cfg.restart_on_crash);
    }
    app::run(cfg, launch)?;
    match update::restart_requested() {
        Some(exe) => update::spawn_daemon(&exe),
        None => Ok(()),
    }
}

/// Keep the background instance running: if it ever crashes, note why in
/// `crash.log` next to the history and start a new background instance.
/// A crash in the first half minute is not restarted, so a Krab that cannot
/// start does not try again and again.
fn restart_after_crash(enabled: bool) {
    if enabled {
        let _ = RESTART.set(std::time::Instant::now());
        #[cfg(windows)]
        catch_native_crashes();
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_crash_log(info);
        restart_crashed();
        default(info);
    }));
}

/// Start a new background instance in place of this crashing one.
fn restart_crashed() {
    if RESTART
        .get()
        .is_none_or(|started| started.elapsed() < Duration::from_secs(30))
    {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["--daemon", "--restarted"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        platform::hide_console(&mut cmd);
        let _ = cmd.spawn();
    }
}

/// Windows exceptions such as access violations never become Rust panics, so
/// the panic hook does not see them.
#[cfg(windows)]
fn catch_native_crashes() {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SetUnhandledExceptionFilter, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn handler(_info: *const EXCEPTION_POINTERS) -> i32 {
        restart_crashed();
        // Windows goes on with its own crash reporting.
        EXCEPTION_CONTINUE_SEARCH
    }
    unsafe {
        SetUnhandledExceptionFilter(Some(handler));
    }
}

fn write_crash_log(info: &std::panic::PanicHookInfo) {
    use std::io::Write;
    let Some(dir) = dirs::cache_dir().map(|d| d.join("krab")) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("crash.log");
    // Keep the file small: start over once it passes 64 KB.
    let append = std::fs::metadata(&path).is_ok_and(|m| m.len() < 64 * 1024);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(&path);
    if let Ok(mut f) = file {
        let _ = writeln!(
            f,
            "{} krab {}: {info}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            env!("CARGO_PKG_VERSION"),
        );
    }
}

/// `krab --update`, typed by the user or started by [`snip`].
fn run_update(args: &Args) -> Result<(), String> {
    if args.background {
        update::cleanup();
        // A failed automatic check is retried tomorrow; nothing to report.
        if let Ok(Outcome::Updated { exe, .. }) = update::check_and_install() {
            // A background instance that started in the meantime keeps
            // running the old version until it restarts; ask it to.
            restart_running_daemon(&exe);
        }
        return Ok(());
    }
    platform::attach_console();
    println!("Checking for updates...");
    update::mark_checked();
    match update::check_and_install()? {
        Outcome::UpToDate(v) => term::line(term::state(
            true,
            &format!("Krab {v} is the newest version."),
        )),
        Outcome::Updated { from, to, exe } => {
            term::line(term::state(true, &format!("Updated Krab {from} -> {to}.")));
            if restart_running_daemon(&exe) {
                println!("A running Krab from this location restarts into the new version.");
            }
        }
    }
    Ok(())
}

/// Tell a running background instance that `exe` was updated. It restarts
/// into the new version only if it runs from that same file - a Krab that
/// was started from somewhere else is left alone.
fn restart_running_daemon(exe: &std::path::Path) -> bool {
    ipc::send(&Message::Updated(exe.display().to_string())).is_ok()
}

/// Headless capture or recording (`--now`, `--window`, `--screen`, `--region`, `--duration`).
fn capture_now(args: &Args, req: &Request) -> Result<(), String> {
    let mut cfg = Config::load();
    if let Some(fmt) = &args.format {
        if fmt == "mp4" || fmt == "gif" {
            cfg.record_format = fmt.clone();
        }
        if fmt != "mp4" {
            cfg.file_format = fmt.clone();
        }
    }
    if req.delay > 0 {
        std::thread::sleep(Duration::from_secs(req.delay as u64));
    }
    if req.kind == krab::overlay::Kind::Record {
        return record_headless(args, req, &cfg);
    }

    let cap = capture::capture_all(req.active)?;
    let img = if let Some(query) = &args.window {
        let win = capture::find_window(&cap.windows, query)
            .ok_or_else(|| format!("no window matching '{query}' (try `krab windows`)"))?;
        let id = win.id;
        window_image(cap, id, &cfg)?
    } else if req.active {
        let id = cap.active.ok_or("no active window found")?;
        window_image(cap, id, &cfg)?
    } else {
        let shot = pick_shot(&cap, args.screen.as_deref())?;
        if let Some(region) = args.region {
            crop_shot(shot, region)?
        } else {
            Image {
                w: shot.w,
                h: shot.h,
                rgba: krab::gfx::argb_to_rgba(&shot.px),
            }
        }
    };

    if req.text {
        let text = krab::ocr::extract_text(&img)?;
        if !text.trim().is_empty() {
            let _ = output::copy_text(&text);
        }
        platform::attach_console();
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({ "text": text }))
                    .unwrap_or_default()
            );
        } else {
            println!("{text}");
        }
        return Ok(());
    }

    if args.upload {
        let saved = match &args.output {
            Some(path) => Some(img.save(path, cfg.jpeg_quality).map(|_| path.clone())?),
            None => None,
        };
        let url = krab::upload::upload(&img)?;
        let _ = output::copy_text(&url);
        platform::attach_console();
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "url": url,
                    "path": saved.as_ref().map(|p| p.display().to_string()),
                }))
                .unwrap_or_default()
            );
        } else {
            term::result("Uploaded:", url);
        }
        return Ok(());
    }

    let token = if cfg.copy_to_clipboard {
        Some(output::copy_image_tracked(&img)?)
    } else {
        None
    };
    let saved = match &args.output {
        Some(path) => Some(img.save(path, cfg.jpeg_quality).map(|_| path.clone())?),
        None if cfg.auto_save => Some(output::auto_save(&img, &cfg)?),
        None => None,
    };
    platform::attach_console();
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": saved.as_ref().map(|p| p.display().to_string()),
                "width": img.w,
                "height": img.h,
                "copied": token.is_some(),
            }))
            .unwrap_or_default()
        );
    } else if let Some(path) = &saved {
        term::result("Saved:", path.display());
    } else if token.is_some() && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        term::line(term::state(true, "Copied to clipboard."));
    }
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let lifetime = match req.lifetime {
        Some(0) => None,
        Some(n) => Some(n),
        None if req.timed || cfg.lifetime_default => Some(cfg.lifetime_seconds),
        None => None,
    };
    if let Some(secs) = lifetime {
        let delete_file = req.delete_file.unwrap_or(cfg.lifetime_delete_file);
        let clear_clipboard = req.clear_clipboard.unwrap_or(cfg.lifetime_clear_clipboard);
        if delete_file || clear_clipboard {
            std::thread::sleep(Duration::from_secs(secs as u64));
            krab::lifetime::Expiring::new(0, saved, token, delete_file, clear_clipboard).expire();
        }
    }
    Ok(())
}

fn pick_shot<'a>(
    cap: &'a capture::Capture,
    screen: Option<&str>,
) -> Result<&'a capture::Shot, String> {
    if let Some(q) = screen {
        return capture::find_screen(&cap.shots, q)
            .map(|(_, s)| s)
            .ok_or_else(|| format!("no screen matching '{q}' (try `krab screens`)"));
    }
    let cursor = cap.cursor;
    cap.shots
        .iter()
        .find(|s| cursor.is_some_and(|(x, y)| s.native.contains(x, y)))
        .or_else(|| cap.shots.iter().find(|s| s.primary))
        .or(cap.shots.first())
        .ok_or_else(|| "no monitors found".into())
}

fn crop_shot(shot: &capture::Shot, region: krab::geom::RectI) -> Result<Image, String> {
    let bounds = krab::geom::RectI::new(0, 0, shot.w as i32, shot.h as i32);
    let r = region.intersect(&bounds);
    if r.w <= 0 || r.h <= 0 {
        return Err(format!(
            "region {},{},{}x{} is outside the {}x{} screen",
            region.x, region.y, region.w, region.h, shot.w, shot.h
        ));
    }
    let mut sub = Vec::with_capacity((r.w * r.h) as usize);
    for y in r.y..r.bottom() {
        let row = y as usize * shot.w as usize;
        sub.extend_from_slice(&shot.px[row + r.x as usize..row + r.right() as usize]);
    }
    Ok(Image {
        w: r.w as u32,
        h: r.h as u32,
        rgba: krab::gfx::argb_to_rgba(&sub),
    })
}

fn record_headless(args: &Args, req: &Request, cfg: &Config) -> Result<(), String> {
    let cap = capture::capture_all(req.active)?;
    let (monitor_idx, monitor_native, local_rect) = if let Some(query) = &args.window {
        let win = capture::find_window(&cap.windows, query)
            .ok_or_else(|| format!("no window matching '{query}' (try `krab windows`)"))?;
        let (idx, shot) = cap
            .shots
            .iter()
            .enumerate()
            .max_by_key(|(_, s)| s.native.intersect(&win.rect).area())
            .ok_or("no monitors found")?;
        let bounds = krab::geom::RectI::new(0, 0, shot.w as i32, shot.h as i32);
        let local = shot.native_to_local(win.rect).intersect(&bounds);
        (idx, shot.native, local)
    } else if req.active {
        let id = cap.active.ok_or("no active window found")?;
        let win = cap
            .windows
            .iter()
            .find(|w| w.id == id)
            .ok_or("no active window found")?;
        let (idx, shot) = cap
            .shots
            .iter()
            .enumerate()
            .max_by_key(|(_, s)| s.native.intersect(&win.rect).area())
            .ok_or("no monitors found")?;
        let bounds = krab::geom::RectI::new(0, 0, shot.w as i32, shot.h as i32);
        let local = shot.native_to_local(win.rect).intersect(&bounds);
        (idx, shot.native, local)
    } else {
        let (idx, shot) = if let Some(q) = &args.screen {
            capture::find_screen(&cap.shots, q)
                .ok_or_else(|| format!("no screen matching '{q}' (try `krab screens`)"))?
        } else {
            let cursor = cap.cursor;
            cap.shots
                .iter()
                .enumerate()
                .find(|(_, s)| cursor.is_some_and(|(x, y)| s.native.contains(x, y)))
                .or_else(|| cap.shots.iter().enumerate().find(|(_, s)| s.primary))
                .or_else(|| cap.shots.first().map(|s| (0, s)))
                .ok_or("no monitors found")?
        };
        let bounds = krab::geom::RectI::new(0, 0, shot.w as i32, shot.h as i32);
        let local = match args.region {
            Some(r) => r.intersect(&bounds),
            None => bounds,
        };
        (idx, shot.native, local)
    };
    if local_rect.w < 2 || local_rect.h < 2 {
        return Err("recording area is empty".into());
    }

    let format = match args.format.as_deref() {
        Some(f) => krab::record::Format::parse(f),
        None => match args
            .output
            .as_ref()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
        {
            Some(ext) if ext.eq_ignore_ascii_case("gif") => krab::record::Format::Gif,
            Some(ext) if ext.eq_ignore_ascii_case("mp4") => krab::record::Format::Mp4,
            _ => krab::record::Format::parse(&cfg.record_format),
        },
    };
    let dir = args
        .output
        .as_ref()
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| cfg.video_dir());
    let settings = krab::record::Settings {
        format,
        fps: args.fps.unwrap_or(cfg.record_fps),
        dir,
        cursor: cfg.record_cursor,
        clicks: cfg.record_clicks,
        audio: args
            .audio
            .as_deref()
            .map(krab::audio::Source::parse)
            .unwrap_or_else(|| krab::audio::Source::parse(&cfg.record_audio)),
        encoder: cfg.record_encoder.clone(),
        markup: None,
    };

    platform::attach_console();
    let (tx, rx) = mpsc::channel();
    let recorder = krab::record::Recorder::start(
        monitor_idx,
        monitor_native,
        local_rect,
        settings,
        move |res| {
            let _ = tx.send(res);
        },
    );

    if let Some(secs) = args.duration {
        std::thread::sleep(Duration::from_secs(secs as u64));
        recorder.stop();
    } else {
        eprintln!("Recording... press Enter to stop.");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        recorder.stop();
    }

    let mut path = rx
        .recv()
        .map_err(|_| "recording thread ended unexpectedly".to_string())??;
    if let Some(dest) = &args.output {
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(&path, dest).is_err() {
            std::fs::copy(&path, dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            let _ = std::fs::remove_file(&path);
        }
        path = dest.clone();
    }

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": path.display().to_string(),
                "format": format.as_str(),
            }))
            .unwrap_or_default()
        );
    } else {
        term::result("Saved:", path.display());
    }
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let lifetime = match req.lifetime {
        Some(0) => None,
        Some(n) => Some(n),
        None if req.timed || cfg.lifetime_default => Some(cfg.lifetime_seconds),
        None => None,
    };
    if let Some(secs) = lifetime {
        let delete_file = req.delete_file.unwrap_or(cfg.lifetime_delete_file);
        if delete_file {
            std::thread::sleep(Duration::from_secs(secs as u64));
            krab::lifetime::Expiring::new(0, Some(path), None, true, false).expire();
        }
    }
    Ok(())
}

/// `krab windows [--json]`
fn run_windows(json: bool) -> Result<(), String> {
    platform::attach_console();
    let windows: Vec<_> = platform::list_windows()
        .into_iter()
        .filter(|w| !w.title.trim().is_empty())
        .collect();
    let active = platform::foreground_windows()
        .into_iter()
        .find(|id| windows.iter().any(|w| w.id == *id));
    if json {
        let list: Vec<_> = windows
            .iter()
            .map(|w| {
                serde_json::json!({
                    "id": w.id,
                    "title": w.title,
                    "active": active == Some(w.id),
                    "x": w.rect.x,
                    "y": w.rect.y,
                    "width": w.rect.w,
                    "height": w.rect.h,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&list).unwrap_or_default()
        );
        return Ok(());
    }
    if windows.is_empty() {
        println!("No visible windows found.");
        return Ok(());
    }
    term::line(term::title(&format!(
        "  {:<10} {:<11} {:<11} TITLE",
        "ID", "SIZE", "POS"
    )));
    for w in &windows {
        let mark = if active == Some(w.id) { "*" } else { " " };
        let size = format!("{}x{}", w.rect.w, w.rect.h);
        let pos = format!("{},{}", w.rect.x, w.rect.y);
        term::line(format_args!(
            "{} {} {size:<11} {pos:<11} {}",
            term::state(true, mark),
            term::accent(&format!("{:<10}", w.id)),
            w.title.replace(char::is_control, " ")
        ));
    }
    Ok(())
}

/// `krab screens [--json]`
fn run_screens(json: bool) -> Result<(), String> {
    platform::attach_console();
    let shots = platform::capture_monitors()?;
    if json {
        let list: Vec<_> = shots
            .iter()
            .enumerate()
            .map(|(i, s)| {
                serde_json::json!({
                    "index": i,
                    "name": s.name,
                    "primary": s.primary,
                    "x": s.native.x,
                    "y": s.native.y,
                    "width": s.w,
                    "height": s.h,
                    "scale": s.scale,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&list).unwrap_or_default()
        );
        return Ok(());
    }
    term::line(term::title(&format!(
        "  {:<5} {:<11} {:<11} {:<6} NAME",
        "IDX", "SIZE", "POS", "SCALE"
    )));
    for (i, s) in shots.iter().enumerate() {
        let mark = if s.primary { "*" } else { " " };
        let size = format!("{}x{}", s.w, s.h);
        let pos = format!("{},{}", s.native.x, s.native.y);
        println!(
            "{} {} {:<11} {:<11} {:<6} {}",
            term::state(true, mark),
            term::accent(&format!("{i:<5}")),
            size,
            pos,
            format!("{:.2}x", s.scale),
            s.name
        );
    }
    Ok(())
}

/// `krab history [clear] [--json]`
fn run_history(clear: bool, json: bool) -> Result<(), String> {
    platform::attach_console();
    if clear {
        krab::history::clear();
        if json {
            term::line(serde_json::json!({"cleared": true}));
        } else {
            term::line(term::state(true, "History cleared."));
        }
        return Ok(());
    }
    let entries = krab::history::list();
    if json {
        let list: Vec<_> = entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "time": e.time,
                    "width": e.w,
                    "height": e.h,
                    "path": e.path.display().to_string(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&list).unwrap_or_default()
        );
        return Ok(());
    }
    if entries.is_empty() {
        println!("No recent captures.");
        return Ok(());
    }
    for (i, e) in entries.iter().take(25).enumerate() {
        term::line(format_args!(
            "{} {}  {}",
            term::accent(&format!("{:>2}.", i + 1)),
            e.label(),
            e.path.display()
        ));
    }
    Ok(())
}

/// `krab status [--json]`
fn run_status(json: bool) -> Result<(), String> {
    platform::attach_console();
    let cfg = Config::load();
    let daemon = ipc::send(&Message::Ping).is_ok();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "daemon_running": daemon,
                "config_path": Config::path().display().to_string(),
                "save_dir": cfg.save_dir().display().to_string(),
                "video_dir": cfg.video_dir().display().to_string(),
                "file_format": cfg.file_format,
                "record_format": cfg.record_format,
                "auto_save": cfg.auto_save,
                "copy_to_clipboard": cfg.copy_to_clipboard,
                "lifetime_seconds": cfg.lifetime_seconds,
                "lifetime_default": cfg.lifetime_default,
                "lifetime_delete_file": cfg.lifetime_delete_file,
                "lifetime_clear_clipboard": cfg.lifetime_clear_clipboard,
                "hotkey": cfg.hotkey,
                "hotkey_timed": cfg.hotkey_timed,
                "hotkey_record": cfg.hotkey_record,
            }))
            .unwrap_or_default()
        );
        return Ok(());
    }
    let on_off = |b: bool| if b { "on" } else { "off" };
    term::line(term::title(concat!("Krab ", env!("CARGO_PKG_VERSION"))));
    term::row(
        "Daemon:",
        term::state(daemon, if daemon { "running" } else { "not running" }),
    );
    term::row("Config:", Config::path().display());
    term::row("Screenshots folder:", cfg.save_dir().display());
    term::row("Recordings folder:", cfg.video_dir().display());
    term::row(
        "Format:",
        format_args!(
            "{} (recording: {}, {} fps)",
            cfg.file_format, cfg.record_format, cfg.record_fps
        ),
    );
    term::row(
        "Auto-delete:",
        format_args!(
            "{} (default: {}, file: {}, clipboard: {})",
            krab::lifetime::format_short(cfg.lifetime_seconds),
            on_off(cfg.lifetime_default),
            on_off(cfg.lifetime_delete_file),
            on_off(cfg.lifetime_clear_clipboard),
        ),
    );
    term::row(
        "Shortcuts:",
        format_args!(
            "snip={}, timed={}, record={}",
            krab::hotkey::display(&cfg.hotkey),
            krab::hotkey::display(&cfg.hotkey_timed),
            krab::hotkey::display(&cfg.hotkey_record),
        ),
    );
    Ok(())
}

/// `krab lifetime ...`: view or change auto-delete settings from the terminal.
fn run_lifetime_cmd(sub: LifetimeCmd) -> Result<(), String> {
    platform::attach_console();
    let mut cfg = Config::load();
    let on_off = |b: bool| if b { "on" } else { "off" };
    match sub {
        LifetimeCmd::Show => {
            let key = krab::hotkey::display(&cfg.hotkey_timed);
            let key = if key.is_empty() { "Not set" } else { &key };
            term::row(
                "Default lifetime:",
                format_args!(
                    "{} ({})",
                    krab::lifetime::format_short(cfg.lifetime_seconds),
                    krab::lifetime::format_long(cfg.lifetime_seconds),
                ),
            );
            term::row("Auto-delete all:", on_off(cfg.lifetime_default));
            term::row("Delete saved file:", on_off(cfg.lifetime_delete_file));
            term::row("Clear clipboard:", on_off(cfg.lifetime_clear_clipboard));
            term::row("Timed snip hotkey:", key);
            return Ok(());
        }
        LifetimeCmd::Set(secs) => {
            cfg.lifetime_seconds = secs;
            cfg.save().map_err(|e| e.to_string())?;
            println!(
                "Default lifetime: {}",
                krab::lifetime::format_long(cfg.lifetime_seconds)
            );
        }
        LifetimeCmd::Default(on) => {
            cfg.lifetime_default = on;
            cfg.save().map_err(|e| e.to_string())?;
            println!("Auto-delete every snip by default: {}", on_off(on));
        }
        LifetimeCmd::File(on) => {
            cfg.lifetime_delete_file = on;
            cfg.save().map_err(|e| e.to_string())?;
            println!("Delete saved file when expired: {}", on_off(on));
        }
        LifetimeCmd::Clipboard(on) => {
            cfg.lifetime_clear_clipboard = on;
            cfg.save().map_err(|e| e.to_string())?;
            println!("Remove from clipboard when expired: {}", on_off(on));
        }
    }
    let _ = ipc::send(&Message::ReloadConfig);
    Ok(())
}

/// Render window `id` as a window snip would take it - without the windows
/// on top of it, with the configured border or background - through the
/// overlay, which is never shown.
fn window_image(cap: capture::Capture, id: u64, cfg: &Config) -> Result<Image, String> {
    use krab::overlay::{Kind, Mode, Options, Overlay, Shared};
    let rect = cap
        .windows
        .iter()
        .find(|w| w.id == id)
        .map(|w| w.rect)
        .ok_or("window not found")?;
    let windows = cap.windows;
    let shot = cap
        .shots
        .into_iter()
        .max_by_key(|s| s.native.intersect(&rect).area())
        .ok_or("no monitors found")?;
    let shared = Shared {
        mode: Mode::Window,
        kind: Kind::Snip,
        delay: cfg.delay_seconds,
        lifetime: None,
    };
    let opts = Options {
        quick_copy: false,
        ..Options::from_config(cfg)
    };
    let mut overlay = Overlay::new(shot, &windows, opts, shared);
    if !overlay.select_window_id(id) {
        return Err("that window is not on any screen".into());
    }
    overlay
        .compose()
        .ok_or_else(|| "could not render the window".into())
}

#[cfg(target_os = "linux")]
fn hold_clipboard(kind: &str, path: &std::path::Path) -> Result<(), String> {
    output::hold_clipboard(kind, path)
}

#[cfg(not(target_os = "linux"))]
fn hold_clipboard(_kind: &str, _path: &std::path::Path) -> Result<(), String> {
    Ok(())
}
