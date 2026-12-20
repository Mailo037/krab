// PowerShell waits for console executables. Forward arguments and inherited
// streams to the GUI binary, then wait for its exit or a tray handoff.
use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::process::Command;
type Handle = *mut c_void;
#[link(name = "kernel32")]
extern "system" {
    fn CreateEventW(attrs: Handle, manual: i32, initial: i32, name: *const u16) -> Handle;
    fn WaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, timeout: u32) -> u32;
}

fn run() -> std::io::Result<i32> {
    let exe = std::env::current_exe()?.with_extension("exe");
    let name = format!("Local\\KrabConsole-{}", std::process::id());
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    // The launcher exits immediately after the wait, releasing its event.
    let event = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, wide.as_ptr()) };
    if event.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let mut child = Command::new(exe)
        .env("KRAB_CONSOLE_EVENT", name)
        .args(std::env::args_os().skip(1))
        .spawn()?;
    let handles = [child.as_raw_handle(), event];
    match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) } {
        0 => Ok(child.wait()?.code().unwrap_or(1)),
        1 => Ok(0),
        _ => Err(std::io::Error::last_os_error()),
    }
}

fn main() {
    std::process::exit(run().unwrap_or_else(|e| {
        eprintln!("krab: {e}");
        1
    }));
}
