//! Composes the image off the UI thread: the newest order replaces one that hasn't started yet, so a
//! drag shows as many steps as there is time for and never lags behind.

use super::lines;
use crate::{assets, log};
use enquadre_core::{
    edit::Layer,
    model::Frame,
    render::{self, Image, Job, Renderer},
};
use rune::Pixels;
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex},
    thread,
};

pub type Layers = HashMap<u64, Arc<Layer>>;

/// What to compose. `serial` grows with each order.
pub struct Order {
    pub serial: u64,
    /// The composed size in the view, which a preview has fewer pixels than.
    pub size: (u32, u32),
    pub work: Work,
    pub layers: Layers,
}

pub enum Work {
    Whole(Job),
    Small(Job),
    /// The backdrop alone, and at the start of a gesture the content that goes on it.
    Frame { frame: Frame, content: Option<Job> },
}

pub struct Painted {
    pub serial: u64,
    pub size: (u32, u32),
    pub image: Picture,
    pub content: Option<Picture>,
}

/// An image, and the same one for the screen.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    pub pixels: Pixels,
}

impl Picture {
    pub fn new(image: Arc<Image>) -> Self {
        let pixels = Pixels::from_rgba(image.width, image.height, image.pixels.clone());
        Self { image, pixels }
    }
}

#[derive(Default)]
struct Desk {
    next: Option<Order>,
    closed: bool,
}

pub struct Painter(Arc<(Mutex<Desk>, Condvar)>);

impl Painter {
    /// `done` runs on the painter's thread.
    pub fn new(source: Arc<Image>, done: impl Fn(Painted) + Send + 'static) -> Self {
        let desk = Arc::new((Mutex::new(Desk::default()), Condvar::new()));
        let shared = desk.clone();
        thread::spawn(move || {
            // The first order comes with the first edit. Load the font before that.
            let Some(mut renderer) = log::answer(assets::renderer()) else { return };
            while let Some(order) = next(&shared) {
                if let Some(painted) = paint(&mut renderer, &source, order) {
                    done(painted);
                }
            }
        });
        Self(desk)
    }

    pub fn paint(&self, mut order: Order) {
        let (desk, changed) = &*self.0;
        let mut desk = desk.lock().unwrap();
        // The gesture's content comes once, so it must not go with an order that is replaced.
        if let (Work::Frame { content: content @ None, .. }, Some(Order { work: Work::Frame { content: old, .. }, .. })) =
            (&mut order.work, &mut desk.next)
        {
            *content = old.take();
        }
        desk.next = Some(order);
        changed.notify_one();
    }

    /// Drops the order that hasn't started.
    pub fn cancel(&self) {
        self.0.0.lock().unwrap().next = None;
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().closed = true;
        self.0.1.notify_one();
    }
}

fn next(desk: &(Mutex<Desk>, Condvar)) -> Option<Order> {
    let mut held = desk.1.wait_while(desk.0.lock().unwrap(), |desk| desk.next.is_none() && !desk.closed).unwrap();
    if held.closed { None } else { held.next.take() }
}

fn paint(renderer: &mut Renderer, source: &Image, order: Order) -> Option<Painted> {
    let Order { serial, size, work, layers } = order;
    let picture = |image| Picture::new(Arc::new(image));
    let (image, content) = match work {
        Work::Whole(job) => (compose(renderer, source, &job, &layers, false)?, None),
        Work::Small(job) => (compose(renderer, source, &job, &layers, true)?, None),
        Work::Frame { frame, content } => {
            let content = match content {
                Some(job) => Some(compose(renderer, source, &job, &layers, false)?),
                None => None,
            };
            (log::answer(render::preview_backdrop(size.0, size.1, &frame)).flatten()?, content)
        }
    };
    Some(Painted { serial, size, image: picture(image), content: content.map(picture) })
}

/// Composes `job`, with text the bundled font can't draw from the system's fonts.
pub fn compose(renderer: &mut Renderer, source: &Image, job: &Job, layers: &Layers, small: bool) -> Option<Image> {
    let ids: Vec<u64> = layers.keys().copied().collect();
    log::answer(renderer.keep_layers(&ids))?;
    for (id, layer) in layers {
        if !log::answer(renderer.has_layer(*id))? {
            log::answer(renderer.add_layer(*id, layer.width, layer.height, &layer.pixels))?;
        }
    }
    let missing = log::answer(renderer.missing_text(job, small)).flatten().unwrap_or_default();
    lines::provide(renderer, missing);
    let Image { width, height, pixels } = source;
    log::answer(if small {
        renderer.preview(pixels, *width, *height, job)
    } else {
        renderer.compose(pixels, *width, *height, job)
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use enquadre_core::{
        edit::{Editor, Settings},
        model::Background,
    };
    use std::{sync::mpsc, time::Duration};

    fn job() -> Job {
        let settings = Settings {
            ask_save: true,
            confirm_discard: true,
            quality: 92,
            ocr_engine: None,
            paddle: None,
            exports: 0,
            star_answered: true,
        };
        Editor::new(40, 30, "", &settings, Duration::ZERO).unwrap().unwrap().scene().unwrap().into()
    }

    #[test]
    fn the_newest_order_wins_and_keeps_the_content_of_the_one_it_replaces() {
        let source = Arc::new(Image { width: 40, height: 30, pixels: [9, 8, 7, 255].repeat(40 * 30) });
        let (sender, painted) = mpsc::channel();
        let painter = Painter::new(source, move |done| sender.send(done).unwrap());
        let frame = Frame { enabled: true, background: Background::Preset { index: 0 }, padding: 10., radius: 4., shadow: false };
        let order = |serial, content| {
            let size = (60 + serial as u32, 50);
            Order { serial, size, work: Work::Frame { frame, content }, layers: Layers::new() }
        };
        painter.paint(order(1, Some(job())));
        painter.paint(order(2, None));
        let mut last = painted.recv_timeout(Duration::from_secs(20)).unwrap();
        let mut content = last.content.take();
        if last.serial == 1 {
            last = painted.recv_timeout(Duration::from_secs(20)).unwrap();
            content = content.or(last.content.take());
        }
        assert_eq!((last.serial, last.size), (2, (62, 50)));
        let content = content.unwrap().image;
        assert_eq!((content.width, content.height, content.pixels[0]), (40, 30, 9));
    }
}
