//! Runs the core's `Installer`: files, programs and the lock, each exactly as an `Action` asks.

use super::Installed;
use crate::{log, store::Locked};
use enquadre_core::update::{Action, FileKind, Installer, Reply, Site};
use std::{
    fs::{self, OpenOptions, TryLockError},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::Command,
};

/// The exclusive `update.lock`. The system lets go of it when the process ends.
pub struct Lock(#[expect(dead_code, reason = "held, not read")] Locked);

pub enum LockError {
    /// Another process is updating.
    Held,
    Failed(String),
}

impl Lock {
    pub fn take(path: &Path) -> Result<Lock, LockError> {
        let failed = |what: &'static str| move |error: io::Error| LockError::Failed(format!("{what}: {error}"));
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(failed("Could not prepare update lock"))?;
        }
        let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(path);
        let file = file.map_err(failed("Could not open update lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Lock(Locked(file))),
            Err(TryLockError::WouldBlock) => Err(LockError::Held),
            Err(TryLockError::Error(error)) => Err(failed("Could not lock update state")(error)),
        }
    }
}

/// Runs an update to its end. `download` does the `Action::Download`s.
pub fn run(mut installer: Installer, lock_file: &Path, download: &dyn Fn(&Action) -> Reply) -> Result<Installed, String> {
    let mut lock = None;
    let mut action = installer.start().map_err(|trap| trap.to_string())?;
    loop {
        let reply = match action {
            Action::Finish { launch } => return Ok(Installed { launch, lock }),
            Action::Fail { error } => return Err(error),
            Action::Lock => match Lock::take(lock_file) {
                Ok(held) => {
                    lock = Some(held);
                    Reply::Done
                }
                Err(LockError::Held) => Reply::Denied { error: String::new() },
                Err(LockError::Failed(error)) => Reply::Failed { error },
            },
            Action::Download { .. } => download(&action),
            _ => perform(&action),
        };
        action = installer.next(&reply).map_err(|trap| trap.to_string())?;
    }
}

/// Deletes what a stopped update left beside the copy at `site`, or puts the old files back. Hold the lock.
pub fn tidy(site: &Site) {
    for folder in log::answer(site.staging_folders()).unwrap_or_default() {
        let names: Vec<String> = fs::read_dir(&folder).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect();
        for step in log::answer(site.tidy(&folder, &names, Path::new(&site.exe).exists())).unwrap_or_default() {
            if perform(&step.action) != Reply::Done {
                step.undo.iter().for_each(|undo| drop(perform(undo)));
                break;
            }
        }
    }
}

fn answer(result: io::Result<()>) -> Reply {
    result.map_or_else(refusal, |()| Reply::Done)
}

fn refusal(error: io::Error) -> Reply {
    let denied = error.kind() == ErrorKind::PermissionDenied;
    let error = error.to_string();
    if denied { Reply::Denied { error } } else { Reply::Failed { error } }
}

fn made(result: io::Result<PathBuf>) -> Reply {
    result.map_or_else(refusal, |path| Reply::Path { path: path.to_string_lossy().into_owned() })
}

fn perform(action: &Action) -> Reply {
    match action {
        Action::MakeDir { path, parents: true } => answer(fs::create_dir_all(path)),
        Action::MakeDir { path, parents: false } => answer(fs::create_dir(path)),
        Action::MakeTempFile { dir, prefix, suffix } => {
            let file = tempfile::Builder::new().prefix(prefix).suffix(suffix).tempfile_in(dir);
            // The core removes it.
            made(file.and_then(|file| file.into_temp_path().keep().map_err(|error| error.error)))
        }
        Action::MakeTempDir { dirs, prefix, same_volume_as } => made(temp_dir(dirs, prefix, same_volume_as)),
        Action::Run { program, args, path_env } => run_program(program, args, path_env),
        Action::Inspect { path, follow } => inspect(if *follow { fs::metadata(path) } else { fs::symlink_metadata(path) }),
        Action::CopyMode { from, to } => answer(copy_mode(Path::new(from), Path::new(to))),
        Action::Rename { from, to } => answer(fs::rename(from, to)),
        Action::SwapFolders { a, b } => answer(swap(a, b)),
        Action::Copy { from, to } => answer(fs::copy(from, to).map(drop)),
        Action::Remove { path } => answer(remove(Path::new(path))),
        Action::Lock | Action::Download { .. } | Action::Finish { .. } | Action::Fail { .. } => Reply::Failed { error: "not a step".into() },
    }
}

fn temp_dir(dirs: &[String], prefix: &str, same_volume_as: &str) -> io::Result<PathBuf> {
    let mut last = io::Error::from(ErrorKind::NotFound);
    for dir in dirs {
        if !same_volume_as.is_empty() && !same_volume(dir, same_volume_as) {
            continue;
        }
        match tempfile::Builder::new().prefix(prefix).tempdir_in(dir) {
            Ok(folder) => return Ok(folder.keep()),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn same_volume(a: &str, b: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((fs::metadata(a), fs::metadata(b)), (Ok(a), Ok(b)) if a.dev() == b.dev())
    }
    #[cfg(windows)]
    {
        let root = |path: &str| fs::canonicalize(path).ok().and_then(|path| path.components().next().map(|part| part.as_os_str().to_owned()));
        root(a).is_some_and(|root_a| Some(root_a) == root(b))
    }
}

fn run_program(program: &str, args: &[String], path_env: &str) -> Reply {
    let mut command = Command::new(program);
    command.args(args).stdin(std::process::Stdio::null());
    if !path_env.is_empty() {
        command.env("PATH", path_env);
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    match command.output() {
        Ok(out) => {
            let mut output = String::from_utf8_lossy(&out.stderr).into_owned();
            if !out.stdout.is_empty() {
                output.push('\n');
                output.push_str(&String::from_utf8_lossy(&out.stdout));
            }
            Reply::Exited { ok: out.status.success(), output }
        }
        Err(error) => Reply::Failed { error: error.to_string() },
    }
}

fn inspect(data: io::Result<fs::Metadata>) -> Reply {
    match data {
        Ok(data) => {
            let kind = if data.is_file() {
                FileKind::File
            } else if data.is_dir() {
                FileKind::Folder
            } else {
                FileKind::Other
            };
            Reply::Found { kind, bytes: data.len() }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Reply::Found { kind: FileKind::Missing, bytes: 0 },
        Err(error) => refusal(error),
    }
}

fn copy_mode(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(from).map_or(0o755, |file| file.permissions().mode() | 0o700);
        fs::set_permissions(to, fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        let _ = (from, to);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn swap(a: &str, b: &str) -> io::Result<()> {
    use std::ffi::CString;
    let path = |path: &str| CString::new(path).map_err(|_| io::Error::from(ErrorKind::InvalidInput));
    let (a, b) = (path(a)?, path(b)?);
    // SAFETY: both strings end in NUL and outlive the call.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Only a macOS update swaps folders.
#[cfg(not(target_os = "macos"))]
fn swap(_: &str, _: &str) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(data) if data.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use enquadre_core::update::{Config, InstallMethod, Platform, Release, ReleaseAsset, Sha256, SignedManifest, Version};
    use std::{os::unix::fs::PermissionsExt, thread, time::Duration};
    use tear_pbt::prelude::*;

    const IMAGE: &[u8] = include_bytes!("fixtures/new.AppImage");
    const TAR: &[u8] = include_bytes!("fixtures/new.tar.xz");
    const SITE: &str = "https://enquadre.example/releases";

    struct Copy {
        folder: tempfile::TempDir,
        method: InstallMethod,
    }

    impl Copy {
        fn new(method: InstallMethod) -> Copy {
            let copy = Copy { folder: tempfile::tempdir().unwrap(), method };
            fs::write(copy.exe(), "old").unwrap();
            fs::set_permissions(copy.exe(), fs::Permissions::from_mode(0o750)).unwrap();
            copy
        }

        fn exe(&self) -> PathBuf {
            self.folder.path().join("Enquadre")
        }

        fn files(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.folder.path()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }

        fn site(&self) -> Site {
            let exe = self.exe().to_string_lossy().into_owned();
            Site {
                platform: Platform::Linux,
                cpu: "x86_64".into(),
                method: self.method,
                has_uninstaller: false,
                appimage: if self.method == InstallMethod::AppImage { exe.clone() } else { String::new() },
                exe,
                updates_dir: self.folder.path().join("updates").to_string_lossy().into_owned(),
                system_root: String::new(),
                home: String::new(),
                temp_dir: std::env::temp_dir().to_string_lossy().into_owned(),
                agent: "Enquadre/0.1.0".into(),
                pid: std::process::id(),
            }
        }

        /// Updates to the release of the fixtures, whose downloads are `serve`d.
        fn update(&self, serve: &[u8]) -> Result<Installed, String> {
            self.update_by(&|dest| {
                fs::write(dest, serve).unwrap();
                served(serve)
            })
        }

        fn update_by(&self, download: &dyn Fn(&str) -> Reply) -> Result<Installed, String> {
            let config = Config {
                manifest_url: "https://enquadre.example/latest.json".into(),
                releases_url: SITE.into(),
                public_key: include_str!("fixtures/key.pub").into(),
                ..Config::default()
            };
            let asset = |ext: &str, size: usize| {
                let name = format!("enquadre-0.2.0-linux-amd64.{ext}");
                ReleaseAsset { url: format!("{SITE}/download/v0.2.0/{name}"), name, size: size as u64 }
            };
            let manifest = SignedManifest {
                sha256sums: include_str!("fixtures/SHA256SUMS.txt").into(),
                sha256sums_sig: include_str!("fixtures/SHA256SUMS.txt.minisig").into(),
                assets: vec![asset("AppImage", IMAGE.len()), asset("tar.xz", TAR.len())],
            };
            let version = |text| Version::parse(text).unwrap().unwrap();
            let release = Release { version: version("0.2.0"), url: format!("{SITE}/tag/v0.2.0"), manifest: Some(manifest) };
            let installer = Installer::new(&config, &version("0.1.0"), &release, &self.site()).unwrap();
            run(installer, &self.folder.path().join("update.lock"), &|action| {
                let Action::Download { dest, .. } = action else { panic!("{action:?}") };
                download(dest)
            })
        }
    }

    fn served(bytes: &[u8]) -> Reply {
        let mut hash = Sha256::new().unwrap();
        hash.push(bytes).unwrap();
        Reply::Downloaded { bytes: bytes.len() as u64, sha256: hash.finish().unwrap() }
    }

    #[test]
    fn a_release_takes_the_place_of_the_running_copy_and_starts() {
        for (method, download) in [(InstallMethod::AppImage, IMAGE), (InstallMethod::Direct, TAR)] {
            let copy = Copy::new(method);
            let installed = copy.update(download).unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(fs::read(copy.exe()).unwrap(), IMAGE);
            assert_eq!(fs::metadata(copy.exe()).unwrap().permissions().mode() & 0o777, 0o750);
            // Nothing else is left, and no other process can update until this one ends.
            assert_eq!(copy.files(), ["Enquadre", "update.lock"]);
            assert_eq!(copy.update(download).err().unwrap(), "An update is already in progress.");
            installed.launch().unwrap();
            let ran = copy.folder.path().join("Enquadre.ran");
            for _ in 0..500 {
                if fs::read_to_string(&ran).is_ok_and(|text| text.ends_with('\n')) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(fs::read_to_string(ran).unwrap().starts_with("updated"));
        }
    }

    #[test]
    fn a_download_that_was_changed_leaves_the_copy_as_it_was() {
        for (method, size) in [(InstallMethod::AppImage, IMAGE.len()), (InstallMethod::Direct, TAR.len())] {
            let copy = Copy::new(method);
            let error = copy.update(&vec![b'x'; size]).err().unwrap();
            assert_eq!(error, "Downloaded update failed checksum verification.");
            assert_eq!(fs::read(copy.exe()).unwrap(), b"old");
            assert_eq!(copy.files(), ["Enquadre", "update.lock"]);
            // The lock is free again.
            assert!(Lock::take(&copy.folder.path().join("update.lock")).is_ok());
        }
    }

    /// Real files and a real `tar`, with a download that goes wrong and things in the way: the new
    /// version is there or the old one, whole, and nothing else.
    #[tear_pbt::test]
    fn an_update_works_or_leaves_all_as_it_was() {
        let scene = gens::tuple((
            bool::arbitrary(),
            gens::frequency([(3, gens::constant(0)), (2, gens::u8_range(1..=5))]),
            gens::usize_range(0..=5000),
            gens::vec(gens::tuple((gens::usize_range(0..=5), bool::arbitrary())), 0..=3),
            gens::frequency([(5, gens::constant(false)), (1, gens::constant(true))]),
        ));
        property(scene, |cx, (is_image, way, at, others, is_held)| {
            let copy = Copy::new(if is_image { InstallMethod::AppImage } else { InstallMethod::Direct });
            for (name, is_folder) in others {
                let path = copy.folder.path().join(["Enquadre.old", "LICENSE", "updates", "Enquadre.new", ".enquadre-update", "enquadre"][name]);
                let _ = if is_folder { fs::create_dir(path) } else { fs::write(path, "mine") };
            }
            let lock = copy.folder.path().join("update.lock");
            fs::write(&lock, "").unwrap();
            let held = is_held.then(|| Lock::take(&lock).ok().unwrap());
            let license = copy.folder.path().join("LICENSE");
            let (before, had_license) = (copy.files(), license.is_file());
            let file = if is_image { IMAGE } else { TAR };
            let result = copy.update_by(&|dest| {
                let mut bytes = file.to_vec();
                let at = at % bytes.len();
                match way {
                    1 => bytes[at] ^= 1,
                    2 => bytes.truncate(at),
                    3 => bytes.extend(b"more"),
                    _ => {}
                }
                fs::write(dest, &bytes).unwrap();
                match way {
                    4 => Reply::Failed { error: "The connection was lost.".into() },
                    // Told right, but the file isn't there any more.
                    5 => {
                        fs::remove_file(dest).unwrap();
                        served(file)
                    }
                    _ => served(&bytes),
                }
            });
            drop(held);
            let is_new = fs::read(copy.exe()).unwrap() == IMAGE;
            cx.collect(if is_new { "installed" } else { "refused" });
            prop_assert_eq!(result.is_ok(), is_new, "{:?}", result.err());
            prop_assert_eq!(is_new, way == 0 && !is_held);
            prop_assert!(is_new || fs::read(copy.exe()).unwrap() == b"old");
            prop_assert_eq!(fs::metadata(copy.exe()).unwrap().permissions().mode() & 0o777, 0o750);
            prop_assert_eq!(copy.files(), before);
            prop_assert!(is_new || !had_license || fs::read(&license).unwrap() == b"mine");
            drop(result);
            prop_assert!(Lock::take(&lock).is_ok());
        })
        .cover("installed", 10.)
        .cover("refused", 10.)
        .runs(60)
        .check();
    }

    /// The start of the app takes away what stopped updates left, and nothing else.
    #[tear_pbt::test]
    fn the_start_takes_only_staging_away() {
        let name = gens::one_of(vec![
            gens::constant_from([".enquadre-update-a1", ".enquadre-update-", ".enquadre-update-漢 \n"].map(String::from)),
            gens::constant_from(["enquadre-update-a", ".enquadre-updates", ".Enquadre-update-a", "Enquadre.old", "LICENSE", "x.enquadre-update-"].map(String::from)),
        ]);
        let entries = gens::vec(gens::tuple((name, gens::u8_range(0..=2))), 0..=6);
        property(gens::tuple((bool::arbitrary(), entries)), |cx, (is_image, entries)| {
            let copy = Copy::new(if is_image { InstallMethod::AppImage } else { InstallMethod::Direct });
            let outside = tempfile::tempdir().unwrap();
            fs::write(outside.path().join("mine"), "mine").unwrap();
            let mut keep = vec!["Enquadre".to_owned()];
            for (name, kind) in entries {
                let path = copy.folder.path().join(&name);
                if fs::symlink_metadata(&path).is_ok() {
                    continue;
                }
                match kind {
                    0 => fs::write(path, "x").unwrap(),
                    1 => fs::create_dir_all(path.join("extract/deep")).unwrap(),
                    _ => std::os::unix::fs::symlink(outside.path(), path).unwrap(),
                }
                if !name.starts_with(".enquadre-update-") {
                    keep.push(name);
                } else {
                    cx.collect("staging");
                }
            }
            tidy(&copy.site());
            keep.sort();
            prop_assert_eq!(copy.files(), keep);
            prop_assert!(outside.path().join("mine").exists());
        })
        .cover("staging", 30.)
        .check();
    }

    /// `Done` means done, and no path is too odd.
    #[tear_pbt::test]
    fn a_step_says_what_became_of_it() {
        let name = || gens::constant_from(["a", "b", "c", "a/x", "b/y", "a/x/z", "", ".", "nul\0", "é漢👩‍👩‍👧", "line\nbreak", "LONG"]);
        property(gens::vec(gens::tuple((gens::u8_range(0..=8), name(), name())), 1..=15), |cx, steps| {
            let folder = tempfile::tempdir().unwrap();
            let path = |name: &str| format!("{}/w/{}", folder.path().display(), name.replace("LONG", &"x".repeat(300)));
            fs::create_dir(folder.path().join("w")).unwrap();
            for (kind, from, to) in steps {
                let is_there = |name: &str| fs::symlink_metadata(path(name)).is_ok();
                let was_there = is_there(from);
                let (from_path, to_path) = (path(from), path(to));
                let action = match kind {
                    0 => Action::MakeDir { path: from_path, parents: true },
                    1 => Action::MakeDir { path: from_path, parents: false },
                    2 => Action::MakeTempFile { dir: from_path, prefix: "new-".into(), suffix: ".tmp".into() },
                    3 => Action::MakeTempDir { dirs: vec![from_path, to_path], prefix: "stage-".into(), same_volume_as: String::new() },
                    4 => Action::Inspect { path: from_path, follow: true },
                    5 => Action::CopyMode { from: from_path, to: to_path },
                    6 => Action::Rename { from: from_path, to: to_path },
                    7 => Action::Copy { from: from_path, to: to_path },
                    _ => Action::Remove { path: from_path },
                };
                let reply = perform(&action);
                cx.collect(if matches!(reply, Reply::Failed { .. }) { "failed" } else { "worked" });
                match (&action, &reply) {
                    (_, Reply::Failed { error } | Reply::Denied { error }) => prop_assert!(!error.is_empty()),
                    (Action::MakeDir { path, .. }, Reply::Done) => prop_assert!(Path::new(path).is_dir()),
                    (Action::MakeTempFile { .. } | Action::MakeTempDir { .. }, Reply::Path { path }) => prop_assert!(Path::new(path).exists()),
                    (Action::Inspect { .. }, Reply::Found { kind, .. }) => prop_assert_eq!(*kind != FileKind::Missing, was_there),
                    (Action::Rename { .. }, Reply::Done) => prop_assert!(was_there && is_there(to) && (path(from) == path(to) || !is_there(from) || Path::new(&path(from)).is_dir())),
                    (Action::Copy { from, to }, Reply::Done) => prop_assert_eq!(fs::read(from).unwrap(), fs::read(to).unwrap()),
                    (Action::Remove { path }, Reply::Done) => prop_assert!(!Path::new(path).exists()),
                    (Action::CopyMode { .. }, Reply::Done) => {}
                    odd => panic!("{odd:?}"),
                }
                // Steps like these must have something to work on.
                if fs::metadata(folder.path().join("w")).is_err() {
                    return;
                }
                let _ = fs::write(path("c"), "c");
            }
        })
        .cover("failed", 20.)
        .cover("worked", 20.)
        .check();
    }
}
