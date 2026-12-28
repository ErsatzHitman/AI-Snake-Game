//! The parts around the capture screen: snap targets, output frames, sprites, names, and what no
//! platform should ever send.

use enquadre_core::capture::*;
use tear_pbt::prelude::*;

fn wild() -> Gen<i32> {
    gens::frequency([(3, gens::i32_range(-50..=500)), (1, gens::i32_range(i32::MIN..=i32::MAX)), (1, gens::constant_from([
        i32::MIN, i32::MIN + 1, -1, 0, 1, 65535, 65536, 0x0fff_ffff, 0x1000_0000, i32::MAX,
    ]))])
}

fn wild_rect() -> Gen<Rect> {
    let wild = gens::tuple((wild(), wild(), wild(), wild())).map(|(a, b, c, d)| Rect::new(a, b, c, d));
    gens::one_of([rect_in(-60, 400), wild])
}

fn rect_in(low: i32, high: i32) -> Gen<Rect> {
    let side = || gens::tuple((gens::i32_range(low..=high), gens::i32_range(low..=high)));
    gens::tuple((side(), side())).map(|((a, b), (c, d))| Rect::new(a.min(b), c.min(d), a.max(b), c.max(d)))
}

fn wild_scale() -> Gen<f32> {
    let odd = gens::constant_from([0., -1., 0.1, 8., 9., 1e30, f32::NAN, f32::INFINITY, f32::NEG_INFINITY]);
    gens::frequency([(3, gens::constant_from([1., 1.25, 1.5, 2., 3.])), (2, odd), (1, gens::f32_range(-10.0..=10.))])
}

fn meet(a: Rect, b: Rect) -> Rect {
    Rect::new(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
}

fn has(r: Rect, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn holds(outer: Rect, r: Rect) -> bool {
    meet(outer, r) == r && r.left < r.right && r.top < r.bottom
}

fn press(key: &str) -> KeyPress {
    KeyPress { key: key.to_owned(), ..Default::default() }
}

fn screen(options: Options, output: &Output) -> Session {
    let mut session = Session::new(options).unwrap();
    assert!(session.add(output, &vec![90; (output.width * output.height * 4) as usize]).unwrap());
    session
}

// ---- Targets

#[tear_pbt::test]
fn a_displays_targets_are_its_windows_scaled() {
    let scale = gens::constant_from([1., 1.25, 1.5, 2., 3.]);
    let display = rect_in(-600, 900).filter(|r| r.width() > 0 && r.height() > 0);
    // Some are about as thin as those that are left out.
    let window = gens::tuple((rect_in(-700, 1000), gens::option(gens::i32_range(7..=10)), gens::bool())).map(|(r, thin, flat)| match thin {
        None => r,
        Some(side) if flat => Rect::new(r.left, r.top, r.right, r.top + side),
        Some(side) => Rect::new(r.left, r.top, r.left + side, r.bottom),
    });
    property((gens::vec(window, 0..=6), display, scale), |cx, (windows, display, scale)| {
        let targets = display_targets(&windows, display, scale).unwrap();
        let px = |v: i32| (v as f32 * scale) as i32;
        let mut expected = vec![];
        for w in windows {
            let r = meet(w, display);
            if r.left < r.right && r.top < r.bottom && r.width() > 8 && r.height() > 8 {
                let (x, y) = (display.left, display.top);
                expected.push(Rect::new(px(r.left - x), px(r.top - y), px(r.right - x), px(r.bottom - y)));
            }
        }
        cx.collect_in("windows", expected.len().min(3).to_string());
        expected.push(Rect::new(0, 0, px(display.width()), px(display.height())));
        prop_assert_eq!(targets, expected);
    })
    .check();
}

#[tear_pbt::test]
fn no_window_list_breaks_the_targets() {
    let tree = gens::tuple((wild_rect(), gens::frequency([(4, gens::u32_range(0..=4)), (1, gens::u32_range(0..=u32::MAX))])));
    let given = (gens::vec(tree, 0..=8), gens::vec(wild_rect(), 0..=3), wild_rect(), wild_scale());
    property(given, |cx, (tree, displays, whole, scale)| {
        let windows: Vec<Rect> = tree.iter().map(|(area, _)| *area).collect();
        let targets = display_targets(&windows, whole, scale).unwrap();
        if !targets.is_empty() {
            cx.collect("a display");
        }
        if let Some(all) = targets.last() {
            prop_assert!(targets.iter().all(|r| meet(*all, *r) == *r && r.left <= r.right && r.top <= r.bottom), "{targets:?}");
        }
        let tree: Vec<TreeWindow> = tree.into_iter().map(|(area, depth)| TreeWindow { area, depth }).collect();
        let targets = desktop_targets(&tree, &displays, whole).unwrap();
        if !targets.is_empty() {
            cx.collect("a desktop");
        }
        if !targets.is_empty() {
            let all = Rect::new(0, 0, whole.width(), whole.height());
            prop_assert!(targets.iter().all(|r| holds(all, *r)), "{targets:?} in {all:?}");
        }
    })
    .cover("a display", 5.)
    .cover("a desktop", 5.)
    .check();
}

#[derive(Clone, Debug)]
struct Window {
    area: Rect,
    children: Vec<Window>,
}

fn window(depth: u32) -> Gen<Window> {
    let children = if depth == 0 { gens::constant(vec![]) } else { gens::vec(window(depth - 1), 0..=3) };
    gens::tuple((rect_in(-100, 500), children)).map(|(area, children)| Window { area, children })
}

fn list(windows: &[Window], depth: u32, out: &mut Vec<TreeWindow>) {
    for w in windows {
        out.push(TreeWindow { area: w.area, depth });
        list(&w.children, depth + 1, out);
    }
}

/// Children before their parent, without the small ones and all inside them.
fn innermost_first(windows: &[Window], parent: Option<Rect>, out: &mut Vec<Rect>) {
    for w in windows {
        let area = parent.map_or(w.area, |p| meet(w.area, p));
        let keep = match parent {
            None => area.width() > 0 && area.height() > 0,
            Some(p) => area.width() >= 48 && area.height() >= 48 && area != p,
        };
        if keep {
            innermost_first(&w.children, Some(area), out);
            out.push(area);
        }
    }
}

#[tear_pbt::test]
fn the_innermost_window_comes_first() {
    let desktop = rect_in(-50, 450).filter(|r| r.width() > 0 && r.height() > 0);
    property((gens::vec(window(3), 0..=3), gens::vec(rect_in(-50, 450), 0..=2), desktop), |cx, (windows, displays, desktop)| {
        let (mut tree, mut expected) = (vec![], vec![]);
        list(&windows, 0, &mut tree);
        innermost_first(&windows, None, &mut expected);
        cx.collect_in("found", (expected.len().min(9) / 3 * 3).to_string());
        expected.extend(&displays);
        let expected: Vec<Rect> = expected.into_iter().map(|r| meet(r, desktop)).filter(|r| holds(desktop, *r)).collect();
        let targets = desktop_targets(&tree, &displays, desktop).unwrap();
        let (x, y) = (desktop.left, desktop.top);
        let back: Vec<Rect> = targets.iter().map(|r| Rect::new(r.left + x, r.top + y, r.right + x, r.bottom + y)).collect();
        prop_assert_eq!(back, expected);
    })
    .check();
}

// ---- Outputs

#[tear_pbt::test]
fn a_desktop_screenshot_splits_into_its_outputs() {
    let output = gens::tuple((gens::i32_range(200..=2000), gens::i32_range(200..=1500), gens::constant_from([1., 1.25, 1.5, 1.75, 2.]), gens::i32_range(-300..=300)));
    property((gens::vec(output, 1..=4), gens::i32_range(-900..=900)), |cx, (outputs, left)| {
        let most = outputs.iter().map(|o| o.2).fold(1., f64::max);
        let mut x = left;
        let layout: Vec<OutputLayout> = outputs
            .iter()
            .map(|&(w, h, scale, y)| {
                let logical = Rect::new(x, y, x + w, y + h);
                x += w;
                let px = |v: i32| (f64::from(v) * scale).round() as i32;
                OutputLayout { logical, native_width: px(w), native_height: px(h) }
            })
            .collect();
        let top = layout.iter().map(|o| o.logical.top).min().unwrap();
        let bottom = layout.iter().map(|o| o.logical.bottom).max().unwrap();
        let px = |v: i32| (f64::from(v) * most).round() as i32;
        let (width, height) = (px(x - left), px(bottom - top));
        cx.collect_in("outputs", layout.len().to_string());
        let crops = portal_crops(&layout, width, height).unwrap();
        prop_assert!(crops.is_some(), "no crops of {width} x {height} for {layout:?}");
        for ((crop, o), &(_, _, scale, _)) in crops.unwrap().iter().zip(&layout).zip(&outputs) {
            prop_assert!(holds(Rect::new(0, 0, width, height), *crop), "{crop:?}");
            if scale == most {
                prop_assert!((crop.width() - o.native_width).abs() <= 1 && (crop.height() - o.native_height).abs() <= 1, "{crop:?} for {o:?}");
            }
        }
    })
    .check();
}

/// Monitors have real modes and any fractional scale, so their logical size is a rounded one.
#[tear_pbt::test]
fn rounded_logical_sizes_still_split() {
    let mode = gens::constant_from([(1366, 768), (1920, 1080), (1920, 1200), (2256, 1504), (2560, 1440), (2880, 1800), (3440, 1440), (3840, 2160), (1080, 1920), (1600, 900)]);
    let scale = gens::one_of([gens::constant_from([120, 150, 160, 180, 200, 210, 240, 360]), gens::i32_range(120..=360)]);
    property((gens::vec(gens::tuple((mode, scale)), 1..=3),), |cx, (outputs,)| {
        let most = f64::from(outputs.iter().map(|o| o.1).max().unwrap()) / 120.;
        let mut x = 0;
        let layout: Vec<OutputLayout> = outputs
            .iter()
            .map(|&((native_width, native_height), scale)| {
                let logical = |v: i32| (f64::from(v) * 120. / f64::from(scale)).round() as i32;
                let (left, w) = (x, logical(native_width));
                x += w;
                OutputLayout { logical: Rect::new(left, 0, x, logical(native_height)), native_width, native_height }
            })
            .collect();
        let px = |v: i32| (f64::from(v) * most).round() as i32;
        let (width, height) = (px(x), px(layout.iter().map(|o| o.logical.bottom).max().unwrap()));
        cx.collect(if outputs.iter().any(|o| o.1 % 120 != 0) { "fractional" } else { "whole" });
        let crops = portal_crops(&layout, width, height).unwrap();
        prop_assert!(crops.is_some(), "no crops of {width} x {height} for {layout:?}");
        for (crop, o) in crops.unwrap().iter().zip(&layout) {
            // A pixel of the desktop is at most a rounding away.
            let near = |a: i32, b: i32| (f64::from(a) - f64::from(b) * most).abs() <= 1.;
            prop_assert!(near(crop.left, o.logical.left) && near(crop.right, o.logical.right) && near(crop.bottom, o.logical.bottom), "{crop:?}");
        }
    })
    .cover("fractional", 30.)
    .check();
}

#[tear_pbt::test]
fn no_layout_breaks_the_crops() {
    let output = gens::tuple((wild_rect(), wild(), wild()))
        .map(|(logical, native_width, native_height)| OutputLayout { logical, native_width, native_height });
    property((gens::vec(output, 0..=4), wild(), wild()), |_, (outputs, width, height)| {
        if let Some(crops) = portal_crops(&outputs, width, height).unwrap() {
            prop_assert_eq!(crops.len(), outputs.len());
            prop_assert!(crops.iter().all(|r| meet(Rect::new(0, 0, width, height), *r) == *r), "{crops:?}");
        }
    })
    .check();
}

/// Where the pixel at (x, y) of a `w` x `h` frame shows, by the meaning of `wl_output.transform`.
fn shown(transform: u32, (w, h): (i32, i32), (x, y): (i32, i32)) -> (i32, i32) {
    // The compositor flips, then turns; this undoes the turn first.
    let mut at = (x, y);
    let mut size = (w, h);
    for _ in 0..transform % 4 {
        at = (size.1 - 1 - at.1, at.0);
        size = (size.1, size.0);
    }
    if transform >= 4 { (size.0 - 1 - at.0, at.1) } else { at }
}

#[tear_pbt::test]
fn a_turned_frame_has_every_pixel_where_it_shows() {
    property((gens::i32_range(1..=9), gens::i32_range(1..=9), gens::u32_range(0..=7)), |_, (w, h, transform)| {
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| (i as u32 * 77).to_le_bytes()).collect();
        let swaps = transform % 2 == 1;
        // A logical size of the turned aspect, so that the frame still needs its turn.
        let logical = if swaps { (h, w) } else { (w, h) };
        let logical = if w == h { (5, 5) } else { logical };
        let (tw, th, turned) = orient_frame(&pixels, (w, h), transform, logical).unwrap().unwrap();
        prop_assert_eq!((tw, th), if swaps { (h, w) } else { (w, h) });
        for y in 0..h {
            for x in 0..w {
                let (tx, ty) = shown(transform, (w, h), (x, y));
                let (from, to) = (((y * w + x) * 4) as usize, ((ty * tw + tx) * 4) as usize);
                prop_assert_eq!(&pixels[from..from + 4], &turned[to..to + 4], "{transform}: ({x}, {y}) to ({tx}, {ty})");
            }
        }
    })
    .check();
}

#[tear_pbt::test]
fn no_frame_breaks_the_turn() {
    let given = (gens::u32_range(0..=9), wild(), wild(), wild(), wild(), gens::usize_range(0..=70));
    property(given, |_, (transform, w, h, lw, lh, len)| {
        let turned = orient_frame(&vec![7; len], (w, h), transform, (lw, lh)).unwrap();
        let fits = transform < 8 && w > 0 && h > 0 && i128::from(w) * i128::from(h) * 4 == len as i128;
        prop_assert_eq!(turned.is_some(), fits);
    })
    .check();
}

// ---- The session

#[tear_pbt::test]
fn a_screenshot_is_taken_only_when_its_size_fits() {
    let side = || gens::frequency([(3, gens::i32_range(-2..=12)), (1, wild())]);
    let len = gens::frequency([(3, gens::constant(0_isize)), (1, gens::isize_range(-5..=5))]);
    let near = gens::tuple((wild_rect(), wild_rect(), wild_scale())).map(|(area, work, scale)| Monitor { area, work, scale });
    let rest = gens::tuple((gens::vec(near, 0..=2), gens::vec(wild_rect(), 0..=3), gens::option(wild_rect())));
    property((side(), side(), len, rest), |cx, (width, height, off, (monitors, targets, last))| {
        let whole = i128::from(width.max(0)) * i128::from(height.max(0)) * 4;
        let len = if whole <= 4096 { (whole as isize + off).max(0) as usize } else { 4 };
        let mut session = Session::new(Options::default()).unwrap();
        let added = session.add(&Output { width, height, monitors, targets, last }, &vec![1; len]).unwrap();
        prop_assert_eq!(added, whole > 0 && whole == len as i128);
        if added {
            cx.collect("taken");
        }
        for y in [i32::MIN, 0, 3, i32::MAX] {
            for event in [Pointer::Move, Pointer::Down, Pointer::Move, Pointer::Up] {
                session.pointer(0, event, y, 2).unwrap();
            }
            session.key(&press("r")).unwrap();
            session.key(&press("Right")).unwrap();
            let mut frame = vec![0; len];
            prop_assert_eq!(session.render(0, false, &mut frame).unwrap().is_some(), added);
            // Escape ends a capture without a display too.
            prop_assert!(added || session.key(&press("Return")).unwrap().response == Response::Ignored);
            prop_assert_eq!(session.key(&press("Escape")).unwrap().response, Response::Cancel);
        }
    })
    .cover("taken", 20.)
    .check();
}

#[tear_pbt::test]
fn only_an_area_inside_has_pixels() {
    let near = rect_in(-1, 17);
    property((gens::one_of([near, wild_rect()]), gens::bool_with_prob(0.1).map(u32::from)), |cx, (area, output)| {
        let (width, height) = (20, 14);
        let pixels: Vec<u8> = (0..width * height * 4).map(|i| (i * 7 % 251) as u8).collect();
        let mut session = Session::new(Options::default()).unwrap();
        session.add(&Output::display(width, height, 1.), &pixels).unwrap();
        let crop = session.crop(output, area).unwrap();
        let inside = output == 0 && holds(Rect::new(0, 0, width, height), area);
        if inside {
            cx.collect("inside");
        }
        let expected = inside.then(|| {
            let rows = (area.top..area.bottom).flat_map(|y| (area.left..area.right).map(move |x| ((y * width + x) * 4) as usize));
            rows.flat_map(|i| [pixels[i], pixels[i + 1], pixels[i + 2], 255]).collect::<Vec<u8>>()
        });
        prop_assert_eq!(crop, expected);
    })
    .example((Rect::new(0, 0, 65535, 65535), 0))
    .cover("inside", 5.)
    .check();
}

/// Without a drag, the only area shown is the target under the pointer.
#[tear_pbt::test]
fn a_highlight_is_under_the_pointer() {
    let point = || gens::tuple((gens::i32_range(0..=119), gens::i32_range(0..=79)));
    let step = gens::frequency([(4, gens::constant("move")), (3, gens::constant("down")), (2, gens::constant("lost")), (1, gens::constant("w"))]);
    let steps = gens::vec(gens::tuple((step, point())), 1..=8);
    property((gens::vec(rect_in(0, 80), 1..=3), steps), |cx, (targets, steps)| {
        let mut session = screen(Options::default(), &Output { targets, ..Output::display(120, 80, 1.) });
        for (step, (x, y)) in steps {
            match step {
                "move" => session.pointer(0, Pointer::Move, x, y),
                "down" => session.pointer(0, Pointer::Down, x, y),
                "lost" => session.lost_pointer(),
                key => session.key(&press(key)),
            }
            .unwrap();
            let state = session.state().unwrap();
            if let (false, false, Some(live)) = (state.dragging, state.selected, state.live) {
                cx.collect("highlight");
                prop_assert!(has(live, state.cursor.x, state.cursor.y), "{live:?} after {step}, pointer at {:?}", state.cursor);
            }
        }
    })
    .cover("highlight", 10.)
    .check();
}

#[tear_pbt::test]
fn a_drag_selects_the_same_area_from_any_corner() {
    property((rect_in(0, 110), gens::bool()), |cx, (area, snap)| {
        assume!(area.width() > 8 && area.height() > 8);
        let options = Options { toggles: Toggles { snap, ..Default::default() }, last_pixel_is_edge: false, ..Default::default() };
        cx.collect(if snap { "snap" } else { "free" });
        let corners = [(area.left, area.top), (area.right, area.top), (area.right, area.bottom), (area.left, area.bottom)];
        for i in 0..4 {
            let (from, to) = (corners[i], corners[(i + 2) % 4]);
            let mut session = screen(options, &Output { targets: vec![], ..Output::display(120, 120, 1.) });
            session.pointer(0, Pointer::Down, from.0, from.1).unwrap();
            session.pointer(0, Pointer::Move, 60, 60).unwrap();
            session.pointer(0, Pointer::Up, to.0, to.1).unwrap();
            prop_assert_eq!(session.state().unwrap().live, Some(area));
        }
    })
    .check();
}

#[tear_pbt::test]
fn nudging_there_and_back_changes_nothing() {
    let area = rect_in(20, 100).filter(|r| r.width() > 25 && r.height() > 25);
    let key = gens::constant_from([("Left", "Right"), ("Right", "Left"), ("Up", "Down"), ("Down", "Up")]);
    property((area, key, gens::bool(), gens::bool(), gens::usize_range(1..=2)), |_, (area, (there, back), shift, ctrl, times)| {
        let mut session = screen(Options::default(), &Output { last: Some(area), ..Output::display(130, 130, 1.) });
        session.key(&press("r")).unwrap();
        prop_assert_eq!(session.state().unwrap().live, Some(area));
        let held = |key: &str| KeyPress { shift, ctrl, ..press(key) };
        (0..times).for_each(|_| drop(session.key(&held(there)).unwrap()));
        let moved = session.state().unwrap().live.unwrap();
        prop_assert!(moved != area);
        prop_assert_eq!((moved.width(), moved.height()) == (area.width(), area.height()), !shift);
        (0..times).for_each(|_| drop(session.key(&held(back)).unwrap()));
        prop_assert_eq!(session.state().unwrap().live, Some(area));
    })
    .check();
}

// ---- Sprites, countdown, names

#[tear_pbt::test]
fn every_sprite_has_its_pixels() {
    property((wild_scale(), gens::u8_range(0..=255), gens::u32_range(0..=1100), gens::u32_range(0..=u32::MAX)), |_, (scale, seconds, px, color)| {
        let panel = countdown_sprite(scale, seconds).unwrap();
        prop_assert!(panel.width > 0 && panel.height > 0);
        prop_assert_eq!(panel.rgba.len(), panel.width as usize * panel.height as usize * 4);
        let mark = logo(px, color).unwrap();
        prop_assert_eq!(mark.rgba.len(), mark.width as usize * mark.height as usize * 4);
        prop_assert_eq!(mark.width, px.clamp(1, 1024));
        let solid = mark.rgba.chunks(4).find(|p| p[3] == 255);
        prop_assert!(px < 24 || solid.is_some_and(|p| p[..3] == color.to_be_bytes()[1..]), "{solid:?}");
    })
    .runs(20)
    .check();
}

/// The countdown's panel is as dark on its left as on its right, fades outwards, and has its digits in the middle.
#[tear_pbt::test]
fn the_countdown_is_even() {
    property((gens::f32_range(0.5..=4.), gens::u8_range(0..=99)), |_, (scale, seconds)| {
        let panel = countdown_sprite(scale, seconds).unwrap();
        let (w, h, inset) = (panel.width as usize, panel.height as usize, panel.inset as usize);
        let pixel = |x: usize, y: usize| <[u8; 4]>::try_from(&panel.rgba[(y * w + x) * 4..][..4]).unwrap();
        let far = |a: u8, b: u8, most: u8| a.abs_diff(b) > most;
        // A side that falls between two pixels is lighter on one end.
        let whole = (40. * scale).fract() == 0.;
        for y in 0..h {
            for x in 0..inset {
                let (left, right) = (pixel(x, y)[3], pixel(w - 1 - x, y)[3]);
                prop_assert!(!whole && x + 2 >= inset || !far(left, right, if whole { 1 } else { 12 }), "{left} and {right} at {x}, {y} of {w} x {h}");
            }
            for x in 1..inset {
                prop_assert!(pixel(x, y)[3] + 1 >= pixel(x - 1, y)[3], "darker outwards at {x}, {y}");
            }
        }
        // Smaller figures are only shades.
        if scale < 1. {
            return;
        }
        let lit = |x: &usize| (inset..h - inset).any(|y| pixel(*x, y)[1] > 120);
        let columns: Vec<usize> = (inset + (4. * scale) as usize..w - inset - (4. * scale) as usize).filter(lit).collect();
        let (first, last) = (columns[0] as f32, (columns[columns.len() - 1] + 1) as f32);
        let off = ((first + last) / 2. - w as f32 / 2.) / scale;
        prop_assert!(off.abs() < 2.5, "the digits are {off} px off the middle");
    })
    .runs(60)
    .check();
}

#[tear_pbt::test]
fn the_countdown_counts_every_second() {
    property((gens::u8_range(0..=255), wild(), wild(), wild_scale()), |_, (seconds, x, y, scale)| {
        let mut step = countdown_start(seconds).unwrap();
        for left in (1..=seconds).rev() {
            prop_assert_eq!(step, CountdownStep::Show { seconds: left });
            step = countdown_tick(left).unwrap();
        }
        prop_assert_eq!(step, CountdownStep::Capture { after_ms: if seconds == 0 { 0 } else { 80 } });
        let at = countdown_place(Point { x, y }, scale).unwrap();
        prop_assert!(at.x > x || x == i32::MAX);
        prop_assert!(at.y > y || y == i32::MAX);
    })
    .check();
}

#[tear_pbt::test]
fn names_count_up() {
    let number = gens::frequency([(1, gens::u64_range(0..=3)), (1, gens::u64_range(0..=u64::MAX))]);
    property((gens::string().max_len(12), gens::string().max_len(4), number, gens::u32_range(0..=u32::MAX)), |_, (stem, ext, n, color)| {
        let name = numbered_name(&stem, &ext, n).unwrap();
        prop_assert_eq!(name, if n <= 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") });
        prop_assert_eq!(format_hex(color).unwrap(), format!("#{:06X}", color & 0xff_ffff));
    })
    .check();
}

// ---- Extremes

/// A screenshot is as large as the displays are, and events come from anywhere.
#[tear_pbt::test(runs = 25)]
fn a_screen_of_any_shape_takes_any_events() {
    let size = gens::constant_from([(65535, 1), (1, 65535), (65535, 3), (3, 20000), (1, 1), (2, 7), (4000, 9), (300, 200)]);
    let scale = gens::constant_from([0.1f32, 0.5, 1.0, 1.05, 2.5, 8.0, 100.0, f32::NAN, f32::INFINITY, -1.0, 0.0]);
    let place = || gens::one_of([gens::i32_range(-9..=400), gens::constant_from([i32::MIN, i32::MAX, 65534, 65535, 65536, -1, 0])]);
    let event = gens::constant_from([Pointer::Down, Pointer::Move, Pointer::Up, Pointer::Move, Pointer::RightDown, Pointer::RightUp]);
    let key = gens::constant_from(["Up", "Down", "Left", "Right", "Space", "m", "g", "w", "r", "Tab"]);
    let step = gens::one_of([gens::tuple((event, place(), place())).map(|(e, x, y)| (Some(e), x, y, "")), key.map(|k| (None, 0, 0, k))]);
    property((size, scale, gens::vec(step, 0..=9), gens::bool(), gens::bool()), |cx, ((w, h), scale, steps, shift, chosen)| {
        let output = Output::display(w, h, scale);
        let mut session = screen(Options { toggles: Toggles { snap: false, loupe: true, guides: true }, ..Default::default() }, &output);
        cx.collect(if chosen { "chosen" } else { "open" });
        if chosen {
            session.key(&press("r")).unwrap();
        }
        let mut last = vec![7; (w * h * 4) as usize];
        session.render(0, true, &mut last).unwrap().unwrap();
        for (event, x, y, key) in steps {
            let reply = match event {
                Some(event) => session.pointer(0, event, x, y).unwrap(),
                None => session.key(&KeyPress { shift, ..press(key) }).unwrap(),
            };
            let state = session.state().unwrap();
            let full = Rect::new(0, 0, w, h);
            // A drag that has not moved yet has no pixels.
            for r in state.live.filter(|r| !state.dragging || r.width() * r.height() > 0).into_iter().chain(reply.selection) {
                prop_assert!(holds(full, r) && r.width() > 0 && r.height() > 0, "{r:?}");
                let pixels = session.crop(0, r).unwrap().unwrap();
                prop_assert_eq!(pixels.len(), r.width() as usize * r.height() as usize * 4);
            }
            // What changed is all inside what the reply to the last frame says.
            let before = last.clone();
            let changed = session.render(0, false, &mut last).unwrap().unwrap();
            prop_assert!(changed.iter().all(|&r| holds(full, r)), "{changed:?}");
            for (i, (a, b)) in (0..).zip(before.chunks(4).zip(last.chunks(4))) {
                prop_assert!(a == b || changed.iter().any(|&r| has(r, i % w, i / w)), "{} {}", i % w, i / w);
            }
            let mut fresh = vec![9; last.len()];
            session.render(0, true, &mut fresh).unwrap().unwrap();
            prop_assert!(fresh == last);
        }
    })
    .cover("chosen", 20.)
    .check();
}

/// A buffer or an output that doesn't fit gets nothing, and the next frame is still right.
#[tear_pbt::test(runs = 60)]
fn a_frame_that_does_not_fit_is_left_alone() {
    let len = gens::one_of([gens::usize_range(0..=60 * 40 * 4 + 9), gens::constant_from([0, 60 * 40 * 4 - 1, 60 * 40 * 4 + 4])]);
    property((len, gens::constant_from([0u32, 1, 7, u32::MAX]), gens::bool(), gens::i32_range(0..=59)), |_, (len, output, fresh, x)| {
        assume!(output != 0 || len != 60 * 40 * 4);
        let mut session = screen(Options::default(), &Output::display(60, 40, 1.0));
        let mut frame = vec![0; 60 * 40 * 4];
        session.render(0, true, &mut frame).unwrap().unwrap();
        session.pointer(0, Pointer::Move, x, 20).unwrap();
        let mut wrong = vec![5; len];
        prop_assert!(session.render(output, fresh, &mut wrong).unwrap().is_none());
        prop_assert!(wrong.iter().all(|&v| v == 5));
        session.render(0, false, &mut frame).unwrap().unwrap();
        let mut whole = vec![0; frame.len()];
        session.render(0, true, &mut whole).unwrap().unwrap();
        prop_assert!(frame == whole);
    })
    .check();
}

/// Names taken by files, folders and links to nothing are passed over, and no free one is.
#[tear_pbt::test(runs = 60)]
fn the_first_free_name_is_taken() {
    let stem = gens::constant_from(["Enquadre 2026-01-02 03.04.05", "é 日", "a (2)", "%s", "..a"]);
    let kinds = gens::vec(gens::u8_range(0..=3), 0..=12);
    let root = std::env::temp_dir().join(format!("enquadre-names-{}", std::process::id()));
    let mut n = 0;
    property((stem, gens::constant_from(["png", "jpg"]), kinds), move |_, (stem, ext, kinds)| {
        n += 1;
        let folder = root.join(n.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        for (i, kind) in (1..).zip(&kinds) {
            let path = folder.join(numbered_name(stem, ext, i).unwrap());
            match kind {
                0 => {}
                1 => std::fs::write(path, "").unwrap(),
                2 => std::fs::create_dir(path).unwrap(),
                #[cfg(unix)]
                _ => std::os::unix::fs::symlink("/nowhere/at all", path).unwrap(),
                #[cfg(not(unix))]
                _ => std::fs::write(path, "").unwrap(),
            }
        }
        let free = kinds.iter().position(|&kind| kind == 0).unwrap_or(kinds.len()) as u64 + 1;
        let found = free_path(&folder, stem, ext).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        prop_assert_eq!(found, folder.join(numbered_name(stem, ext, free).unwrap()));
    })
    .check();
}

/// Every second of the countdown looks different, whatever the display's scale.
#[tear_pbt::test(runs = 60)]
fn every_second_has_its_own_picture() {
    let second = || gens::u8_range(1..=10);
    property((gens::constant_from([1.0f32, 1.25, 1.5, 2.0, 3.0]), second(), second()), |_, (scale, a, b)| {
        let (one, other) = (countdown_sprite(scale, a).unwrap(), countdown_sprite(scale, b).unwrap());
        prop_assert_eq!(one == other, a == b);
        prop_assert_eq!((one.width, one.height, one.inset), (other.width, other.height, other.inset));
    })
    .check();
}

/// A press on the bar that misses its buttons does nothing: the selection stays, wherever the button
/// is let go. The bar is part of the screen's own controls, and has an arrow as the pointer.
#[tear_pbt::test]
fn a_press_beside_a_button_keeps_the_selection() {
    let part = || gens::i32_range(0..=1000);
    let spot = || gens::tuple((part(), part()));
    property((gens::constant_from([1., 1.5, 2.]), gens::bool(), spot(), spot()), |cx, (scale, icons, press, release)| {
        let buttons = if icons { Buttons::IconOnly } else { Buttons::Labeled };
        let output = Output::display(900, 600, scale);
        let mut s = screen(Options { buttons, ..Options::default() }, &output);
        s.pointer(0, Pointer::Down, 100, 100).unwrap();
        s.pointer(0, Pointer::Up, 700, 400).unwrap();
        let before = s.state().unwrap();
        let bar = before.bar.unwrap();
        let on = |(x, y): (i32, i32)| (bar.frame.left + bar.frame.width() * x / 1001, bar.frame.top + bar.frame.height() * y / 1001);
        let ((x, y), (to_x, to_y)) = (on(press), on(release));
        let button = [bar.copy, bar.save, bar.edit].into_iter().find(|r| has(*r, x, y));
        cx.collect(if button.is_some() { "button" } else { "beside" });
        prop_assert!(s.pointer(0, Pointer::Move, x, y).unwrap().on_bar);
        let down = s.pointer(0, Pointer::Down, x, y).unwrap();
        prop_assert_eq!(down.captured, button.is_some());
        let up = s.pointer(0, Pointer::Up, to_x, to_y).unwrap();
        let done = button.is_some_and(|r| has(r, to_x, to_y));
        prop_assert_eq!(matches!(up.response, Response::Done { .. }), done);
        let after = s.state().unwrap();
        prop_assert_eq!((after.live, after.selected, after.bar), (before.live, true, before.bar));
    })
    .cover("beside", 10.)
    .check();
}
