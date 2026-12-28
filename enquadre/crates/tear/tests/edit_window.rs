//! What the editor's window shows around the image: sheets, notices, questions, keys and the hex field.

mod edit_support;

use edit_support::*;
use enquadre_core::{
    edit::{Action, Catalog, Command, DiscardChoice, Editor, Effect, Held, OcrEngine, Settings, ShapeTool, Slider, Tool, TrayItem, View},
    model::{Rect, pt},
};
use std::time::Duration;
use tear_pbt::prelude::*;

fn strike(key: &str, ctrl: bool, shift: bool) -> Command {
    Command::Key { key: key.into(), ctrl, shift, alt: false, text: None }
}

fn with(settings: Settings) -> Stage {
    let mut stage = Stage::blank(300, 200);
    stage.editor = Editor::new(300, 200, "", &settings, Duration::ZERO).unwrap().unwrap();
    stage.send(Command::Viewport { width: 1000., height: 800., scale: 1. });
    stage
}

fn wait(stage: &mut Stage, ms: u64) {
    stage.now += Duration::from_millis(ms);
}

/// Clicks into the image with the Text tool and types.
fn write(stage: &mut Stage, text: &str) {
    stage.act(Action::Tool { tool: Tool::Text });
    let at = stage.on(30., 60.);
    stage.send(Command::Press { at, clicks: 1 });
    stage.send(Command::Release { at });
    stage.send(Command::InsertText { text: text.into(), range: None });
}

fn draw(stage: &mut Stage) {
    stage.act(Action::Tool { tool: Tool::Shapes });
    let (a, b) = (stage.on(100., 100.), stage.on(200., 160.));
    stage.drag(a, b);
}

#[tear_pbt::test]
fn a_sheet_over_the_editor_keeps_the_keys_from_the_text() {
    let key = gens::constant_from([
        ("enter", false), ("backspace", false), ("delete", false), ("v", true), ("left", false), ("home", false), ("enter", true), ("a", false),
    ]);
    let busy = gens::constant_from(["typing", "sampling", "drawing", "sampling a text"]);
    property((busy, gens::bool(), gens::vec(key, 0..=5), gens::bool()), |cx, (busy, menu, keys, picker)| {
        let mut stage = with(settings());
        if busy.contains("t") && busy != "sampling" { write(&mut stage, "ab\ncd") } else { draw(&mut stage) }
        if picker {
            stage.act(Action::Picker);
        }
        if busy.starts_with("sampling") {
            stage.act(Action::SampleColor);
        }
        cx.collect(busy);
        let (document, open) = (stage.document(), stage.view.clone());
        let sheet = if menu { Action::FormatMenu } else { Action::Shortcuts };
        stage.act(sheet);
        prop_assert!(stage.view.shortcuts != menu && stage.view.format_menu == menu);
        prop_assert!(stage.view.text.as_ref().is_none_or(|text| !text.input));
        let typing = open.text.is_some();
        for (key, ctrl) in keys {
            if !typing { break }
            let view = stage.send(strike(key, ctrl, false)).clone();
            prop_assert_eq!(stage.document(), document.clone(), "{key} changed the text behind the sheet");
            prop_assert_eq!(view.text.map(|text| text.selected), open.text.as_ref().map(|text| text.selected), "{key} moved the caret");
            prop_assert!(!view.effects.contains(&Effect::PasteText), "{key} pastes");
        }
        // Escape closes what is on top, and only that.
        let view = stage.key("escape").clone();
        prop_assert!(!view.shortcuts && !view.format_menu);
        prop_assert_eq!((view.tool, view.selected, stage.document()), (open.tool, open.selected, document));
        prop_assert_eq!(view.text, open.text);
    })
    .cover("typing", 10.)
    .cover("sampling", 10.)
    .check();
}

/// The keys of the shortcuts sheet, as `Command::Key` names them.
fn keys_of(text: &str) -> Vec<(String, bool, bool)> {
    text.split(" · ").map(|one| {
        // `Ctrl++` isn't there, so every plus joins.
        let (ctrl, rest) = (one.contains("Ctrl+"), one.replace("Ctrl+", ""));
        let (shift, rest) = (rest.contains("Shift+"), rest.replace("Shift+", ""));
        let name = match rest.as_str() { "Del" => "delete".into(), "Esc" => "escape".into(), name => name.to_lowercase() };
        (name, ctrl, shift)
    }).collect()
}

#[tear_pbt::test]
fn every_listed_key_does_what_its_row_says() {
    let catalog = Catalog::new().unwrap();
    let tool = |tool: Tool| Action::Tool { tool };
    let zoom = |direction| Action::Zoom { direction };
    let expected = |label: &str| match label {
        "Select and move" => vec![tool(Tool::Select)],
        "Pen" => vec![tool(Tool::Pen)],
        "Highlight" => vec![tool(Tool::Highlight)],
        "Arrow" => vec![tool(Tool::Arrow)],
        "Shapes" => vec![tool(Tool::Shapes)],
        "Text" => vec![tool(Tool::Text)],
        "Redact" => vec![tool(Tool::Redact)],
        "Crop" => vec![tool(Tool::Crop)],
        "Frame" => vec![tool(Tool::Frame)],
        "Spotlight" => vec![tool(Tool::Spotlight)],
        "Numbered step" => vec![tool(Tool::Step)],
        "Color picker" => vec![tool(Tool::ColorPicker)],
        "Undo / redo" => vec![Action::Undo, Action::Redo],
        "Copy image" => vec![Action::Copy],
        "Copy text (OCR)" => vec![Action::CopyText],
        "Save / Save as" => vec![Action::Save, Action::SaveAs],
        "Paste an image as a layer" => vec![Action::Paste],
        "Delete selection" => vec![Action::Delete],
        "Duplicate" => vec![Action::Duplicate],
        "Forward / backward" => vec![Action::Forward, Action::Backward],
        "Rotate / flip / reset" => vec![Action::Rotate, Action::Flip, Action::Reset],
        "Zoom in / out" => vec![zoom(1), zoom(-1)],
        "Fit / 100%" => vec![Action::Fit, Action::Actual],
        _ => vec![],
    };
    let mut rows = vec![];
    for row in catalog.shortcuts.iter().flat_map(|group| &group.rows) {
        let (keys, actions) = (keys_of(&row.keys), expected(&row.label));
        if actions.is_empty() {
            assert!(["Nudge (Shift: 10 px)", "Finish crop or text", "Pan when zoomed"].contains(&row.label.as_str()), "{row:?} isn't tested");
            continue;
        }
        for (i, key) in keys.iter().enumerate() {
            // Two keys of one action, or a key for each.
            rows.push((key.clone(), if actions.len() == keys.len() { actions[i] } else { actions[0] }, row.label.clone()));
        }
    }
    assert_eq!(rows.len(), 39);
    let first = gens::vec(gens::constant_from([
        tool(Tool::Shapes), tool(Tool::Select), tool(Tool::Crop), tool(Tool::Frame), Action::Undo, Action::Shadow, Action::Rotate, Action::Duplicate, zoom(1),
    ]), 0..=4);
    property((gens::usize_range(0..=rows.len() - 1), first), |cx, (row, first)| {
        let ((key, ctrl, shift), action, label) = rows[row].clone();
        let mut ends: Vec<(View, _)> = vec![];
        for command in [strike(&key, ctrl, shift), Command::Act { action }] {
            let mut stage = with(settings());
            draw(&mut stage);
            draw(&mut stage);
            for action in &first {
                stage.act(*action);
            }
            let was = stage.document();
            let mut view = stage.send(command).clone();
            view.handled = false;
            if stage.document() != was { cx.collect("changed") }
            ends.push((view, stage.document()));
        }
        prop_assert_eq!(ends[0].clone(), ends[1].clone(), "{label}: {key}");
    })
    .cover("changed", 5.)
    .check();
}

/// Text recognition as its messages tell it.
#[derive(Debug, Default)]
struct Reading {
    prompt: Option<(OcrEngine, Option<String>)>,
    status: Option<&'static str>,
    request: u64,
    engine: Option<OcrEngine>,
    installed: bool,
}

#[derive(Clone, Debug)]
enum Ocr {
    CopyText,
    Read(OcrEngine),
    Key(&'static str),
    Dismiss,
    /// An answer to the last question, or to one before it.
    Answer { old: bool, text: Option<String>, error: Option<String> },
    Copy,
    CopyColor,
}

fn other(engine: OcrEngine) -> OcrEngine {
    if engine == OcrEngine::System { OcrEngine::Paddle } else { OcrEngine::System }
}

#[tear_pbt::test]
fn text_recognition_asks_once_and_never_overwrites_a_newer_copy() {
    let engine = || gens::constant_from([OcrEngine::System, OcrEngine::Paddle]);
    let step = gens::frequency([
        (4, gens::constant(Ocr::CopyText)),
        (1, engine().map(Ocr::Read)),
        (4, gens::constant_from(["enter", "space", "tab", "up", "down", "escape"]).map(Ocr::Key)),
        (1, gens::constant(Ocr::Dismiss)),
        (5, gens::tuple((gens::frequency([(4, gens::constant(false)), (1, gens::constant(true))]), gens::constant_from(["", "found", "日本"]), gens::frequency([(2, gens::constant(false)), (1, gens::constant(true))])))
            .map(|(old, text, fails)| Ocr::Answer { old, text: (!fails).then(|| text.into()), error: fails.then(|| "no".into()) })),
        (1, gens::constant_from([Ocr::Copy, Ocr::CopyColor])),
    ]);
    let paddle = gens::constant_from([None, Some(false), Some(false), Some(false), Some(true), Some(true)]);
    let chosen = gens::frequency([(4, gens::constant(None)), (1, engine().map(Some))]);
    property((paddle, chosen, gens::vec(step, 1..=16)), |cx, (paddle, chosen, steps)| {
        let mut stage = with(Settings { paddle, ocr_engine: chosen, ..settings() });
        let mut model = Reading { engine: chosen, installed: paddle == Some(true), ..Reading::default() };
        let mut running = None;
        for step in steps {
            let mut starts = None;
            let mut copied = None;
            let covered = model.prompt.is_some();
            let command = match &step {
                Ocr::CopyText => Command::Act { action: Action::CopyText },
                Ocr::Read(engine) => Command::Act { action: Action::ReadText { engine: *engine } },
                // Outside the question these belong to the image.
                Ocr::Key(_) if !covered => continue,
                Ocr::Key(key) => strike(key, false, false),
                Ocr::Dismiss => Command::DismissOcr,
                Ocr::Answer { old, text, error } => {
                    let Some((request, engine)) = running else { continue };
                    let request = if *old { request - 1 } else { request };
                    Command::TextRead { request, engine, text: text.clone(), error: error.clone() }
                }
                Ocr::Copy => Command::Act { action: Action::Copy },
                Ocr::CopyColor => Command::Act { action: Action::CopyColor { color: 5 } },
            };
            match &step {
                Ocr::CopyText if model.status.is_none() => match (paddle, model.engine) {
                    (None, _) => starts = Some(OcrEngine::System),
                    (_, Some(engine)) => starts = Some(engine),
                    _ => model.prompt = Some((OcrEngine::System, None)),
                },
                Ocr::Read(engine) if model.status.is_none() => starts = Some(*engine),
                Ocr::Key("escape") | Ocr::Dismiss => model.prompt = None,
                Ocr::Key("enter" | "space") => starts = model.prompt.as_ref().map(|prompt| prompt.0),
                Ocr::Key(_) => model.prompt = model.prompt.take().map(|(engine, error)| (other(engine), error)),
                Ocr::Answer { old, text, error } => {
                    let (request, engine) = running.take().unwrap();
                    model.status = None;
                    if engine == OcrEngine::Paddle && text.is_some() && paddle.is_some() { model.installed = true }
                    if !old && request == model.request {
                        if let Some(error) = error {
                            if paddle.is_some() { model.prompt = Some((other(engine), Some(error.clone()))) }
                        } else if text.as_deref() != Some("") {
                            copied = text.clone();
                        }
                    } else {
                        cx.collect("too late");
                    }
                }
                Ocr::Copy | Ocr::CopyColor => model.request += 1,
                _ => {}
            }
            if model.status.is_some() { starts = None }
            if let Some(engine) = starts {
                if model.prompt.take().is_some() { model.engine = Some(engine) }
                let download = engine == OcrEngine::Paddle && paddle.is_some() && !model.installed;
                model.status = Some(if download { "Downloading PaddleOCR…" } else { "Reading text…" });
                model.request += 1;
                running = Some((model.request, engine));
            }
            let view = stage.send(command).clone();
            let sent = view.effects.iter().find_map(|effect| if let Effect::ReadText { request, engine, download } = effect { Some((*request, *engine, *download)) } else { None });
            prop_assert_eq!(sent.map(|s| (s.0, s.1)), starts.map(|engine| (model.request, engine)), "{step:?}");
            prop_assert_eq!(sent.map(|s| s.2), starts.map(|_| model.status == Some("Downloading PaddleOCR…")));
            let text = view.effects.iter().find_map(|effect| if let Effect::CopyText { text, .. } = effect { Some(text.clone()) } else { None });
            prop_assert_eq!(text.filter(|text| !text.starts_with('#')), copied, "{step:?}");
            prop_assert_eq!(view.ocr.as_ref().map(|ocr| (ocr.choice, ocr.error.clone())), model.prompt.clone(), "{step:?}");
            if let Some(ocr) = &view.ocr {
                cx.collect("asked");
                prop_assert_eq!(ocr.installed, model.installed);
            }
            if let Some(status) = model.status {
                prop_assert_eq!(view.notice.as_ref().map(|notice| notice.label.as_str()), Some(status));
            }
        }
    })
    .cover("asked", 30.)
    .cover("too late", 5.)
    .check();
}

#[tear_pbt::test]
fn unsaved_edits_are_never_lost_to_a_key() {
    #[derive(Clone, Debug)]
    enum Turn { Draw, Write(&'static str), Act(Action), Key(&'static str), Saved { ok: bool }, Sheet }
    let turn = gens::frequency([
        (3, gens::constant(Turn::Draw)),
        (2, gens::constant_from(["a", " ", ""]).map(Turn::Write)),
        (3, gens::constant_from([Action::Undo, Action::Redo, Action::Save, Action::Copy, Action::SampleColor, Action::Picker, Action::Shadow, Action::Delete, Action::Tool { tool: Tool::Select }]).map(Turn::Act)),
        (12, gens::constant_from(["escape", "escape", "escape", "escape", "enter", "space", "tab", "left", "q", "backspace"]).map(Turn::Key)),
        (2, gens::bool().map(|ok| Turn::Saved { ok })),
        (1, gens::constant(Turn::Sheet)),
    ]);
    let confirm = gens::frequency([(3, gens::constant(true)), (1, gens::constant(false))]);
    property((confirm, gens::bool(), gens::vec(turn, 1..=20)), |cx, (confirm, typed, turns)| {
        let mut stage = with(Settings { confirm_discard: confirm, ..settings() });
        if typed { write(&mut stage, "a") } else { draw(&mut stage) }
        let mut saves = vec![];
        for turn in turns {
            let before = stage.view.clone();
            match &turn {
                Turn::Draw if before.discard.is_none() && !before.shortcuts => draw(&mut stage),
                Turn::Write(text) if before.discard.is_none() && !before.shortcuts => write(&mut stage, text),
                Turn::Draw | Turn::Write(_) => continue,
                Turn::Act(action) => _ = stage.act(*action),
                Turn::Key(key) => _ = stage.key(key),
                Turn::Saved { ok } => {
                    let Some(snapshot) = saves.pop() else { continue };
                    stage.send(Command::ImageSaved { snapshot, ask: true, ok: *ok });
                }
                Turn::Sheet => _ = stage.act(Action::Shortcuts),
            }
            let view = stage.view.clone();
            saves.extend(view.effects.iter().filter_map(|effect| if let Effect::SaveImage { snapshot, .. } = effect { Some(*snapshot) } else { None }));
            if view.effects.contains(&Effect::CloseWindow) {
                cx.collect("closed");
                let agreed = before.discard == Some(DiscardChoice::Discard) && matches!(turn, Turn::Key("enter" | "space"));
                prop_assert!(agreed || !confirm || !before.unsaved, "closed by {turn:?} with unsaved edits");
                return;
            }
            // The question goes away once there is nothing to lose.
            if view.discard.is_some() {
                cx.collect("asked");
                prop_assert!(before.discard.is_some() || matches!(turn, Turn::Key("escape")), "{turn:?} asked");
                prop_assert!(view.unsaved, "{turn:?} left a question about nothing");
            }
        }
        // Escape leads out of anything in a few steps.
        for _ in 0..9 {
            if stage.view.discard.is_some() {
                if stage.view.discard == Some(DiscardChoice::Cancel) { stage.key("tab"); }
                prop_assert!(stage.key("enter").effects.contains(&Effect::CloseWindow));
                return;
            }
            if stage.key("escape").effects.contains(&Effect::CloseWindow) { return }
        }
        panic!("escape never closes: {:?}", stage.view);
    })
    .cover("closed", 10.)
    .cover("asked", 12.)
    .check();
}

#[tear_pbt::test]
fn the_star_reminder_waits_for_its_time() {
    #[derive(Clone, Copy, Debug)]
    enum Event { Use, Copied(bool), Saved(bool), Dismiss, Visit, Look, Nothing }
    let event = gens::frequency([
        (2, gens::constant(Event::Use)), (4, gens::bool().map(Event::Copied)), (2, gens::bool().map(Event::Saved)),
        (1, gens::constant_from([Event::Dismiss, Event::Visit])), (2, gens::constant_from([Event::Look, Event::Nothing])),
    ]);
    let gap = gens::frequency([(4, gens::u64_range(0..=6000)), (2, gens::u64_range(9990..=10_010)), (1, gens::u64_range(10_000..=90_000))]);
    property((gens::u32_range(0..=7), gens::bool(), gens::vec(gens::tuple((gap, event)), 1..=14)), |cx, (exports, answered, events)| {
        let answered = answered && exports % 2 == 0;
        let mut stage = with(Settings { exports, star_answered: answered, ..settings() });
        let (mut count, mut answered, mut last, mut showing, mut now) = (exports, answered, 0, false, 0);
        let mut notice: Option<u64> = None;
        for (gap, event) in events {
            // The host ticks when it was asked to.
            let end = now + gap;
            while let Some(wake) = stage.view.wake.filter(|wake| now + wake <= end) {
                now += wake;
                wait(&mut stage, wake);
                stage.send(Command::Tick);
                showing |= count >= 5 && !answered && now - last >= 10_000;
                prop_assert_eq!(stage.view.star, showing, "at {now}, last used at {last}");
                notice = notice.filter(|until| *until > now);
                prop_assert_eq!(stage.view.copied, notice.is_some(), "at {now}");
            }
            wait(&mut stage, end - now);
            now = end;
            showing |= count >= 5 && !answered && now - last >= 10_000;
            notice = notice.filter(|until| *until > now);
            let answers = matches!(event, Event::Dismiss | Event::Visit) && showing;
            let command = match event {
                Event::Use => Command::Act { action: Action::Fit },
                Event::Copied(ok) => {
                    // Its request comes from the button, which is a use.
                    stage.act(Action::Copy);
                    let request = stage.view.effects.iter().find_map(|e| if let Effect::CopyImage { request } = e { Some(*request) } else { None }).unwrap();
                    (last, notice) = (now, None);
                    if ok { notice = Some(now + 1600) }
                    Command::ImageCopied { request, ok }
                }
                Event::Saved(ok) => Command::ImageSaved { snapshot: 99, ask: true, ok },
                Event::Dismiss if showing => Command::Act { action: Action::StarDismiss },
                Event::Visit if showing => Command::Act { action: Action::StarGitHub },
                Event::Look => Command::Move { at: pt(5., 90.), held: Held::None, shift: false },
                _ => Command::Tick,
            };
            let view = stage.send(command).clone();
            if matches!(event, Event::Use) || answers { last = now }
            let exported = matches!(event, Event::Copied(true) | Event::Saved(true)) && !answered;
            prop_assert_eq!(view.effects.contains(&Effect::CountExport), exported);
            if exported { count += 1 }
            prop_assert_eq!(view.effects.contains(&Effect::AnswerStar), answers);
            if answers { (answered, showing) = (true, false) }
            showing |= count >= 5 && !answered && now - last >= 10_000;
            prop_assert_eq!(view.star, showing, "{event:?} at {now}, last used at {last}, {count} exports");
            prop_assert_eq!(view.copied, notice.is_some(), "{event:?} at {now}");
            if showing { cx.collect("showing") }
            if notice.is_some() { cx.collect("copied") }
        }
    })
    .cover("showing", 20.)
    .cover("copied", 20.)
    .check();
}

/// The hex field: what is typed in it, and whether the next key replaces it.
#[derive(Clone, Debug, Default)]
struct Field {
    text: String,
    all: bool,
    focused: bool,
}

fn hex(text: &str) -> Option<u32> {
    let bare = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if !bare.chars().all(|c| c.is_ascii_hexdigit()) { return None }
    match bare.len() {
        6 => u32::from_str_radix(bare, 16).ok(),
        3 => u32::from_str_radix(&bare.chars().flat_map(|c| [c, c]).collect::<String>(), 16).ok(),
        _ => None,
    }
}

#[tear_pbt::test]
fn the_hex_field_takes_a_color_and_nothing_else() {
    #[derive(Clone, Debug)]
    enum Stroke { Press, Type(char), Key(&'static str, bool), Paste(String), Blur }
    let pasted = gens::one_of([gens::constant_from(["#fff", "0af", "#12345678", " #ABCDEF ", "12 34 56", "", "##", "#", "é12", "xyz"]).map(String::from), words()]);
    let stroke = gens::frequency([
        (2, gens::constant(Stroke::Press)),
        (14, gens::constant_from("0123456789abcdefABCDEF##gé 😀".chars().collect::<Vec<_>>()).map(Stroke::Type)),
        (4, gens::constant_from([("backspace", false), ("backspace", false), ("backspace", true), ("left", false), ("a", true), ("enter", false), ("tab", false), ("v", true), ("c", true)]).map(|(key, ctrl)| Stroke::Key(key, ctrl))),
        (2, pasted.map(Stroke::Paste)),
        (1, gens::constant(Stroke::Blur)),
    ]);
    property(gens::vec(stroke, 1..=24), |cx, strokes| {
        let mut stage = with(settings());
        draw(&mut stage);
        stage.act(Action::Picker);
        let mut color = stage.view.picker.as_ref().unwrap().color;
        let mut field = Field { text: format!("#{color:06X}"), ..Field::default() };
        for stroke in strokes {
            let add = |field: &mut Field, typed: &str| -> Option<u32> {
                let mut text = if field.all { String::new() } else { field.text.clone() };
                let mut any = false;
                for c in typed.chars() {
                    if c == '#' {
                        any = true;
                        if text.is_empty() { text.push('#') }
                    } else if c.is_ascii_hexdigit() {
                        any = true;
                        if text.trim_start_matches('#').len() < 6 { text.push(c.to_ascii_uppercase()) }
                    }
                }
                if !any { return None }
                (field.text, field.all) = (text, false);
                if field.text.trim_start_matches('#').len() == 6 { hex(&field.text) } else { None }
            };
            let shown = format!("#{color:06X}");
            let mut set = None;
            let command = match &stroke {
                Stroke::Press => {
                    if field.focused { field.all = false } else { field = Field { text: shown.clone(), all: true, focused: true } }
                    Command::PressHex
                }
                // Outside the field letters are shortcuts.
                Stroke::Type(_) | Stroke::Key(..) if !field.focused => continue,
                Stroke::Type(c) => {
                    set = add(&mut field, &c.to_string());
                    Command::Key { key: c.to_lowercase().to_string(), ctrl: false, shift: false, alt: false, text: Some(c.to_string()) }
                }
                Stroke::Key(key, ctrl) => {
                    match (*key, ctrl) {
                        ("backspace", _) if field.all || *ctrl => (field.text, field.all) = (String::new(), false),
                        ("backspace", _) => _ = field.text.pop(),
                        ("left", _) => field.all = false,
                        ("a", _) => field.all = true,
                        ("enter", _) => {
                            set = hex(&field.text);
                            field = Field { text: set.map_or(shown.clone(), |c| format!("#{c:06X}")), ..Field::default() };
                        }
                        ("tab", _) => {
                            if hex(&field.text).is_none() { field.text = shown.clone() }
                            (field.all, field.focused) = (false, false);
                        }
                        _ => {}
                    }
                    strike(key, *ctrl, false)
                }
                Stroke::Paste(text) => {
                    set = if let Some(color) = hex(text) {
                        (field.text, field.all) = (format!("#{color:06X}"), false);
                        Some(color)
                    } else {
                        add(&mut field, text)
                    };
                    Command::PastedHex { text: text.clone() }
                }
                Stroke::Blur => {
                    field.focused = false;
                    Command::BlurHex
                }
            };
            let view = stage.send(command).clone();
            color = set.unwrap_or(color);
            if set.is_some() { cx.collect("set") }
            let picker = view.picker.expect("the picker stays open");
            prop_assert_eq!((picker.color, picker.focused), (color, field.focused), "after {stroke:?}");
            let ink = stage.document().shapes[0].color;
            prop_assert_eq!(u32::from(ink.r) << 16 | u32::from(ink.g) << 8 | u32::from(ink.b), color, "after {stroke:?}");
            if field.focused {
                cx.collect("focused");
                prop_assert_eq!((&picker.hex, picker.select_all), (&field.text, field.all), "after {stroke:?}");
                prop_assert_eq!(picker.invalid, !field.text.is_empty() && hex(&field.text).is_none(), "{:?}", field.text);
            } else {
                prop_assert_eq!(picker.hex, format!("#{color:06X}"), "after {stroke:?}");
            }
        }
    })
    .cover("focused", 40.)
    .cover("set", 15.)
    .check();
}

#[tear_pbt::test]
fn the_magnifier_and_the_question_stay_in_the_window() {
    let side = || gens::i32_range(360..=2000);
    property((side(), side(), gens::u32_range(1..=1500), gens::u32_range(1..=1500), gens::tuple((gens::i32_range(0..=1000), gens::i32_range(0..=1000))), gens::i32_range(-100..=2100)), |cx, (w, h, iw, ih, (x, y), inset)| {
        let mut stage = Stage::blank(iw, ih);
        let (width, height) = (w as f32, h as f32);
        stage.send(Command::Viewport { width, height, scale: 1. });
        stage.desk.screen = Some(enquadre_core::render::Image { width: iw, height: ih, pixels: vec![77; (iw * ih * 4) as usize] });
        stage.act(Action::Tool { tool: Tool::ColorPicker });
        let r = stage.view.image;
        let at = pt((r.x + r.w * x as f32 / 1001.).floor(), (r.y + r.h * y as f32 / 1001.).floor());
        let view = stage.send(Command::Move { at, held: Held::None, shift: false }).clone();
        if let Some(loupe) = view.loupe {
            cx.collect("magnified");
            // The panel is 114 by 144: the pixels, their border and the color's name.
            let (a, b) = (loupe.at, pt(loupe.at.x + 114., loupe.at.y + 144.));
            prop_assert!(a.x >= 0. && b.x <= width && a.y >= 52. && b.y <= height, "{a:?} in {width} {height}");
            prop_assert!(at.x < a.x || at.x > b.x || at.y < a.y || at.y > b.y, "{a:?} covers {at:?}");
        }
        stage.send(Command::OcrButton { inset: inset as f32 });
        stage.act(Action::CopyText);
        let ocr = stage.view.ocr.clone().expect("a question");
        prop_assert!(ocr.left >= 8. && ocr.left + 330. <= width - 8., "{} in {width}", ocr.left);
    })
    .cover("magnified", 80.)
    .check();
}

#[tear_pbt::test]
fn a_held_slider_ends_the_same_whatever_way_it_went() {
    let slider = gens::constant_from([Slider::Size, Slider::Strength, Slider::Padding, Slider::Radius, Slider::Hue, Slider::Shade]);
    let stop = || gens::tuple((gens::i32_range(-20..=120), gens::i32_range(-20..=120)));
    let what = gens::constant_from(["shape", "text", "redact", "frame", "nothing"]);
    property((slider, gens::vec(stop(), 0..=4), stop(), what), |cx, (slider, way, end, what)| {
        let mut ends = vec![];
        for way in [&way[..], &[]] {
            let mut stage = with(settings());
            match what {
                "shape" => draw(&mut stage),
                "text" => write(&mut stage, "a"),
                "redact" => {
                    stage.act(Action::Tool { tool: Tool::Redact });
                    let (a, b) = (stage.on(100., 100.), stage.on(200., 160.));
                    stage.drag(a, b);
                }
                "frame" => _ = stage.act(Action::Tool { tool: Tool::Frame }),
                _ => _ = stage.act(Action::Shape { shape: ShapeTool::Circle }),
            }
            if matches!(slider, Slider::Hue | Slider::Shade) {
                stage.act(Action::Picker);
            }
            let before = stage.document();
            let bounds = Rect { x: 0., y: 0., w: 100., h: 100. };
            let place = |p: (i32, i32)| pt(p.0 as f32, p.1 as f32);
            let first = way.first().copied().unwrap_or(end);
            stage.send(Command::Slide { slider, at: place(first), bounds });
            for p in way {
                stage.send(Command::Move { at: place(*p), held: Held::Left, shift: false });
            }
            stage.send(Command::Release { at: place(end) });
            stage.act(Action::Tool { tool: Tool::Select });
            let after = stage.document();
            // One drag is at most one step, besides the text's own.
            if what != "text" && after != before {
                cx.collect("changed");
                stage.act(Action::Undo);
                prop_assert_eq!(stage.document(), before);
                stage.act(Action::Redo);
            }
            let trays = [Tool::Shapes, Tool::Redact, Tool::Text].map(|tool| stage.act(Action::Tool { tool }).tray.clone());
            ends.push((after, trays));
        }
        prop_assert_eq!(ends[0].clone(), ends[1].clone());
    })
    .cover("changed", 30.)
    .check();
}

#[tear_pbt::test]
fn the_text_being_typed_gets_the_keyboard_back() {
    let action = gens::constant_from([
        Action::Picker, Action::Picker, Action::Picker, Action::Shortcuts, Action::FormatMenu, Action::FormatMenu, Action::SampleColor, Action::CopyText,
        Action::ReadText { engine: OcrEngine::System }, Action::Copy, Action::Color { color: 0xff }, Action::ClearFill, Action::EditFill { on: true },
        Action::EditFill { on: false }, Action::Fit, Action::StarDismiss, Action::CopyColor { color: 1 }, Action::Undo, Action::Repository,
        Action::Quality { step: 5 }, Action::SetFormat { format: enquadre_core::edit::Format::Webp }, Action::Zoom { direction: 1 }, Action::Paste,
    ]);
    #[derive(Clone, Debug)]
    enum Turn { Act(Action), Send(Command), Key(&'static str), Write, Read { ok: bool } }
    let turn = gens::frequency([
        (6, action.map(Turn::Act)),
        (6, gens::constant_from([Action::Picker, Action::Shortcuts, Action::FormatMenu, Action::SampleColor, Action::ReadText { engine: OcrEngine::System }]).map(Turn::Act)),
        (3, gens::constant_from([Command::PressHex, Command::PressHex, Command::BlurHex, Command::DismissOcr, Command::Close, Command::Tick]).map(Turn::Send)),
        (4, gens::constant(Turn::Send(Command::MarkText { text: "\u{65e5}".into(), range: None, selected: None }))),
        (5, gens::constant(Turn::Key("escape"))),
        (3, gens::constant_from(["escape", "enter", "tab", "b", "1", "?"]).map(Turn::Key)),
        (8, gens::constant(Turn::Write)),
        (5, gens::bool().map(|ok| Turn::Read { ok })),
    ]);
    let paddle = gens::constant_from([None, Some(false), Some(false)]);
    property((paddle, gens::vec(turn, 1..=16)), |cx, (paddle, turns)| {
        let mut stage = with(Settings { paddle, ..settings() });
        write(&mut stage, "ab");
        let mut request = None;
        for turn in turns {
            let before = stage.view.clone();
            let covered = before.shortcuts || before.discard.is_some() || before.ocr.is_some();
            match &turn {
                Turn::Act(action) => _ = stage.act(*action),
                // Composing needs the platform's text input.
                Turn::Send(Command::MarkText { .. }) if !before.text.as_ref().is_some_and(|text| text.input) => continue,
                // Nothing under a sheet can be pressed.
                Turn::Send(Command::PressHex) if covered || before.format_menu => continue,
                Turn::Send(command) => _ = stage.send(command.clone()),
                Turn::Key(key) => _ = stage.send(Command::Key { key: (*key).into(), ctrl: false, shift: false, alt: false, text: (key.len() == 1).then(|| (*key).into()) }),
                Turn::Write if before.text.is_none() && !covered && !before.format_menu => write(&mut stage, "ab"),
                Turn::Write => continue,
                Turn::Read { ok } => {
                    let Some((request, engine)) = request.take() else { continue };
                    stage.send(Command::TextRead { request, engine, text: ok.then(|| "x".into()), error: (!ok).then(|| "no".into()) });
                }
            }
            let view = stage.view.clone();
            for effect in &view.effects {
                if let Effect::ReadText { request: id, engine, .. } = effect { request = Some((*id, *engine)) }
            }
            let sheet = view.shortcuts || view.format_menu;
            if view.ocr.is_some() && before.ocr.is_none() && view.text.is_some() { cx.collect("a question over the text") }
            if matches!(turn, Turn::Key("escape")) && (before.shortcuts || before.format_menu) && before.ocr.is_none() && before.discard.is_none() {
                cx.collect("closed a sheet");
                prop_assert!(!sheet, "escape went under the sheet");
                prop_assert_eq!(view.text.clone().map(|text| text.text), before.text.clone().map(|text| text.text));
            }
            if matches!(turn, Turn::Key(_)) && (before.shortcuts || before.format_menu) && before.text.is_some() {
                prop_assert_eq!(view.picker.as_ref().map(|picker| &picker.color), before.picker.as_ref().filter(|_| view.picker.is_some()).map(|picker| &picker.color));
            }
            let Some(text) = &view.text else { continue };
            if !text.input {
                cx.collect("covered");
                prop_assert_eq!(text.marked, None, "{turn:?} left the composition open");
            } else {
                prop_assert!(!sheet && view.ocr.is_none() && view.discard.is_none());
            }
            let free = !sheet && view.ocr.is_none() && view.picker.is_none() && view.tool != Tool::ColorPicker;
            prop_assert!(text.input || !free, "{turn:?} left the text without the keyboard");
            // A click on a button may take the keyboard too.
            let back = text.input && before.text.is_some_and(|text| !text.input);
            if back { cx.collect("back") }
            if back || text.input && matches!(turn, Turn::Act(_)) {
                let left = matches!(turn, Turn::Send(Command::BlurHex) | Turn::Key("tab"));
                prop_assert!(left || view.effects.contains(&Effect::FocusEditor), "{turn:?} doesn't ask for the keyboard");
            }
        }
    })
    .cover("covered", 30.)
    .cover("back", 15.)
    .cover("closed a sheet", 5.)
    .cover("a question over the text", 1.)
    .check();
}

#[tear_pbt::test]
fn sliders_and_labels_say_what_is_there() {
    let slider = || gens::constant_from([Slider::Size, Slider::Strength, Slider::Padding, Slider::Radius]);
    let turn = gens::frequency([
        (4, gens::tuple((slider(), gens::i32_range(-10..=210))).map(|(slider, to)| (slider, Some(to), 0))),
        (4, gens::tuple((slider(), gens::i64_range(-3..=3))).map(|(slider, delta)| (slider, None, delta))),
    ]);
    let side = || gens::u32_range(1..=2500);
    let look = gens::tuple((gens::bool(), gens::bool(), gens::i32_range(-4..=4), gens::constant_from([1., 1.25, 1.5, 2.])));
    property((side(), side(), look, gens::vec(turn, 1..=8)), |cx, (w, h, (drawn, turned, zoom, scale), turns)| {
        let mut stage = Stage::blank(w, h);
        stage.send(Command::Viewport { width: 1600., height: 1000., scale });
        if turned {
            stage.act(Action::Rotate);
        }
        let most = (w.max(h) as f32 * 0.25).clamp(64., 400.).round();
        for (slider, to, delta) in turns {
            stage.act(Action::Tool { tool: if matches!(slider, Slider::Padding | Slider::Radius) { Tool::Frame } else { Tool::Redact } });
            if drawn && matches!(slider, Slider::Strength) {
                let r = stage.view.image;
                stage.drag(pt(r.x - 9., r.y.max(60.)), pt(r.x + r.w + 9., r.y + r.h + 9.));
            }
            let shown = |stage: &Stage| stage.view.tray.iter().find_map(|item| match item {
                TrayItem::Slider { slider: s, position, value, .. } if *s == slider => Some((*position, value.clone())),
                _ => None,
            });
            // Redact has no size.
            let Some((before, _)) = shown(&stage) else {
                prop_assert_eq!(slider, Slider::Size);
                continue;
            };
            let bounds = Rect { x: 10., y: 0., w: 200., h: 10. };
            let (steps, unit) = match slider { Slider::Strength => (20., 5.), Slider::Padding => (most, 1.), _ => (120., 1.) };
            let there = match to {
                Some(to) => {
                    let at = pt(10. + to as f32, 5.);
                    stage.send(Command::Slide { slider, at, bounds });
                    stage.send(Command::Release { at });
                    (to as f32 / 200.).clamp(0., 1.)
                }
                None => {
                    stage.act(Action::Adjust { slider, delta });
                    let step = match slider { Slider::Strength => 0.05, Slider::Padding => 4. / most, _ => 2. / 120. };
                    (before + step * delta as f32).clamp(0., 1.)
                }
            };
            let (position, value) = shown(&stage).expect("the slider stays");
            prop_assert!((position - there).abs() <= 0.501 / steps, "{position} for {there}");
            let number: f32 = value.trim_end_matches('%').parse().unwrap();
            prop_assert!((number - position * steps * unit).abs() < 0.01 && number.fract() == 0., "{value} at {position}");
            cx.collect(if to.is_some() { "dragged" } else { "stepped" });
        }
        for _ in 0..zoom.abs() {
            stage.act(Action::Zoom { direction: zoom.signum().into() });
        }
        let output = stage.editor.output().unwrap();
        let (w, h) = if turned { (h, w) } else { (w, h) };
        let edge = output.layout.padding as u32 * 2;
        prop_assert_eq!((stage.view.width, stage.view.height), (w + edge, h + edge));
        prop_assert_eq!(&stage.view.size_label, &format!("{} \u{d7} {}", w + edge, h + edge));
        let percent: f32 = stage.view.zoom_label.trim_end_matches('%').parse().unwrap();
        // The image is on whole device pixels, the label isn't.
        let real = stage.view.scale * scale * 100.;
        prop_assert!((percent - real).abs() <= 0.51 + 51. / stage.view.width.max(stage.view.height) as f32, "{percent}% for {real}%");
        stage.act(Action::Tool { tool: Tool::Crop });
        let text = stage.view.tray.iter().find_map(|item| if let TrayItem::CropSize { text } = item { Some(text.clone()) } else { None });
        prop_assert_eq!(text, Some(format!("{w} \u{d7} {h}")));
    })
    .cover("dragged", 40.)
    .cover("stepped", 40.)
    .check();
}
