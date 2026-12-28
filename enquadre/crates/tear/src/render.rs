//! The two parts of the core that remember things between calls: the renderer, with its layers,
//! shaped lines and caches, and the queue of sounds.

use enquadre_core::{
    media::{Cue, FLUSH_LIMIT, Queue},
    model::{Background, Document, Frame, Kind, Layout, Rect, RedactStyle, Rgb, Shape, pt},
    render::{HostGlyph, HostLine, Image, Job, Renderer},
};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, VecDeque}, time::Duration};
use tear_host::{Choice, CoverRequirement, Failure, GenDesc, Host, HostCtx, Hosts, Sent, Test, TestInfo, World, g};

const FONT: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");
const LINES: [&str; 3] = ["\u{5b57}", "a\u{1f600}b", "Aé"];
const SIDE: u32 = 24;

fn wrong(what: impl std::fmt::Display) -> Failure {
    Failure::assert("agrees-with-the-model", what.to_string())
}

fn info(id: &str, about: &str, bug: &str, host: &str, reached: &[&str]) -> TestInfo {
    let cover = reached.iter().map(|label| CoverRequirement { label: (*label).to_owned(), min_percent: 0. });
    TestInfo {
        id: id.to_owned(),
        description: Some(about.to_owned()),
        max_steps: Some(40),
        bug: Some(bug.to_owned()),
        services: None,
        hosts: vec![host.to_owned()],
        concurrency: None,
        allow_pending: None,
        processes: None,
        cover: Some(cover.collect()),
    }
}

/// A picture's size and the seed of its pixels.
type Tile = (u32, u32, u32);

fn pixels((w, h, seed): Tile) -> Vec<u8> {
    (0..w * h * 4).map(|i| (i.wrapping_mul(seed | 1).wrapping_mul(0x9e37_79b9) >> 24) as u8 | if i % 4 == 3 && seed % 2 == 0 { 255 } else { 0 }).collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Paint {
    Add { id: u64, tile: Tile },
    /// Keeps the layers whose bit is set.
    Keep { ids: u64 },
    /// Answers for one of the lines at one of the sizes. Another `look` replaces the first.
    Provide { line: usize, size: u32, look: u32 },
    Draw { scene: Scene, preview: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scene {
    turns: u8,
    flip: bool,
    /// Layer, corner and size of the image shapes.
    images: Vec<(u64, i32, i32, u32, u32)>,
    /// Line, size and row.
    texts: Vec<(usize, u32, i32)>,
    blur: bool,
    /// Padding, radius, background and shadow.
    frame: Option<(u32, u32, u64, bool)>,
}

impl Scene {
    fn job(&self) -> Job {
        let mut document = Document::new(SIDE, SIDE).expect("a document");
        (document.turns, document.flip) = (self.turns, self.flip);
        let ink = Rgb { r: 200, g: 30, b: 90 };
        let mut add = |kind, size| document.shapes.push(Shape { kind, crop_with_source: false, color: ink, size });
        for &(layer, x, y, w, h) in &self.images {
            add(Kind::Image { rect: Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32 }, layer }, 0.);
        }
        for &(line, size, y) in &self.texts {
            add(Kind::Text { at: pt(1., y as f32), text: LINES[line].to_owned(), background: None }, size as f32);
        }
        if self.blur {
            add(Kind::Redact { rect: Rect { x: 4., y: 5., w: 9., h: 30. }, style: RedactStyle::Blur, strength: 1., outside: false }, 0.);
        }
        let mut padding = 0.;
        if let Some((pad, radius, index, shadow)) = self.frame {
            padding = pad as f32;
            document.frame = Frame { enabled: true, background: Background::Preset { index }, padding, radius: radius as f32, shadow };
        }
        let visible = Rect { x: 0., y: 0., w: SIDE as f32, h: SIDE as f32 };
        Job { document, layout: Layout { visible, source_clip: None, padding }, framed: self.frame.is_some() }
    }
}

fn host_line(line: usize, size: u32, look: u32) -> HostLine {
    let side = look % 5;
    let glyphs = LINES[line].char_indices().map(|(index, c)| {
        let color = c > '\u{ffff}';
        let pixels = vec![(look * 40) as u8 | 1; (side * side) as usize * if color { 4 } else { 1 }];
        HostGlyph { index, x: index as f32 * 3., y: 0., left: 0, top: -4, width: side, height: side, color, rtl: false, pixels }
    });
    HostLine { line: LINES[line].to_owned(), size: size as f32 * 5., width: LINES[line].len() as f32 * 3., glyphs: glyphs.collect() }
}

/// The renderer in use, and what it was given.
pub struct Studio {
    used: Renderer,
    layers: BTreeMap<u64, Tile>,
    lines: BTreeMap<(usize, u32), u32>,
    seen: Vec<&'static str>,
    /// The planted bug: layers are never forgotten.
    hoards: bool,
}

impl Studio {
    /// A renderer with the same layers and lines that has drawn nothing yet.
    fn fresh(&self) -> Renderer {
        let mut r = Renderer::new(FONT).unwrap().unwrap();
        for (&id, &tile) in &self.layers {
            r.add_layer(id, tile.0, tile.1, &pixels(tile)).unwrap();
        }
        for (&(line, size), &look) in &self.lines {
            r.provide_line(&host_line(line, size, look)).unwrap();
        }
        r
    }

    fn step(&mut self, paint: Paint) -> Result<(), Failure> {
        self.seen.clear();
        match paint {
            Paint::Add { id, tile } => {
                let new = !self.layers.contains_key(&id);
                if self.used.add_layer(id, tile.0, tile.1, &pixels(tile)).map_err(wrong)? != new {
                    return Err(wrong(format!("layer {id} was {}", if new { "refused" } else { "replaced" })));
                }
                self.layers.entry(id).or_insert(tile);
                self.seen.push(if new { "added" } else { "added twice" });
            }
            Paint::Keep { ids } => {
                let kept: Vec<u64> = (0..64).filter(|id| ids >> id & 1 == 1).collect();
                if !self.hoards {
                    self.used.keep_layers(&kept).map_err(wrong)?;
                }
                self.layers.retain(|id, _| kept.contains(id));
            }
            Paint::Provide { line, size, look } => {
                if !self.used.provide_line(&host_line(line, size, look)).map_err(wrong)? {
                    return Err(wrong("a good line was refused"));
                }
                self.lines.insert((line, size), look);
            }
            Paint::Draw { scene, preview } => {
                let (job, source) = (scene.job(), pixels((SIDE, SIDE, 4)));
                let draw = |r: &mut Renderer| -> Result<Image, Failure> {
                    let out = if preview { r.preview(&source, SIDE, SIDE, &job) } else { r.compose(&source, SIDE, SIDE, &job) };
                    out.map_err(wrong)?.ok_or_else(|| wrong("a good job was refused"))
                };
                let mut fresh = self.fresh();
                if self.used.missing_text(&job, preview).map_err(wrong)? != fresh.missing_text(&job, preview).map_err(wrong)? {
                    return Err(wrong("the renderers miss different lines"));
                }
                if draw(&mut self.used)? != draw(&mut fresh)? {
                    return Err(wrong("the used renderer draws another picture"));
                }
                self.seen.push("drawn");
                if scene.images.iter().any(|i| self.layers.contains_key(&i.0)) {
                    self.seen.push("layer drawn");
                }
                if scene.texts.iter().any(|t| self.lines.contains_key(&(t.0, t.1))) {
                    self.seen.push("line drawn");
                }
            }
        }
        for id in 0..5 {
            if self.used.has_layer(id).map_err(wrong)? != self.layers.contains_key(&id) {
                return Err(wrong(format!("layer {id} is {}", if self.layers.contains_key(&id) { "lost" } else { "still there" })));
            }
        }
        Ok(())
    }
}

struct Easel;

impl Host for Easel {
    type App = Studio;
    type Action = Paint;
    type Reply = ();
    type Snap = (BTreeMap<u64, Tile>, usize);

    fn open(&self, ctx: &HostCtx) -> Result<Studio, Failure> {
        let used = Renderer::new(FONT).map_err(wrong)?.ok_or_else(|| wrong("the font was refused"))?;
        Ok(Studio { used, layers: BTreeMap::new(), lines: BTreeMap::new(), seen: Vec::new(), hoards: ctx.bug.as_deref() == Some("hoards-layers") })
    }

    fn act(&self, app: &mut Studio, paint: Paint, _: &HostCtx) -> Result<(), Failure> {
        app.step(paint)
    }

    fn observe(&self, app: &Studio, _: &HostCtx) -> Option<Self::Snap> {
        Some((app.layers.clone(), app.lines.len()))
    }
}

/// A renderer that has drawn a lot draws like a new one.
pub struct Caches;

fn any_scene() -> GenDesc {
    let image = g::tuple([g::int(0, 4), g::int(-6, 20), g::int(-6, 20), g::int(1, 20), g::int(1, 20)]);
    let text = g::tuple([g::int(0, 2), g::int(1, 3), g::int(-2, 16)]);
    let frame = g::tuple([g::int(0, 40), g::int(0, 12), g::int(0, 3), g::boolean()]);
    g::object([
        ("turns", g::int(0, 3)),
        ("flip", g::boolean()),
        ("images", g::array(image).max_len(6)),
        ("texts", g::array(text).max_len(2)),
        ("blur", g::boolean()),
        ("frame", g::option(frame)),
    ])
}

impl Test for Caches {
    type State = ();
    type Action = Paint;

    fn info(&self) -> TestInfo {
        info("renderer-caches", "A used renderer against a new one with the same layers and lines", "hoards-layers", "renderer", &["added", "added twice", "layer drawn", "line drawn"])
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("renderer", Easel)
    }

    fn state(&self) {}

    fn choices(&self, _: &World<'_, ()>) -> Vec<Choice<Paint>> {
        let tile = g::tuple([g::int(1, 20), g::int(1, 20), g::int(0, 9)]);
        vec![
            Choice::generated("add", g::object([("Add", g::object([("id", g::int(0, 4)), ("tile", tile)]))])).weight(3),
            Choice::generated("keep", g::object([("Keep", g::object([("ids", g::int(0, 31))]))])),
            Choice::generated("provide", g::object([("Provide", g::object([("line", g::int(0, 2)), ("size", g::int(1, 3)), ("look", g::int(0, 6))]))])).weight(2),
            Choice::generated("draw", g::object([("Draw", g::object([("scene", any_scene()), ("preview", g::boolean())]))])).weight(6),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, paint: Paint) -> Result<(), Failure> {
        w.send("renderer", paint);
        Ok(())
    }

    fn reply(&self, _: &mut World<'_, ()>, _: &Sent, _: serde_json::Value) -> Result<(), Failure> {
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<Studio>("renderer").seen.iter().for_each(|label| w.collect(*label));
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Sound {
    Push { done: bool },
    /// The player thread takes a cue, waits as told and hands it over in `took` ms. `plays` is how
    /// long it goes on in the background.
    Play { took: u64, plays: Option<u64> },
    /// The player thread stops in the middle, between taking a cue and handing it over.
    Take,
    HandOver { took: u64, plays: Option<u64> },
    Wait { ms: u64 },
    Flush,
}

pub struct Player {
    queue: Queue,
    now: Duration,
    waiting: VecDeque<Cue>,
    /// The cue in the player's hands and when it starts.
    taken: Option<(Cue, Duration)>,
    /// When the last shutter click started and when the last sound ends.
    clicked: Option<Duration>,
    ends: Option<Duration>,
    seen: Vec<&'static str>,
    /// The planted bug: the player doesn't wait.
    hasty: bool,
}

const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

impl Player {
    fn take(&mut self) -> Result<(), Failure> {
        let next = self.queue.next(self.now).map_err(wrong)?;
        let want = self.waiting.pop_front();
        if next.map(|n| n.0) != want {
            return Err(wrong(format!("{next:?} is next instead of {want:?}")));
        }
        let Some((cue, wait)) = next else { return Ok(()) };
        let start = self.now + if self.hasty { Duration::ZERO } else { wait };
        let gap = self.clicked.map(|clicked| start - clicked);
        // Long enough to tell a chime from the click before it, and no longer.
        if cue == Cue::Done && gap.is_some_and(|gap| gap < ms(100)) {
            return Err(wrong(format!("a chime {gap:?} after the click")));
        }
        if wait > Duration::ZERO {
            self.seen.push("spaced");
            if cue != Cue::Done || gap != Some(ms(100)) {
                return Err(wrong(format!("{cue:?} waits {wait:?} for nothing")));
            }
        }
        self.now = start;
        self.taken = Some((cue, start));
        Ok(())
    }

    fn hand_over(&mut self, took: u64, plays: Option<u64>) -> Result<(), Failure> {
        let Some((cue, start)) = self.taken.take() else { return Ok(()) };
        self.now += ms(took);
        self.queue.finish(cue, start, self.now, plays.map(ms)).map_err(wrong)?;
        if cue == Cue::Shutter {
            self.clicked = Some(start);
        }
        self.ends = plays.map(|plays| self.now + ms(plays));
        Ok(())
    }

    fn step(&mut self, sound: Sound) -> Result<(), Failure> {
        self.seen.clear();
        match sound {
            Sound::Push { done } => {
                let cue = if done { Cue::Done } else { Cue::Shutter };
                self.queue.push(cue).map_err(wrong)?;
                self.waiting.push_back(cue);
                if self.waiting.len() > 4 {
                    self.waiting.pop_front();
                    self.seen.push("full");
                }
            }
            Sound::Play { took, plays } => {
                if self.taken.is_none() {
                    self.take()?;
                }
                self.hand_over(took, plays)?;
            }
            Sound::Take => {
                if self.taken.is_none() {
                    self.take()?;
                }
            }
            Sound::HandOver { took, plays } => self.hand_over(took, plays)?,
            Sound::Wait { ms: time } => self.now += ms(time),
            Sound::Flush => {
                let left = self.queue.flush(self.now).map_err(wrong)?;
                let want = self.ends.take().map_or(Duration::ZERO, |ends| ends.saturating_sub(self.now).min(FLUSH_LIMIT));
                if left != want {
                    return Err(wrong(format!("{left:?} left to play instead of {want:?}")));
                }
                self.seen.push(if left == FLUSH_LIMIT { "cut off" } else if left > Duration::ZERO { "ends" } else { "silent" });
            }
        }
        let idle = self.queue.is_idle().map_err(wrong)?;
        if idle != (self.waiting.is_empty() && self.taken.is_none()) {
            return Err(wrong(format!("the queue says idle: {idle}")));
        }
        Ok(())
    }
}

struct Speaker;

impl Host for Speaker {
    type App = Player;
    type Action = Sound;
    type Reply = ();
    type Snap = (u128, usize);

    fn open(&self, ctx: &HostCtx) -> Result<Player, Failure> {
        Ok(Player {
            queue: Queue::new().map_err(wrong)?,
            now: ms(5),
            waiting: VecDeque::new(),
            taken: None,
            clicked: None,
            ends: None,
            seen: Vec::new(),
            hasty: ctx.bug.as_deref() == Some("no-gap"),
        })
    }

    fn act(&self, app: &mut Player, sound: Sound, _: &HostCtx) -> Result<(), Failure> {
        app.step(sound)
    }

    fn observe(&self, app: &Player, _: &HostCtx) -> Option<Self::Snap> {
        Some((app.now.as_millis(), app.waiting.len()))
    }
}

/// Clicks and chimes play in order, spaced, and stop at exit.
pub struct Sounds;

impl Test for Sounds {
    type State = ();
    type Action = Sound;

    fn info(&self) -> TestInfo {
        info("sound-queue", "The order, spacing and flush of queued sounds", "no-gap", "speaker", &["spaced", "full", "cut off", "ends", "silent"])
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("speaker", Speaker)
    }

    fn state(&self) {}

    fn choices(&self, _: &World<'_, ()>) -> Vec<Choice<Sound>> {
        let times = || g::object([("took", g::int(0, 60)), ("plays", g::option(g::int(0, 900)))]);
        vec![
            Choice::exact(Sound::Push { done: false }).weight(3),
            Choice::exact(Sound::Push { done: true }).weight(3),
            Choice::generated("play", g::object([("Play", times())])).weight(4),
            Choice::exact(Sound::Take),
            Choice::generated("hand over", g::object([("HandOver", times())])),
            Choice::generated("wait", g::object([("Wait", g::object([("ms", g::int(0, 150))]))])).weight(2),
            Choice::exact(Sound::Flush).weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, sound: Sound) -> Result<(), Failure> {
        w.send("speaker", sound);
        Ok(())
    }

    fn reply(&self, _: &mut World<'_, ()>, _: &Sent, _: serde_json::Value) -> Result<(), Failure> {
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<Player>("speaker").seen.iter().for_each(|label| w.collect(*label));
        Ok(())
    }
}
