//! The capture screen without its windows: what the user does goes to the core's `Session`, and what
//! it draws goes to the pictures the windows show.

use crate::{log, platform::Shot, store};
use enquadre_core::{
    capture::{self, Action, KeyPress, Options, Output, Pointer, Reply, Response, Session},
    config::{QuickActions, Settings},
    render::Image,
};
use rune::Pixels;

pub use enquadre_core::capture::Rect;

/// A frame is cut into squares this wide, and only those that changed are painted again.
const TILE: i32 = 256;

/// How the selection ended.
#[derive(Debug, PartialEq)]
pub enum Ending {
    Cancel,
    /// Copy this `#RRGGBB`.
    Color(String),
    Selection { after: After, area: Selected, image: Image },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Do(Action),
    Quick,
}

/// An area of one of the screenshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selected {
    pub face: usize,
    pub rect: Rect,
}

/// One screenshot, as its window shows it.
pub struct Face {
    pub name: String,
    /// Where it is on the desktop, with `scale` image pixels to each unit there.
    pub area: Rect,
    pub scale: f32,
    pub width: i32,
    pub height: i32,
    pub tiles: Vec<Tile>,
    frame: Vec<u8>,
    is_stale: bool,
}

pub struct Tile {
    pub area: Rect,
    pub pixels: Pixels,
    /// The buffer the last picture came in, to fill again.
    spare: Vec<u8>,
}

pub struct Screen {
    session: Session,
    pub faces: Vec<Face>,
    /// The pointer is on the action bar.
    pub is_on_bar: bool,
    /// A button is held.
    pub is_held: bool,
    /// Where the pointer was last, for buttons that come without a place.
    at: Option<(usize, i32, i32)>,
    prepared: Option<Selected>,
    /// The switches as they are saved.
    toggles: capture::Toggles,
    frames: log::Frames,
}

fn options(settings: &Settings, quick: QuickActions) -> Options {
    Options {
        toggles: capture::Toggles { snap: settings.snap, loupe: settings.magnifier, guides: settings.guides },
        buttons: if settings.icon_only { capture::Buttons::IconOnly } else { capture::Buttons::Labeled },
        instant: quick != QuickActions::default(),
        last_pixel_is_edge: cfg!(target_os = "linux") && !crate::platform::is_wayland(),
        click_output: cfg!(target_os = "linux") && crate::platform::is_wayland(),
        light_dim: cfg!(windows),
        mac_keys: cfg!(target_os = "macos"),
    }
}

impl Screen {
    /// Draws the first frames, with the highlight under a pointer at `pointer` on the desktop. `about`
    /// answers what a click selects on a screenshot, and the last area there. `None` if there is
    /// nothing to show.
    pub fn new(
        shots: Vec<Shot>,
        settings: &Settings,
        quick: QuickActions,
        pointer: Option<(i32, i32)>,
        about: impl Fn(&Shot) -> (Vec<Rect>, Option<Rect>),
    ) -> Option<Screen> {
        let options = options(settings, quick);
        let mut session = log::answer(Session::new(options))?;
        let mut faces = Vec::new();
        for shot in shots {
            let (targets, last) = about(&shot);
            let Shot { name, image, area, scale, monitors } = shot;
            let (width, height) = (image.width as i32, image.height as i32);
            if !log::answer(session.add(&Output { width, height, monitors, targets, last }, &image.pixels))? {
                eprintln!("Could not use the screenshot of {name}.");
                continue;
            }
            let columns = (0..width).step_by(TILE as usize);
            let tiles = (0..height).step_by(TILE as usize).flat_map(|top| {
                columns.clone().map(move |left| Tile {
                    area: Rect::new(left, top, (left + TILE).min(width), (top + TILE).min(height)),
                    pixels: Pixels::new(),
                    spare: Vec::new(),
                })
            });
            // The core draws over all of it, so the screenshot's own memory can hold the frame.
            faces.push(Face { name, area, scale, width, height, tiles: tiles.collect(), frame: image.pixels, is_stale: true });
        }
        if faces.is_empty() {
            return None;
        }
        let mut screen = Screen {
            session,
            faces,
            is_on_bar: false,
            is_held: false,
            at: None,
            prepared: None,
            toggles: options.toggles,
            frames: log::Frames::new("capture.frame"),
        };
        if let Some((face, x, y)) = pointer.and_then(|at| screen.locate(at)) {
            screen.pointer(face, Pointer::Move, Some((x, y)));
        }
        for face in 0..screen.faces.len() {
            screen.draw(face, true);
        }
        Some(screen)
    }

    /// The screenshot under a point of the desktop, and the pixel there.
    fn locate(&self, (x, y): (i32, i32)) -> Option<(usize, i32, i32)> {
        let face = self.faces.iter().position(|face| {
            let Rect { left, top, right, bottom } = face.area;
            (left..right).contains(&x) && (top..bottom).contains(&y)
        })?;
        let Face { area, scale, .. } = &self.faces[face];
        Some((face, ((x - area.left) as f32 * scale) as i32, ((y - area.top) as f32 * scale) as i32))
    }

    /// The middle of an area, on the desktop.
    pub fn center(&self, Selected { face, rect }: Selected) -> (i32, i32) {
        let Face { area, scale, .. } = &self.faces[face];
        let along = |origin: i32, from: i32, to: i32| origin + ((from + to) as f32 / 2. / scale) as i32;
        (along(area.left, rect.left, rect.right), along(area.top, rect.top, rect.bottom))
    }

    // ---- Input

    /// A pointer event at a pixel of a screenshot, or where the pointer was last.
    pub fn pointer(&mut self, face: usize, event: Pointer, at: Option<(i32, i32)>) -> Option<Ending> {
        let known = self.at.filter(|(last, ..)| *last == face).map(|(_, x, y)| (x, y));
        let (x, y) = at.or(known)?;
        self.at = Some((face, x, y));
        let reply = self.session.pointer(face as u32, event, x, y);
        self.follow(log::answer(reply)?)
    }

    pub fn key(&mut self, press: &KeyPress) -> Option<Ending> {
        let reply = self.session.key(press);
        self.follow(log::answer(reply)?)
    }

    pub fn space_up(&mut self) {
        log::answer(self.session.space_up());
    }

    /// The system took the pointer away while a button was held.
    pub fn lost_pointer(&mut self) {
        if let Some(reply) = log::answer(self.session.lost_pointer()) {
            self.follow(reply);
        }
    }

    /// The hint to click while another app keeps the keyboard.
    pub fn ask_for_click(&mut self, shown: bool) {
        log::answer(self.session.set_prompt(shown));
        self.all_stale();
    }

    fn all_stale(&mut self) {
        self.faces.iter_mut().for_each(|face| face.is_stale = true);
    }

    fn follow(&mut self, reply: Reply) -> Option<Ending> {
        self.is_on_bar = reply.on_bar;
        self.is_held = reply.captured;
        if reply.redraw {
            if reply.all {
                self.all_stale();
            } else if let Some(face) = self.faces.get_mut(reply.output as usize) {
                face.is_stale = true;
            }
        }
        if let Some(toggles) = reply.toggles {
            let old = std::mem::replace(&mut self.toggles, toggles);
            crate::output::in_order(move || {
                // Only what was flipped: another window may have changed the rest.
                let saved = store::update(|settings| {
                    let pairs = [
                        (&mut settings.snap, old.snap, toggles.snap),
                        (&mut settings.magnifier, old.loupe, toggles.loupe),
                        (&mut settings.guides, old.guides, toggles.guides),
                    ];
                    pairs.into_iter().filter(|(_, old, new)| old != new).for_each(|(saved, _, new)| *saved = new);
                });
                if let Err(error) = saved {
                    eprintln!("Could not save the capture settings: {error}");
                }
            });
        }
        let after = match reply.response {
            Response::Ignored | Response::Cursor | Response::Redraw => return None,
            Response::Cancel => return Some(Ending::Cancel),
            Response::PickColor { .. } => return Some(reply.color.map_or(Ending::Cancel, Ending::Color)),
            Response::Done { action } => After::Do(action),
            Response::Quick => After::Quick,
        };
        let area = Selected { face: reply.output as usize, rect: reply.selection? };
        Some(self.crop(area).map_or(Ending::Cancel, |image| Ending::Selection { after, area, image }))
    }

    fn crop(&self, Selected { face, rect }: Selected) -> Option<Image> {
        let pixels = log::answer(self.session.crop(face as u32, rect)).flatten()?;
        Some(Image { width: rect.width() as u32, height: rect.height() as u32, pixels })
    }

    #[cfg(test)]
    pub fn state(&self) -> capture::State {
        self.session.state().unwrap()
    }

    // ---- Output

    /// Draws what input changed since the last time. True if anything did.
    pub fn update(&mut self) -> bool {
        let mut changed = false;
        for face in 0..self.faces.len() {
            changed |= self.faces[face].is_stale && self.draw(face, false);
        }
        changed
    }

    fn draw(&mut self, index: usize, is_fresh: bool) -> bool {
        let Screen { session, faces, frames, .. } = self;
        let face = &mut faces[index];
        face.is_stale = false;
        frames.time(
            || format!("{}x{} fresh={is_fresh}", face.width, face.height),
            || {
                let changed = log::answer(session.render(index as u32, is_fresh, &mut face.frame)).flatten().unwrap_or_default();
                let touches = |a: Rect, b: Rect| a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
                for tile in &mut face.tiles {
                    if changed.iter().any(|rect| touches(*rect, tile.area)) {
                        tile.fill(&face.frame, face.width);
                    }
                }
                !changed.is_empty()
            },
        )
    }

    /// Prepares the action bar's pictures, once the first frame shows.
    pub fn warm(&mut self) {
        log::answer(self.session.warm());
    }

    /// The selected area and its pixels, once for each area the user settles on.
    pub fn take_settled(&mut self) -> Option<(Selected, Image)> {
        let state = log::answer(self.session.state())?;
        let area = Selected { face: state.output as usize, rect: state.live? };
        if !state.selected || state.dragging || self.is_held || self.prepared == Some(area) {
            return None;
        }
        self.prepared = Some(area);
        Some((area, self.crop(area)?))
    }
}

impl Tile {
    fn fill(&mut self, frame: &[u8], stride: i32) {
        let Rect { left, top, right, bottom } = self.area;
        let mut picture = std::mem::take(&mut self.spare);
        picture.clear();
        for y in top..bottom {
            let row = (y * stride) as usize;
            picture.extend_from_slice(&frame[(row + left as usize) * 4..(row + right as usize) * 4]);
        }
        self.spare = self.pixels.replace((right - left) as u32, (bottom - top) as u32, picture);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    fn shot(name: &str, left: i32, scale: f32) -> Shot {
        let (width, height) = (600, 300);
        let pixels = (0..width * height).flat_map(|i| [(i % 251) as u8, (i / 600) as u8, 90, 255]).collect();
        let area = Rect::new(left, 0, left + (width as f32 / scale) as i32, (height as f32 / scale) as i32);
        let full = Rect::new(0, 0, width, height);
        let monitors = vec![capture::Monitor { area: full, work: full, scale }];
        Shot { name: name.into(), image: Image { width: width as u32, height: height as u32, pixels }, area, scale, monitors }
    }

    /// Over two screenshots of 600 by 300; the second has two pixels for each unit of the desktop.
    pub fn screen(quick: QuickActions) -> Screen {
        let settings = Settings { snap: true, magnifier: false, ..Settings::default() };
        let about = |shot: &Shot| {
            let size = Rect::new(0, 0, shot.image.width as i32, shot.image.height as i32);
            (vec![Rect::new(20, 20, 120, 100), size], Some(Rect::new(5, 6, 55, 46)))
        };
        Screen::new(vec![shot("A", 0, 1.), shot("B", 600, 2.)], &settings, quick, Some((650, 20)), about).unwrap()
    }

    fn key(name: &str) -> KeyPress {
        KeyPress { key: name.into(), ..KeyPress::default() }
    }

    /// The pictures of the tiles, put together again, are the core's frame.
    fn assert_shown(face: &Face) {
        for tile in &face.tiles {
            tile.pixels.with_rgba(|width, height, pixels| {
                assert_eq!((width as i32, height as i32), (tile.area.width(), tile.area.height()));
                for (y, row) in pixels.chunks(width as usize * 4).enumerate() {
                    let start = ((tile.area.top as usize + y) * face.width as usize + tile.area.left as usize) * 4;
                    assert_eq!(row, &face.frame[start..start + row.len()]);
                }
            }).unwrap();
        }
    }

    #[test]
    fn the_tiles_show_the_frame_and_only_changed_ones_are_filled() {
        let mut screen = screen(QuickActions::default());
        assert_eq!(screen.faces[0].tiles.len(), 6);
        // The pointer starts on B, where two pixels are one unit of the desktop.
        assert_eq!(screen.at, Some((1, 100, 40)));
        screen.faces.iter().for_each(assert_shown);
        assert!(!screen.update());

        screen.pointer(0, Pointer::Down, Some((10, 10)));
        screen.pointer(0, Pointer::Move, Some((60, 50)));
        assert!(screen.is_held && screen.update());
        let before: Vec<_> = screen.faces[0].tiles.iter().map(|tile| tile.pixels.signature()).collect();
        screen.pointer(0, Pointer::Move, Some((62, 52)));
        assert!(screen.update());
        screen.faces.iter().for_each(assert_shown);
        let same = screen.faces[0].tiles.iter().zip(&before).filter(|(tile, old)| tile.pixels.signature() == **old).count();
        assert!((1..6).contains(&same), "{same} of 6 kept");
    }

    #[test]
    fn a_settled_area_is_handed_out_once() {
        let mut screen = screen(QuickActions::default());
        screen.pointer(1, Pointer::Down, Some((100, 100)));
        screen.pointer(1, Pointer::Move, Some((300, 200)));
        assert!(screen.take_settled().is_none());
        screen.pointer(1, Pointer::Up, Some((300, 200)));
        let (area, image) = screen.take_settled().unwrap();
        assert_eq!(area.face, 1);
        assert_eq!((image.width as i32, image.height as i32), (area.rect.width(), area.rect.height()));
        assert!(screen.take_settled().is_none());
        assert_eq!(screen.center(Selected { face: 1, rect: Rect::new(100, 100, 300, 200) }), (700, 75));

        screen.key(&key("Right"));
        assert!(screen.take_settled().is_some());
        let Some(Ending::Selection { after: After::Do(Action::Copy), area, image }) = screen.key(&key("Enter")) else {
            panic!("Enter copies");
        };
        assert_eq!(image.pixels.len(), (area.rect.width() * area.rect.height() * 4) as usize);
    }

    #[test]
    fn the_other_endings() {
        assert_eq!(screen(QuickActions::default()).key(&key("Escape")), Some(Ending::Cancel));
        assert!(matches!(screen(QuickActions::default()).key(&key("c")), Some(Ending::Color(hex)) if hex.len() == 7));
        let mut quick = screen(QuickActions { copy: true, save: false });
        quick.pointer(0, Pointer::Down, Some((50, 50)));
        // A button without a place counts where the pointer was.
        let Some(Ending::Selection { after: After::Quick, area, .. }) = quick.pointer(0, Pointer::Up, None) else {
            panic!("a click selects the target");
        };
        assert_eq!(area, Selected { face: 0, rect: Rect::new(20, 20, 120, 100) });
        assert_eq!(quick.pointer(1, Pointer::Up, None), None);
    }

    #[derive(Clone, Debug)]
    enum Input {
        Pointer(usize, Pointer, Option<(i32, i32)>),
        Key(&'static str, bool),
        SpaceUp,
        Lost,
        Ask(bool),
        Frame,
    }

    fn input() -> Gen<Input> {
        let event = gens::constant_from([Pointer::Down, Pointer::Move, Pointer::Move, Pointer::Up, Pointer::Up, Pointer::RightDown]);
        let at = gens::tuple((gens::i32_range(-20..=620), gens::i32_range(-20..=320)));
        let pointer = gens::tuple((gens::frequency([(5, gens::constant(0)), (1, gens::constant(1))]), event, gens::option(at)));
        let key = gens::constant_from(["Left", "Down", "Tab", "Space", "Enter", "g", "m", "w", "r", "r"]);
        gens::frequency([
            (8, pointer.map(|(face, event, at)| Input::Pointer(face, event, at))),
            (4, gens::tuple((key, gens::bool())).map(|(key, shift)| Input::Key(key, shift))),
            (1, gens::constant(Input::SpaceUp)),
            (1, gens::constant(Input::Lost)),
            (1, gens::bool().map(Input::Ask)),
            (6, gens::constant(Input::Frame)),
        ])
    }

    /// Whatever happens between two frames, the windows show what the core would draw from nothing, and
    /// every area the user settles on is handed out with its pixels.
    #[tear_pbt::test]
    fn the_windows_show_the_cores_picture() {
        let _alone = alone();
        property(gens::vec(input(), 1..=30), |cx, inputs| {
            let mut screen = screen(QuickActions::default());
            let mut handed: Option<Selected> = None;
            for input in inputs.into_iter().chain([Input::Frame]) {
                let ending = match input {
                    Input::Pointer(face, event, at) => screen.pointer(face, event, at),
                    Input::Key(name, shift) => screen.key(&KeyPress { shift, ..key(name) }),
                    Input::SpaceUp => {
                        screen.space_up();
                        None
                    }
                    Input::Lost => {
                        screen.lost_pointer();
                        None
                    }
                    Input::Ask(shown) => {
                        screen.ask_for_click(shown);
                        None
                    }
                    Input::Frame => {
                        screen.update();
                        prop_assert!(!screen.update(), "a second frame without input");
                        let state = screen.session.state().unwrap();
                        let settled = screen.take_settled();
                        if let Some((area, image)) = settled {
                            cx.collect("settled");
                            prop_assert_eq!((image.width as i32, image.height as i32), (area.rect.width(), area.rect.height()));
                            prop_assert_eq!(Some(&image), screen.crop(area).as_ref());
                            prop_assert!(handed != Some(area));
                            handed = Some(area);
                        }
                        if state.selected && !screen.is_held {
                            prop_assert_eq!(handed, Some(Selected { face: state.output as usize, rect: state.live.unwrap() }));
                        }
                        for index in 0..screen.faces.len() {
                            assert_shown(&screen.faces[index]);
                            let mut fresh = vec![0; screen.faces[index].frame.len()];
                            screen.session.render(index as u32, true, &mut fresh).unwrap();
                            prop_assert!(fresh == screen.faces[index].frame, "window {index} is out of date");
                        }
                        None
                    }
                };
                match ending {
                    None => {}
                    Some(Ending::Selection { area, image, .. }) => {
                        prop_assert_eq!(Some(image), screen.crop(area));
                        return cx.collect("done");
                    }
                    Some(_) => return,
                }
            }
        })
        .cover("settled", 2.)
        .runs(24)
        .check();
        crate::output::wait();
    }

    /// Tests share one settings file, so those that flip a switch take turns.
    pub fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ALONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Found by the property below: a slower thread wrote its older state last.
    #[test]
    fn a_switch_flipped_twice_is_saved_as_it_was() {
        let _alone = alone();
        for _ in 0..50 {
            store::update(|s| s.snap = true).unwrap();
            let mut screen = screen(QuickActions::default());
            screen.key(&key("w"));
            screen.key(&key("w"));
            crate::output::wait();
            assert!(store::load().snap);
        }
    }

    /// The switches flipped on the capture screen are what the next capture starts with, however fast
    /// the keys come, and what another window changed meanwhile stays.
    #[tear_pbt::test]
    fn flipped_switches_are_saved_as_they_ended() {
        let _alone = alone();
        let keys = gens::vec(gens::constant_from(["w", "m", "g"]), 1..=12);
        property(gens::tuple((keys, gens::bool(), gens::bool())), |_, (keys, icon_only, guides)| {
            store::update(|s| (s.snap, s.magnifier, s.guides, s.icon_only) = (true, false, false, !icon_only)).unwrap();
            let mut screen = screen(QuickActions::default());
            store::update(|s| (s.icon_only, s.guides) = (icon_only, guides)).unwrap();
            let mut want = (true, false, guides);
            for name in &keys {
                screen.key(&key(name));
                let toggles = screen.session.state().unwrap().toggles;
                match *name {
                    "w" => want.0 = toggles.snap,
                    "m" => want.1 = toggles.loupe,
                    _ => want.2 = toggles.guides,
                }
            }
            crate::output::wait();
            let saved = store::load();
            prop_assert_eq!((saved.snap, saved.magnifier, saved.guides), want, "after {keys:?}");
            prop_assert_eq!(saved.icon_only, icon_only);
        })
        .runs(60)
        .check();
    }
}
