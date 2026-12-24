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
| Shapes: line, arrow, rectangle, ellipse, and a paint bucket to fill them | yes |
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
| Translate text in a snip, right where it stands | yes - uses Mozhi (Yandex), with Google Translate and MyMemory as fallbacks, needs `curl` |
| Search a snip with Google Lens | yes - opens the page with the snip on the clipboard |
| Text extraction (OCR) and QR codes | yes - see [notes](docs/USAGE.md#good-to-know) |
| Copy text from screen: select an area, its text is on the clipboard | yes (`Alt+Shift+T`, `krab --text`) |
| Scrolling capture: one tall image of a long page | yes - Krab scrolls by itself on Windows, elsewhere you scroll |
| Pin a snip to the screen (always on top, zoomable) | yes |
| Upload a snip and copy the link (free, no account, to tmpfiles.org; deleted after 3 hours) | yes (`Ctrl+U`, needs `curl`) - anyone with the link can see it |
| Recent snips in the tray menu | yes |
| Screen recording | yes, MP4 or GIF (switchable in settings or the recording bar) |
| Sound in recordings: what the computer plays and / or the microphone | yes, MP4 only - see [notes](docs/USAGE.md#good-to-know) |
| Pause and resume a recording; mouse pointer and click highlights | yes |
| Draw on a recording, before it starts and while it runs (the toolbars stay out of the video) | yes (Windows) |
| Draw on the live screen without a snip or a recording, for example while sharing your screen | yes (Windows, `Alt+Shift+D`, `krab --draw`) |
| Quick draw: hold the keys and draw, let go and it is gone | yes (Windows, hold `Alt+Shift+Q`) |
| Save only the drawing (see-through), or with what is behind it | yes |
| Open the snip in another app | yes (system default app) |
| Tray / menu bar icon and start with the system | yes |
| New snip, recording, settings and quit in the Start menu search and on the taskbar button (right-click) | yes (Windows) |
| Global shortcuts for snips and recording, changeable in the settings | yes (Linux: on X11) |
| Settings window | yes |
| Pick the app icon: two drawings, three colours each | yes |
| Notifications: pick the corner (or the middle, top or bottom) and the size; hover to keep one and to edit the snip or show it in its folder, click to open it | yes (Windows, macOS) |
| Optional border around every snip | yes |
| Multiple monitors | yes, one overlay per monitor (one selection at a time) |
| Command line and scripting | yes |
| Automatic updates | yes |

Not included: the share sheet, printing, and HDR colour correction.

## Get Krab

Download it for Windows, macOS or Linux from the [releases page](https://github.com/Mailo037/krab/releases),
unpack it and open `krab`. It installs itself and keeps itself up to date.

## More

- [Install and update](docs/INSTALL.md) - which file to take, notes for each system, updates, uninstall
- [How to use Krab](docs/USAGE.md) - keys, mouse and command line
- [Configuration](docs/CONFIGURATION.md) - every setting
- [Development](docs/DEVELOPMENT.md) - build it yourself

## License

[MIT](LICENSE). The bundled [Inter](https://rsms.me/inter/) typeface is licensed under the
[SIL Open Font License](assets/fonts/LICENSE.txt).
