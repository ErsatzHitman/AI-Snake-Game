//! Turns the bundled SVGs into Rune icons, passes on the site's addresses and, on Windows, embeds
//! the app's icon and manifest.

use std::{env, fmt::Write, fs, path::Path};

/// Addresses and keys of whoever ships this build, with what they are when unset. Without an address,
/// what needs it is off (see `site.rs`).
const SITE: [(&str, &str); 5] = [
    ("ENQUADRE_APP_ID", "local.enquadre.Enquadre"),
    ("ENQUADRE_UPDATE_URL", ""),
    ("ENQUADRE_RELEASES_URL", ""),
    ("ENQUADRE_UPDATE_PUBKEY", ""),
    ("ENQUADRE_REPOSITORY_URL", ""),
];

fn main() {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    for (name, unset) in SITE {
        println!("cargo:rerun-if-env-changed={name}");
        let value = env::var(name).unwrap_or_default();
        println!("cargo:rustc-env={name}={}", if value.trim().is_empty() { unset } else { value.trim() });
    }

    let folder = root.join("assets/icons");
    println!("cargo:rerun-if-changed={}", folder.display());
    let mut files: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    files.retain(|path| path.extension().is_some_and(|ext| ext == "svg"));
    files.sort();
    let mut out = String::new();
    let mut names = Vec::new();
    for path in files {
        let name = path.file_stem().unwrap().to_str().unwrap();
        // The widget that shows an icon colors it.
        let svg = fs::read_to_string(&path).unwrap().replace("#000", "currentColor");
        let ident = name.replace('-', "_").to_uppercase();
        writeln!(out, "pub static {ident}: rune::Icon = rune::Icon::svg({name:?}, {svg:?});").unwrap();
        names.push(ident);
    }
    writeln!(out, "#[cfg(test)]\npub static ALL: &[&rune::Icon] = &[{}];", names.iter().map(|name| format!("&{name}")).collect::<Vec<_>>().join(", ")).unwrap();
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("icons.rs"), out).unwrap();

    link(&env::var("CARGO_CFG_TARGET_OS").unwrap());
    if env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" && cfg!(windows) {
        windows_resources(&root.join("assets"));
    }
}

/// Where the core is a shared library, puts it beside the executable and tells the executable to look
/// there, or in the bundle's Frameworks folder on macOS.
fn link(os: &str) {
    let library = Path::new(&env::var("DEP_ENQUADRE_LIBRARY").unwrap()).to_owned();
    println!("cargo:rerun-if-changed={}", library.display());
    if library.extension().is_some_and(|ext| ext == "dll" || ext == "dylib") {
        // OUT_DIR is in <profile>/build. The library is missing under ENQUADRE_SKIP_CORE.
        let out = env::var("OUT_DIR").unwrap();
        let profile = Path::new(&out).ancestors().find(|path| path.ends_with("build")).unwrap().parent().unwrap();
        if library.exists() {
            fs::copy(&library, profile.join(library.file_name().unwrap())).expect("copy the core beside the executable");
        }
        if os == "macos" {
            for place in ["@executable_path/../Frameworks", "@executable_path", "@executable_path/.."] {
                println!("cargo:rustc-link-arg=-Wl,-rpath,{place}");
            }
        }
    }
    if os == "windows" && env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc" {
        // Loaded on first use, so the tray starts without them.
        println!("cargo:rustc-link-lib=delayimp");
        for library in ["d3d11", "dxgi", "winhttp"] {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{library}.dll");
        }
    }
}

fn windows_resources(assets: &Path) {
    let file = |name: &str| {
        let path = assets.join(name).into_os_string().into_string().unwrap();
        println!("cargo:rerun-if-changed={path}");
        path
    };
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_manifest_file(&file("enquadre.manifest"))
        .set_icon(&file("logo/enquadre.ico"))
        .set_icon_with_id(&file("logo/tray.ico"), "2")
        .set("ProductName", "Enquadre")
        .set("FileDescription", "Enquadre")
        .set("LegalCopyright", "Copyright (c) 2026 Microck");
    resource.compile().expect("compile Windows resources");
}
