//! Builds the Blood core and links it: a static library where Blood has one (Linux and Apple
//! silicon), else a shared library that ships beside the executable.

use std::{env, path::PathBuf, process::Command};

fn main() {
    let core = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../core");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed={}", core.join("pkg").display());
    println!("cargo:rerun-if-changed={}", core.join("workspace.blood").display());
    println!("cargo:rerun-if-env-changed=BLOOD");
    println!("cargo:rerun-if-env-changed=BLOOD_CPU");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    println!("cargo:rerun-if-env-changed=ENQUADRE_SKIP_CORE");

    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let (target, emit, file) = match (os.as_str(), arch.as_str()) {
        ("linux", "x86_64") => ("linux-x64", "staticlib", "libenquadre_core.a"),
        ("linux", "aarch64") => ("linux-arm64", "staticlib", "libenquadre_core.a"),
        ("macos", "aarch64") => ("macos-arm64", "staticlib", "libenquadre_core.a"),
        ("macos", "x86_64") => ("macos-x64", "cdylib", "libenquadre_core.dylib"),
        ("windows", "x86_64") => ("windows-x64", "cdylib", "enquadre_core.dll"),
        ("windows", "aarch64") => ("windows-arm64", "cdylib", "enquadre_core.dll"),
        _ => panic!("Blood has no native library target for {os}/{arch}"),
    };

    let library = out.join(file);
    // `cargo check` never links, so a host without the target's SDK can still type-check.
    if env::var_os("ENQUADRE_SKIP_CORE").is_none() {
        let mut blood = Command::new(blood());
        blood.current_dir(&core).args(["build", "enquadre", "--release", "--emit", emit]);
        if env::var("HOST").unwrap() != env::var("TARGET").unwrap() {
            blood.args(["--target", target]);
        }
        let status = blood.arg("-o").arg(&library).status().unwrap_or_else(|error| {
            panic!("cannot run Blood ({error}). Install it from https://blood-lang.org or set BLOOD to its path")
        });
        assert!(status.success(), "blood build failed");
    }

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib={}=enquadre_core", if emit == "staticlib" { "static" } else { "dylib" });
    // The app's build script puts a shared library beside the executable, and says where to look for it.
    println!("cargo:library={}", library.display());
    if emit == "cdylib" && os == "macos" {
        // For this crate's own tests: the library is named `@rpath/libenquadre_core.dylib`.
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", out.display());
    }
    if os == "linux" {
        println!("cargo:rustc-link-lib=m");
    }
}

fn blood() -> PathBuf {
    if let Some(path) = env::var_os("BLOOD") {
        return path.into();
    }
    let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(PathBuf::from);
    home.map(|home| home.join(".blood/bin").join(if cfg!(windows) { "blood.exe" } else { "blood" }))
        .filter(|path| path.exists())
        .unwrap_or_else(|| "blood".into())
}
