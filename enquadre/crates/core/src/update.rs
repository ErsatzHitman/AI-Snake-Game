//! Bindings to the `update` package: release checks, install detection and in-place updates.
//!
//! Nothing here opens a file, a socket or a program. The app passes in what it finds and runs the
//! [`Action`]s an [`Installer`] asks for. Where updates come from is the app's [`Config`]; an empty
//! one turns them off.

use crate::raw::{Sink, Trap, call, collected};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{cmp::Ordering, ffi::c_void, fmt, time::Duration};

unsafe extern "C" {
    fn enq_update_version_parse(tag: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_version_order(a: *const u8, a_len: usize, b: *const u8, b_len: usize) -> i32;
    fn enq_update_is_enabled(config: *const u8, len: usize) -> bool;
    fn enq_update_safe_release_url(config: *const u8, config_len: usize, url: *const u8, url_len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_manifest_request(
        config: *const u8, config_len: usize, platform: *const u8, platform_len: usize, agent: *const u8, agent_len: usize,
        sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_update_manifest_response(status: u32, body: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_manifest_output(output: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_first_line(output: *const u8, len: usize, fallback: *const u8, fallback_len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_evaluate(
        config: *const u8, config_len: usize, current: *const u8, current_len: usize, manifest: *const u8, manifest_len: usize,
        sink: Sink, context: *mut c_void,
    ) -> i32;
    fn enq_update_can_install(config: *const u8, config_len: usize, release: *const u8, release_len: usize, site: *const u8, site_len: usize) -> bool;
    fn enq_update_verify_sums(
        key: *const u8, key_len: usize, version: *const u8, version_len: usize, sums: *const u8, sums_len: usize,
        signature: *const u8, signature_len: usize, asset: *const u8, asset_len: usize, sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_update_install_method(
        platform: *const u8, platform_len: usize, exe: *const u8, exe_len: usize, found: *const u8, found_len: usize,
        sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_update_cask_probes(prefix: *const u8, prefix_len: usize, version: *const u8, version_len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_package(site: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_staging_folders(site: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_tidy(
        site: *const u8, site_len: usize, folder: *const u8, folder_len: usize, names: *const u8, names_len: usize, is_there: bool,
        sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_update_checks_in_background(config: *const u8, config_len: usize, method: *const u8, method_len: usize) -> bool;
    fn enq_update_checker_new(saved: *const u8, len: usize) -> u64;
    fn enq_update_checker_free(handle: u64) -> bool;
    fn enq_update_checker_poll(handle: u64, has_transport: bool, is_allowed: bool, saved: *const u8, len: usize, now_secs: u64) -> i32;
    fn enq_update_checker_announce(handle: u64, version: *const u8, len: usize) -> bool;
    fn enq_update_installer_new(
        config: *const u8, config_len: usize, current: *const u8, current_len: usize, release: *const u8, release_len: usize,
        site: *const u8, site_len: usize,
    ) -> u64;
    fn enq_update_installer_free(handle: u64) -> bool;
    fn enq_update_installer_start(handle: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_installer_next(handle: u64, reply: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_sha256_new() -> u64;
    fn enq_update_sha256_push(handle: u64, bytes: *const u8, len: usize) -> bool;
    fn enq_update_sha256_finish(handle: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_sha256_free(handle: u64) -> bool;
    fn enq_update_tray_dispatch(is_running: bool, sight: *const u8, len: usize, waited_ms: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_copydata_result(was_answered: bool, result: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_tray_socket(
        preferred: *const u8, preferred_len: usize, runtime_dir: *const u8, runtime_dir_len: usize,
        private_dir: *const u8, private_dir_len: usize, sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_update_release_line(release: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_socket_request(config: *const u8, config_len: usize, line: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_tray_request_encode(request: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_tray_request(config: *const u8, config_len: usize, bytes: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_tray_reply(error: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_read_tray_reply(platform: *const u8, platform_len: usize, has_reply: bool, reply: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_update_is_reply_id(id: *const u8, len: usize) -> bool;
    fn enq_update_keeps_leftover(name: *const u8, len: usize, has_age: bool, age_secs: u64) -> bool;
}

/// The most of a manifest worth reading; [`manifest_output`] and [`manifest_response`] refuse more.
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;
/// The most of a tray request or reply worth reading.
pub const MAX_IPC_BYTES: usize = 3 * MAX_RESPONSE_BYTES + 64 * 1024;
/// `COPYDATASTRUCT::dwData` of an update request.
pub const UPDATE_COPYDATA_TAG: usize = 0x454E_5155;
/// `WM_COPYDATA` result when the tray accepted and started the update.
pub const COPYDATA_ACCEPTED: usize = 1;
/// `WM_COPYDATA` result when the tray already has an update in progress.
pub const COPYDATA_BUSY: usize = 2;
/// Delay before the first startup check so tray and hotkey initialization stay instant.
pub const STARTUP_DELAY: Duration = Duration::from_secs(5);
/// How long the background thread sleeps between polls of its [`Checker`].
pub const POLL_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Why an update step failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A message for the user.
    Refused(String),
    Trap(Trap),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Refused(message) => f.write_str(message),
            Self::Trap(trap) => trap.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<Trap> for Error {
    fn from(trap: Trap) -> Self {
        Self::Trap(trap)
    }
}

fn json<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).expect("update types are JSON")
}

fn read<T: DeserializeOwned>(bytes: &[u8]) -> T {
    serde_json::from_slice(bytes).expect("the core emits valid JSON")
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("the core emits UTF-8")
}

/// A call that emits text or, when it gets false, the error.
fn message((ok, bytes): (bool, Vec<u8>)) -> Result<String, Error> {
    if ok { Ok(text(bytes)) } else { Err(Error::Refused(text(bytes))) }
}

/// Where updates come from. The default, with nothing in it, turns updates off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// `https://` address of the release manifest.
    pub manifest_url: String,
    /// `https://` address of the project's releases page. Links and downloads outside it are refused.
    pub releases_url: String,
    /// Minisign public key: its base64 line or the whole key file. Without one updates are only
    /// announced, never installed.
    pub public_key: String,
    /// macOS bundle identifier an update's app must carry.
    pub bundle_id: String,
}

impl Config {
    pub fn is_enabled(&self) -> Result<bool, Trap> {
        let config = json(self);
        call(|| unsafe { enq_update_is_enabled(config.as_ptr(), config.len()) })
    }

    /// `url` if it leads into the releases page, or that page. Empty without one: open nothing.
    pub fn safe_release_url(&self, url: &str) -> Result<String, Trap> {
        let config = json(self);
        let (_, url) = collected(|sink, context| unsafe {
            enq_update_safe_release_url(config.as_ptr(), config.len(), url.as_ptr(), url.len(), sink, context)
        })?;
        Ok(text(url))
    }

    /// How to fetch the manifest, or `None` when updates are off.
    pub fn manifest_request(&self, platform: Platform, agent: &str) -> Result<Option<ManifestRequest>, Trap> {
        let (config, platform) = (json(self), json(&platform));
        let (ok, out) = collected(|sink, context| unsafe {
            enq_update_manifest_request(
                config.as_ptr(), config.len(), platform.as_ptr(), platform.len(), agent.as_ptr(), agent.len(), sink, context,
            )
        })?;
        Ok(ok.then(|| read(&out)))
    }

    /// The release in a manifest if it is newer than `current`.
    pub fn evaluate(&self, current: &Version, manifest: &str) -> Result<Option<Release>, Error> {
        let (config, current) = (json(self), json(current));
        let (code, out) = collected(|sink, context| unsafe {
            enq_update_evaluate(
                config.as_ptr(), config.len(), current.as_ptr(), current.len(), manifest.as_ptr(), manifest.len(), sink, context,
            )
        })?;
        match code {
            1 => Ok(Some(read(&out))),
            0 => Ok(None),
            _ => Err(Error::Refused(text(out))),
        }
    }

    /// Whether the background thread should run at all.
    pub fn checks_in_background(&self, method: InstallMethod) -> Result<bool, Trap> {
        let (config, method) = (json(self), json(&method));
        call(|| unsafe { enq_update_checks_in_background(config.as_ptr(), config.len(), method.as_ptr(), method.len()) })
    }

    /// Reads the line a `--settings` process wrote to the tray's socket.
    pub fn read_socket_request(&self, line: &[u8]) -> Result<Option<Release>, Trap> {
        let config = json(self);
        let (ok, out) = collected(|sink, context| unsafe {
            enq_update_socket_request(config.as_ptr(), config.len(), line.as_ptr(), line.len(), sink, context)
        })?;
        Ok(ok.then(|| read(&out)))
    }

    /// Reads a `WM_COPYDATA` update request.
    pub fn read_tray_request(&self, bytes: &[u8]) -> Result<Option<TrayRequest>, Trap> {
        let config = json(self);
        let (ok, out) = collected(|sink, context| unsafe {
            enq_update_tray_request(config.as_ptr(), config.len(), bytes.as_ptr(), bytes.len(), sink, context)
        })?;
        Ok(ok.then(|| read(&out)))
    }
}

/// How to fetch the manifest: Windows asks `host` for `path`, the others run `program`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ManifestRequest {
    pub host: String,
    pub path: String,
    pub program: String,
    pub args: Vec<String>,
}

/// The manifest in what `curl` printed, or why it can't be used.
pub fn manifest_output(output: &[u8]) -> Result<String, Error> {
    message(collected(|sink, context| unsafe { enq_update_manifest_output(output.as_ptr(), output.len(), sink, context) })?)
}

/// The manifest in an HTTP response, or why it can't be used.
pub fn manifest_response(status: u32, body: &[u8]) -> Result<String, Error> {
    message(collected(|sink, context| unsafe { enq_update_manifest_response(status, body.as_ptr(), body.len(), sink, context) })?)
}

/// The first line with words in a tool's error output, or `fallback` when there is none.
pub fn first_line(output: &[u8], fallback: &str) -> Result<String, Trap> {
    let (_, line) = collected(|sink, context| unsafe {
        enq_update_first_line(output.as_ptr(), output.len(), fallback.as_ptr(), fallback.len(), sink, context)
    })?;
    Ok(text(line))
}

/// A SemVer 2.0.0 version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl Version {
    /// Reads a tag such as `0.1.2`, `v0.1.3`, `v1.0.0-rc.1` or `0.2.0+meta`.
    pub fn parse(tag: &str) -> Result<Option<Self>, Trap> {
        let (ok, out) = collected(|sink, context| unsafe { enq_update_version_parse(tag.as_ptr(), tag.len(), sink, context) })?;
        Ok(ok.then(|| read(&out)))
    }

    /// Compares by SemVer precedence.
    pub fn order(&self, other: &Self) -> Result<Ordering, Trap> {
        let (a, b) = (json(self), json(other));
        call(|| unsafe { enq_update_version_order(a.as_ptr(), a.len(), b.as_ptr(), b.len()) }).map(|order| order.cmp(&0))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        self.prerelease.as_ref().map_or(Ok(()), |pre| write!(f, "-{pre}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// Minisign-signed checksums and the packages they cover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedManifest {
    pub sha256sums: String,
    pub sha256sums_sig: String,
    pub assets: Vec<ReleaseAsset>,
}

/// A release newer than the running version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub url: String,
    pub manifest: Option<SignedManifest>,
}

impl Release {
    /// Whether the copy at `site` can install this release in place. It also needs `curl`, which
    /// is for the app to check.
    pub fn can_install(&self, config: &Config, site: &Site) -> Result<bool, Trap> {
        let (config, release, site) = (json(config), json(self), json(site));
        call(|| unsafe {
            enq_update_can_install(config.as_ptr(), config.len(), release.as_ptr(), release.len(), site.as_ptr(), site.len())
        })
    }

    /// The line to send to the tray's socket, with its newline.
    pub fn socket_line(&self) -> Result<Vec<u8>, Trap> {
        let release = json(self);
        let (_, mut line) = collected(|sink, context| unsafe { enq_update_release_line(release.as_ptr(), release.len(), sink, context) })?;
        line.push(b'\n');
        Ok(line)
    }
}

/// The SHA-256 digest that signed sums give `asset`, once the signature by `key` and its version
/// check out.
pub fn verify_sums(key: &str, version: &Version, sums: &str, signature: &str, asset: &str) -> Result<String, Error> {
    let version = json(version);
    message(collected(|sink, context| unsafe {
        enq_update_verify_sums(
            key.as_ptr(), key.len(), version.as_ptr(), version.len(), sums.as_ptr(), sums.len(),
            signature.as_ptr(), signature.len(), asset.as_ptr(), asset.len(), sink, context,
        )
    })?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// How this copy was installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallMethod {
    Direct,
    AppImage,
    HomebrewCask,
    HomebrewFormula,
    Scoop,
    Flatpak,
    Snap,
    DistroPackage,
}

/// What the environment and the disk say about the install. An unset variable is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct InstallContext {
    pub flatpak_id: String,
    /// Whether `/.flatpak-info` exists.
    pub flatpak_info_exists: bool,
    pub snap: String,
    pub appimage: String,
    pub scoop: String,
    pub scoop_global: String,
    pub home: String,
    /// Whether one of [`cask_probes`] holds.
    pub homebrew_cask_present: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct InstallInfo {
    pub method: InstallMethod,
    /// Managed installs defer updates to their package manager and never check.
    pub is_managed: bool,
    pub manager_name: Option<String>,
    pub upgrade_command: Option<String>,
}

/// How the copy at `exe`, its canonical path, was installed.
pub fn install_info(platform: Platform, exe: &str, found: &InstallContext) -> Result<InstallInfo, Trap> {
    let (platform, found) = (json(&platform), json(found));
    let (_, out) = collected(|sink, context| unsafe {
        enq_update_install_method(platform.as_ptr(), platform.len(), exe.as_ptr(), exe.len(), found.as_ptr(), found.len(), sink, context)
    })?;
    Ok(read(&out))
}

/// Homebrew has the running version when `dir` is a folder and `app` does not exist.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CaskProbe {
    pub dir: String,
    pub app: String,
}

/// Where Homebrew may keep `version`. `prefix` is `HOMEBREW_PREFIX`, empty if unset.
pub fn cask_probes(prefix: &str, version: &str) -> Result<Vec<CaskProbe>, Trap> {
    let (_, out) = collected(|sink, context| unsafe {
        enq_update_cask_probes(prefix.as_ptr(), prefix.len(), version.as_ptr(), version.len(), sink, context)
    })?;
    Ok(read(&out))
}

/// What the app knows about its own copy. An unset variable is empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Site {
    pub platform: Platform,
    /// `std::env::consts::ARCH`.
    pub cpu: String,
    pub method: InstallMethod,
    /// The running executable.
    pub exe: String,
    /// Whether `Uninstall.exe` lies beside it.
    pub has_uninstaller: bool,
    pub appimage: String,
    /// The `updates` folder beside `settings.txt`.
    pub updates_dir: String,
    pub system_root: String,
    pub home: String,
    pub temp_dir: String,
    /// The HTTP user agent.
    pub agent: String,
    /// This process, which the updated build waits for.
    pub pid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum PackageKind {
    WindowsInstaller,
    WindowsPortable,
    MacOsDmg,
    LinuxAppImage,
    LinuxTarball,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct UpdatePackage {
    pub kind: PackageKind,
    pub arch: String,
}

impl Site {
    /// The release package that updates this copy, if it can update itself.
    pub fn package(&self) -> Result<Option<UpdatePackage>, Trap> {
        let site = json(self);
        let (_, out) = collected(|sink, context| unsafe { enq_update_package(site.as_ptr(), site.len(), sink, context) })?;
        Ok(read(&out))
    }

    /// The folders where a stopped update of this copy may have left something.
    pub fn staging_folders(&self) -> Result<Vec<String>, Trap> {
        let site = json(self);
        let (_, out) = collected(|sink, context| unsafe { enq_update_staging_folders(site.as_ptr(), site.len(), sink, context) })?;
        Ok(read(&out))
    }

    /// What to do about `names`, the entries of one of [`Site::staging_folders`], at the start of the
    /// app: take the steps in order while no update runs. When one fails, do its `undo` and stop.
    /// `is_there` is whether the running executable still is where it was started.
    pub fn tidy(&self, folder: &str, names: &[String], is_there: bool) -> Result<Vec<TidyStep>, Trap> {
        let (site, names) = (json(self), json(&names));
        let (_, out) = collected(|sink, context| unsafe {
            enq_update_tidy(site.as_ptr(), site.len(), folder.as_ptr(), folder.len(), names.as_ptr(), names.len(), is_there, sink, context)
        })?;
        Ok(read(&out))
    }
}

/// One step of [`Site::tidy`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TidyStep {
    pub action: Action,
    /// What to do if `action` fails.
    pub undo: Option<Action>,
}

/// What the background thread does on a poll, before it sleeps for [`POLL_INTERVAL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    Sleep,
    /// Say once that checks wait for `curl`.
    LogMissingTransport,
    /// Write the time to the `update-check` file, then fetch the manifest.
    Check,
}

/// The background thread's memory between polls.
pub struct Checker(u64);

impl Checker {
    /// `saved` is the text of the `update-check` file, empty when there is none.
    pub fn new(saved: &str) -> Result<Self, Trap> {
        call(|| unsafe { enq_update_checker_new(saved.as_ptr(), saved.len()) }).map(Self)
    }

    /// `is_allowed` is the user's `check-updates` setting and `now_secs` the Unix time.
    pub fn poll(&mut self, has_transport: bool, is_allowed: bool, saved: &str, now_secs: u64) -> Result<Poll, Trap> {
        let poll = call(|| unsafe {
            enq_update_checker_poll(self.0, has_transport, is_allowed, saved.as_ptr(), saved.len(), now_secs)
        })?;
        Ok(match poll {
            1 => Poll::LogMissingTransport,
            2 => Poll::Check,
            _ => Poll::Sleep,
        })
    }

    /// Whether to tell the user about `found`: once per version.
    pub fn announce(&mut self, found: &Version) -> Result<bool, Trap> {
        let version = json(found);
        call(|| unsafe { enq_update_checker_announce(self.0, version.as_ptr(), version.len()) })
    }
}

impl Drop for Checker {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_update_checker_free(self.0) });
    }
}

/// How to start the updated build or its installer right before this process exits.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    /// A last argument Windows must get without quotes (`raw_arg`), or empty.
    pub raw_arg: String,
    pub env_remove: Vec<String>,
    /// The message for a failed start, to be followed by `: ` and the reason.
    pub error: String,
}

/// What an [`Installer`] asks for next.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum Action {
    /// Take the exclusive `update.lock` and hold it until this process exits or the update fails.
    /// `Denied` when another process has it; `Failed` carries the whole message.
    Lock,
    /// Create a folder, with its missing parents if `parents`.
    MakeDir { path: String, parents: bool },
    /// Create an empty file with a random name. Answer `Path`.
    MakeTempFile { dir: String, prefix: String, suffix: String },
    /// Create a folder with a random name in the first of `dirs` that allows it and, unless that
    /// is empty, lies on the volume of `same_volume_as`. Answer `Path`.
    MakeTempDir { dirs: Vec<String>, prefix: String, same_volume_as: String },
    /// Fetch `url` into `dest`, never more than `size` bytes, and answer `Downloaded`. Windows
    /// asks `host` for `path`; the others run `program` with `args` and hash the file with
    /// [`Sha256`]. `Failed` carries the whole message.
    Download { url: String, host: String, path: String, dest: String, size: u64, program: String, args: Vec<String> },
    /// Run a program without a window and answer `Exited`. A `path_env` that isn't empty is its `PATH`.
    Run { program: String, args: Vec<String>, path_env: String },
    /// Answer `Found`. `follow` looks through a symbolic link.
    Inspect { path: String, follow: bool },
    /// Give `to` the mode of `from` (`0o755` if that can't be read) and the user every right.
    CopyMode { from: String, to: String },
    /// Move a file, replacing `to`.
    Rename { from: String, to: String },
    /// Exchange two folders in one step (`renamex_np` with `RENAME_SWAP`). `Denied` when the user
    /// lacks permission.
    SwapFolders { a: String, b: String },
    Copy { from: String, to: String },
    /// Delete a file, or a folder with all it holds, if there.
    Remove { path: String },
    /// The update is in place: start `launch` and exit.
    Finish { launch: Launch },
    /// The update failed.
    Fail { error: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FileKind {
    Missing,
    File,
    Folder,
    Other,
}

/// How an [`Action`] went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Reply {
    Done,
    Path { path: String },
    Downloaded { bytes: u64, sha256: String },
    /// `output` is the program's error output, then a newline and its standard output if any.
    Exited { ok: bool, output: String },
    Found { kind: FileKind, bytes: u64 },
    /// Not permitted, or already locked.
    Denied { error: String },
    Failed { error: String },
}

/// One verified in-place update, from its lock to [`Action::Finish`] or [`Action::Fail`].
pub struct Installer(u64);

impl Installer {
    pub fn new(config: &Config, current: &Version, release: &Release, site: &Site) -> Result<Self, Trap> {
        let (config, current, release, site) = (json(config), json(current), json(release), json(site));
        let handle = call(|| unsafe {
            enq_update_installer_new(
                config.as_ptr(), config.len(), current.as_ptr(), current.len(), release.as_ptr(), release.len(), site.as_ptr(), site.len(),
            )
        })?;
        assert!(handle != 0, "the core refused an update it should accept");
        Ok(Self(handle))
    }

    /// The first action.
    pub fn start(&mut self) -> Result<Action, Trap> {
        let (_, out) = collected(|sink, context| unsafe { enq_update_installer_start(self.0, sink, context) })?;
        Ok(read(&out))
    }

    /// The action after the last one's reply.
    pub fn next(&mut self, reply: &Reply) -> Result<Action, Trap> {
        let reply = json(reply);
        let (_, out) = collected(|sink, context| unsafe {
            enq_update_installer_next(self.0, reply.as_ptr(), reply.len(), sink, context)
        })?;
        Ok(read(&out))
    }
}

impl Drop for Installer {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_update_installer_free(self.0) });
    }
}

/// A running SHA-256.
pub struct Sha256(u64);

impl Sha256 {
    pub fn new() -> Result<Self, Trap> {
        call(|| unsafe { enq_update_sha256_new() }).map(Self)
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), Trap> {
        call(|| unsafe { enq_update_sha256_push(self.0, bytes.as_ptr(), bytes.len()) }).map(drop)
    }

    /// The digest as lowercase hex.
    pub fn finish(self) -> Result<String, Trap> {
        let (_, digest) = collected(|sink, context| unsafe { enq_update_sha256_finish(self.0, sink, context) })?;
        Ok(text(digest))
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_update_sha256_free(self.0) });
    }
}

/// Whether the live tray took an update requested from `--settings`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum TrayDispatch {
    /// The tray installed and launched the update; Settings should exit.
    Completed,
    /// A live tray reported an error.
    Error { error: String },
    /// No tray runs, so Settings may install the update itself.
    NoTray,
    /// The tray is reachable: send it the request.
    Send,
    /// Look again in 50 ms.
    Retry,
}

/// What a look for the tray's socket or window found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TraySight {
    /// Connected, or the window is there.
    Reached,
    NotYet,
    /// The socket is no socket, another user's, or open to others.
    Unsafe,
    /// [`tray_socket`] gave none.
    NoSocket,
}

/// What to do after looking for the tray for `waited`. `is_running` is whether something holds the
/// tray's lock or mutex. On Unix, check that before connecting.
pub fn tray_dispatch(is_running: bool, sight: TraySight, waited: Duration) -> Result<TrayDispatch, Trap> {
    let sight = json(&sight);
    let waited = u64::try_from(waited.as_millis()).unwrap_or(u64::MAX);
    let (_, out) = collected(|sink, context| unsafe {
        enq_update_tray_dispatch(is_running, sight.as_ptr(), sight.len(), waited, sink, context)
    })?;
    Ok(read(&out))
}

/// Checks the tray's answer to `WM_COPYDATA`; `None` is a message that timed out.
pub fn copydata_result(result: Option<usize>) -> Result<(), Error> {
    let answer = result.unwrap_or_default() as u64;
    message(collected(|sink, context| unsafe { enq_update_copydata_result(result.is_some(), answer, sink, context) })?).map(drop)
}

/// The tray's socket: `preferred` if short enough, or a file in the user's runtime or private
/// temporary folder. Pass an empty folder unless the user alone can open it.
pub fn tray_socket(preferred: &str, runtime_dir: &str, private_dir: &str) -> Result<Option<String>, Trap> {
    let (ok, path) = collected(|sink, context| unsafe {
        enq_update_tray_socket(
            preferred.as_ptr(), preferred.len(), runtime_dir.as_ptr(), runtime_dir.len(), private_dir.as_ptr(), private_dir.len(), sink, context,
        )
    })?;
    Ok(ok.then(|| text(path)))
}

/// An update request for the Windows tray.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrayRequest {
    pub reply_id: String,
    pub release: Release,
}

impl TrayRequest {
    /// The `WM_COPYDATA` payload.
    pub fn encode(&self) -> Result<Vec<u8>, Trap> {
        let request = json(self);
        let (_, out) = collected(|sink, context| unsafe { enq_update_tray_request_encode(request.as_ptr(), request.len(), sink, context) })?;
        Ok(out)
    }
}

/// The tray's answer to a request, without a newline.
pub fn tray_reply(result: Result<(), &str>) -> Result<Vec<u8>, Trap> {
    let error = result.err().map(|error| if error.is_empty() { "The update failed." } else { error }).unwrap_or_default();
    let (_, out) = collected(|sink, context| unsafe { enq_update_tray_reply(error.as_ptr(), error.len(), sink, context) })?;
    Ok(out)
}

/// Reads the tray's answer; `None` is one that never came.
pub fn read_tray_reply(platform: Platform, reply: Option<&str>) -> Result<TrayDispatch, Trap> {
    let platform = json(&platform);
    let answer = reply.unwrap_or_default();
    let (_, out) = collected(|sink, context| unsafe {
        enq_update_read_tray_reply(platform.as_ptr(), platform.len(), reply.is_some(), answer.as_ptr(), answer.len(), sink, context)
    })?;
    Ok(read(&out))
}

/// Whether `id` may name a reply file and event.
pub fn is_reply_id(id: &str) -> Result<bool, Trap> {
    call(|| unsafe { enq_update_is_reply_id(id.as_ptr(), id.len()) })
}

/// Whether tray startup leaves a file of the `updates` folder alone. `age` is `None` when the
/// clock can't tell.
pub fn keeps_leftover(name: &str, age: Option<Duration>) -> Result<bool, Trap> {
    let secs = age.unwrap_or_default().as_secs();
    call(|| unsafe { enq_update_keeps_leftover(name.as_ptr(), name.len(), age.is_some(), secs) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://github.com/example/enquadre/releases";
    const KEY: &str = "RWQziiX0sWvZUbwdB26ZukvTWt5kLMhjO/fNGjBa5Vh4ZZ+9+MqBRo8P";
    const SUMS: &str = "\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  enquadre-0.2.0-linux-amd64.AppImage
a665a45920422f9d417e4867efdc4fb8a04a1f3fff1fa07e998e86f7f7a27ae3  enquadre-0.2.0-macos-arm64.dmg
b5bb9d8014a0f9b1d61e21e796d78dccdf1352f23cd32812f4850b878ae4944c  enquadre-0.2.0-windows-x64-Setup.exe
";
    const SIG: &str = "untrusted comment: signature from minisign secret key
RUQziiX0sWvZUaOC4EtJJ7KMLVV8tj0I76tFjIjKViGW1/jWmXXfruL1h8bnC8GMaGc2zuBwsAajOSUMrpFvdMGX6Wq6hD2oJgk=
trusted comment: enquadre-release:v0.2.0
JAsTvYU7kh8ujFMSliAeKa/Cd73POqhKyQwXKnH+lOKFt/BElxwXNaOlTQaAqM0BLS1b1IcHhUD6tNSOO3lCCw==
";
    const DMG: &str = "enquadre-0.2.0-macos-arm64.dmg";
    const DMG_DIGEST: &str = "a665a45920422f9d417e4867efdc4fb8a04a1f3fff1fa07e998e86f7f7a27ae3";

    fn config() -> Config {
        Config {
            manifest_url: "https://enquadre.example/latest.json".into(),
            releases_url: PAGE.into(),
            public_key: KEY.into(),
            bundle_id: "dev.example.enquadre".into(),
        }
    }

    fn version(tag: &str) -> Version {
        Version::parse(tag).unwrap().unwrap()
    }

    fn release() -> Release {
        let asset = ReleaseAsset { name: DMG.into(), url: format!("{PAGE}/download/v0.2.0/{DMG}"), size: 2_040_288 };
        Release {
            version: version("v0.2.0"),
            url: format!("{PAGE}/tag/v0.2.0"),
            manifest: Some(SignedManifest { sha256sums: SUMS.into(), sha256sums_sig: SIG.into(), assets: vec![asset] }),
        }
    }

    fn mac() -> Site {
        Site {
            platform: Platform::MacOs,
            cpu: "aarch64".into(),
            method: InstallMethod::Direct,
            exe: "/Applications/Enquadre.app/Contents/MacOS/Enquadre".into(),
            has_uninstaller: false,
            appimage: String::new(),
            updates_dir: "/Users/me/updates".into(),
            system_root: String::new(),
            home: "/Users/me".into(),
            temp_dir: "/tmp".into(),
            agent: "Enquadre/0.1.2".into(),
            pid: 42,
        }
    }

    #[test]
    fn update_is_off_by_default() {
        let off = Config::default();
        assert!(!off.is_enabled().unwrap());
        assert_eq!(off.manifest_request(Platform::Linux, "x").unwrap(), None);
        assert_eq!(off.safe_release_url("https://github.com/Microck/enquadre/releases").unwrap(), "");
        assert!(!off.checks_in_background(InstallMethod::Direct).unwrap());
        assert!(!release().can_install(&off, &mac()).unwrap());
        let mut installer = Installer::new(&off, &version("0.1.2"), &release(), &mac()).unwrap();
        assert!(matches!(installer.start().unwrap(), Action::Fail { .. }));
    }

    #[test]
    fn update_versions_parse_and_order() {
        assert_eq!(version("V0.1.10+build.5").to_string(), "0.1.10");
        assert_eq!(version("0.2.0-rc.1").to_string(), "0.2.0-rc.1");
        assert_eq!(version("0.2.0-rc.2").order(&version("0.2.0-rc.10")).unwrap(), Ordering::Less);
        assert_eq!(version("0.2.0").order(&version("0.2.0-rc.10")).unwrap(), Ordering::Greater);
        assert_eq!(version("0.2.0").order(&version("v0.2.0")).unwrap(), Ordering::Equal);
        for bad in ["", "1.2", "01.2.3", "\0", "v"] {
            assert_eq!(Version::parse(bad).unwrap(), None);
        }
    }

    #[test]
    fn update_manifest_becomes_a_release() {
        let line = release().socket_line().unwrap();
        let manifest = std::str::from_utf8(&line).unwrap();
        assert_eq!(config().evaluate(&version("0.1.2"), manifest).unwrap(), Some(release()));
        assert_eq!(config().evaluate(&version("0.2.0"), manifest).unwrap(), None);
        assert_eq!(config().evaluate(&version("0.2.0"), "[]"), Err(Error::Refused("expected JSON object".into())));
        assert_eq!(config().read_socket_request(&line).unwrap(), Some(release()));
        assert_eq!(config().read_socket_request(b"\xff\n").unwrap(), None);
        assert!(release().can_install(&config(), &mac()).unwrap());
        assert_eq!(mac().package().unwrap(), Some(UpdatePackage { kind: PackageKind::MacOsDmg, arch: "arm64".into() }));
    }

    #[test]
    fn update_checks_what_the_server_sent() {
        let request = config().manifest_request(Platform::MacOs, "Enquadre/0.1.2").unwrap().unwrap();
        assert_eq!((&*request.host, &*request.path, &*request.program), ("enquadre.example", "/latest.json", "/usr/bin/curl"));
        assert_eq!((request.args.len(), &*request.args[0]), (13, "-q"));
        assert_eq!(manifest_output(b"{}\n200").unwrap(), "{}");
        assert_eq!(manifest_output(b"{}\n500"), Err(Error::Refused("Update server returned HTTP 500.".into())));
        assert_eq!(manifest_response(200, b"{}").unwrap(), "{}");
        assert!(manifest_response(200, &[b' '; MAX_RESPONSE_BYTES + 1]).is_err());
        assert_eq!(first_line(b"curl: no\xff\nmore", "x").unwrap(), "curl: no\u{fffd}");
    }

    #[test]
    fn update_signatures_verify() {
        assert_eq!(verify_sums(KEY, &version("0.2.0"), SUMS, SIG, DMG).unwrap(), DMG_DIGEST);
        for (key, tag, sums) in [("", "0.2.0", SUMS), (KEY, "0.2.1", SUMS), (KEY, "0.2.0", &SUMS[1..])] {
            assert!(matches!(verify_sums(key, &version(tag), sums, SIG, DMG), Err(Error::Refused(_))));
        }
        let mut hash = Sha256::new().unwrap();
        hash.push(b"12").unwrap();
        hash.push(b"").unwrap();
        hash.push(b"3").unwrap();
        assert_eq!(hash.finish().unwrap(), DMG_DIGEST);
    }

    #[test]
    fn update_knows_the_install_method() {
        let found = InstallContext { flatpak_id: "dev.example.enquadre".into(), ..Default::default() };
        let info = install_info(Platform::Linux, "/tmp/Enquadre", &found).unwrap();
        assert_eq!((info.method, info.is_managed), (InstallMethod::Flatpak, true));
        assert_eq!(info.manager_name.as_deref(), Some("Flatpak"));
        assert_eq!(info.upgrade_command.as_deref(), Some("flatpak update dev.example.enquadre"));
        let info = install_info(Platform::Windows, r"D:\Enquadre.exe", &InstallContext::default()).unwrap();
        assert_eq!((info.method, info.upgrade_command), (InstallMethod::Direct, None));
        assert_eq!(cask_probes("", "0.1.2").unwrap()[0].dir, "/opt/homebrew/Caskroom/enquadre/0.1.2");
    }

    #[test]
    fn update_checker_polls_daily() {
        let mut checker = Checker::new("junk").unwrap();
        assert_eq!(checker.poll(false, true, "", 100).unwrap(), Poll::LogMissingTransport);
        assert_eq!(checker.poll(true, true, "", 100).unwrap(), Poll::Check);
        assert_eq!(checker.poll(true, true, "100\n", 200).unwrap(), Poll::Sleep);
        assert!(checker.announce(&version("0.2.0")).unwrap());
        assert!(!checker.announce(&version("0.2.0")).unwrap());
    }

    /// Answers every action as if it worked. `team` signs the update.
    fn obey(action: &Action, team: &str) -> Reply {
        match action {
            Action::MakeTempDir { dirs, prefix, .. } => Reply::Path { path: format!("{}/{prefix}x", dirs[0]) },
            Action::Download { size, .. } => Reply::Downloaded { bytes: *size, sha256: DMG_DIGEST.into() },
            Action::Run { args, .. } if args[0] == "-dv" => {
                let team = if args[2].starts_with("/Applications/Enquadre.app") { "TEAM1" } else { team };
                Reply::Exited { ok: true, output: format!("Identifier=dev.example.enquadre\nTeamIdentifier={team}\n") }
            }
            Action::Run { .. } => Reply::Exited { ok: true, output: String::new() },
            Action::Inspect { .. } => Reply::Found { kind: FileKind::Folder, bytes: 0 },
            _ => Reply::Done,
        }
    }

    /// Runs an update on a thread of its own, as the app does.
    fn install(team: &'static str) -> Vec<Action> {
        let mut installer = Installer::new(&config(), &version("0.1.2"), &release(), &mac()).unwrap();
        let mut actions = vec![installer.start().unwrap()];
        std::thread::spawn(move || {
            while !matches!(actions.last(), Some(Action::Finish { .. } | Action::Fail { .. })) && actions.len() < 50 {
                let next = installer.next(&obey(actions.last().unwrap(), team)).unwrap();
                actions.push(next);
            }
            actions
        })
        .join()
        .unwrap()
    }

    #[test]
    fn update_installs_step_by_step() {
        let actions = install("TEAM1");
        assert_eq!(actions[0], Action::Lock);
        assert!(actions.contains(&Action::SwapFolders {
            a: "/Applications/.enquadre-update-x/Enquadre.app".into(),
            b: "/Applications/Enquadre.app".into(),
        }));
        let Some(Action::Finish { launch }) = actions.last() else { panic!("{:?}", actions.last()) };
        assert_eq!((&*launch.program, &*launch.args[1]), ("/usr/bin/open", "/Applications/Enquadre.app"));

        let actions = install("TEAM2");
        assert!(!actions.iter().any(|action| matches!(action, Action::SwapFolders { .. })));
        assert_eq!(actions.last(), Some(&Action::Fail { error: "Updated app signing team does not match the installed app.".into() }));
    }

    #[test]
    fn update_requests_reach_the_tray() {
        let request = TrayRequest { reply_id: "12-1".into(), release: release() };
        assert_eq!(config().read_tray_request(&request.encode().unwrap()).unwrap(), Some(request));
        assert_eq!(config().read_tray_request(b"{}").unwrap(), None);
        assert!(is_reply_id("12-1").unwrap() && !is_reply_id("../evil").unwrap());

        let reply = String::from_utf8(tray_reply(Err("Busy.")).unwrap()).unwrap();
        assert_eq!(read_tray_reply(Platform::Linux, Some(&reply)).unwrap(), TrayDispatch::Error { error: "Busy.".into() });
        let reply = String::from_utf8(tray_reply(Ok(())).unwrap()).unwrap();
        assert_eq!(read_tray_reply(Platform::Windows, Some(&reply)).unwrap(), TrayDispatch::Completed);
        assert!(matches!(read_tray_reply(Platform::Windows, None).unwrap(), TrayDispatch::Error { .. }));

        assert_eq!(tray_dispatch(true, TraySight::NotYet, Duration::ZERO).unwrap(), TrayDispatch::Retry);
        assert_eq!(tray_dispatch(true, TraySight::Reached, Duration::ZERO).unwrap(), TrayDispatch::Send);
        assert_eq!(tray_dispatch(false, TraySight::NotYet, Duration::MAX).unwrap(), TrayDispatch::NoTray);
        assert_eq!(copydata_result(Some(COPYDATA_ACCEPTED)), Ok(()));
        assert_eq!(copydata_result(Some(COPYDATA_BUSY)), Err(Error::Refused("An update is already in progress.".into())));
        assert!(copydata_result(None).is_err());

        let long = "x".repeat(200);
        assert_eq!(tray_socket(&long, "/run/user/1", "").unwrap().as_deref(), Some("/run/user/1/enquadre-tray.sock"));
        assert_eq!(tray_socket(&long, "", "").unwrap(), None);
        assert!(keeps_leftover("reply-1.json", Some(Duration::from_secs(5))).unwrap());
        assert!(!keeps_leftover("reply-1.json", None).unwrap());
    }

    #[test]
    fn update_exports_refuse_bad_arguments() {
        let bad = b"\xff{";
        let (ptr, len) = (bad.as_ptr(), bad.len());
        let good = json(&config());
        let (config, config_len) = (good.as_ptr(), good.len());
        assert!(!call(|| unsafe { enq_update_is_enabled(ptr, len) }).unwrap());
        assert_eq!(call(|| unsafe { enq_update_version_order(ptr, len, ptr, len) }).unwrap(), -2);
        assert!(!call(|| unsafe { enq_update_can_install(config, config_len, ptr, len, ptr, len) }).unwrap());
        assert_eq!(call(|| unsafe { enq_update_installer_new(config, config_len, ptr, len, ptr, len, ptr, len) }).unwrap(), 0);
        let evaluated = collected(|sink, context| unsafe { enq_update_evaluate(config, config_len, ptr, len, ptr, len, sink, context) });
        assert_eq!(evaluated.unwrap(), (-2, vec![]));
        let package = collected(|sink, context| unsafe { enq_update_package(ptr, len, sink, context) });
        assert_eq!(package.unwrap(), (false, vec![]));
        for handle in [0, 1, u64::MAX] {
            let started = collected(|sink, context| unsafe { enq_update_installer_start(handle, sink, context) });
            assert_eq!(started.unwrap(), (false, vec![]));
            assert!(!call(|| unsafe { enq_update_installer_free(handle) }).unwrap());
            assert_eq!(call(|| unsafe { enq_update_checker_poll(handle, true, true, ptr, len, 0) }).unwrap(), -1);
            assert!(!call(|| unsafe { enq_update_sha256_push(handle, ptr, len) }).unwrap());
        }
        // A reply that is no JSON leaves the update where it was.
        let mut installer = Installer::new(&super::tests::config(), &version("0.1.2"), &release(), &mac()).unwrap();
        installer.start().unwrap();
        let replied = collected(|sink, context| unsafe { enq_update_installer_next(installer.0, ptr, len, sink, context) });
        assert_eq!(replied.unwrap(), (false, vec![]));
        assert!(matches!(installer.next(&Reply::Done).unwrap(), Action::Run { .. }));
    }
}
