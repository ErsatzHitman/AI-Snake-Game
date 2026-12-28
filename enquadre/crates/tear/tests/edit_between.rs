//! What happens when one thing the person does meets another: a control used during a drag, Escape with something
//! else open, the star reminder while the window is in use.

mod edit_support;

use edit_support::{window::*, *};
use enquadre_core::{
    edit::{Action, Command, DiscardChoice, Editor, Effect, Held, OcrEngine, Settings, Slider, Tool, TrayItem, View},
    model::{Rect, pt},
};
use std::time::Duration;
use tear_pbt::prelude::*;

fn quiet() -> Settings {
    Settings { confirm_discard: false, ..settings() }
}

/// The sliders on screen.
fn sliders(view: &View) -> Vec<Slider> {
    let tray = view.tray.iter().filter_map(|item| if let TrayItem::Slider { slider, .. } = item { Some(*slider) } else { None });
    tray.chain(view.picker.iter().flat_map(|_| [Slider::Hue, Slider::Shade])).collect()
}

/// The view without what only counts up, and without what this command asks for.
fn bare(view: &View) -> View {
    let mut view = view.clone();
    (view.revision, view.wake) = (0, None);
    view.effects.clear();
    view
}

/// Twins after the same events: in one the pointer goes on with the button down, in the other it's up.
fn holds_nothing(cx: &mut PropCx, mut on: Window, mut off: Window, to: (i32, i32)) {
    let at = pt(to.0 as f32, to.1 as f32);
    on.send(Command::Move { at, held: Held::Left, shift: false });
    on.send(Command::Release { at });
    let on_view = bare(on.send(Command::Move { at, held: Held::None, shift: false }));
    let off_view = bare(off.send(Command::Move { at, held: Held::None, shift: false }));
    prop_assert_eq!(on.stage.document(), off.stage.document());
    prop_assert_eq!(on_view, off_view);
    for window in [&mut on, &mut off] {
        window.act(Action::Tool { tool: Tool::Crop });
    }
    if on.stage.view.discard.is_none() {
        cx.collect("compared");
    }
    prop_assert_eq!(tools(&mut on.stage), tools(&mut off.stage));
}

#[tear_pbt::test]
fn a_control_used_during_a_color_drag_ends_it() {
    let control = gens::constant_from([
        Command::PressHex,
        Command::Act { action: Action::Picker },
        Command::Act { action: Action::EditFill { on: true } },
        Command::Act { action: Action::EditFill { on: false } },
        Command::Act { action: Action::GradientStop { stop: 0 } },
        Command::Act { action: Action::GradientStop { stop: 1 } },
    ]);
    let start = gens::constant_from([
        vec![Action::Tool { tool: Tool::Shapes }],
        vec![Action::Tool { tool: Tool::Text }, Action::EditFill { on: true }],
        vec![Action::Tool { tool: Tool::Frame }, Action::Background { background: enquadre_core::model::Background::Gradient { from: 1, to: 2, angle: 0 } }],
        vec![],
    ]);
    let to = || gens::tuple((gens::i32_range(0..=100), gens::i32_range(0..=100)));
    property((gens::vec(anything(), 0..=5), start, gens::usize_range(0..=3), to(), control, to()), |cx, (steps, start, which, first, control, then)| {
        let prepared = || {
            let mut window = Window::new(quiet());
            for step in steps.iter().cloned().chain(start.iter().map(|action| Do::Act(*action))) {
                window.perform(&step);
            }
            if window.stage.view.picker.is_none() {
                window.perform(&Do::Act(Action::Picker));
            }
            window
        };
        let (mut on, mut off) = (prepared(), prepared());
        if on.stage.view.picker.is_none() || on.covered() { return }
        let found = sliders(&on.stage.view);
        let slider = found[found.len() - 1 - which % found.len()];
        for window in [&mut on, &mut off] {
            window.slide(slider, first);
            window.send(control.clone());
        }
        cx.collect(if matches!(slider, Slider::Hue | Slider::Shade) { "color" } else { "other" });
        holds_nothing(cx, on, off, then);
    })
    .cover("color", 40.)
    .check();
}

#[tear_pbt::test]
fn escape_lets_go_of_whatever_is_held() {
    // What may open before the drag, and over it.
    let before = gens::option(gens::constant_from([Action::Picker, Action::FormatMenu, Action::SampleColor]));
    let error = |request| Command::TextRead { request, engine: OcrEngine::System, text: None, error: Some("no".into()) };
    let over = gens::constant_from([
        None, None, None, Some(Command::Act { action: Action::Shortcuts }), Some(Command::Act { action: Action::FormatMenu }), Some(error(0)), Some(error(0)),
    ]);
    let grab = gens::frequency([(3, gens::usize_range(0..=4).map(Err)), (3, spot().map(Ok))]);
    // A text being typed, perhaps with the input method at work.
    let write = gens::tuple((spot(), gens::constant_from([true, true, false])));
    let write = gens::frequency([(1, gens::constant(None)), (2, write.map(Some))]);
    property((gens::vec(anything(), 0..=5), write, before, grab, spot(), over, spot()), move |cx, (steps, write, before, grab, way, over, then)| {
        let prepared = || {
            let mut window = Window::new(Settings { paddle: Some(false), ..quiet() });
            for step in &steps {
                window.perform(step);
            }
            if let Some((at, _)) = write {
                window.perform(&Do::Write { at, text: "a" });
            }
            window.perform(&Do::Act(Action::ReadText { engine: OcrEngine::System }));
            let request = window.stage.view.effects.iter().find_map(|effect| if let Effect::ReadText { request, .. } = effect { Some(*request) } else { None });
            if let Some(action) = before {
                window.perform(&Do::Act(action));
            }
            (window, request)
        };
        let ((mut on, request), (mut off, _)) = (prepared(), prepared());
        if on.covered() { return }
        if let Some((_, true)) = write {
            for window in [&mut on, &mut off] {
                window.send(Command::MarkText { text: "b".into(), range: None, selected: None });
            }
        }
        let found = sliders(&on.stage.view);
        if grab.is_err() && found.is_empty() { return }
        for window in [&mut on, &mut off] {
            match grab {
                Err(which) => window.slide(found[which % found.len()], way),
                Ok(at) => {
                    let (from, to) = (window.on(at), window.on(way));
                    window.send(Command::Press { at: from, clicks: 1 });
                    window.send(Command::Move { at: to, held: Held::Left, shift: false });
                }
            }
            match (&over, request) {
                (Some(Command::TextRead { .. }), Some(request)) => { window.send(error(request)); }
                (Some(command), _) => { window.send(command.clone()); }
                _ => {}
            }
        }
        if on.stage.view.text.is_some() && grab.is_err() { cx.collect("typing") }
        if on.stage.view.text.as_ref().is_some_and(|text| text.marked.is_some()) { cx.collect("composing") }
        if on.stage.view.picker.is_some() { cx.collect("picker") }
        if on.stage.view.shortcuts { cx.collect("sheet") }
        if on.stage.view.ocr.is_some() { cx.collect("question") }
        on.key("escape");
        off.key("escape");
        holds_nothing(cx, on, off, then);
    })
    .cover("typing", 5.)
    .cover("composing", 3.)
    .cover("picker", 5.)
    .cover("sheet", 5.)
    .cover("question", 5.)
    .check();
}

#[tear_pbt::test]
fn the_star_reminder_never_interrupts_a_task() {
    let bounds = Rect { x: 0., y: 60., w: 100., h: 20. };
    let at = pt(450., 430.);
    let click = |slider| vec![Command::Slide { slider, at: pt(30., 70.), bounds }, Command::Release { at: pt(30., 70.) }];
    let act = |action| Command::Act { action };
    let uses = [
        ("click", vec![Command::Press { at, clicks: 1 }, Command::Release { at }]),
        ("wheel", vec![Command::Wheel { dx: 0., dy: 60., ctrl: false }]),
        ("zoom", vec![Command::Wheel { dx: 0., dy: 60., ctrl: true }]),
        ("slider", click(Slider::Size)),
        ("hue", click(Slider::Hue)),
        ("button", vec![act(Action::Shortcuts), act(Action::Shortcuts)]),
        ("key", vec![Command::Key { key: "p".into(), ctrl: false, shift: false, alt: false, text: None }]),
        ("hex", vec![Command::PressHex]),
        ("pasted color", vec![Command::PastedHex { text: "#123456".into() }]),
        ("pasted text", vec![Command::PastedText { text: "a".into() }]),
        ("engine", vec![Command::DismissOcr]),
        ("discard", vec![Command::Discard { choice: DiscardChoice::Cancel }]),
    ];
    let hold = gens::frequency([(3, gens::constant(0)), (1, gens::u64_range(1..=25_000))]);
    let step = gens::tuple((gens::frequency([(1, gens::u64_range(1..=9_999)), (2, gens::constant(9_999))]), gens::usize_range(0..=uses.len() - 1), hold));
    property(gens::vec(step, 1..=6), move |cx, steps| {
        let mut stage = Stage::new(60, 40);
        let asks = Settings { exports: 7, star_answered: false, ..settings() };
        stage.editor = Editor::new(60, 40, "", &asks, Duration::ZERO).unwrap().unwrap();
        stage.send(Command::Viewport { width: 900., height: 700., scale: 1. });
        // Zoomed, so that the wheel moves the image, and with the picker open for its field.
        stage.act(Action::Actual);
        stage.act(Action::Picker);
        let mut last = "opening";
        for (gap, which, hold) in steps {
            let (name, commands) = &uses[which];
            pass(&mut stage, gap);
            prop_assert!(!stage.view.star, "shown {gap} ms after {last}");
            for command in commands {
                stage.send(command.clone());
                // Holding still for long isn't idling.
                if matches!(command, Command::Press { .. } | Command::Slide { .. }) { pass(&mut stage, hold) }
            }
            cx.collect(name);
            last = name;
        }
        pass(&mut stage, 9_999);
        prop_assert!(!stage.view.star, "shown a moment early");
        pass(&mut stage, 1);
        prop_assert!(stage.view.star, "not shown in time");
    })
    .check();
}

/// Time goes by. The host ticks when it was asked to, and at the end.
fn pass(stage: &mut Stage, ms: u64) {
    let end = stage.now + Duration::from_millis(ms);
    while let Some(wake) = stage.view.wake.filter(|wake| stage.now + Duration::from_millis(*wake) <= end) {
        stage.now += Duration::from_millis(wake);
        stage.send(Command::Tick);
    }
    stage.now = end;
    stage.send(Command::Tick);
}
