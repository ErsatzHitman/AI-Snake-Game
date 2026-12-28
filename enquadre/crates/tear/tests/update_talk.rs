//! What Settings, the tray and the background thread make of each other's words, of a wrong clock and
//! of the copy they run from, checked against the original.

#[path = "../src/update/disk.rs"]
#[allow(dead_code)]
mod disk;

use disk::*;
use enquadre_core::update::*;
use serde_json::{Value, json};
use std::time::Duration;
use tear_pbt::prelude::*;
#[cfg(unix)]
use std::path::{Component, Path, PathBuf};

const PLATFORMS: [Platform; 3] = [Platform::Windows, Platform::MacOs, Platform::Linux];
#[cfg(unix)]
const METHODS: [InstallMethod; 8] = [
    InstallMethod::Direct, InstallMethod::AppImage, InstallMethod::HomebrewCask, InstallMethod::HomebrewFormula, InstallMethod::Scoop, InstallMethod::Flatpak, InstallMethod::Snap, InstallMethod::DistroPackage,
];

fn words(bits: &'static [&'static str], most: usize) -> Gen<String> {
    gens::vec(gens::constant_from(bits.iter().copied()), 0..=most).map(|bits| bits.concat())
}

// ---- from Settings to the tray ------------------------------------------------------------------

/// Whatever fits into a manifest and is offered in Settings also fits into the request for the tray.
#[tear_pbt::test]
fn every_offered_release_reaches_the_tray() {
    let filler = gens::constant_from(["a", "\\n", "\\b", "\\u0001", "\u{7f}", "é", "👩‍👩‍👧", "\\\"", "\\/", "\u{2028}", "a  b.zip\\n"]);
    let room = gens::one_of(vec![gens::usize_range(0..=400), gens::constant_from([100_000, MAX_RESPONSE_BYTES])]);
    let filled = gens::constant_from(["sha256sums", "sha256sums_sig", "assets"]);
    property(gens::tuple((filler, room, filled, gens::u32_range(0..=60), bool::arbitrary())), |cx, (filler, room, filled, spare, has_link)| {
        let link = if has_link { format!(r#""html_url":"{PAGE}/tag/v0.2.0","#) } else { String::new() };
        let text = |more: &str| {
            let of = |key: &str| if key == filled { more } else { "" };
            format!(
                r#"{{"tag_name":"v0.2.0",{link}"sha256sums":"s{}","sha256sums_sig":"s{}","assets":{{"a{}":{{"url":"{PAGE}/download/v0.2.0/a","size":1}}}}}}"#,
                of("sha256sums"), of("sha256sums_sig"), of("assets"),
            )
        };
        let most = room.saturating_sub(text("").len() + spare as usize) / filler.len();
        let manifest = manifest_response(200, text(&filler.repeat(most)).as_bytes()).unwrap();
        cx.collect(if manifest.len() > MAX_RESPONSE_BYTES - 200 { "full" } else { "room left" });
        let release = config().evaluate(&version("0.1.0"), &manifest).unwrap().unwrap();
        prop_assert!(release.manifest.is_some());
        let got = config().read_socket_request(&release.socket_line().unwrap()).unwrap();
        prop_assert!(got.as_ref() == Some(&release), "{} bytes of {filler:?} did not pass the socket", manifest.len());
        let request = TrayRequest { reply_id: "9".repeat(48), release };
        prop_assert!(config().read_tray_request(&request.encode().unwrap()).unwrap() == Some(request), "{} bytes of {filler:?} did not pass the window", manifest.len());
    })
    .cover("full", 10.)
    .runs(80)
    .check();
}

/// The original's reading of the tray's answer.
fn model_answer(platform: Platform, reply: Option<&str>) -> Result<(), String> {
    let gone = if platform == Platform::Windows { "The Enquadre tray did not report an update result." } else { "The Enquadre tray closed before finishing the update." };
    let reply = reply.ok_or(gone)?.trim();
    if reply.is_empty() && platform != Platform::Windows {
        return Err(gone.into());
    }
    let Ok(value) = serde_json::from_str::<Value>(reply) else { return Err("Unexpected reply from the Enquadre tray.".into()) };
    if value.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    Err(value.get("error").and_then(Value::as_str).unwrap_or("The update failed in the Enquadre tray.").into())
}

#[tear_pbt::test]
fn the_trays_answer_reads_as_before() {
    let ok = gens::constant_from(["true", "true", "true", "false", "1", "\"true\"", "null", "[true]"]);
    let error = gens::constant_from(["\"no\"", "\"\"", "null", "7", "\"\\ud83d\\ude00\\n\"", "[\"no\"]", "{}"]);
    let member = gens::one_of(vec![ok.map(|ok| format!("\"ok\": {ok}")), error.map(|error| format!("\"error\": {error}"))]);
    let object = gens::tuple((gens::vec(member, 0..=3), words(&[" ", "\n", "\r\n", "\t", "\u{3000}", "x", "}"], 1))).map(|(members, end)| format!("{{{}}}{end}", members.join(",")));
    let other = gens::constant_from(["", " \n", "null", "true", "[]", "\"ok\"", "{\"ok\":true", "\u{0}"].map(String::from));
    let reply = gens::option(gens::frequency([(4, object), (1, other), (1, gens::string())]));
    property(gens::tuple((gens::constant_from(PLATFORMS), reply)), |cx, (platform, reply)| {
        let want = model_answer(platform, reply.as_deref());
        cx.collect(if want.is_ok() { "completed" } else { "error" });
        let got = match read_tray_reply(platform, reply.as_deref()).unwrap() {
            TrayDispatch::Completed => Ok(()),
            TrayDispatch::Error { error } => Err(error),
            other => panic!("{other:?}"),
        };
        prop_assert_eq!(got, want);
    })
    .cover("completed", 5.)
    .cover("error", 10.)
    .runs(400)
    .check();
}

/// Settings installs by itself only when no tray runs, and never waits longer than a second.
#[tear_pbt::test]
fn settings_finds_the_tray_as_before() {
    let sight = gens::constant_from([TraySight::Reached, TraySight::NotYet, TraySight::Unsafe, TraySight::NoSocket]);
    let waited = gens::one_of(vec![gens::constant_from([0, 1, 999, 1000, 1001, u64::MAX]), u64::arbitrary()]);
    let code = gens::option(gens::one_of(vec![gens::usize_range(0..=3), gens::constant(usize::MAX)]));
    property(gens::tuple((bool::arbitrary(), sight, waited, code)), |cx, (is_running, sight, waited, code)| {
        // Without the lock nobody looks for the socket.
        let sight = if is_running { sight } else { TraySight::NotYet };
        let got = tray_dispatch(is_running, sight, Duration::from_millis(waited)).unwrap();
        cx.collect(format!("{got:?}").split([' ', '{']).next().unwrap());
        let is_right = match (is_running, sight) {
            (false, _) => got == TrayDispatch::NoTray,
            (true, TraySight::Reached) => got == TrayDispatch::Send,
            (true, TraySight::NotYet) if waited < 1000 => got == TrayDispatch::Retry,
            (true, TraySight::Unsafe) => matches!(&got, TrayDispatch::Error { error } if error.contains("ownership")),
            _ => matches!(&got, TrayDispatch::Error { error } if error.contains("could not be reached")),
        };
        prop_assert!(is_right, "{got:?}");
        match (code, copydata_result(code)) {
            (Some(COPYDATA_ACCEPTED), answer) => prop_assert_eq!(answer, Ok(())),
            (code, Err(Error::Refused(message))) => {
                prop_assert_eq!(message.contains("already in progress"), code == Some(COPYDATA_BUSY));
                prop_assert_eq!(message.contains("did not respond"), code.is_none());
            }
            odd => panic!("{odd:?}"),
        }
    })
    .cover("Retry", 2.)
    .cover("NoTray", 10.)
    .runs(200)
    .check();
}

/// The first path of at most 95 bytes: `sun_path` has 104 on macOS.
#[cfg(unix)]
#[tear_pbt::test]
fn the_socket_goes_where_it_did() {
    let folder = || gens::tuple((gens::constant_from(["", "/run/user/1000", "/tmp/é漢", "/", "/a/"]), gens::one_of(vec![gens::usize_range(0..=4), gens::usize_range(60..=99)]))).map(|(start, more)| {
        if start.is_empty() { String::new() } else { format!("{start}{}", "x".repeat(more)) }
    });
    property(gens::tuple((folder(), folder(), folder())), |cx, (settings, runtime, private)| {
        let preferred = Path::new(&settings).join("tray.sock").to_str().unwrap().to_owned();
        let within = |folder: &str, name: &str| (!folder.is_empty()).then(|| Path::new(folder).join(name).to_str().unwrap().to_owned());
        let places = [Some(preferred.clone()), within(&runtime, "enquadre-tray.sock"), within(&private, "tray.sock")];
        let at = places.iter().position(|place| place.as_ref().is_some_and(|place| place.len() <= 95));
        cx.collect(at.map_or("none", |at| ["preferred", "runtime", "private"][at]));
        prop_assert_eq!(tray_socket(&preferred, &runtime, &private).unwrap(), at.and_then(|at| places[at].clone()));
    })
    .cover("none", 1.)
    .cover("runtime", 5.)
    .cover("private", 2.)
    .runs(400)
    .check();
}

// ---- the clock ----------------------------------------------------------------------------------

/// The background thread of a tray that runs for days, with a clock that somebody sets and a file that
/// can say anything: soon after the clock is right it checks again, and never more than once a day.
#[tear_pbt::test]
fn no_clock_stops_the_checks_for_good() {
    const HOUR: u64 = 3600;
    let saved = gens::one_of(vec![
        gens::constant_from(["", "0", "1700000000", "1799999999\n", "4102444800", "18446744073709551615", "nonsense"].map(String::from)),
        gens::string(),
    ]);
    let jump = gens::frequency([(6, gens::constant(0)), (1, gens::constant_from([-50, -1, 1, 50, 365 * 24, -365 * 24, 80 * 365 * 24]))]);
    property(gens::tuple((saved, gens::vec(jump, 1..=20), bool::arbitrary())), |cx, (saved, jumps, is_writable)| {
        let mut file = saved;
        let mut checker = Checker::new(&file).unwrap();
        let mut now = 1_750_000_000u64;
        // Hours since the last check and since the clock was last set.
        let (mut since_check, mut since_jump) = (None::<u64>, 0);
        for jump in jumps {
            if jump != 0 {
                cx.collect("clock set");
                now = now.saturating_add_signed(jump * HOUR as i64);
                since_jump = 0;
            }
            match checker.poll(true, true, &file, now).unwrap() {
                Poll::Check => {
                    prop_assert!(since_check.is_none_or(|hours| hours >= 24|| since_jump < hours), "{since_check:?} hours after the last");
                    if is_writable {
                        file = format!("{now}\n");
                    }
                    since_check = Some(0);
                }
                Poll::Sleep => prop_assert!(since_jump < 48 || since_check.is_some_and(|hours| hours < 24), "no check for {since_jump} hours: the file says {file:?} at {now}"),
                Poll::LogMissingTransport => panic!("there is one"),
            }
            now += 6 * HOUR;
            since_jump += 6;
            since_check = since_check.map(|hours| hours + 6);
        }
    })
    .cover("clock set", 20.)
    .runs(300)
    .check();
}

// ---- the running copy ---------------------------------------------------------------------------

/// The original's choice of a package, with the paths of the standard library.
#[cfg(unix)]
fn model_package(platform: Platform, cpu: &str, method: InstallMethod, exe: &str, has_uninstaller: bool) -> Option<(PackageKind, &'static str)> {
    if !matches!(method, InstallMethod::Direct | InstallMethod::AppImage) {
        return None;
    }
    let arch = match (cpu, platform) {
        ("aarch64", _) => "arm64",
        ("x86_64", Platform::Linux) => "amd64",
        ("x86_64", _) => "x64",
        _ => return None,
    };
    let kind = match platform {
        Platform::Windows if has_uninstaller => PackageKind::WindowsInstaller,
        Platform::Windows => PackageKind::WindowsPortable,
        Platform::Linux if method == InstallMethod::AppImage => PackageKind::LinuxAppImage,
        Platform::Linux => PackageKind::LinuxTarball,
        Platform::MacOs => {
            let bundle = model_bundle(exe)?;
            if bundle.replace('\\', "/").contains("/AppTranslocation/") {
                return None;
            }
            PackageKind::MacOsDmg
        }
    };
    Some((kind, arch))
}

#[cfg(unix)]
fn model_bundle(exe: &str) -> Option<String> {
    let macos = Path::new(exe).parent()?;
    let contents = macos.parent().filter(|_| macos.file_name().is_some_and(|name| name == "MacOS"))?;
    let bundle = contents.parent().filter(|_| contents.file_name().is_some_and(|name| name == "Contents"))?;
    (bundle.extension()? == "app").then(|| bundle.to_str().unwrap().to_owned())
}

#[cfg(unix)]
#[tear_pbt::test]
fn a_copy_updates_from_the_package_it_came_in() {
    let start = words(&["/Applications/", "/private/var/folders/x/AppTranslocation/y/d/", "/", "A", ".", "..", "é", "\\"], 3);
    let name = gens::constant_from(["Enquadre.app", "Enquadre.app", "Enquadre 2.app", ".app", "app", "A.app.bak", "a.b.app", "Enquadre.App", "A.app/", "A.app/."]);
    let rest = gens::constant_from(["/Contents/MacOS/Enquadre", "/Contents/MacOS/Enquadre", "/Contents/MacOS/", "/Contents/MacOS", "//Contents///MacOS//Enquadre", "/Contents/./MacOS/./Enquadre/", "/contents/MacOS/x", "/Contents/MacOS/..", "/Contents/Enquadre", "/MacOS/Enquadre"]);
    let exe = gens::frequency([(6, gens::tuple((start, name, rest)).map(|(start, name, rest)| format!("{start}{name}{rest}"))), (1, gens::string())]);
    let cpu = gens::frequency([(4, gens::constant_from(["x86_64", "aarch64"].map(String::from))), (1, gens::constant_from(["", "arm", "x86", "X86_64", "aarch64 "].map(String::from)))]);
    let method = gens::frequency([(3, gens::constant(InstallMethod::Direct)), (1, gens::constant_from(METHODS))]);
    let platform = gens::frequency([(3, gens::constant(Platform::MacOs)), (2, gens::constant_from(PLATFORMS))]);
    property(gens::tuple((platform, cpu, method, exe, bool::arbitrary())), |cx, (platform, cpu, method, exe, has_uninstaller)| {
        let want = model_package(platform, &cpu, method, &exe, has_uninstaller);
        let mut machine = Machine::new(Scene::plain(Kind::App));
        machine.site = Site { platform, cpu, method, exe: exe.clone(), appimage: exe.clone(), has_uninstaller, ..machine.site };
        cx.collect(want.map_or_else(|| "none".into(), |(kind, _)| format!("{kind:?}")));
        prop_assert_eq!(machine.site.package().unwrap().map(|package| (package.kind, package.arch)), want.map(|(kind, arch)| (kind, arch.to_owned())), "{exe:?}");
        if platform == Platform::MacOs && want.is_some() {
            let mut installer = machine.installer();
            installer.start().unwrap();
            let action = installer.next(&Reply::Done).unwrap();
            // The release has no package for every processor.
            if let Action::Run { args, .. } = &action {
                let plain = |path: Option<String>| path.map(|path| Path::new(&path).components().filter(|part| *part != Component::CurDir).collect::<PathBuf>());
                prop_assert_eq!(plain(args.last().cloned()), plain(model_bundle(&exe)));
            } else {
                prop_assert!(matches!(&action, Action::Fail { error } if error.contains("does not include")), "{action:?}");
            }
        }
    })
    .cover("MacOsDmg", 8.)
    .cover("none", 20.)
    .cover("WindowsPortable", 0.5)
    .runs(600)
    .check();
}

/// Settings offers "Update now" only for what the installer would begin, and it begins nothing that
/// is not newer, signed for this version and among the project's downloads.
#[cfg(unix)]
#[tear_pbt::test]
fn nothing_begins_that_does_not_fit() {
    #[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Eq, Ord)]
    enum Flaw {
        NoServer,
        NoKey,
        OtherKey,
        SameVersion,
        Prerelease,
        OtherVersion,
        NoManifest,
        NoAsset,
        ForeignUrl,
        NoSize,
        TooLarge,
        ChangedSums,
        NoSum,
        Managed,
        OtherCpu,
    }
    use Flaw::*;
    let flaws = [NoServer, NoKey, OtherKey, SameVersion, Prerelease, OtherVersion, NoManifest, NoAsset, ForeignUrl, NoSize, TooLarge, ChangedSums, NoSum, Managed, OtherCpu];
    property(gens::tuple((gens::constant_from(Kind::ALL), gens::vec(gens::constant_from(flaws), 0..=2))), |cx, (kind, flaws)| {
        let mut machine = Machine::new(Scene::plain(kind));
        let (mut config, mut current) = (config(), version("0.1.2"));
        let mut down = flaws.clone();
        down.sort_by(|a, b| b.cmp(a));
        // The first of two about the same thing decides.
        for flaw in &down {
            let name = |asset: &ReleaseAsset| asset.name.ends_with(["-Setup.exe", "-portable.zip", ".dmg", ".AppImage", ".tar.xz"][kind as usize]);
            let release = &mut machine.release;
            let manifest = release.manifest.as_mut();
            match flaw {
                NoServer => config.manifest_url.clear(),
                NoKey => config.public_key = "# none\n".into(),
                OtherKey => config.public_key = "RWQziiX0sWvZUbwdB26ZukvTWt5kLMhjO/fNGjBa5Vh4ZZ+9+MqBRo8P".into(),
                SameVersion => current = version("0.2.0"),
                Prerelease => release.version = version("0.2.0-rc.1"),
                OtherVersion => release.version = version("0.3.0"),
                NoManifest => release.manifest = None,
                NoAsset => drop(manifest.map(|manifest| manifest.assets.retain(|asset| !name(asset)))),
                ForeignUrl => drop(manifest.map(|manifest| manifest.assets.iter_mut().for_each(|asset| asset.url = "https://evil.example/releases/download/x".into()))),
                NoSize => drop(manifest.map(|manifest| manifest.assets.iter_mut().for_each(|asset| asset.size = 0))),
                TooLarge => drop(manifest.map(|manifest| manifest.assets.iter_mut().for_each(|asset| asset.size = (64 << 20) + 1))),
                ChangedSums => drop(manifest.map(|manifest| manifest.sha256sums.push('\n'))),
                NoSum => drop(manifest.map(|manifest| {
                    manifest.sha256sums = "no sums\n".into();
                    manifest.sha256sums_sig = sign("no sums\n", "enquadre-release:v0.2.0");
                })),
                Managed => machine.site.method = InstallMethod::Scoop,
                OtherCpu => machine.site.cpu = "riscv64".into(),
            }
        }
        let is_offered = machine.release.can_install(&config, &machine.site).unwrap();
        let mut installer = Installer::new(&config, &current, &machine.release, &machine.site).unwrap();
        let mut action = installer.start().unwrap();
        let mut downloads = false;
        while !is_final(&action) {
            downloads |= matches!(action, Action::Download { .. });
            let reply = machine.run(&action, None);
            action = installer.next(&reply).unwrap();
        }
        let is_fine = flaws.is_empty();
        cx.collect(flaws.first().map_or("fine".into(), |flaw| format!("{flaw:?}")));
        prop_assert_eq!(matches!(action, Action::Finish { .. }), is_fine, "{action:?}");
        prop_assert_eq!(downloads, is_fine, "nothing is fetched before the release is checked");
        prop_assert!(is_fine || machine.files == machine.before, "{:?}", machine.files);
        prop_assert!(machine.leftovers().is_empty());
        prop_assert!(is_offered || !is_fine);
        // The rest only shows once the signature is read, or when the manifest is compared.
        let is_seen_later = |flaw: &Flaw| matches!(flaw, NoServer | OtherKey | SameVersion | ChangedSums | NoSum);
        prop_assert_eq!(is_offered, flaws.iter().all(is_seen_later), "{flaws:?}");
    })
    .cover("fine", 5.)
    .cover("NoSum", 1.)
    .runs(300)
    .check();
}

/// Whether Homebrew brought this version.
#[cfg(unix)]
#[tear_pbt::test]
fn homebrew_is_looked_for_where_it_was() {
    property(gens::tuple((words(&["/", "opt", "/home/linuxbrew", "é", " "], 3), words(&["0.1.2", "-rc.1", "/", "..", "漢"], 2))), |_cx, (prefix, version)| {
        let probes = cask_probes(&prefix, &version).unwrap();
        let roots: Vec<&str> = [prefix.as_str(), "/opt/homebrew", "/usr/local"].into_iter().filter(|root| !root.is_empty()).collect();
        prop_assert_eq!(probes.len(), roots.len());
        for (probe, root) in probes.iter().zip(roots) {
            let dir = format!("{root}/Caskroom/enquadre/{version}");
            prop_assert_eq!(Path::new(&probe.dir), Path::new(&dir));
            prop_assert_eq!(Path::new(&probe.app), Path::new(&dir).join("Enquadre.app").as_path());
        }
    })
    .runs(200)
    .check();
}

/// The tray takes a request from nobody who names a file outside the folder or a foreign address.
#[tear_pbt::test]
fn a_window_request_is_read_as_before() {
    let id = gens::frequency([(4, gens::constant_from([json!("1-2"), json!("a_B-9"), json!("x".repeat(48))])), (2, gens::constant_from([json!("x".repeat(49)), json!(""), json!("../x"), json!("a.b"), json!("é"), json!("a\u{0}"), json!(7), json!(null)]))]);
    let link = gens::constant_from([format!("{PAGE}/tag/v0.2.0"), "https://evil.example/".into(), format!("{PAGE}/../x"), "javascript:alert(1)".into()]);
    let release = gens::tuple((link, gens::constant_from(["v0.2.0", "v0.2.0-rc.1", "0.0.0", "x"]), gens::constant_from([json!(false), json!(true), json!(null)])))
        .map(|(link, tag, draft)| json!({"tag_name": tag, "html_url": link, "draft": draft}));
    let release = gens::frequency([(5, release), (1, gens::constant_from([json!(null), json!([]), json!("x"), json!({})]))]);
    property(gens::tuple((id, release, words(&["", " ", "\n", "x"], 1))), |cx, (id, release, end)| {
        let text = json!({"reply_id": id, "release": release}).to_string() + &end;
        let got = config().read_tray_request(text.as_bytes()).unwrap();
        let line = config().read_socket_request(format!("{release}{end}").as_bytes()).unwrap();
        let is_id = id.as_str().is_some_and(|id| (1..=48).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)));
        let is_release = release["tag_name"].as_str().is_some_and(|tag| tag != "x") && release["draft"] != json!(true) && end != "x";
        cx.collect(if is_id && is_release { "taken" } else { "refused" });
        prop_assert_eq!(line.is_some(), is_release);
        prop_assert_eq!(got.is_some(), is_id && is_release);
        let Some(got) = got else { return };
        prop_assert_eq!(Some(&got.release), line.as_ref());
        prop_assert_eq!(json!(got.reply_id), id);
        let link = release["html_url"].as_str().unwrap();
        prop_assert_eq!(got.release.url, if link.starts_with(&format!("{PAGE}/tag/")) { link } else { PAGE });
    })
    .cover("taken", 10.)
    .cover("refused", 20.)
    .runs(300)
    .check();
}
