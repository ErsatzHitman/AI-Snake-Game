//! The two sounds, off by default (`sound on` in the settings). The core makes them and decides
//! their order and spacing; nothing is made or loaded before the first one plays.

use crate::{log, platform, store};
use enquadre_core::media::{self, Cue, FLUSH_LIMIT, Queue};
use std::{
    sync::{Condvar, LazyLock, Mutex, Once},
    time::Instant,
};

struct Worker {
    queue: Mutex<Option<Queue>>,
    changed: Condvar,
    started: Instant,
}

static WORKER: LazyLock<Worker> = LazyLock::new(|| Worker {
    queue: Mutex::new(log::answer(Queue::new())),
    changed: Condvar::new(),
    started: Instant::now(),
});

/// Plays `cue` if sounds are on. Returns at once.
pub fn play(cue: Cue) {
    if store::load().sound {
        play_now(cue);
    }
}

/// Plays `cue` whatever the settings say: the preview as the switch in Settings turns on.
pub fn play_now(cue: Cue) {
    static THREAD: Once = Once::new();
    THREAD.call_once(|| {
        std::thread::spawn(work);
    });
    if let Some(queue) = WORKER.queue.lock().unwrap().as_mut() {
        log::answer(queue.push(cue));
    }
    WORKER.changed.notify_all();
}

/// Lets queued sounds end before the process does.
pub fn flush() {
    if LazyLock::get(&WORKER).is_none() {
        return;
    }
    let busy = |queue: &mut Option<Queue>| queue.as_mut().is_some_and(|queue| !queue.is_idle().unwrap_or(true));
    let (mut queue, _) = WORKER.changed.wait_timeout_while(WORKER.queue.lock().unwrap(), FLUSH_LIMIT, busy).unwrap();
    let rest = queue.as_mut().and_then(|queue| queue.flush(WORKER.started.elapsed()).ok()).unwrap_or_default();
    drop(queue);
    std::thread::sleep(rest);
}

fn work() {
    let now = || WORKER.started.elapsed();
    loop {
        let mut queue = WORKER.queue.lock().unwrap();
        let (cue, wait) = loop {
            let next = queue.as_mut().and_then(|queue| log::answer(queue.next(now())));
            match next.flatten() {
                Some(next) => break next,
                None => queue = WORKER.changed.wait(queue).unwrap(),
            }
        };
        drop(queue);
        std::thread::sleep(wait);
        let span = log::span("sound.play");
        let started = now();
        let wav = log::answer(cue.wav()).unwrap_or_default();
        let playing = platform::play(&wav).unwrap_or_else(|error| {
            eprintln!("Could not play a sound: {error}");
            None
        });
        span.finish_with(|| if cue == Cue::Shutter { "shutter".into() } else { "done".into() });
        if let Some(queue) = WORKER.queue.lock().unwrap().as_mut() {
            log::answer(queue.finish(cue, started, now(), playing));
        }
        WORKER.changed.notify_all();
    }
}

/// How long a sound lasts.
pub fn duration(wav: &[u8]) -> std::time::Duration {
    log::answer(media::wav_duration(wav)).unwrap_or_default()
}
