# Configuration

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
hotkey_quick_draw = "Alt+Shift+Q"  # hold to draw, let go and the drawing is gone (Windows)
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
app_icon = "frame-orange"      # frame-orange | frame-dark | frame-light | crab-orange | crab-dark | crab-light
auto_update = true             # install new versions automatically
hide_from_capture = false      # hide all Krab windows from screen recordings and captures
```
