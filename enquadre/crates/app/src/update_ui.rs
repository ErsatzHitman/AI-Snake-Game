//! Updates in the Settings window. Without configured updates the section isn't there.

use crate::{
    log, output,
    settings_ui::{
        State,
        widgets::{self, small_button, small_text, toggle},
    },
    site,
    theme::{self, EDGE, MEDIUM, PROBLEM, QUIET, RAISED, SUBTLE, TEXT, label, rgb, rgba},
    updater,
};
use enquadre_core::update::{Release, Version};
use rune::{AppHandle, CloseResponse, El, Tx, row};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub enum Updates {
    /// Not set up in this build.
    #[default]
    Off,
    /// A package manager brings them.
    Managed { manager: String, command: Option<String> },
    Direct { has_transport: bool, status: Status },
}

pub enum Status {
    Idle,
    Checking,
    UpToDate,
    Available { release: Release, can_install: bool },
    Installing(Version),
    CheckFailed(String),
    /// Offers the page at `url` instead.
    InstallFailed { problem: String, url: String },
}

/// This process is replacing files, because no tray runs that could do it.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// Keeps the window open while files are being replaced.
pub fn on_close_request(_: &mut State, _: &mut Tx) -> CloseResponse {
    if INSTALLING.load(Ordering::SeqCst) { CloseResponse::Defer } else { CloseResponse::Close }
}

impl Updates {
    pub fn load() -> Updates {
        if !updater::is_on() {
            return Updates::Off;
        }
        let install = updater::install_info();
        if install.is_managed {
            let manager = install.manager_name.clone().unwrap_or_else(|| "your package manager".into());
            return Updates::Managed { manager, command: install.upgrade_command.clone() };
        }
        Updates::Direct { has_transport: updater::has_transport(), status: Status::Idle }
    }

    fn set(&mut self, new: Status) {
        if let Updates::Direct { status, .. } = self {
            *status = new;
        }
    }

    /// A state for pictures and tests.
    pub fn scene(name: &str) -> Updates {
        let Some(version) = log::answer(Version::parse("9.8.7")).flatten() else { return Updates::Off };
        let release = Release { version: version.clone(), url: String::new(), manifest: None };
        let status = match name {
            "managed" => return Updates::Managed { manager: "Homebrew".into(), command: Some("brew upgrade --cask enquadre".into()) },
            "available" => Status::Available { release, can_install: true },
            "page" => Status::Available { release, can_install: false },
            "installing" => Status::Installing(version),
            "checking" => Status::Checking,
            "current" => Status::UpToDate,
            "unreachable" => Status::CheckFailed("Could not reach the update server.".into()),
            "failed" => Status::InstallFailed { problem: "Downloaded update failed checksum verification.".into(), url: String::new() },
            _ => Status::Idle,
        };
        Updates::Direct { has_transport: name != "no-curl", status }
    }
}

fn check(s: &mut State) {
    let Updates::Direct { status, .. } = &mut s.updates else { return };
    if matches!(status, Status::Checking | Status::Installing(_)) {
        return;
    }
    *status = Status::Checking;
    let app = s.app.clone();
    std::thread::spawn(move || {
        let status = match updater::check() {
            Ok(None) => Status::UpToDate,
            Ok(Some(release)) => Status::Available { can_install: updater::can_install(&release), release },
            Err(problem) => Status::CheckFailed(problem),
        };
        app.update(move |s, _| s.updates.set(status));
    });
}

fn install(s: &mut State, release: &Release) {
    let Updates::Direct { status, .. } = &mut s.updates else { return };
    if matches!(status, Status::Installing(_)) {
        return;
    }
    *status = Status::Installing(release.version.clone());
    let (app, release) = (s.app.clone(), release.clone());
    std::thread::spawn(move || match updater::ask_tray(&release) {
        // Work of this process, which must not end in the middle of it.
        Ok(false) => output::start(move || {
            INSTALLING.store(true, Ordering::SeqCst);
            let result = updater::install(&release).and_then(updater::Installed::launch);
            INSTALLING.store(false, Ordering::SeqCst);
            finish(&app, release, result);
        }),
        answer => finish(&app, release, answer.map(drop)),
    });
}

/// Makes way for the updated build, or shows what went wrong.
fn finish(app: &AppHandle<State>, release: Release, result: Result<(), String>) {
    app.update(move |s, tx| match result {
        Ok(()) => tx.quit(),
        Err(problem) => s.updates.set(Status::InstallFailed { problem, url: release.url }),
    });
}

pub fn section(s: &State) -> Option<El> {
    let updates = match &s.updates {
        Updates::Off => return None,
        Updates::Managed { manager, command } => {
            let mut managed = widgets::section("Updates").child(small_text(format!("Updates are managed by {manager}."), SUBTLE).px(10.));
            if let Some(command) = command {
                let command = label(command.clone()).font(theme::mono(12.)).selectable(true);
                managed = managed.child(row().mx(10.).mt(4.).px(10.).py(6.).radius(8.).fill(rgb(RAISED)).border(1., rgba(EDGE)).child(command));
            }
            managed
        }
        Updates::Direct { has_transport, status } => {
            let checks = s.settings.check_updates;
            let (words, color) = words(status, *has_transport, checks);
            let line = row()
                .items_center()
                .justify_between()
                .gap(12.)
                .px(10.)
                .child(small_text(words, color).key("update-status").truncate().shrink())
                .child(action(status));
            let switch = toggle("check-updates", "Check for updates", checks)
                .on_press(move |s: &mut State| s.change(move |settings| settings.check_updates = !checks));
            widgets::section("Updates").child(switch).child(line)
        }
    };
    Some(updates)
}

fn words(status: &Status, has_transport: bool, checks: bool) -> (String, u32) {
    match status {
        Status::Idle if !has_transport => ("Install curl to check for updates.".into(), PROBLEM),
        Status::Idle if checks => ("Checks for updates once a day.".into(), QUIET),
        Status::Idle => ("Automatic checks are off.".into(), QUIET),
        Status::Checking => ("Checking for updates...".into(), SUBTLE),
        Status::UpToDate => (format!("Up to date ({}).", site::VERSION), SUBTLE),
        Status::Available { release, .. } => (format!("Version {} is available.", release.version), TEXT),
        Status::Installing(version) => (format!("Updating to {version}..."), SUBTLE),
        Status::CheckFailed(problem) | Status::InstallFailed { problem, .. } => (problem.clone(), PROBLEM),
    }
}

fn action(status: &Status) -> El {
    let page = |words, url: &str| {
        let url = url.to_owned();
        small_button("download-update", words).on_press(move |_: &mut State| updater::open_release_page(&url))
    };
    let faded = |key, words: &'static str| {
        row().key(key).center().h(28.).px(8.).child(label(words).font(theme::sans(14., MEDIUM)).color(rgb(QUIET)))
    };
    match status {
        Status::Available { release, can_install: true } => {
            let release = release.clone();
            small_button("install-update", "Update now").on_press(move |s: &mut State| install(s, &release))
        }
        Status::Available { release, .. } => page("Download", &release.url),
        Status::InstallFailed { url, .. } => page("Open release page", url),
        Status::Installing(_) => faded("installing-update", "Updating..."),
        Status::Checking => faded("check-updates-now", "Check now"),
        Status::Idle | Status::UpToDate | Status::CheckFailed(_) => small_button("check-updates-now", "Check now").on_press(check),
    }
}
