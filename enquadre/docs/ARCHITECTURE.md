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
