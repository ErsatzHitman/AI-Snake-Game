//! The settings file: `settings.txt` in the app's folder, next to `settings.lock`. Several of the
//! app's processes write it, so a change is always read, merged and replaced under the lock, and a
//! reader sees the old file or the new one, never half of it.

#[cfg(unix)]
use crate::raw::Raw;
use crate::log;
use enquadre_core::config::{self, Places, Platform, Settings};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The folder of the settings, the locks and the debug log. `ENQUADRE_SETTINGS_DIR` moves it.
pub fn folder() -> PathBuf {
    if cfg!(test) {
        // Tests neither read nor write the settings of whoever runs them.
        return std::env::temp_dir().join(format!("enquadre-tests-{}", std::process::id()));
    }
    folder_by(|name| std::env::var_os(name), &std::env::temp_dir())
}

fn folder_by(var: impl Fn(&str) -> Option<OsString>, temp: &Path) -> PathBuf {
    let [settings_dir, local_app_data, xdg_config_home, home] = ["ENQUADRE_SETTINGS_DIR", "LOCALAPPDATA", "XDG_CONFIG_HOME", "HOME"].map(var);
    let ask = |text: &dyn Fn(&OsStr) -> String| {
        let var = |value: &Option<OsString>| value.as_deref().map(text);
        let places = Places {
            settings_dir: var(&settings_dir),
            local_app_data: var(&local_app_data),
            xdg_config_home: var(&xdg_config_home),
            home: var(&home),
            temp: text(temp.as_os_str()),
        };
        log::answer(config::app_folder(Platform::HOST, &places)).unwrap_or_else(|| temp.to_owned())
    };
    // Not every path is text.
    #[cfg(unix)]
    {
        let [settings, config, home] = [&settings_dir, &xdg_config_home, &home].map(|value| value.as_deref().unwrap_or_default());
        if let Some(raw) = Raw::apart_from_os(&[settings, config, home, temp.as_os_str()]) {
            return raw.path(ask(&|text| raw.os_text(text)));
        }
    }
    ask(&|text| text.to_string_lossy().into_owned())
}

/// A file of the app's own, such as `settings.txt`, `capture.lock` or `update.lock`.
pub fn file(name: &str) -> PathBuf {
    folder().join(name)
}

/// Where saves without a dialog go.
pub fn save_folder(settings: &Settings) -> PathBuf {
    save_folder_in(settings, &home())
}

fn save_folder_in(settings: &Settings, home: &Path) -> PathBuf {
    // Not every path is text.
    #[cfg(unix)]
    if let Some(raw) = Raw::apart_from_os(&[home.as_os_str(), settings.folder.as_deref().unwrap_or_default().as_ref()]) {
        return log::answer(settings.save_folder(Platform::HOST, Path::new(&raw.os_text(home)))).map_or_else(PathBuf::new, |folder| raw.path(folder));
    }
    log::answer(settings.save_folder(Platform::HOST, home)).unwrap_or_default()
}

fn home() -> PathBuf {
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
        Ok(bytes) => Ok(lines_of_text(&bytes, |_| None)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// The lines of a settings file. One that isn't text, by a hand with another encoding, says nothing: with
/// other characters it would name another folder or run another command. `stand_in` may put a line in its
/// place.
fn lines_of_text<'a>(bytes: &'a [u8], mut stand_in: impl FnMut(&'a [u8]) -> Option<String>) -> String {
    let lines = bytes.split(|&byte| byte == b'\n');
    let lines: Vec<_> = lines.filter_map(|line| std::str::from_utf8(line).map(String::from).ok().or_else(|| stand_in(line))).collect();
    lines.join("\n")
}

/// The lock file of `path`, not yet locked.
pub fn lock(path: &Path) -> io::Result<Locked> {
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
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(told(error)),
    };
    // Lines that aren't text come back as they were.
    let text = String::from_utf8_lossy(&bytes);
    let mark = (0..).map(|n| format!("unreadable-{n}-")).find(|mark| !text.contains(mark)).unwrap_or_default();
    let mut odd = Vec::new();
    let old = lines_of_text(&bytes, |line| {
        odd.push(line);
        Some(format!("{mark}{}", odd.len() - 1))
    });
    let new = change(&old)?;
    if new == old && path.exists() {
        return Ok(());
    }
    let odd = |line: &str| odd.get(line.strip_prefix(&mark)?.parse::<usize>().ok()?).copied();
    let new = new.split('\n').map(|line| odd(line).unwrap_or(line.as_bytes())).collect::<Vec<_>>().join(&b'\n');
    // Settings that are a link to a file elsewhere stay one, unless nothing can be written there.
    let end = through_links(path);
    if end != path && put(&end, &end.with_file_name(".enquadre-settings.tmp"), &new).is_ok() {
        return Ok(());
    }
    put(path, &path.with_extension("tmp"), &new).map_err(told)
}

/// The end of a chain of links, even if nothing is there yet, so that a save keeps every link.
pub fn through_links(path: &Path) -> PathBuf {
    let mut place = path.to_owned();
    // As many as Linux follows.
    for _ in 0..40 {
        let Ok(target) = fs::read_link(&place) else { return place };
        place = place.parent().unwrap_or(Path::new("")).join(target);
    }
    path.to_owned()
}

/// Writes another small file of the app beside the settings, whole and under their lock.
pub fn write_small(path: &Path, text: &str) -> io::Result<()> {
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let lock = lock(&folder.join("settings.txt"))?;
    lock.0.lock()?;
    put(path, &path.with_extension("tmp"), text.as_bytes())
}

/// Replaces `path` by way of `temp`, while holding the lock.
fn put(path: &Path, temp: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = temp.parent().ok_or(ErrorKind::InvalidInput)?;
    // Always the same name, so what a killed writer left goes with the next change. The lock keeps others off it.
    let _ = fs::remove_file(temp);
    let mut temp = tempfile::Builder::new().prefix(temp.file_name().unwrap_or_default()).rand_bytes(0).tempfile_in(folder)?;
    temp.write_all(bytes)?;
    replace(temp, path)
}

/// Puts a finished file in the place of `path`. Windows refuses that while another process reads or
/// replaces the old one, which takes a moment.
pub fn replace(mut file: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    let start = Instant::now();
    loop {
        let refused = match file.persist(path) {
            Ok(_) => return Ok(()),
            Err(refused) => refused,
        };
        let is_busy = cfg!(windows) && refused.error.kind() == ErrorKind::PermissionDenied && !path.is_dir();
        if !is_busy || start.elapsed() > Duration::from_secs(1) {
            return Err(refused.error);
        }
        file = refused.file;
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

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

    #[test]
    fn what_a_killed_writer_left_goes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.txt");
        fs::write(folder.path().join("settings.tmp"), "half a fi").unwrap();
        write(&path, |_| Ok("sound off\n".into())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "sound off\n");
        assert!(!folder.path().join("settings.tmp").exists());
    }

    /// Not a test by itself: `writers_in_other_processes` runs it as another process of the app.
    #[test]
    fn a_writer() {
        let (Some(path), Ok(count)) = (std::env::var_os("TEST_WRITER"), std::env::var("TEST_COUNT")) else { return };
        for _ in 0..count.parse().unwrap() {
            write(Path::new(&path), |text| config::merge(text, |settings| settings.exports += 1).map_err(|trap| trap.to_string())?).unwrap();
            println!("\nwrote");
        }
    }

    /// Several processes change the file, and any of them may be killed: no change that was made is
    /// lost, and a reader never sees half a file.
    #[tear_pbt::test]
    fn writers_in_other_processes() {
        use std::process::{Command, Stdio};
        // On a busy computer a kill nearly always comes too early.
        let kill = gens::frequency([(1, gens::constant(None)), (1, gens::u64_range(5..=60).map(Some))]);
        let writers = gens::vec(gens::tuple((gens::u32_range(1..=20), kill)), 1..=4);
        property(writers, |cx, writers| {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("settings.txt");
            fs::write(&path, "newer yes\nexports 7\n").unwrap();
            let start = |count: u32| {
                Command::new(std::env::current_exe().unwrap())
                    .args(["store::tests::a_writer", "--exact", "--nocapture"])
                    .env("TEST_WRITER", &path)
                    .env("TEST_COUNT", count.to_string())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap()
            };
            let children: Vec<_> = writers.iter().map(|(count, kill)| (start(*count), *kill)).collect();
            let killers: Vec<_> = children
                .into_iter()
                .map(|(mut child, kill)| {
                    std::thread::spawn(move || {
                        if let Some(after) = kill {
                            std::thread::sleep(std::time::Duration::from_millis(after));
                            let _ = child.kill();
                        }
                        let out = child.wait_with_output().unwrap();
                        (String::from_utf8_lossy(&out.stdout).matches("wrote").count() as u32, kill.is_some())
                    })
                })
                .collect();
            let mut last = 7;
            while !killers.iter().all(|killer| killer.is_finished()) {
                let seen = config::parse(&read(&path).unwrap()).unwrap();
                assert!(seen.exports >= last && seen.other == ["newer yes"], "{seen:?} after {last}");
                last = seen.exports;
            }
            let ends: Vec<_> = killers.into_iter().map(|killer| killer.join().unwrap()).collect();
            let told: u32 = ends.iter().map(|(count, _)| count).sum();
            let killed = ends.iter().filter(|(_, killed)| *killed).count() as u32;
            cx.collect(if ends.iter().zip(&writers).any(|((told, _), (count, _))| told < count) { "cut short" } else { "whole" });
            for ((told, killed), (count, _)) in ends.iter().zip(&writers) {
                assert!(*killed || told == count);
            }
            // One that was killed may have written without getting to say so.
            let exports = config::parse(&read(&path).unwrap()).unwrap().exports;
            prop_assert!((7 + told..=7 + told + killed).contains(&exports), "{exports} after {ends:?}");
            // And nothing keeps the next one from writing.
            write(&path, |text| config::merge(text, |settings| settings.exports = 1).unwrap()).unwrap();
            let mut names: Vec<_> = fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            names.sort();
            prop_assert_eq!(names, ["settings.lock", "settings.txt"]);
        })
        .cover("whole", 5.)
        .runs(15)
        .check();
    }

    #[derive(Clone, Debug)]
    enum Step {
        Change(u8, String),
        Refuse,
        Damage(Vec<u8>),
        Delete,
        /// The file can't be read: a folder is in its place.
        Block,
    }

    /// The file against plain values in memory.
    #[tear_pbt::test]
    fn the_file_holds_what_was_changed() {
        let text = gens::one_of(vec![gens::string(), gens::constant_from(["/tmp/a b", "", " x ", "é漢👩‍👩‍👧", "a\nsound off", "a\rb", "#"].map(String::from))]);
        let step = gens::frequency([
            (8, gens::tuple((gens::u8_range(0..=5), text)).map(|(kind, text)| Step::Change(kind, text))),
            (1, gens::constant(Step::Refuse)),
            (1, gens::bytes().map(Step::Damage)),
            (1, gens::constant(Step::Delete)),
            (1, gens::constant(Step::Block)),
        ]);
        property(gens::vec(step, 1..=10), |_cx, steps| {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("deep/settings.txt");
            let load = || config::parse(&read(&path).unwrap()).unwrap();
            for step in steps {
                let before = read(&path).unwrap();
                match step {
                    Step::Change(kind, text) => {
                        let change = |settings: &mut Settings| match kind {
                            0 => settings.folder = Some(text.clone()),
                            1 => settings.after = Some(text.clone()),
                            2 => settings.sound = !settings.sound,
                            3 => settings.exports = settings.exports.wrapping_add(text.len() as u32),
                            4 => settings.quality = text.len() as u8 % 101,
                            _ => settings.last_save = Some(text.clone()),
                        };
                        let mut want = load();
                        change(&mut want);
                        write(&path, |text| config::merge(text, change).unwrap()).unwrap();
                        let got = load();
                        // How a value with line breaks or spaces is kept is the core's to test.
                        if !text.contains(char::is_control) && text.trim() == text && !text.is_empty() {
                            prop_assert_eq!(&got, &config::parse(&config::file_text(&want).unwrap().unwrap()).unwrap());
                        }
                        // The same again changes nothing.
                        write(&path, |text| config::merge(text, |_| ()).unwrap()).unwrap();
                        prop_assert_eq!(load(), got);
                    }
                    Step::Refuse => {
                        prop_assert!(write(&path, |_| Err("no".into())).is_err());
                        prop_assert_eq!(read(&path).unwrap(), before);
                    }
                    Step::Damage(bytes) => {
                        fs::create_dir_all(path.parent().unwrap()).unwrap();
                        fs::write(&path, bytes).unwrap();
                    }
                    Step::Delete => drop(fs::remove_file(&path)),
                    Step::Block => {
                        let _ = fs::remove_file(&path);
                        fs::create_dir_all(&path).unwrap();
                        prop_assert!(read(&path).is_err());
                        prop_assert!(write(&path, |text| Ok(format!("{text}x"))).is_err());
                        fs::remove_dir(&path).unwrap();
                    }
                }
            }
            let names = fs::read_dir(path.parent().unwrap()).map_or(0, |entries| entries.filter(|entry| !["settings.txt", "settings.lock"].contains(&entry.as_ref().unwrap().file_name().to_str().unwrap())).count());
            prop_assert_eq!(names, 0);
        })
        .runs(80)
        .check();
    }

    /// Settings kept elsewhere, by a link, stay there: a change goes through the link. Only when nothing can
    /// be written there, a file takes the place of the link.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn linked_settings_stay_linked() {
        let place = gens::constant_from(["there", "no file yet", "no folder"]);
        property(gens::tuple((place, gens::u32_range(1..=4))), |cx, (place, changes)| {
            cx.collect(place);
            let folder = tempfile::tempdir().unwrap();
            let (home, other) = (folder.path().join("app"), folder.path().join("dotfiles"));
            fs::create_dir(&home).unwrap();
            if place != "no folder" {
                fs::create_dir(&other).unwrap();
            }
            let (path, file) = (home.join("settings.txt"), other.join("enquadre.txt"));
            if place == "there" {
                fs::write(&file, "exports 0\nmine\n").unwrap();
            }
            std::os::unix::fs::symlink("../dotfiles/enquadre.txt", &path).unwrap();
            for _ in 0..changes {
                write(&path, |text| config::merge(text, |settings| settings.exports += 1).unwrap()).unwrap();
            }
            prop_assert_eq!(config::parse(&read(&path).unwrap()).unwrap().exports, changes);
            prop_assert_eq!(path.is_symlink(), place != "no folder", "whether the link is there");
            let names = |folder: &Path| fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<std::collections::BTreeSet<_>>();
            if place != "no folder" {
                prop_assert_eq!(names(&other), ["enquadre.txt".to_owned()].into());
            }
            prop_assert_eq!(names(&home), ["settings.lock".to_owned(), "settings.txt".to_owned()].into());
        })
        .check();
    }

    /// What a hand or another program put beside the settings stays as it is, byte by byte: lines that aren't
    /// text, and files next to where a link leads.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn a_change_touches_nothing_else() {
        let line = gens::constant_from([&b"mine yes"[..], b"# caf\xe9", b"note \xff\xfe", b"note \xc3", "note é漢👩‍👩‍👧".as_bytes(), "note \u{e0e9}\u{e100}".as_bytes(), b"note a\tb"]);
        let files = gens::vec(gens::constant_from(["enquadre.tmp", ".enquadre", "enquadre.txt~", "settings.tmp", "enquadre.lock"]), 0..=3);
        property(gens::tuple((gens::vec(line, 0..=5), files, bool::arbitrary(), gens::u32_range(1..=3))), |cx, (lines, files, is_linked, changes)| {
            let is_text = lines.iter().all(|line| std::str::from_utf8(line).is_ok());
            cx.collect(if is_text { "text" } else { "not text" });
            let folder = tempfile::tempdir().unwrap();
            let (home, other) = (folder.path().join("app"), folder.path().join("dotfiles"));
            fs::create_dir(&home).unwrap();
            fs::create_dir(&other).unwrap();
            for name in &files {
                fs::write(other.join(name), "mine").unwrap();
            }
            let path = home.join("settings.txt");
            let place = if is_linked { other.join("enquadre.txt") } else { path.clone() };
            fs::write(&place, lines.join(&b'\n')).unwrap();
            if is_linked {
                std::os::unix::fs::symlink(&place, &path).unwrap();
            }
            for _ in 0..changes {
                write(&path, |text| config::merge(text, |settings| settings.exports += 1).unwrap()).unwrap();
            }
            let bytes = fs::read(&place).unwrap();
            prop_assert_eq!(config::parse(&String::from_utf8_lossy(&bytes)).unwrap().exports, changes);
            let now: Vec<&[u8]> = bytes.split(|byte| *byte == b'\n').collect();
            for line in lines {
                prop_assert!(now.contains(&line), "{:?} is gone from {:?}", String::from_utf8_lossy(line), String::from_utf8_lossy(&bytes));
            }
            for name in files {
                prop_assert_eq!(fs::read_to_string(other.join(name)).ok().as_deref(), Some("mine"), "{name}");
            }
        })
        .cover("not text", 20.)
        .check();
    }

    /// A line that isn't text says nothing: with other characters for its odd bytes it would name another
    /// folder or run another command.
    #[tear_pbt::test]
    fn a_line_that_is_not_text_says_nothing() {
        let line = gens::constant_from([
            &b"folder /tmp/caf\xe9"[..], b"folder /tmp/shots", "folder /tmp/caf\u{e9}".as_bytes(), b"folder \xff", b"after scp {file} me:caf\xe9", b"after ls {file}", b"last-save /tmp/\xff.png", b"last-save /tmp/a.png",
            b"sound off", b"exports 3", b"mine \xc3", b"",
        ]);
        let file = tempfile::NamedTempFile::new().unwrap();
        property(gens::vec(line, 0..=6), |cx, lines| {
            let good: Vec<&str> = lines.iter().filter_map(|line| std::str::from_utf8(line).ok()).collect();
            cx.collect(if good.len() == lines.len() { "text" } else { "not text" });
            fs::write(file.path(), lines.join(&b'\n')).unwrap();
            prop_assert_eq!(config::parse(&read(file.path()).unwrap()).unwrap(), config::parse(&good.join("\n")).unwrap());
        })
        .cover("not text", 20.)
        .check();
    }

    /// What TEAR found: a folder that isn't text counted as one with another name, and a new value with
    /// characters that stood in for odd bytes was damaged.
    #[test]
    fn a_folder_that_is_not_text_is_none() {
        // Windows replaces no file that is open.
        let file = tempfile::NamedTempFile::new().unwrap().into_temp_path();
        fs::write(&file, b"folder /tmp/caf\xe9\n").unwrap();
        let load = || config::parse(&read(&file).unwrap()).unwrap();
        assert_eq!(load().folder, None);
        write(&file, |text| config::merge(text, |settings| settings.after = Some("\u{e000}".into())).unwrap()).unwrap();
        assert_eq!((load().folder, load().after), (None, Some("\u{e000}".into())));
        assert!(fs::read(&file).unwrap().starts_with(b"folder /tmp/caf\xe9\n") || fs::read(&file).unwrap().ends_with(b"\nfolder /tmp/caf\xe9\n"));
    }

    /// The folder is where the variables say, whatever bytes they hold.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn the_folder_is_the_one_that_was_named() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let bits = gens::constant_from([&b"/"[..], b"/home/me", b"\xff", b"\xe9t\xe9", "é漢👩‍👩‍👧".as_bytes(), "\u{e0ff}".as_bytes(), b" ", b"."]);
        let value = gens::vec(bits, 0..=3).map(|bits| OsString::from_vec(bits.concat()));
        let value = gens::option(value);
        property(gens::tuple((value.clone(), value.clone(), value)), |cx, (named, config, home)| {
            let is_text = [&named, &config, &home].into_iter().flatten().all(|value| value.to_str().is_some());
            cx.collect(if is_text { "text" } else { "not text" });
            let temp = Path::new("/tmp/x");
            let var = |name: &str| match name {
                "ENQUADRE_SETTINGS_DIR" => named.clone(),
                "XDG_CONFIG_HOME" => config.clone(),
                "HOME" => home.clone(),
                _ => None,
            };
            let absolute = |value: &Option<OsString>| value.clone().map(PathBuf::from).filter(|path| path.is_absolute());
            let mac = cfg!(target_os = "macos");
            let below = |home: PathBuf| home.join(if mac { "Library/Application Support" } else { ".config" });
            let base = absolute(&config).filter(|_| !mac).or(absolute(&home).map(below)).unwrap_or(temp.to_owned());
            let want = named.clone().filter(|named| !named.is_empty()).map_or(base.join("Enquadre"), PathBuf::from);
            let got = folder_by(var, temp);
            prop_assert_eq!(got.components().collect::<PathBuf>().as_os_str().as_bytes(), want.components().collect::<PathBuf>().as_os_str().as_bytes());
        })
        .cover("not text", 20.)
        .check();
    }

    /// What TEAR found: a comment in another encoding was spoiled, a neighbour of the linked file deleted,
    /// and a folder that isn't text replaced by one with another name.
    #[cfg(unix)]
    #[test]
    fn a_change_spoils_no_comment_and_no_neighbour() {
        use std::os::unix::ffi::OsStringExt;
        let folder = tempfile::tempdir().unwrap();
        let place = |name: &str| folder.path().join(name);
        fs::create_dir(place("dotfiles")).unwrap();
        fs::write(place("dotfiles/enquadre.txt"), b"# caf\xe9\n").unwrap();
        fs::write(place("dotfiles/enquadre.tmp"), "mine").unwrap();
        std::os::unix::fs::symlink("dotfiles/enquadre.txt", place("settings.txt")).unwrap();
        write(&place("settings.txt"), |text| config::merge(text, |settings| settings.exports = 3).unwrap()).unwrap();
        assert!(fs::read(place("dotfiles/enquadre.txt")).unwrap().windows(7).any(|bytes| bytes == b"# caf\xe9\n"));
        assert_eq!(fs::read_to_string(place("dotfiles/enquadre.tmp")).unwrap(), "mine");
        let named = OsString::from_vec(b"/tmp/\xff".to_vec());
        let mut settings = Settings { folder: Some("/shots".into()), ask_save: true, ..Settings::default() };
        settings.record_saved(Platform::HOST, &Path::new(&named).join("shot.png")).unwrap();
        assert_eq!((settings.folder.as_deref(), settings.last_save), (Some("/shots"), None));
        assert!(save_folder_in(&Settings::default(), Path::new(&named)).starts_with(&named));
        assert_eq!(folder_by(|name| (name == "ENQUADRE_SETTINGS_DIR").then(|| named.clone()), Path::new("/tmp")), PathBuf::from(&named));
    }

    /// Saves go below the home folder whatever bytes that has, and after a save in a folder that settings
    /// can't hold the next one doesn't go to a folder with nearly the same name.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn a_save_folder_is_a_folder_that_was_named() {
        use std::os::unix::ffi::OsStringExt;
        let bits = gens::constant_from([&b"me"[..], b"\xff", b"\xe9t\xe9", b"/", "é漢👩‍👩‍👧".as_bytes(), "\u{e0ff}".as_bytes(), b" "]);
        let path = gens::vec(bits, 1..=3).map(|bits| PathBuf::from("/x").join(OsString::from_vec([b"y", &bits.concat()[..], b"z"].concat())));
        let named = gens::constant_from([None, Some("~"), Some("~/shots \u{e0ff}"), Some("/shots")]);
        property(gens::tuple((path.clone(), path, named)), |cx, (home, saved, named)| {
            cx.collect(if home.to_str().is_some() && saved.to_str().is_some() { "text" } else { "not text" });
            let mut settings = Settings { folder: named.map(String::from), ask_save: true, ..Settings::default() };
            let plain = save_folder_in(&settings, Path::new("/home/me"));
            let want = plain.strip_prefix("/home/me").map_or(plain.clone(), |below| home.join(below));
            prop_assert_eq!(save_folder_in(&settings, &home).components().collect::<PathBuf>(), want.components().collect::<PathBuf>());
            settings.record_saved(Platform::HOST, &saved.join("shot.png")).unwrap();
            let next = save_folder_in(&settings, &home);
            prop_assert!(next == saved || next.components().eq(want.components()), "{} after {}", next.display(), saved.display());
        })
        .cover("not text", 20.)
        .check();
    }

    #[cfg(unix)]
    #[test]
    fn a_change_keeps_the_link_to_the_settings() {
        let folder = tempfile::tempdir().unwrap();
        let (path, file) = (folder.path().join("settings.txt"), folder.path().join("mine.txt"));
        fs::write(&file, "").unwrap();
        std::os::unix::fs::symlink("mine.txt", &path).unwrap();
        write(&path, |text| config::merge(text, |settings| settings.exports = 3).unwrap()).unwrap();
        assert!(path.is_symlink());
        assert_eq!(config::parse(&fs::read_to_string(&file).unwrap()).unwrap().exports, 3);
    }
}
