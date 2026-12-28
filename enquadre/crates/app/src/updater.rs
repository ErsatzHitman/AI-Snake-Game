//! Release checks and in-place updates. The core decides; this does what it asks: requests through the
//! system's own HTTPS (WinHTTP, else `curl`), files, programs and the talk between Settings and the tray.
//!
//! Without the addresses of `site::updates` nothing here goes anywhere, and `is_on` says so. Everything
//! that isn't said to be quick blocks: call it on a worker thread.
//!
//! What the tray does with it:
//! 1. At the start, once it holds `tray.lock`: [`clean_up`], [`serve`] and [`check_in_background`].
//! 2. For an update, from its menu or from [`serve`]: [`install`], take its icon away, [`Installed::launch`],
//!    answer the request, [`stop_serving`], then exit through `output::finish`.

use crate::{log, output, platform, site, store};
use enquadre_core::update::{
    self, Checker, Config, InstallContext, InstallInfo, InstallMethod, Installer, Launch, POLL_INTERVAL, Platform, Poll, Release, STARTUP_DELAY, Site, Version,
};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

mod ipc;
mod net;
mod steps;

pub use ipc::{Request, ask_tray, serve, stop_serving};
pub use net::has_transport;
use steps::Lock;

fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(site::updates)
}

/// Whether this build knows where updates come from. Quick.
pub fn is_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| log::answer(config().is_enabled()).unwrap_or(false))
}

/// Whether this copy looks for updates by itself: they are configured, and no package manager brings
/// them. The tray shows its update item if so. Quick.
pub fn checks() -> bool {
    is_on() && !install_info().is_managed
}

/// How this copy was installed, found once. Quick.
pub fn install_info() -> &'static InstallInfo {
    static INFO: OnceLock<InstallInfo> = OnceLock::new();
    INFO.get_or_init(|| {
        let cask = cfg!(target_os = "macos") && {
            let probes = log::answer(update::cask_probes(&var("HOMEBREW_PREFIX"), site::VERSION)).unwrap_or_default();
            probes.iter().any(|probe| Path::new(&probe.dir).is_dir() && !Path::new(&probe.app).exists())
        };
        // As the path of the executable is, without links.
        let folder = |name| Path::new(&var(name)).canonicalize().map_or_else(|_| var(name), |folder| text(&folder));
        let found = InstallContext {
            flatpak_id: var("FLATPAK_ID"),
            snap: folder("SNAP"),
            appimage: var("APPIMAGE"),
            appdir: folder("APPDIR"),
            scoop: var("SCOOP"),
            scoop_global: var("SCOOP_GLOBAL"),
            home: var("HOME"),
            homebrew_cask_present: cask,
        };
        let exe = platform::executable().map(|exe| exe.canonicalize().unwrap_or(exe)).unwrap_or_default();
        log::answer(update::install_info(Platform::current(), &exe.to_string_lossy(), &found)).unwrap_or(InstallInfo {
            method: InstallMethod::DistroPackage,
            is_managed: true,
            manager_name: None,
            upgrade_command: None,
        })
    })
}

/// An environment variable, empty if unset.
fn var(name: &str) -> String {
    env::var_os(name).map(|value| value.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The AppImage this copy runs from. The variable alone doesn't tell: a terminal that is an AppImage hands
/// its own to all it starts. Quick.
pub fn appimage() -> Option<String> {
    (install_info().method == InstallMethod::AppImage).then(|| var("APPIMAGE"))
}

/// The id of the Flatpak this copy is in, as [`appimage`].
#[cfg(target_os = "linux")]
pub fn flatpak() -> Option<String> {
    (install_info().method == InstallMethod::Flatpak).then(|| var("FLATPAK_ID")).filter(|id| !id.is_empty())
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn agent() -> String {
    format!("{}/{}", site::NAME, site::VERSION)
}

fn current() -> Result<Version, String> {
    let version = Version::parse(site::VERSION).map_err(|trap| trap.to_string())?;
    version.ok_or_else(|| "This build has no valid version.".to_owned())
}

fn this_copy() -> Site {
    let exe = platform::executable().unwrap_or_default();
    Site {
        platform: Platform::current(),
        cpu: env::consts::ARCH.into(),
        method: install_info().method,
        has_uninstaller: exe.parent().is_some_and(|folder| folder.join("Uninstall.exe").is_file()),
        exe: text(&exe),
        appimage: appimage().unwrap_or_default(),
        updates_dir: text(&updates_folder()),
        system_root: var("SystemRoot"),
        home: var("HOME"),
        temp_dir: text(&env::temp_dir()),
        agent: agent(),
        pid: std::process::id(),
    }
}

fn updates_folder() -> PathBuf {
    store::file("updates")
}

// ---- Checks

/// The `update-check` file: when the last check was, so any process starting later knows.
fn read_last_check() -> String {
    fs::read_to_string(store::file("update-check")).unwrap_or_default()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn write_last_check(file: &Path, secs: u64) -> io::Result<()> {
    store::write_small(file, &format!("{secs}\n"))
}

/// Asks the server for a newer release. `None` when this is the newest.
pub fn check() -> Result<Option<Release>, String> {
    let span = log::span("update.check");
    let result = (|| {
        let request = config().manifest_request(Platform::current(), &agent()).map_err(|trap| trap.to_string())?;
        let manifest = net::manifest(&request.ok_or("Updates are not set up in this build.")?)?;
        let release = config().evaluate(&current()?, &manifest).map_err(|error| error.to_string())?;
        let _ = write_last_check(&store::file("update-check"), now());
        Ok(release)
    })();
    span.finish_with(|| format!("ok={}", result.is_ok()));
    result
}

/// Whether [`install`] can put `release` in this copy's place. If not, offer its page. Quick.
pub fn can_install(release: &Release) -> bool {
    has_transport() && log::answer(release.can_install(config(), &this_copy())).unwrap_or(false)
}

/// Checks once a day for as long as the process runs, if the settings allow it, and hands each newer
/// release to `found` once. Returns at once.
pub fn check_in_background(found: impl Fn(Release) + Send + 'static) {
    if !log::answer(config().checks_in_background(install_info().method)).unwrap_or(false) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(STARTUP_DELAY);
        let Some(mut checker) = log::answer(Checker::new(&read_last_check())) else { return };
        loop {
            let now = now();
            let poll = checker.poll(has_transport(), store::load().check_updates, &read_last_check(), now);
            match log::answer(poll).unwrap_or(Poll::Sleep) {
                Poll::Sleep => {}
                Poll::LogMissingTransport => eprintln!("Update checks require curl; waiting until curl is available."),
                Poll::Check => {
                    // Before the request, so failures wait a day too.
                    let _ = write_last_check(&store::file("update-check"), now);
                    if let Ok(Some(release)) = check()
                        && log::answer(checker.announce(&release.version)).unwrap_or(false)
                    {
                        found(release);
                    }
                }
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    });
}

/// Opens a release's page in the browser; the page of all releases for an address outside it.
pub fn open_release_page(url: &str) {
    let page = log::answer(config().safe_release_url(url)).unwrap_or_default();
    output::start(move || {
        if let Err(error) = platform::open_url(&page) {
            eprintln!("Could not open the release page: {error}");
        }
    });
}

// ---- Installing

/// An update that is in place, or an installer that is ready. It keeps other processes from updating.
pub struct Installed {
    launch: Launch,
    lock: Option<Lock>,
}

impl Installed {
    /// Starts the new build, which waits for this process to exit: do that next. The update lock then
    /// stays until the exit.
    pub fn launch(self) -> Result<(), String> {
        let launch = &self.launch;
        let mut command = Command::new(&launch.program);
        command.args(&launch.args);
        #[cfg(windows)]
        if !launch.raw_arg.is_empty() {
            std::os::windows::process::CommandExt::raw_arg(&mut command, &launch.raw_arg);
        }
        for name in &launch.env_remove {
            command.env_remove(name);
        }
        command.spawn().map_err(|error| format!("{}: {error}", launch.error))?;
        std::mem::forget(self.lock);
        Ok(())
    }
}

/// Downloads, verifies and puts `release` in this copy's place. On an error this copy is as it was.
pub fn install(release: &Release) -> Result<Installed, String> {
    let span = log::span("update.install");
    let installer = current().and_then(|current| Installer::new(config(), &current, release, &this_copy()).map_err(|trap| trap.to_string()));
    let result = installer.and_then(|installer| {
        // The backups of an update that was stopped may be the only copies of the old files.
        tidy_up();
        steps::run(installer, &store::file("update.lock"), &net::download)
    });
    span.finish_with(|| format!("{} ok={}", release.version, result.is_ok()));
    result
}

/// Deletes what an update left behind, unless one is running.
pub fn clean_up() {
    let Ok(_lock) = Lock::take(&store::file("update.lock")) else { return };
    clear_folder(&updates_folder());
    steps::tidy(&this_copy());
}

/// The part of it beside this copy, which also ends an update that something stopped.
fn tidy_up() {
    if let Ok(_lock) = Lock::take(&store::file("update.lock")) {
        steps::tidy(&this_copy());
    }
}

fn clear_folder(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let age = entry.metadata().and_then(|data| data.modified()).ok().and_then(|time| time.elapsed().ok());
        // An answer the closing Settings window may still have to read.
        if log::answer(update::keeps_leftover(&entry.file_name().to_string_lossy(), age)).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let _ = if entry.file_type().is_ok_and(|kind| kind.is_dir()) { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    }
    // Only when nothing is left in it.
    let _ = fs::remove_dir(folder);
}

/// The most a tray takes for an update before Settings stops waiting for its answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(360);

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[test]
    fn a_plain_build_has_no_updates() {
        if is_on() {
            return;
        }
        assert!(!checks());
        assert_eq!(check().unwrap_err(), "Updates are not set up in this build.");
        let release = Release { version: Version::parse("9.0.0").unwrap().unwrap(), url: "https://example.com/x".into(), manifest: None };
        assert!(!can_install(&release));
        check_in_background(|_| panic!("nothing to find"));
        assert_eq!(config().safe_release_url(&release.url).unwrap(), "");
    }

    #[test]
    fn the_last_check_is_written_whole() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("deep/update-check");
        write_last_check(&file, 1_700_000_123).unwrap();
        write_last_check(&file, 1_700_090_000).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "1700090000\n");
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 2, "it and the lock");
    }

    #[test]
    fn leftovers_go_but_fresh_answers_stay() {
        let folder = tempfile::tempdir().unwrap();
        let updates = folder.path().join("updates");
        fs::create_dir_all(updates.join("stage/deep")).unwrap();
        fs::write(updates.join("Setup.exe"), "x").unwrap();
        fs::write(updates.join("reply-1-2.json"), "{}").unwrap();
        clear_folder(&updates);
        let left: Vec<_> = fs::read_dir(&updates).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["reply-1-2.json"]);
        fs::remove_file(updates.join("reply-1-2.json")).unwrap();
        clear_folder(&updates);
        assert!(!updates.exists());
    }

    /// Processes that write the time of a check at once, and a file somebody damaged.
    #[tear_pbt::test]
    fn the_last_check_is_one_of_those_written() {
        property(gens::tuple((gens::vec(u64::arbitrary(), 1..=6), gens::option(gens::bytes()))), |_cx, (times, old)| {
            let folder = tempfile::tempdir().unwrap();
            let file = folder.path().join("update-check");
            if let Some(old) = old {
                fs::write(&file, old).unwrap();
            }
            std::thread::scope(|scope| {
                for time in &times {
                    scope.spawn(|| write_last_check(&file, *time).unwrap());
                }
            });
            let text = fs::read_to_string(&file).unwrap();
            prop_assert!(times.iter().any(|time| format!("{time}\n") == text), "{text:?}");
            prop_assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2, "it and the lock");
        })
        .runs(60)
        .check();
    }

    /// Clearing takes everything but answers younger than a minute, and never follows a link out.
    #[tear_pbt::test]
    fn clearing_keeps_only_fresh_answers() {
        let entry = gens::tuple((gens::u8_range(0..=2), bool::arbitrary(), gens::constant_from([0, 30, 90, 100_000])));
        property(gens::vec(entry, 0..=6), |cx, entries| {
            let folder = tempfile::tempdir().unwrap();
            let updates = folder.path().join("updates");
            let outside = folder.path().join("outside");
            fs::create_dir(&updates).unwrap();
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("mine"), "mine").unwrap();
            let mut fresh = Vec::new();
            for (n, (kind, is_answer, age)) in entries.iter().enumerate() {
                let name = format!("{}{n}.json", if *is_answer { "reply-" } else { "other-" });
                let path = updates.join(&name);
                match kind {
                    0 => {
                        fs::write(&path, "{}").unwrap();
                        let time = SystemTime::now() - Duration::from_secs(*age);
                        fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
                        if *is_answer && *age < 60 {
                            fresh.push(name);
                        }
                    }
                    1 => fs::create_dir_all(path.with_file_name(format!("other-{n}/deep"))).unwrap(),
                    #[cfg(unix)]
                    _ => std::os::unix::fs::symlink(&outside, path.with_file_name(format!("other-{n}"))).unwrap(),
                    #[cfg(windows)]
                    _ => {}
                }
            }
            clear_folder(&updates);
            cx.collect(if fresh.is_empty() { "all gone" } else { "kept" });
            let mut left: Vec<_> = fs::read_dir(&updates).into_iter().flatten().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            left.sort();
            prop_assert_eq!(updates.exists(), !fresh.is_empty());
            prop_assert_eq!(left, fresh);
            prop_assert!(outside.join("mine").exists());
        })
        .cover("kept", 10.)
        .check();
    }

    /// Not a test by itself: `a_killed_check_leaves_nothing` runs it as another process of the app.
    #[test]
    fn a_checker() {
        let Some(path) = env::var_os("TEST_CHECK") else { return };
        (0..100_000).for_each(|time| write_last_check(Path::new(&path), time).unwrap());
    }

    /// Processes that end in the middle of it leave no files that nobody removes.
    #[tear_pbt::test]
    fn a_killed_check_leaves_nothing() {
        property(gens::vec(gens::u64_range(10..=80), 1..=4), |_cx, waits| {
            let folder = tempfile::tempdir().unwrap();
            let file = folder.path().join("update-check");
            for waits in waits.chunks(2) {
                let start = || Command::new(env::current_exe().unwrap()).args(["updater::tests::a_checker", "--exact"]).env("TEST_CHECK", &file).stdout(std::process::Stdio::null()).spawn().unwrap();
                let children: Vec<_> = waits.iter().map(|wait| (start(), wait)).collect();
                for (mut child, wait) in children {
                    std::thread::sleep(Duration::from_millis(*wait));
                    child.kill().unwrap();
                    child.wait().unwrap();
                }
            }
            write_last_check(&file, 1_700_000_000).unwrap();
            prop_assert_eq!(fs::read_to_string(&file).unwrap(), "1700000000\n");
            let names: Vec<_> = fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            prop_assert!(names.iter().all(|name| ["update-check", "settings.lock"].contains(&&**name)), "{names:?}");
        })
        .runs(12)
        .check();
    }

    /// What TEAR found: a check that was killed left its file under a name nobody knew.
    #[test]
    fn a_check_replaces_what_a_killed_one_left() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("update-check.tmp"), "17").unwrap();
        write_last_check(&folder.path().join("update-check"), 5).unwrap();
        assert!(!folder.path().join("update-check.tmp").exists());
        assert_eq!(fs::read_to_string(folder.path().join("update-check")).unwrap(), "5\n");
    }
}
