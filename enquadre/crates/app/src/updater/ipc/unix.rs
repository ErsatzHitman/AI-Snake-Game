//! `tray.sock`, beside the settings or in a private folder where that path is too long.

use super::{super::config, Request, trouble};
use crate::{log, raw::Raw, store};
use enquadre_core::update::{self, Config, MAX_IPC_BYTES, Platform, Release, TrayDispatch, TraySight, tray_dispatch};
use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MOMENT: Option<Duration> = Some(Duration::from_secs(5));

pub struct Answer(UnixStream);

impl Answer {
    pub fn send(mut self, reply: &[u8]) {
        let _ = self.0.write_all(&[reply, b"\n"].concat());
    }
}

fn user() -> u32 {
    // SAFETY: it only reads the process's own id.
    unsafe { libc::geteuid() }
}

/// Whether only this user can open the folder.
fn is_private(folder: &Path) -> bool {
    fs::symlink_metadata(folder).is_ok_and(|data| data.is_dir() && data.uid() == user() && data.mode() & 0o077 == 0)
}

fn socket_path() -> Option<PathBuf> {
    socket_by(&store::file("tray.sock"), std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from), &std::env::temp_dir())
}

fn socket_by(preferred: &Path, runtime: Option<PathBuf>, temp: &Path) -> Option<PathBuf> {
    // Not every path is text.
    let raw = Raw::apart_from_os(&[preferred.as_os_str(), runtime.as_deref().unwrap_or(Path::new("")).as_os_str(), temp.as_os_str()])?;
    let text = |path: &Path| raw.os_text(path);
    let private = |folder: Option<PathBuf>| folder.filter(|folder| is_private(folder)).map(|folder| text(&folder)).unwrap_or_default();
    let own = temp.join(format!("enquadre-{}", user()));
    let ask = |own: &str| log::answer(update::tray_socket(&text(preferred), &private(runtime.clone()), own)).flatten();
    // Make a folder only when nothing else will do.
    ask("").or_else(|| {
        let _ = DirBuilder::new().mode(0o700).create(&own);
        ask(&private(Some(own)))
    })
    .map(|path| raw.path(path))
}

pub fn stop() {
    if let Some(path) = socket_path() {
        let _ = fs::remove_file(path);
    }
}

pub fn serve(take: Box<dyn Fn(Request) + Send>) {
    if let Ok(lock) = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(store::file("tray.lock"))
        && lock.try_lock().is_ok()
    {
        std::mem::forget(lock);
    }
    let Some(path) = socket_path() else { return };
    if let Err(error) = listen(&path, config().clone(), take) {
        eprintln!("Settings can't ask this tray for updates: {error}");
    }
}

fn listen(path: &Path, config: Config, take: Box<dyn Fn(Request) + Send>) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    // One that a crashed tray left.
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(MOMENT);
            let _ = stream.set_write_timeout(MOMENT);
            let mut line = Vec::new();
            let read = BufReader::new(&stream).take(MAX_IPC_BYTES as u64 + 1).read_until(b'\n', &mut line);
            let release = read.ok().and_then(|_| log::answer(config.read_socket_request(&line)).flatten());
            let answer = Answer(stream);
            match release {
                Some(release) => take(Request { release, answer }),
                None => answer.send(&log::answer(update::tray_reply(Err("Invalid update request."))).unwrap_or_default()),
            }
        }
    });
    Ok(())
}

pub fn ask(release: &Release) -> TrayDispatch {
    ask_at(socket_path().as_deref(), &store::file("tray.lock"), release)
}

fn is_held(lock: &Path) -> bool {
    File::open(lock).is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// Looks for the socket, which must be this user's alone.
fn look(path: Option<&Path>) -> Result<(TraySight, Option<UnixStream>), String> {
    let Some(path) = path else { return Ok((TraySight::NoSocket, None)) };
    let data = match fs::symlink_metadata(path) {
        Ok(data) => data,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((TraySight::NotYet, None)),
        Err(error) => return Err(format!("Could not inspect Enquadre tray socket: {error}")),
    };
    if !data.file_type().is_socket() || data.uid() != user() || data.mode() & 0o077 != 0 {
        return Ok((TraySight::Unsafe, None));
    }
    Ok(UnixStream::connect(path).map_or((TraySight::NotYet, None), |stream| (TraySight::Reached, Some(stream))))
}

fn ask_at(path: Option<&Path>, lock: &Path, release: &Release) -> TrayDispatch {
    let start = Instant::now();
    loop {
        // A socket proves nothing without the lock: it may be a dead tray's.
        let is_running = is_held(lock);
        let (sight, stream) = match if is_running { look(path) } else { Ok((TraySight::NotYet, None)) } {
            Ok(seen) => seen,
            Err(error) => return trouble(error),
        };
        match (tray_dispatch(is_running, sight, start.elapsed()), stream) {
            (Ok(TrayDispatch::Send), Some(stream)) => return send(stream, release),
            (Ok(TrayDispatch::Retry), _) => std::thread::sleep(Duration::from_millis(50)),
            (Ok(answer), _) => return answer,
            (Err(trap), _) => return trouble(trap),
        }
    }
}

fn send(mut stream: UnixStream, release: &Release) -> TrayDispatch {
    let _ = stream.set_write_timeout(MOMENT);
    let _ = stream.set_read_timeout(Some(super::super::ANSWER_LIMIT));
    let line = match release.socket_line() {
        Ok(line) => line,
        Err(trap) => return trouble(trap),
    };
    if stream.write_all(&line).is_err() {
        return trouble("Could not send the update request to the running Enquadre tray.");
    }
    let _ = stream.shutdown(Shutdown::Write);
    let mut reply = String::new();
    let read = BufReader::new(stream).take(MAX_IPC_BYTES as u64 + 1).read_line(&mut reply);
    update::read_tray_reply(Platform::current(), read.is_ok().then_some(&reply)).unwrap_or_else(trouble)
}

#[cfg(test)]
mod tests {
    use super::*;
    use enquadre_core::update::Version;
    use std::sync::mpsc;
    use tear_pbt::prelude::*;

    #[test]
    fn settings_and_the_tray_agree_on_who_updates() {
        let folder = tempfile::tempdir().unwrap();
        let (path, lock) = (folder.path().join("tray.sock"), folder.path().join("tray.lock"));
        let config = Config {
            manifest_url: "https://enquadre.example/latest.json".into(),
            releases_url: "https://enquadre.example/releases".into(),
            ..Config::default()
        };
        let release = Release {
            version: Version::parse("0.2.0").unwrap().unwrap(),
            url: "https://enquadre.example/releases/tag/v0.2.0".into(),
            manifest: None,
        };
        let ask = |path| ask_at(path, &lock, &release);
        let error = |answer| if let TrayDispatch::Error { error } = answer { error } else { panic!("{answer:?}") };

        // No tray: Settings may go ahead, even past a dead tray's socket.
        assert_eq!(ask(Some(&path)), TrayDispatch::NoTray);
        drop(UnixListener::bind(&path).unwrap());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(ask(Some(&path)), TrayDispatch::NoTray);

        // A tray that doesn't answer: Settings must not.
        let held = File::create(&lock).unwrap();
        held.try_lock().unwrap();
        assert!(error(ask(Some(&path))).contains("could not be reached"));
        assert!(error(ask(None)).contains("could not be reached"));

        let (requests, asked) = mpsc::channel();
        listen(&path, config, Box::new(move |request| requests.send(request).unwrap())).unwrap();
        for (result, answer) in [
            (Ok(()), TrayDispatch::Completed),
            (Err("An update is already in progress."), trouble("An update is already in progress.")),
        ] {
            std::thread::scope(|scope| {
                let asking = scope.spawn(|| ask(Some(&path)));
                let request = asked.recv().unwrap();
                assert_eq!(request.release, release);
                request.reply(result);
                assert_eq!(asking.join().unwrap(), answer);
            });
        }
        // A tray that ends without a word.
        std::thread::scope(|scope| {
            let asking = scope.spawn(|| ask(Some(&path)));
            drop(asked.recv().unwrap());
            assert_eq!(error(asking.join().unwrap()), "The Enquadre tray closed before finishing the update.");
        });
        // Nonsense is turned down without a request.
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(b"{}\n").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        assert!(reply.contains("Invalid update request.") && asked.try_recv().is_err(), "{reply}");

        // A socket others can reach is not trusted.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(error(ask(Some(&path))).contains("unexpected ownership or permissions"));
        // Closing it alone would leave the lock to a child that another test is starting.
        held.unlock().unwrap();
        assert_eq!(ask(Some(&path)), TrayDispatch::NoTray);
    }

    /// Broken requests, then several Settings windows at once: each that asks properly gets its own
    /// answer, and nothing else becomes a request.
    #[tear_pbt::test]
    fn a_tray_outlives_broken_requests() {
        let config = Config {
            manifest_url: "https://enquadre.example/latest.json".into(),
            releases_url: "https://enquadre.example/releases".into(),
            ..Config::default()
        };
        let release = |n: u64| Release {
            version: Version::parse(&format!("0.2.{n}")).unwrap().unwrap(),
            url: format!("https://enquadre.example/releases/tag/v0.2.{n}"),
            manifest: None,
        };
        let folder = tempfile::tempdir().unwrap();
        let (path, lock) = (folder.path().join("tray.sock"), folder.path().join("tray.lock"));
        let held = File::create(&lock).unwrap();
        held.try_lock().unwrap();
        // Answers with the number of the version: an error for an odd one.
        listen(
            &path,
            config,
            Box::new(|request| {
                std::thread::spawn(move || {
                    let n = request.release.url.rsplit('.').next().unwrap().to_owned();
                    let is_odd = n.ends_with(['1', '3', '5', '7', '9']);
                    request.reply(if is_odd { Err(&n) } else { Ok(()) });
                });
            }),
        )
        .unwrap();
        let good = release(2).socket_line().unwrap();
        let broken = gens::one_of(vec![
            gens::bytes(),
            gens::usize_range(0..=good.len() - 3).map(move |cut| good[..cut].to_vec()),
            gens::constant(vec![b' '; MAX_IPC_BYTES + 2]),
            gens::constant(b"{\"release\":null}\n".to_vec()),
        ]);
        let asks = gens::vec(gens::u64_range(0..=99), 1..=6);
        property(gens::tuple((gens::vec(gens::tuple((broken, bool::arbitrary())), 0..=4), asks)), |_cx, (broken, asks)| {
            for (bytes, stays) in broken {
                let mut stream = UnixStream::connect(&path).unwrap();
                let _ = stream.write_all(&bytes);
                if stays {
                    let _ = stream.shutdown(Shutdown::Write);
                    let mut reply = Vec::new();
                    // The tray hangs up on a request that is too long without reading all of it.
                    if stream.read_to_end(&mut reply).is_ok() {
                        prop_assert!(String::from_utf8_lossy(&reply).contains("Invalid update request."), "{bytes:?} got {reply:?}");
                    }
                }
            }
            std::thread::scope(|scope| {
                for n in asks {
                    let (path, lock, release) = (&path, &lock, release(n));
                    scope.spawn(move || {
                        let want = if n % 2 == 1 { trouble(n) } else { TrayDispatch::Completed };
                        assert_eq!(ask_at(Some(path), lock, &release), want);
                    });
                }
            });
        })
        .runs(60)
        .check();
    }

    /// Settings looks for a tray by trying its lock. That must not keep a tray from starting, and a tray
    /// that runs keeps a second one from it.
    #[tear_pbt::test]
    fn looking_for_a_tray_keeps_none_from_starting() {
        use crate::tray::single_instance;
        use std::sync::atomic::{AtomicBool, Ordering};
        property(gens::vec(gens::u64_range(0..=300), 1..=2), |_cx, pauses| {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("deep/tray.lock");
            let is_over = AtomicBool::new(false);
            std::thread::scope(|scope| {
                for pause in &pauses {
                    scope.spawn(|| {
                        while !is_over.load(Ordering::Relaxed) {
                            is_held(&path);
                            std::thread::sleep(Duration::from_micros(*pause));
                        }
                    });
                }
                let trays: Vec<_> = (0..200).map(|_| single_instance(&path, false).map(drop)).collect();
                is_over.store(true, Ordering::Relaxed);
                assert_eq!(trays.iter().filter(|tray| tray.is_none()).count(), 0, "trays that did not start");
            });
            let first = single_instance(&path, false).unwrap();
            prop_assert!(is_held(&path) && single_instance(&path, false).is_none());
            drop(first);
        })
        .runs(20)
        .check();
    }

    /// The socket's path fits, and it is in the app's folder or in one that is this user's alone, whatever
    /// bytes the folders have.
    #[tear_pbt::test]
    fn the_socket_is_in_a_folder_of_this_user() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let name = gens::vec(gens::constant_from([&b"me"[..], b"\xff", b"\xe9t\xe9", "é漢".as_bytes(), "\u{e0ff}".as_bytes(), &[b'x'; 20], &[b'x'; 40], &[b'x'; 60], &[b'x'; 75]]), 1..=3);
        // macOS has no names that aren't text.
        let name = name.map(|bits| if cfg!(target_os = "macos") { String::from_utf8_lossy(&bits.concat()).into_owned().into() } else { std::ffi::OsString::from_vec(bits.concat()) });
        let runtime = gens::option(gens::tuple((name.clone(), gens::constant_from([0o700, 0o755]))));
        let test = property(gens::tuple((name.clone(), runtime, name)), |cx, (app, runtime, temp)| {
            let folder = tempfile::Builder::new().prefix("t").rand_bytes(3).tempdir().unwrap();
            let make = |name: &std::ffi::OsStr, mode| {
                let path = folder.path().join(name);
                let _ = fs::create_dir(&path);
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
                path
            };
            let is_text = app.to_str().is_some() && temp.to_str().is_some();
            let (app, temp) = (make(&app, 0o755), make(&temp, 0o777));
            let runtime = runtime.map(|(name, mode)| make(&name, mode));
            let socket = socket_by(&app.join("tray.sock"), runtime.clone(), &temp);
            let Some(socket) = socket else {
                // Even the last one is too long.
                prop_assert!(temp.as_os_str().len() > 60, "none in {}", temp.display());
                return cx.collect("none");
            };
            cx.collect(if socket.parent() == Some(&app) { "beside the settings" } else { "elsewhere" });
            cx.collect(if is_text { "text" } else { "not text" });
            prop_assert!(socket.as_os_str().as_bytes().len() <= 95);
            prop_assert!(socket.parent() == Some(&app) || is_private(socket.parent().unwrap()), "{}", socket.display());
            prop_assert_eq!(socket_by(&app.join("tray.sock"), runtime, &temp).as_ref(), Some(&socket));
            prop_assert!(UnixListener::bind(&socket).is_ok(), "{}", socket.display());
        })
        .cover("beside the settings", 10.)
        .cover("elsewhere", 10.);
        let test = if cfg!(target_os = "macos") { test } else { test.cover("not text", 20.) };
        test.check();
    }

    /// Something is wrong with the folder or the lock file. The app starts all the same, unless one runs.
    #[tear_pbt::test]
    fn a_tray_starts_unless_one_runs() {
        use crate::tray::single_instance;
        let scene = gens::constant_from(["nothing yet", "left over", "a file for the folder", "a folder for the lock", "a link to nowhere", "another runs"]);
        property(scene, |cx, scene| {
            cx.collect(scene);
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("app/tray.lock");
            if scene == "a file for the folder" {
                fs::write(folder.path().join("app"), "").unwrap();
            } else if scene != "nothing yet" {
                fs::create_dir(folder.path().join("app")).unwrap();
            }
            match scene {
                "left over" => fs::write(&path, "").unwrap(),
                "a folder for the lock" => fs::create_dir(&path).unwrap(),
                "a link to nowhere" => std::os::unix::fs::symlink("/no/such/lock", &path).unwrap(),
                _ => {}
            }
            let other = (scene == "another runs").then(|| single_instance(&path, false).unwrap());
            prop_assert_eq!(single_instance(&path, false).is_some(), other.is_none());
        })
        .runs(30)
        .check();
    }

    /// What TEAR found: without a lock file the app ended without a word.
    #[test]
    fn a_tray_starts_without_a_lock_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(crate::tray::single_instance(&file.path().join("tray.lock"), false).is_some());
    }

    #[test]
    fn a_look_at_the_lock_does_not_stop_a_tray() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("tray.lock");
        let look = File::create(&path).unwrap();
        look.lock_shared().unwrap();
        let end = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(look);
        });
        assert!(crate::tray::single_instance(&path, false).is_some());
        end.join().unwrap();
    }
}
