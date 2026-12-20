//! Terminal presentation only. JSON, OCR and piped results stay raw.
use std::io::{self, IsTerminal, Write};
use std::sync::OnceLock;

static ENABLED: OnceLock<bool> = OnceLock::new();

pub fn init() {
    let mut color = true;
    let mut json = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--color" => color = true,
            "--no-color" => color = false,
            "--json" => json = true,
            _ => {}
        }
    }
    let _ = ENABLED.set(
        color
            && !json
            && std::env::var_os("NO_COLOR").is_none()
            && !std::env::var("TERM").is_ok_and(|v| v == "dumb"),
    );
}

fn colors(stderr: bool) -> bool {
    if !ENABLED.get().copied().unwrap_or(false) {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::*;
        let stream = if stderr {
            STD_ERROR_HANDLE
        } else {
            STD_OUTPUT_HANDLE
        };
        unsafe {
            let handle = GetStdHandle(stream);
            let mut mode = 0;
            GetConsoleMode(handle, &mut mode) != 0
                && (mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
                    || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0)
        }
    }
    #[cfg(not(windows))]
    if stderr {
        io::stderr().is_terminal()
    } else {
        io::stdout().is_terminal()
    }
}

fn paint(enabled: bool, code: u8, text: &str) -> String {
    if enabled {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.into()
    }
}

pub fn title(text: &str) -> String {
    paint(colors(false), 1, text)
}
pub fn accent(text: &str) -> String {
    paint(colors(false), 36, text)
}
pub fn state(ok: bool, text: &str) -> String {
    paint(colors(false), if ok { 32 } else { 33 }, text)
}

pub fn line(text: impl std::fmt::Display) {
    // A reader may close a pipe before the last row.
    let _ = writeln!(io::stdout().lock(), "{text}");
}

pub fn row(label: &str, value: impl std::fmt::Display) {
    let key = paint(colors(false), 90, &format!("{label:<20}"));
    line(format_args!("{key}{value}"));
}

pub fn result(label: &str, value: impl std::fmt::Display) {
    if io::stdout().is_terminal() {
        line(format_args!("{} {value}", state(true, label)));
    } else {
        line(value);
    }
}

pub fn error(message: &str) {
    let prefix = paint(colors(true), 31, "krab:");
    let _ = writeln!(io::stderr().lock(), "{prefix} {message}");
}

pub fn help(text: &str) {
    for s in text.lines() {
        if !s.starts_with(' ') {
            line(title(s));
        } else if let Some((cmd, desc)) = s.trim_start().split_once("  ") {
            let indent = s.len() - s.trim_start().len();
            line(format_args!("{}{}  {desc}", &s[..indent], accent(cmd)));
        } else {
            line(s);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_and_colored_output() {
        assert_eq!(super::paint(false, 36, "krab"), "krab");
        assert_eq!(super::paint(true, 36, "krab"), "\x1b[36mkrab\x1b[0m");
    }
}
