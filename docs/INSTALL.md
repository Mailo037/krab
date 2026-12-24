# Install and update

Download the archive for your system from the
[releases page](https://github.com/Mailo037/krab/releases), unpack it and open `krab`. On its first start Krab
installs itself as a regular app for your user - no administrator rights needed - and starts from there:

| System | Installed to | Find it in |
|---|---|---|
| Windows | `%LOCALAPPDATA%\Programs\Krab` | Start menu, search, *Settings > Apps* |
| macOS | `~/Applications/Krab.app` | Launchpad, Spotlight, Finder |
| Linux | `~/.local/bin/krab` | your desktop's app menu |

It also turns on *Start when I log in* (switch it off in the settings) and opens the settings once.
The downloaded file can be deleted afterwards.

To remove Krab, uninstall it in *Settings > Apps* on Windows, or run `krab --uninstall`. Your settings and
screenshots are kept.

| System | File |
|---|---|
| Windows 10 / 11 (x64) | `krab-windows-x64.zip` |
| macOS 11+ (Apple silicon and Intel) | `krab-macos-universal.tar.gz` |
| Linux (x86_64, X11 or Wayland, glibc 2.39+ such as Ubuntu 24.04) | `krab-linux-x86_64.tar.gz` |

Krab keeps itself up to date - see [Updates](#updates).

## Platform notes

After the first snip Krab stays in the tray (the menu bar on macOS), so the shortcuts work and the next snip
opens instantly. Click the icon for a snip, or open its menu for everything else, including **Settings**.
Turn on *Start when I log in* in the settings to have it there right away.

**Windows** - the shortcuts are `PrintScreen` and `Alt+Shift+S` for a snip, `Alt+PrintScreen` for the active
window, `Alt+Shift+V` for a recording, `Alt+Shift+D` to draw on the screen,
`Alt+Shift+C` to remove the drawings and `Alt+Shift+K` to open the settings.
Windows 11 puts new tray icons into the overflow menu (the `^` arrow); drag Krab onto the taskbar to keep it in
sight. Right-click Krab on the taskbar, or select it in the Start menu search, for a new snip, a recording, the
settings or to quit it. If Windows opens its own Snipping Tool on `PrintScreen`, the settings window offers to turn that off.

**macOS** - the first capture asks for the *Screen Recording* permission (System Settings > Privacy & Security).
The program is not signed; remove the quarantine flag after downloading (`xattr -d com.apple.quarantine krab`)
before opening it the first time.
Default shortcut: `Cmd+Shift+2`. After an update macOS may ask for the permission once more.

**Linux** - the tray icon appears on KDE, Xfce, Cinnamon, Budgie and Ubuntu's desktop; on plain GNOME it needs
the *AppIndicator* extension. Shortcuts set in Krab's settings work on X11. Wayland does not let applications
register shortcuts, so there bind the `krab` command (or `krab --record`) to a key in your desktop's keyboard
settings. Screen capture on Wayland uses PipeWire 1.0 or newer.

## Updates

Krab updates itself. Once a day it looks for a new version on the releases page, downloads it, checks it
against the published checksums and replaces itself - a running background instance restarts into the new
version as soon as you are not in the middle of a snip or a recording, and tells you when it is done.

- Check right now: *Check for updates* in the tray menu, or `krab --update`.
- Turn the automatic check off: `auto_update = false` in the configuration.
- Updates need `curl`, which comes with Windows 10 / 11 and macOS and is installed on practically every Linux
  desktop, and write access to the folder Krab is in.
