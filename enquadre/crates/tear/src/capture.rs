//! The capture screen against a model of it: random pointer and key input on real sessions, followed
//! the way the app follows them. The model knows the rules, the core has the pixels.

use enquadre_core::capture::*;
use serde::{Deserialize, Serialize};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World, g};

// ---- What a case is made of

/// A screenshot and its place, with pixels made from `salt`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Shot {
    pub output: Output,
    pub salt: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setup {
    pub options: Options,
    pub shots: Vec<Shot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Down,
    Move,
    Up,
    RightDown,
    RightUp,
}

/// Where the pointer goes, told so that it finds the interesting places of any screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Spot {
    At { x: i32, y: i32 },
    /// From where the pointer is.
    By { x: i32, y: i32 },
    /// The screen's first, middle or last pixel, or its exclusive edge, on each axis.
    Edge { x: u8, y: u8 },
    /// Inside the `n`th target.
    Target { n: u8 },
    /// On the `n`th button of the bar.
    Button { n: u8 },
    /// On the bar's rim.
    Rim,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// `away` counts outputs on from the active one.
    Pointer { kind: Kind, spot: Spot, away: u8 },
    Key { press: KeyPress },
    Keysym { sym: u32, held: KeyPress },
    SpaceUp,
    Lost,
    Prompt { shown: bool },
    Warm,
}

pub fn pixels(shot: &Shot) -> Vec<u8> {
    let Output { width, height, .. } = shot.output;
    let salt = i32::from(shot.salt);
    let mut out = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            out.extend([(x * 7 + salt) as u8, (y * 11 + salt) as u8, (x ^ (y * 3)) as u8, (x + y) as u8]);
        }
    }
    out
}

// ---- The model

#[derive(Clone, Debug)]
enum Phase {
    Idle,
    Drag(Drag),
    Chosen { area: Rect, hot: Option<Action>, focus: Option<Action>, pressed: Option<Action> },
}

#[derive(Clone, Debug)]
struct Drag {
    anchor: Point,
    corner: Point,
    press: Point,
    /// Space is held: both corners move.
    carried: bool,
    /// How far the corner stays from the pointer after Space, on the axes where it does.
    lag: (Option<i32>, Option<i32>),
}

#[derive(Clone, Debug)]
pub struct Model {
    options: Options,
    outputs: Vec<Output>,
    active: usize,
    cursor: Point,
    toggles: Toggles,
    hover: Option<Rect>,
    phase: Phase,
    right: bool,
    /// The output the pointer was last on, and where.
    pointer: Option<(usize, Point)>,
}

const ORDER: [Action; 3] = [Action::Copy, Action::Save, Action::Edit];

fn at(x: i32, y: i32) -> Point {
    Point { x, y }
}

pub fn holds(r: Rect, p: Point) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

pub fn clip(a: Rect, b: Rect) -> Option<Rect> {
    let r = Rect::new(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom));
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

fn full(o: &Output) -> Rect {
    Rect::new(0, 0, o.width, o.height)
}

/// The displays as the core sees them: inside the image, or one that is all of it.
fn displays(o: &Output) -> Vec<Monitor> {
    let mut all: Vec<Monitor> = o
        .monitors
        .iter()
        .filter_map(|m| {
            let area = clip(m.area, full(o))?;
            let scale = if m.scale.is_finite() { m.scale.clamp(0.5, 8.) } else { 1. };
            Some(Monitor { area, work: clip(m.work, area).unwrap_or(area), scale })
        })
        .collect();
    if all.is_empty() {
        all.push(Monitor { area: full(o), work: full(o), scale: 1. });
    }
    all
}

fn display_at(o: &Output, p: Point) -> Monitor {
    let gap = |v: i32, from: i32, to: i32| i64::from((from - v).max(v - (to - 1)).max(0));
    let far = |m: &Monitor| gap(p.x, m.area.left, m.area.right).pow(2) + gap(p.y, m.area.top, m.area.bottom).pow(2);
    displays(o).into_iter().min_by_key(far).unwrap()
}

/// What the app must hear about an event.
pub struct Told {
    pub response: Response,
    pub switched: bool,
}

impl Model {
    pub fn new(setup: &Setup) -> Model {
        let outputs = setup.shots.iter().map(|shot| shot.output.clone()).collect();
        Model {
            options: setup.options,
            outputs,
            active: 0,
            cursor: at(-1000, -1000),
            toggles: setup.options.toggles,
            hover: None,
            phase: Phase::Idle,
            right: false,
            pointer: None,
        }
    }

    fn output(&self) -> &Output {
        &self.outputs[self.active]
    }

    fn size(&self) -> (i32, i32) {
        self.outputs.get(self.active).map_or((0, 0), |o| (o.width, o.height))
    }

    fn is_idle(&self) -> bool {
        matches!(self.phase, Phase::Idle)
    }

    fn is_dragging(&self) -> bool {
        matches!(self.phase, Phase::Drag(_))
    }

    fn target(&self, p: Point) -> Option<Rect> {
        let o = self.outputs.get(self.active)?;
        o.targets.iter().filter_map(|&r| clip(r, full(o))).find(|&r| holds(r, p))
    }

    /// The first target under the pointer, while snapping.
    fn snapped(&self) -> Option<Rect> {
        self.toggles.snap.then(|| self.target(self.cursor)).flatten()
    }

    /// Where a drag's corner goes for a pointer at `p`.
    fn reach(&self, p: Point) -> Point {
        let (w, h) = self.size();
        let edge = |v: i32, size: i32| if self.options.last_pixel_is_edge && v == size - 1 { size } else { v };
        at(edge(p.x, w), edge(p.y, h))
    }

    fn lag(&self, drag: &Drag) -> (Option<i32>, Option<i32>) {
        let free = self.reach(self.cursor);
        let lag = |corner: i32, free: i32, pointer: i32| (corner != free).then_some(corner - pointer);
        (lag(drag.corner.x, free.x, self.cursor.x), lag(drag.corner.y, free.y, self.cursor.y))
    }

    fn drag_to(&mut self, mut drag: Drag, p: Point) -> Drag {
        let (w, h) = self.size();
        let lag = if drag.carried { self.lag(&drag) } else { drag.lag };
        let free = self.reach(p);
        let to = at(lag.0.map_or(free.x, |d| p.x + d), lag.1.map_or(free.y, |d| p.y + d));
        if drag.carried {
            // As far as the area can go without leaving the screen.
            let step = |to: i32, a: i32, b: i32, size: i32| (to - b).max(-a.min(b)).min(size - a.max(b));
            let dx = step(to.x, drag.anchor.x, drag.corner.x, w);
            let dy = step(to.y, drag.anchor.y, drag.corner.y, h);
            drag.anchor = at(drag.anchor.x + dx, drag.anchor.y + dy);
            drag.corner = at(drag.corner.x + dx, drag.corner.y + dy);
        } else {
            drag.corner = at(to.x.clamp(0, w), to.y.clamp(0, h));
        }
        self.cursor = p;
        drag
    }

    fn choose(&mut self, area: Rect) -> Response {
        self.hover = None;
        if area.left >= area.right || area.top >= area.bottom {
            self.phase = Phase::Idle;
            return Response::Redraw;
        }
        self.phase = Phase::Chosen { area, hot: None, focus: None, pressed: None };
        if self.options.instant { Response::Quick } else { Response::Redraw }
    }

    /// Goes to an output, where nothing is selected yet.
    fn go(&mut self, index: usize) {
        self.active = index;
        self.phase = Phase::Idle;
        self.hover = None;
    }

    fn pointer(&mut self, index: usize, kind: Kind, p: Point, bar: Option<BarLayout>) -> Told {
        let told = |response| Told { response, switched: false };
        if index >= self.outputs.len() {
            return told(Response::Ignored);
        }
        self.pointer = Some((index, p));
        match kind {
            Kind::RightDown => {
                self.right = true;
                return told(match &mut self.phase {
                    Phase::Drag(_) => {
                        (self.phase, self.hover) = (Phase::Idle, None);
                        Response::Redraw
                    }
                    Phase::Chosen { pressed: pressed @ Some(_), .. } => {
                        *pressed = None;
                        Response::Redraw
                    }
                    _ => Response::Ignored,
                });
            }
            Kind::RightUp => {
                return told(if std::mem::take(&mut self.right) { Response::Cancel } else { Response::Ignored });
            }
            _ => {}
        }
        let mut switched = false;
        if index != self.active {
            let enters = kind == Kind::Down || kind == Kind::Move && self.is_idle();
            if self.right || !enters {
                return told(Response::Ignored);
            }
            self.go(index);
            switched = true;
        }
        let bar = bar.filter(|_| !switched);
        let button = bar.and_then(|bar| button_at(bar, p));
        // The rest of the bar takes a press and does nothing with it.
        if kind == Kind::Down && button.is_none() && bar.is_some_and(|bar| holds(bar.frame, p)) {
            return told(Response::Ignored);
        }
        Told { response: self.press(kind, p, button), switched }
    }

    fn press(&mut self, kind: Kind, p: Point, button: Option<Action>) -> Response {
        if self.right {
            return Response::Ignored;
        }
        let (w, h) = self.size();
        let inside = at(p.x.clamp(0, w), p.y.clamp(0, h));
        if let Phase::Chosen { focus, pressed, .. } = &mut self.phase {
            match kind {
                Kind::Down if button.is_some() => {
                    (*pressed, *focus) = (button, button);
                    return Response::Redraw;
                }
                Kind::Down => {}
                Kind::Move => return Response::Ignored,
                _ => {
                    let Some(held) = pressed.take() else { return Response::Ignored };
                    return if button == Some(held) { Response::Done { action: held } } else { Response::Redraw };
                }
            }
        }
        match (kind, self.phase.clone()) {
            (Kind::Down, _) => {
                let corner = self.reach(inside);
                self.cursor = inside;
                self.phase =
                    Phase::Drag(Drag { anchor: corner, corner, press: inside, carried: false, lag: (None, None) });
                Response::Redraw
            }
            (Kind::Move, Phase::Drag(drag)) => {
                self.phase = Phase::Drag(self.drag_to(drag, inside));
                Response::Redraw
            }
            (Kind::Move, _) => {
                let before = std::mem::replace(&mut self.cursor, inside);
                let snapped = self.snapped();
                if std::mem::replace(&mut self.hover, snapped) != snapped {
                    Response::Redraw
                } else if before != inside {
                    Response::Cursor
                } else {
                    Response::Ignored
                }
            }
            (_, Phase::Drag(drag)) => {
                let drag = self.drag_to(drag, inside);
                let area = span(&drag);
                let slop = self.slop();
                let moved = (inside.x - drag.press.x).abs().max((inside.y - drag.press.y).abs());
                let small = area.width().max(area.height()) <= slop;
                let follows = drag.anchor == self.reach(drag.press) && drag.corner == self.reach(inside);
                let click = moved <= slop && (small || follows) && (self.toggles.snap || self.options.click_output);
                self.choose(click.then(|| self.target(drag.press)).flatten().unwrap_or(area))
            }
            _ => Response::Ignored,
        }
    }

    /// How far a click may slip: 3 logical pixels of the display with most of the image.
    fn slop(&self) -> i32 {
        let size = |m: &Monitor| i64::from(m.area.width()) * i64::from(m.area.height());
        let mut main = displays(self.output())[0];
        for m in displays(self.output()) {
            if size(&m) > size(&main) {
                main = m;
            }
        }
        (3. * main.scale).round() as i32
    }

    fn key(&mut self, press: &KeyPress) -> Told {
        let mac = self.options.mac_keys;
        let told = |response| Told { response, switched: false };
        let bare = !press.ctrl && !press.alt && !press.logo;
        let command = !press.shift && !press.alt && (press.ctrl, press.logo) == (!mac, mac);
        let letter = press.key.to_ascii_lowercase();
        let response = match press.key.as_str() {
            "Escape" => Response::Cancel,
            _ if self.right || self.outputs.is_empty() => Response::Ignored,
            "Enter" => self.finish(Some(Action::Copy)),
            "Space" | " " => match &mut self.phase {
                Phase::Drag(drag) => {
                    drag.carried = true;
                    Response::Ignored
                }
                _ => self.finish(None),
            },
            "Tab" => match &mut self.phase {
                Phase::Chosen { focus, .. } => {
                    let to = match focus.and_then(|focus| ORDER.iter().position(|&a| a == focus)) {
                        None if press.shift => 2,
                        None => 0,
                        Some(i) => (i + if press.shift { 2 } else { 1 }) % 3,
                    };
                    *focus = Some(ORDER[to]);
                    Response::Redraw
                }
                _ => Response::Ignored,
            },
            "Left" | "Right" | "Up" | "Down" => self.nudge(press),
            _ => match letter.as_str() {
                "c" | "s" | "e" if command => match self.phase {
                    Phase::Chosen { .. } => {
                        let action = ORDER[["c", "s", "e"].iter().position(|l| *l == letter).unwrap()];
                        Response::Done { action }
                    }
                    _ => Response::Ignored,
                },
                "c" if bare && self.is_idle() && holds(full(self.output()), self.cursor) => {
                    Response::PickColor { at: self.cursor }
                }
                "g" if bare => {
                    self.toggles.guides ^= true;
                    Response::Redraw
                }
                "m" if bare || !mac => {
                    self.toggles.loupe ^= true;
                    Response::Redraw
                }
                "w" if bare || !mac => {
                    self.toggles.snap ^= true;
                    if self.is_idle() {
                        self.hover = self.snapped();
                    }
                    Response::Redraw
                }
                "r" if (bare || !mac) && self.is_idle() => return self.repeat(),
                _ => Response::Ignored,
            },
        };
        told(response)
    }

    /// Enter and Space on the bar.
    fn finish(&self, default: Option<Action>) -> Response {
        match self.phase {
            Phase::Chosen { focus, .. } => focus.or(default).map_or(Response::Ignored, |action| Response::Done { action }),
            _ => Response::Ignored,
        }
    }

    fn nudge(&mut self, press: &KeyPress) -> Response {
        let (w, h) = self.size();
        let Phase::Chosen { area, .. } = &mut self.phase else { return Response::Ignored };
        let step = if press.ctrl { 10 } else { 1 };
        let (dx, dy) = match press.key.as_str() {
            "Left" => (-step, 0),
            "Right" => (step, 0),
            "Up" => (0, -step),
            _ => (0, step),
        };
        if press.shift {
            area.right = (area.right + dx).clamp(area.left + 1, w);
            area.bottom = (area.bottom + dy).clamp(area.top + 1, h);
        } else {
            let (dx, dy) = (dx.clamp(-area.left, w - area.right), dy.clamp(-area.top, h - area.bottom));
            *area = Rect::new(area.left + dx, area.top + dy, area.right + dx, area.bottom + dy);
        }
        Response::Redraw
    }

    /// The last region again: on this output if it has one that fits, else on the first that does.
    fn repeat(&mut self) -> Told {
        let fits = |o: &Output| o.last.filter(|&r| clip(r, full(o)) == Some(r));
        let from = std::iter::once(self.active).chain(0..self.outputs.len());
        let found = from.into_iter().find_map(|i| Some((i, fits(&self.outputs[i])?)));
        let Some((index, area)) = found else { return Told { response: Response::Ignored, switched: false } };
        let switched = index != self.active;
        if switched {
            self.go(index);
        }
        Told { response: self.choose(area), switched }
    }

    /// Applies an event and tells what the app must hear. `bar`: the bar on the screen before it.
    pub fn apply(&mut self, event: &Event, index: u32, p: Point, bar: Option<BarLayout>) -> Option<Told> {
        let told = |response| Some(Told { response, switched: false });
        match event {
            Event::Pointer { kind, .. } => Some(self.pointer(index as usize, *kind, p, bar)),
            Event::Key { press } => Some(self.key(press)),
            Event::Keysym { sym, held } => {
                let name = match sym {
                    0xFF1B => "Escape",
                    0xFF0D | 0xFF8D => "Enter",
                    0x20 => "Space",
                    0xFF09 | 0xFE20 => "Tab",
                    0xFF51 => "Left",
                    0xFF52 => "Up",
                    0xFF53 => "Right",
                    0xFF54 => "Down",
                    _ => "",
                };
                let letter = char::from_u32(*sym).filter(char::is_ascii_alphabetic).map(String::from);
                let key = letter.unwrap_or_else(|| name.to_owned());
                if key.is_empty() {
                    return told(Response::Ignored);
                }
                // The keysyms come from X11 and Wayland, which have no Command key.
                let mac = std::mem::take(&mut self.options.mac_keys);
                let answer = self.key(&KeyPress { key, shift: held.shift || *sym == 0xFE20, ..held.clone() });
                self.options.mac_keys = mac;
                Some(answer)
            }
            Event::SpaceUp => {
                if let Phase::Drag(drag) = &self.phase
                    && drag.carried
                {
                    let lag = self.lag(drag);
                    self.phase = Phase::Drag(Drag { carried: false, lag, ..drag.clone() });
                }
                None
            }
            Event::Lost => {
                self.right = false;
                match &mut self.phase {
                    Phase::Drag(_) => (self.phase, self.hover) = (Phase::Idle, None),
                    Phase::Chosen { pressed, .. } => *pressed = None,
                    Phase::Idle => {}
                }
                told(Response::Redraw)
            }
            Event::Prompt { .. } | Event::Warm => None,
        }
    }

    /// The button under the pointer is lit, unless one is held. `bar` is the one that shows now.
    fn light(&mut self, bar: Option<BarLayout>) -> bool {
        let over = self.pointer.filter(|(index, _)| *index == self.active);
        let under = over.zip(bar).and_then(|((_, p), bar)| button_at(bar, p));
        match &mut self.phase {
            Phase::Chosen { hot, pressed: None, .. } if !self.right => std::mem::replace(hot, under) != under,
            _ => false,
        }
    }

    fn live(&self) -> Option<Rect> {
        match &self.phase {
            Phase::Idle => self.hover,
            Phase::Drag(drag) => Some(span(drag)),
            Phase::Chosen { area, .. } => Some(*area),
        }
    }

    /// The state the core must be in, with the bar it says it has.
    pub fn state(&self, bar: Option<BarLayout>) -> State {
        let (hot, focus, pressed) = match self.phase {
            Phase::Chosen { hot, focus, pressed, .. } => (hot, focus, pressed),
            _ => (None, None, None),
        };
        State {
            output: self.active as u32,
            cursor: self.cursor,
            live: self.live(),
            dragging: self.is_dragging(),
            selected: matches!(self.phase, Phase::Chosen { .. }),
            bar,
            hot,
            focus,
            pressed,
            toggles: self.toggles,
        }
    }

    fn held(&self) -> bool {
        self.right || self.is_dragging() || matches!(self.phase, Phase::Chosen { pressed: Some(_), .. })
    }
}

fn button_at(bar: BarLayout, p: Point) -> Option<Action> {
    [bar.copy, bar.save, bar.edit].iter().position(|&r| holds(r, p)).map(|i| ORDER[i])
}

fn span(drag: &Drag) -> Rect {
    let Drag { anchor: a, corner: b, .. } = drag;
    Rect::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
}

// ---- The screen, as the app runs it

/// A session with a frame for each output, drawn only where the replies say.
pub struct Screen {
    session: Session,
    pub model: Model,
    images: Vec<Vec<u8>>,
    frames: Vec<Vec<u8>>,
    bar: Option<BarLayout>,
    prompted: bool,
    /// What the case has seen, to tell whether the input reaches it.
    pub seen: std::collections::BTreeSet<&'static str>,
    plant: bool,
}

macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        if !$cond {
            return Err(format!($($why)+));
        }
    };
}

fn sound<T>(answer: Result<T, enquadre_core::Trap>) -> Result<T, String> {
    answer.map_err(|trap| trap.to_string())
}

impl Screen {
    /// `plant` forgets the dirty rects of every third frame, to show that the checks see it.
    pub fn new(setup: &Setup, plant: bool) -> Result<Screen, String> {
        let mut session = sound(Session::new(setup.options))?;
        let mut images = Vec::new();
        for shot in &setup.shots {
            let image = pixels(shot);
            ensure!(sound(session.add(&shot.output, &image))?, "a good screenshot was refused");
            images.push(image);
        }
        let frames = images.iter().map(|image| vec![9; image.len()]).collect();
        let model = Model::new(setup);
        let mut screen = Screen { session, model, images, frames, bar: None, prompted: false, seen: Default::default(), plant };
        for index in 0..screen.frames.len() {
            let mut frame = std::mem::take(&mut screen.frames[index]);
            let changed = sound(screen.session.render(index as u32, true, &mut frame))?;
            ensure!(changed == Some(vec![full(&screen.model.outputs[index])]), "a fresh frame is all new, not {changed:?}");
            screen.frames[index] = frame;
        }
        screen.compare("the start")?;
        Ok(screen)
    }

    fn place(&self, spot: Spot, index: usize) -> Point {
        let (w, h) = self.model.outputs.get(index).map_or((1, 1), |o| (o.width, o.height));
        let edge = |n: u8, size: i32| [0, size / 2, size - 1, size][n as usize % 4];
        let middle = |r: Rect| at(r.left.midpoint(r.right), r.top.midpoint(r.bottom));
        let cursor = self.model.cursor;
        match spot {
            Spot::At { x, y } => at(x, y),
            Spot::By { x, y } => at(cursor.x.saturating_add(x), cursor.y.saturating_add(y)),
            Spot::Edge { x, y } => at(edge(x, w), edge(y, h)),
            Spot::Target { n } => {
                let targets = self.model.outputs.get(index).map_or(&[][..], |o| &o.targets);
                targets.get(n as usize % targets.len().max(1)).map_or(at(1, 1), |&r| middle(r))
            }
            Spot::Button { n } => self.bar.map_or(cursor, |bar| middle([bar.copy, bar.save, bar.edit][n as usize % 3])),
            Spot::Rim => self.bar.map_or(cursor, |bar| at(bar.frame.left, bar.frame.top)),
        }
    }

    /// Sends one event to the core and the model, draws what the reply asks for, and compares.
    pub fn step(&mut self, event: &Event) -> Result<Option<Reply>, String> {
        let count = self.model.outputs.len();
        let (index, p) = match event {
            Event::Pointer { spot, away, .. } => {
                // One past the last is no output at all.
                let index = (self.model.active + *away as usize) % (count + 1);
                (index as u32, self.place(*spot, index))
            }
            _ => (0, at(0, 0)),
        };
        let before = self.model.toggles;
        let mut expected = self.model.apply(event, index, p, self.bar);
        let s = &mut self.session;
        let reply = match event {
            Event::Pointer { kind, .. } => {
                let kind = match kind {
                    Kind::Down => Pointer::Down,
                    Kind::Move => Pointer::Move,
                    Kind::Up => Pointer::Up,
                    Kind::RightDown => Pointer::RightDown,
                    Kind::RightUp => Pointer::RightUp,
                };
                Some(sound(s.pointer(index, kind, p.x, p.y))?)
            }
            Event::Key { press } => Some(sound(s.key(press))?),
            Event::Keysym { sym, held } => Some(sound(s.keysym(*sym, held))?),
            Event::Lost => Some(sound(s.lost_pointer())?),
            Event::SpaceUp => sound(s.space_up()).map(|()| None)?,
            Event::Warm => sound(s.warm()).map(|()| None)?,
            Event::Prompt { shown } => {
                sound(s.set_prompt(*shown))?;
                self.prompted = *shown;
                None
            }
        };
        let state = sound(self.session.state())?;
        if let Some(told) = &mut expected
            && self.model.light(state.bar)
            && told.response == Response::Ignored
        {
            told.response = Response::Redraw;
            self.seen.insert("lit by itself");
        }
        ensure!(state == self.model.state(state.bar), "{event:?} left {state:?}, not {:?}", self.model.state(state.bar));
        ensure!(state.bar.is_some() == state.selected, "the bar shows with a selection, and only then: {state:?}");
        self.bar = state.bar;
        self.see(&state);
        if let Some(bar) = state.bar {
            self.check_bar(state.live.unwrap(), bar)?;
        }
        if let Some(r) = state.live {
            let (w, h) = self.model.size();
            let inside = r.left >= 0 && r.top >= 0 && r.right <= w && r.bottom <= h && r.left <= r.right && r.top <= r.bottom;
            ensure!(inside, "{r:?} leaves the {w}x{h} screen");
        }
        if let (Some(reply), Some(told)) = (&reply, expected) {
            self.check_reply(reply, &told, before)?;
        }
        self.follow(event, reply.as_ref())?;
        Ok(reply)
    }

    fn see(&mut self, state: &State) {
        let mut see = |is: bool, what| {
            if is {
                self.seen.insert(what);
            }
        };
        see(state.dragging, "drag");
        see(state.selected, "selected");
        see(state.hot.is_some(), "hot button");
        see(state.pressed.is_some(), "pressed button");
        see(state.output > 0, "other output");
        see(!state.dragging && !state.selected && state.live.is_some(), "snapped");
        see(matches!(&self.model.phase, Phase::Drag(d) if d.carried), "carried");
        see(matches!(&self.model.phase, Phase::Drag(d) if d.lag != (None, None)), "lag");
        see(state.live.is_some_and(|r| state.dragging && r.width() == 0), "empty drag");
    }

    fn check_reply(&mut self, reply: &Reply, told: &Told, before: Toggles) -> Result<(), String> {
        let m = &self.model;
        let color = match told.response {
            Response::PickColor { at } => {
                let i = (at.y * m.output().width + at.x) as usize * 4;
                let c = &self.images[m.active][i..];
                Some(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]))
            }
            _ => None,
        };
        let finishes = matches!(told.response, Response::Done { .. } | Response::Quick);
        let expected = Reply {
            response: told.response,
            output: m.active as u32,
            redraw: told.switched || matches!(told.response, Response::Cursor | Response::Redraw),
            all: told.switched,
            selection: if finishes { m.live() } else { None },
            color,
            toggles: (m.toggles != before).then_some(m.toggles),
            captured: m.held(),
            on_bar: m.pointer.zip(self.bar).is_some_and(|((index, p), bar)| index == m.active && holds(bar.frame, p)),
        };
        ensure!(*reply == expected, "told {reply:?}, not {expected:?}");
        match told.response {
            Response::Done { .. } => drop(self.seen.insert("done")),
            Response::Quick => drop(self.seen.insert("quick")),
            Response::PickColor { .. } => drop(self.seen.insert("color")),
            _ => {}
        }
        if let Some(area) = reply.selection {
            self.check_crop(reply.output, area)?;
        }
        Ok(())
    }

    /// The pixels handed out are the screenshot's.
    fn check_crop(&self, output: u32, area: Rect) -> Result<(), String> {
        let o = &self.model.outputs[output as usize];
        ensure!(clip(area, full(o)) == Some(area), "selected {area:?} of {}x{}", o.width, o.height);
        let Some(crop) = sound(self.session.crop(output, area))? else { return Err(format!("no pixels for {area:?}")) };
        let image = &self.images[output as usize];
        ensure!(crop.len() == (area.width() * area.height()) as usize * 4, "{} bytes for {area:?}", crop.len());
        for (row, y) in crop.chunks(area.width() as usize * 4).zip(area.top..) {
            let from = (y * o.width + area.left) as usize * 4;
            for (got, want) in row.chunks(4).zip(image[from..].chunks(4)) {
                ensure!(got[..3] == want[..3] && got[3] == 255, "row {y} of {area:?} has {got:?}, not {want:?}");
            }
        }
        Ok(())
    }

    /// The bar hangs under the selection's right corner, or inside it, on its display.
    fn check_bar(&self, area: Rect, bar: BarLayout) -> Result<(), String> {
        let on = display_at(self.model.output(), at(area.right - 1, area.bottom - 1));
        let (f, work, gap) = (bar.frame, on.work, (8. * on.scale).round() as i32);
        let why = || format!("bar {bar:?} for {area:?} on {on:?}");
        ensure!(f.left >= work.left && f.right <= work.right && f.top >= work.top, "off the display: {}", why());
        ensure!(f.bottom <= work.bottom || f.height() > work.height(), "below the display: {}", why());
        if area.bottom + gap + f.height() <= work.bottom {
            ensure!(f.top == (area.bottom + gap).max(work.top), "not under the selection: {}", why());
        }
        ensure!(f.right == area.right.min(work.right).max(work.left + f.width()), "not at the right: {}", why());
        let (a, b, c) = (bar.copy, bar.save, bar.edit);
        ensure!(f.left < a.left && a.right <= b.left && b.right <= c.left && a.left < a.right, "buttons overlap: {}", why());
        ensure!([a, b, c].iter().all(|r| r.top > f.top && r.bottom < f.bottom), "buttons stick out: {}", why());
        // On a display too narrow for it the bar ends early.
        ensure!(c.right < f.right || f.width() == work.width(), "buttons stick out: {}", why());
        Ok(())
    }

    /// Draws the frames the app would draw, then holds every frame against one drawn from nothing.
    fn follow(&mut self, event: &Event, reply: Option<&Reply>) -> Result<(), String> {
        let prompt = matches!(event, Event::Prompt { .. });
        for index in 0..self.frames.len() {
            let mut wanted = prompt;
            if let Some(reply) = reply {
                // The screen closes after these, so nothing asks to draw what they changed.
                wanted |= !matches!(reply.response, Response::Ignored | Response::Cursor | Response::Redraw);
                wanted |= reply.redraw && (reply.all || reply.output as usize == index);
            }
            if wanted {
                let old = self.frames[index].clone();
                let changed = sound(self.session.render(index as u32, false, &mut self.frames[index]))?;
                let mut changed = changed.ok_or("no frame for an output")?;
                if self.plant && changed.len() % 3 == 2 {
                    changed.pop();
                }
                let o = &self.model.outputs[index];
                for r in &changed {
                    ensure!(clip(*r, full(o)) == Some(*r), "changed {r:?} of {}x{}", o.width, o.height);
                }
                if let Some(p) = stray(&old, &self.frames[index], o.width, &changed) {
                    return Err(format!("{event:?} changed {p:?} outside {changed:?}"));
                }
            }
        }
        self.compare(&format!("{event:?}"))
    }

    fn compare(&mut self, after: &str) -> Result<(), String> {
        for index in 0..self.frames.len() {
            let mut fresh = vec![7; self.frames[index].len()];
            sound(self.session.render(index as u32, true, &mut fresh))?;
            let width = self.model.outputs[index].width;
            if let Some(p) = stray(&self.frames[index], &fresh, width, &[]) {
                return Err(format!("after {after}, output {index} is out of date at {p:?}"));
            }
            self.check_picture(index, &fresh).map_err(|why| format!("after {after}, output {index}: {why}"))?;
        }
        Ok(())
    }

    /// The screenshot shows unchanged in the highlight and dimmed around it, outside the pieces drawn
    /// over it.
    fn check_picture(&mut self, index: usize, frame: &[u8]) -> Result<(), String> {
        let m = &self.model;
        let o = &m.outputs[index];
        let active = index == m.active;
        let dim = if m.options.light_dim { 230 } else { 166 };
        let live = if active { m.live() } else { None };
        let chosen = matches!(m.phase, Phase::Chosen { .. });
        let mut covers: Vec<Rect> = Vec::new();
        if self.prompted {
            covers.extend(displays(o).iter().map(|d| Rect::new(0, d.work.top, o.width, d.work.top + (70. * d.scale) as i32)));
        }
        let mut line = 0;
        if let Some(r) = live {
            let on = display_at(o, at(r.left, r.top));
            let k = on.scale;
            line = (k.round() as i32).max(1);
            let digits = format!("{} x {}", r.width(), r.height()).len() as f32;
            let (w, h) = (((digits * 7.2).ceil() + 17.) * k, 25. * k);
            let left = r.left.min(on.area.right - w as i32).max(on.area.left);
            let reach = (h + 7. * k) as i32 + line + 1;
            covers.push(Rect::new(left - 1, r.top - reach, left + w as i32 + 2, r.top + reach));
        }
        if active && let Some(bar) = self.bar {
            let on = display_at(o, at(live.unwrap().right - 1, live.unwrap().bottom - 1));
            let rim = (13. * on.scale).ceil() as i32 + 1;
            // The picture is as wide as the bar would like to be.
            let right = bar.frame.right.max(bar.edit.right + (5. * on.scale).ceil() as i32) + rim;
            covers.push(Rect::new(bar.frame.left - rim, bar.frame.top - rim, right, bar.frame.bottom + rim));
        }
        // Past the edge, the guides and the magnifier stay on the last pixel.
        let p = at(m.cursor.x.min(o.width - 1), m.cursor.y.min(o.height - 1));
        let mut loupe = None;
        if active && m.toggles.loupe && !chosen && p.x >= 0 && p.y >= 0 {
            let on = display_at(o, p);
            let k = on.scale;
            let (cell, gap, label) = (((8. * k).round() as i32).max(2), (20. * k) as i32, (48. * k) as i32);
            let side = cell * 15;
            let text = format!("{}, {}", p.x, p.y).len() as f32;
            let wide = side.max((((text * 7.2).ceil() + 16.).max(120.) * k).ceil() as i32);
            let x = if p.x + gap + wide <= on.area.right { p.x + gap } else { p.x - gap - wide };
            let y = if p.y + gap + side + label <= on.area.bottom { p.y + gap } else { p.y - gap - side - label };
            covers.push(Rect::new(x, y, x + wide, y + side + label));
            loupe = Some((x, y, cell));
        }
        let guides = active && m.toggles.guides && !chosen && p.x >= 0 && p.y >= 0;
        let (column, row) = (p.x, p.y);
        let ring = live.map(|r| Rect::new(r.left - line, r.top - line, r.right + line, r.bottom + line));
        for y in 0..o.height {
            let hidden: Vec<Rect> = covers.iter().filter(|r| y >= r.top && y < r.bottom).copied().collect();
            for x in 0..o.width {
                if hidden.iter().any(|r| x >= r.left && x < r.right) {
                    continue;
                }
                let i = (y * o.width + x) as usize * 4;
                let from = &self.images[index][i..i + 3];
                let lit = live.is_some_and(|r| holds(r, at(x, y)));
                let want = if guides && (x == column || y == row) || !lit && ring.is_some_and(|r| holds(r, at(x, y))) {
                    [0xE0, 0x7A, 0x95]
                } else if lit {
                    [from[0], from[1], from[2]]
                } else {
                    [from[0], from[1], from[2]].map(|c| (u32::from(c) * dim / 255) as u8)
                };
                let got = &frame[i..i + 4];
                ensure!(got[..3] == want && got[3] == 255, "({x}, {y}) is {got:?}, not {want:?}");
            }
        }
        let Some((x, y, cell)) = loupe.filter(|_| !self.prompted) else { return Ok(()) };
        for (row, col) in (1..14).flat_map(|row| (1..14).map(move |col| (row, col))) {
            let q = at(x + col * cell + cell / 2, y + row * cell + cell / 2);
            if !holds(full(o), q) {
                continue;
            }
            let from = at(p.x + col - 7, p.y + row - 7);
            let want = if holds(full(o), from) {
                let i = (from.y * o.width + from.x) as usize * 4;
                [self.images[index][i], self.images[index][i + 1], self.images[index][i + 2]]
            } else {
                [0; 3]
            };
            let i = (q.y * o.width + q.x) as usize * 4;
            ensure!(frame[i..i + 3] == want, "the magnifier shows {:?} for {from:?}, not {want:?}", &frame[i..i + 3]);
        }
        self.seen.insert("loupe");
        Ok(())
    }
}

/// The first pixel that differs outside `allowed`.
fn stray(old: &[u8], new: &[u8], width: i32, allowed: &[Rect]) -> Option<Point> {
    let row = width as usize * 4;
    for (y, (a, b)) in old.chunks(row).zip(new.chunks(row)).enumerate() {
        if a == b {
            continue;
        }
        for (x, (a, b)) in a.chunks(4).zip(b.chunks(4)).enumerate() {
            let p = at(x as i32, y as i32);
            if a != b && !allowed.iter().any(|&r| holds(r, p)) {
                return Some(p);
            }
        }
    }
    None
}

// ---- For `tear test`

/// The bug `--plant-bug` puts in: some changed rects are not reported.
const BUG: &str = "forgotten-rect";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Act {
    Open(Setup),
    Do(Event),
}

pub struct Desk;

impl Host for Desk {
    type App = Option<Screen>;
    type Action = Act;
    type Reply = Option<Reply>;
    type Snap = Option<State>;

    fn open(&self, _: &HostCtx) -> Result<Option<Screen>, Failure> {
        Ok(None)
    }

    fn act(&self, app: &mut Option<Screen>, act: Act, ctx: &HostCtx) -> Result<Option<Reply>, Failure> {
        let wrong = |why| Failure::assert("agrees-with-the-model", why);
        match act {
            Act::Open(setup) => {
                *app = Some(Screen::new(&setup, ctx.bug.as_deref() == Some(BUG)).map_err(wrong)?);
                Ok(None)
            }
            Act::Do(event) => app.as_mut().map_or(Ok(None), |screen| screen.step(&event).map_err(wrong)),
        }
    }

    fn observe(&self, app: &Option<Screen>, _: &HostCtx) -> Option<Option<State>> {
        Some(app.as_ref().map(|screen| screen.model.state(screen.bar)))
    }
}

pub struct CaptureScreen;

/// What at least some of the trials must reach.
const REACHED: [&str; 11] = [
    "drag", "selected", "hot button", "pressed button", "other output", "snapped", "carried", "lag", "done", "color", "loupe",
];

impl Test for CaptureScreen {
    type State = ();
    type Action = Act;

    fn info(&self) -> TestInfo {
        let cover = REACHED.map(|label| tear_host::CoverRequirement { label: label.to_owned(), min_percent: 0. });
        TestInfo {
            id: "capture-screen".to_owned(),
            description: Some("Pointer and keys on the capture screen, its state, pixels and changed rects".to_owned()),
            max_steps: Some(40),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["screen".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: Some(cover.to_vec()),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("screen", Desk)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<Act>> {
        let act = |event| Choice::exact(Act::Do(event));
        let Some(screen) = w.app::<Option<Screen>>("screen") else {
            return vec![Choice::generated("open", any_setup())];
        };
        let key = |key: &str| Event::Key { press: KeyPress { key: key.to_owned(), ..Default::default() } };
        let mut out = vec![
            Choice::generated("pointer", any_pointer([6, 8, 6])).weight(8),
            Choice::generated("key", any_key()).weight(4),
            act(Event::Prompt { shown: true }),
            act(Event::Prompt { shown: false }),
            act(Event::Warm),
            act(Event::Lost),
        ];
        // More of what matters now.
        out.extend(match screen.model.phase {
            Phase::Idle => vec![
                Choice::generated("press", any_pointer([2, 1, 0])).weight(4),
                Choice::generated("target", on("Target", ["Move", "Move", "Down"])).weight(6),
                act(key("c")),
                act(key("r")),
            ],
            Phase::Drag(ref drag) => vec![
                Choice::generated("drag", any_pointer([0, 1, 1])).weight(8),
                Choice::generated("edge", to_the_edge()).weight(if drag.carried { 12 } else { 4 }),
                act(key("Space")).weight(5),
                act(Event::SpaceUp).weight(if drag.carried { 8 } else { 1 }),
            ],
            Phase::Chosen { .. } => vec![Choice::generated("bar", on("Button", ["Move", "Down", "Up"])).weight(12)],
        });
        out
    }

    fn act(&self, w: &mut World<'_, ()>, act: Act) -> Result<(), Failure> {
        w.send("screen", act);
        Ok(())
    }

    fn reply(&self, _: &mut World<'_, ()>, _: &Sent, _: serde_json::Value) -> Result<(), Failure> {
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        if let Some(screen) = w.app::<Option<Screen>>("screen") {
            screen.seen.iter().for_each(|label| w.collect(*label));
        }
        Ok(())
    }
}

fn any_rect() -> tear_host::GenDesc {
    g::object([
        ("left", g::int(-20, 260)),
        ("top", g::int(-20, 160)),
        ("right", g::int(-10, 420)),
        ("bottom", g::int(-10, 280)),
    ])
}

fn any_setup() -> tear_host::GenDesc {
    let flag = |name| (name, g::boolean());
    let monitor = g::object([("area", any_rect()), ("work", any_rect()), ("scale", g::element([1., 1.5, 2., 0.5]))]);
    let output = g::object([
        ("width", g::frequency([(3, g::int(200, 400)), (1, g::int(1, 200))])),
        ("height", g::frequency([(3, g::int(100, 260)), (1, g::int(1, 100))])),
        ("monitors", g::array(monitor).max_len(2)),
        ("targets", g::array(any_rect()).max_len(3)),
        ("last", g::option(any_rect())),
    ]);
    let options = g::object([
        ("toggles", g::object([flag("snap"), flag("loupe"), flag("guides")])),
        ("buttons", g::element(["Labeled", "IconOnly"])),
        flag("instant"),
        flag("last_pixel_is_edge"),
        flag("click_output"),
        flag("light_dim"),
        flag("mac_keys"),
    ]);
    let shots = g::array(g::object([("output", output), ("salt", g::int(0, 255))])).min_len(1).max_len(2);
    g::object([("Open", g::object([("options", options), ("shots", shots)]))])
}

/// One of `kinds` at the `n`th of a place: a button, a target.
fn on(place: &str, kinds: [&str; 3]) -> tear_host::GenDesc {
    let spot = g::object([(place, g::object([("n", g::int(0, 2))]))]);
    let pointer = g::object([("kind", g::element(kinds)), ("spot", spot), ("away", g::constant(0))]);
    g::object([("Do", g::object([("Pointer", pointer)]))])
}

fn to_the_edge() -> tear_host::GenDesc {
    let spot = g::object([("Edge", g::object([("x", g::int(0, 3)), ("y", g::int(0, 3))]))]);
    let pointer = g::object([("kind", g::constant("Move")), ("spot", spot), ("away", g::constant(0))]);
    g::object([("Do", g::object([("Pointer", pointer)]))])
}

/// `often`: the weights of pressing, moving and releasing.
fn any_pointer(often: [u32; 3]) -> tear_host::GenDesc {
    let two = |low, high| g::object([("x", g::int(low, high)), ("y", g::int(low, high))]);
    let spot = g::frequency([
        (3, g::object([("At", two(-10, 420))])),
        (3, g::object([("By", two(-12, 12))])),
        (2, g::object([("Edge", two(0, 3))])),
        (1, g::object([("Target", g::object([("n", g::int(0, 3))]))])),
        (1, g::object([("Button", g::object([("n", g::int(0, 2))]))])),
        (1, g::constant("Rim")),
        (1, g::object([("At", two(i32::MIN.into(), i32::MAX.into()))])),
    ]);
    let kinds = ["Down", "Move", "Up", "RightDown", "RightUp"].into_iter().zip(often.into_iter().chain([1, 1]));
    let kind = g::frequency(kinds.filter(|(_, weight)| *weight > 0).map(|(kind, weight)| (weight, g::constant(kind))));
    let away = g::frequency([(8, g::constant(0)), (1, g::constant(1)), (1, g::constant(2))]);
    let pointer = g::object([("kind", kind), ("spot", spot), ("away", away)]);
    g::object([("Do", g::object([("Pointer", pointer)]))])
}

fn any_key() -> tear_host::GenDesc {
    let keys = ["Left", "Right", "Up", "Down", "Tab", "Enter", "Space", "Escape", "m", "W", "g", "r", "c", "s", "e", "é", ""];
    let held = |name| (name, g::frequency([(4, g::constant(false)), (1, g::constant(true))]));
    let press = |key| g::object([("key", key), held("shift"), held("ctrl"), held("alt"), held("logo")]);
    let syms = [0xFF1B_u32, 0xFF0D, 0xFF8D, 0x20, 0xFF09, 0xFE20, 0xFF51, 0xFF52, 0xFF53, 0xFF54, 0x72, 0x63, 0x53, 0xE9, 0x41];
    let key = g::object([("Key", g::object([("press", press(g::element(keys)))]))]);
    let sym = g::object([("sym", g::element(syms)), ("held", press(g::constant("")))]);
    g::object([("Do", g::frequency([(3, key), (1, g::object([("Keysym", sym)]))]))])
}
