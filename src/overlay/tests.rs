use super::*;
use crate::capture::{Shot, WinInfo, WindowCache, WindowImage};

// Large enough that the toolbars never cover the areas the tests draw in.
const W: u32 = 1000;
const H: u32 = 800;

/// A synthetic screen: every pixel encodes its own coordinates (mod 256).
fn src_px(x: u32, y: u32) -> u32 {
    0xFF00_0000 | (x & 0xFF) << 8 | (y & 0xFF)
}

fn shot() -> Shot {
    let px = (0..W * H).map(|i| src_px(i % W, i / W)).collect();
    Shot {
        native: RectI::new(0, 0, W as i32, H as i32),
        w: W,
        h: H,
        px,
        scale: 1.0,
        primary: true,
        name: "test".into(),
    }
}

fn overlay(mode: Mode) -> Overlay {
    Overlay::new(
        shot(),
        &[],
        Options::default(),
        Shared {
            mode,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    )
}

fn drag(o: &mut Overlay, from: (f32, f32), to: (f32, f32)) {
    o.pointer_moved(from.0, from.1);
    o.pointer_button(Button::Left, true);
    // A few intermediate samples, like a real mouse.
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        o.pointer_moved(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
    }
    o.pointer_button(Button::Left, false);
}

fn click(o: &mut Overlay, at: (f32, f32)) {
    o.pointer_moved(at.0, at.1);
    o.pointer_button(Button::Left, true);
    o.pointer_button(Button::Left, false);
}

fn pixel(img: &Image, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.w + x) * 4) as usize;
    [
        img.rgba[i],
        img.rgba[i + 1],
        img.rgba[i + 2],
        img.rgba[i + 3],
    ]
}

fn finished(o: &mut Overlay) -> (Finish, Image) {
    match o.take_outcome() {
        Some(Outcome::Finish(kind, img)) => (kind, img),
        _ => panic!("expected a finished capture"),
    }
}

#[test]
fn rect_drag_selects_and_copy_crops_exact_pixels() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (50.0, 40.0), (250.0, 190.0));
    assert_eq!(o.selection(), Some(RectI::new(50, 40, 200, 150)));
    assert!(
        o.take_outcome().is_none(),
        "edit mode keeps the overlay open"
    );

    o.key(Key::Enter);
    let (kind, img) = finished(&mut o);
    assert_eq!(kind, Finish::Copy);
    assert_eq!((img.w, img.h), (200, 150));
    // Top-left output pixel is screen pixel (50, 40): green = x, blue = y.
    assert_eq!(pixel(&img, 0, 0), [0, 50, 40, 255]);
    assert_eq!(pixel(&img, 199, 149), [0, 249, 189, 255]);
}

#[test]
fn reverse_drag_and_out_of_bounds_are_normalized() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (300.0, 200.0), (-50.0, -20.0));
    assert_eq!(o.selection(), Some(RectI::new(0, 0, 300, 200)));
}

#[test]
fn tiny_drag_is_ignored() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (50.0, 50.0), (51.0, 51.0));
    assert_eq!(o.selection(), None);
}

#[test]
fn quick_copy_finishes_on_release() {
    let opts = Options {
        quick_copy: true,
        ..Options::default()
    };
    let mut o = Overlay::new(
        shot(),
        &[],
        opts,
        Shared {
            mode: Mode::Rect,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    drag(&mut o, (10.0, 10.0), (110.0, 60.0));
    let (kind, img) = finished(&mut o);
    assert_eq!(kind, Finish::Copy);
    assert_eq!((img.w, img.h), (100, 50));
}

#[test]
fn escape_steps_back_then_cancels() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (50.0, 40.0), (250.0, 190.0));
    o.key(Key::Escape);
    assert_eq!(o.selection(), None);
    assert!(o.take_outcome().is_none());
    o.key(Key::Escape);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
}

#[test]
fn right_click_opens_a_menu_that_closes_and_copies_colours() {
    let mut o = overlay(Mode::Rect);
    o.pointer_moved(100.0, 100.0);
    o.pointer_button(Button::Right, true);
    assert!(o.menu.is_some());
    assert!(o.take_outcome().is_none());

    // "Copy colour" puts the hex code of the pixel under the click on the clipboard.
    let idx = o
        .menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|i| *i == Some(menu::Item::CopyColor))
        .unwrap();
    let (_, rows) = o.menu_layout().unwrap();
    let c = rows[idx].unwrap().center();
    click(&mut o, (c.x, c.y));
    let want = Color::from_u32(src_px(100, 100)).to_hex_string();
    assert!(matches!(o.take_outcome(), Some(Outcome::CopyText(h)) if h == want));
    assert!(o.menu.is_none());

    // Esc closes the menu, a second Esc closes the overlay.
    o.pointer_button(Button::Right, true);
    o.key(Key::Escape);
    assert!(o.menu.is_none() && o.take_outcome().is_none());
    o.key(Key::Escape);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
}

#[test]
fn menu_selects_the_window_under_the_pointer() {
    let windows = [WinInfo {
        rect: RectI::new(200, 150, 300, 200),
        title: "editor".into(),
        id: 1,
    }];
    let mut o = Overlay::new(
        shot(),
        &windows,
        Options::default(),
        Shared {
            mode: Mode::Rect,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    o.pointer_moved(300.0, 250.0);
    o.pointer_button(Button::Right, true);
    let items = o.menu.as_ref().unwrap().items.clone();
    let idx = items
        .iter()
        .position(|i| *i == Some(menu::Item::SnipWindow))
        .expect("window entry");
    let (_, rows) = o.menu_layout().unwrap();
    let c = rows[idx].unwrap().center();
    click(&mut o, (c.x, c.y));
    assert_eq!(o.selection(), Some(RectI::new(200, 150, 300, 200)));
}

#[test]
fn clicking_outside_the_menu_only_closes_it() {
    let mut o = overlay(Mode::Rect);
    o.pointer_moved(100.0, 100.0);
    o.pointer_button(Button::Right, true);
    drag(&mut o, (600.0, 500.0), (700.0, 600.0));
    assert!(o.menu.is_none());
    assert!(o.selection().is_none(), "the closing click must not select");
}

#[test]
fn window_mode_selects_topmost_window_under_cursor() {
    let wins = [
        WinInfo {
            rect: RectI::new(100, 80, 120, 90),
            title: "front".into(),
            id: 2,
        },
        WinInfo {
            rect: RectI::new(60, 50, 300, 200),
            title: "back".into(),
            id: 3,
        },
    ];
    let mut o = Overlay::new(
        shot(),
        &wins,
        Options::default(),
        Shared {
            mode: Mode::Window,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    click(&mut o, (150.0, 100.0));
    assert_eq!(o.selection(), Some(RectI::new(100, 80, 120, 90)));

    let mut o = Overlay::new(
        shot(),
        &wins,
        Options::default(),
        Shared {
            mode: Mode::Window,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    click(&mut o, (70.0, 240.0));
    assert_eq!(o.selection(), Some(RectI::new(60, 50, 300, 200)));

    // No window there: the whole monitor.
    let mut o = Overlay::new(
        shot(),
        &wins,
        Options::default(),
        Shared {
            mode: Mode::Window,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    click(&mut o, (10.0, 290.0));
    assert_eq!(o.selection(), Some(RectI::new(0, 0, W as i32, H as i32)));
}

#[test]
fn fullscreen_mode_selects_everything() {
    let mut o = overlay(Mode::Rect);
    o.activate(Btn::Mode(Mode::Fullscreen));
    assert_eq!(o.selection(), Some(RectI::new(0, 0, W as i32, H as i32)));
    assert_eq!(o.shared().mode, Mode::Fullscreen);
}

#[test]
fn freeform_output_is_transparent_outside_the_lasso() {
    let mut o = overlay(Mode::Freeform);
    // A triangle.
    o.pointer_moved(100.0, 50.0);
    o.pointer_button(Button::Left, true);
    for (x, y) in [(200.0, 250.0), (20.0, 250.0), (100.0, 50.0)] {
        for i in 1..=20 {
            let t = i as f32 / 20.0;
            let from = o.cursor;
            o.pointer_moved(from.x + (x - from.x) * t, from.y + (y - from.y) * t);
        }
    }
    o.pointer_button(Button::Left, false);
    let sel = o.selection().expect("lasso creates a selection");
    // Samples closer than 1.5px are skipped, so allow a pixel of slack.
    assert!((sel.x - 20).abs() <= 1 && sel.y == 50, "{sel:?}");

    let img = o.compose().unwrap();
    assert!(!img.is_opaque());
    assert_eq!(
        pixel(&img, 1, 1)[3],
        0,
        "bounding-box corner is outside the triangle"
    );
    let inside = pixel(&img, (100 - sel.x) as u32, (200 - sel.y) as u32);
    assert_eq!(inside, [0, 100, 200, 255]);
}

#[test]
fn drawing_tools_leave_ink_and_undo_restores() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (380.0, 280.0));
    let clean = o.compose().unwrap();

    o.activate(Btn::Tool(Tool::Rect));
    o.activate(Btn::Color(4)); // blue
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    assert_eq!(o.annotation_count(), 1);
    let inked = o.compose().unwrap();
    assert_ne!(inked, clean);
    // The rectangle's left edge at screen (100, 140) is blue now.
    let [r, g, b, _] = pixel(&inked, 80, 120);
    assert_eq!([r, g, b], [0x0A, 0x84, 0xFF]);

    o.undo();
    assert_eq!(o.annotation_count(), 0);
    assert_eq!(o.compose().unwrap(), clean);
    o.redo();
    assert_eq!(o.compose().unwrap(), inked);
}

#[test]
fn annotations_never_bleed_outside_the_selection() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (200.0, 200.0));
    o.activate(Btn::Tool(Tool::Pen));
    o.activate(Btn::Width(2));
    // Start inside, scribble far outside (up and to the left).
    drag(&mut o, (150.0, 150.0), (30.0, 90.0));
    assert_eq!(o.annotation_count(), 1);
    let mut buf = vec![0u32; (W * H) as usize];
    o.pointer_left();
    o.render(&mut buf, W, H);
    // (120, 135) lies on the stroke inside the selection: inked.
    assert_eq!(buf[(135 * W + 120) as usize], theme::PALETTE[0].to_u32());
    // (60, 105) lies on the stroke too, but outside: dimmed original, no ink.
    let src = src_px(60, 105);
    let expect = 0xFF00_0000 | (((src >> 1) & 0x7F7F7F) - ((src >> 4) & 0x0F0F0F));
    assert_eq!(buf[(105 * W + 60) as usize], expect);
}

#[test]
fn eraser_removes_the_stroke_it_touches() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (380.0, 280.0));
    o.activate(Btn::Tool(Tool::Line));
    drag(&mut o, (60.0, 60.0), (300.0, 60.0));
    drag(&mut o, (60.0, 200.0), (300.0, 200.0));
    assert_eq!(o.annotation_count(), 2);
    o.activate(Btn::Tool(Tool::Eraser));
    click(&mut o, (180.0, 61.0));
    assert_eq!(o.annotation_count(), 1);
    click(&mut o, (180.0, 130.0)); // empty space
    assert_eq!(o.annotation_count(), 1);
    o.undo();
    assert_eq!(o.annotation_count(), 2);
}

#[test]
fn text_tool_types_and_commits() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (380.0, 280.0));
    let clean = o.compose().unwrap();
    o.key(Key::Char('t'));
    assert_eq!(o.tool(), Tool::Text);
    click(&mut o, (100.0, 100.0));
    assert!(o.is_typing());
    o.text_input("Hi");
    o.key(Key::Char('p')); // must not switch tools while typing
    assert_eq!(o.tool(), Tool::Text);
    o.key(Key::Enter);
    assert!(!o.is_typing());
    assert_eq!(o.annotation_count(), 1);
    assert_ne!(o.compose().unwrap(), clean);
}

#[test]
fn empty_text_is_discarded() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (380.0, 280.0));
    o.activate(Btn::Tool(Tool::Text));
    click(&mut o, (100.0, 100.0));
    o.key(Key::Escape);
    assert_eq!(o.annotation_count(), 0);
    assert!(o.selection().is_some(), "escape only left text entry");
}

#[test]
fn pixelate_hides_detail() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (0.0, 0.0), (400.0, 300.0));
    o.activate(Btn::Tool(Tool::Pixelate));
    drag(&mut o, (90.0, 90.0), (180.0, 180.0));
    let img = o.compose().unwrap();
    // Neighbouring pixels inside one mosaic block are identical...
    assert_eq!(pixel(&img, 100, 100), pixel(&img, 101, 101));
    // ...while the untouched area still has per-pixel detail.
    assert_ne!(pixel(&img, 300, 100), pixel(&img, 301, 101));
}

#[test]
fn pipette_copies_hex_and_keeps_overlay_open() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (380.0, 280.0));
    o.activate(Btn::Tool(Tool::Pipette));
    click(&mut o, (0x40 as f32, 0x30 as f32));
    match o.take_outcome() {
        Some(Outcome::CopyText(hex)) => assert_eq!(hex, "#004030"),
        _ => panic!("expected CopyText"),
    }
    assert!(o.selection().is_some());
}

#[test]
fn move_and_resize_adjust_the_selection() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    drag(&mut o, (150.0, 140.0), (170.0, 150.0)); // move by (20, 10)
    assert_eq!(o.selection(), Some(RectI::new(120, 110, 100, 80)));
    drag(&mut o, (220.0, 190.0), (260.0, 220.0)); // bottom-right handle
    assert_eq!(o.selection(), Some(RectI::new(120, 110, 140, 110)));
    o.key(Key::Left);
    assert_eq!(o.selection(), Some(RectI::new(119, 110, 140, 110)));
}

fn ctrl_key(o: &mut Overlay, c: char, shift: bool) {
    o.set_mods(Mods {
        ctrl: true,
        shift,
        ..Mods::default()
    });
    o.key(Key::Char(c));
    o.set_mods(Mods::default());
}

#[test]
fn undo_and_redo_restore_moves_and_resizes() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    let first = RectI::new(100, 100, 100, 80);
    drag(&mut o, (150.0, 140.0), (170.0, 150.0)); // move by (20, 10)
    let moved = RectI::new(120, 110, 100, 80);
    drag(&mut o, (220.0, 190.0), (260.0, 220.0)); // bottom-right handle
    let resized = RectI::new(120, 110, 140, 110);
    assert_eq!(o.selection(), Some(resized));

    ctrl_key(&mut o, 'z', false);
    assert_eq!(o.selection(), Some(moved));
    ctrl_key(&mut o, 'z', false);
    assert_eq!(o.selection(), Some(first));
    ctrl_key(&mut o, 'z', false);
    assert_eq!(o.selection(), Some(first), "nothing older to undo");
    ctrl_key(&mut o, 'y', false);
    assert_eq!(o.selection(), Some(moved));
    ctrl_key(&mut o, 'z', true); // Ctrl+Shift+Z redoes too
    assert_eq!(o.selection(), Some(resized));
}

#[test]
fn a_run_of_arrow_keys_is_one_undo_step() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    let first = RectI::new(100, 100, 100, 80);
    for _ in 0..5 {
        o.key(Key::Right);
    }
    o.set_mods(Mods {
        ctrl: true,
        ..Mods::default()
    });
    o.key(Key::Down); // Ctrl+arrow resizes
    o.set_mods(Mods::default());
    let nudged = RectI::new(105, 100, 100, 81);
    assert_eq!(o.selection(), Some(nudged));
    ctrl_key(&mut o, 'z', false);
    assert_eq!(o.selection(), Some(first));
    ctrl_key(&mut o, 'y', false);
    assert_eq!(o.selection(), Some(nudged));
}

#[test]
fn undo_walks_back_through_markup_and_moves_in_order() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (380.0, 280.0));
    let first = RectI::new(20, 20, 360, 260);
    o.activate(Btn::Tool(Tool::Rect));
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    o.activate(Btn::Tool(Tool::Select));
    drag(&mut o, (300.0, 250.0), (310.0, 260.0)); // move by (10, 10)
    assert_eq!(o.selection(), Some(RectI::new(30, 30, 360, 260)));
    assert_eq!(o.annotation_count(), 1);

    o.undo();
    assert_eq!(o.selection(), Some(first));
    assert_eq!(o.annotation_count(), 1, "the move is undone first");
    o.undo();
    assert_eq!(o.annotation_count(), 0);
    o.redo();
    o.redo();
    assert_eq!(o.selection(), Some(RectI::new(30, 30, 360, 260)));
    assert_eq!(o.annotation_count(), 1);
}

#[test]
fn escape_during_a_move_puts_the_selection_back() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    o.pointer_moved(150.0, 140.0);
    o.pointer_button(Button::Left, true);
    o.pointer_moved(190.0, 170.0);
    o.key(Key::Escape);
    o.pointer_button(Button::Left, false);
    assert_eq!(o.selection(), Some(RectI::new(100, 100, 100, 80)));
    assert!(o.undo.is_empty(), "a cancelled move leaves no undo step");
}

/// Stand-in for the platform: every window renders as solid 0x123456,
/// except its top-left pixel, which it does not draw.
fn fake_window(_id: u64) -> Option<WindowImage> {
    let (w, h) = (300, 200);
    let mut px = vec![0xFF12_3456; (w * h) as usize];
    px[0] = 0;
    Some(WindowImage { w, h, px })
}

fn stacked_windows(mode: Mode) -> Overlay {
    let wins = [
        WinInfo {
            rect: RectI::new(100, 80, 120, 90),
            title: "front".into(),
            id: 1,
        },
        WinInfo {
            rect: RectI::new(60, 50, 300, 200),
            title: "back".into(),
            id: 2,
        },
    ];
    let opts = Options {
        grab_window: Some(fake_window),
        ..Options::default()
    };
    Overlay::new(
        shot(),
        &wins,
        opts,
        Shared {
            mode,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    )
}

#[test]
fn a_covered_corner_takes_the_window_edge_not_the_window_on_top() {
    let wins = [
        WinInfo {
            rect: RectI::new(40, 30, 80, 60), // lies on the back window's corner
            title: "front".into(),
            id: 1,
        },
        WinInfo {
            rect: RectI::new(60, 50, 300, 200),
            title: "back".into(),
            id: 2,
        },
    ];
    let opts = Options {
        grab_window: Some(fake_window),
        ..Options::default()
    };
    let shared = Shared {
        mode: Mode::Window,
        kind: Kind::Snip,
        delay: 3,
        lifetime: None,
    };
    let mut o = Overlay::new(shot(), &wins, opts, shared);
    click(&mut o, (300.0, 200.0));
    assert_eq!(o.selection(), Some(RectI::new(60, 50, 300, 200)));
    assert_eq!(pixel(&o.compose().unwrap(), 0, 0), [0x12, 0x34, 0x56, 255]);
}

#[test]
fn window_snip_leaves_out_the_windows_on_top() {
    let mut o = stacked_windows(Mode::Window);
    click(&mut o, (70.0, 60.0)); // the back window, beside the front one
    assert_eq!(o.selection(), Some(RectI::new(60, 50, 300, 200)));
    let img = o.compose().unwrap();
    // Where the front window lay, the back window's own pixels show.
    assert_eq!(pixel(&img, 100, 60), [0x12, 0x34, 0x56, 255]);
    assert_eq!(pixel(&img, 299, 199), [0x12, 0x34, 0x56, 255]);
    // A pixel the window did not draw keeps the screen.
    assert_eq!(pixel(&img, 0, 0), [0, 60, 50, 255]);

    // Starting over brings back the screen as captured.
    o.key(Key::Escape);
    o.activate(Btn::Mode(Mode::Rect));
    drag(&mut o, (60.0, 50.0), (360.0, 250.0));
    assert_eq!(pixel(&o.compose().unwrap(), 100, 60), [0, 160, 110, 255]);
}

/// The same window as `fake_window`, rendered when the snip started:
/// its content has moved on since.
fn earlier_window(_id: u64) -> Option<WindowImage> {
    let (w, h) = (300, 200);
    Some(WindowImage {
        w,
        h,
        px: vec![0xFF65_4321; (w * h) as usize],
    })
}

#[test]
fn window_snip_shows_the_window_as_it_was_when_the_snip_started() {
    let mut o = stacked_windows(Mode::Window);
    o.opts.precaptured = Some(WindowCache::with_grabber(vec![2], earlier_window));
    click(&mut o, (70.0, 60.0));
    assert_eq!(o.selection(), Some(RectI::new(60, 50, 300, 200)));
    assert_eq!(
        pixel(&o.compose().unwrap(), 100, 60),
        [0x65, 0x43, 0x21, 255]
    );
}

#[test]
fn the_active_window_can_be_selected_by_id() {
    let mut o = stacked_windows(Mode::Window);
    assert!(!o.select_window_id(42), "not on this monitor");
    assert_eq!(o.selection(), None);
    assert!(o.select_window_id(2));
    assert_eq!(o.selection(), Some(RectI::new(60, 50, 300, 200)));
    // Selected like a click: without the window lying on top of it.
    assert_eq!(
        pixel(&o.compose().unwrap(), 100, 60),
        [0x12, 0x34, 0x56, 255]
    );
}

#[test]
fn window_snip_of_the_top_window_keeps_the_screen() {
    let mut o = stacked_windows(Mode::Window);
    click(&mut o, (150.0, 100.0));
    assert_eq!(o.selection(), Some(RectI::new(100, 80, 120, 90)));
    assert_eq!(pixel(&o.compose().unwrap(), 10, 10), [0, 110, 90, 255]);
}

#[test]
fn menu_window_snip_also_leaves_out_the_windows_on_top() {
    let mut o = stacked_windows(Mode::Rect);
    o.pointer_moved(70.0, 60.0);
    o.pointer_button(Button::Right, true);
    let items = o.menu.as_ref().unwrap().items.clone();
    let idx = items
        .iter()
        .position(|i| *i == Some(menu::Item::SnipWindow))
        .expect("window entry");
    o.run_menu(idx);
    assert_eq!(o.selection(), Some(RectI::new(60, 50, 300, 200)));
    assert_eq!(
        pixel(&o.compose().unwrap(), 100, 60),
        [0x12, 0x34, 0x56, 255]
    );
}

#[test]
fn recording_a_window_shows_the_live_screen() {
    let mut o = stacked_windows(Mode::Window);
    o.activate(Btn::Kind(Kind::Record));
    click(&mut o, (70.0, 60.0));
    assert_eq!(o.selection(), Some(RectI::new(60, 50, 300, 200)));
    assert_eq!(o.px[(100 * W + 150) as usize], src_px(150, 100));
}

#[test]
fn record_kind_reports_the_area() {
    let mut o = overlay(Mode::Rect);
    o.activate(Btn::Kind(Kind::Record));
    drag(&mut o, (40.0, 40.0), (240.0, 140.0));
    assert!(o.take_outcome().is_none());
    o.key(Key::Enter);
    match o.take_outcome() {
        Some(Outcome::Record(r)) => assert_eq!(r, RectI::new(40, 40, 200, 100)),
        _ => panic!("expected Record"),
    }
}

#[test]
fn record_kind_disables_freeform() {
    let mut o = overlay(Mode::Freeform);
    o.activate(Btn::Kind(Kind::Record));
    assert_eq!(o.shared().mode, Mode::Rect);
    o.activate(Btn::Mode(Mode::Freeform));
    assert_eq!(o.shared().mode, Mode::Rect);
}

#[test]
fn record_bar_toggles_between_gif_and_mp4_with_sound() {
    let mut o = overlay(Mode::Rect);
    o.set_record_prefs(crate::record::Format::Gif, crate::audio::Source::Off);
    o.activate(Btn::Kind(Kind::Record));
    drag(&mut o, (40.0, 40.0), (240.0, 140.0));

    let has_btn = |o: &Overlay, btn: Btn| {
        o.bars()
            .iter()
            .flat_map(|b| b.slots.iter())
            .any(|s| s.btn == btn)
    };
    assert!(has_btn(&o, Btn::RecordFormat));
    assert!(!has_btn(&o, Btn::RecordAudio));

    // Switch GIF -> MP4: audio automatically enables and sound picker appears.
    o.activate(Btn::RecordFormat);
    assert_eq!(o.record_format(), crate::record::Format::Mp4);
    assert_eq!(o.record_audio(), crate::audio::Source::System);
    assert!(has_btn(&o, Btn::RecordAudio));

    // Wheel over the sound button cycles audio sources.
    let slot = o
        .bars()
        .iter()
        .flat_map(|b| b.slots.iter())
        .find(|s| s.btn == Btn::RecordAudio)
        .unwrap()
        .rect;
    o.pointer_moved(slot.center().x, slot.center().y);
    o.scroll(1.0);
    assert_eq!(o.record_audio(), crate::audio::Source::Mic);
    o.scroll(1.0);
    assert_eq!(o.record_audio(), crate::audio::Source::Both);

    // Clicking the sound button opens its menu.
    o.activate(Btn::RecordAudio);
    assert!(o.menu.as_ref().is_some_and(|m| m.is_record_audio()));
}

#[test]
fn delay_button_requests_a_delayed_restart() {
    let mut o = overlay(Mode::Rect);
    // Hover the delay button, scroll to change, click.
    let bars = o.bars();
    let slot = bars
        .main
        .as_ref()
        .unwrap()
        .slots
        .iter()
        .find(|s| s.btn == Btn::Delay)
        .unwrap();
    let c = slot.rect.center();
    o.pointer_moved(c.x, c.y);
    o.scroll(1.0);
    assert_eq!(o.shared().delay, 5);
    click(&mut o, (c.x, c.y));
    assert!(matches!(o.take_outcome(), Some(Outcome::Delay(5))));
}

fn delay_slot(o: &Overlay) -> RectF {
    o.bars()
        .main
        .as_ref()
        .unwrap()
        .slots
        .iter()
        .find(|s| s.btn == Btn::Delay)
        .unwrap()
        .rect
}

fn right_click(o: &mut Overlay, at: Pt) {
    o.pointer_moved(at.x, at.y);
    o.pointer_button(Button::Right, true);
    o.pointer_button(Button::Right, false);
}

#[test]
fn right_click_on_the_delay_button_offers_the_waits() {
    let mut o = overlay(Mode::Rect);
    let slot = delay_slot(&o);
    right_click(&mut o, slot.center());
    let menu = o.menu.as_ref().expect("menu open");
    let items = menu.items.clone();
    assert_eq!(
        items,
        menu::DELAY_STEPS
            .map(|n| Some(menu::Item::Delay(n)))
            .to_vec()
    );
    let (frame, rows) = o.menu_layout().unwrap();
    assert!(frame.y >= slot.bottom(), "hangs below the button");

    // Choosing a wait sets it; it does not start it.
    let i = items
        .iter()
        .position(|it| *it == Some(menu::Item::Delay(10)))
        .unwrap();
    let r = rows[i].unwrap().center();
    click(&mut o, (r.x, r.y));
    assert!(o.menu.is_none());
    assert_eq!(o.shared().delay, 10);
    assert!(o.take_outcome().is_none());

    // A second right click on the button closes its menu again.
    right_click(&mut o, slot.center());
    assert!(o.menu.as_ref().is_some_and(|m| m.is_delay()));
    right_click(&mut o, slot.center());
    assert!(o.menu.is_none());

    // Right click elsewhere still opens the usual menu.
    right_click(&mut o, Pt::new(500.0, 500.0));
    assert!(o.menu.as_ref().is_some_and(|m| !m.is_delay()));
    o.key(Key::Escape);

    let c = delay_slot(&o).center();
    click(&mut o, (c.x, c.y));
    assert!(matches!(o.take_outcome(), Some(Outcome::Delay(10))));
}

#[test]
fn the_delay_menu_also_offers_a_wait_from_the_config() {
    let mut o = Overlay::new(
        shot(),
        &[],
        Options::default(),
        Shared {
            mode: Mode::Rect,
            kind: Kind::Snip,
            delay: 7,
            lifetime: None,
        },
    );
    let slot = delay_slot(&o);
    right_click(&mut o, slot.center());
    let items = &o.menu.as_ref().unwrap().items;
    let waits: Vec<u32> = items
        .iter()
        .filter_map(|it| match it {
            Some(menu::Item::Delay(n)) => Some(*n),
            _ => None,
        })
        .collect();
    assert_eq!(waits, [1, 3, 5, 7, 10, 15]);
}

#[test]
fn menus_fade_in_frame_by_frame_and_end_exactly() {
    let animated = Options {
        animate: true,
        ..Options::default()
    };
    let shared = Shared {
        mode: Mode::Rect,
        kind: Kind::Snip,
        delay: 3,
        lifetime: None,
    };
    let mut o = Overlay::new(shot(), &[], animated, shared);
    let t0 = Instant::now();
    o.clock = Some(t0);
    let mut fc = FrameCheck::new(&mut o);
    assert!(
        o.next_wakeup().is_none(),
        "the first frame does not fade in"
    );

    right_click(&mut o, Pt::new(320.0, 300.0));
    fc.step(&mut o, "menu appears");
    let (frame, _) = o.menu_layout().unwrap();
    let probe = ((frame.y as u32 + 8) * W + frame.center().x as u32) as usize;
    let first = fc.full[probe];
    assert!(o.next_wakeup().is_some_and(|t| t <= t0 + render::FRAME));
    o.tick();
    assert!(o.take_dirty(), "a fading frame asks for the next one");

    o.clock = Some(t0 + render::FADE / 2);
    fc.step(&mut o, "menu half faded in");
    let half = fc.full[probe];
    o.clock = Some(t0 + render::FADE + render::FRAME);
    fc.step(&mut o, "menu faded in");
    let done = fc.full[probe];
    assert!(
        first != half && half != done,
        "{first:08X} {half:08X} {done:08X}"
    );
    assert!(o.next_wakeup().is_none(), "the fade is over");

    // The last frame is exactly the menu drawn without animations.
    let mut still = overlay(Mode::Rect);
    let mut buf = vec![0u32; (W * H) as usize];
    still.render(&mut buf, W, H);
    right_click(&mut still, Pt::new(320.0, 300.0));
    still.render(&mut buf, W, H);
    assert!(buf == fc.full, "settled fade differs from a plain frame");
}

#[test]
fn toolbar_buttons_are_clickable_and_stay_on_screen() {
    for sel in [
        ((10.0, 10.0), (390.0, 290.0)),
        ((150.0, 100.0), (250.0, 160.0)),
        ((5.0, 250.0), (60.0, 295.0)),
    ] {
        let mut o = overlay(Mode::Rect);
        // A screen wide enough to hold the toolbar.
        let px = vec![0xFF20_2020u32; 1600 * 900];
        o.px = px;
        o.w = 1600;
        o.h = 900;
        drag(
            &mut o,
            (sel.0 .0 * 3.0, sel.0 .1 * 3.0),
            (sel.1 .0 * 3.0, sel.1 .1 * 3.0),
        );
        o.activate(Btn::Tool(Tool::Pen)); // shows the properties bar too
        let bars = o.bars();
        for bar in bars.iter() {
            assert!(
                bar.rect.x >= 0.0 && bar.rect.right() <= 1600.0,
                "{:?}",
                bar.rect
            );
            assert!(
                bar.rect.y >= 0.0 && bar.rect.bottom() <= 900.0,
                "{:?}",
                bar.rect
            );
            for slot in &bar.slots {
                assert!(bar.rect.contains(slot.rect.center()));
            }
        }
        let main = bars.main.as_ref().unwrap();
        let props = bars.props.as_ref().unwrap();
        assert!(main.rect.intersect(&props.rect).is_empty(), "bars overlap");
        // The tools button opens the palette; picking the arrow selects it
        // and closes the palette again.
        let tools = slot_center(main, Btn::Tools);
        click(&mut o, (tools.x, tools.y));
        let bars = o.bars();
        assert!(
            bars.props.is_none(),
            "the palette takes the props bar's place"
        );
        let palette = bars.palette.first().expect("palette open");
        assert!(
            main.rect.intersect(&palette.rect).is_empty(),
            "bars overlap"
        );
        assert!(palette.rect.x >= 0.0 && palette.rect.right() <= 1600.0);
        assert!(palette.rect.y >= 0.0 && palette.rect.bottom() <= 900.0);
        let arrow = slot_center(palette, Btn::Tool(Tool::Arrow));
        click(&mut o, (arrow.x, arrow.y));
        assert_eq!(o.tool(), Tool::Arrow);
        assert!(o.bars().palette.is_empty());
    }
}

fn slot_center(bar: &super::layout::Bar, btn: Btn) -> Pt {
    bar.slots
        .iter()
        .find(|s| s.btn == btn)
        .unwrap()
        .rect
        .center()
}

#[test]
fn clicking_beside_the_palette_only_closes_it() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (500.0, 350.0));
    o.activate(Btn::Tool(Tool::Pen));
    o.activate(Btn::Tools);
    assert!(!o.bars().palette.is_empty());
    let before = o.annotations.len();
    drag(&mut o, (200.0, 200.0), (300.0, 260.0));
    assert!(o.bars().palette.is_empty());
    assert_eq!(
        o.annotations.len(),
        before,
        "no stroke from the closing click"
    );
    o.activate(Btn::Tools);
    o.key(Key::Escape);
    assert!(o.bars().palette.is_empty());
    assert!(
        o.has_selection(),
        "Esc closes the palette before the selection"
    );
}

#[test]
fn more_button_opens_the_save_menu() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (500.0, 350.0));
    let bars = o.bars();
    let more = slot_center(bars.main.as_ref().unwrap(), Btn::More);
    click(&mut o, (more.x, more.y));
    let menu = o.menu.as_ref().expect("menu open");
    assert!(menu.items.contains(&Some(super::menu::Item::SaveAs)));
    let i = menu
        .items
        .iter()
        .position(|it| *it == Some(super::menu::Item::Frame))
        .unwrap();
    o.run_menu(i);
    assert!(o.opts.frame.is_some());
}

#[test]
fn render_fills_every_pixel_opaque() {
    let mut o = overlay(Mode::Rect);
    let mut buf = vec![0u32; (W * H) as usize];
    o.pointer_moved(200.0, 150.0);
    o.render(&mut buf, W, H);
    assert!(buf.iter().all(|p| p >> 24 == 0xFF));
    drag(&mut o, (50.0, 40.0), (250.0, 190.0));
    o.render(&mut buf, W, H);
    assert!(buf.iter().all(|p| p >> 24 == 0xFF));
    // Selection interior shows the original pixels (away from any chrome).
    assert_eq!(buf[(120 * W + 150) as usize], src_px(150, 120));
}

#[test]
fn render_adapts_to_a_differently_sized_surface() {
    let mut o = overlay(Mode::Rect);
    let (w, h) = (W / 2, H / 2);
    let mut buf = vec![0u32; (w * h) as usize];
    o.render(&mut buf, w, h);
    assert_eq!(o.size(), (w, h));
    assert!(buf.iter().all(|p| p >> 24 == 0xFF));
}

#[test]
fn border_option_frames_the_output() {
    let opts = Options {
        border: Some((Color::rgb(1, 2, 3), 2)),
        ..Options::default()
    };
    let mut o = Overlay::new(
        shot(),
        &[],
        opts,
        Shared {
            mode: Mode::Rect,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    drag(&mut o, (50.0, 40.0), (250.0, 190.0));
    let img = o.compose().unwrap();
    assert_eq!(pixel(&img, 0, 75), [1, 2, 3, 255]);
    assert_eq!(pixel(&img, 199, 75), [1, 2, 3, 255]);
    assert_ne!(pixel(&img, 100, 75), [1, 2, 3, 255]);
}

#[test]
fn mode_parsing_accepts_aliases() {
    assert_eq!(Mode::parse("Rect"), Some(Mode::Rect));
    assert_eq!(Mode::parse("fullscreen"), Some(Mode::Fullscreen));
    assert_eq!(Mode::parse("lasso"), Some(Mode::Freeform));
    assert_eq!(Mode::parse("nope"), None);
    for m in [Mode::Rect, Mode::Freeform, Mode::Window, Mode::Fullscreen] {
        assert_eq!(Mode::parse(m.as_str()), Some(m));
    }
}

#[test]
fn full_hd_drag_then_enter_keeps_the_dragged_size() {
    let (w, h) = (1920u32, 1080u32);
    let shot = Shot {
        native: RectI::new(0, 0, w as i32, h as i32),
        w,
        h,
        px: vec![0xFF33_4455; (w * h) as usize],
        scale: 1.0,
        primary: true,
        name: "fhd".into(),
    };
    for quick in [false, true] {
        let opts = Options {
            quick_copy: quick,
            ..Options::default()
        };
        let mut o = Overlay::new(
            shot_clone(&shot),
            &[],
            opts,
            Shared {
                mode: Mode::Rect,
                kind: Kind::Snip,
                delay: 3,
                lifetime: None,
            },
        );
        let mut buf = vec![0u32; (w * h) as usize];
        o.pointer_moved(300.0, 300.0);
        o.render(&mut buf, w, h);
        o.pointer_button(Button::Left, true);
        for i in 1..=12 {
            o.pointer_moved(
                300.0 + 320.0 * i as f32 / 12.0,
                300.0 + 200.0 * i as f32 / 12.0,
            );
            o.render(&mut buf, w, h);
        }
        o.pointer_button(Button::Left, false);
        o.render(&mut buf, w, h);
        if !quick {
            o.key(Key::Enter);
        }
        let (_, img) = finished(&mut o);
        assert_eq!((img.w, img.h), (320, 200), "quick={quick}");
    }
}

fn shot_clone(s: &Shot) -> Shot {
    Shot {
        native: s.native,
        w: s.w,
        h: s.h,
        px: s.px.clone(),
        scale: s.scale,
        primary: s.primary,
        name: s.name.clone(),
    }
}

#[test]
fn a_temporary_size_mismatch_does_not_degrade_the_capture() {
    let wins = [WinInfo {
        rect: RectI::new(100, 80, 120, 90),
        title: "w".into(),
        id: 4,
    }];
    let shared = Shared {
        mode: Mode::Window,
        kind: Kind::Snip,
        delay: 3,
        lifetime: None,
    };
    let mut o = Overlay::new(shot(), &wins, Options::default(), shared);
    // First frame arrives while the window is still small...
    let mut small = vec![0u32; 500 * 400];
    o.render(&mut small, 500, 400);
    assert_eq!(o.size(), (500, 400));
    // ...then it reaches its real size: pixels and window rects are exact again.
    let mut full = vec![0u32; (W * H) as usize];
    o.render(&mut full, W, H);
    assert_eq!(o.size(), (W, H));
    click(&mut o, (150.0, 100.0));
    assert_eq!(o.selection(), Some(RectI::new(100, 80, 120, 90)));
    let img = o.compose().unwrap();
    assert_eq!(pixel(&img, 0, 0), [0, 100, 80, 255]);
    assert_eq!(pixel(&img, 119, 89), [0, 219, 169, 255]);
}

/// Renders every step twice - incrementally into a buffer that keeps the
/// previous frame, and from scratch - and requires identical pixels.
struct FrameCheck {
    inc: Vec<u32>,
    full: Vec<u32>,
    frames: usize,
    partial: usize,
}

impl FrameCheck {
    fn new(o: &mut Overlay) -> Self {
        let mut inc = vec![0u32; (W * H) as usize];
        o.render(&mut inc, W, H);
        Self {
            inc,
            full: vec![0u32; (W * H) as usize],
            frames: 0,
            partial: 0,
        }
    }

    fn step(&mut self, o: &mut Overlay, what: &str) {
        let damage = o.render_frame(&mut self.inc, W, H, true);
        self.frames += 1;
        if let Some(d) = &damage {
            let area: i64 = d.iter().map(|r| r.area()).sum();
            if area < (W * H) as i64 / 2 {
                self.partial += 1;
            }
        }
        self.full.fill(0);
        o.render(&mut self.full, W, H);
        if let Some(i) = self.inc.iter().zip(&self.full).position(|(a, b)| a != b) {
            panic!(
                "{what}: incremental frame differs at ({}, {}): {:08X} vs {:08X}",
                i as u32 % W,
                i as u32 / W,
                self.inc[i],
                self.full[i]
            );
        }
    }

    fn moves(&mut self, o: &mut Overlay, from: (f32, f32), to: (f32, f32), what: &str) {
        for i in 1..=6 {
            let t = i as f32 / 6.0;
            o.pointer_moved(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            self.step(o, what);
        }
    }

    fn drag(&mut self, o: &mut Overlay, from: (f32, f32), to: (f32, f32), what: &str) {
        o.pointer_moved(from.0, from.1);
        o.pointer_button(Button::Left, true);
        self.step(o, what);
        self.moves(o, from, to, what);
        o.pointer_button(Button::Left, false);
        self.step(o, what);
    }
}

#[test]
fn incremental_frames_match_full_repaints() {
    let mut o = overlay(Mode::Rect);
    let mut fc = FrameCheck::new(&mut o);
    fc.moves(
        &mut o,
        (10.0, 10.0),
        (600.0, 400.0),
        "loupe follows the pointer",
    );
    fc.drag(
        &mut o,
        (100.0, 120.0),
        (520.0, 430.0),
        "dragging a selection",
    );
    fc.moves(
        &mut o,
        (300.0, 300.0),
        (540.0, 470.0),
        "hovering the toolbar",
    );
    o.activate(Btn::Tool(Tool::Pen));
    fc.step(&mut o, "pen selected");
    fc.drag(
        &mut o,
        (150.0, 150.0),
        (60.0, 90.0),
        "pen stroke leaving the selection",
    );
    o.activate(Btn::Tool(Tool::Arrow));
    fc.drag(&mut o, (200.0, 300.0), (400.0, 200.0), "arrow");
    o.activate(Btn::Tool(Tool::Pixelate));
    fc.drag(&mut o, (300.0, 320.0), (380.0, 400.0), "pixelate");
    o.undo();
    fc.step(&mut o, "undo");
    o.redo();
    fc.step(&mut o, "redo");
    o.activate(Btn::Tool(Tool::Text));
    click(&mut o, (250.0, 250.0));
    o.text_input("Krab");
    fc.step(&mut o, "typing");
    o.key(Key::Enter);
    fc.step(&mut o, "text committed");
    o.activate(Btn::Tool(Tool::Select));
    fc.drag(
        &mut o,
        (300.0, 300.0),
        (360.0, 330.0),
        "moving the selection",
    );
    fc.drag(
        &mut o,
        (580.0, 460.0),
        (640.0, 500.0),
        "resizing the selection",
    );
    o.pointer_moved(320.0, 300.0);
    o.pointer_button(Button::Right, true);
    o.pointer_button(Button::Right, false);
    fc.step(&mut o, "menu open");
    fc.moves(&mut o, (330.0, 310.0), (360.0, 380.0), "hovering the menu");
    o.key(Key::Escape);
    fc.step(&mut o, "menu closed");
    o.activate(Btn::Tool(Tool::Pipette));
    fc.moves(&mut o, (300.0, 300.0), (310.0, 320.0), "pipette loupe");
    click(&mut o, (310.0, 320.0));
    fc.step(&mut o, "colour flash");
    o.key(Key::Escape);
    fc.step(&mut o, "selection cleared");
    o.pointer_left();
    fc.step(&mut o, "pointer left");
    assert!(
        fc.partial * 2 > fc.frames,
        "most frames should repaint only a part ({} of {})",
        fc.partial,
        fc.frames
    );

    // Window mode: the highlight jumps between windows.
    let wins = [
        WinInfo {
            rect: RectI::new(100, 80, 220, 190),
            title: "a".into(),
            id: 11,
        },
        WinInfo {
            rect: RectI::new(400, 300, 300, 200),
            title: "b".into(),
            id: 12,
        },
    ];
    let mut o = Overlay::new(
        shot(),
        &wins,
        Options::default(),
        Shared {
            mode: Mode::Window,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    let mut fc = FrameCheck::new(&mut o);
    fc.moves(&mut o, (150.0, 150.0), (500.0, 400.0), "window hover");
    fc.moves(&mut o, (500.0, 400.0), (900.0, 700.0), "off the windows");

    // Freeform selection with markup under a mask.
    let mut o = overlay(Mode::Freeform);
    let mut fc = FrameCheck::new(&mut o);
    o.pointer_moved(200.0, 200.0);
    o.pointer_button(Button::Left, true);
    for (x, y) in [
        (400.0, 210.0),
        (420.0, 400.0),
        (210.0, 420.0),
        (190.0, 300.0),
    ] {
        o.pointer_moved(x, y);
        fc.step(&mut o, "lasso");
    }
    o.pointer_button(Button::Left, false);
    fc.step(&mut o, "lasso closed");
    o.activate(Btn::Tool(Tool::Highlighter));
    fc.drag(
        &mut o,
        (220.0, 300.0),
        (430.0, 310.0),
        "highlighter under a mask",
    );
}

/// `cargo test --release --lib render_timing -- --ignored --nocapture`
#[test]
#[ignore]
fn render_timing() {
    let (w, h) = (3840u32, 2160u32);
    let px = (0..w * h)
        .map(|i| 0xFF00_0000 | (i * 2654435761) >> 8)
        .collect();
    let shot = Shot {
        native: RectI::new(0, 0, w as i32, h as i32),
        w,
        h,
        px,
        scale: 2.0,
        primary: true,
        name: "4k".into(),
    };
    let mut o = Overlay::new(
        shot,
        &[],
        Options::default(),
        Shared {
            mode: Mode::Rect,
            kind: Kind::Snip,
            delay: 3,
            lifetime: None,
        },
    );
    let mut buf = vec![0u32; (w * h) as usize];
    let time = |o: &mut Overlay, buf: &mut Vec<u32>, inc: bool, n: u32| {
        let t = std::time::Instant::now();
        for i in 0..n {
            o.pointer_moved(800.0 + i as f32 * 3.0, 600.0 + i as f32);
            o.render_frame(buf, w, h, inc);
        }
        t.elapsed().as_secs_f64() * 1000.0 / n as f64
    };
    o.render(&mut buf, w, h);
    let full = time(&mut o, &mut buf, false, 30);
    let inc = time(&mut o, &mut buf, true, 30);
    println!("4K pointer move, selecting: full {full:.2} ms, incremental {inc:.2} ms");
    // A big selection with markup, drawing a new stroke.
    o.pointer_moved(200.0, 200.0);
    o.pointer_button(Button::Left, true);
    o.pointer_moved(3600.0, 1900.0);
    o.pointer_button(Button::Left, false);
    o.activate(Btn::Tool(Tool::Pen));
    for k in 0..40 {
        o.pointer_moved(300.0 + k as f32 * 40.0, 300.0);
        o.pointer_button(Button::Left, true);
        for j in 0..60 {
            o.pointer_moved(300.0 + k as f32 * 40.0 + j as f32, 300.0 + j as f32 * 20.0);
        }
        o.pointer_button(Button::Left, false);
    }
    o.render(&mut buf, w, h);
    o.pointer_moved(1000.0, 1000.0);
    o.pointer_button(Button::Left, true);
    let t = std::time::Instant::now();
    for i in 0..30 {
        o.pointer_moved(1000.0 + i as f32 * 4.0, 1000.0 + i as f32 * 2.0);
        o.render_frame(&mut buf, w, h, true);
    }
    let inc_draw = t.elapsed().as_secs_f64() * 1000.0 / 30.0;
    let t = std::time::Instant::now();
    for i in 0..30 {
        o.pointer_moved(1120.0 + i as f32 * 4.0, 1060.0 + i as f32 * 2.0);
        o.render_frame(&mut buf, w, h, false);
    }
    let full_draw = t.elapsed().as_secs_f64() * 1000.0 / 30.0;
    println!("4K drawing over 40 strokes: full {full_draw:.2} ms, incremental {inc_draw:.2} ms");
}

#[test]
fn list_hover_reveals_covered_pixels_without_changing_the_capture() {
    let mut o = stacked_windows(Mode::Window);
    o.opts.precaptured = Some(WindowCache::ready(std::collections::HashMap::from([(
        2,
        Arc::new(earlier_window(2).unwrap()),
    )])));
    let mut fc = FrameCheck::new(&mut o);
    let back = o.bars().apps.unwrap().rows[1].1.center();
    let covered = (100 * W + 150) as usize;
    o.pointer_moved(back.x, back.y);
    fc.step(&mut o, "back window in front");
    assert_eq!(fc.inc[covered], 0xFF65_4321);
    assert_eq!(o.px[covered], src_px(150, 100));
    assert!(o.selection().is_none() && o.patch.is_none());
    assert!(o.preview_job.is_none());

    // Same highlight rectangle, but pointing directly at the desktop must
    // restore the normal stacking order, including overlapping pixels.
    o.pointer_moved(70.0, 190.0);
    fc.step(&mut o, "left list");
    assert_eq!(fc.inc[covered], src_px(150, 100));
    o.pointer_moved(back.x, back.y);
    fc.step(&mut o, "return to list");
    o.key(Key::Up);
    fc.step(&mut o, "front row");
    assert_eq!(fc.inc[covered], src_px(150, 100));
    o.key(Key::Down);
    fc.step(&mut o, "back row");
    assert_eq!(fc.inc[covered], 0xFF65_4321);
    o.activate(Btn::Kind(Kind::Record));
    o.pointer_moved(back.x, back.y);
    fc.step(&mut o, "recording follows live stacking order");
    assert_eq!(fc.inc[covered], src_px(150, 100));
}

#[test]
fn hover_clips_a_large_window_and_leaves_the_picker_on_top() {
    let mut o = stacked_windows(Mode::Window);
    let back = &mut o.windows[1];
    back.full = RectI::new(-200, 0, W as i32 + 200, H as i32);
    back.rect = RectI::new(0, 0, W as i32, H as i32);
    let img = WindowImage {
        w: W + 200,
        h: H,
        px: (0..(W + 200) * H).map(|i| src_px(i % (W + 200), i / (W + 200))).collect(),
    };
    o.opts.precaptured = Some(WindowCache::ready(std::collections::HashMap::from([(
        2, Arc::new(img),
    )])));
    let row = o.bars().apps.unwrap().rows[1].1.center();
    o.pointer_moved(row.x, row.y);
    let mut buf = vec![0; (W * H) as usize];
    o.render(&mut buf, W, H);
    for (x, y) in [(150, 100), (970, 680)] {
        assert_eq!(buf[(y * W + x) as usize], src_px(x + 200, y));
    }
    let (x, y) = (row.x as u32, row.y as u32);
    assert_ne!(buf[(y * W + x) as usize], src_px(x + 200, y));
    let (screen, _, _) = o.take_screen();
    assert_eq!(screen[(100 * W + 150) as usize], src_px(150, 100));
}

#[test]
fn remote_hover_ignores_late_results_and_picks_the_previewed_image() {
    let mut o = stacked_windows(Mode::Window);
    let mut fc = FrameCheck::new(&mut o);
    let wait = |o: &mut Overlay| {
        let end = Instant::now() + Duration::from_secs(5);
        while o.preview_job.is_some() && Instant::now() < end {
            assert!(o.next_wakeup().is_some());
            o.tick();
            std::thread::yield_now();
        }
        assert!(o.preview_job.is_none());
    };
    o.set_remote_preview(Some(2));
    fc.step(&mut o, "request window");
    assert!(o.preview_job.is_some());
    o.set_remote_preview(Some(1));
    wait(&mut o);
    fc.step(&mut o, "moved on before the result arrived");
    let covered = (100 * W + 150) as usize;
    assert_eq!(fc.inc[covered], src_px(150, 100));

    o.set_remote_preview(Some(2));
    fc.step(&mut o, "request again");
    wait(&mut o);
    fc.step(&mut o, "remote window ready");
    assert_eq!(fc.inc[covered], 0xFF12_3456);
    o.opts.grab_window = Some(earlier_window);
    assert!(o.select_window_id(2));
    assert_eq!(o.px[covered], 0xFF12_3456);
    o.set_remote_preview(None);
    o.clear_selection();
    fc.step(&mut o, "restore after remote selection");
    assert_eq!(o.px[covered], src_px(150, 100));
}

#[test]
fn isolated_windows_render_incrementally_like_full_frames() {
    let mut o = stacked_windows(Mode::Window);
    let mut fc = FrameCheck::new(&mut o);
    fc.moves(&mut o, (300.0, 220.0), (70.0, 60.0), "hovering the windows");
    click(&mut o, (70.0, 60.0));
    fc.step(&mut o, "back window isolated");
    o.key(Key::Escape);
    fc.step(&mut o, "screen restored");
    fc.moves(&mut o, (70.0, 60.0), (150.0, 100.0), "hovering again");
}

#[test]
fn step_markers_count_up_and_callouts_take_text() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (600.0, 400.0));
    o.activate(Btn::Tool(Tool::Step));
    click(&mut o, (100.0, 100.0));
    click(&mut o, (200.0, 100.0));
    let ns: Vec<u32> = o
        .annotations
        .iter()
        .filter_map(|a| match a.shape {
            Shape::Step { n, .. } => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(ns, [1, 2]);

    o.activate(Btn::Tool(Tool::Callout));
    drag(&mut o, (300.0, 300.0), (420.0, 200.0));
    assert!(o.is_typing());
    o.text_input("Here");
    o.key(Key::Enter);
    match &o.annotations.last().unwrap().shape {
        Shape::Callout { tip, text, .. } => {
            assert_eq!(*tip, Pt::new(300.0, 300.0));
            assert_eq!(text, "Here");
        }
        other => panic!("expected a callout, got {other:?}"),
    }
    // An empty callout is dropped like empty text.
    drag(&mut o, (310.0, 310.0), (320.0, 320.0));
    o.key(Key::Enter);
    assert_eq!(o.annotation_count(), 3);
}

#[test]
fn measure_and_blur_leave_marks_in_the_output() {
    let mut o = overlay(Mode::Rect);
    // A fine checkerboard: blurring turns it grey.
    o.px = (0..W * H)
        .map(|i| {
            if ((i % W) / 2 + (i / W) / 2) & 1 == 0 {
                0xFF00_0000
            } else {
                0xFFFF_FFFF
            }
        })
        .collect();
    drag(&mut o, (20.0, 20.0), (600.0, 400.0));
    let clean = o.compose().unwrap();
    o.activate(Btn::Tool(Tool::Blur));
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    o.activate(Btn::Tool(Tool::Measure));
    drag(&mut o, (100.0, 300.0), (400.0, 300.0));
    assert_eq!(o.annotation_count(), 2);
    let marked = o.compose().unwrap();
    assert_ne!(marked, clean);
    let [r, g, b, _] = pixel(&marked, 130, 130);
    assert!(
        (100..156).contains(&r) && r == g && g == b,
        "not blurred: {r}"
    );
    assert!([0, 255].contains(&pixel(&clean, 130, 130)[0]));
}

#[test]
fn redactions_cover_the_reported_boxes() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    o.activate(Btn::Redact);
    match o.take_outcome() {
        Some(Outcome::Redact(img)) => assert_eq!((img.w, img.h), (400, 300)),
        _ => panic!("expected a redaction request"),
    }
    o.apply_redactions(Ok(vec![RectF::new(10.0, 20.0, 50.0, 12.0)]));
    let img = o.compose().unwrap();
    assert_eq!(pixel(&img, 30, 25), [0x0B, 0x0B, 0x0D, 255]);
    assert_ne!(pixel(&img, 5, 5), [0x0B, 0x0B, 0x0D, 255]);
    o.undo();
    assert_eq!(o.annotation_count(), 0);
}

#[test]
fn frame_puts_the_snip_on_a_padded_background() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (300.0, 250.0));
    o.activate(Btn::Frame);
    let img = o.compose().unwrap();
    assert!(img.w > 200 + 40 && img.h > 150 + 40, "{}x{}", img.w, img.h);
    assert!(img.is_opaque());
    o.activate(Btn::Frame);
    assert_eq!(o.compose().unwrap().w, 200);
}

#[test]
fn text_and_scroll_requests_finish_on_selection() {
    let mut o = overlay(Mode::Rect);
    o.opts.quick_text = true;
    drag(&mut o, (100.0, 100.0), (300.0, 250.0));
    assert!(matches!(
        o.take_outcome(),
        Some(Outcome::Finish(Finish::ExtractText, _))
    ));

    let mut o = overlay(Mode::Rect);
    o.opts.scroll = true;
    drag(&mut o, (100.0, 100.0), (300.0, 250.0));
    match o.take_outcome() {
        Some(Outcome::Scroll(r)) => assert_eq!(r, RectI::new(100, 100, 200, 150)),
        _ => panic!("expected a scrolling capture"),
    }
}

#[test]
fn narrow_screens_get_a_two_row_palette() {
    let mut o = overlay(Mode::Rect);
    let (w, h) = (420u32, 800u32);
    o.px = vec![0xFF20_2020u32; (w * h) as usize];
    o.w = w;
    o.h = h;
    drag(&mut o, (60.0, 100.0), (360.0, 400.0));
    o.activate(Btn::Tools);
    let bars = o.bars();
    assert_eq!(bars.palette.len(), 2, "a second row");
    let main = bars.main.as_ref().unwrap();
    for b in bars.iter() {
        assert!(
            b.rect.x >= 0.0 && b.rect.right() <= w as f32,
            "{:?}",
            b.rect
        );
    }
    assert!(main.rect.intersect(&bars.palette[0].rect).is_empty());
    assert!(bars.palette[0]
        .rect
        .intersect(&bars.palette[1].rect)
        .is_empty());
    // Every tool is still reachable.
    let count: usize = bars.palette.iter().map(|b| b.slots.len()).sum();
    assert_eq!(count, super::layout::palette_len());
}

#[test]
fn new_tools_render_incrementally_like_full_frames() {
    let mut o = overlay(Mode::Rect);
    let mut fc = FrameCheck::new(&mut o);
    fc.drag(&mut o, (60.0, 60.0), (640.0, 460.0), "selection");
    o.activate(Btn::Tool(Tool::Step));
    o.pointer_moved(120.0, 120.0);
    o.pointer_button(Button::Left, true);
    o.pointer_button(Button::Left, false);
    fc.step(&mut o, "step marker");
    o.activate(Btn::Tool(Tool::Blur));
    fc.drag(&mut o, (150.0, 150.0), (260.0, 240.0), "blur");
    o.activate(Btn::Tool(Tool::Measure));
    fc.drag(&mut o, (100.0, 400.0), (500.0, 330.0), "measure");
    o.activate(Btn::Tool(Tool::Callout));
    fc.drag(&mut o, (300.0, 300.0), (420.0, 200.0), "callout placed");
    o.text_input("Callout text");
    fc.step(&mut o, "typing a callout");
    o.key(Key::Enter);
    fc.step(&mut o, "callout committed");
}

/// `KRAB_PREVIEW=out.png cargo test --lib preview_new_tools -- --ignored`
#[test]
#[ignore]
fn preview_new_tools() {
    let mut o = overlay(Mode::Rect);
    o.px = (0..W * H)
        .map(|i| {
            let (x, y) = (i % W, i / W);
            if (x / 40 + y / 40) % 2 == 0 {
                0xFFF4_F5F7
            } else {
                0xFFE2_E5EA
            }
        })
        .collect();
    drag(&mut o, (40.0, 40.0), (960.0, 560.0));
    o.activate(Btn::Tool(Tool::Step));
    click(&mut o, (120.0, 120.0));
    click(&mut o, (200.0, 120.0));
    o.activate(Btn::Color(4));
    click(&mut o, (280.0, 120.0));
    o.activate(Btn::Tool(Tool::Callout));
    o.activate(Btn::Color(0));
    drag(&mut o, (420.0, 300.0), (520.0, 160.0));
    o.text_input("Click here first");
    o.key(Key::Enter);
    o.activate(Btn::Tool(Tool::Measure));
    drag(&mut o, (120.0, 420.0), (620.0, 420.0));
    drag(&mut o, (700.0, 220.0), (860.0, 480.0));
    o.activate(Btn::Tool(Tool::Blur));
    drag(&mut o, (120.0, 460.0), (400.0, 540.0));
    o.apply_redactions(Ok(vec![RectF::new(500.0, 440.0, 160.0, 22.0)]));
    o.pointer_moved(500.0, 700.0);
    let mut buf = vec![0u32; (W * H) as usize];
    o.render(&mut buf, W, H);
    let path = std::env::var("KRAB_PREVIEW").unwrap_or_else(|_| "preview.png".into());
    image::save_buffer(
        &path,
        &crate::gfx::argb_to_rgba(&buf),
        W,
        H,
        image::ColorType::Rgba8,
    )
    .unwrap();
}

/// `KRAB_PREVIEW=out cargo test --lib preview_toolbar -- --ignored` writes
/// out-closed.png, out-tools.png and out-more.png.
#[test]
#[ignore]
fn preview_toolbar() {
    let (w, h) = (1100u32, 720u32);
    let mut o = overlay(Mode::Rect);
    o.px = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if (x / 40 + y / 40) % 2 == 0 {
                0xFFF4_F5F7
            } else {
                0xFFE2_E5EA
            }
        })
        .collect();
    o.w = w;
    o.h = h;
    drag(&mut o, (150.0, 80.0), (950.0, 470.0));
    o.activate(Btn::Tool(Tool::Arrow));
    drag(&mut o, (300.0, 300.0), (500.0, 200.0));
    let base = std::env::var("KRAB_PREVIEW").unwrap_or_else(|_| "preview".into());
    let shoot = |o: &mut Overlay, name: &str| {
        let mut buf = vec![0u32; (w * h) as usize];
        o.render(&mut buf, w, h);
        image::save_buffer(
            format!("{base}-{name}.png"),
            &crate::gfx::argb_to_rgba(&buf),
            w,
            h,
            image::ColorType::Rgba8,
        )
        .unwrap();
    };
    o.pointer_moved(1050.0, 680.0);
    shoot(&mut o, "closed");
    let tools = slot_center(o.bars().main.as_ref().unwrap(), Btn::Tools);
    click(&mut o, (tools.x, tools.y));
    let pen = slot_center(&o.bars().palette[0], Btn::Tool(Tool::Pen));
    o.pointer_moved(pen.x, pen.y);
    shoot(&mut o, "tools");
    o.key(Key::Escape);
    let more = slot_center(o.bars().main.as_ref().unwrap(), Btn::More);
    click(&mut o, (more.x, more.y));
    shoot(&mut o, "more");
}

// ---- picking markup and zoom -------------------------------------------------

#[test]
fn blur_stays_editable_moves_resizes_and_deletes() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (600.0, 500.0));
    o.activate(Btn::Tool(Tool::Blur));
    drag(&mut o, (100.0, 100.0), (200.0, 180.0));
    assert_eq!(o.picked, Some(0), "a new shape stays picked");
    let frame = |o: &Overlay| o.annotations[0].frame();

    // With the blur tool still active, the picked blur moves...
    drag(&mut o, (150.0, 140.0), (170.0, 150.0));
    assert_eq!(o.annotation_count(), 1, "dragging it did not draw another");
    assert_eq!(frame(&o), RectF::new(120.0, 110.0, 100.0, 80.0));
    // ...and its bottom-right handle resizes it.
    drag(&mut o, (220.0, 190.0), (260.0, 220.0));
    assert_eq!(frame(&o), RectF::new(120.0, 110.0, 140.0, 110.0));
    assert_eq!(o.selection(), Some(RectI::new(20, 20, 580, 480)));

    o.key(Key::Delete);
    assert_eq!(o.annotation_count(), 0);
    o.undo();
    assert_eq!(frame(&o), RectF::new(120.0, 110.0, 140.0, 110.0));
    o.undo();
    assert_eq!(frame(&o), RectF::new(120.0, 110.0, 100.0, 80.0));
    o.undo();
    assert_eq!(frame(&o), RectF::new(100.0, 100.0, 100.0, 80.0));
}

#[test]
fn select_tool_picks_markup_and_moves_the_area_elsewhere() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (600.0, 500.0));
    o.activate(Btn::Tool(Tool::Arrow));
    drag(&mut o, (100.0, 300.0), (300.0, 300.0));
    o.activate(Btn::Tool(Tool::Rect));
    drag(&mut o, (350.0, 100.0), (450.0, 200.0));
    o.activate(Btn::Tool(Tool::Select));
    assert_eq!(o.picked, Some(1));

    // Clicking the arrow picks it; its end point drags on its own.
    click(&mut o, (200.0, 301.0));
    assert_eq!(o.picked, Some(0));
    drag(&mut o, (300.0, 300.0), (300.0, 400.0));
    match o.annotations[0].shape {
        Shape::Line { a, b, .. } => {
            assert_eq!((a.x, a.y), (100.0, 300.0));
            assert_eq!((b.x, b.y), (300.0, 400.0));
        }
        ref s => panic!("expected a line, got {s:?}"),
    }

    // Empty space un-picks and moves the area, as before.
    drag(&mut o, (500.0, 450.0), (510.0, 460.0));
    assert_eq!(o.picked, None);
    assert_eq!(o.selection(), Some(RectI::new(30, 30, 580, 480)));

    // Escape un-picks before it drops the selection.
    click(&mut o, (350.0, 150.0));
    assert_eq!(o.picked, Some(1));
    o.key(Key::Escape);
    assert_eq!(o.picked, None);
    assert!(o.selection().is_some());
}

#[test]
fn shapes_drawn_inside_a_picked_rectangle_are_new_shapes() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (600.0, 500.0));
    o.activate(Btn::Tool(Tool::Rect));
    drag(&mut o, (100.0, 100.0), (400.0, 400.0));
    drag(&mut o, (200.0, 200.0), (300.0, 300.0));
    assert_eq!(o.annotation_count(), 2);
}

fn menu_items(o: &Overlay) -> Vec<menu::Item> {
    o.menu
        .as_ref()
        .expect("menu open")
        .items
        .iter()
        .flatten()
        .copied()
        .collect()
}

fn run_item(o: &mut Overlay, item: menu::Item) {
    let i = o
        .menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|it| *it == Some(item))
        .unwrap_or_else(|| panic!("{item:?} not in the menu"));
    o.run_menu(i);
}

#[test]
fn right_click_on_markup_offers_its_own_actions() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (600.0, 500.0));
    o.activate(Btn::Tool(Tool::Ellipse));
    drag(&mut o, (100.0, 100.0), (200.0, 200.0));
    o.activate(Btn::Tool(Tool::Pixelate));
    drag(&mut o, (300.0, 300.0), (400.0, 400.0));

    // Empty space: the usual menu.
    right_click(&mut o, Pt::new(500.0, 150.0));
    assert!(!menu_items(&o).contains(&menu::Item::DeleteMarkup));
    o.key(Key::Escape);

    // On the ellipse's outline, with another tool active: it gets picked.
    right_click(&mut o, Pt::new(200.0, 150.0));
    assert_eq!(o.picked, Some(0));
    let items = menu_items(&o);
    assert!(items.contains(&menu::Item::DeleteMarkup));
    assert!(items.contains(&menu::Item::MarkupToFront));
    run_item(&mut o, menu::Item::MarkupToFront);
    assert!(matches!(o.annotations[1].shape, Shape::Ellipse(_)));
    assert_eq!(o.picked, Some(1));

    right_click(&mut o, Pt::new(350.0, 350.0));
    run_item(&mut o, menu::Item::DuplicateMarkup);
    assert_eq!(o.annotation_count(), 3);
    right_click(&mut o, Pt::new(350.0, 350.0));
    run_item(&mut o, menu::Item::DeleteMarkup);
    assert_eq!(o.annotation_count(), 2);
}

#[test]
fn colours_and_sizes_apply_to_the_picked_object() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (600.0, 500.0));
    o.activate(Btn::Tool(Tool::Rect));
    drag(&mut o, (100.0, 100.0), (200.0, 200.0));
    o.activate(Btn::Tool(Tool::Select));
    assert!(
        o.bars().props.is_some(),
        "the picked rectangle shows its colours"
    );
    o.activate(Btn::Color(4));
    assert_eq!(o.annotations[0].color, theme::PALETTE[4]);
    o.activate(Btn::Width(2));
    assert_eq!(o.annotations[0].width, theme::WIDTHS[2]);
    o.undo();
    o.undo();
    assert_eq!(o.annotations[0].color, theme::PALETTE[0]);
}

#[test]
fn arrow_keys_nudge_the_picked_object_as_one_step() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (20.0, 20.0), (600.0, 500.0));
    o.activate(Btn::Tool(Tool::Rect));
    drag(&mut o, (100.0, 100.0), (200.0, 200.0));
    for _ in 0..3 {
        o.key(Key::Right);
    }
    assert_eq!(o.annotations[0].frame().x, 103.0);
    assert_eq!(o.selection(), Some(RectI::new(20, 20, 580, 480)));
    o.undo();
    assert_eq!(o.annotations[0].frame().x, 100.0);
}

#[test]
fn zoom_magnifies_and_maps_the_pointer() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (900.0, 700.0));
    o.pointer_moved(400.0, 300.0);
    o.zoom_by(4.0, Pt::new(400.0, 300.0));
    assert_eq!(o.zoom(), 4.0);
    // The pixel under the pointer stays under it.
    assert_eq!(o.cursor, Pt::new(400.0, 300.0));

    let mut buf = vec![0u32; (W * H) as usize];
    o.render(&mut buf, W, H);
    let at = |x: u32, y: u32| buf[(y * W + x) as usize];
    assert_eq!(at(400, 300), src_px(400, 300));
    assert_eq!(at(403, 303), src_px(400, 300), "one pixel is 4 x 4 now");
    assert_eq!(at(404, 304), src_px(401, 301));

    // Drawing while zoomed lands on the screenshot pixels under the pointer.
    o.activate(Btn::Tool(Tool::Rect));
    drag(&mut o, (400.0, 300.0), (480.0, 380.0));
    assert_eq!(
        o.annotations[0].frame(),
        RectF::new(400.0, 300.0, 20.0, 20.0)
    );

    // Ctrl+0 shows it at actual size again, Ctrl + wheel zooms.
    ctrl_key(&mut o, '0', false);
    assert_eq!(o.zoom(), 1.0);
    o.set_mods(Mods {
        ctrl: true,
        ..Mods::default()
    });
    o.scroll(1.0);
    o.set_mods(Mods::default());
    assert!((o.zoom() - 1.2).abs() < 1e-4);
}

#[test]
fn the_zoomed_view_pans_and_stays_on_the_screenshot() {
    let mut o = overlay(Mode::Rect);
    o.pointer_moved(500.0, 400.0);
    o.zoom_by(2.0, Pt::new(500.0, 400.0));
    assert_eq!(o.view, Pt::new(250.0, 200.0));
    o.pointer_button(Button::Middle, true);
    o.pointer_moved(300.0, 400.0); // drag left: the view moves right
    o.pointer_button(Button::Middle, false);
    assert_eq!(o.view, Pt::new(350.0, 200.0));
    assert!(!o.has_selection(), "panning is not selecting");
    o.pointer_button(Button::Middle, true);
    o.pointer_moved(-3000.0, -3000.0);
    o.pointer_button(Button::Middle, false);
    assert_eq!(o.view, Pt::new(500.0, 400.0), "clamped to the far corner");
    o.scroll(1.0); // the wheel scrolls up
    assert!(o.view.y < 400.0);
}

#[test]
fn editing_markup_renders_incrementally_like_full_frames() {
    let mut o = overlay(Mode::Rect);
    let mut fc = FrameCheck::new(&mut o);
    fc.drag(&mut o, (60.0, 60.0), (640.0, 460.0), "selection");
    o.activate(Btn::Tool(Tool::Blur));
    fc.drag(&mut o, (150.0, 150.0), (260.0, 240.0), "blur");
    fc.drag(&mut o, (200.0, 200.0), (300.0, 260.0), "moving the blur");
    fc.drag(&mut o, (360.0, 300.0), (420.0, 380.0), "resizing the blur");
    o.activate(Btn::Tool(Tool::Select));
    fc.moves(&mut o, (500.0, 400.0), (300.0, 280.0), "hovering markup");
    o.key(Key::Delete);
    fc.step(&mut o, "deleted");
    o.zoom_by(3.0, Pt::new(300.0, 300.0));
    fc.step(&mut o, "zoomed in");
    fc.moves(&mut o, (300.0, 300.0), (350.0, 320.0), "zoomed, moving");
    o.reset_zoom();
    fc.step(&mut o, "back to actual size");
    fc.moves(&mut o, (350.0, 320.0), (200.0, 220.0), "after zooming");
}

/// `KRAB_PREVIEW=out cargo test --lib preview_markup_editing -- --ignored`
/// writes out-picked.png, out-menu.png and out-zoom.png.
#[test]
#[ignore]
fn preview_markup_editing() {
    let mut o = overlay(Mode::Rect);
    o.px = (0..W * H)
        .map(|i| {
            let (x, y) = (i % W, i / W);
            if (x / 40 + y / 40) % 2 == 0 {
                0xFFF4_F5F7
            } else {
                0xFFE2_E5EA
            }
        })
        .collect();
    let base = std::env::var("KRAB_PREVIEW").unwrap_or_else(|_| "preview".into());
    let shoot = |o: &mut Overlay, name: &str| {
        let mut buf = vec![0u32; (W * H) as usize];
        o.render(&mut buf, W, H);
        image::save_buffer(
            format!("{base}-{name}.png"),
            &crate::gfx::argb_to_rgba(&buf),
            W,
            H,
            image::ColorType::Rgba8,
        )
        .unwrap();
    };
    drag(&mut o, (40.0, 40.0), (960.0, 560.0));
    o.activate(Btn::Tool(Tool::Arrow));
    drag(&mut o, (120.0, 400.0), (380.0, 220.0));
    o.activate(Btn::Tool(Tool::Text));
    click(&mut o, (500.0, 120.0));
    o.text_input("Resizable text");
    o.key(Key::Enter);
    o.activate(Btn::Tool(Tool::Blur));
    drag(&mut o, (520.0, 260.0), (820.0, 380.0));
    o.activate(Btn::Tool(Tool::Magnify));
    drag(&mut o, (180.0, 420.0), (330.0, 570.0));
    o.activate(Btn::Tool(Tool::Select));
    o.pointer_moved(300.0, 268.0);
    shoot(&mut o, "picked");
    right_click(&mut o, Pt::new(600.0, 300.0));
    shoot(&mut o, "menu");
    o.key(Key::Escape);
    o.zoom_by(3.0, Pt::new(560.0, 280.0));
    o.pointer_moved(700.0, 500.0);
    shoot(&mut o, "zoom");
}

#[test]
fn the_magnifier_shows_what_lies_under_it_bigger() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (700.0, 600.0));
    o.key(Key::Char('u'));
    assert_eq!(o.tool(), Tool::Magnify);
    // Dragged wider than tall, it still comes out round.
    drag(&mut o, (350.0, 250.0), (450.0, 320.0));
    match o.annotations[0].shape {
        Shape::Magnify { r, zoom } => {
            assert_eq!(r, RectF::new(350.0, 250.0, 100.0, 100.0));
            assert_eq!(zoom, 2.0);
        }
        ref s => panic!("expected a magnifier, got {s:?}"),
    }
    assert_eq!(o.picked, Some(0), "it stays picked like other shapes");

    // 20 px right of the middle shows what lies 10 px right of it.
    let img = o.compose().unwrap();
    let [_, g, b, _] = pixel(&img, 320, 200);
    assert!((g as i32 - (410 & 0xFF)).abs() <= 1, "green {g}");
    assert_eq!(b, (300 & 0xFF) as u8);
    // Outside the lens nothing changed.
    assert_eq!(pixel(&img, 100, 100), [0, 200, 200, 255]);

    // The size buttons set how much bigger.
    o.activate(Btn::Width(2));
    assert!(matches!(o.annotations[0].shape, Shape::Magnify { zoom, .. } if zoom == 3.0));
}

// ---- live markup over a recording -------------------------------------------

fn live() -> Overlay {
    let mut o = Overlay::live(W, H, 1.0, RectI::new(100, 100, 400, 300), theme::PALETTE[0]);
    o.set_drawing(true);
    o
}

fn render_live(o: &mut Overlay) -> Vec<u32> {
    let mut buf = vec![0xDEAD_BEEFu32; (W * H) as usize];
    o.render(&mut buf, W, H);
    buf
}

#[test]
fn live_layer_is_transparent_except_for_markup_and_tools() {
    let mut o = live();
    let buf = render_live(&mut o);
    // Outside the recorded area: nothing at all (clicks go through there).
    assert_eq!(buf[(30 * W + 30) as usize], 0);
    assert_eq!(buf[(780 * W + 30) as usize], 0);
    // Inside: an all but invisible tint that catches the pointer.
    assert_eq!(buf[(250 * W + 300) as usize], 0x0100_0000);
    // The toolbar sits below the area.
    assert!((410..H).any(|y| buf[(y * W + 450) as usize] >> 24 == 0xFF));

    drag(&mut o, (150.0, 150.0), (300.0, 250.0));
    assert_eq!(o.markup().len(), 1, "the stroke is markup");
    let buf = render_live(&mut o);
    assert!((140..260).any(|y| (140..310).any(|x| buf[(y * W + x) as usize] >> 24 > 0x80)));

    // Only showing it: no tools, no tint, the markup stays.
    o.set_drawing(false);
    let buf = render_live(&mut o);
    assert_eq!(buf[(250 * W + 450) as usize], 0);
    assert!(
        (410..H).all(|y| buf[(y * W + 450) as usize] == 0),
        "toolbar gone"
    );
    assert!((140..260).any(|y| (140..310).any(|x| buf[(y * W + x) as usize] >> 24 > 0x80)));
    assert_eq!(o.markup().len(), 1);
}

#[test]
fn live_layer_keeps_the_area_and_escape_ends_drawing() {
    let mut o = live();
    // A press outside the recorded area neither draws nor moves the area.
    drag(&mut o, (700.0, 600.0), (800.0, 700.0));
    assert!(o.markup().is_empty());
    assert_eq!(o.selection(), Some(RectI::new(100, 100, 400, 300)));
    assert!(o.take_outcome().is_none());
    // Tools that need the picture underneath are not offered.
    o.key(Key::Char('b'));
    assert_eq!(o.tool(), Tool::Pen);
    o.key(Key::Escape);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
    assert_eq!(o.selection(), Some(RectI::new(100, 100, 400, 300)));
}

#[test]
fn live_markup_includes_text_while_it_is_typed() {
    let mut o = live();
    o.key(Key::Char('t'));
    click(&mut o, (200.0, 200.0));
    o.text_input("Hi");
    let m = o.markup();
    assert_eq!(m.len(), 1);
    assert!(matches!(&m[0].shape, Shape::Text { text, .. } if text == "Hi"));
    o.activate(Btn::Clear);
    assert!(o.markup().is_empty());
}

#[test]
fn a_sketch_covers_the_screen_and_only_escape_or_done_ends_it() {
    let mut o = Overlay::sketch(W, H, 1.0, theme::PALETTE[0]);
    o.set_drawing(true);
    // The pen works right away, from one corner to the other.
    drag(&mut o, (5.0, 5.0), (W as f32 - 5.0, 300.0));
    assert_eq!(o.markup().len(), 1);
    let buf = render_live(&mut o);
    assert_eq!(buf[(600 * W + 3) as usize], 0x0100_0000, "catches clicks");

    // Enter and a double click must not throw the drawing away.
    o.key(Key::Enter);
    o.key(Key::Char('v'));
    click(&mut o, (400.0, 500.0));
    click(&mut o, (400.0, 500.0));
    assert!(o.take_outcome().is_none());

    // Put aside, only the drawing stays; then it goes on where it was.
    o.set_drawing(false);
    let buf = render_live(&mut o);
    assert_eq!(buf[(600 * W + 3) as usize], 0, "clicks go through");
    assert!(buf.iter().any(|p| p >> 24 > 0x80), "the drawing is there");
    o.set_drawing(true);
    o.key(Key::Char('p'));
    drag(&mut o, (100.0, 400.0), (200.0, 450.0));
    assert_eq!(o.markup().len(), 2);

    o.activate(Btn::Done);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
    o.key(Key::Escape);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
}

#[test]
fn markup_left_on_the_screen_can_be_cleared_without_drawing_again() {
    let mut o = live();
    drag(&mut o, (150.0, 150.0), (300.0, 250.0));
    o.set_drawing(false);
    render_live(&mut o);
    // Put aside, keys no longer reach it: the shortcut clears it directly.
    o.activate(Btn::Clear);
    assert!(o.markup().is_empty());
    assert!(!o.is_drawing());
    assert!(render_live(&mut o).iter().all(|p| *p == 0), "nothing left");
}

#[test]
fn markup_drawn_before_a_recording_goes_with_it() {
    let mut o = overlay(Mode::Rect);
    o.activate(Btn::Kind(Kind::Record));
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    assert_eq!(o.selection(), Some(RectI::new(100, 100, 400, 300)));
    // The pen draws instead of moving the area.
    o.activate(Btn::Tools);
    o.activate(Btn::Tool(Tool::Pen));
    drag(&mut o, (150.0, 150.0), (300.0, 250.0));
    assert_eq!(o.selection(), Some(RectI::new(100, 100, 400, 300)));
    assert_eq!(o.live_markup().len(), 1);
    // Tools that need the frozen picture are not offered.
    o.key(Key::Char('b'));
    assert_eq!(o.tool(), Tool::Pen);
    o.key(Key::Enter);
    assert!(matches!(
        o.take_outcome(),
        Some(Outcome::Record(r)) if r == RectI::new(100, 100, 400, 300)
    ));
}

#[test]
fn qr_corners_and_click_leave_drag_selection_available() {
    let mut o = overlay(Mode::Rect);
    o.px.fill(0xFFFF_FFFF);
    let code = qrcode::QrCode::new(b"only this").unwrap();
    for y in 0..code.width() {
        for x in 0..code.width() {
            if code[(x, y)] == qrcode::Color::Dark {
                for row in 0..6 {
                    let i = (300 + y * 6 + row) * W as usize + 400 + x * 6;
                    o.px[i..i + 6].fill(0xFF00_0000);
                }
            }
        }
    }
    let mut before = vec![0; (W * H) as usize];
    o.render(&mut before, W, H);
    o.scan_qr();
    let deadline = Instant::now() + Duration::from_secs(5);
    while o.qr_pending.is_some() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
        o.tick();
    }
    let mut after = before.clone();
    o.render(&mut after, W, H);
    for x in [395, 531] {
        for y in [295, 431] {
            assert!((y - 4..=y + 4).any(|row| (x - 4..=x + 4).any(|col| {
                let i = row * W as usize + col;
                before[i] != after[i]
            })));
        }
    }
    click(&mut o, (460., 360.));
    assert!(matches!(o.take_outcome(),Some(Outcome::CopyQr(s)) if s=="only this"));
    drag(&mut o, (460., 360.), (600., 500.));
    assert!(o.has_selection());
    assert!(o.take_outcome().is_none());
}

#[test]
fn a_translation_covers_the_line_and_a_click_copies_it() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    let line = crate::ocr::Translation {
        text: "Hallo".into(),
        rect: RectF::new(50.0, 60.0, 120.0, 20.0),
    };
    o.apply_translations(Ok(vec![line]));
    let covered = RectF::new(148.0, 158.0, 124.0, 24.0);
    let boxes: Vec<RectF> = o.annotations.iter().map(|a| a.frame()).collect();
    assert_eq!(boxes[0], covered);
    // The text stays inside the box it replaces.
    assert!(boxes[1].y >= covered.y && boxes[1].bottom() <= covered.bottom() + 0.1);
    assert!(boxes[1].right() <= covered.right());

    click(&mut o, (200.0, 170.0));
    assert!(matches!(o.take_outcome(), Some(Outcome::CopyText(t)) if t == "Hallo"));
    // Undone, there is nothing to copy any more; redone, there is again.
    o.undo();
    assert!(o.annotations.is_empty() && o.translated_strings.is_empty());
    o.redo();
    assert_eq!(o.translated_strings.len(), 1);
}

#[test]
fn searching_languages_survives_finding_none() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    let mut menu = Overlay::button_menu(
        RectF::new(200.0, 200.0, 0.0, 0.0),
        menu::language_items("", "fr"),
    );
    assert_eq!(menu.items[0], Some(menu::Item::TranslateTo("fr", "French")));
    menu.input = menu::MenuInput::Languages;
    o.show_menu(menu);
    for c in "xyz".chars() {
        o.key(Key::Char(c));
    }
    o.key(Key::Down);
    o.key(Key::Enter);
    for _ in 0..3 {
        o.key(Key::Backspace);
    }
    for c in "jap".chars() {
        o.key(Key::Char(c));
    }
    o.key(Key::Enter);
    assert!(matches!(o.take_outcome(), Some(Outcome::Translate(_, l)) if l == "ja"));
}

#[test]
fn an_edited_snip_opens_again_as_it_was() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    o.set_tool(Tool::Arrow);
    drag(&mut o, (150.0, 150.0), (300.0, 250.0));
    o.key(Key::Enter);
    let (_, first) = finished(&mut o);
    let edit = o.edit_state(0).unwrap();
    let json = serde_json::to_string(&edit).unwrap();
    let edit: Edit = serde_json::from_str(&json).unwrap();
    let (px, w, h) = o.take_screen();

    let again = Shot { px, w, h, ..shot() };
    let shared = overlay(Mode::Rect).shared();
    let mut o = Overlay::new(again, &[], Options::default(), shared);
    o.restore_edit(edit);
    o.key(Key::Enter);
    assert_eq!(finished(&mut o).1, first);

    // Another area of the same screen can be picked.
    o.key(Key::Escape);
    drag(&mut o, (600.0, 500.0), (700.0, 560.0));
    assert_eq!(o.selection(), Some(RectI::new(600, 500, 100, 60)));
    assert_eq!(o.annotation_count(), 0);
}

#[test]
fn a_freeform_snip_opens_again_with_its_outline() {
    let mut o = overlay(Mode::Freeform);
    o.pointer_moved(200.0, 200.0);
    o.pointer_button(Button::Left, true);
    for p in [(400.0, 210.0), (390.0, 380.0), (210.0, 350.0)] {
        o.pointer_moved(p.0, p.1);
    }
    o.pointer_button(Button::Left, false);
    let first = o.compose().unwrap();
    let edit = o.edit_state(0).unwrap();
    assert!(edit.lasso.is_some());
    let mut o = overlay(Mode::Rect);
    o.restore_edit(edit);
    assert_eq!(o.compose().unwrap(), first);
}

#[test]
fn a_big_picture_is_edited_at_its_own_size() {
    // Twice as wide as the monitor.
    let (w, h) = (2 * W, 600);
    let px: Vec<u32> = (0..w * h).map(|i| src_px(i % w, i / w)).collect();
    let (k, x, y) = fit(w, h, W, H);
    assert_eq!((k, x, y), (0.5, 0.0, 250.0));
    let screen = Shot {
        px: fitted(&px, w, h, W, H),
        ..shot()
    };
    let shared = overlay(Mode::Rect).shared();
    let mut o = Overlay::new(screen, &[], Options::default(), shared);
    let mut alpha = vec![255u8; (w * h) as usize];
    alpha[0] = 0;
    o.set_picture(Picture {
        w,
        h,
        px: px.clone(),
        alpha: Some(alpha),
        at: RectF::new(x, y, w as f32 * k, h as f32 * k),
    });
    let img = o.export().unwrap();
    assert_eq!((img.w, img.h), (w, h));
    assert_eq!(pixel(&img, 0, 0)[3], 0, "stays see-through");
    assert_eq!(pixel(&img, 1501, 77), [0, (1501 & 0xFF) as u8, 77, 255]);

    // Markup lands where it was drawn, at full size.
    o.annotations.push(Annotation {
        shape: Shape::Fill(RectF::new(500.0, 300.0, 10.0, 10.0)),
        color: Color::rgb(9, 8, 7),
        width: 0.0,
    });
    let img = o.export().unwrap();
    assert_eq!(pixel(&img, 1010, 110), [9, 8, 7, 255]);
    assert_ne!(pixel(&img, 1022, 110), [9, 8, 7, 255]);
}

/// An overlay with a `w` x `h` picture in a window of its own.
fn picture_window(w: u32, h: u32) -> Overlay {
    let (ww, wh) = window_size(w, h, 1.0, 2560, 1440).unwrap();
    let screen = Shot {
        px: vec![0xFF00_0000; (ww * wh) as usize],
        w: ww,
        h: wh,
        ..shot()
    };
    let shared = overlay(Mode::Rect).shared();
    let mut o = Overlay::new(screen, &[], Options::default(), shared);
    o.set_picture_window(Picture {
        w,
        h,
        px: (0..w * h).map(|i| src_px(i % w, i / w)).collect(),
        alpha: None,
        at: RectF::default(),
    });
    o
}

fn resize_to(o: &mut Overlay, w: u32, h: u32) {
    o.render(&mut vec![0u32; (w * h) as usize], w, h);
}

#[test]
fn only_a_picture_as_big_as_the_monitor_covers_it() {
    assert_eq!(window_size(353, 93, 1.0, 2560, 1440), Some((720, 520)));
    assert_eq!(window_size(353, 93, 1.5, 2560, 1440), Some((1080, 780)));
    assert_eq!(window_size(1000, 800, 1.0, 2560, 1440), Some((1096, 976)));
    // A long scrolling capture: the window stays on the monitor.
    assert_eq!(window_size(900, 9000, 1.0, 2560, 1440), Some((996, 1296)));
    assert_eq!(window_size(2560, 1440, 1.0, 2560, 1440), None);
    // No room for a window.
    assert_eq!(window_size(353, 93, 1.0, 750, 500), None);
}

#[test]
fn the_edit_window_has_controls_and_can_be_dragged() {
    use crate::titlebar::Control;
    use winit::window::ResizeDirection;
    let mut o = picture_window(353, 93);
    let at = |o: &mut Overlay, x: f32, y: f32| {
        o.pointer_moved(x, y);
        o.window_hit()
    };
    let w = o.w as f32;
    for (x, control) in [
        (w - 20.0, Control::Close),
        (w - 52.0, Control::Fullscreen),
        (w - 84.0, Control::Minimize),
    ] {
        assert_eq!(at(&mut o, x, 20.0), Some(WindowHit::Control(control)));
    }
    assert_eq!(at(&mut o, 200.0, 20.0), Some(WindowHit::Drag));
    assert_eq!(at(&mut o, 40.0, 300.0), Some(WindowHit::Drag));
    let east = WindowHit::Resize(ResizeDirection::East);
    assert_eq!(at(&mut o, w - 1.0, 300.0), Some(east));
    // The picture, its handles and the toolbar do what they always do.
    let sel = o.selection().unwrap().to_f();
    let bar = o.bars().main.unwrap().rect.center();
    for p in [sel.center(), Pt::new(sel.x - 3.0, sel.y - 3.0), bar] {
        assert_eq!(at(&mut o, p.x, p.y), None, "{p:?}");
    }
    // Full screen: nothing to resize, and Esc goes back to the window.
    o.set_fullscreen(true);
    assert_ne!(at(&mut o, w - 1.0, 300.0), Some(east));
    o.key(Key::Escape);
    assert!(matches!(o.take_outcome(), Some(Outcome::LeaveFullscreen)));
    o.set_fullscreen(false);
    o.key(Key::Escape);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
}

#[test]
fn resizing_the_edit_window_keeps_picture_and_markup() {
    let mut o = picture_window(800, 600);
    let before = o.export().unwrap();
    assert_eq!((before.w, before.h), (800, 600));
    let at = o.picture.as_ref().unwrap().at;
    assert_eq!((at.w, at.h), (800.0, 600.0), "actual size");
    o.checkpoint();
    o.annotations.push(Annotation {
        shape: Shape::Fill(RectF::new(at.x + 100.0, at.y + 200.0, 40.0, 40.0)),
        color: Color::rgb(9, 8, 7),
        width: 0.0,
    });
    let marked = o.export().unwrap();
    assert_eq!(pixel(&marked, 120, 220), [9, 8, 7, 255]);

    // Full screen: the same size, in the middle of more room.
    resize_to(&mut o, 2560, 1440);
    assert_eq!(o.picture.as_ref().unwrap().at.w, 800.0);
    assert_eq!(o.export().unwrap(), marked);
    // Too small for it: shown smaller, the result stays as big as it was.
    resize_to(&mut o, 720, 520);
    assert!(o.picture.as_ref().unwrap().at.w < 800.0);
    let small = o.export().unwrap();
    assert_eq!((small.w, small.h), (800, 600));
    assert_eq!(pixel(&small, 120, 220), [9, 8, 7, 255]);
    assert_ne!(pixel(&small, 95, 220), [9, 8, 7, 255]);
    // And back, with undo still knowing what was there.
    resize_to(&mut o, 2560, 1440);
    o.undo();
    assert_eq!(o.export().unwrap(), before);
}

#[test]
fn the_edit_window_always_has_the_picture_selected() {
    let mut o = picture_window(800, 600);
    let whole = o.selection();
    o.clear_selection();
    resize_to(&mut o, 900, 800);
    assert!(o.has_selection());
    o.key(Key::Char('v'));
    o.set_mods(Mods {
        ctrl: true,
        ..Mods::default()
    });
    o.key(Key::Char('a'));
    assert_eq!(o.export().map(|i| (i.w, i.h)), Some((800, 600)));
    assert!(whole.is_some());
}

#[test]
fn every_way_to_close_an_edit_asks_about_changes() {
    let mark = || Annotation {
        shape: Shape::Fill(RectF::new(300.0, 200.0, 10.0, 10.0)),
        color: Color::rgb(9, 8, 7),
        width: 0.0,
    };
    // A picture as big as the monitor has no window of its own.
    let mut big = overlay(Mode::Rect);
    big.set_picture(Picture {
        w: W,
        h: H,
        px: vec![0xFF2A_2B30; (W * H) as usize],
        alpha: None,
        at: RectF::new(0.0, 0.0, W as f32, H as f32),
    });
    // A full capture that had markup already.
    let mut full = overlay(Mode::Rect);
    full.restore_edit(Edit {
        monitor: 0,
        rect: RectF::new(100.0, 100.0, 400.0, 300.0),
        window: None,
        lasso: None,
        framed: false,
        markup: vec![mark()],
    });
    for mut o in [big, full, picture_window(800, 600)] {
        // Unchanged: there is nothing to ask.
        assert!(!o.has_changes());
        o.activate(Btn::Cancel);
        assert!(!o.is_asking());
        assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
        o.checkpoint();
        o.annotations.push(mark());
        for close in [
            |o: &mut Overlay| o.activate(Btn::Cancel),
            |o: &mut Overlay| o.key(Key::Escape),
        ] {
            close(&mut o);
            assert!(o.is_asking() && o.take_outcome().is_none());
            o.key(Key::Escape);
            assert!(!o.is_asking());
        }
    }
    // A new snip closes right away, unless something was drawn on it.
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    o.activate(Btn::Cancel);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
    o.annotations.push(mark());
    o.activate(Btn::Cancel);
    assert!(o.is_asking() && o.take_outcome().is_none());
    o.key(Key::Enter);
    let saved = o.take_outcome();
    assert!(matches!(saved, Some(Outcome::Finish(Finish::SaveCopy, _))));
}

#[test]
fn the_tools_of_the_edit_window_never_move() {
    let places = |o: &Overlay| -> Vec<(Btn, RectF)> {
        let bars = o.bars();
        let slots = bars.iter().flat_map(|b| &b.slots);
        slots.map(|s| (s.btn, s.rect)).collect()
    };
    // Different pictures, the same window.
    let mut a = picture_window(353, 93);
    let mut b = picture_window(60, 300);
    assert_eq!(places(&a), places(&b));
    // Nor when the picture is cropped.
    b.sel.as_mut().unwrap().rect.h = 50.0;
    assert_eq!(places(&a), places(&b));
    // Everything fits next to each other, colours included.
    a.key(Key::Char('p'));
    let bars = a.bars();
    assert!(bars.props.is_some());
    let rects: Vec<RectF> = bars.iter().map(|b| b.rect).collect();
    let at = a.picture.as_ref().unwrap().at;
    for (i, r) in rects.iter().enumerate() {
        assert!(r.x >= 0.0 && r.right() <= a.w as f32 && r.bottom() <= a.h as f32);
        assert!(r.round().intersect(&at.round()).is_empty());
        for other in &rects[i + 1..] {
            assert!(r.round().intersect(&other.round()).is_empty());
        }
    }
}

#[test]
fn the_selection_stays_on_the_edited_picture() {
    // Shown smaller than it is, so its edges are between two pixels.
    let mut o = picture_window(2559, 1300);
    let at = o.picture.as_ref().unwrap().at;
    assert!(at.w < 2559.0);
    let size = |o: &Overlay| o.export().map(|i| (i.w, i.h)).unwrap();
    let c = at.center();
    assert_eq!(o.sel.as_ref().unwrap().rect, at);
    o.pointer_moved(c.x, c.y);
    assert_eq!(o.cursor_kind(), CursorKind::Default, "nowhere to move it");
    drag(&mut o, (c.x, c.y), (c.x + 200.0, c.y + 90.0));
    for key in [Key::Left, Key::Right, Key::Up, Key::Down] {
        o.key(key);
    }
    assert_eq!(o.sel.as_ref().unwrap().rect, at);
    assert_eq!(size(&o), (2559, 1300));
    assert!(!o.has_changes());

    // A crop moves, but not off the picture.
    drag(&mut o, (at.right(), at.bottom()), (c.x, c.y));
    let crop = o.sel.as_ref().unwrap().rect;
    assert!(crop.w < at.w && crop.h < at.h);
    drag(&mut o, (at.x + 50.0, at.y + 50.0), (5000.0, 5000.0));
    let r = o.sel.as_ref().unwrap().rect;
    assert!((r.right() - at.right()).abs() < 0.01 && (r.bottom() - at.bottom()).abs() < 0.01);
    assert_eq!((r.w, r.h), (crop.w, crop.h));
    // Nor can it be made bigger than the picture.
    drag(&mut o, (r.x, r.y), (-300.0, 45.0));
    let r = o.sel.as_ref().unwrap().rect;
    assert!((r.w - at.w).abs() < 0.01 && (r.h - at.h).abs() < 0.01);
    assert_eq!(size(&o), (2559, 1300));
}

#[test]
fn closing_the_edit_window_asks_about_changes() {
    // Nothing changed: it just closes.
    let mut o = picture_window(353, 93);
    o.request_close();
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));

    let mark = Annotation {
        shape: Shape::Fill(RectF::new(300.0, 200.0, 10.0, 10.0)),
        color: Color::rgb(9, 8, 7),
        width: 0.0,
    };
    let press = |o: &mut Overlay, i: usize| {
        let at = o.question_layout().1[i].0.center();
        click(o, (at.x, at.y));
        o.take_outcome()
    };
    let mut o = picture_window(353, 93);
    o.checkpoint();
    o.annotations.push(mark);
    o.key(Key::Escape);
    assert!(o.is_asking() && o.take_outcome().is_none());
    // Other keys and clicks do nothing while it asks.
    o.key(Key::Char('p'));
    click(&mut o, (30.0, 300.0));
    assert!(o.is_asking() && o.tool() == Tool::Select);
    // Cancel goes back to the picture as it was.
    assert!(press(&mut o, 0).is_none());
    assert!(!o.is_asking() && o.annotation_count() == 1);
    o.request_close();
    assert!(matches!(press(&mut o, 1), Some(Outcome::Cancel)));
    o.request_close();
    let saved = press(&mut o, 2);
    assert!(matches!(saved, Some(Outcome::Finish(Finish::SaveCopy, _))));
    // Replacing is only offered for a file.
    assert_eq!(o.question_layout().1.len(), 3);
    o.set_replaceable(true);
    o.request_close();
    let saved = press(&mut o, 3);
    assert!(matches!(saved, Some(Outcome::Finish(Finish::Save, _))));
    // Undone: nothing to lose any more. A crop counts as a change.
    o.undo();
    assert!(!o.has_changes());
    o.sel.as_mut().unwrap().rect.w -= 20.0;
    assert!(o.has_changes());
}

/// `KRAB_PREVIEW=out cargo test --lib preview_small_picture -- --ignored`
/// writes out-edit.png, out-edit-tools.png and out-edit-menu.png.
#[test]
#[ignore]
fn preview_small_picture() {
    let base = std::env::var("KRAB_PREVIEW").unwrap_or_else(|_| "preview".into());
    let shoot = |o: &mut Overlay, name: &str| {
        let (w, h) = (o.w, o.h);
        let mut buf = vec![0u32; (w * h) as usize];
        o.render(&mut buf, w, h);
        let rgba = crate::gfx::argb_to_rgba(&buf);
        let path = format!("{base}-{name}.png");
        image::save_buffer(path, &rgba, w, h, image::ColorType::Rgba8).unwrap();
    };
    let mut o = picture_window(1200, 700);
    let close = Pt::new(o.w as f32 - 20.0, 20.0);
    o.pointer_moved(close.x, close.y);
    shoot(&mut o, "edit");
    o.pointer_moved(close.x - 32.0, close.y);
    shoot(&mut o, "edit-hover");
    let more = o.bars().top[0].slots[2].rect.center();
    o.pointer_moved(more.x, more.y);
    o.zoom_by(2.5, Pt::new(600.0, 300.0));
    shoot(&mut o, "edit-more");
    let mut o = picture_window(353, 93);
    o.key(Key::Char('p'));
    let pen = o.bars().main.unwrap().slots[1].rect.center();
    o.pointer_moved(pen.x, pen.y);
    shoot(&mut o, "edit-tools");
    o.opts.frame = Some(o.opts.frame_colors);
    o.set_replaceable(true);
    o.request_close();
    shoot(&mut o, "edit-ask");
    let mut o = picture_window(353, 93);
    let c = o.selection().unwrap().to_f().center();
    o.pointer_moved(c.x, c.y);
    o.pointer_button(Button::Right, true);
    o.pointer_button(Button::Right, false);
    shoot(&mut o, "edit-menu");
}

#[test]
fn a_restored_snip_survives_the_window_settling() {
    let mut o = overlay(Mode::Rect);
    o.restore_edit(Edit {
        monitor: 0,
        rect: RectF::new(100.0, 100.0, 200.0, 80.0),
        window: None,
        lasso: None,
        framed: false,
        markup: Vec::new(),
    });
    let render = |o: &mut Overlay, w: u32, h: u32| {
        o.render(&mut vec![0u32; (w * h) as usize], w, h);
        o.selection()
    };
    assert_eq!(
        render(&mut o, W / 2, H / 2),
        Some(RectI::new(50, 50, 100, 40))
    );
    assert_eq!(render(&mut o, W, H), Some(RectI::new(100, 100, 200, 80)));
}

/// An icon of one colour per window.
fn test_icon(id: u64) -> Option<WindowImage> {
    (id != 3).then(|| WindowImage {
        w: 4,
        h: 4,
        px: vec![0xFF00_0000 | id as u32; 16],
    })
}

/// Window mode with `n` windows titled "app 1" and so on, side by side along
/// the bottom, and one without a title on top.
fn app_overlay(n: u64, kind: Kind) -> Overlay {
    app_overlay_with_ids(n, kind, 0)
}

fn app_overlay_with_ids(n: u64, kind: Kind, offset: u64) -> Overlay {
    let mut wins = vec![WinInfo {
        rect: RectI::new(0, 760, 1000, 40),
        title: String::new(),
        id: offset + 99,
    }];
    wins.extend((1..=n).map(|id| WinInfo {
        rect: RectI::new(id as i32 * 40, 500, 30, 100),
        title: format!("app {id}"),
        id: offset + id,
    }));
    // Behind the first one.
    wins.push(WinInfo {
        rect: RectI::new(42, 510, 20, 50),
        title: "behind".into(),
        id: offset + 50,
    });
    let opts = Options {
        window_icon: Some(test_icon),
        ..Options::default()
    };
    let shared = Shared {
        mode: Mode::Window,
        kind,
        delay: 3,
        lifetime: None,
    };
    Overlay::new(shot(), &wins, opts, shared)
}

fn listed(o: &Overlay) -> Vec<String> {
    let list = o.bars().apps.expect("the list shows");
    let title = |(i, _): &(usize, RectF)| o.apps[*i].title.clone();
    list.rows.iter().map(title).collect()
}

#[test]
fn a_window_is_picked_from_the_list() {
    let mut o = app_overlay(3, Kind::Snip);
    let mut want = vec!["app 1", "app 2", "app 3"];
    if crate::platform::RENDERS_WINDOWS {
        want.push("behind");
    }
    assert_eq!(listed(&o), want);
    let row = o.bars().apps.unwrap().rows[1].1.center();
    o.pointer_moved(row.x, row.y);
    assert_eq!(o.hover_window, Some(RectI::new(80, 500, 30, 100)));
    assert_eq!(o.cursor_kind(), CursorKind::Pointer);
    click(&mut o, (row.x, row.y));
    assert_eq!(o.selection(), Some(RectI::new(80, 500, 30, 100)));
    assert!(o.bars().apps.is_none());
}

#[test]
fn window_pickers_share_groups_and_route_previews_and_picks() {
    let windows = [
        WinInfo {
            rect: RectI::new(50, 500, 140, 120),
            title: "Right".into(),
            id: 1,
        },
        WinInfo {
            rect: RectI::new(-950, 500, 140, 120),
            title: "Left".into(),
            id: 2,
        },
        WinInfo {
            rect: RectI::new(-90, 400, 110, 60),
            title: "Across".into(),
            id: 3,
        },
    ];
    let shared = Shared {
        mode: Mode::Window,
        kind: Kind::Snip,
        delay: 3,
        lifetime: None,
    };
    let opts = Options {
        quick_copy: true,
        ..Options::default()
    };
    let mut left = shot();
    left.native.x = -(W as i32);
    left.scale = 1.5;
    let mut a = Overlay::new(shot(), &windows, opts.clone(), shared);
    let mut b = Overlay::new(left, &windows, opts, shared);
    Overlay::link_apps([&mut a, &mut b].into_iter());
    assert_eq!(listed(&a), ["Right", "Left", "Across"]);
    assert_eq!(listed(&a), listed(&b));
    let list = a.bars().apps.unwrap();
    assert_eq!(list.headers.len(), 2);
    assert_eq!(list.headers[0].0, 0);
    assert_eq!(list.headers[1].0, 1);
    let header = list.headers[1].1.center();
    click(&mut a, (header.x, header.y));
    assert!(a.app_preview().is_none());
    assert!(a.take_remote_pick().is_none());
    assert!(!a.has_selection());

    let row = list.rows[1].1.center();
    a.pointer_moved(row.x, row.y);
    assert_eq!(a.app_preview(), Some((1, 2)));
    b.set_remote_preview(Some(2));
    let mut buf = vec![0; (W * H) as usize];
    let pixel = (550 * W + 100) as usize;
    a.render(&mut buf, W, H);
    assert_eq!(buf[pixel], render::dim(src_px(100, 550)));
    b.render(&mut buf, W, H);
    assert_eq!(buf[pixel], src_px(100, 550));
    b.set_remote_preview(None);
    b.render(&mut buf, W, H);
    assert_eq!(buf[pixel], render::dim(src_px(100, 550)));

    click(&mut a, (row.x, row.y));
    assert_eq!(a.take_remote_pick(), Some((1, 2)));
    assert!(a.take_remote_pick().is_none());
    assert!(!a.has_selection());
    assert!(b.select_window_id(2));
    assert_eq!(b.selection(), Some(RectI::new(50, 500, 140, 120)));
    let (kind, img) = finished(&mut b);
    assert_eq!(kind, Finish::Copy);
    assert_eq!((img.w, img.h), (140, 120));
}

#[test]
fn grouped_window_list_scrolls_by_app_and_skips_headings() {
    let mut a = app_overlay(15, Kind::Record);
    // Distinct handles for the second screen, even for identical titles.
    let mut b = app_overlay_with_ids(2, Kind::Record, 100);
    Overlay::link_apps([&mut a, &mut b].into_iter());
    let list = a.bars().apps.unwrap();
    assert_eq!(list.headers.len(), 1);
    let row = list.rows[0].1.center();
    a.pointer_moved(row.x, row.y);
    a.scroll(-100.0);
    let list = a.bars().apps.unwrap();
    assert_eq!(list.headers.len(), 2);
    assert_eq!(list.headers[0].0, 0);
    assert_eq!(list.headers[1].0, 1);
    assert_eq!(a.apps[list.rows.last().unwrap().0].id, 102);
    a.scroll(100.0);
    a.key(Key::Up);
    assert_eq!(a.app_preview(), Some((1, 102)));
    a.key(Key::Down);
    assert_eq!(a.app_preview(), Some((0, 1)));
    for _ in 0..15 {
        a.key(Key::Down);
    }
    assert_eq!(a.app_preview(), Some((1, 101)));
    let list = a.bars().apps.unwrap();
    assert!(list.rows.iter().any(|(i, _)| Some(*i) == a.app_hover));
    a.key(Key::Enter);
    assert_eq!(a.take_remote_pick(), Some((1, 101)));
}

#[test]
fn the_list_only_shows_in_window_mode() {
    let mut o = app_overlay(2, Kind::Snip);
    o.key(Key::Char('r'));
    assert!(o.bars().apps.is_none());
    o.key(Key::Char('w'));
    assert!(o.bars().apps.is_some());
    assert!(overlay(Mode::Window).bars().apps.is_none());
    // A recording shows what covers a window, so hidden ones are left out.
    assert_eq!(listed(&app_overlay(2, Kind::Record)), ["app 1", "app 2"]);
}

#[test]
fn the_list_is_used_with_wheel_and_keys() {
    let mut o = app_overlay(12, Kind::Record);
    assert_eq!(listed(&o).len(), 8);
    let at = o.bars().apps.unwrap().rows[0].1.center();
    o.pointer_moved(at.x, at.y);
    o.scroll(-3.0);
    assert_eq!(listed(&o)[0], "app 4");
    assert_eq!(o.apps[o.app_hover.unwrap()].title, "app 4");
    o.scroll(-50.0);
    assert_eq!(listed(&o)[7], "app 12");
    o.scroll(50.0);
    assert_eq!(listed(&o)[0], "app 1");

    // Up from the first row goes to the last one and shows it.
    o.key(Key::Up);
    assert_eq!(listed(&o)[7], "app 12");
    o.key(Key::Down);
    o.key(Key::Down);
    assert_eq!(listed(&o)[0], "app 1");
    o.key(Key::Enter);
    assert_eq!(o.selection(), Some(RectI::new(80, 500, 30, 100)));
}

fn render_with_icons(o: &mut Overlay) -> Vec<u32> {
    let mut buf = vec![0u32; (W * H) as usize];
    o.render(&mut buf, W, H);
    let end = Instant::now() + Duration::from_secs(5);
    while matches!(o.icons, apps::Icons::Loading(_)) && Instant::now() < end {
        assert!(o.next_wakeup().is_some());
        o.tick();
    }
    o.render(&mut buf, W, H);
    buf
}

#[test]
fn grouped_rows_show_app_icons_and_continuous_guides() {
    let mut a = app_overlay(2, Kind::Record);
    let mut b = app_overlay_with_ids(2, Kind::Record, 100);
    Overlay::link_apps([&mut a, &mut b].into_iter());
    for overlay in [&mut a, &mut b] {
        overlay.px.fill(0xFF28_2828);
        let buf = render_with_icons(overlay);
        let pixel = |x: f32, y: f32| buf[(y as u32 * W + x as u32) as usize];
        let list = overlay.bars().apps.unwrap();
        for &(i, r) in &list.rows {
            let id = overlay.apps[i].id as u32;
            assert_eq!(pixel(r.x + 38.0, r.center().y), 0xFF00_0000 | id);
        }
        for group in list.rows.chunks_exact(2) {
            let first = group[0].1;
            let x = first.x + 16.0;
            for y in first.center().y as u32..group[1].1.center().y as u32 {
                assert_ne!(pixel(x, y as f32), pixel(x + 2.0, y as f32));
            }
        }
    }
}

#[test]
fn icons_arrive_in_the_background() {
    let mut o = app_overlay(3, Kind::Snip);
    let buf = render_with_icons(&mut o);
    let r = o.bars().apps.unwrap().rows[1].1;
    let (x, y) = (r.x as u32 + 16, r.center().y as u32);
    assert_eq!(buf[(y * W + x) as usize], 0xFF00_0002);
    let without: Vec<u64> = o
        .apps
        .iter()
        .filter(|a| a.icon.get().is_some_and(Option::is_none))
        .map(|a| a.id)
        .collect();
    assert_eq!(without, [3]);
}

#[test]
fn lifetime_can_be_typed_scrolled_and_toggled_in_the_overlay() {
    let mut o = overlay(Mode::Rect);
    assert_eq!(o.shared().lifetime, None);

    // Before selecting, 'l' opens the lifetime picker where you can type seconds.
    o.key(Key::Char('l'));
    assert!(o.menu.as_ref().is_some_and(|m| m.is_lifetime()));
    o.key(Key::Char('4'));
    o.key(Key::Char('5'));
    o.key(Key::Enter);
    assert_eq!(o.shared().lifetime, Some(45));
    assert!(o.menu.is_none());

    // After selecting, Ctrl+L opens the lifetime picker too (e.g. type "2m").
    drag(&mut o, (50.0, 50.0), (200.0, 150.0));
    o.set_mods(Mods {
        ctrl: true,
        ..Mods::default()
    });
    o.key(Key::Char('l'));
    o.set_mods(Mods::default());
    assert!(o.menu.as_ref().is_some_and(|m| m.is_lifetime()));
    o.key(Key::Char('2'));
    o.key(Key::Char('m'));
    o.key(Key::Enter);
    assert_eq!(o.shared().lifetime, Some(120));

    // Wheel over the lifetime button steps through presets.
    let slot = o
        .bars()
        .main
        .as_ref()
        .unwrap()
        .slots
        .iter()
        .find(|s| s.btn == Btn::Lifetime)
        .unwrap()
        .rect;
    o.pointer_moved(slot.center().x, slot.center().y);
    o.scroll(1.0);
    assert_eq!(o.shared().lifetime, Some(300));

    // Right-clicking the lifetime button toggles it off and back to default.
    right_click(&mut o, slot.center());
    assert_eq!(o.shared().lifetime, None);
    right_click(&mut o, slot.center());
    assert_eq!(o.shared().lifetime, Some(30));
}

// ---- fill, quick sketches and saving a drawing ------------------------------

fn sketch() -> Overlay {
    let mut o = Overlay::sketch(W, H, 1.0, theme::PALETTE[0]);
    o.set_drawing(true);
    o
}

#[test]
fn fill_colours_the_inside_of_a_drawn_shape_below_its_outline() {
    let mut o = sketch();
    o.key(Key::Char('r'));
    drag(&mut o, (200.0, 200.0), (400.0, 350.0));
    o.key(Key::Char('d'));
    assert_eq!(o.tool(), Tool::Fill);
    o.activate(Btn::Color(4));
    let blue = theme::PALETTE[4].to_u32();
    click(&mut o, (300.0, 280.0));
    assert_eq!(o.annotation_count(), 2);
    assert!(matches!(o.annotations[0].shape, Shape::Area(_)), "below");
    let buf = render_live(&mut o);
    let at = |x: u32, y: u32| buf[(y * W + x) as usize];
    assert_eq!(at(300, 280), blue);
    assert_eq!(at(200, 280), theme::PALETTE[0].to_u32(), "outline on top");
    assert_eq!(at(150, 280), 0x0100_0000, "outside is untouched");
    // No gap between the colour and the outline.
    for x in 200..300 {
        assert_eq!(at(x, 280) >> 24, 0xFF, "gap at {x}");
    }

    // Another colour on top, undone again; the filled area can be picked.
    o.activate(Btn::Color(0));
    click(&mut o, (300.0, 280.0));
    assert_eq!(o.annotation_count(), 3);
    o.undo();
    assert_eq!(o.annotation_count(), 2);
    o.key(Key::Char('v'));
    click(&mut o, (300.0, 280.0));
    assert_eq!(o.picked, Some(0));
}

#[test]
fn fill_never_covers_the_whole_live_screen() {
    let mut o = sketch();
    drag(&mut o, (200.0, 200.0), (400.0, 350.0));
    o.key(Key::Char('d'));
    click(&mut o, (600.0, 500.0));
    assert_eq!(o.annotation_count(), 1);
    assert!(o.flash.is_some(), "it says why");
}

#[test]
fn fill_on_a_snip_stops_where_the_picture_changes() {
    let mut o = overlay(Mode::Rect);
    o.px.fill(0xFFFF_FFFF);
    for y in 200..260 {
        for x in 200..300 {
            o.px[y * W as usize + x] = 0xFF20_4060;
        }
    }
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    o.key(Key::Char('d'));
    click(&mut o, (250.0, 230.0));
    let img = o.compose().unwrap();
    let c = theme::PALETTE[0];
    let red = [c.r, c.g, c.b, 255];
    assert_eq!(pixel(&img, 100, 100), red);
    assert_eq!(pixel(&img, 199, 159), red);
    assert_eq!(pixel(&img, 200, 159), [255; 4]);
    assert_eq!(pixel(&img, 99, 100), [255; 4]);
}

#[test]
fn a_quick_sketch_shows_only_the_drawing_and_ignores_the_held_keys() {
    let mut o = Overlay::quick_sketch(W, H, 1.0, theme::PALETTE[0]);
    o.set_drawing(true);
    let buf = render_live(&mut o);
    assert!(buf.iter().all(|p| *p == 0x0100_0000), "no toolbar, no frame");
    // Alt and Shift are held: they must not straighten the stroke.
    o.set_mods(Mods {
        shift: true,
        ctrl: false,
        alt: true,
    });
    drag(&mut o, (200.0, 200.0), (400.0, 350.0));
    let m = o.markup();
    assert!(matches!(&m[0].shape, Shape::Stroke { pts, .. } if pts.len() > 2));
    // Shapes are not picked: the next one can start on top of the last.
    o.key(Key::Char('R'));
    drag(&mut o, (500.0, 200.0), (700.0, 350.0));
    drag(&mut o, (500.0, 200.0), (600.0, 300.0));
    assert_eq!(o.markup().len(), 3);
    o.key(Key::Char('t'));
    assert_eq!(o.tool(), Tool::Rect, "nothing to type with");
    o.key(Key::Escape);
    assert!(matches!(o.take_outcome(), Some(Outcome::Cancel)));
}

#[test]
fn a_sketch_is_saved_alone_or_with_the_screen() {
    let mut o = sketch();
    let ctrl = |shift| Mods {
        shift,
        ctrl: true,
        alt: false,
    };
    o.set_mods(ctrl(false));
    o.key(Key::Char('s'));
    assert!(o.take_outcome().is_none(), "nothing drawn yet");
    o.set_mods(Mods::default());
    drag(&mut o, (200.0, 200.0), (400.0, 350.0));

    o.set_mods(ctrl(false));
    o.key(Key::Char('s'));
    assert!(matches!(
        o.take_outcome(),
        Some(Outcome::WithScreen(Finish::SaveCopy))
    ));
    o.set_mods(ctrl(true));
    o.key(Key::Char('S'));
    let (kind, img) = finished(&mut o);
    assert_eq!(kind, Finish::SaveDrawing);
    assert!(img.w > 200 && img.w < 230 && img.h > 150 && img.h < 180);
    assert_eq!(pixel(&img, img.w - 1, 0)[3], 0, "see-through");
    let c = theme::PALETTE[0];
    assert_eq!(
        pixel(&img, img.w / 2, img.h / 2),
        [c.r, c.g, c.b, 255],
        "the stroke"
    );
    // It is still there to go on with.
    assert_eq!(o.markup().len(), 1);
    assert!(o.is_drawing());

    // The same from the button.
    o.set_mods(Mods::default());
    let at = slot_center(o.bars().main.as_ref().unwrap(), Btn::Save);
    click(&mut o, (at.x, at.y));
    let (_, rows) = o.menu_layout().unwrap();
    let row = rows[1].unwrap().center();
    click(&mut o, (row.x, row.y));
    assert_eq!(finished(&mut o).0, Finish::SaveDrawing);
}

#[test]
fn a_snip_can_be_saved_as_the_drawing_alone() {
    let mut o = overlay(Mode::Rect);
    drag(&mut o, (100.0, 100.0), (600.0, 500.0));
    o.key(Key::Char('r'));
    drag(&mut o, (200.0, 200.0), (400.0, 350.0));
    o.set_mods(Mods {
        shift: true,
        ctrl: true,
        alt: false,
    });
    o.key(Key::Char('S'));
    let (kind, img) = finished(&mut o);
    assert_eq!(kind, Finish::SaveDrawing);
    assert_eq!(pixel(&img, img.w / 2, img.h / 2)[3], 0, "no screenshot in it");
}
