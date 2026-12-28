//! The editor window and its save dialog, each in a process of its own. The core's editor decides
//! everything; this shows its view, hands it the events and does what it asks.

mod chrome;
mod keep;
mod lines;
mod ocr;
mod painter;
mod panels;
mod session;
mod stage;
#[cfg(test)]
mod tests;

use crate::{
    dialog::{self, Ask},
    files, log, output, platform,
    report::{EditorInput, Handoff},
    site, theme,
};
use enquadre_core::{
    capture::file_name,
    edit::{self, HEADER},
    render::{Format, Image},
};
use rune::{
    App, AppHandle, AppSpec, CloseResponse, Cx, Display, El, Transition, Tx, Waker, WindowOptions, row,
};
use session::{ROOT, Target, Ui};
use std::{
    io::stdin,
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicIsize, Ordering::Relaxed},
    },
    thread,
};

const MIN_SIZE: (f32, f32) = (880., 520.);

/// The window that was in front before the capture, which gets back there afterwards. Windows only.
static PREVIOUS: AtomicIsize = AtomicIsize::new(0);

/// What the editor opens on.
pub enum Source {
    Image(Handoff),
    /// `--open`: a file chosen in a dialog, which comes first.
    Dialog,
    /// `--preview`: Copy and Save write to `output` instead, for development.
    Preview { input: Handoff, output: PathBuf },
    /// `--capture-editor`: read `EditorInput`s from stdin; the last one before `Show` counts, and the
    /// window appears at `Show`. When stdin ends first, leave without showing anything.
    Capture,
}

/// Runs until the window has closed.
pub fn run(source: Source) {
    match source {
        Source::Image(Handoff { image, name, anchor, previous }) => {
            PREVIOUS.store(previous, Relaxed);
            start_hidden(move |handle| {
                replace(&handle, image, name, anchor);
                reveal(&handle);
            });
        }
        Source::Preview { input: Handoff { image, name, .. }, output } => preview(image, name, output),
        Source::Dialog => start_hidden(choose),
        Source::Capture => start_hidden(prepare),
    }
    keep::after_close();
}

/// Runs an editor in a window that stays hidden until `begin` has given it an image and its place.
fn start_hidden(begin: impl FnOnce(AppHandle<Ui>) + 'static) {
    // Stands in until then: nothing of it is ever seen.
    let blank = Image { width: 1, height: 1, pixels: vec![0, 0, 0, 255] };
    let Some(ui) = Ui::new(blank, String::new(), Target::System, MIN_SIZE, 1., waker()) else { return };
    let app = app(MIN_SIZE).window_options(WindowOptions::default().visible(false)).args([]);
    let handle = app.handle();
    app.init(move || {
        begin(handle);
        ui
    })
    .run();
}

fn preview(image: Image, name: String, output: PathBuf) {
    let size = log::answer(edit::preferred_size(image.width, image.height, 1.)).map_or(MIN_SIZE, |size| (size.w, size.h));
    let Some(ui) = Ui::new(image, name, Target::File(output), size, 1., waker()) else { return eprintln!("The image is empty.") };
    // What follows the two files is for the toolkit: --snap and the like.
    app(size).centered().args(std::env::args().skip(4)).with_state(ui).run();
}

/// How other threads wake this process's window.
fn waker() -> Arc<OnceLock<Waker>> {
    static WAKER: OnceLock<Arc<OnceLock<Waker>>> = OnceLock::new();
    WAKER.get_or_init(Arc::default).clone()
}

fn app(size: (f32, f32)) -> App<Ui> {
    let spec = AppSpec {
        min_size: Some(MIN_SIZE),
        setup: Some(|ui: &mut Ui, waker| ui.wake_with(waker)),
        poll: Some(|ui: &mut Ui, _, tx| ui.poll(tx)),
        ..theme::spec(site::NAME, size, view)
    };
    // macOS keeps its window buttons, centered in the header; elsewhere the header has its own.
    let mac = cfg!(target_os = "macos");
    let titlebar = rune::Titlebar::new(HEADER).traffic_lights(20., 19.).controls(mac).own_frame(true);
    theme::app(spec)
        .titlebar(titlebar)
        .on_key_capture(|ui, event, tx| ui.key(event, tx))
        .on_ime(|ui, event, tx| ui.ime(event, tx))
        .on_focus(|ui, on, tx| ui.focus(on, tx))
        .on_close_request(|ui, tx| {
            ui.send(edit::Command::Close, tx);
            CloseResponse::Close
        })
        .on_close(|_, _| {
            restore_foreground();
            keep::at_close();
        })
}

fn restore_foreground() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};
        let previous = PREVIOUS.load(Relaxed) as windows_sys::Win32::Foundation::HWND;
        // SAFETY: both take any value, and refuse one that is no window.
        unsafe {
            if IsWindow(previous) != 0 {
                SetForegroundWindow(previous);
            }
        }
    }
}

// ---- Windows that show up later

/// Asks for a file, then shows the editor on it. Leaves without one.
fn choose(handle: AppHandle<Ui>) {
    dialog::ask(Ask::Open, move |answer| {
        let shown = match answer {
            Ok(None) => false,
            Ok(Some(path)) => match files::open(&path) {
                Ok(image) => {
                    replace(&handle, image, file_name(&path), platform::cursor().unwrap_or_default());
                    reveal(&handle);
                    true
                }
                Err(error) => {
                    output::notify(&format!("Could not open {}. {error}", path.display()));
                    false
                }
            },
            Err(error) => {
                output::notify(&format!("Could not open the file dialog. {error}"));
                false
            }
        };
        if !shown {
            handle.quit();
        }
    });
}

/// Follows a capture: it prepares the editor while the selection still changes, and shows it at the end.
fn prepare(handle: AppHandle<Ui>) {
    thread::spawn(move || {
        let mut ready = false;
        while let Some(input) = EditorInput::read(&mut stdin()) {
            match input {
                EditorInput::Prepare(Handoff { image, name, anchor, previous }) => {
                    PREVIOUS.store(previous, Relaxed);
                    replace(&handle, image, name, anchor);
                    ready = true;
                    log::trace("editor-capture-prepared");
                }
                EditorInput::Show(_) if ready => {
                    reveal(&handle);
                    return log::trace("editor-window-open");
                }
                EditorInput::Show(_) => break,
            }
        }
        handle.quit();
    });
}

/// Gives the hidden window another image and the place for it.
fn replace(handle: &AppHandle<Ui>, image: Image, name: String, anchor: (i32, i32)) {
    let window = handle.clone();
    // Only the window's thread knows the monitors.
    handle.update(move |ui, tx| {
        let place = Place::near(&rune::displays(), anchor, (image.width, image.height));
        if let Some(new) = Ui::new(image, name, Target::System, place.size, tx.scale(), waker()) {
            *ui = new;
            tx.resize_window_instant(place.size);
            window.set_position(place.position);
        }
    });
}

fn reveal(handle: &AppHandle<Ui>) {
    handle.show();
    handle.focus();
}

// ---- Placement

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    /// In points.
    size: (f32, f32),
    /// In desktop pixels.
    position: (i32, i32),
}

impl Place {
    /// On the monitor that `anchor` (desktop pixels) is on, large enough for the image if the monitor is.
    fn near(displays: &[Display], (x, y): (i32, i32), image: (u32, u32)) -> Self {
        let holds = |display: &&Display| {
            let ((left, top), (w, h)) = (display.position, display.size);
            (left..left + w as i32).contains(&x) && (top..top + h as i32).contains(&y)
        };
        let display = displays.iter().find(holds).or_else(|| displays.iter().find(|display| display.primary)).or(displays.first());
        let scale = display.map_or(1., |display| display.scale);
        let size = log::answer(edit::preferred_size(image.0, image.1, scale as f32)).map_or(MIN_SIZE, |size| (size.w, size.h));
        let Some(display) = display else { return Self { size, position: (80, 80) } };
        let place = |start: i32, side: u32, size: f32| {
            let size = f64::from(size).min(f64::from(side) / scale * 0.9);
            (size as f32, start + ((f64::from(side) - size * scale) / 2.).round() as i32)
        };
        let (w, left) = place(display.position.0, display.size.0, size.0);
        let (h, top) = place(display.position.1, display.size.1, size.1);
        Self { size: (w, h), position: (left, top) }
    }
}

// ---- View

fn view(ui: &Ui, cx: &mut Cx<Ui>) -> El {
    theme::apply(cx);
    cx.default_transition(Transition::none());
    // Keys go to the core first, so controls get the focus only where it says so.
    cx.keyboard_focus_only();
    let shown = &ui.view;
    let window = cx.window_size();
    let centered = |key, top: f32, panel: El| row().key(key).absolute(0., top).w_full().justify_center().child(panel);
    let mut root = theme::window()
        .key(ROOT)
        .on_layout_tx(|ui: &mut Ui, rect, tx| ui.resized(rect, tx))
        .on_drop_files(|ui: &mut Ui, paths: &[PathBuf], tx: &mut Tx| ui.drop_files(paths, tx))
        .child(stage::dots(window, ui.scale))
        .child(stage::picture(ui))
        .child(stage::overlays(ui))
        .child(stage::loupe(ui))
        .child(stage::stage(ui))
        .child(chrome::header(ui, cx))
        .child(centered("top-1", HEADER + 4., chrome::dock(ui)))
        .child(centered("top-2", HEADER + 52., chrome::tray(ui)));
    if let Some(picker) = &shown.picker {
        root = root.child(centered("top-3", HEADER + 96., panels::picker(picker)));
    }
    if shown.format_menu {
        root = root.child(chrome::format_menu(ui).pin(None, Some(HEADER - 6.), Some(150.), None));
    }
    root = root.child(chrome::zoom_pill(ui).pin(None, None, Some(12.), Some(12.)));
    if shown.star {
        root = root.child(panels::star_card().pin(Some(12.), None, None, Some(12.)));
    }
    root.children(shown.ocr.as_ref().map(panels::ocr_question))
        .children(shown.shortcuts.then(|| panels::shortcuts(ui)))
        .children(shown.discard.map(panels::discard_question))
}

// ---- The save dialog

/// `--save`: the save dialog alone, for a capture that is saved without the editor.
pub fn save_dialog(Handoff { image, .. }: Handoff) {
    // macOS only has dialogs in a running app.
    let app = theme::app(theme::spec(site::NAME, (1., 1.), |_: &(), _| rune::el())).windowless().args([]);
    let handle = app.handle();
    app.init(move || {
        dialog::ask(session::new_file(Format::Png), move |answer| {
            let path = answer.unwrap_or_else(|error| {
                output::notify(&format!("Could not open the save dialog. {error}"));
                None
            });
            if let Some(path) = path.filter(|path| session::save_as(&image, path, Format::Png)) {
                output::saved(&path);
            }
            handle.quit();
        });
    })
    .run();
    output::hold_clipboard();
}
