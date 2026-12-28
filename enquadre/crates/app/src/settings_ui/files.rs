//! Where the window's settings are kept, and the order they are written in.

use crate::{output, store};
use enquadre_core::config::{self, Settings};
use std::{
    cell::Cell,
    collections::VecDeque,
    sync::{Mutex, PoisonError},
};

type Edit = Box<dyn Fn(&mut Settings) + Send>;
type Change = Box<dyn Fn(&Settings) -> Result<Settings, String> + Send>;

/// The settings file, or a stand-in for tests and pictures.
pub trait Files: Send + Sync {
    fn load(&self) -> Settings;
    fn update(&self, edit: Edit) -> Result<(), String>;
    /// A change that can refuse, on the settings as they are in the file.
    fn try_update(&self, change: Change) -> Result<(), Trouble>;
}

pub enum Trouble {
    Refused(String),
    Failed(String),
}

pub struct Disk;

impl Files for Disk {
    fn load(&self) -> Settings {
        store::load()
    }

    fn update(&self, edit: Edit) -> Result<(), String> {
        store::update(edit)
    }

    fn try_update(&self, change: Change) -> Result<(), Trouble> {
        let refused = Cell::new(false);
        let result = store::try_update(|settings| change(settings).inspect_err(|_| refused.set(true)));
        result.map_err(if refused.get() { Trouble::Refused } else { Trouble::Failed })
    }
}

/// The text of a settings file that is never written.
#[derive(Default)]
pub struct Memory(pub Mutex<String>);

impl Files for Memory {
    fn load(&self) -> Settings {
        config::parse(&self.0.lock().unwrap()).unwrap()
    }

    fn update(&self, edit: Edit) -> Result<(), String> {
        let mut text = self.0.lock().unwrap();
        *text = config::merge(&text, edit).unwrap()?;
        Ok(())
    }

    fn try_update(&self, change: Change) -> Result<(), Trouble> {
        let mut text = self.0.lock().unwrap();
        let settings = change(&config::parse(&text).unwrap()).map_err(Trouble::Refused)?;
        *text = config::file_text(&settings).unwrap().map_err(Trouble::Failed)?;
        Ok(())
    }
}

/// Runs `work` on another thread, after all that was given before it. The process waits for it at its end.
pub fn in_order(work: impl FnOnce() + Send + 'static) {
    static QUEUE: Mutex<VecDeque<Box<dyn FnOnce() + Send>>> = Mutex::new(VecDeque::new());
    static TURN: Mutex<()> = Mutex::new(());
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).push_back(Box::new(work));
    output::start(|| {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let work = QUEUE.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
        if let Some(work) = work {
            work();
        }
    });
}
