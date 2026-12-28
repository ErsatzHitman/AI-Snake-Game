//! Several updates, checksums and update checks at once: the steps of each run in any order, with
//! failures, and must not disturb the others. Every installed copy must stay whole.

#[allow(dead_code)]
mod disk;

use disk::*;
use enquadre_core::update::{Action, Checker, Installer, Poll, Sha256};
use serde::{Deserialize, Serialize};
use tear_host::{Choice, Failure, GenDesc, Host, HostCtx, Hosts, Sent, Test, TestInfo, World, g};

/// Lets one checksum miss a piece.
const BUG: &str = "lost-piece";
const DAY: u64 = 24 * 60 * 60;
/// More than any update takes.
const MANY: usize = 60;
const REACHED: [&str; 8] = ["installed", "restarted", "failed", "undone", "three at once", "digest", "checked", "slept"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Act {
    Begin { scene: Scene },
    /// Runs the next `count` actions of an update; the first one with `fault`.
    Step { n: usize, count: usize, fault: Option<Fault> },
    /// Drops an update in the middle, as a killed app does, and starts the app again.
    Kill { n: usize },
    Hash { n: usize, len: usize, byte: u8 },
    Digest { n: usize },
    /// The background thread wakes up some time later.
    Wake { later: u64, is_allowed: bool },
}

struct Update {
    machine: Machine,
    installer: Installer,
    action: Action,
    faults: usize,
}

pub struct Office {
    updates: Vec<Update>,
    hashes: Vec<(Sha256, Vec<u8>)>,
    checker: Checker,
    now: u64,
    last_check: u64,
    seen: Vec<&'static str>,
}

fn wrong(why: impl Into<String>) -> Failure {
    Failure::assert("agrees-with-the-model", why.into())
}

impl Update {
    /// What must hold after every step.
    fn check(&self) -> Result<&'static str, Failure> {
        let machine = &self.machine;
        if let Some(path) = machine.trampled() {
            return Err(wrong(format!("{path} changed")));
        }
        let whole = machine.is_old() || machine.is_new();
        if !machine.is_new() && !machine.lost().is_empty() {
            return Err(wrong(format!("lost {:?} after {:?}", machine.lost(), machine.log)));
        }
        if !whole && machine.scene.kind != Kind::Portable && self.faults < 2 && !matches!(self.action, Action::Inspect { .. }) {
            return Err(wrong(format!("neither version is whole after {:?}", machine.log)));
        }
        if machine.log.len() > MANY {
            return Err(wrong("the update never ends"));
        }
        match &self.action {
            Action::Finish { .. } if machine.scene.kind != Kind::Setup && !machine.is_new() => Err(wrong(format!("finished with {:?}", machine.files))),
            Action::Fail { error } if error.is_empty() => Err(wrong("failed without a word")),
            Action::Fail { .. } if self.faults < 2 && !machine.is_old() => Err(wrong(format!("one failure left {:?}", machine.files))),
            Action::Finish { .. } | Action::Fail { .. } if !machine.is_cleanup_broken && self.faults < 2 && !machine.leftovers().is_empty() => {
                Err(wrong(format!("left {:?}", machine.leftovers())))
            }
            Action::Finish { .. } => Ok("installed"),
            Action::Fail { .. } if machine.log.contains(&"rename") => Ok("undone"),
            Action::Fail { .. } => Ok("failed"),
            _ => Ok(""),
        }
    }

    fn step(&mut self, fault: Option<Fault>) -> Result<(), Failure> {
        if is_final(&self.action) {
            return Ok(());
        }
        let fault = fault.filter(|fault| match fault {
            Fault::Corrupt => matches!(self.action, Action::Download { .. }),
            Fault::Script(_) => matches!(&self.action, Action::Run { program, .. } if program.ends_with("osascript")),
            _ => true,
        });
        self.faults += match fault {
            Some(Fault::Script(bits)) => bits.count_ones() as usize,
            fault => usize::from(fault.is_some()),
        };
        let reply = self.machine.run(&self.action, fault);
        self.action = self.installer.next(&reply).map_err(|trap| wrong(trap.to_string()))?;
        Ok(())
    }
}

impl Office {
    fn act(&mut self, act: Act, bug: bool) -> Result<(), Failure> {
        let trap = |trap: enquadre_core::Trap| wrong(trap.to_string());
        match act {
            Act::Begin { scene } => {
                let machine = Machine::new(scene);
                let mut installer = machine.installer();
                let action = installer.start().map_err(trap)?;
                self.updates.push(Update { machine, installer, action, faults: 0 });
                if self.updates.len() == 3 {
                    self.seen.push("three at once");
                }
            }
            Act::Step { n, count, fault } => {
                let Some(update) = (!self.updates.is_empty()).then(|| n % self.updates.len()) else { return Ok(()) };
                for i in 0..count {
                    self.updates[update].step(fault.filter(|_| i == 0))?;
                    self.updates[update].check()?;
                }
                if is_final(&self.updates[update].action) {
                    let update = self.updates.remove(update);
                    self.seen.push(update.check()?);
                }
            }
            Act::Kill { n } => {
                if !self.updates.is_empty() {
                    let Update { mut machine, .. } = {
                        let update = self.updates.remove(n % self.updates.len());
                        update.check()?;
                        update
                    };
                    machine.mounted = None;
                    // Another backup without the executable's is not of an update that finished.
                    if machine.can_start() && (machine.scene.stale == 0 || machine.scene.stale & 1 == 1) {
                        machine.restart(false);
                        if !machine.is_sound() || !machine.leftovers().is_empty() {
                            return Err(wrong(format!("the next start left {:?} after {:?}", machine.files, machine.log)));
                        }
                        self.seen.push("restarted");
                    }
                }
            }
            Act::Hash { n, len, byte } => {
                if n >= self.hashes.len() {
                    self.hashes.push((Sha256::new().map_err(trap)?, Vec::new()));
                }
                let n = n.min(self.hashes.len() - 1);
                let (hash, bytes) = &mut self.hashes[n];
                bytes.extend(std::iter::repeat_n(byte, len));
                if !(bug && len == 64) {
                    hash.push(&vec![byte; len]).map_err(trap)?;
                }
            }
            Act::Digest { n } => {
                if !self.hashes.is_empty() {
                    let (hash, bytes) = self.hashes.remove(n % self.hashes.len());
                    let got = hash.finish().map_err(trap)?;
                    if got != digest(&bytes) {
                        return Err(wrong(format!("{got} for {} bytes", bytes.len())));
                    }
                    self.seen.push("digest");
                }
            }
            Act::Wake { later, is_allowed } => {
                self.now += later;
                let is_due = is_allowed && (self.last_check == 0 || self.now - self.last_check >= DAY);
                let poll = self.checker.poll(true, is_allowed, "", self.now).map_err(trap)?;
                if poll != if is_due { Poll::Check } else { Poll::Sleep } {
                    return Err(wrong(format!("{poll:?} at {}, {} after the last check", self.now, self.now - self.last_check)));
                }
                if is_due {
                    self.last_check = self.now;
                }
                self.seen.push(if is_due { "checked" } else { "slept" });
            }
        }
        Ok(())
    }
}

pub struct Desk;

impl Host for Desk {
    type App = Office;
    type Action = Act;
    type Reply = ();
    type Snap = Vec<String>;

    fn open(&self, _: &HostCtx) -> Result<Office, Failure> {
        let checker = Checker::new("").map_err(|trap| wrong(trap.to_string()))?;
        Ok(Office { updates: Vec::new(), hashes: Vec::new(), checker, now: 1_700_000_000, last_check: 0, seen: Vec::new() })
    }

    fn act(&self, app: &mut Office, act: Act, ctx: &HostCtx) -> Result<(), Failure> {
        app.seen.clear();
        app.act(act, ctx.bug.as_deref() == Some(BUG))
    }

    fn observe(&self, app: &Office, _: &HostCtx) -> Option<Vec<String>> {
        Some(app.updates.iter().map(|update| format!("{:?} {}", update.machine.scene.kind, update.machine.log.join(" "))).collect())
    }
}

pub struct Updates;

impl Test for Updates {
    type State = ();
    type Action = Act;

    fn info(&self) -> TestInfo {
        let cover = REACHED.map(|label| tear_host::CoverRequirement { label: label.to_owned(), min_percent: 1. });
        TestInfo {
            id: "updates".to_owned(),
            description: Some("Updates, checksums and update checks side by side, with failures at any step".to_owned()),
            max_steps: Some(60),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["office".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: Some(cover.to_vec()),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("office", Desk)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<Act>> {
        let office = w.app::<Office>("office");
        let n = || ("n", g::int(0, 2));
        let bytes = [n(), ("len", g::element([0, 1, 55, 56, 63, 64, 65, 1000])), ("byte", g::int(0, 255))];
        let mut out = vec![
            Choice::generated("hash", g::object([("Hash", g::object(bytes))])).weight(2),
            Choice::generated("digest", g::object([("Digest", g::object([n()]))])),
            Choice::generated("wake", g::object([("Wake", g::object([("later", g::element([0, 1, 21_600, 43_200, 86_399, 86_400])), ("is_allowed", mostly(true))]))])),
        ];
        if office.updates.len() < 3 {
            out.push(Choice::generated("begin", g::object([("Begin", g::object([("scene", any_scene())]))])).weight(3));
        }
        if !office.updates.is_empty() {
            let step = |fault| g::object([("Step", g::object([n(), ("count", g::int(1, 12)), ("fault", fault)]))]);
            out.push(Choice::generated("step", step(g::constant(None::<Fault>))).weight(8));
            out.push(Choice::generated("fault", step(any_fault())).weight(3));
            out.push(Choice::generated("kill", g::object([("Kill", g::object([n()]))])));
        }
        out
    }

    fn act(&self, w: &mut World<'_, ()>, act: Act) -> Result<(), Failure> {
        w.send("office", act);
        Ok(())
    }

    fn reply(&self, _: &mut World<'_, ()>, _: &Sent, _: serde_json::Value) -> Result<(), Failure> {
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<Office>("office").seen.iter().filter(|label| !label.is_empty()).for_each(|label| w.collect(*label));
        Ok(())
    }
}

fn mostly(value: bool) -> GenDesc {
    g::frequency([(5, g::constant(value)), (1, g::constant(!value))])
}

fn any_scene() -> GenDesc {
    let thing = || g::frequency([(8, g::constant("Whole")), (1, g::element(["Missing", "Empty", "Folder"]))]);
    g::object([
        ("kind", g::element(["Portable", "Portable", "App", "Setup", "Image", "Tar"])),
        ("has_core", mostly(true)),
        ("has_runtime", g::boolean()),
        ("has_license", g::boolean()),
        ("stale", g::int(0, 7)),
        ("exe", thing()),
        ("core", thing()),
        ("runtime", thing()),
        ("license", thing()),
        ("is_loose", g::boolean()),
        ("needs_admin", g::boolean()),
    ])
}

fn any_fault() -> GenDesc {
    g::frequency([(4, g::element(["Fails", "Denied", "Halfway", "Refuses", "Corrupt"])), (1, g::object([("Script", g::int(1, 15))]))])
}
