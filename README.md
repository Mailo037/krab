<p align="center">
  <img src="assets/banner.png" alt="Krab - the snipping tool that opens in milliseconds" width="100%">
</p>

# Krab

**Krab** is a lightweight snipping tool that is on screen before you have finished pressing the key.
Select an area, mark it up, copy it. No splash screen, no GPU warm-up, no Electron: one small native binary
written in Rust.

The name is a nod to [Ferris](https://rustacean.net/), the Rust crab, plus *grab*.


## Why it is fast

| | Measured |
|---|---|
| Hotkey to overlay, Krab running in the background | **40 - 50 ms** |
| Cold start (`krab` with nothing running) to overlay | **about 70 ms** |
| Handing a request to the background instance | under 1 ms |
| Idle memory of the background instance | 14 MB working set, 2.4 MB private |
| A frame of the overlay on a 4K display while moving the mouse | about 3.5 ms |
| Download | one 3.1 MB executable |

Measured on Windows 11 with a single 1920x1080 display (the frame time on a 3840x2160 overlay). Most of the
time is the screen grab itself. Run `krab --trace` to see the numbers on your machine.

Krab draws everything itself on the CPU, grabs the screen while its window is still opening and keeps that
window ready in the background, so there is nothing to warm up. While you select and draw, only the parts of
the screen that change are repainted and handed to the system, and finished markup is kept rendered, so even
a 4K overlay with a lot of markup follows the mouse without effort. A copied snip is on the clipboard at once;
the PNG rendition that some programs prefer is added a moment later in the background.

## What it looks like

Select, then annotate in place:

![Annotating a snip](assets/screenshot-annotate.png)

Window snips highlight what you are about to capture, and list the open windows so you can pick one by name:

![Window snip](assets/screenshot-window.png)

A pixel loupe for exact edges and colours:

![Pixel loupe](assets/screenshot-precision.png)

Right-click for everything else - snip the window under the pointer, copy a colour's hex code, save, undo:

![Right-click menu](assets/screenshot-menu.png)

Draw on the live screen while you show something to others:

![Drawing on the screen](assets/screenshot-draw.png)

Screen recording and status feedback:

![Recording](assets/screenshot-record.png)
![Status surfaces](assets/screenshot-status.png)

Settings in one window - shortcuts, what happens after a snip, and the app itself:

<p align="center"><img src="assets/screenshot-settings.png" alt="Settings window" width="680"></p>

## Features

Everything the Windows Snipping Tool does day to day, plus a few things it does not:

| | Krab |
|---|---|
| Rectangle, freeform, window and full-screen snips | yes |
| Pick a window from a list, also one hidden behind others | yes (hidden ones on Windows and macOS, app icons on Windows) |
| Window snips leave out windows lying on top of the app | yes (Windows, macOS) |
| ...and show that app as it was when the snip started, not as it is once picked | yes - switch off in the settings |
| Snip the active window with one shortcut | yes (`Alt+PrintScreen`, `krab --active`) |
| Delayed snips (1 to 15 s from the timer button, or any value from the command line) | yes |
| Pen, highlighter, eraser | yes |
| Shapes: line, arrow, rectangle, ellipse | yes |
| Text and callouts (speech bubbles pointing at something) | yes |
| Step numbers (1, 2, 3...) for instructions | yes |
| Measuring: distances in pixels, with width and height | yes |
| Pixelate and blur | yes |
| Magnifier: a round lens that shows a spot 1.5, 2 or 3 times bigger | yes |
| Hide personal data: e-mail addresses, phone, card and IBAN numbers, IP addresses and API keys are found and covered | yes - uses text extraction |
| Background frame: padding, rounded corners and a shadow on a gradient | yes |
| Colour picker with pixel loupe (copies HEX, RGB or HSL) | yes |
| Crop after selecting (move and resize handles, arrow keys) | yes |
| Markup stays editable: pick any arrow, shape, text or blur to move, resize, recolour, duplicate, reorder or delete it | yes |
| Zoom into the screenshot while selecting and drawing | yes (`Ctrl` + wheel, up to 1600 %) |
| Undo / redo | yes, for markup and for moving / resizing the selection |
| Copy to clipboard | yes |
| Save as PNG, JPEG, BMP or GIF | yes |
| Automatic save to `Pictures/Screenshots` | yes |
| See all snips and recordings as a grid or list: open, edit, copy or delete them | yes (tray > *Captures*, or the settings; `Ctrl` + wheel makes the pictures bigger) |
| Edit a finished picture in a window you can move, resize and make full screen, and take new snips meanwhile; it asks before it throws changes away | yes |
| Edit a snip again later, or pick another window or screen from that moment | beta - switch on *Full captures* in the settings |
| Translate text in a snip, right where it stands | yes - uses Google Translate (with MyMemory fallback), needs `curl` |
| Search a snip with Google Lens | yes - opens the page with the snip on the clipboard |
| Text extraction (OCR) and QR codes | yes - see notes below |
| Copy text from screen: select an area, its text is on the clipboard | yes (`Alt+Shift+T`, `krab --text`) |
| Scrolling capture: one tall image of a long page | yes - Krab scrolls by itself on Windows, elsewhere you scroll |
| Pin a snip to the screen (always on top, zoomable) | yes |
| Upload a snip and copy the link (free, no account, to tmpfiles.org; deleted after 3 hours) | yes (`Ctrl+U`, needs `curl`) - anyone with the link can see it |
| Recent snips in the tray menu | yes |
| Screen recording | yes, MP4 or GIF (switchable in settings or the recording bar) |
| Sound in recordings: what the computer plays and / or the microphone | yes, MP4 only - see notes below |
| Pause and resume a recording; mouse pointer and click highlights | yes |
| Draw on a recording, before it starts and while it runs (the toolbars stay out of the video) | yes (Windows) |
| Draw on the live screen without a snip or a recording, for example while sharing your screen | yes (Windows, `Alt+Shift+D`, `krab --draw`) |
| Open the snip in another app | yes (system default app) |
| Tray / menu bar icon and start with the system | yes |
| Global shortcuts for snips and recording, changeable in the settings | yes (Linux: on X11) |
| Settings window | yes |
| Notifications: pick the corner (or the middle, top or bottom) and the size; hover to keep one and to edit the snip or show it in its folder, click to open it | yes (Windows, macOS) |
| Optional border around every snip | yes |
| Multiple monitors | yes, one overlay per monitor (one selection at a time) |
| Command line and scripting | yes |
| Automatic updates | yes |

Not included: the share sheet, printing, and HDR colour correction.

## Install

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

### Platform notes

After the first snip Krab stays in the tray (the menu bar on macOS), so the shortcuts work and the next snip
opens instantly. Click the icon for a snip, or open its menu for everything else, including **Settings**.
Turn on *Start when I log in* in the settings to have it there right away.

**Windows** - the shortcuts are `PrintScreen` and `Alt+Shift+S` for a snip, `Alt+PrintScreen` for the active
window, `Alt+Shift+V` for a recording, `Alt+Shift+D` to draw on the screen,
`Alt+Shift+C` to remove the drawings and `Alt+Shift+K` to open the settings.
Windows 11 puts new tray icons into the overflow menu (the `^` arrow); drag Krab onto the taskbar to keep it in
sight. If Windows opens its own Snipping Tool on `PrintScreen`, the settings window offers to turn that off.

**macOS** - the first capture asks for the *Screen Recording* permission (System Settings > Privacy & Security).
The program is not signed; remove the quarantine flag after downloading (`xattr -d com.apple.quarantine krab`)
before opening it the first time.
Default shortcut: `Cmd+Shift+2`. After an update macOS may ask for the permission once more.

**Linux** - the tray icon appears on KDE, Xfce, Cinnamon, Budgie and Ubuntu's desktop; on plain GNOME it needs
the *AppIndicator* extension. Shortcuts set in Krab's settings work on X11. Wayland does not let applications
register shortcuts, so there bind the `krab` command (or `krab --record`) to a key in your desktop's keyboard
settings. Screen capture on Wayland uses PipeWire 1.0 or newer.

**Translation** sends the text found in the selected area to Google Translate (falling back to MyMemory if Google rate-limits the request). Nothing is sent until you choose
*Translate*.

**Text extraction** uses the OCR engine built into Windows. On macOS and Linux it calls
[`tesseract`](https://github.com/tesseract-ocr/tesseract) if it is installed. QR codes are decoded by Krab itself
on every platform. In rectangle mode, click a QR code marked by four corners to copy its contents.
Text extraction copies only decoded payloads when the selection contains QR codes. Otherwise it reads ordinary text.

**Recording** can be switched between H.264 MP4 and animated GIF in *Settings > Recording* or right in the
recording toolbar before starting. MP4 supports sound (`record_audio`: what the computer plays, the microphone,
or both). Switching from GIF to MP4 automatically enables computer sound if sound was off. When `ffmpeg` is on
your `PATH`, Krab tries the graphics card's encoder first (NVIDIA NVENC, Intel Quick Sync, AMD AMF, Apple
VideoToolbox) and falls back to x264 (`record_encoder = "software"` always uses x264); on Windows without
`ffmpeg`, Krab uses Windows Media Foundation natively so MP4 and sound work out of the box. On Linux ffmpeg
reads PulseAudio / PipeWire, on macOS only the microphone is available. The mouse pointer appears in recordings
on Windows.

**Scrolling capture** turns the mouse wheel by itself on Windows and stops at the end of the page; on macOS
and Linux, scroll the area yourself and click *Done*. Rows that do not move (sticky headers and footers)
appear once.

## Updates

Krab updates itself. Once a day it looks for a new version on the releases page, downloads it, checks it
against the published checksums and replaces itself - a running background instance restarts into the new
version as soon as you are not in the middle of a snip or a recording, and tells you when it is done.

- Check right now: *Check for updates* in the tray menu, or `krab --update`.
- Turn the automatic check off: `auto_update = false` in the configuration.
- Updates need `curl`, which comes with Windows 10 / 11 and macOS and is installed on practically every Linux
  desktop, and write access to the folder Krab is in.

## Usage

```text
krab [MODE] [OPTIONS]      take a snip
krab --draw                draw on the live screen (Windows)
krab --daemon              run in the background (tray icon + global shortcuts)
krab --settings            open the settings window

MODES:
    rect          drag a rectangle (default)
    window        click a window
    full          the whole screen
    freeform      draw any shape

OPTIONS:
    -a, --active               start with the active window selected
    -d, --delay <SECONDS>      wait before capturing (menus, hover states...)
    -r, --record               record the screen instead of taking a picture
    -c, --copy                 copy as soon as the area is selected
    -e, --edit                 always open the markup tools after selecting
    -o, --output <FILE>        also save the result to FILE (png, jpg, bmp, gif)
    -t, --text                 copy the text in the selected area
        --scroll               scrolling capture of the selected area
        --now                  capture the full screen (with --active: the active
                               window) right now, no overlay
        --standalone           do not reuse the background instance

BACKGROUND INSTANCE:
        --daemon               start it
        --quit                 stop it
        --autostart <on|off>   start Krab when you log in
        --config               open the configuration file
        --update               install the newest version now
        --install              install Krab as an app (done automatically on first start)
        --uninstall            remove the installed app
```

Examples:

```sh
krab                      # drag an area, annotate, press Enter to copy
krab window --copy        # click a window, it is on the clipboard immediately
krab --active             # the window you are working in, ready to annotate
krab full --now -o a.png  # scripted full-screen capture, no UI at all
krab --active --now -o w.png  # the same for the active window
krab --delay 5            # five seconds to open that menu first
krab --record             # choose an area and record it
krab --text               # select a paragraph, its text is on the clipboard
```

### Keyboard and mouse

| While selecting | |
|---|---|
| `R` `F` `W` `M` | rectangle, freeform, window, full screen (monitor) |
| `Alt` (tap) | colour magnifier on / off (remembered) |
| `Ctrl` + wheel, `Ctrl` `+` / `-`, `Z` / `Shift+Z` | zoom in / out at the pointer (`Ctrl+0`: actual size) |
| wheel, `Shift` + wheel, middle drag (while zoomed) | scroll the zoomed view |
| `Up` `Down` `Enter`, wheel over the list (window snips) | choose a window in the list below the toolbar |
| `Esc` | cancel |
| right click | menu: snip this window, the whole screen, copy the colour under the pointer |
| wheel or right click on the timer | choose the delay (1, 3, 5, 10 or 15 s) |

| After selecting | |
|---|---|
| `Enter`, `Ctrl+C` or double click | copy and close |
| `Ctrl+S` | save as... |
| `Ctrl+Z` / `Ctrl+Y` | undo / redo (markup, moving and resizing) |
| `Ctrl+A` | select the whole screen |
| `V` `P` `H` `L` `A` `R` `E` `T` `B` `X` `I` | move, pen, highlighter, line, arrow, rectangle, ellipse, text, pixelate, eraser, colour picker |
| `K` `N` `M` `G` `U` | callout, step number, measure, blur, magnifier |
| `F` | background frame on / off |
| `Ctrl+T` | pin to the screen |
| `Ctrl+U` | upload and copy the link |
| arrow keys (`Shift` = 10 px, `Ctrl` = resize) | nudge the selection, or the picked markup |
| `Shift` while drawing | straight strokes, 45 degree lines, squares and circles |
| click markup (`V` tool), or right click it with any tool | pick it: drag to move, handles to resize (`Shift` keeps the ratio), colour and size buttons restyle it |
| `Del` / `Backspace`, `Ctrl+D` | delete / duplicate the picked markup |
| mouse wheel | stroke size (scrolls instead while zoomed) |
| `Ctrl` + wheel, `Ctrl` `+` / `-` / `0`, `Z` / `Shift+Z` | zoom in, out, actual size |
| `Esc` | step back (a drag in progress, text, picked markup, then selection, then close) |
| right click | menu: copy, save, pin, copy text, hide personal data, copy colour (HEX, RGB, HSL), select the window under the pointer, zoom, undo; on markup also delete, duplicate, recolour, bring to front, send to back |

| Drawing on the screen | |
|---|---|
| `Alt+Shift+D` | start drawing on the screen the pointer is on |
| `Alt+Shift+D` again | keep the drawing and use the screen as usual; once more to go on drawing |
| `Esc` or *Done* | remove the drawing and close |
| `Alt+Shift+C` | remove every drawing, also one you kept (also in the tray menu) |

Nothing freezes, and others see the drawing when you share your screen. The tools and their keys are the same as
above, except those that need a still picture: pixelate, blur, magnifier and colour picker.

| Pinned snip | |
|---|---|
| drag | move it |
| mouse wheel | zoom (snaps back to 100 %) |
| `Ctrl+C` / `Ctrl+S` | copy / save as... |
| double click, `Esc` or the `x` | close |

On macOS use `Cmd` instead of `Ctrl`.

### Configuration

Everything below can be changed in the settings window (tray menu > *Settings*, or `krab --settings`); changes
apply immediately. The values live in `config.toml` - `krab --config` opens it, and `KRAB_CONFIG` points Krab
to a different file.

To change a shortcut, click it in the settings and press the new keys (`Esc` cancels, `Backspace` removes it).
The button in the title bar (or `Ctrl+B`) shrinks the menu on the left to icons. To find a setting, just start
typing (or press `Ctrl+F`). `F11` or the button next to the `x` makes the window fill the screen.

**Full captures (beta)** keep all screens and all windows with every snip, even windows hidden behind others.
Open such a snip again under *Captures* and it is as it was: move the area, change the drawing, or take a
different window or screen. Off by default, because it also keeps private things that were on screen. All of it
stays on your computer, uses 5 GB at most (you can change that), and goes away when you delete the snip.

Each shortcut shows whether it works; if another app already uses the combination, it says so and you can pick
another one or clear it with the `x` button.

```toml
hotkey = "PrintScreen"
hotkey_alt = "Alt+Shift+S"
hotkey_active = "Alt+PrintScreen" # snip the active window
hotkey_record = "Alt+Shift+V"     # start / stop a screen recording
hotkey_text = "Alt+Shift+T"       # copy the text in an area
hotkey_draw = "Alt+Shift+D"       # draw on the live screen (Windows)
hotkey_clear_drawings = "Alt+Shift+C" # remove the drawings from the screen (Windows)
run_in_background = true       # stay in the tray after the first snip
default_mode = "rect"          # rect | freeform | window | full
after_capture = "edit"         # "edit" = annotate in place, "copy" = copy immediately
copy_to_clipboard = true
auto_save = true
save_dir = ""                  # empty = Pictures/Screenshots
file_format = "png"            # png | jpg | bmp | gif
jpeg_quality = 92
notifications = true
toast_position = "bottom-right" # top-left | top-center | top-right | bottom-left | bottom-center | bottom-right
toast_size = "medium"          # small | medium | large
border = false
border_color = "#F46623"
border_width = 2
loupe = true                   # colour magnifier while selecting (tap Alt to toggle)
precapture_windows = true      # covered windows as they were when the snip started
delay_seconds = 3
record_format = "mp4"          # mp4 | gif (MP4 supports sound)
record_fps = 30
record_audio = "off"           # off | system | mic | both (MP4 only)
record_cursor = true           # show the mouse pointer in recordings
record_clicks = false          # highlight the pointer and its clicks
record_encoder = "auto"        # auto = graphics card when possible | software
color = "#FF3B30"
color_format = "hex"           # what the colour picker copies: hex | rgb | hsl
history = true                 # recent snips in the tray menu
frame = false                  # put every snip on a background
frame_colors = "#F46623, #7B2FF7"
auto_update = true             # install new versions automatically
hide_from_capture = false      # hide all Krab windows from screen recordings and captures
```

## License

[MIT](LICENSE). The bundled [Inter](https://rsms.me/inter/) typeface is licensed under the
[SIL Open Font License](assets/fonts/LICENSE.txt).
