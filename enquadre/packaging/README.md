# Packaging

The core is part of the executable on Linux and Apple silicon. Blood has no static library for Windows and
Intel Macs, so there it is a shared library that must ship with the app. `cargo build` leaves it beside the
executable.

| System | Beside `Enquadre` | Found by |
|---|---|---|
| Windows | `enquadre_core.dll`, `vcruntime140.dll` | The loader looks in the executable's folder first |
| macOS, Intel | `Contents/Frameworks/libenquadre_core.dylib` | Its name is `@rpath/libenquadre_core.dylib`; the executable looks in `../Frameworks`, then in its own folder |

- `windows/package.ps1` and `macos/bundle.sh` put these files in place.
- `vcruntime140.dll` comes from the Visual C++ redistributable of the Build Tools that linked the core
  (`VC\Redist\MSVC\<version>\<arch>\Microsoft.VC143.CRT`). Without it the app starts only where some other app
  has installed the redistributable.
- The library and the executable are one version. Replace both or neither. The portable update replaces both,
  so its zip needs both.
- Sign the library before the app that holds it. Notarization refuses an unsigned one.

## Environment of a release build

| Variable | Value | Why |
|---|---|---|
| `BLOOD_CPU` | `generic` | Without it an x86-64 core needs a CPU with AVX2 |
| `MACOSX_DEPLOYMENT_TARGET` | `14.4` | The oldest macOS that Blood builds for; without it the core needs 15.0. `Info.plist` says the same |
| `BLOOD` | path of `blood` | When it isn't in `~/.blood/bin` or `PATH`, as after its Windows installer |
| `ENQUADRE_*` | see `crates/app/src/site.rs` | Update addresses, key and links; empty turns updates off |

There is no Blood for Intel Macs. Build that version on Apple silicon with
`cargo build --profile dist --target x86_64-apple-darwin`; the core is cross-compiled.
Blood on Windows also needs LLVM (`clang` and `lld-link`) and the Visual Studio Build Tools.
