//! Installs signed releases on a pretend computer that fails at any step.

// The Mac updates here run on a real disk with the host's own shell.
#![cfg(unix)]

#[path = "../src/update/disk.rs"]
mod disk;

use disk::*;
use enquadre_core::update::*;
use std::collections::BTreeMap;
use tear_pbt::prelude::*;

type Faults = BTreeMap<usize, Fault>;

/// More actions than any update takes.
const MANY: usize = 60;

fn thing() -> Gen<Thing> {
    gens::frequency([(6, gens::constant(Thing::Whole)), (1, gens::constant_from([Thing::Missing, Thing::Empty, Thing::Folder]))])
}

fn scene() -> Gen<Scene> {
    let kind = gens::frequency([(4, gens::constant(Kind::Portable)), (3, gens::constant(Kind::App)), (2, gens::constant_from(Kind::ALL))]);
    let installed = gens::tuple((bool::arbitrary(), bool::arbitrary(), bool::arbitrary(), gens::u8_range(0..=7)));
    let package = gens::tuple((thing(), thing(), thing(), thing(), bool::arbitrary()));
    gens::tuple((kind, installed, package, bool::arbitrary())).map(|(kind, installed, package, needs_admin)| {
        let (has_core, has_runtime, has_license, stale) = installed;
        let (exe, core, runtime, license, is_loose) = package;
        Scene { kind, has_core, has_runtime, has_license, stale, exe, core, runtime, license, is_loose, needs_admin }
    })
}

fn good_scene() -> Gen<Scene> {
    scene().map(|scene| {
        let or_missing = |thing| if thing == Thing::Whole { thing } else { Thing::Missing };
        Scene { exe: Thing::Whole, core: or_missing(scene.core), runtime: or_missing(scene.runtime), ..scene }
    })
}

/// Backups as a finished update leaves them: the executable's is made last and deleted last, so with
/// any other there is that one.
fn tidy_scene() -> Gen<Scene> {
    good_scene().map(|scene| Scene { stale: if scene.stale & 1 == 1 { scene.stale } else { 0 }, ..scene })
}

/// One failure; `scripts` are the failing commands of the administrator's script.
fn fault(scripts: Gen<u8>) -> Gen<Fault> {
    let plain = gens::constant_from([Fault::Fails, Fault::Denied, Fault::Halfway, Fault::Refuses, Fault::Corrupt]);
    gens::frequency([(3, plain), (1, scripts.map(Fault::Script))])
}

/// The actions an update of `scene` takes when nothing fails. An administrator's script, which would
/// really run, takes the place of the old app's removal.
fn actions(scene: &Scene) -> Vec<&'static str> {
    let mut machine = Machine::new(Scene { needs_admin: false, ..scene.clone() });
    install(&mut machine, &Faults::new());
    if let Some(swap) = machine.log.iter().position(|name| *name == "swap").filter(|_| scene.needs_admin) {
        machine.log[swap + 1] = "osascript";
    }
    machine.log
}

/// The step, out of any number, that `fault` can happen at.
fn step_for(actions: &[&str], step: usize, fault: Fault) -> usize {
    let script = actions.iter().position(|name| *name == "osascript");
    script.filter(|_| matches!(fault, Fault::Script(_))).unwrap_or(step % actions.len())
}

/// The machine after an update, and how that ended.
fn install(machine: &mut Machine, faults: &Faults) -> Action {
    let end = install_until(machine, faults, MANY);
    assert!(is_final(&end), "the update never ends: {:?}", machine.log);
    end
}

/// Runs an update for at most `steps` actions and returns the last one.
fn install_until(machine: &mut Machine, faults: &Faults, steps: usize) -> Action {
    let mut installer = machine.installer();
    let mut action = installer.start().unwrap();
    for step in 0..steps {
        if is_final(&action) {
            assert_eq!(installer.next(&Reply::Done).unwrap(), action, "the last action stays");
            break;
        }
        // Only the matching steps know these two.
        let fault = faults.get(&step).copied().filter(|fault| match (fault, &action) {
            (Fault::Corrupt, action) => matches!(action, Action::Download { .. }),
            (Fault::Script(_), Action::Run { program, .. }) => program.ends_with("osascript"),
            (Fault::Script(_), _) => false,
            _ => true,
        });
        let reply = machine.run(&action, fault);
        action = installer.next(&reply).unwrap();
    }
    action
}

#[tear_pbt::test]
fn an_undisturbed_update_installs_the_whole_release() {
    property(good_scene(), |cx, scene| {
        cx.collect(format!("{:?}", scene.kind));
        let mut machine = Machine::new(scene.clone());
        let end = install(&mut machine, &Faults::new());
        let Action::Finish { launch } = &end else { panic!("{end:?}") };
        assert_eq!(machine.log, actions(&scene));
        if scene.kind == Kind::Setup {
            prop_assert_eq!(machine.files.get(&launch.program).map(String::as_str), Some("the package"));
            prop_assert!(machine.is_old());
        } else {
            prop_assert!(machine.is_new(), "{:?}", machine.files);
            let license = machine.files.iter().find(|(path, _)| path.contains("LICENSE")).map(|(_, text)| text.as_str());
            if scene.kind != Kind::Image && scene.kind != Kind::App && scene.has_license && scene.license == Thing::Whole {
                prop_assert_eq!(license, Some("new license"));
            }
        }
        prop_assert_eq!(machine.leftovers(), Vec::<&String>::new());
        prop_assert_eq!(machine.trampled(), None);
    })
    .cover("App", 5.)
    .cover("Portable", 5.)
    .cover("Image", 1.)
    .cover("Tar", 1.)
    .cover("Setup", 1.)
    .runs(200)
    .check();
}

/// The promise to the user: after one failure anywhere the old version or the new one is whole, the
/// error says which, and nothing else is left on the disk.
#[tear_pbt::test]
fn after_one_failure_a_whole_version_is_installed() {
    property(gens::tuple((scene(), gens::usize_range(0..=999), fault(gens::constant_from([1, 2, 4])))), |cx, (scene, step, fault)| {
        let step = step_for(&actions(&scene), step, fault);
        let mut machine = Machine::new(scene.clone());
        let end = install(&mut machine, &Faults::from([(step, fault)]));
        cx.collect(machine.log[step]);
        let is_finished = matches!(end, Action::Finish { .. });
        cx.collect(if is_finished { "finishes" } else { "fails" });
        if is_finished && scene.kind != Kind::Setup {
            prop_assert!(machine.is_new(), "finished with {:?}", machine.files);
        } else {
            prop_assert!(machine.is_old(), "{end:?} with {:?}", machine.files);
        }
        if let Action::Fail { error } = &end {
            prop_assert!(!error.is_empty());
        }
        prop_assert!(machine.has_whole_license(), "{:?}", machine.files);
        if !machine.is_cleanup_broken {
            prop_assert_eq!(machine.leftovers(), Vec::<&String>::new());
        }
        prop_assert_eq!(machine.trampled(), None);
    })
    .cover("rename", 3.)
    .cover("osascript", 1.)
    .cover("finishes", 10.)
    .cover("fails", 10.)
    .runs(500)
    .check();
}

/// Even when the undo fails too, the old version is still somewhere. Failures come in runs, since the
/// steps after the first one are the undo.
#[tear_pbt::test]
fn no_number_of_failures_loses_the_old_version() {
    let faults = gens::vec(gens::tuple((gens::usize_range(0..=999), gens::usize_range(1..=3), fault(gens::u8_range(1..=15)))), 0..=4);
    property(gens::tuple((scene(), faults)), |cx, (scene, faults)| {
        let mut machine = Machine::new(scene.clone());
        let actions = actions(&scene);
        let faults = faults.into_iter().flat_map(|(step, run, fault)| {
            let first = step_for(&actions, step, fault);
            (first..first + run).map(move |step| (step, fault))
        });
        let end = install(&mut machine, &faults.collect());
        let is_whole = machine.is_old() || machine.is_new();
        cx.collect(if is_whole { "whole" } else { "broken" });
        if matches!(end, Action::Finish { .. }) {
            prop_assert!(scene.kind == Kind::Setup || machine.is_new(), "finished with {:?}", machine.files);
        } else if !machine.is_new() {
            prop_assert_eq!(machine.lost(), Vec::<String>::new(), "{end:?} with {:?}", machine.files);
        }
        prop_assert_eq!(machine.trampled(), None);
    })
    .runs(500)
    .check();
}

#[tear_pbt::test]
fn a_killed_update_leaves_a_whole_version_and_the_next_one_works() {
    property(gens::tuple((tidy_scene(), gens::usize_range(0..=999), bool::arbitrary())), |cx, (scene, steps, is_halfway)| {
        let steps = steps % (actions(&scene).len() + 1);
        let mut machine = Machine::new(scene.clone());
        let mut installer = machine.installer();
        let mut action = installer.start().unwrap();
        for _ in 0..steps {
            if is_final(&action) {
                break;
            }
            let reply = machine.run(&action, None);
            action = installer.next(&reply).unwrap();
        }
        // Also in the middle of a step.
        if is_halfway && !is_final(&action) {
            cx.collect("killed halfway");
            machine.run(&action, Some(Fault::Halfway));
        }
        cx.collect(if is_final(&action) { "over" } else { "killed" });
        prop_assert!(machine.has_whole_license(), "{:?}", machine.files);
        if scene.kind == Kind::Portable {
            // Windows has no way to swap three files in one step.
            prop_assert!(machine.is_new() || machine.lost().is_empty(), "{:?}", machine.files);
        } else {
            prop_assert!(machine.is_old() || machine.is_new(), "{:?}", machine.files);
        }
        // The system unmounts what the dead process left.
        machine.mounted = None;
        if machine.can_start() {
            machine.restart(false);
            let end = install(&mut machine, &Faults::new());
            prop_assert!(matches!(end, Action::Finish { .. }), "{end:?}");
            prop_assert!(scene.kind == Kind::Setup || machine.is_new(), "{:?}", machine.files);
        }
    })
    .cover("killed", 20.)
    .cover("killed halfway", 10.)
    .runs(200)
    .check();
}

/// Whatever stopped an update, and however often its undo failed: if the app still starts, that start
/// brings it back to one whole version and takes away what was left. Then the next update may stop.
#[tear_pbt::test]
fn the_next_start_tidies_up() {
    let faults = gens::vec(gens::tuple((gens::usize_range(0..=999), gens::usize_range(1..=3), fault(gens::u8_range(1..=15)))), 0..=2);
    let steps = gens::one_of(vec![gens::usize_range(0..=999), gens::constant(MANY)]);
    property(gens::tuple((tidy_scene(), gens::vec(gens::tuple((faults, steps, bool::arbitrary())), 1..=3))), |cx, (scene, updates)| {
        let actions = actions(&scene);
        let mut machine = Machine::new(scene.clone());
        for (faults, steps, has_window) in updates {
            let steps = if steps == MANY { MANY } else { steps % (actions.len() + 1) };
            let faults = faults.into_iter().flat_map(|(step, run, fault)| {
                let first = step_for(&actions, step, fault);
                (first..first + run).map(move |step| (step, fault))
            });
            let end = install_until(&mut machine, &faults.collect(), steps);
            // The system unmounts what the dead process left.
            machine.mounted = None;
            cx.collect(if is_final(&end) { "over" } else { "killed" });
            if !machine.can_start() {
                cx.collect("no start");
                prop_assert!(machine.lost().is_empty(), "{:?}", machine.files);
                return;
            }
            cx.collect(if machine.is_sound() { "sound" } else { "mixed" });
            machine.restart(has_window);
            if has_window {
                cx.collect("other window");
                machine.restart(false);
            }
            prop_assert!(machine.is_sound(), "{:?}", machine.files);
            prop_assert_eq!(machine.leftovers(), Vec::<&String>::new());
            prop_assert!(!machine.files.keys().any(|path| path.contains(".old")), "{:?}", machine.files);
            prop_assert_eq!(machine.trampled(), None);
            if machine.is_new() {
                return;
            }
        }
    })
    .cover("killed", 20.)
    .cover("mixed", 0.5)
    .runs(400)
    .check();
}

/// The user presses "Update" again in the same tray after a failure, or after the new version could not
/// be started. Nothing is lost, and once nothing fails any more the new version comes.
#[tear_pbt::test]
fn trying_again_loses_nothing() {
    let faults = gens::vec(gens::tuple((gens::usize_range(0..=999), gens::usize_range(1..=3), fault(gens::u8_range(1..=15)))), 0..=2);
    let clean_up = gens::vec(gens::tuple((gens::usize_range(0..=4), fault(gens::constant(1)))), 0..=1);
    property(gens::tuple((tidy_scene(), gens::vec(gens::tuple((clean_up, faults)), 1..=3))), |cx, (scene, tries)| {
        let actions = actions(&scene);
        let mut machine = Machine::new(scene.clone());
        for (clean_up, faults) in tries {
            machine.tidy(&clean_up.into_iter().collect());
            prop_assert!(machine.is_new() || machine.lost().is_empty(), "the clean-up left {:?}", machine.files);
            let faults = faults.into_iter().flat_map(|(step, run, fault)| {
                let first = step_for(&actions, step, fault);
                (first..first + run).map(move |step| (step, fault))
            });
            install(&mut machine, &faults.collect());
            machine.mounted = None;
            cx.collect(if machine.is_new() { "new" } else if machine.is_old() { "old" } else { "broken" });
            prop_assert!(machine.is_new() || machine.lost().is_empty(), "{:?}", machine.files);
            prop_assert_eq!(machine.trampled(), None);
            if machine.is_new() {
                // From now on this is the version that must not get lost.
                machine.before = machine.files.clone();
            }
        }
        let was_there = machine.can_start();
        machine.tidy(&Faults::new());
        let end = install(&mut machine, &Faults::new());
        if was_there && scene.kind != Kind::Portable {
            prop_assert!(matches!(end, Action::Finish { .. }), "{end:?}");
        }
        prop_assert!(machine.is_new() || machine.lost().is_empty(), "{:?}", machine.files);
    })
    .cover("old", 20.)
    .cover("broken", 1.)
    .runs(120)
    .check();
}

/// One thing fails while a start tidies up. The files that the next start needs are there, and that
/// start brings one whole version.
#[tear_pbt::test]
fn a_disturbed_clean_up_still_lets_the_app_start() {
    let steps = gens::usize_range(0..=999);
    let fault = gens::constant_from([Fault::Fails, Fault::Denied, Fault::Halfway]);
    property(gens::tuple((tidy_scene(), steps, gens::usize_range(0..=6), fault)), |cx, (scene, steps, at, fault)| {
        let steps = steps % (actions(&scene).len() + 1);
        let mut machine = Machine::new(scene);
        install_until(&mut machine, &Faults::new(), steps);
        machine.mounted = None;
        if !machine.can_start() {
            return;
        }
        let before = machine.log.len();
        machine.restart_with(false, &Faults::from([(at, fault)]));
        cx.collect(if machine.log.len() - before > at { "disturbed" } else { "quiet" });
        prop_assert!(machine.can_start(), "{:?}", machine.files);
        machine.restart(false);
        prop_assert!(machine.is_sound(), "{:?}", machine.files);
        prop_assert_eq!(machine.leftovers(), Vec::<&String>::new());
    })
    .cover("disturbed", 10.)
    .runs(300)
    .check();
}

/// The user opens the old app where the error says it is.
#[tear_pbt::test]
fn the_app_that_was_set_aside_starts_from_there() {
    let admin = scene().map(|scene| Scene { kind: Kind::App, needs_admin: true, exe: Thing::Whole, ..scene });
    // The second and third commands of the script put the new app in and the old one back.
    let script = gens::frequency([(2, gens::constant_from([6, 14])), (1, gens::u8_range(1..=15))]);
    property(gens::tuple((admin, script, gens::u8_range(1..=3))), |cx, (scene, script, starts)| {
        let step = actions(&scene).iter().position(|name| *name == "osascript").unwrap();
        let mut machine = Machine::new(scene);
        let old = Machine::tree(&machine.before, &machine.parts()[0]);
        install(&mut machine, &Faults::from([(step, Fault::Script(script))]));
        let Some(app) = machine.set_aside().filter(|_| !machine.can_start()) else { return cx.collect("in place") };
        cx.collect("set aside");
        machine.site.exe = format!("{app}/Contents/MacOS/Enquadre");
        for _ in 0..starts {
            machine.restart(false);
            prop_assert_eq!(Machine::tree(&machine.files, &app), old.clone(), "{:?}", machine.files);
        }
    })
    .cover("set aside", 30.)
    .runs(40)
    .check();
}

/// The folder of the app may be full of other files, with names much like those of an update. A start
/// touches only what an update leaves, and never the app that runs.
#[tear_pbt::test]
fn a_start_leaves_other_files_alone() {
    let names = gens::constant_from([
        "Enquadre.exe", "Enquadre.exe.old", "Enquadre.exe.new", "Enquadre.exe.old.old", "enquadre_core.dll", "enquadre_core.dll.old", "enquadre_core.dll.new",
        "ENQUADRE_CORE.DLL.OLD", "vcruntime140.dll", "vcruntime140.dll.old", "vcruntime140.dll.new", "vcruntime140.dll.old.txt", "other.dll.old", "Enquadre",
        "LICENSE", "LICENSE.txt.old", ".enquadre-update-", ".enquadre-update-1f", ".enquadre-update-漢 \"x", ".enquadre-updates", "enquadre-update-1f", "x.enquadre-update-1f",
        ".enquadre", ".Enquadre-Update-1f", "..", "a b", "",
    ]);
    let kinds = gens::constant_from([Kind::Portable, Kind::Tar, Kind::App]);
    property(gens::tuple((kinds, gens::vec(names, 0..=12), bool::arbitrary())), |cx, (kind, names, is_there)| {
        let site = Machine::new(Scene::plain(kind)).site;
        let names: Vec<String> = names.into_iter().map(String::from).collect();
        for folder in site.staging_folders().unwrap() {
            let steps = site.tidy(&folder, &names, is_there).unwrap();
            cx.collect(if steps.is_empty() { "nothing to do" } else { "something to do" });
            for step in steps {
                let touched = |action: &Action| match action {
                    Action::Remove { path } => vec![path.clone()],
                    Action::Rename { from, to } => vec![from.clone(), to.clone()],
                    other => panic!("{other:?}"),
                };
                let is_removed = matches!(step.action, Action::Remove { .. });
                for path in touched(&step.action).into_iter().chain(step.undo.iter().flat_map(touched)) {
                    let name = path.strip_prefix(&*folder).unwrap_or_else(|| panic!("{path} is not in {folder}")).trim_start_matches(['/', '\\']);
                    let low = name.to_lowercase();
                    let is_staging = name.starts_with(".enquadre-update-");
                    let is_library = |end: &str| ["enquadre_core.dll", "vcruntime140.dll"].iter().any(|library| low == format!("{library}{end}"));
                    let is_backup = low == "enquadre.exe.old" || is_library(".old") || is_library(".new");
                    let is_in_place = low == "enquadre.exe" || is_library("");
                    prop_assert!(is_staging || kind == Kind::Portable && (is_backup || is_in_place && !is_removed), "{path}");
                    prop_assert!(!(is_there && path == site.exe), "the running app is touched");
                    if is_removed {
                        prop_assert!(names.iter().any(|name| name.to_lowercase() == low), "{path} isn't there");
                    }
                }
            }
        }
    })
    .cover("something to do", 20.)
    .check();
}

/// `text` with some letters in the other case, as Windows would still find it.
fn recased(text: &str, turns: &[bool]) -> String {
    let single = |mut chars: Box<dyn Iterator<Item = char>>| chars.next().filter(|_| chars.next().is_none());
    text.chars().zip(turns.iter().cycle()).map(|(c, turns)| {
        let upper = single(Box::new(c.to_uppercase())).filter(|upper| *upper != c && single(Box::new(upper.to_lowercase())) == Some(c));
        let lower = single(Box::new(c.to_lowercase())).filter(|lower| *lower != c && single(Box::new(lower.to_uppercase())) == Some(c));
        upper.or(lower).filter(|_| *turns).unwrap_or(c)
    }).collect()
}

/// Windows starts a program and finds its files whatever the case of their names, and it reports the
/// name as it was asked for.
#[tear_pbt::test]
fn windows_names_mean_the_same_in_any_case() {
    let word = gens::vec(gens::constant_from(["a", "Q", "é", "Ä", "ж", "Ω", "ß", "ı", "漢", " ", "(2)", "e\u{301}", "."]), 1..=6).map(|parts| parts.concat());
    let turns = || gens::vec(bool::arbitrary(), 1..=9);
    let files = gens::vec(bool::arbitrary(), 7..=7);
    property(gens::tuple((word.clone(), word, files, turns(), turns(), bool::arbitrary())), |cx, (folder, exe, files, turns, others, is_there)| {
        let mut site = Machine::new(Scene::plain(Kind::Portable)).site;
        site.exe = format!("D:\\{folder}\\{exe}.exe");
        let all = [format!("{exe}.exe.old"), format!("{exe}.exe"), "enquadre_core.dll".into(), "enquadre_core.dll.old".into(), "enquadre_core.dll.new".into(), "vcruntime140.dll".into(), "vcruntime140.dll.old".into()];
        let names: Vec<String> = all.into_iter().zip(files).filter(|(_, is_there)| *is_there).map(|(name, _)| name).collect();
        let changed: Vec<String> = names.iter().map(|name| recased(name, &turns)).collect();
        cx.collect(if names.iter().zip(&changed).any(|(a, b)| !a.eq_ignore_ascii_case(b)) { "beyond ASCII" } else { "ASCII" });
        let folder = format!("D:\\{folder}");
        prop_assert_eq!(site.tidy(&folder, &changed, is_there).unwrap(), site.tidy(&folder, &names, is_there).unwrap());

        let scoop = |root: &str, exe: &str| install_info(Platform::Windows, exe, &InstallContext { scoop: root.into(), ..InstallContext::default() }).unwrap().method;
        let path = format!("{folder}\\apps\\enquadre\\current\\Enquadre.exe");
        prop_assert_eq!(scoop(&folder, &path), InstallMethod::Scoop);
        prop_assert_eq!(scoop(&recased(&folder, &turns), &recased(&path, &others)), InstallMethod::Scoop);
    })
    .cover("beyond ASCII", 10.)
    .check();
}

/// The last value of `key` in `codesign`'s output, as the original read it.
fn signed(output: &str, key: &str) -> Option<String> {
    let mut values = output.lines().filter_map(|line| line.trim().strip_prefix(key)).map(str::trim);
    values.rfind(|value| !value.is_empty() && !(key == "TeamIdentifier=" && *value == "not set")).map(String::from)
}

/// A disk image with another app in it, or one that another team signed, never replaces the installed
/// app, whatever `codesign` prints.
#[tear_pbt::test]
fn an_app_of_another_maker_is_never_installed() {
    let line = gens::frequency([
        (4, gens::constant("Identifier=dev.example.enquadre")),
        (4, gens::constant("TeamIdentifier=TEAM1")),
        (3, gens::constant_from([
            "TeamIdentifier=TEAM2", "TeamIdentifier=not set", "TeamIdentifier=", "Identifier=", "Identifier=dev.example.other", " Identifier=dev.example.enquadre ", "Format=app bundle", "Executable=/Identifier=x",
            "identifier=dev.example.enquadre", "TeamIdentifier = TEAM1", "", "TeamIdentifier=team1", "\u{3000}TeamIdentifier=\u{a0}TEAM1", "Identifier=dev.example.enquadre2",
        ])),
    ]);
    let output = || {
        let lines = gens::vec(gens::tuple((line.clone(), gens::constant_from(["\n", "\r\n", "\n\n", "\r"]))), 0..=4).map(|lines| lines.iter().map(|(line, end)| format!("{line}{end}")).collect::<String>());
        gens::tuple((gens::frequency([(5, gens::constant(true)), (1, gens::constant(false))]), lines))
    };
    property(gens::tuple((output(), output(), bool::arbitrary())), |cx, (installed, update, needs_admin)| {
        let mut machine = Machine::new(Scene { needs_admin, ..Scene::plain(Kind::App) });
        let app = machine.parts().remove(0);
        let mut installer = machine.installer();
        let mut action = installer.start().unwrap();
        while !is_final(&action) {
            let mut reply = machine.run(&action, None);
            if let Action::Run { args, .. } = &action && args[0] == "-dv" {
                let (ok, output) = if args.last() == Some(&app) { installed.clone() } else { update.clone() };
                reply = Reply::Exited { ok, output };
            }
            action = installer.next(&reply).unwrap();
        }
        let team = signed(&installed.1, "TeamIdentifier=").filter(|_| installed.0);
        let is_ours = update.0 && signed(&update.1, "Identifier=").as_deref() == Some("dev.example.enquadre");
        let same_team = team.is_none() || team == signed(&update.1, "TeamIdentifier=");
        cx.collect(match (is_ours, same_team) { (true, true) => "installed", (true, false) => "other team", _ => "other app" });
        prop_assert_eq!(matches!(action, Action::Finish { .. }), is_ours && same_team, "{action:?}");
        prop_assert!(if is_ours && same_team { machine.is_new() } else { machine.is_old() });
        prop_assert!(machine.leftovers().is_empty());
    })
    .cover("installed", 5.)
    .cover("other team", 5.)
    .cover("other app", 10.)
    .runs(200)
    .check();
}

fn reply() -> Gen<Reply> {
    let kind = gens::constant_from([FileKind::Missing, FileKind::File, FileKind::Folder, FileKind::Other]);
    let bytes = gens::one_of(vec![gens::constant_from([0, 1, 11, u64::MAX]), u64::arbitrary()]);
    let path = gens::one_of(vec![gens::string(), gens::constant_from(["", "/", "C:\\", "/t\u{0}", "'\"\\"].map(String::from))]);
    let sha256 = gens::one_of(vec![gens::string(), gens::constant(digest(b"the package"))]);
    gens::frequency([
        (3, gens::constant(Reply::Done)),
        (3, path.map(|path| Reply::Path { path })),
        (3, gens::tuple((bytes.clone(), sha256)).map(|(bytes, sha256)| Reply::Downloaded { bytes, sha256 })),
        (3, gens::tuple((bool::arbitrary(), gens::string())).map(|(ok, output)| Reply::Exited { ok, output })),
        (3, gens::tuple((kind, bytes)).map(|(kind, bytes)| Reply::Found { kind, bytes })),
        (1, gens::string().map(|error| Reply::Denied { error })),
        (1, gens::string().map(|error| Reply::Failed { error })),
    ])
}

/// A reply that keeps the update going, so nonsense also reaches the later steps.
fn hopeful(action: &Action) -> Reply {
    match action {
        Action::MakeTempDir { .. } | Action::MakeTempFile { .. } => Reply::Path { path: "/x".into() },
        Action::Download { .. } => Reply::Downloaded { bytes: 11, sha256: digest(b"the package") },
        Action::Inspect { path, .. } if path.ends_with(".app") => Reply::Found { kind: FileKind::Folder, bytes: 0 },
        Action::Inspect { .. } => Reply::Found { kind: FileKind::File, bytes: 1 },
        Action::Run { args, .. } if args[0] == "-dv" => Reply::Exited { ok: true, output: "Identifier=dev.example.enquadre\nTeamIdentifier=A".into() },
        Action::Run { .. } => Reply::Exited { ok: true, output: String::new() },
        _ => Reply::Done,
    }
}

#[tear_pbt::test]
fn no_reply_traps_an_installer() {
    let replies = gens::vec(gens::tuple((reply(), gens::u8_range(0..=19))), 0..=70);
    let odd = gens::constant_from(["", "/", "\\", "a", "/a", "C:", "C:\\", "\\\\?\\C:\\x\\y.exe", "/A.app/Contents/MacOS/A", "..", "/ü/\u{0}/漢\u{301}"].map(String::from));
    let site = gens::tuple((gens::option(gens::one_of(vec![odd, gens::string()])), gens::string(), bool::arbitrary()));
    property(gens::tuple((scene(), site, replies)), |cx, (scene, (exe, text, is_bare), replies)| {
        let mut machine = Machine::new(scene);
        if let Some(exe) = exe {
            machine.site.appimage.clone_from(&exe);
            machine.site.exe = exe;
        }
        if is_bare {
            machine.site.home = text.clone();
            machine.site.system_root = text.clone();
            machine.site.updates_dir = text.clone();
            machine.site.agent = text;
        }
        let mut installer = machine.installer();
        let mut action = installer.start().unwrap();
        let mut steps = 0;
        for (reply, sense) in replies {
            if is_final(&action) {
                break;
            }
            let reply = if sense > 0 { hopeful(&action) } else { reply };
            action = installer.next(&reply).unwrap();
            steps += 1;
        }
        cx.collect(match steps { 0..=3 => "short", 4..=12 => "medium", _ => "long" });
        cx.collect(if is_final(&action) { "over" } else { "going" });
        while !is_final(&action) {
            action = installer.next(&Reply::Failed { error: String::new() }).unwrap();
            steps += 1;
            prop_assert!(steps < 200, "the update never ends");
        }
        prop_assert_eq!(installer.next(&Reply::Done).unwrap(), action);
    })
    .cover("medium", 5.)
    .cover("long", 0.5)
    .runs(300)
    .check();
}

/// Whatever the host calls out of turn, an update runs once and in order.
#[tear_pbt::test]
fn calls_out_of_turn_change_nothing() {
    let calls = gens::vec(gens::u8_range(0..=3), 0..=40);
    property(gens::tuple((good_scene(), bool::arbitrary(), calls)), |cx, (scene, skips_start, calls)| {
        let mut machine = Machine::new(scene.clone());
        let mut installer = machine.installer();
        // An answer to a question nobody asked can only be the start.
        let mut action = if skips_start { installer.next(&Reply::Done).unwrap() } else { installer.start().unwrap() };
        prop_assert_eq!(&action, &Action::Lock);
        let mut again = 0;
        let mut calls = calls.into_iter();
        for _ in 0..MANY {
            if calls.next() == Some(0) {
                again += 1;
                prop_assert_eq!(installer.start().unwrap(), action.clone(), "start in the middle repeats the action");
            }
            if is_final(&action) {
                break;
            }
            let reply = machine.run(&action, None);
            action = installer.next(&reply).unwrap();
        }
        cx.collect(if again > 0 { "started again" } else { "in turn" });
        prop_assert!(matches!(action, Action::Finish { .. }), "{action:?}");
        prop_assert!(scene.kind == Kind::Setup || machine.is_new());
        prop_assert_eq!(installer.start().unwrap(), action, "start after the end");
    })
    .cover("started again", 20.)
    .runs(150)
    .check();
}

// ---- what these found ---------------------------------------------------------------------------

#[test]
fn a_damaged_library_stops_the_update() {
    for thing in [Thing::Empty, Thing::Folder] {
        let mut machine = Machine::new(Scene { runtime: thing, has_core: false, has_runtime: false, ..Scene::plain(Kind::Portable) });
        let end = install(&mut machine, &Faults::new());
        assert_eq!(end, Action::Fail { error: "Update archive did not contain a valid vcruntime140.dll.".into() });
        assert!(machine.is_old());
    }
}

/// Wherever it fails: also after a library that wasn't there before was put in place.
#[test]
fn an_undone_update_takes_its_new_library_away() {
    let scene = Scene { has_core: false, ..Scene::plain(Kind::Portable) };
    for step in 0..actions(&scene).len() {
        let mut machine = Machine::new(scene.clone());
        let end = install(&mut machine, &Faults::from([(step, Fault::Fails)]));
        assert!(if matches!(end, Action::Finish { .. }) { machine.is_new() } else { machine.is_old() }, "step {step}: {:?}", machine.files);
    }
}

fn admin(commands: u8) -> (Machine, Action) {
    let scene = Scene { needs_admin: true, ..Scene::plain(Kind::App) };
    let step = actions(&scene).iter().position(|name| *name == "osascript").unwrap();
    let mut machine = Machine::new(scene);
    let end = install(&mut machine, &Faults::from([(step, Fault::Script(commands))]));
    (machine, end)
}

#[test]
fn a_backup_that_stays_is_no_failed_update() {
    let (machine, end) = admin(4);
    assert!(matches!(end, Action::Finish { .. }) && machine.is_new(), "{end:?}");
}

#[test]
fn the_only_copy_of_the_app_is_kept() {
    let (machine, end) = admin(14);
    let Action::Fail { error } = end else { panic!("{end:?}") };
    assert!(error.contains("The old version is at "), "{error}");
    assert_eq!(machine.lost(), Vec::<String>::new());
}

#[test]
fn a_tarball_without_a_folder_brings_its_license() {
    let mut machine = Machine::new(Scene { is_loose: true, ..Scene::plain(Kind::Tar) });
    install(&mut machine, &Faults::new());
    assert!(machine.is_new() && machine.files.values().any(|text| text == "new license"), "{:?}", machine.files);
}

/// Neither a kill nor a full disk leaves half a license.
#[test]
fn a_license_comes_whole() {
    for kind in [Kind::Portable, Kind::Tar] {
        let scene = Scene::plain(kind);
        for step in 0..actions(&scene).len() - 1 {
            let mut machine = Machine::new(scene.clone());
            install(&mut machine, &Faults::from([(step, Fault::Halfway)]));
            assert!(machine.has_whole_license(), "step {step}: {:?}", machine.files);
        }
    }
}

/// An empty license in the package is no reason to lose the one that is there.
#[test]
fn an_empty_license_replaces_nothing() {
    for kind in [Kind::Portable, Kind::Tar] {
        let mut machine = Machine::new(Scene { license: Thing::Empty, ..Scene::plain(kind) });
        install(&mut machine, &Faults::default());
        assert!(machine.has_whole_license(), "{:?}", machine.files);
    }
}

#[test]
fn start_only_starts_once() {
    let mut machine = Machine::new(Scene::plain(Kind::Portable));
    let mut installer = machine.installer();
    let first = installer.start().unwrap();
    let reply = machine.run(&first, None);
    let second = installer.next(&reply).unwrap();
    assert_ne!(first, second);
    assert_eq!(installer.start().unwrap(), second);
}

/// Every place where a portable update can be killed, then again in the next one.
#[test]
fn a_start_after_a_killed_portable_update_has_one_version() {
    let scene = Scene::plain(Kind::Portable);
    let count = actions(&scene).len();
    for first in 0..count {
        for second in 0..count {
            let mut machine = Machine::new(scene.clone());
            for steps in [first, second] {
                install_until(&mut machine, &Faults::new(), steps);
                if !machine.can_start() {
                    break;
                }
                machine.restart(false);
                assert!(machine.is_sound(), "{first}, {second}: {:?}", machine.files);
                assert_eq!(machine.leftovers(), Vec::<&String>::new(), "{first}, {second}");
            }
        }
    }
}

/// Without room for its backup the old library would be lost.
#[test]
fn a_backup_that_cannot_go_stops_the_update() {
    let scene = Scene { stale: 7, ..Scene::plain(Kind::Portable) };
    let step = actions(&scene).iter().position(|name| *name == "remove").unwrap();
    let mut machine = Machine::new(scene);
    let Action::Fail { error } = install(&mut machine, &Faults::from([(step, Fault::Fails)])) else { panic!("it went on") };
    assert_eq!(error, "Could not remove the backup of an earlier update: boom");
    assert!(machine.is_old());
}

/// The error said where the only copy is; pressing "Update" again or opening that copy deleted it.
#[test]
fn the_only_copy_outlives_the_next_clean_up() {
    let (mut machine, _) = admin(6);
    let old = Machine::tree(&machine.before, &machine.parts()[0]);
    machine.tidy(&Faults::new());
    let app = machine.set_aside().unwrap();
    assert_eq!(Machine::tree(&machine.files, &app), old);
    machine.site.exe = format!("{app}/Contents/MacOS/Enquadre");
    machine.restart(false);
    assert_eq!(Machine::tree(&machine.files, &app), old);
}

/// The clean-up had set the new library aside when the old one could not go back.
#[test]
fn a_clean_up_that_fails_leaves_every_library_there() {
    let scene = Scene::plain(Kind::Portable);
    for steps in 0..actions(&scene).len() {
        for at in 0..8 {
            let mut machine = Machine::new(scene.clone());
            install_until(&mut machine, &Faults::new(), steps);
            if machine.can_start() {
                machine.restart_with(false, &Faults::from([(at, Fault::Fails)]));
                assert!(machine.can_start(), "{steps}, {at}: {:?}", machine.files);
                machine.restart(false);
                assert!(machine.is_sound(), "{steps}, {at}: {:?}", machine.files);
            }
        }
    }
}
