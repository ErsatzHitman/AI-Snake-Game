//! The state of an editor window: hands every event to the core's editor, keeps the composed image, and
//! does what the core asks for.

use super::{
    keep, lines, ocr,
    painter::{self, Layers, Order, Painted, Painter, Picture, Work},
};
use crate::{
    assets,
    dialog::{self, Ask},
    files, log,
    output::{self, Clip},
    paddle, platform, site, store,
};
use enquadre_core::{
    config::{self, Platform},
    edit::{self, Action, Catalog, Command, Editor, Effect, Held, OcrEngine, PreviewMode, Scene, Slider, View},
    model::{Kind, Pt, Rect, Size, pt},
    render::{self, Image, Job, Preset, Renderer},
};
use rune::{ClipboardContent, Ime, Key, KeyEvent, Tx, Waker, WheelEvent};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, OnceLock, mpsc},
    time::Duration,
};

/// The element that holds all controls.
pub const ROOT: &str = "editor";
/// Keys of the sliders start with this: they take the arrow keys.
pub const SLIDER: &str = "slider-";

/// Where Copy and Save go.
#[derive(Clone)]
pub enum Target {
    /// The clipboard, the save folder and the settings.
    System,
    /// `--preview`: this file, and the rest is printed.
    File(PathBuf),
}

type Letter = Box<dyn FnOnce(&mut Ui, &mut Tx) + Send>;

/// Brings the results of other threads to the window.
#[derive(Clone)]
pub struct Post {
    sender: mpsc::Sender<Letter>,
    waker: Arc<OnceLock<Waker>>,
}

impl Post {
    pub fn send(&self, then: impl FnOnce(&mut Ui, &mut Tx) + Send + 'static) {
        // The window may be gone.
        if self.sender.send(Box::new(then)).is_ok()
            && let Some(wake) = self.waker.get()
        {
            wake();
        }
    }
}

/// The core's fixed lists.
pub struct Words {
    pub catalog: Catalog,
    pub presets: Vec<Preset>,
}

/// The composed image on screen.
pub struct Shown {
    pub picture: Picture,
    /// Its size in the view. The view has another one from an edit until the image for it is there.
    pub size: (u32, u32),
    /// Where it was, for that time.
    pub rect: Rect,
    serial: u64,
}

pub struct Ui {
    editor: Editor,
    pub view: View,
    pub words: Rc<Words>,
    pub name: String,
    pub shown: Shown,
    /// What the frame goes around while only the frame changes.
    pub content: Option<Picture>,
    source: Arc<Image>,
    measure: Option<Renderer>,
    painter: Painter,
    layers: Layers,
    serial: u64,
    asked: (u64, PreviewMode),
    settings: edit::Settings,
    /// When the core wants a `Tick`, on the window's clock.
    due: Option<f64>,
    /// The core gave the keyboard to the image or the hex field during this command.
    took_focus: bool,
    /// Text the input method wants replaced by its next commit.
    replace: Option<edit::Span>,
    /// Since when the input method is off to make it drop its composition.
    ime_off: Option<f64>,
    target: Target,
    /// Device pixels per point.
    pub scale: f32,
    pub post: Post,
    mail: mpsc::Receiver<Letter>,
}

/// Answers the core's questions about text and pixels.
struct Eyes<'a> {
    renderer: Option<&'a mut Renderer>,
    shown: &'a Shown,
}

impl edit::Host for Eyes<'_> {
    fn text_size(&mut self, text: &str, font_size: f32) -> Size {
        let Some(renderer) = &mut self.renderer else { return Size::default() };
        learn(renderer, text, font_size);
        log::answer(renderer.text_size(text, font_size)).flatten().unwrap_or_default()
    }

    fn text_index_at(&mut self, text: &str, at: Pt, font_size: f32) -> usize {
        let Some(renderer) = &mut self.renderer else { return 0 };
        learn(renderer, text, font_size);
        log::answer(renderer.text_index_at(text, at, font_size)).flatten().unwrap_or_default()
    }

    fn pixel(&mut self, x: u32, y: u32) -> Option<u32> {
        let image = &self.shown.picture.image;
        if (image.width, image.height) != self.shown.size {
            return None; // a preview
        }
        log::answer(edit::pixel(&image.pixels, image.width, image.height, x.into(), y.into())).flatten()
    }
}

fn learn(renderer: &mut Renderer, text: &str, font_size: f32) {
    let missing = log::answer(renderer.missing_lines(text, font_size)).flatten().unwrap_or_default();
    lines::provide(renderer, missing);
}

fn settings(saved: &config::Settings) -> edit::Settings {
    edit::Settings {
        ask_save: saved.ask_save,
        confirm_discard: saved.confirm_discard,
        quality: saved.quality,
        ocr_engine: saved.ocr_engine.map(|engine| match engine {
            config::OcrEngine::System => OcrEngine::System,
            config::OcrEngine::Paddle => OcrEngine::Paddle,
        }),
        paddle: paddle::package().map(paddle::is_installed),
        exports: saved.exports,
        // Without a page to star, there is nothing to ask.
        star_answered: saved.star_answered || site::REPOSITORY_URL.is_empty(),
    }
}

fn engine(of: OcrEngine) -> config::OcrEngine {
    match of {
        OcrEngine::System => config::OcrEngine::System,
        OcrEngine::Paddle => config::OcrEngine::Paddle,
    }
}

/// The renderer's name for a format of the editor.
fn format(of: edit::Format) -> render::Format {
    match of {
        edit::Format::Png => render::Format::Png,
        edit::Format::Jpeg => render::Format::Jpeg,
        edit::Format::Webp => render::Format::Webp,
    }
}

impl Ui {
    /// `None` for an image without pixels. `size` and `scale` are the window's.
    pub fn new(image: Image, name: String, target: Target, size: (f32, f32), scale: f32, waker: Arc<OnceLock<Waker>>) -> Option<Self> {
        let _span = log::span("editor.view_new");
        let saved = store::load();
        let settings = settings(&saved);
        let prefs = match target {
            Target::System => saved.editor,
            Target::File(_) => std::env::var("ENQUADRE_PREFS").ok(),
        };
        let prefs = prefs.unwrap_or_default();
        let editor = log::answer(Editor::new(image.width, image.height, &prefs, &settings, Duration::ZERO)).flatten()?;
        let view = log::answer(editor.view())?;
        let words = Words { catalog: log::answer(Catalog::new())?, presets: log::answer(render::presets()).unwrap_or_default() };
        let source = Arc::new(image);
        let (sender, mail) = mpsc::channel();
        let post = Post { sender, waker };
        let painted = post.clone();
        let mut ui = Self {
            editor,
            words: Rc::new(words),
            name,
            shown: Shown {
                picture: Picture::new(source.clone()),
                size: (source.width, source.height),
                rect: view.image,
                serial: 0,
            },
            content: None,
            painter: Painter::new(source.clone(), move |done| painted.send(move |ui, _| ui.painted(done))),
            source,
            measure: log::answer(assets::renderer()),
            layers: Layers::new(),
            serial: 0,
            asked: (view.revision, view.preview),
            view,
            settings,
            due: None,
            took_focus: false,
            replace: None,
            ime_off: None,
            target,
            scale,
            post,
            mail,
        };
        ui.update(Duration::ZERO, &Command::Viewport { width: size.0, height: size.1, scale });
        // It opens on the untouched image, so what is shown is right already.
        ui.asked = (ui.view.revision, ui.view.preview);
        Some(ui)
    }

    // ---- Commands

    /// Runs a command on the core and shows its answer. The effects are still to do.
    fn update(&mut self, now: Duration, command: &Command) -> Vec<Effect> {
        let mut eyes = Eyes { renderer: self.measure.as_mut(), shown: &self.shown };
        let answer = log::answer(self.editor.update(now, command, &mut eyes)).flatten();
        self.take(answer)
    }

    fn take(&mut self, answer: Option<View>) -> Vec<Effect> {
        let Some(mut view) = answer else { return Vec::new() };
        let effects = std::mem::take(&mut view.effects);
        self.view = view;
        if self.shown.size == (self.view.width, self.view.height) {
            self.shown.rect = self.view.image;
        }
        self.compose();
        effects
    }

    /// Hands `command` to the core and does what it asks. The answer is whether it took the key.
    pub fn send(&mut self, command: Command, tx: &mut Tx) -> bool {
        let effects = self.update(now(tx), &command);
        self.settle(effects, tx)
    }

    pub fn tell(&mut self, command: Command, tx: &mut Tx) {
        self.send(command, tx);
    }

    fn settle(&mut self, effects: Vec<Effect>, tx: &mut Tx) -> bool {
        let handled = self.view.handled;
        self.due = self.view.wake.map(|ms| {
            let wait = Duration::from_millis(ms);
            tx.wake_after(wait);
            tx.clock() + wait.as_secs_f64()
        });
        for effect in effects {
            self.run(effect, tx);
        }
        handled
    }

    /// Runs the action of the control `key`, which gets the keyboard unless the image takes it.
    pub fn act(&mut self, action: Action, key: &str, tx: &mut Tx) {
        self.leave_hex(tx);
        self.took_focus = false;
        self.send(Command::Act { action }, tx);
        if !self.took_focus {
            tx.focus(key, true);
        }
    }

    /// Another control takes the keyboard from the hex field.
    pub fn leave_hex(&mut self, tx: &mut Tx) {
        if self.view.picker.as_ref().is_some_and(|picker| picker.focused) {
            self.send(Command::BlurHex, tx);
        }
    }

    // ---- Events

    /// Every key, before the control that has the focus sees it.
    pub fn key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(stroke) = stroke(event, tx) else { return false };
        let asking = self.view.discard.is_some() || self.view.ocr.is_some();
        if let (false, Some(control)) = (asking, tx.focused()) {
            let own = match stroke.key.as_str() {
                "enter" | "space" => true,
                "left" | "right" | "up" | "down" => control.starts_with(SLIDER),
                _ => false,
            };
            if own {
                return false; // the control's own
            }
        }
        let Stroke { key, ctrl, shift, alt, text } = stroke;
        if self.send(Command::Key { key, ctrl, shift, alt, text: text.clone() }, tx) {
            return true;
        }
        let Some(text) = text.filter(|_| self.takes_text()) else { return false };
        self.send(Command::InsertText { text, range: None }, tx);
        true
    }

    fn takes_text(&self) -> bool {
        self.view.text.as_ref().is_some_and(|text| text.input)
    }

    pub fn ime(&mut self, event: &Ime, tx: &mut Tx) -> bool {
        if !self.takes_text() {
            return false;
        }
        let marked = self.view.text.as_ref().is_some_and(|text| text.marked.is_some());
        match event {
            Ime::Preedit(text, ..) if text.is_empty() && !marked => {}
            Ime::Preedit(text, caret, _) => {
                let place = |at: usize| log::answer(edit::offset_to_utf16(text, at)).unwrap_or_default() as u64;
                let selected = caret.map(|(start, end)| edit::Span { start: place(start), end: place(end) });
                let range = self.replace.take();
                self.send(Command::MarkText { text: text.clone(), range, selected }, tx);
            }
            Ime::Commit(text) => {
                let range = self.replace.take();
                self.send(Command::InsertText { text: text.clone(), range }, tx);
            }
            Ime::Select(range) => {
                let text = self.view.text.as_ref().map_or("", |text| &text.text);
                let place = |at: usize| log::answer(edit::offset_to_utf16(text, at)).unwrap_or_default() as u64;
                self.replace = Some(edit::Span { start: place(range.start), end: place(range.end) });
            }
            Ime::Disabled if marked => drop(self.send(Command::UnmarkText, tx)),
            Ime::Enabled | Ime::Disabled => {}
        }
        true
    }

    pub fn wheel(&mut self, event: &WheelEvent, tx: &mut Tx) {
        // A notch is three lines of 20 px.
        const NOTCH: f32 = 60.;
        let dx = event.ticks_x.map_or(event.dx, |ticks| ticks * NOTCH);
        let dy = event.ticks.map_or(event.dy, |ticks| ticks * NOTCH);
        if dx != 0. || dy != 0. {
            self.send(Command::Wheel { dx, dy, ctrl: event.mods.ctrl }, tx);
        }
    }

    pub fn hover(&mut self, at: Pt, tx: &mut Tx) {
        let before = self.view.clone();
        self.send(Command::Move { at, held: Held::None, shift: tx.mods().shift }, tx);
        if self.view == before {
            tx.live_only(); // nothing to draw
        }
    }

    pub fn slider_at(&mut self, slider: Slider, [x, y, w, h]: [f32; 4], tx: &mut Tx) {
        let before = self.view.clone();
        self.send(Command::SliderBounds { slider, bounds: Rect { x, y, w, h } }, tx);
        if self.view == before {
            tx.live_only();
        }
    }

    pub fn resized(&mut self, [_, _, width, height]: [f32; 4], tx: &mut Tx) {
        self.scale = tx.scale();
        self.send(Command::Viewport { width, height, scale: self.scale }, tx);
    }

    /// Adds the first of the dropped files that is an image, where it was dropped.
    pub fn drop_files(&mut self, paths: &[PathBuf], tx: &mut Tx) {
        if self.view.discard.is_some() {
            return;
        }
        let at = tx.drop_point().map(|point| pt(point.window_x, point.window_y));
        let (paths, post) = (paths.to_vec(), self.post.clone());
        output::start(move || {
            if let Some(image) = paths.iter().find_map(|path| files::open(path).ok()) {
                post.send(move |ui, tx| ui.add_layer(&image, at, tx));
            }
        });
    }

    fn add_layer(&mut self, image: &Image, at: Option<Pt>, tx: &mut Tx) {
        let mut eyes = Eyes { renderer: self.measure.as_mut(), shown: &self.shown };
        let answer = self.editor.add_layer(now(tx), image.width, image.height, &image.pixels, at, &mut eyes);
        let effects = self.take(log::answer(answer).flatten());
        self.settle(effects, tx);
    }

    /// Other windows change the settings, so read them again when this one is used again.
    pub fn focus(&mut self, on: bool, tx: &mut Tx) {
        if !on {
            return;
        }
        let settings = settings(&store::load());
        if settings != self.settings {
            self.settings = settings.clone();
            self.send(Command::Settings { settings }, tx);
        }
    }

    pub fn wake_with(&self, waker: Waker) {
        let _ = self.post.waker.set(waker);
    }

    /// Runs every frame that something asked for. Whether there is something new to draw.
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Ok(letter) = self.mail.try_recv() {
            letter(self, tx);
            changed = true;
        }
        if let Some(since) = self.ime_off {
            // The caret has to be gone for one frame.
            if tx.clock() > since {
                self.ime_off = None;
                changed = true;
            } else {
                tx.wake_after(Duration::ZERO);
            }
        }
        if let Some(due) = self.due {
            if tx.clock() >= due {
                self.due = None;
                self.send(Command::Tick, tx);
                changed = true;
            } else {
                tx.wake_after(Duration::from_secs_f64(due - tx.clock()));
            }
        }
        changed
    }

    #[cfg(test)]
    pub fn scene(&self) -> Scene {
        self.editor.scene().unwrap()
    }

    #[cfg(test)]
    pub fn confirm_discard(&mut self, tx: &mut Tx) {
        self.settings.confirm_discard = true;
        let settings = self.settings.clone();
        self.send(Command::Settings { settings }, tx);
    }

    // ---- The composed image

    /// Orders the image of the current view, unless it is the one last ordered.
    fn compose(&mut self) {
        let asked = (self.view.revision, self.view.preview);
        if asked == self.asked {
            return;
        }
        let was = std::mem::replace(&mut self.asked, asked).1;
        let Some(scene) = log::answer(self.editor.scene()) else { return };
        self.serial += 1;
        let size = (self.view.width, self.view.height);
        self.layers = self.layers_of(&scene);
        if asked.1 != PreviewMode::Frame {
            // The gesture's content stays until the whole image is there.
            if scene.source_only {
                self.painter.cancel();
                self.show(self.serial, size, Picture::new(self.source.clone()));
                return;
            }
        }
        let work = match asked.1 {
            PreviewMode::None => Work::Whole(scene.into()),
            PreviewMode::Composite => Work::Small(scene.into()),
            PreviewMode::Frame => {
                let frame = scene.document.frame;
                let content = (was != PreviewMode::Frame).then(|| {
                    self.content = None;
                    let mut job = Job::from(scene);
                    job.framed = false;
                    job.layout.padding = 0.;
                    job
                });
                Work::Frame { frame, content }
            }
        };
        self.painter.paint(Order { serial: self.serial, size, work, layers: self.layers.clone() });
    }

    fn layers_of(&self, scene: &Scene) -> Layers {
        let ids = scene.document.shapes.iter().filter_map(|shape| match shape.kind {
            Kind::Image { layer, .. } => Some(layer),
            _ => None,
        });
        ids.filter_map(|id| {
            let known = self.layers.get(&id).cloned();
            Some((id, known.or_else(|| log::answer(self.editor.layer(id)).flatten().map(Arc::new))?))
        })
        .collect()
    }

    fn painted(&mut self, done: Painted) {
        if done.serial <= self.shown.serial {
            return; // the untouched image came in between
        }
        if self.asked.1 == PreviewMode::Frame && done.content.is_some() {
            self.content = done.content;
        }
        self.show(done.serial, done.size, done.image);
    }

    fn show(&mut self, serial: u64, size: (u32, u32), picture: Picture) {
        let fits = size == (self.view.width, self.view.height);
        let rect = if fits { self.view.image } else { self.shown.rect };
        self.shown = Shown { picture, size, rect, serial };
        if self.asked.1 != PreviewMode::Frame {
            self.content = None;
        }
    }

    /// Whether the image for the last edit is still being composed.
    #[cfg(test)]
    pub fn is_painting(&self) -> bool {
        self.shown.serial < self.serial
    }

    /// Where the image is now, and whether that is where the view wants it. Not until its pixels for a new
    /// size are there; a frame's are the same at any size.
    pub fn stage(&self) -> (Rect, bool) {
        let fits = self.shown.size == (self.view.width, self.view.height) || self.content.is_some();
        (if fits { self.view.image } else { self.shown.rect }, fits)
    }

    pub fn is_resetting_ime(&self) -> bool {
        self.ime_off.is_some()
    }

    /// The caret and the input method's marks of the text being typed.
    pub fn text_marks(&self) -> Option<edit::TextMarks> {
        let text = self.view.text.as_ref()?;
        let renderer = self.measure.as_ref()?;
        let rects = |span: Option<edit::Span>| {
            let found = span.map(|span| log::answer(renderer.text_range_rects(&text.text, span.into(), text.font_size)).flatten());
            found.flatten().unwrap_or_default()
        };
        let caret = log::answer(renderer.text_offset(&text.text, text.selected.end as usize, text.font_size)).flatten()?;
        log::answer(self.editor.text_marks(&rects(text.marked), &rects(text.clause), caret)).flatten()
    }

    // ---- Effects

    fn run(&mut self, effect: Effect, tx: &mut Tx) {
        match effect {
            Effect::FocusEditor | Effect::FocusHex => {
                self.took_focus = true;
                tx.blur();
            }
            Effect::FocusNext => tx.focus_next_in(ROOT, true),
            Effect::FocusPrevious => tx.focus_previous_in(ROOT, true),
            Effect::ResetIme => {
                self.ime_off = Some(tx.clock());
                tx.wake_after(Duration::ZERO);
            }
            Effect::StorePrefs { line } => match self.target {
                Target::System => self.store(move |settings| settings.editor = Some(line)),
                Target::File(_) => println!("prefs {line}"),
            },
            Effect::CopyImage { request } => {
                let target = self.target.clone();
                self.export(move |image, post| {
                    let ok = image.is_some_and(|image| match &target {
                        Target::System => keep::copy(Clip::Image(image)),
                        Target::File(path) => preview_file("copy", &image, path, render::Format::Png),
                    });
                    post.send(move |ui, tx| ui.tell(Command::ImageCopied { request, ok }, tx));
                });
            }
            Effect::SaveImage { snapshot, format: to, ask } => self.save(snapshot, format(to), ask),
            Effect::PasteImage => {
                if let Target::System = self.target {
                    let post = self.post.clone();
                    output::start(move || match platform::paste_image() {
                        Ok(Some(image)) => post.send(move |ui, tx| ui.add_layer(&image, None, tx)),
                        Ok(None) => {}
                        Err(error) => eprintln!("Could not read the clipboard: {error}"),
                    });
                }
            }
            Effect::PasteText => tx.read_clipboard(|ui: &mut Ui, content: &ClipboardContent, tx| {
                let text = content.text().to_owned();
                ui.send(Command::PastedText { text }, tx);
            }),
            Effect::PasteHex => tx.read_clipboard(|ui: &mut Ui, content: &ClipboardContent, tx| {
                let text = content.text().to_owned();
                ui.send(Command::PastedHex { text }, tx);
            }),
            Effect::ReadText { request, engine, download } => self.export(move |image, post| {
                let result = image.ok_or_else(String::new).and_then(|image| ocr::read(&image, engine, download));
                let (text, error) = (result.as_ref().ok().cloned(), result.err());
                post.send(move |ui, tx| {
                    if engine == OcrEngine::Paddle {
                        ui.focus(true, tx); // it may be installed now
                    }
                    ui.send(Command::TextRead { request, engine, text, error }, tx);
                });
            }),
            Effect::CopyText { text, done, failed } => {
                let (target, post) = (self.target.clone(), self.post.clone());
                output::start(move || {
                    let ok = match target {
                        Target::System => keep::copy(Clip::Text(text)),
                        Target::File(_) => {
                            println!("text {}", text.replace('\n', " | "));
                            true
                        }
                    };
                    let label = if ok { done } else { failed };
                    post.send(move |ui, tx| ui.tell(Command::Confirm { label }, tx));
                });
            }
            Effect::OpenRepository => {
                if let Err(error) = tx.open_url(site::REPOSITORY_URL) {
                    eprintln!("Could not open the page: {error}");
                }
            }
            Effect::SetQuality { quality } => {
                self.settings.quality = quality;
                self.store(move |settings| settings.quality = quality);
            }
            Effect::SetOcrEngine { engine: chosen } => {
                self.settings.ocr_engine = Some(chosen);
                self.store(move |settings| settings.ocr_engine = Some(engine(chosen)));
            }
            Effect::CountExport => {
                self.settings.exports += 1;
                self.store(|settings| {
                    log::answer(settings.count_export());
                });
            }
            Effect::AnswerStar => {
                self.settings.star_answered = true;
                self.store(|settings| settings.star_answered = true);
            }
            Effect::CloseWindow => tx.close_window(),
        }
    }

    /// Changes the saved settings, in the order of the calls.
    fn store(&self, change: impl FnOnce(&mut config::Settings) + Send + 'static) {
        use std::sync::Mutex;
        type Change = Box<dyn FnOnce(&mut config::Settings) + Send>;
        static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());
        static WRITING: Mutex<()> = Mutex::new(());
        CHANGES.lock().unwrap().push(Box::new(change));
        output::start(|| {
            let _writing = WRITING.lock().unwrap();
            let changes = std::mem::take(&mut *CHANGES.lock().unwrap());
            if changes.is_empty() {
                return;
            }
            let result = store::update(|settings| changes.into_iter().for_each(|change| change(settings)));
            if let Err(error) = result {
                eprintln!("Could not save the settings: {error}");
            }
        });
    }

    /// Composes what Copy and Save give, as it is now, and hands it to `then` on a thread of its own.
    fn export(&mut self, then: impl FnOnce(Option<Image>, Post) + Send + 'static) {
        let post = self.post.clone();
        let scene = log::answer(self.editor.output());
        let layers = scene.as_ref().map(|scene| self.layers_of(scene)).unwrap_or_default();
        let source = self.source.clone();
        output::start(move || {
            let image = scene.and_then(|scene| {
                if scene.source_only {
                    return Some(Image::clone(&source));
                }
                painter::compose(&mut log::answer(assets::renderer())?, &source, &scene.into(), &layers, false)
            });
            then(image, post);
        });
    }

    fn save(&mut self, snapshot: u64, format: render::Format, ask: bool) {
        let target = self.target.clone();
        if !ask || matches!(target, Target::File(_)) {
            return self.export(move |image, post| {
                let done = |ok| post.send(move |ui, tx| ui.tell(Command::ImageSaved { snapshot, ask, ok }, tx));
                match (image, &target) {
                    (Some(image), Target::File(path)) => done(preview_file("save", &image, path, format)),
                    (Some(image), Target::System) => match output::save_to_folder(&image, format) {
                        Ok(path) => {
                            done(true);
                            output::saved(&path);
                        }
                        Err(error) => {
                            output::notify(&error);
                            done(false);
                        }
                    },
                    (None, _) => done(false),
                }
            });
        }
        // Composed while the dialog is open, with the edits as they are now.
        let (sender, answer) = mpsc::channel::<Option<PathBuf>>();
        self.export(move |image, post| {
            let Ok(Some(path)) = answer.recv() else {
                return post.send(move |ui, tx| ui.tell(Command::ImageSaved { snapshot, ask, ok: false }, tx));
            };
            let ok = image.is_some_and(|image| save_as(&image, &path, format));
            post.send(move |ui, tx| ui.tell(Command::ImageSaved { snapshot, ask, ok }, tx));
            if ok {
                output::saved(&path);
            }
        });
        dialog::ask(new_file(format), move |answer| {
            let path = answer.unwrap_or_else(|error| {
                output::notify(&format!("Could not open the save dialog. {error}"));
                None
            });
            let _ = sender.send(path);
        });
    }
}

/// A file in the save folder, named after the time.
pub fn new_file(format: render::Format) -> Ask {
    let folder = log::answer(store::load().save_folder(Platform::HOST, &store::home()));
    let stem = log::answer(config::capture_stem(platform::local_time())).unwrap_or_else(|| "Enquadre capture".into());
    Ask::Save { folder, name: format!("{stem}.{}", format.extension()) }
}

/// Saves at a place chosen in a dialog. False after telling why it failed.
pub fn save_as(image: &Image, path: &Path, format: render::Format) -> bool {
    let result = output::save_as(image, path, format);
    if let Err(error) = &result {
        output::notify(&format!("Could not save {}: {error}", path.display()));
    }
    result.is_ok()
}

fn preview_file(what: &str, image: &Image, path: &Path, format: render::Format) -> bool {
    let path = path.with_extension(format.extension());
    let result = files::save(image, &path, format, store::load().quality);
    match &result {
        Ok(()) => println!("{what} {} {}x{}", path.display(), image.width, image.height),
        Err(error) => eprintln!("Could not save {}: {error}", path.display()),
    }
    result.is_ok()
}

fn now(tx: &Tx) -> Duration {
    Duration::from_secs_f64(tx.clock().max(0.))
}

// ---- Keys

struct Stroke {
    key: String,
    ctrl: bool,
    shift: bool,
    alt: bool,
    text: Option<String>,
}

/// A key as the core names it: by its lowercase letter, sign or name, and what it types.
fn stroke(event: &KeyEvent, tx: &Tx) -> Option<Stroke> {
    let physical = tx.physical_key().map(|code| format!("{code:?}"));
    stroke_of(event, tx.key_base(), physical.as_deref())
}

fn stroke_of(event: &KeyEvent, base: Option<char>, physical: Option<&str>) -> Option<Stroke> {
    let mods = event.mods;
    let (mut ctrl, mut alt, shift) = (mods.ctrl || mods.cmd, mods.alt, mods.shift);
    // Letters of other alphabets stand where Latin ones do.
    let latin = |name: String| match physical.and_then(|code| code.strip_prefix("Key")) {
        Some(letter) if !name.is_ascii() => letter.to_lowercase(),
        _ => name,
    };
    let mut text = None;
    let key = match &event.key {
        Key::Modifier { .. } => return None,
        Key::Text(typed) => {
            if ctrl && alt {
                (ctrl, alt) = (false, false); // AltGr
            }
            // Option types on macOS; Alt doesn't elsewhere.
            if !ctrl && (!alt || cfg!(target_os = "macos")) {
                text = Some(typed.clone());
            }
            if typed == " " { "space".into() } else { latin(typed.to_lowercase()) }
        }
        Key::Command(' ') => "space".into(),
        Key::Command(c) => {
            ctrl = true;
            latin(base.unwrap_or(*c).to_lowercase().collect())
        }
        Key::Enter => "enter".into(),
        Key::Backspace => "backspace".into(),
        Key::Delete => "delete".into(),
        Key::Left => "left".into(),
        Key::Right => "right".into(),
        Key::Up => "up".into(),
        Key::Down => "down".into(),
        Key::Home => "home".into(),
        Key::End => "end".into(),
        Key::Escape => "escape".into(),
        Key::Tab => "tab".into(),
        other => format!("{other:?}").to_lowercase(),
    };
    Some(Stroke { key, ctrl, shift, alt, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn named(key: Key, mods: Mods, base: Option<char>, physical: Option<&str>) -> (String, bool, bool, Option<String>) {
        let Stroke { key, ctrl, alt, text, .. } = stroke_of(&KeyEvent { key, mods }, base, physical).unwrap();
        (key, ctrl, alt, text)
    }

    #[test]
    fn keys_get_the_names_the_core_knows() {
        let ctrl = Mods { ctrl: true, cmd: true, ..Mods::NONE };
        let text = |typed: &str| Key::Text(typed.into());
        assert_eq!(named(text("A"), Mods::SHIFT, Some('a'), Some("KeyA")), ("a".into(), false, false, Some("A".into())));
        assert_eq!(named(text(" "), Mods::NONE, None, None).0, "space");
        assert_eq!(named(text("?"), Mods::SHIFT, Some('/'), None).0, "?");
        assert_eq!(named(Key::Command('Z'), ctrl, Some('z'), None), ("z".into(), true, false, None));
        // A Cyrillic letter is the shortcut that sits there, and types itself.
        assert_eq!(named(text("ф"), Mods::NONE, Some('ф'), Some("KeyA")), ("a".into(), false, false, Some("ф".into())));
        assert_eq!(named(Key::Command('я'), ctrl, Some('я'), Some("KeyZ")).0, "z");
        // AltGr types.
        let alt_gr = Mods { alt: true, ..ctrl };
        assert_eq!(named(text("@"), alt_gr, Some('q'), Some("KeyQ")), ("@".into(), false, false, Some("@".into())));
        assert_eq!(named(Key::Escape, Mods::NONE, None, None).0, "escape");
        let shift = Key::Modifier { modifier: rune::Modifier::ShiftLeft, pressed: true };
        assert!(stroke_of(&KeyEvent { key: shift, mods: Mods::NONE }, None, None).is_none());
    }
}
