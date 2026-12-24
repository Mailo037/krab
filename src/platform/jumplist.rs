//! The tasks Windows lists for Krab next to "Open" in the Start menu search
//! and when its taskbar button is right-clicked (a "jump list").
//!
//! Windows keeps the list per program and shows it whether Krab runs or not.
//! Each task starts the program again with arguments, which then hands the
//! request to the background instance.

use std::path::Path;
use windows::core::{Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantChangeType, PROPVARIANT, PROPVAR_CHANGE_FLAGS,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink,
};

/// (label, arguments). `None` is a separator.
const TASKS: &[Option<(&str, &str)>] = &[
    Some(("New snip", "--from-menu")),
    Some(("Record screen", "--record --from-menu")),
    Some(("Copy text from screen", "--text --from-menu")),
    Some(("Draw on the screen", "--draw")),
    None,
    Some(("Settings", "--settings")),
    Some(("Quit Krab", "--quit")),
];

const PKEY_TITLE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xF29F85E0_4FF9_1068_AB91_08002B27B3D9),
    pid: 2,
};
const PKEY_IS_SEPARATOR: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
    pid: 6,
};

/// Register the tasks for the program this process runs from, which has to
/// be `exe`: Windows tells programs apart by their path.
pub fn register(exe: &Path, icon: &Path) -> Result<()> {
    unsafe {
        // Already initialised on this thread is fine too.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let tasks: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for task in TASKS {
            tasks.AddObject(&match task {
                Some((label, args)) => link(exe, icon, label, args)?,
                None => separator()?,
            })?;
        }
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut slots = 0;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        list.AddUserTasks(&tasks)?;
        list.CommitList()
    }
}

/// Remove the tasks of the program this process runs from.
pub fn unregister() -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        list.DeleteList(PCWSTR::null())
    }
}

unsafe fn link(exe: &Path, icon: &Path, label: &str, args: &str) -> Result<IShellLinkW> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    link.SetPath(&HSTRING::from(exe.as_os_str()))?;
    link.SetArguments(&HSTRING::from(args))?;
    link.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)?;
    // The label is the title property; a link has no other name here.
    let store: IPropertyStore = link.cast()?;
    // `into` makes a BSTR, but the property is defined as a plain string.
    let mut title = PROPVARIANT::default();
    PropVariantChangeType(
        &mut title,
        &label.into(),
        PROPVAR_CHANGE_FLAGS(0),
        VT_LPWSTR,
    )?;
    store.SetValue(&PKEY_TITLE, &title)?;
    store.Commit()?;
    Ok(link)
}

unsafe fn separator() -> Result<IShellLinkW> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    let store: IPropertyStore = link.cast()?;
    store.SetValue(&PKEY_IS_SEPARATOR, &true.into())?;
    store.Commit()?;
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{parse, Command};
    use crate::overlay::Kind;

    #[test]
    fn every_task_is_a_valid_command_line() {
        let commands: Vec<Command> = TASKS
            .iter()
            .flatten()
            .map(|(_, args)| {
                let args = parse(args.split_whitespace().map(String::from)).unwrap();
                // Anything that freezes the screen waits for the menu to go.
                assert_eq!(args.from_menu, matches!(args.command, Command::Snip(_)));
                args.command
            })
            .collect();
        assert!(matches!(&commands[0], Command::Snip(r) if r.kind == Kind::Snip && !r.text));
        assert!(matches!(&commands[1], Command::Snip(r) if r.kind == Kind::Record));
        assert!(matches!(&commands[2], Command::Snip(r) if r.text));
        assert_eq!(
            commands[3..],
            [Command::Draw, Command::Settings, Command::Quit]
        );
    }

    /// Windows stores the list for the test program; it is removed again.
    #[test]
    fn windows_accepts_the_list() {
        let exe = std::env::current_exe().unwrap();
        register(&exe, &exe).unwrap();
        unregister().unwrap();
    }
}
