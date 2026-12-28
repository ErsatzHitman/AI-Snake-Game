//! Enquadre: one program, one process per role. The core reads the command line; this file only hands
//! each role to its module.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod capture;
mod child;
mod countdown;
mod dialog;
mod editor;
mod files;
mod log;
mod output;
mod paddle;
mod platform;
#[cfg(unix)]
mod raw;
mod report;
mod settings_ui;
mod shortcuts;
mod site;
mod sound;
mod store;
mod theme;
mod tray;
mod update_ui;
mod updater;
mod welcome;

use enquadre_core::{
    capture::file_name,
    config::{self, Command, Platform},
};
use report::Handoff;
use std::{io::stdin, path::Path};

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let launch = match config::launch(Platform::HOST, &args) {
        Ok(launch) => launch,
        Err(trap) => {
            eprintln!("Could not read the command line: {trap}");
            std::process::exit(2);
        }
    };
    match launch.command {
        Command::Version => return println!("{} {}", site::NAME, site::VERSION),
        Command::PreviewUsage => {
            eprintln!("usage: Enquadre --preview <input.png> [output.png]");
            std::process::exit(2);
        }
        _ => {}
    }
    if let Some(pid) = launch.wait_pid {
        platform::wait_for_pid(pid);
    }
    // Before anything starts a thread or a process: it takes its pipe out of the environment.
    report::init();
    let _log = log::init(launch.debug.as_ref(), &launch.role);
    // Without this Rune ends the process with its last window, and `finish` may have work to wait for.
    rune::orderly_exit();
    run(launch.command, launch.wait_pid.is_some());
    output::finish();
}

/// `relaunched`: an updated copy, whose tray may still be exiting.
fn run(command: Command, relaunched: bool) {
    match command {
        Command::Tray => tray::run(relaunched),
        Command::Capture(trigger) => capture::run(trigger),
        Command::Countdown(seconds) => countdown::run(seconds),
        Command::Settings => settings_ui::run(),
        Command::Welcome => welcome::run(),
        Command::HoldClipboard => child::hold_clipboard(),
        Command::File(path) => {
            if let Some(image) = from_file(&path) {
                editor::run(editor::Source::Image(image));
            }
        }
        Command::Preview { input, output } => {
            if let Some(input) = from_file(&input) {
                editor::run(editor::Source::Preview { input, output });
            }
        }
        Command::Editor => {
            if let Some(image) = Handoff::read(&mut stdin()) {
                editor::run(editor::Source::Image(image));
            }
        }
        Command::Save => {
            if let Some(image) = Handoff::read(&mut stdin()) {
                editor::save_dialog(image);
            }
        }
        Command::CaptureEditor => editor::run(editor::Source::Capture),
        Command::Open => editor::run(editor::Source::Dialog),
        Command::PreviewUsage | Command::Version => {}
    }
}

fn from_file(path: &Path) -> Option<Handoff> {
    let name = file_name(path);
    Some(Handoff::new(child::read_image(path)?, name, platform::cursor().unwrap_or_default()))
}
