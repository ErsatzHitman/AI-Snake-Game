//! What the capture screen draws over the screenshot, held against pictures of other screenshots and
//! other ways to the same state.

use enquadre_core::capture::*;
use tear_pbt::prelude::*;

const ACCENT: [u8; 3] = [0xE0, 0x7A, 0x95];

fn press(key: &str) -> KeyPress {
    KeyPress { key: key.to_owned(), ..Default::default() }
}

fn noise(width: i32, height: i32) -> Vec<u8> {
    let at = |x: i32, y: i32| [(x * 7 + y) as u8, (y * 11) as u8, (x ^ (y * 3)) as u8, 255];
    (0..height).flat_map(|y| (0..width).flat_map(move |x| at(x, y))).collect()
}

fn session(options: Options, output: &Output, pixels: &[u8]) -> Session {
    let mut session = Session::new(options).unwrap();
    assert!(session.add(output, pixels).unwrap());
    session
}

fn frame(session: &mut Session, output: &Output) -> Vec<u8> {
    let mut frame = vec![3; (output.width * output.height * 4) as usize];
    session.render(0, true, &mut frame).unwrap().unwrap();
    frame
}

fn drag(session: &mut Session, from: (i32, i32), to: (i32, i32)) {
    session.pointer(0, Pointer::Down, from.0, from.1).unwrap();
    session.pointer(0, Pointer::Move, to.0, to.1).unwrap();
    session.pointer(0, Pointer::Up, to.0, to.1).unwrap();
}

fn has(r: Rect, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn grown(r: Rect, by: i32) -> Rect {
    Rect::new(r.left - by, r.top - by, r.right + by, r.bottom + by)
}

/// The smallest rect around the pixels that differ outside `skip`.
fn changes(o: &Output, a: &[u8], b: &[u8], skip: Rect) -> Option<Rect> {
    let mut found: Option<Rect> = None;
    let row = o.width as usize * 4;
    for (y, (a, b)) in (0..).zip(a.chunks(row).zip(b.chunks(row))) {
        if a == b {
            continue;
        }
        for (x, (a, b)) in (0..).zip(a.chunks(4).zip(b.chunks(4))) {
            if a != b && !has(skip, x, y) {
                let r = found.unwrap_or(Rect::new(x, y, x + 1, y + 1));
                found = Some(Rect::new(r.left.min(x), r.top.min(y), r.right.max(x + 1), r.bottom.max(y + 1)));
            }
        }
    }
    found
}

const NOTHING: Rect = Rect::new(0, 0, 0, 0);
const GRAY: u8 = 200;

/// As [`plain`] for a screenshot that is all gray, which is quicker.
fn plain_gray(o: &Output, area: Rect, line: i32) -> Vec<u8> {
    let mut out = [(u32::from(GRAY) * 166 / 255) as u8; 3].into_iter().chain([255]).collect::<Vec<u8>>().repeat((o.width * o.height) as usize);
    let mut fill = |r: Rect, color: [u8; 3]| {
        for y in r.top.max(0)..r.bottom.min(o.height) {
            for x in r.left.max(0)..r.right.min(o.width) {
                out[(y * o.width + x) as usize * 4..][..3].copy_from_slice(&color);
            }
        }
    };
    fill(grown(area, line), ACCENT);
    fill(area, [GRAY; 3]);
    out
}

/// The screenshot dimmed around `area`, with the outline, before anything is drawn over it.
fn plain(o: &Output, pixels: &[u8], area: Rect, line: i32) -> Vec<u8> {
    let mut out = vec![255; pixels.len()];
    for y in 0..o.height {
        for x in 0..o.width {
            let i = (y * o.width + x) as usize * 4;
            let from = &pixels[i..i + 3];
            let to = &mut out[i..i + 3];
            if has(area, x, y) {
                to.copy_from_slice(from);
            } else if has(grown(area, line), x, y) {
                to.copy_from_slice(&ACCENT);
            } else {
                (0..3).for_each(|c| to[c] = (u32::from(from[c]) * 166 / 255) as u8);
            }
        }
    }
    out
}

fn area_in(width: i32, height: i32) -> Gen<Rect> {
    let two = |size: i32| gens::tuple((gens::i32_range(0..=size - 1), gens::i32_range(1..=size)));
    gens::tuple((two(width), two(height))).map(move |((x, w), (y, h))| Rect::new(x, y, (x + w).min(width), (y + h).min(height)))
}

fn buttons() -> Gen<Buttons> {
    gens::constant_from([Buttons::Labeled, Buttons::IconOnly])
}

fn scale() -> Gen<f32> {
    gens::constant_from([1., 1.25, 1.5, 2., 0.5])
}

fn size() -> Gen<(i32, i32)> {
    gens::tuple((gens::i32_range(40..=420), gens::i32_range(30..=260)))
}

/// A drag, a click, R and Space all lead to the same picture, whatever the session showed before.
#[tear_pbt::test(runs = 16)]
fn an_area_looks_the_same_however_it_was_chosen() {
    let given = size().flat_map(|(w, h)| gens::tuple((gens::constant((w, h)), area_in(w, h), area_in(w, h), area_in(w, h))));
    property((given, scale(), scale(), buttons()), |cx, (((width, height), area, before, display), first, second, buttons)| {
        let monitor = |area, scale| Monitor { area, work: area, scale };
        let monitors = vec![monitor(display, first), monitor(Rect::new(0, 0, width, height), second)];
        let output = Output { width, height, monitors, targets: vec![area], last: Some(area) };
        let pixels = noise(width, height);
        let options = Options { buttons, ..Options::default() };
        let snapping = Options { toggles: Toggles { snap: true, ..Toggles::default() }, ..options };
        let away = |session: &mut Session| drop(session.pointer(0, Pointer::Move, -9, -9).unwrap());

        let mut session_r = session(options, &output, &pixels);
        session_r.key(&press("r")).unwrap();
        away(&mut session_r);
        let expected = frame(&mut session_r, &output);

        let mut clicked = session(snapping, &output, &pixels);
        let middle = (area.left.midpoint(area.right), area.top.midpoint(area.bottom));
        drag(&mut clicked, middle, middle);

        let mut dragged = session(options, &output, &pixels);
        drag(&mut dragged, (before.left, before.bottom), (before.right, before.top));
        frame(&mut dragged, &output);
        dragged.warm().unwrap();
        dragged.key(&press("Tab")).unwrap();
        frame(&mut dragged, &output);
        // The next drag may start where a button of the bar is now.
        dragged.pointer(0, Pointer::Down, -9, -9).unwrap();
        dragged.lost_pointer().unwrap();
        drag(&mut dragged, (area.right, area.top), (area.left, area.bottom));

        // Drawn at the corner first, then carried into place.
        let mut carried = session(options, &output, &pixels);
        carried.pointer(0, Pointer::Down, 0, 0).unwrap();
        carried.pointer(0, Pointer::Move, area.width(), area.height()).unwrap();
        frame(&mut carried, &output);
        carried.key(&press("Space")).unwrap();
        carried.pointer(0, Pointer::Up, area.right, area.bottom).unwrap();

        for (how, session) in [("click", &mut clicked), ("drag", &mut dragged), ("carry", &mut carried)] {
            away(session);
            let state = session.state().unwrap();
            if how != "click" && area.width().max(area.height()) <= (3. * first.max(second)).round() as i32 {
                continue;
            }
            cx.collect(how);
            prop_assert_eq!(state.live, Some(area), "{how}");
            prop_assert!(frame(session, &output) == expected, "a {how} of {area:?} looks different from R");
        }
    })
    .cover("drag", 25.)
    .cover("carry", 25.)
    .check();
}

/// The badge, the bar and the prompt lie over the screenshot like glass: from a black and a white
/// screenshot follows what they look like over any other.
#[tear_pbt::test(runs = 16)]
fn what_lies_over_the_screenshot_blends_with_it() {
    let given = size().flat_map(|(w, h)| gens::tuple((gens::constant((w, h)), area_in(w, h))));
    let tabs = gens::usize_range(0..=3);
    property((given, scale(), buttons(), tabs, gens::bool()), |cx, (((width, height), area), scale, buttons, tabs, prompt)| {
        let output = Output { last: Some(area), ..Output::display(width, height, scale) };
        let line = (scale.round() as i32).max(1);
        let bytes = (width * height * 4) as usize;
        let shots = [vec![0; bytes], vec![255; bytes], noise(width, height)];
        let [black, white, other] = shots.map(|pixels| {
            let mut session = session(Options { buttons, ..Options::default() }, &output, &pixels);
            session.set_prompt(prompt).unwrap();
            session.key(&press("r")).unwrap();
            (0..tabs).for_each(|_| drop(session.key(&press("Tab")).unwrap()));
            (frame(&mut session, &output), plain(&output, &pixels, area, line))
        });
        let mut over = 0;
        for i in (0..bytes).step_by(4) {
            let mut seen = [0.; 3];
            for c in i..i + 3 {
                let at = |shot: &(Vec<u8>, Vec<u8>)| (f32::from(shot.0[c]), f32::from(shot.1[c]));
                let ((b, under_b), (w, under_w), (got, under)) = (at(&black), at(&white), at(&other));
                let clear = if under_w == under_b { 0. } else { (w - b) / (under_w - under_b) };
                let want = b + (under - under_b) * clear;
                // Each layer rounds down.
                prop_assert!((got - want).abs() <= 4., "byte {c}: {got}, not {want} from {b} to {w}");
                seen[c - i] = clear;
            }
            prop_assert!(seen.iter().all(|clear| (clear - seen[0]).abs() < 0.04), "colored glass at {i}: {seen:?}");
            over += usize::from(black.0[i..i + 3] != black.1[i..i + 3]);
        }
        cx.collect(if over > 0 { "covered" } else { "bare" });
    })
    .cover("covered", 90.)
    .check();
}

/// Each state of each button has its own look, and changes nothing far from the button.
#[tear_pbt::test(runs = 10)]
fn a_button_shows_its_state_on_itself() {
    property((scale(), buttons(), gens::usize_range(0..=2)), |_, (scale, buttons, n)| {
        let output = Output { last: Some(Rect::new(20, 20, 640, 60)), ..Output::display(660, 200, scale) };
        let pixels = noise(660, 200);
        let options = Options { buttons, ..Options::default() };
        let show = |events: &[(Pointer, bool)], tabs: usize| {
            let mut session = session(options, &output, &pixels);
            session.key(&press("r")).unwrap();
            let bar = session.state().unwrap().bar.unwrap();
            let on = [bar.copy, bar.save, bar.edit][n];
            for (event, inside) in events {
                let (x, y) = if *inside { (on.left.midpoint(on.right), on.top.midpoint(on.bottom)) } else { (1, 1) };
                session.pointer(0, *event, x, y).unwrap();
            }
            (0..tabs).for_each(|_| drop(session.key(&press("Tab")).unwrap()));
            (frame(&mut session, &output), on)
        };
        let (idle, on) = show(&[], 0);
        let states = [
            show(&[(Pointer::Move, true)], 0).0,
            show(&[(Pointer::Move, true), (Pointer::Down, true)], 0).0,
            show(&[], n + 1).0,
        ];
        for (i, state) in states.iter().enumerate() {
            let changed = changes(&output, &idle, state, NOTHING);
            let changed = changed.unwrap_or_else(|| panic!("state {i} of button {n} shows nothing"));
            let near = grown(on, (4. * scale).ceil() as i32);
            prop_assert!(has(near, changed.left, changed.top) && has(near, changed.right - 1, changed.bottom - 1), "state {i}: {changed:?} for {on:?}");
            prop_assert!(states[..i].iter().all(|other| other != state), "state {i} looks like another");
        }
    })
    .check();
}

/// The icon and the label of each button are inside it, clear of its edges, and an icon alone is in its middle.
#[tear_pbt::test(runs = 10)]
fn a_button_holds_its_icon_and_label() {
    property((gens::f32_range(0.75..=3.), buttons()), |_, (scale, buttons)| {
        let (width, height) = (1000, 300);
        let output = Output { last: Some(Rect::new(0, 0, width, 100)), ..Output::display(width, height, scale) };
        let mut session = session(Options { buttons, ..Options::default() }, &output, &vec![0; (width * height * 4) as usize]);
        session.key(&press("r")).unwrap();
        let bar = session.state().unwrap().bar.unwrap();
        let shown = frame(&mut session, &output);
        // Only what is written on the bar is this light, on the colored button more than on the others.
        let light = |x: i32, y: i32| {
            let least = if has(bar.copy, x, y) { 150 } else { 90 };
            shown[((y * width + x) * 4) as usize..][..3].iter().all(|c| *c > least)
        };
        let all = [bar.copy, bar.save, bar.edit];
        let mut inks: [Option<Rect>; 3] = [None; 3];
        for y in bar.frame.top..bar.frame.bottom {
            for x in (bar.frame.left..bar.frame.right).filter(|x| light(*x, y)) {
                let n = all.iter().position(|on| has(*on, x, y));
                prop_assert!(n.is_some(), "({x}, {y}) is written beside the buttons {all:?}");
                let ink = &mut inks[n.unwrap()];
                let r = ink.unwrap_or(Rect::new(x, y, x + 1, y + 1));
                *ink = Some(Rect::new(r.left.min(x), r.top.min(y), r.right.max(x + 1), r.bottom.max(y + 1)));
            }
        }
        for (on, ink) in all.into_iter().zip(inks) {
            let ink = ink.unwrap_or_else(|| panic!("nothing on {on:?}"));
            let gaps = [ink.left - on.left, on.right - ink.right, ink.top - on.top, on.bottom - ink.bottom].map(|gap| gap as f32 / scale);
            prop_assert!(gaps.iter().all(|gap| *gap > 4.), "{gaps:?} around {ink:?} in {on:?}");
            if buttons == Buttons::IconOnly {
                prop_assert!((gaps[0] - gaps[1]).abs() < 3. && (gaps[2] - gaps[3]).abs() < 3., "{gaps:?} around {ink:?} in {on:?}");
            }
        }
    })
    .check();
}

/// The badge over the corner of an area reads differently for each size, and only then.
#[tear_pbt::test(runs = 16)]
fn the_badge_tells_the_size() {
    let side = || gens::frequency([(1, gens::i32_range(200..=400)), (1, gens::constant_from([200, 201, 210, 300]))]);
    property((side(), side(), side(), side(), scale()), |cx, (w, h, w2, h2, scale)| {
        let (width, height, left, top) = (420, 480, 10, 70);
        let show = |w: i32, h: i32| {
            let area = Rect::new(left, top, left + w, top + h);
            let output = Output { last: Some(area), ..Output::display(width, height, scale) };
            let mut session = session(Options::default(), &output, &noise(width, height));
            session.key(&press("r")).unwrap();
            frame(&mut session, &output)[..(width * (top - 3) * 4) as usize].to_vec()
        };
        cx.collect(if (w, h) == (w2, h2) { "same" } else { "other" });
        prop_assert_eq!(show(w, h) == show(w2, h2), (w, h) == (w2, h2), "{w} x {h} and {w2} x {h2}");
    })
    .cover("other", 25.)
    .check();
}

#[derive(Clone, Copy, Debug)]
struct Desk {
    first: (i32, i32),
    second: (i32, i32),
    /// How far down the second display starts.
    down: i32,
    scales: (f32, f32),
}

impl Desk {
    fn output(self) -> Output {
        let (a, b) = (self.first, self.second);
        let left = Rect::new(0, (-self.down).max(0), a.0, (-self.down).max(0) + a.1);
        let right = Rect::new(a.0, self.down.max(0), a.0 + b.0, self.down.max(0) + b.1);
        let monitor = |area, scale| Monitor { area, work: area, scale };
        Output {
            width: right.right,
            height: left.bottom.max(right.bottom),
            monitors: vec![monitor(left, self.scales.0), monitor(right, self.scales.1)],
            targets: vec![],
            last: None,
        }
    }
}

/// Displays of different sizes in one screenshot, as on Windows. What isn't on a display isn't seen.
fn desk() -> Gen<Desk> {
    let side = || gens::tuple((gens::i32_range(480..=700), gens::i32_range(600..=700)));
    let k = || gens::constant_from([1., 1.05, 1.25, 1.3, 1.5]);
    gens::tuple((side(), side(), gens::i32_range(-300..=300), k(), k())).map(|(first, second, down, a, b)| Desk { first, second, down, scales: (a, b) })
}

#[tear_pbt::test(runs = 10)]
fn the_magnifier_is_on_the_pointers_display() {
    // Anywhere, and more often where the magnifier only just fits beside the pointer.
    let part = || gens::one_of([gens::i32_range(0..=700), gens::i32_range(140..=290)]);
    property((desk(), gens::bool(), part(), part()), |cx, (desk, second, fx, fy)| {
        let output = desk.output();
        let on = output.monitors[usize::from(second)];
        let (x, y) = ((on.area.right - 1 - fx).max(on.area.left), (on.area.bottom - 1 - fy).max(on.area.top));
        let pixels = vec![GRAY; (output.width * output.height * 4) as usize];
        let show = |loupe| {
            let options = Options { toggles: Toggles { loupe, ..Toggles::default() }, ..Options::default() };
            let mut session = session(options, &output, &pixels);
            session.pointer(0, Pointer::Move, x, y).unwrap();
            frame(&mut session, &output)
        };
        let (with, without) = (show(true), show(false));
        let shown = changes(&output, &with, &without, NOTHING).unwrap();
        let k = on.scale;
        let side = (8. * k).round() as i32 * 15;
        prop_assert!(shown.width() >= side && shown.height() > side, "{shown:?}");
        let inside = has(on.area, shown.left, shown.top) && has(on.area, shown.right - 1, shown.bottom - 1);
        prop_assert!(inside, "the magnifier of ({x}, {y}) is at {shown:?}, off {:?}", on.area);
        prop_assert!(!has(shown, x, y), "{shown:?} covers the pointer");
        cx.collect(if shown.right <= x { "flipped" } else { "beside" });
    })
    .cover("flipped", 5.)
    .check();
}

#[tear_pbt::test(runs = 10)]
fn the_badge_is_on_the_display_of_the_area() {
    let part = || gens::i32_range(0..=80);
    property((desk(), gens::bool(), part(), part(), gens::i32_range(60..=200), gens::i32_range(60..=200)), |cx, (desk, second, fx, fy, w, h)| {
        let output = desk.output();
        let on = output.monitors[usize::from(second)].area;
        let (x, y) = (on.left + on.width() * fx / 100, on.top + on.height() * fy / 100);
        let area = Rect::new(x, y, (x + w).min(output.width), (y + h).min(output.height));
        let output = Output { last: Some(area), ..output };
        let pixels = vec![GRAY; (output.width * output.height * 4) as usize];
        let mut session = session(Options::default(), &output, &pixels);
        session.key(&press("r")).unwrap();
        let bar = grown(session.state().unwrap().bar.unwrap().frame, 24);
        let line = (output.monitors[usize::from(second)].scale.round() as i32).max(1);
        let (with, without) = (frame(&mut session, &output), plain_gray(&output, area, line));
        let Some(shown) = changes(&output, &with, &without, bar) else {
            return cx.collect("behind the bar");
        };
        cx.collect(if shown.top < area.top { "above" } else { "inside" });
        let inside = has(on, shown.left, shown.top) && has(on, shown.right - 1, shown.bottom - 1);
        prop_assert!(inside, "the badge of {area:?} is at {shown:?}, off {on:?}");
    })
    .cover("above", 20.)
    .cover("inside", 2.)
    .check();
}

/// The magnifier's middle is the pixel under the pointer, or the last one while a drag is past the edge.
#[tear_pbt::test(runs = 30)]
fn the_magnifiers_middle_is_the_pixel_under_the_pointer() {
    // Room for the largest magnifier on one side or the other.
    const SIDE: i32 = 800;
    let beyond = || gens::one_of([gens::i32_range(0..=SIDE), gens::i32_range(0..=SIDE), gens::i32_range(SIDE - 3..=SIDE + 30)]);
    let pixels = noise(SIDE, SIDE);
    property((gens::constant_from([1., 1.25, 2.]), beyond(), beyond(), gens::bool()), move |cx, (scale, x, y, dragging)| {
        let output = Output::display(SIDE, SIDE, scale);
        let options = Options { toggles: Toggles { loupe: true, snap: false, guides: false }, ..Options::default() };
        let mut session = session(options, &output, &pixels);
        if dragging {
            session.pointer(0, Pointer::Down, 200, 200).unwrap();
        }
        session.pointer(0, Pointer::Move, x, y).unwrap();
        cx.collect(if (0..SIDE).contains(&x) && (0..SIDE).contains(&y) { "inside" } else { "beyond" });
        let (px, py) = (x.clamp(0, SIDE - 1), y.clamp(0, SIDE - 1));
        let shown = frame(&mut session, &output);
        let (cell, gap, label) = ((8. * scale).round() as i32, (20. * scale) as i32, (48. * scale) as i32);
        let place = |p: i32, size: i32| if p + gap + size <= SIDE { p + gap } else { p - gap - size };
        let (left, top) = (place(px, cell * 15), place(py, cell * 15 + label));
        // The middle of the middle cell, inside its marker.
        let i = ((top + cell * 15 / 2) * SIDE + left + cell * 15 / 2) as usize * 4;
        let from = (py * SIDE + px) as usize * 4;
        prop_assert_eq!(&shown[i..i + 3], &pixels[from..from + 3], "at ({x}, {y})");
        // Around it lie its neighbors, black past the edge.
        let at = |x: i32, y: i32| &shown[(y * SIDE + x) as usize * 4..][..3];
        for i in 0..15 * 15 {
            let (col, row) = (i % 15, i / 15);
            let (nx, ny) = (px + col - 7, py + row - 7);
            let seen = (0..SIDE).contains(&nx) && (0..SIDE).contains(&ny);
            let pixel = if seen { &pixels[(ny * SIDE + nx) as usize * 4..][..3] } else { &[0; 3] };
            prop_assert_eq!(at(left + col * cell + cell / 2, top + row * cell + cell / 2), pixel, "cell {col}, {row} at ({x}, {y})");
        }
        // The frame is the same on every side, and so is the marker around the middle.
        let line = (scale.round() as i32).max(1);
        for (left, top, side, lines) in [(left, top, cell * 15, 2 * line), (left + 7 * cell, top + 7 * cell, cell, line)] {
            for d in 0..lines {
                let color = at(left + d, top + d);
                let sides = |i: i32| [(left + i, top + d), (left + d, top + i), (left + i, top + side - 1 - d), (left + side - 1 - d, top + i)];
                let even = (d..side - d).flat_map(sides).all(|(x, y)| at(x, y) == color);
                prop_assert!(even, "line {d} of the frame of {side} at ({x}, {y})");
            }
        }
        let around = [at(left, top), at(left + line, top + line), at(left + 7 * cell, top + 7 * cell)];
        prop_assert!(around[0] == ACCENT && around[1] != ACCENT, "{around:?}");
        // Black on a light pixel, white on a dark one.
        let light = pixels[from..from + 3].iter().zip([299, 587, 114]).map(|(v, part)| u32::from(*v) * part).sum::<u32>() / 1000 > 140;
        cx.collect(if light { "light" } else { "dark" });
        prop_assert_eq!(around[2], if light { &[0; 3] } else { &[255; 3] }, "the marker on {:?}", &pixels[from..from + 3]);
    })
    .cover("beyond", 5.)
    .cover("light", 5.)
    .cover("dark", 5.)
    .check();
}

/// The hint to click is in the middle of the top of the display the pointer is on.
#[tear_pbt::test(runs = 16)]
fn the_hint_is_on_the_pointers_display() {
    property((desk(), gens::bool(), gens::i32_range(0..=99), gens::i32_range(0..=99), gens::i32_range(0..=60)), |_, (desk, second, fx, fy, bar)| {
        let mut output = desk.output();
        output.monitors.iter_mut().for_each(|m| m.work.top += bar);
        let on = output.monitors[usize::from(second)];
        let (x, y) = (on.area.left + on.area.width() * fx / 100, on.area.top + on.area.height() * fy / 100);
        let pixels = noise(output.width, output.height);
        let mut session = session(Options::default(), &output, &pixels);
        session.pointer(0, Pointer::Move, x, y).unwrap();
        let before = frame(&mut session, &output);
        session.set_prompt(true).unwrap();
        let mut with = before.clone();
        let changed = session.render(0, false, &mut with).unwrap().unwrap();
        // Only over the magnifier can a part of it look the same.
        let shown = changes(&output, &before, &with, NOTHING).unwrap();
        prop_assert_eq!(changed.len(), 1);
        let hint = changed[0];
        prop_assert!(shown.left >= hint.left && shown.right <= hint.right && shown.top >= hint.top && shown.bottom <= hint.bottom);
        prop_assert!(hint.left >= on.work.left && hint.right <= on.work.right && hint.top > on.work.top, "{hint:?} on {on:?}");
        prop_assert!((hint.left - on.work.left - (on.work.right - hint.right)).abs() <= 1, "{hint:?} on {on:?}");
        prop_assert!(hint.bottom <= on.work.top + (60. * on.scale) as i32, "{hint:?} on {on:?}");
        // Gone again, wherever the pointer is by then.
        session.pointer(0, Pointer::Move, y, x).unwrap();
        session.set_prompt(false).unwrap();
        session.pointer(0, Pointer::Move, x, y).unwrap();
        session.render(0, false, &mut with).unwrap();
        prop_assert!(with == before);
    })
    .check();
}
