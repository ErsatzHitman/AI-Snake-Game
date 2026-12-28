//! The settings file: `settings.txt` in the app's folder, next to `settings.lock`. Several of the
//! app's processes write it, so a change is always read, merged and replaced under the lock, and a
//! reader sees the old file or the new one, never half of it.

use crate::log;
use enquadre_core::config::{self, Places, Platform, Settings};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

/// The folder of the settings, the locks and the debug log. `ENQUADRE_SETTINGS_DIR` moves it.
pub fn folder() -> PathBuf {
    if cfg!(test) {
        // Tests neither read nor write the settings of whoever runs them.
        return std::env::temp_dir().join(format!("enquadre-tests-{}", std::process::id()));
    }
    let var = |name| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
    let places = Places {
        settings_dir: var("ENQUADRE_SETTINGS_DIR"),
        local_app_data: var("LOCALAPPDATA"),
        xdg_config_home: var("XDG_CONFIG_HOME"),
        home: var("HOME"),
        temp: std::env::temp_dir().to_string_lossy().into_owned(),
    };
    log::answer(config::app_folder(Platform::HOST, &places)).unwrap_or_else(std::env::temp_dir)
}

/// A file of the app's own, such as `settings.txt`, `capture.lock` or `update.lock`.
pub fn file(name: &str) -> PathBuf {
    folder().join(name)
}

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// The saved settings; the defaults without a file. Quick enough for the UI thread: the file is a
/// few hundred bytes. Read it again rather than keeping it, because other processes change it.
pub fn load() -> Settings {
    let _span = log::slow_span("settings.load");
    read(&file("settings.txt")).ok().and_then(|text| log::answer(config::parse(&text))).unwrap_or_default()
}

/// Changes the saved settings, on the file as it is now. Blocks on other processes' changes.
pub fn update(change: impl FnOnce(&mut Settings)) -> Result<(), String> {
    write(&file("settings.txt"), |text| config::merge(text, change).map_err(|trap| trap.to_string())?)
}

/// [`update`] with a change that can refuse, such as the core's shortcut checks.
pub fn try_update(change: impl FnOnce(&Settings) -> Result<Settings, String>) -> Result<(), String> {
    write(&file("settings.txt"), |text| {
        let settings = config::parse(text).map_err(|trap| trap.to_string())?;
        config::file_text(&change(&settings)?).map_err(|trap| trap.to_string())?
    })
}

/// A locked file that lets go when it is dropped. Closing it alone would not do: a child of this process
/// that is between `fork` and `exec` still has the file open, and with it the lock.
pub struct Locked(pub File);

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn read(path: &Path) -> io::Result<String> {
    // Windows can't replace a file that is open, so readers keep writers waiting there.
    #[cfg(windows)]
    let _lock = lock(path).and_then(|lock| lock.0.lock_shared().map(|()| lock));
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn lock(path: &Path) -> io::Result<Locked> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path.with_extension("lock")).map(Locked)
}

fn write(path: &Path, change: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
    let _span = log::slow_span("settings.save");
    let told = |error: io::Error| error.to_string();
    let folder = path.parent().ok_or("no settings folder")?;
    fs::create_dir_all(folder).map_err(told)?;
    let lock = lock(path).map_err(told)?;
    lock.0.lock().map_err(told)?;
    // A file that is there but can't be read must not be replaced by the defaults.
    let old = match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(told(error)),
    };
    let new = change(&old)?;
    if new == old && path.exists() {
        return Ok(());
    }
    let mut temp = tempfile::NamedTempFile::new_in(folder).map_err(told)?;
    temp.write_all(new.as_bytes()).map_err(told)?;
    temp.persist(path).map_err(|error| told(error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_from_many_writers_all_survive() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep/settings.txt");
        let count = |change: &mut Settings| change.exports += 1;
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..25 {
                        write(&path, |text| config::merge(text, count).unwrap()).unwrap();
                        config::parse(&read(&path).unwrap()).unwrap();
                    }
                });
            }
        });
        assert_eq!(config::parse(&read(&path).unwrap()).unwrap().exports, 100);
        let mut names: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["settings.lock", "settings.txt"]);
    }

    /// While another thread starts a program, its child holds every open file until it runs that program.
    #[cfg(unix)]
    #[test]
    fn a_dropped_lock_is_free_while_a_child_starts() {
        use std::os::unix::process::CommandExt;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.lock");
        let held = lock(&path).unwrap();
        held.0.lock().unwrap();
        let (mut forked, fork) = io::pipe().unwrap();
        let starting = std::thread::spawn(move || {
            let mut command = std::process::Command::new("true");
            // SAFETY: only system calls between `fork` and `exec`.
            unsafe {
                command.pre_exec(move || {
                    (&fork).write_all(b"x")?;
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    Ok(())
                });
            }
            command.status().unwrap();
        });
        io::Read::read_exact(&mut forked, &mut [0]).unwrap();
        drop(held);
        assert!(lock(&path).unwrap().0.try_lock().is_ok());
        assert!(!starting.is_finished());
        starting.join().unwrap();
    }

    #[test]
    fn a_refused_or_impossible_change_leaves_the_file_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.txt");
        assert_eq!(read(&path).unwrap(), "");
        fs::write(&path, b"sound on\nfolder /tmp/\xff\n").unwrap();
        assert_eq!(write(&path, |_| Err("taken".into())), Err("taken".into()));
        assert_eq!(fs::read(&path).unwrap(), b"sound on\nfolder /tmp/\xff\n");
        assert!(config::parse(&read(&path).unwrap()).unwrap().sound);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(write(&path, |text| Ok(text.into())).is_err());
    }
}
