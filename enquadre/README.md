<div align="center">
  <img src="assets/logo/enquadre-256.png" width="128" height="128" alt="enquadre logo">
  <h1>enquadre</h1>
  <p>a fast, offline screenshot tool, ported to blood and rune.</p>
</div>

---

this is a port of [Microck/enquadre](https://github.com/Microck/enquadre), a screenshot tool written in rust and gpui. the port keeps its behavior, layout, texts and settings file. the logic is written in [Blood](https://github.com/anomalyco/blood), the windows use [Rune](https://github.com/anomalyco/rune), and [Tear](https://github.com/anomalyco/tear) tests the logic with generated input.

it is a separate project. report its bugs here, and look for signed downloads and support for the original in its own repository.

## how it works

1. **freeze the screen** with `Ctrl+PrtSc` (windows), `Cmd+Shift+1` (macos), or `Ctrl+Shift+F9` (linux X11).
2. **snap or drag** a window, inner pane, or custom region, then nudge by 1 px with arrow keys.
3. **copy, save, or annotate** with arrows, text, redaction, numbered steps, spotlight, and mesh frames.
4. **copy text offline** with `Ctrl+Shift+C` using system ocr or optional PaddleOCR.

on linux, the program loads `libxkbcommon`, `libxkbcommon-x11` and `libvulkan` when it starts. most desktops have them; on debian and ubuntu the packages are `libxkbcommon0`, `libxkbcommon-x11-0` and `libvulkan1` with a vulkan driver such as `mesa-vulkan-drivers`.

on wayland, apps get no global shortcuts. bind `Enquadre --capture` in the keyboard settings of your desktop.

there is no account, no cloud drive and no telemetry. a plain build makes no update checks either (see [updates](#updates)). the one download it offers is PaddleOCR, and only when you choose it.

## platform status

| platform | state |
| --- | --- |
| linux x64, X11 | built and tested, with the real windows driven by a script on a virtual screen |
| linux x64, wayland | built, never run on a compositor |
| linux arm64 | has a build target, never built or run |
| windows x64 | built and tested by github actions, with a real screen capture. nobody has used the windows by hand |
| macos arm64 | the same |
| windows 11 arm64, macos 14.4+ x64 | has a build target, never built or run |

expect problems on windows and macos until someone has used it there. the installer, disk image and package manager files in `packaging` have not been used for a release yet.

## build from source

you need two tools:

- **rust**, through [rustup](https://rustup.rs). it picks the version in `rust-toolchain.toml` by itself.
- **blood 0.0.25**, on your `PATH`, in `~/.blood/bin`, or named by the `BLOOD` variable. the version is pinned in `core/workspace.blood`.

windows also needs the msvc build tools and the windows sdk, macos needs xcode.

```bash
(cd core && blood pkg fetch)
cargo build -p enquadre --release --locked
target/release/Enquadre
```

cargo runs blood to build the core. it becomes part of the executable on linux and on macs with apple silicon. on windows and on intel macs it is a library that has to stay beside the executable: `enquadre_core.dll` or `libenquadre_core.dylib`.

use `--profile dist` for a smaller executable that takes longer to build.

### run it

| command | what it does |
| --- | --- |
| `Enquadre` | starts the tray |
| `Enquadre --capture` | captures now. add `--copy` or `--save` to finish on mouse release |
| `Enquadre --settings` | opens the settings |
| `Enquadre picture.png` | opens a picture in the editor |

settings are plain text in `settings.txt`, in `%LOCALAPPDATA%\Enquadre` (windows), `~/Library/Application Support/Enquadre` (macos), or `~/.config/Enquadre` (linux). the original uses the same file, so quit one before you start the other. set `ENQUADRE_SETTINGS_DIR` to use another folder.

### after capture

the settings can hold a command that runs after every copy and save, here to upload the picture:

```
after curl -s -F file=@{file} https://example.com/upload
```

`{file}` becomes the path of the picture, also between quotes. without it, the path goes last. a link that the command prints is copied. on linux and macos `sh` runs the command, on windows `cmd`.

a file name can hold signs that a shell runs as code, like `$(...)` or `'`. the command then gets a link to the file, under a name with `_` in their place. what it writes to the link ends up in the file, but `rm` and `mv` only touch the link.

## tests

```bash
cargo test -p enquadre-core    # the bindings to the core
cargo test -p enquadre         # the app: windows without a screen, files, updates
cargo test -p enquadre-tear    # generated input against the core
```

the core's own tests run per package from the `core` folder:

```bash
cd core && for package in model edit capture render config update media; do blood test pkg/$package; done
```

### tear

[Tear](https://github.com/anomalyco/tear) makes up input, checks that a rule holds for it, and shrinks what breaks the rule to a small example. `cargo test -p enquadre-tear` runs every rule with new input each time. a failure prints a `PBT_REPLAY=...` line that runs the same input again, and it runs first in the next test. these change a run:

| variable | does |
| --- | --- |
| `PBT_PROFILE=nightly` | 1000 inputs for every rule. takes many minutes, so name one file: `--test edit_state` |
| `PBT_SEED=7` | the same input every time |
| `PBT_REPLAY=...` | one input, from the line of a failure |
| `PBT_STATS=1` | prints how often each kind of input came up. needs `-- --nocapture` |

the folder also has models: random actions against a small copy of what the core should do. they need tear's command line, from its repository:

```bash
tear test crates/tear                                  # all models
tear test crates/tear --test edit-session --runs 200 --seeds 1..5
tear test crates/tear --plant-bug                      # with a bug on purpose, which must fail
```

on linux, one script runs the real program on a private X11 screen and compares what it copies and saves with the screen, pixel by pixel. it takes half a minute and leaves your settings and clipboard alone. it needs `xvfb`, `xdotool`, `xclip`, `imagemagick` and `dbus`:

```bash
scripts/e2e-x11.sh
```

debug builds can draw their windows to a picture, which is the quickest way to look at a change:

```bash
target/debug/Enquadre --settings --scene own --settle --snap settings.png
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) says what lives where.

## ship your own build

whoever ships a build sets these variables for `cargo build`. all are optional.

| variable | holds |
| --- | --- |
| `ENQUADRE_APP_ID` | the app's id: desktop entry, bundle identifier, notifications. use a reverse domain name you own. `local.enquadre.Enquadre` when unset |
| `ENQUADRE_REPOSITORY_URL` | the repository |
| `ENQUADRE_WEBSITE_URL` | the website, for the packages |
| `ENQUADRE_UPDATE_URL` | the newest release as json |
| `ENQUADRE_RELEASES_URL` | the page of all releases. downloads must be below it |
| `ENQUADRE_UPDATE_PUBKEY` | a minisign public key |

for a build that runs on other machines, set the variables in [packaging/README.md](packaging/README.md) as well. without `BLOOD_CPU=generic` the core needs an x64 cpu with AVX2.

then make the packages. set the first three variables for these scripts too:

| script | makes |
| --- | --- |
| `packaging/linux/package.sh 0.1.0 amd64` | `.tar.xz`, AppImage and Flatpak |
| `packaging/macos/bundle.sh 0.1.0 arm64` | `Enquadre.app` and a `.dmg` |
| `packaging/windows/package.ps1 -Version 0.1.0 -Arch x64` | the installer and a portable `.zip` |
| `packaging/release.sh 0.1.0 <folder>` | `SHA256SUMS.txt`, its signature, `latest.json`, the homebrew cask and the scoop manifest |

### updates

without `ENQUADRE_UPDATE_URL` a build never looks for updates and the settings show no updates section. nothing in this repository points at the server or the key of the original.

with it, direct installs read the json once a day. `packaging/release.sh` writes that file, `latest.json`. an update is installed only if the signature matches the public key and the version, and the download matches its checksum. without a public key, the settings offer the release page.

create the key pair once, on a machine you trust, and keep the secret key out of the repository:

```bash
minisign -G -p update.pub -s enquadre-update.key
```

## credits and license

[enquadre](https://github.com/Microck/enquadre) is made by Microck. its editor layout is inspired by [edit.here](https://github.com/opencoredev/edit.here) (mit). icons from [hugeicons](https://hugeicons.com) free icons (mit); capture sounds from [cuelume](https://github.com/danielwh2/cuelume) (mit); inter and [ioskeley mono](https://github.com/ahatem/IoskeleyMono/releases/tag/v2.2.0) fonts under the sil open font license.

copyright (c) 2026 Microck. this port is licensed under the same terms, the [GNU Affero General Public License, version 3 only](LICENSE). third-party components keep their own licenses.
