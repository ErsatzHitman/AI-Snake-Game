//! A pretend computer that runs an installer's actions, with real signatures and digests and a file
//! system that can fail at any step.

use enquadre_core::update::*;
use minisign::KeyPair;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
    sync::LazyLock,
};

pub const PAGE: &str = "https://enquadre.example/releases";
const BUNDLE: &str = "dev.example.enquadre";
const CORE: &str = "enquadre_core.dll";
const RUNTIME: &str = "vcruntime140.dll";
const TEAM: &str = "TEAM1";

static KEYS: LazyLock<KeyPair> = LazyLock::new(|| KeyPair::generate_unencrypted_keypair().unwrap());

pub fn public_key() -> String {
    KEYS.pk.to_base64()
}

/// A `.minisig` file for `data`.
pub fn sign(data: &str, comment: &str) -> String {
    minisign::sign(Some(&KEYS.pk), &KEYS.sk, data.as_bytes(), Some(comment), Some("signature")).unwrap().into_string()
}

pub fn digest(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn config() -> Config {
    Config {
        manifest_url: "https://enquadre.example/latest.json".into(),
        releases_url: PAGE.into(),
        public_key: public_key(),
        bundle_id: BUNDLE.into(),
    }
}

pub fn version(text: &str) -> Version {
    Version::parse(text).unwrap().unwrap()
}

/// The five ways to install an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Setup,
    Portable,
    App,
    Image,
    Tar,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Setup, Kind::Portable, Kind::App, Kind::Image, Kind::Tar];

    fn asset(self, version: &Version) -> String {
        match self {
            Kind::Setup => format!("enquadre-{version}-windows-x64-Setup.exe"),
            Kind::Portable => format!("enquadre-{version}-windows-x64-portable.zip"),
            Kind::App => format!("enquadre-{version}-macos-arm64.dmg"),
            Kind::Image => format!("enquadre-{version}-linux-amd64.AppImage"),
            Kind::Tar => format!("enquadre-{version}-linux-amd64.tar.xz"),
        }
    }
}

/// How something in a package or an install folder looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Thing {
    #[default]
    Whole,
    Missing,
    Empty,
    Folder,
}

/// One computer and one release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    pub kind: Kind,
    /// Beside the installed executable.
    pub has_core: bool,
    pub has_runtime: bool,
    pub has_license: bool,
    /// `.old` files of an earlier update, one bit each for executable, core and runtime.
    pub stale: u8,
    /// In the package.
    pub exe: Thing,
    pub core: Thing,
    pub runtime: Thing,
    pub license: Thing,
    /// The tarball has its files at the top.
    pub is_loose: bool,
    /// The bundle's folder belongs to the administrator.
    pub needs_admin: bool,
}

impl Scene {
    pub fn plain(kind: Kind) -> Scene {
        Scene {
            kind,
            has_core: true,
            has_runtime: true,
            has_license: true,
            stale: 0,
            exe: Thing::Whole,
            core: Thing::Whole,
            runtime: Thing::Whole,
            license: Thing::Whole,
            is_loose: false,
            needs_admin: false,
        }
    }
}

/// What goes wrong at one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    /// Nothing happens.
    Fails,
    Denied,
    /// It stops halfway and says so: a full disk, a killed program.
    Halfway,
    /// A program runs and reports failure without having done anything.
    Refuses,
    /// The download is something else.
    Corrupt,
    /// The n-th command of the administrator's script fails, one bit each.
    Script(u8),
}

pub struct Machine {
    pub scene: Scene,
    pub site: Site,
    pub release: Release,
    pub files: BTreeMap<String, String>,
    pub folders: BTreeSet<String>,
    pub mounted: Option<String>,
    pub before: BTreeMap<String, String>,
    /// The names of the actions so far.
    pub log: Vec<&'static str>,
    /// Whether a cleanup step failed, which may leave files behind.
    pub is_cleanup_broken: bool,
    /// Files of running programs. Windows can rename them, but neither delete nor replace them.
    pub in_use: BTreeSet<String>,
    /// Holds a macOS computer's files, so its administrator's script can really run.
    root: Option<tempfile::TempDir>,
    temp_names: u32,
}

fn name(action: &Action) -> &'static str {
    match action {
        Action::Lock => "lock",
        Action::MakeDir { .. } => "mkdir",
        Action::MakeTempFile { .. } | Action::MakeTempDir { .. } => "temp",
        Action::Download { .. } => "download",
        Action::Run { program, args, .. } if program.ends_with("hdiutil") => if args[0] == "attach" { "attach" } else { "detach" },
        Action::Run { program, .. } => {
            let tools = ["tar.exe", "codesign", "ditto", "xattr", "osascript", "touch", "tar"];
            tools.into_iter().find(|tool| program.ends_with(tool)).unwrap_or("run")
        }
        Action::Inspect { .. } => "inspect",
        Action::CopyMode { .. } => "mode",
        Action::Rename { .. } => "rename",
        Action::SwapFolders { .. } => "swap",
        Action::Remove { .. } => "remove",
        Action::Finish { .. } => "finish",
        Action::Fail { .. } => "fail",
    }
}

const PACKAGE: &str = "the package";

/// The release for every system. Signing takes a while, so it is done once.
static RELEASE: LazyLock<Release> = LazyLock::new(|| {
    let new = version("0.2.0");
    let assets: Vec<ReleaseAsset> = Kind::ALL.map(|kind| kind.asset(&new)).into_iter()
        .map(|name| ReleaseAsset { url: format!("{PAGE}/download/v{new}/{name}"), name, size: PACKAGE.len() as u64 })
        .collect();
    let sums: String = assets.iter().map(|asset| format!("{}  {}\n", digest(PACKAGE.as_bytes()), asset.name)).collect();
    let sha256sums_sig = sign(&sums, "enquadre-release:v0.2.0");
    Release {
        url: format!("{PAGE}/tag/v0.2.0"),
        version: new,
        manifest: Some(SignedManifest { sha256sums: sums, sha256sums_sig, assets }),
    }
});

/// For the files of a Mac: in memory where the system has such a folder.
fn fast_folder() -> std::path::PathBuf {
    let memory = Path::new("/dev/shm");
    if memory.is_dir() { memory.into() } else { std::env::temp_dir() }
}

impl Machine {
    pub fn new(scene: Scene) -> Machine {
        let kind = scene.kind;
        let is_windows = matches!(kind, Kind::Setup | Kind::Portable);
        let root = (kind == Kind::App).then(|| tempfile::Builder::new().prefix("it's \"a\" $HOME `x`\\ ").tempdir_in(fast_folder()).unwrap());
        let applications = root.as_ref().map(|root| root.path().join("Applications").to_str().unwrap().to_owned()).unwrap_or_default();
        let (exe, appimage) = match kind {
            Kind::Setup | Kind::Portable => (r"D:\My Tools\Enquadre (2).exe".into(), String::new()),
            Kind::App => (format!("{applications}/Enquadre.app/Contents/MacOS/Enquadre"), String::new()),
            Kind::Image => ("/tmp/.mount_x/usr/bin/Enquadre".into(), "/home/me/apps/Enquadre.AppImage".into()),
            Kind::Tar => ("/opt/enquadre/Enquadre".into(), String::new()),
        };
        let site = Site {
            platform: if is_windows { Platform::Windows } else if kind == Kind::App { Platform::MacOs } else { Platform::Linux },
            cpu: if kind == Kind::App { "aarch64" } else { "x86_64" }.into(),
            method: if kind == Kind::Image { InstallMethod::AppImage } else { InstallMethod::Direct },
            exe,
            has_uninstaller: kind == Kind::Setup,
            appimage,
            updates_dir: if is_windows { r"C:\Users\me\updates" } else { "/home/me/.config/enquadre/updates" }.into(),
            system_root: if is_windows { r"C:\Windows".into() } else { String::new() },
            home: root.as_ref().map(|root| root.path().join("home").to_str().unwrap().to_owned()).unwrap_or_default(),
            temp_dir: "/tmp".into(),
            agent: "Enquadre/0.1.2".into(),
            pid: 42,
        };
        let mut machine = Machine {
            scene,
            site,
            release: RELEASE.clone(),
            files: BTreeMap::new(),
            folders: BTreeSet::new(),
            mounted: None,
            before: BTreeMap::new(),
            log: Vec::new(),
            is_cleanup_broken: false,
            in_use: BTreeSet::new(),
            root,
            temp_names: 0,
        };
        machine.furnish(&applications);
        machine.before = machine.files.clone();
        machine.run_app();
        machine
    }

    fn furnish(&mut self, applications: &str) {
        let scene = self.scene.clone();
        let mut put = |path: String, text: &str| {
            self.files.insert(path, text.into());
        };
        match scene.kind {
            Kind::App => {
                put(self.site.exe.clone(), "old");
                put(format!("{applications}/Enquadre.app/Contents/Resources/old only"), "old");
                put(format!("{applications}/Other.app/Contents/Info.plist"), "other");
            }
            _ => {
                let target = if scene.kind == Kind::Image { &self.site.appimage } else { &self.site.exe };
                put(target.clone(), "old");
                let folder = target.rsplit_once(['/', '\\']).unwrap().0.to_owned() + if self.site.platform == Platform::Windows { "\\" } else { "/" };
                put(format!("{folder}notes.txt"), "mine");
                if scene.kind == Kind::Portable {
                    if scene.has_core {
                        put(format!("{folder}{CORE}"), "old");
                    }
                    if scene.has_runtime {
                        put(format!("{folder}{RUNTIME}"), "old");
                    }
                    for (bit, path) in [target.clone(), format!("{folder}{CORE}"), format!("{folder}{RUNTIME}")].into_iter().enumerate() {
                        if scene.stale >> bit & 1 == 1 {
                            put(format!("{path}.old"), "older");
                        }
                    }
                }
                if scene.has_license {
                    put(format!("{folder}LICENSE{}", if scene.kind == Kind::Portable { ".txt" } else { "" }), "old license");
                }
            }
        }
        if scene.kind == Kind::Tar {
            put("/bin/tar".into(), "tar");
        }
        for path in self.files.keys().cloned().collect::<Vec<_>>() {
            self.add_parents(&path);
        }
        let more = if self.site.platform == Platform::Windows { r"C:\Users\me\x" } else { "/home/me/x" };
        self.add_parents(more);
        let home = format!("{}/x", self.site.home);
        self.add_parents(&home);
    }

    fn add_parents(&mut self, path: &str) {
        let mut path = path;
        while let Some((parent, _)) = path.rsplit_once(['/', '\\']) {
            self.folders.insert(parent.into());
            path = parent;
        }
    }

    pub fn installer(&self) -> Installer {
        Installer::new(&config(), &version("0.1.2"), &self.release, &self.site).unwrap()
    }

    /// What an update replaces: the executable, the AppImage or the bundle, then its libraries.
    pub fn parts(&self) -> Vec<String> {
        let site = &self.site;
        match self.scene.kind {
            Kind::App => vec![site.exe.strip_suffix("/Contents/MacOS/Enquadre").unwrap().into()],
            Kind::Image => vec![site.appimage.clone()],
            Kind::Tar | Kind::Setup => vec![site.exe.clone()],
            Kind::Portable => {
                let folder = site.exe.rsplit_once('\\').unwrap().0;
                vec![site.exe.clone(), format!("{folder}\\{CORE}"), format!("{folder}\\{RUNTIME}")]
            }
        }
    }

    /// Everything at or under `path`, by the rest of its path.
    pub fn tree(files: &BTreeMap<String, String>, path: &str) -> BTreeMap<String, String> {
        files.iter().filter_map(|(file, text)| {
            let rest = file.strip_prefix(path)?;
            (rest.is_empty() || rest.starts_with(['/', '\\'])).then(|| (rest.to_owned(), text.clone()))
        }).collect()
    }

    fn has(&self, path: &str) -> bool {
        self.folders.contains(path) || self.files.contains_key(path)
    }

    fn delete(&mut self, path: &str) {
        for file in Self::tree(&self.files, path).keys() {
            self.files.remove(&format!("{path}{file}"));
        }
        self.folders.retain(|folder| folder != path && !folder.strip_prefix(path).is_some_and(|rest| rest.starts_with(['/', '\\'])));
    }

    fn put(&mut self, path: &str, text: &str) {
        self.files.insert(path.into(), text.into());
        self.add_parents(path);
    }

    fn put_tree(&mut self, path: &str, tree: BTreeMap<String, String>) {
        self.folders.insert(path.into());
        for (rest, text) in tree {
            self.put(&format!("{path}{rest}"), &text);
        }
    }

    fn unpack(&mut self, path: &str, thing: Thing, text: &str) {
        match thing {
            Thing::Whole => self.put(path, text),
            Thing::Missing => {}
            Thing::Empty => self.put(path, ""),
            Thing::Folder => drop(self.folders.insert(path.into())),
        }
    }

    /// Runs `action`, unless `fault` gets in its way.
    pub fn run(&mut self, action: &Action, fault: Option<Fault>) -> Reply {
        self.log.push(name(action));
        let failed = || Reply::Failed { error: "boom".into() };
        let is_run = matches!(action, Action::Run { .. });
        if fault.is_some() && (matches!(action, Action::Remove { .. }) || name(action) == "detach") {
            self.is_cleanup_broken = true;
        }
        match fault {
            Some(Fault::Fails) => return failed(),
            Some(Fault::Denied) if !is_run => return Reply::Denied { error: "not permitted".into() },
            Some(Fault::Denied | Fault::Refuses) => return if is_run { exited(false) } else { failed() },
            _ => {}
        }
        let halfway = fault == Some(Fault::Halfway);
        match action {
            Action::Lock => if halfway { failed() } else { Reply::Done },
            Action::MakeDir { path, parents } => {
                let parent = path.rsplit_once(['/', '\\']).unwrap().0.to_owned();
                if halfway || !parents && (!self.has(&parent) || self.has(path)) {
                    return failed();
                }
                self.add_parents(path);
                self.folders.insert(path.clone());
                Reply::Done
            }
            Action::MakeTempFile { dir, prefix, suffix } => {
                if halfway || !self.folders.contains(dir) {
                    return failed();
                }
                let path = self.temp_path(dir, prefix, suffix);
                self.put(&path, "");
                Reply::Path { path }
            }
            Action::MakeTempDir { dirs, prefix, .. } => {
                let Some(dir) = dirs.iter().find(|dir| self.folders.contains(*dir) && !(self.scene.needs_admin && dir.ends_with("Applications")))
                    .cloned().filter(|_| !halfway) else { return failed() };
                let path = self.temp_path(&dir, prefix, "");
                self.folders.insert(path.clone());
                Reply::Path { path }
            }
            Action::Download { url, dest, size, .. } => {
                let parent = dest.rsplit_once(['/', '\\']).unwrap().0;
                assert!(self.folders.contains(parent), "downloads into {parent}");
                assert!(url.starts_with(PAGE) && *size == PACKAGE.len() as u64);
                match fault {
                    Some(Fault::Corrupt) => {
                        self.put(dest, "not package");
                        Reply::Downloaded { bytes: 11, sha256: digest(b"not package") }
                    }
                    Some(_) => {
                        self.put(dest, "the pac");
                        failed()
                    }
                    None => {
                        self.put(dest, PACKAGE);
                        Reply::Downloaded { bytes: PACKAGE.len() as u64, sha256: digest(PACKAGE.as_bytes()).to_uppercase() }
                    }
                }
            }
            Action::Run { program, args, .. } => self.program(program, args, fault),
            Action::Inspect { path, .. } => {
                if halfway {
                    return failed();
                }
                match self.files.get(path) {
                    Some(text) => Reply::Found { kind: FileKind::File, bytes: text.len() as u64 },
                    None if self.folders.contains(path) => Reply::Found { kind: FileKind::Folder, bytes: 0 },
                    None => Reply::Found { kind: FileKind::Missing, bytes: 0 },
                }
            }
            Action::CopyMode { to, .. } => if halfway || !self.files.contains_key(to) { failed() } else { Reply::Done },
            Action::Rename { from, to } => {
                // One step on a real disk too: it can't stop halfway.
                if halfway || !self.has(from) || self.folders.contains(to) || self.in_use.contains(to) {
                    return failed();
                }
                if self.in_use.remove(from) {
                    self.in_use.insert(to.clone());
                }
                let tree = Self::tree(&self.files, from);
                self.delete(from);
                for (rest, text) in tree {
                    self.put(&format!("{to}{rest}"), &text);
                }
                Reply::Done
            }
            Action::SwapFolders { a, b } => {
                if self.scene.needs_admin {
                    return Reply::Denied { error: "not permitted".into() };
                }
                if halfway || !self.folders.contains(a) || !self.folders.contains(b) {
                    return failed();
                }
                let (first, second) = (Self::tree(&self.files, a), Self::tree(&self.files, b));
                self.delete(a);
                self.delete(b);
                self.put_tree(a, second);
                self.put_tree(b, first);
                Reply::Done
            }
            Action::Remove { path } => {
                if self.in_use.contains(path) || self.mounted.as_ref().is_some_and(|mount| mount.starts_with(path.as_str())) {
                    self.is_cleanup_broken = true;
                    return failed();
                }
                if halfway {
                    if let Some(rest) = Self::tree(&self.files, path).into_keys().next() {
                        self.files.remove(&format!("{path}{rest}"));
                    }
                    return failed();
                }
                self.delete(path);
                Reply::Done
            }
            Action::Finish { .. } | Action::Fail { .. } => unreachable!("the update is over"),
        }
    }

    fn temp_path(&mut self, dir: &str, prefix: &str, suffix: &str) -> String {
        self.temp_names += 1;
        let slash = if self.site.platform == Platform::Windows { '\\' } else { '/' };
        format!("{dir}{slash}{prefix}{}{suffix}", self.temp_names)
    }

    fn program(&mut self, program: &str, args: &[String], fault: Option<Fault>) -> Reply {
        let is_halfway = fault == Some(Fault::Halfway);
        let scene = self.scene.clone();
        let argument = |flag: &str| args.iter().position(|arg| arg == flag).map(|at| args[at + 1].clone()).unwrap();
        match name(&Action::Run { program: program.into(), args: args.into(), path_env: String::new() }) {
            "tar.exe" | "tar" => {
                assert_eq!(self.files.get(&args[1]).map(String::as_str), Some(PACKAGE), "unpacks what it verified");
                let into = argument("-C");
                assert!(self.folders.contains(&into));
                if scene.kind == Kind::Portable {
                    for (file, thing) in [(CORE, scene.core), ("Enquadre.exe", scene.exe), (RUNTIME, scene.runtime)] {
                        self.unpack(&format!("{into}\\{file}"), thing, "new");
                        if is_halfway {
                            return exited(false);
                        }
                    }
                    self.unpack(&format!("{into}\\LICENSE.txt"), scene.license, "new license");
                } else {
                    let inner = if scene.is_loose { into } else { format!("{into}/enquadre-0.2.0-linux-amd64") };
                    self.unpack(&format!("{inner}/Enquadre"), scene.exe, "new");
                    if is_halfway {
                        return exited(false);
                    }
                    self.unpack(&format!("{inner}/LICENSE"), scene.license, "new license");
                }
                exited(true)
            }
            "attach" => {
                assert_eq!(self.files.get(args.last().unwrap()).map(String::as_str), Some(PACKAGE), "mounts what it verified");
                if is_halfway {
                    return exited(false);
                }
                let mount = argument("-mountpoint");
                assert!(self.folders.contains(&mount));
                match scene.exe {
                    Thing::Whole => {
                        self.put(&format!("{mount}/Enquadre.app/Contents/MacOS/Enquadre"), "new");
                        self.put(&format!("{mount}/Enquadre.app/Contents/Resources/new only"), "new");
                    }
                    thing => self.unpack(&format!("{mount}/Enquadre.app"), thing, ""),
                }
                self.mounted = Some(mount);
                exited(true)
            }
            "detach" => {
                let mount = args.last().unwrap();
                assert_eq!(self.mounted.as_ref(), Some(mount));
                if is_halfway {
                    return exited(false);
                }
                self.delete(mount);
                self.folders.insert(mount.clone());
                self.mounted = None;
                exited(true)
            }
            "codesign" if args[0] == "--verify" => exited(!is_halfway && !Self::tree(&self.files, args.last().unwrap()).is_empty()),
            "codesign" => {
                let error = format!("Identifier={BUNDLE}\nTeamIdentifier={TEAM}\n");
                Reply::Exited { ok: !is_halfway, output: error }
            }
            "ditto" => {
                let mut tree = Self::tree(&self.files, &args[0]);
                if is_halfway {
                    tree.pop_first();
                }
                self.put_tree(&args[1], tree);
                exited(!is_halfway)
            }
            "osascript" => self.administrate(&args[1], fault),
            "xattr" | "touch" => exited(!is_halfway),
            other => panic!("runs {other}: {program} {args:?}"),
        }
    }

    /// Runs the administrator's script for real, on copies of the files it is about, with `mv` and
    /// `rm` commands that can fail.
    fn administrate(&mut self, script: &str, fault: Option<Fault>) -> Reply {
        let root = self.root.as_ref().unwrap().path().to_owned();
        let shell = script.strip_prefix("do shell script \"").and_then(|rest| rest.strip_suffix("\" with administrator privileges")).unwrap();
        let mut plain = String::new();
        let mut chars = shell.chars();
        while let Some(c) = chars.next() {
            assert_ne!(c, '"', "the script ends its string early");
            plain.push(if c == '\\' { chars.next().unwrap() } else { c });
        }
        let tools = tempfile::tempdir_in(fast_folder()).unwrap();
        let faults = match fault {
            Some(Fault::Script(bits)) => bits,
            Some(_) => 0b10,
            None => 0,
        };
        // Shell functions: a program written just now can't always be started, because another thread's
        // child may still have it open.
        let functions = ["mv", "rm"].map(|tool| {
            // Every command takes the next bit of the faults.
            format!(
                "{tool}() {{ read bits < '{0}/bits'; echo $((bits >> 1)) > '{0}/bits'; if [ $((bits & 1)) = 1 ]; then echo no >&2; return 1; fi; command {tool} \"$@\"; }}\n",
                tools.path().display()
            )
        });
        fs::write(tools.path().join("bits"), format!("{faults}\n")).unwrap();
        let inside = |path: &String| Path::new(path).starts_with(&root);
        for folder in self.folders.iter().filter(|path| inside(path)) {
            fs::create_dir_all(folder).unwrap();
        }
        for (path, text) in self.files.iter().filter(|(path, _)| inside(path)) {
            fs::write(path, text).unwrap();
        }
        let output = Command::new("/bin/sh").args(["-c", &(functions.concat() + &plain)]).env("PATH", "/usr/bin:/bin").current_dir("/").output().unwrap();
        self.files.retain(|path, _| !Path::new(path).starts_with(&root));
        self.folders.retain(|path| !Path::new(path).starts_with(&root));
        self.folders.insert(root.to_str().unwrap().into());
        let mut left = vec![root.clone()];
        while let Some(folder) = left.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let text = path.to_str().unwrap().to_owned();
                if path.is_dir() {
                    self.folders.insert(text);
                    left.push(path);
                } else {
                    self.files.insert(text, fs::read_to_string(&path).unwrap());
                }
            }
        }
        for entry in fs::read_dir(&root).unwrap() {
            fs::remove_dir_all(entry.unwrap().path()).unwrap();
        }
        Reply::Exited { ok: output.status.success(), output: String::from_utf8_lossy(&output.stderr).into_owned() }
    }

    /// Whether every part is as it was.
    pub fn is_old(&self) -> bool {
        self.parts().iter().all(|part| Self::tree(&self.files, part) == Self::tree(&self.before, part))
    }

    /// Whether every part is the release's; what the release lacks is as it was.
    pub fn is_new(&self) -> bool {
        let scene = &self.scene;
        let parts = self.parts();
        match scene.kind {
            Kind::App => {
                let want = ["/Contents/MacOS/Enquadre", "/Contents/Resources/new only"].map(|path| (path.to_owned(), "new".to_owned()));
                Self::tree(&self.files, &parts[0]) == want.into()
            }
            Kind::Portable => parts.iter().zip([scene.exe, scene.core, scene.runtime]).all(|(part, thing)| {
                let want = if thing == Thing::Missing { self.before.get(part).map(String::as_str) } else { Some("new") };
                self.files.get(part).map(String::as_str) == want
            }),
            _ => self.files.get(&parts[0]).map(String::as_str) == Some(if scene.kind == Kind::Image { PACKAGE } else { "new" }),
        }
    }

    /// The old files that are neither in place nor in a backup the user can find.
    pub fn lost(&self) -> Vec<String> {
        self.parts().into_iter().filter(|part| {
            let old = Self::tree(&self.before, part);
            let copies = self.files.keys().filter(|path| path.contains(".old")).map(|path| {
                let end = path.find(".old").unwrap() + 4;
                let end = if path[end..].starts_with(".app") { end + 4 } else { end };
                path[..end].to_owned()
            });
            !old.is_empty() && !std::iter::once(part.clone()).chain(copies).any(|copy| Self::tree(&self.files, &copy) == old)
        }).collect()
    }

    /// The installed copy starts, so its files are in use.
    fn run_app(&mut self) {
        if self.scene.kind == Kind::Portable {
            let parts = self.parts();
            self.in_use.extend(parts.into_iter().filter(|part| self.files.contains_key(part)));
        }
    }

    /// The app starts again and does what the tray does then. Another window of the last one may
    /// still be open.
    pub fn restart(&mut self, has_window: bool) {
        self.restart_with(has_window, &BTreeMap::new());
    }

    /// [`Machine::restart`] while things fail.
    pub fn restart_with(&mut self, has_window: bool, faults: &BTreeMap<usize, Fault>) {
        if !has_window {
            self.in_use.clear();
        }
        self.run_app();
        self.delete(&self.site.updates_dir.clone());
        self.tidy(faults);
    }

    /// What the app does at its start and before each update; the n-th action has the n-th fault.
    pub fn tidy(&mut self, faults: &BTreeMap<usize, Fault>) {
        let mut count = 0;
        // An AppImage runs from its own mount.
        let is_there = self.scene.kind == Kind::Image || self.files.contains_key(&self.site.exe);
        for folder in self.site.staging_folders().unwrap() {
            let inside = format!("{folder}{}", if self.site.platform == Platform::Windows { '\\' } else { '/' });
            let names: BTreeSet<String> = self.files.keys().chain(&self.folders).filter_map(|path| path.strip_prefix(&inside)?.split(['/', '\\']).next().map(String::from)).collect();
            for step in self.site.tidy(&folder, &names.into_iter().collect::<Vec<_>>(), is_there).unwrap() {
                let mut run = |action: &Action| {
                    count += 1;
                    self.run(action, faults.get(&(count - 1)).copied()) == Reply::Done
                };
                if !run(&step.action) {
                    step.undo.iter().for_each(|undo| _ = run(undo));
                    break;
                }
            }
        }
    }

    /// Where the old app is, when it is only in a staging folder.
    pub fn set_aside(&self) -> Option<String> {
        let path = self.files.keys().find(|path| path.contains("Enquadre.old.app/Contents/MacOS/"))?;
        Some(path[..path.find("/Contents").unwrap()].to_owned())
    }

    /// Whether the app can start: Windows wants its libraries too.
    pub fn can_start(&self) -> bool {
        self.parts().iter().all(|part| Self::tree(&self.before, part).is_empty() || !Self::tree(&self.files, part).is_empty())
    }

    /// Whether the copy can start and has libraries of its own version.
    pub fn is_sound(&self) -> bool {
        if self.scene.kind != Kind::Portable {
            return self.is_old() || self.is_new();
        }
        let is_old_exe = self.files.get(&self.site.exe).is_some_and(|text| text == "old");
        // A library where there was none does no harm to the old version.
        let keeps_old = self.parts().iter().all(|part| self.before.get(part).is_none_or(|text| self.files.get(part) == Some(text)));
        self.is_new() || is_old_exe && keeps_old
    }

    /// Files and folders that only the update could have made.
    pub fn leftovers(&self) -> Vec<&String> {
        self.files.keys().chain(&self.folders).filter(|path| path.contains(".enquadre-update-") || path.contains(r"updates\setup-")).collect()
    }

    /// Whether the license is a whole one, wherever there was one.
    pub fn has_whole_license(&self) -> bool {
        let folder = self.site.exe.rsplit_once(['/', '\\']).unwrap().0;
        ["LICENSE", "LICENSE.txt"].into_iter().all(|name| {
            let is_ours = |path: &&String| path.strip_prefix(folder).is_some_and(|rest| rest.get(1..) == Some(name));
            let text = |files: &BTreeMap<String, String>| files.keys().find(is_ours).map(|path| files[path].clone());
            let now = text(&self.files);
            now == text(&self.before) || now.is_some_and(|text| text == "new license")
        })
    }

    /// The first difference among files that no update may touch.
    pub fn trampled(&self) -> Option<String> {
        self.before.iter().find(|(path, text)| {
            let is_mine = path.contains("notes.txt") || path.contains("Other.app");
            is_mine && self.files.get(*path) != Some(text)
        }).map(|(path, _)| path.clone())
    }
}

fn exited(ok: bool) -> Reply {
    Reply::Exited { ok, output: String::new() }
}

pub fn is_final(action: &Action) -> bool {
    matches!(action, Action::Finish { .. } | Action::Fail { .. })
}
