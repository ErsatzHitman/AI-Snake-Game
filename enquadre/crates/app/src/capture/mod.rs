//! `--capture`: the delay, the screenshot, the full-screen selection, then what the trigger asks for.

mod screen;
mod window;

use crate::{
    child::{self, PreparedEditor, Selection},
    log, output, platform, store,
};
use enquadre_core::{
    capture::{Action, Rect},
    config::{QuickActions, Settings, Trigger},
    render::Image,
};
use screen::{After, Ending, Screen};
use std::{sync::mpsc, thread::JoinHandle};

pub fn run(trigger: Trigger) {
    let Some(selection) = Selection::begin() else { return };
    selection.wait_delay();
    log::trace("capture-start");
    let settings = store::load();
    let quick = log::answer(settings.quick_actions(trigger)).unwrap_or_default();
    let (editor, crops) = Editor::new(quick);
    // The screenshot and the window system start side by side.
    let (keep, kept) = mpsc::channel();
    // On macOS only this thread may ask for the pointer.
    let pointer = if cfg!(target_os = "macos") { platform::cursor() } else { None };
    let work = std::thread::spawn({
        let settings = settings.clone();
        move || {
            let screen = shoot(&settings, quick, pointer, &selection);
            let _ = keep.send(selection);
            screen
        }
    });
    let start = editor.start.clone();
    let closed = window::run(move || {
        let screen = work.join().ok().flatten()?;
        let hooks = window::Hooks {
            shown: Box::new(move || {
                if let Some(start) = start {
                    let _ = start.send(());
                }
            }),
            settled: Box::new(move |image, area, anchor| {
                if let Some(crops) = &crops {
                    let _ = crops.send((image, area, anchor));
                }
            }),
        };
        Some((screen, hooks))
    });
    log::trace("overlay-closed");
    let input_time = platform::input_time();
    let selection = kept.try_recv();
    let (ending, screen) = match closed {
        Ok(Some(closed)) => closed,
        Ok(None) => return,
        Err(error) => return eprintln!("Could not open the capture screen: {error}"),
    };
    // Before the next capture can start, which happens as `selection` goes.
    if let (Ending::Selection { area, .. }, Ok(selection)) = (&ending, &selection) {
        selection.remember_region(&screen.faces[area.face].name, area.rect);
    }
    drop(selection);
    if !matches!(ending, Ending::Cancel | Ending::Color(_)) {
        output::play_shutter();
    }
    // An editor that isn't needed must not wait for as long as this process holds the clipboard.
    let edits = matches!(&ending, Ending::Selection { after: After::Do(Action::Edit), .. });
    let editor = edits.then_some(editor);
    match ending {
        Ending::Cancel => {}
        Ending::Color(hex) => output::copy_color(hex),
        Ending::Selection { after, area, image } => {
            let anchor = screen.center(area);
            drop(screen);
            match after {
                After::Quick => output::quick_finish(image, quick),
                After::Do(Action::Copy) => drop(output::copy(output::Clip::Image(image))),
                After::Do(Action::Save) if settings.ask_save => child::ask_where_to_save(image, anchor),
                After::Do(Action::Save) => output::direct_save(&image),
                After::Do(Action::Edit) => {
                    if let Some(editor) = editor {
                        editor.show(image, area.rect, anchor, input_time);
                    }
                }
            }
        }
    }
    output::hold_clipboard();
}

/// Takes the screenshot and draws the first frame.
fn shoot(settings: &Settings, quick: QuickActions, pointer: Option<(i32, i32)>, selection: &Selection) -> Option<Screen> {
    let span = log::span("capture.screenshot");
    let shots = match platform::shoot(settings.cursor) {
        Ok(shots) => shots,
        Err(platform::Error::Unsupported) => return eprintln_none("Could not capture the screen."),
        Err(platform::Error::Failed(error)) => return eprintln_none(&format!("Capture failed: {error}")),
    };
    span.finish_with(|| format!("screens={}", shots.len()));
    log::trace("capture-done");
    let pointer = if cfg!(target_os = "macos") { pointer } else { platform::cursor() };
    let screen = Screen::new(shots, settings, quick, pointer, |shot| {
        let targets = platform::snap_targets(shot).unwrap_or_else(|_| shot.monitors.iter().map(|monitor| monitor.area).collect());
        (targets, selection.last_region(&shot.name))
    });
    log::trace("first-frame-drawn");
    screen
}

fn eprintln_none<T>(message: &str) -> Option<T> {
    eprintln!("{message}");
    None
}

/// The editor that gets ready while the area is being selected, on a thread of its own: starting it and
/// copying images to it must not hold up the pointer.
struct Editor {
    /// Starts it. `None` when the capture ends without one.
    start: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<Option<PreparedEditor>>>,
}

type Crop = (Image, Rect, (i32, i32));

impl Editor {
    fn new(quick: QuickActions) -> (Editor, Option<mpsc::Sender<Crop>>) {
        if quick != QuickActions::default() {
            return (Editor { start: None, thread: None }, None);
        }
        let (start, started) = mpsc::channel();
        let (crops, settled) = mpsc::channel::<Crop>();
        let thread = std::thread::spawn(move || {
            started.recv().ok()?;
            let mut editor = PreparedEditor::start()?;
            while let Ok(mut crop) = settled.recv() {
                // Only the newest matters.
                while let Ok(newer) = settled.try_recv() {
                    crop = newer;
                }
                editor.prepare(crop.0, crop.1, crop.2);
            }
            Some(editor)
        });
        (Editor { start: Some(start), thread: Some(thread) }, Some(crops))
    }

    /// Shows it. The capture screen has closed, so no more areas come.
    fn show(self, image: Image, area: Rect, anchor: (i32, i32), input_time: u32) {
        drop(self.start);
        let prepared = self.thread.and_then(|thread| thread.join().ok().flatten());
        if let Some(editor) = prepared.or_else(PreparedEditor::start)
            && let Some(unsent) = editor.show(|| image, area, anchor, input_time)
        {
            child::edit_capture(&unsent);
        }
    }
}
