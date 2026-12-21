# How to use Krab

To change the shortcuts and everything else, see [Configuration](CONFIGURATION.md).

## Keyboard and mouse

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
| `Ctrl+Shift+S` | save only the drawing, without the screenshot (PNG, see-through) |
| `Ctrl+Z` / `Ctrl+Y` | undo / redo (markup, moving and resizing) |
| `Ctrl+A` | select the whole screen |
| `V` `P` `H` `L` `A` `R` `E` `T` `B` `X` `I` | move, pen, highlighter, line, arrow, rectangle, ellipse, text, pixelate, eraser, colour picker |
| `K` `N` `M` `G` `U` `D` | callout, step number, measure, blur, magnifier, fill |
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
| hold `Alt+Shift+Q` | quick draw: draw with the mouse while you hold the keys; let go and the drawing is gone |
| `Ctrl+S` | save the drawing with the screen behind it |
| `Ctrl+Shift+S` | save only the drawing (PNG, see-through) |
| `Ctrl+C` / `Ctrl+Shift+C` | copy it with the screen / only the drawing |
| `Alt+Shift+C` | remove every drawing, also one you kept (also in the tray menu) |

Nothing freezes, and others see the drawing when you share your screen. The tools and their keys are the same as
above, except those that need a still picture: pixelate, blur, magnifier and colour picker.

Saved pictures go to your screenshots folder. The save button in the toolbar offers the same choices.

Quick draw starts with the pen. While you hold the keys, press `H` `L` `A` `R` `E` `D` or `P` for the highlighter,
line, arrow, rectangle, ellipse, fill or pen; the mouse wheel changes the size.

Take a snip while you are drawing and the drawing is in the picture, then leaves the screen. Cancel the snip and
you go on drawing. A drawing you kept with `Alt+Shift+D` stays until you remove it.

| Pinned snip | |
|---|---|
| drag | move it |
| mouse wheel | zoom (snaps back to 100 %) |
| `Ctrl+C` / `Ctrl+S` | copy / save as... |
| double click, `Esc` or the `x` | close |

On macOS use `Cmd` instead of `Ctrl`.

## Good to know

**Fill** (`D`) works like a paint bucket: click inside a shape and it gets the current colour. On a snip it also
fills areas of one colour in the picture itself. On the live screen the shape has to be closed.

**Translation** sends the text found in the selected area to a public translation service (Mozhi/Yandex, with Google Translate and MyMemory as fallbacks). Nothing is sent until you choose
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

## Command line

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
    -n, --now                  capture the full screen (with --active: the active
                               window) right now, no overlay
        --color, --no-color    enable or disable terminal colors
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

On Windows, use `krab` in PowerShell or Command Prompt. The installed
`krab.com` launcher waits for command output and returns the exit code.
Desktop shortcuts still launch `krab.exe` directly.

`krab -n`, `krab -now`, `krab now` and `krab --now` take the same immediate
screenshot. Piping the result gives the saved path alone. Use `--json` for
capture details. Colors are disabled for pipes, JSON, `NO_COLOR` and `TERM=dumb`.

Examples:

```sh
krab                      # drag an area, annotate, press Enter to copy
krab window --copy        # click a window, it is on the clipboard immediately
krab --active             # the window you are working in, ready to annotate
krab -n -o a.png           # scripted full-screen capture, no UI at all
krab --active --now -o w.png  # the same for the active window
krab --delay 5            # five seconds to open that menu first
krab --record             # choose an area and record it
krab --text               # select a paragraph, its text is on the clipboard
```
