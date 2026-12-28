# Architecture

enquadre is a port of [Microck/enquadre](https://github.com/Microck/enquadre) (AGPL-3.0-only) from Rust and GPUI to
[Blood](https://github.com/anomalyco/blood) and [Rune](https://github.com/anomalyco/rune), tested with
[Tear](https://github.com/anomalyco/tear).

| Path | Language | Holds |
|---|---|---|
| `core/pkg/model` | Blood | Points, rects, shapes, the document and its orientation and layout |
| `core/pkg/edit` | Blood | The editor: history, gestures, hit tests, crop, layers |
| `core/pkg/capture` | Blood | The capture screen's state machine, its chrome and the frame it shows |
| `core/pkg/render` | Blood | Text, shapes, redaction, frames, compositing, image files |
| `core/pkg/config` | Blood | Settings text, shortcuts, the after-capture command, arguments, debug log lines |
| `core/pkg/update` | Blood | Release manifests, signatures, install detection |
| `core/pkg/media` | Blood | Synthesized sounds, HDR tone mapping |
| `core/pkg/enquadre` | Blood | The C ABI: one `abi_<package>.blood` per package, no logic |
| `crates/core` | Rust | Safe bindings, one module per package, no logic |
| `crates/app` | Rust | Rune windows and what only the OS can do: tray, hotkeys, capture, clipboard, files |
| `crates/tear` | Rust | Tear property tests and model tests against the real core |

## Rules

- **Logic goes in Blood.** If a decision can be tested without a screen, it's in `core/`. Rust shows state and calls the OS.
- **The core is pure.** Every package except `enquadre` has `caps: []`: no files, clock, network or randomness. Rust passes those in.
- **State stays in Blood.** A stateful object is a `std.hot` box behind a `u64` handle. Rust owns the handle and frees it on drop.
- **JSON for commands and state, raw slices for pixels.** Pixels are straight RGBA8, row by row, top first, with no padding.
- **A trap is a bug.** Exports return a value for bad input instead of trapping. `Trap` in Rust only reports what slipped through.

## Processes

The app is one executable with one process per role. The core reads the command line, `crates/app/src/main.rs` starts the role:

| Command | Role |
|---|---|
| `Enquadre` | The tray: menu, global shortcuts, clipboard, sounds, update checks. A second one leaves at once |
| `--capture` | One capture, with `--copy` or `--save` to finish on mouse release. Started by the tray, or by the desktop on Wayland |
| `--countdown N` | The seconds left before a delayed capture |
| `--editor`, `--capture-editor` | An editor for the image on its standard input. The second is started early, while the area is being selected, and waits |
| `--open`, a file name | An editor for a file, after a dialog or directly |
| `--save` | The save dialog for the image on its standard input |
| `--settings`, `--welcome` | The Settings window and the first-launch window |
| `--hold-clipboard` | Linux: serves a text until another app copies |

- **Children report to the tray.** They inherit a pipe (`report.rs`) and send copies, finished saves, sounds and the selected area through it. The tray does what outlives a window. Without a tray, the process does it itself; on Linux it then stays until another app copies.
- **Settings are one text file.** Every process reads it when it needs it and writes it under a lock (`store.rs`). The tray takes new shortcuts and refreshes its menu when a window it opened closes, not when the file is edited by hand.
- **One capture at a time.** The process that captures holds `capture.lock`.

## The app crate

| Module in `crates/app/src` | Holds |
|---|---|
| `tray.rs`, `shortcuts.rs`, `child.rs`, `report.rs` | The coordinator, the shortcuts, starting processes and listening to them |
| `capture/` | The screenshot, the selection and its windows, painted by the processor so that they show at once |
| `editor/` | The editor window: `session.rs` hands events to the core, `painter.rs` composes off the UI thread, `stage.rs`, `chrome.rs` and `panels.rs` draw |
| `settings_ui/`, `update_ui.rs`, `welcome.rs`, `countdown.rs` | The other windows |
| `output.rs`, `files.rs`, `sound.rs` | What happens to a finished image |
| `dialog.rs` | The desktop's open, save and folder dialogs. Linux needs a desktop portal for them |
| `platform/` | What only the OS can do. `mod.rs` lists it, and each system has the same functions |
| `updater/` | Runs the steps of the core's installer: requests, files, programs |
| `site.rs` | Links, app id and update key from build-time variables. All are empty by default |

Work that takes long runs on its own thread and `output::finish` waits for it before the process ends. A file lock goes through `store::Locked`: it unlocks on drop, because a child that is just starting still has a copy of the open file.

On X11 the capture window belongs to no window manager and has no background, so the screen stays as it is until the first frame.

The after-capture command never gets a path that a shell could misread. A command can start other shells, scripts or `ssh`, and each reads the path again, so quoting it right for all of them is not possible. `config.shell_line` takes only letters and a few signs, and `files::run` makes a link with such a name for any other file.

## Tests

| Where | What |
|---|---|
| `core/pkg/*/*_tests.blood` | The logic |
| `crates/tear` | The core against generated input |
| `crates/app` | Windows without a screen (Rune's headless runtime), files, processes, updates in a temporary folder |
| `scripts/e2e-x11.sh` | The real program on a private X11 screen: captures, editor, tray and Settings, checked pixel by pixel in half a minute |

`crates/tear/tests` holds the properties, one file per area: `edit_*`, `capture_*`, `render_*` and `update*`. `*_regressions.rs` pins what they found, as plain tests. `crates/tear/src` holds the models that `tear test crates/tear` drives: `capture-screen`, `edit-session`, `renderer-caches`, `sound-queue` and `updates`. The app has properties of its own, for its windows, next to its other tests. The README says how to run them, with other seeds and longer.

A failure is fixed in the code, and its shrunk input becomes a plain test. A property changes only when it was wrong about what the program should do.

`ENQUADRE_TRACE=1` prints when each step of a capture happened, in microseconds. The end-to-end script waits for those lines.

Windows and macOS code can be checked from Linux without the core: `ENQUADRE_SKIP_CORE=1 cargo clippy --all-targets --target x86_64-pc-windows-msvc -p enquadre`. GitHub Actions builds and tests both and takes a real screen capture there. Nothing has run on a Wayland compositor yet.
