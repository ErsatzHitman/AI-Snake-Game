//! PaddleOCR, the text recognition that is downloaded on request: which files is the core's to say. The
//! verified engine and models appear in the app's folder together, so closing the window or installing
//! from two windows never leaves half of them. Everything here but [`package`] blocks.

use crate::{log, store, updater};
use enquadre_core::{
    config::{self, Download, Machine, Paddle, Platform},
    render::{self, Format, Image},
    update::{InstallMethod, Sha256},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

/// The package for this machine, if there is one. Quick.
pub fn package() -> Option<&'static Paddle> {
    static PACKAGE: OnceLock<Option<Paddle>> = OnceLock::new();
    PACKAGE
        .get_or_init(|| {
            let machine = Machine {
                platform: Platform::HOST,
                arch: std::env::consts::ARCH.into(),
                gnu: cfg!(target_env = "gnu"),
                flatpak: updater::install_info().method == InstallMethod::Flatpak,
            };
            log::answer(config::paddle(&machine)).flatten()
        })
        .as_ref()
}

/// Quick.
pub fn is_installed(package: &Paddle) -> bool {
    store::file(&package.folder).is_dir()
}

fn command(program: impl AsRef<Path>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program.as_ref());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

#[cfg(windows)]
fn system_folder() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32")
}

/// The system's own `curl` or `tar`.
fn tool(name: &str) -> PathBuf {
    #[cfg(windows)]
    return system_folder().join(format!("{name}.exe"));
    #[cfg(target_os = "macos")]
    return Path::new("/usr/bin").join(name);
    #[cfg(target_os = "linux")]
    name.into()
}

fn check_runtime() -> Result<(), String> {
    #[cfg(windows)]
    if !system_folder().join("vcruntime140.dll").is_file() {
        return Err(message(config::OcrProblem::PaddleRuntime));
    }
    Ok(())
}

fn message(problem: config::OcrProblem) -> String {
    config::ocr_message(problem).unwrap_or_else(|trap| trap.to_string())
}

fn told(error: io::Error) -> String {
    error.to_string()
}

/// Downloads and verifies the engine and its models, unless they are there.
pub fn install(package: &Paddle) -> Result<(), String> {
    check_runtime()?;
    install_in(package, &store::folder(), &fetch)
}

fn install_in(package: &Paddle, parent: &Path, fetch: &dyn Fn(&Download, &Path) -> Result<(), String>) -> Result<(), String> {
    let folder = parent.join(&package.folder);
    if folder.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(parent).map_err(told)?;
    let stage = tempfile::tempdir_in(parent).map_err(told)?;
    let get = |file: &Download| -> Result<PathBuf, String> {
        let path = stage.path().join(&file.file);
        fs::create_dir_all(path.parent().unwrap_or(stage.path())).map_err(told)?;
        fetch(file, &path)?;
        let (bytes, sha256) = digest(&path).map_err(told)?;
        if file.verifies(bytes, &sha256).map_err(|trap| trap.to_string())? { Ok(path) } else { Err(message(config::OcrProblem::Verification)) }
    };
    let archive = get(&package.archive)?;
    let unpacked = command(tool("tar")).arg("-xf").arg(&archive).arg("-C").arg(stage.path()).status().map_err(told)?;
    if !unpacked.success() || !stage.path().join(&package.executable).is_file() {
        return Err(message(config::OcrProblem::PaddleUnpack));
    }
    fs::remove_file(archive).map_err(told)?;
    for model in &package.models {
        get(model)?;
    }
    // Another window may have been faster.
    fs::rename(stage.path(), &folder).or_else(|error| if folder.is_dir() { Ok(()) } else { Err(told(error)) })
}

fn fetch(file: &Download, path: &Path) -> Result<(), String> {
    let args = file.curl_args().map_err(|trap| trap.to_string())?;
    let status = command(tool("curl")).args(args).arg(path).arg(&file.url).status().map_err(told)?;
    if status.success() { Ok(()) } else { Err(message(config::OcrProblem::Download)) }
}

fn digest(path: &Path) -> io::Result<(u64, String)> {
    use io::Read;
    let (mut file, mut sha256) = (fs::File::open(path)?, Sha256::new().map_err(io::Error::other)?);
    let (mut size, mut chunk) = (0, vec![0; 1 << 16]);
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            return Ok((size, sha256.finish().map_err(io::Error::other)?));
        }
        sha256.push(&chunk[..read]).map_err(io::Error::other)?;
        size += read as u64;
    }
}

/// Reads the text in `image`, line by line. Downloads the engine first only if `allow_download`.
pub fn recognize(package: &Paddle, image: &Image, allow_download: bool) -> Result<String, String> {
    let span = log::span("ocr.paddle");
    let result = (|| {
        check_runtime()?;
        if allow_download {
            install(package)?;
        } else if !is_installed(package) {
            return Err(message(config::OcrProblem::PaddleMissing));
        }
        let folder = store::file(&package.folder);
        let png = render::encode(image.width, image.height, &image.pixels, Format::Png, 100).map_err(|trap| trap.to_string())?;
        let capture = tempfile::Builder::new().suffix(".png").tempfile().map_err(told)?.into_temp_path();
        fs::write(&capture, png.unwrap_or_default()).map_err(told)?;
        let out = command(folder.join(&package.executable)).arg(&capture).arg("--models").arg(&folder).arg("--json").output().map_err(told)?;
        if !out.status.success() {
            return Err(message(config::OcrProblem::PaddleUnreadable));
        }
        config::paddle_text(&String::from_utf8_lossy(&out.stdout)).map_err(|trap| trap.to_string())?
    })();
    span.finish_with(|| format!("{}x{} download={allow_download} ok={}", image.width, image.height, result.is_ok()));
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn file(name: &str, content: &[u8]) -> Download {
        let mut sha256 = Sha256::new().unwrap();
        sha256.push(content).unwrap();
        Download { url: format!("test:{name}"), file: name.into(), bytes: content.len() as u64, sha256: sha256.finish().unwrap() }
    }

    #[test]
    fn the_engine_appears_whole_or_not_at_all() {
        let folder = tempfile::tempdir().unwrap();
        let (source, parent) = (folder.path().join("source"), folder.path().join("app"));
        fs::create_dir_all(source.join("qppocr-1")).unwrap();
        fs::write(source.join("qppocr-1/qppocr"), "engine").unwrap();
        let packed = Command::new("tar").arg("-czf").arg(source.join("engine.tar.gz")).arg("-C").arg(&source).arg("qppocr-1").status();
        assert!(packed.unwrap().success());
        let archive = fs::read(source.join("engine.tar.gz")).unwrap();
        let package = Paddle {
            folder: "qppocr-1".into(),
            executable: "qppocr-1/qppocr".into(),
            archive: file("engine.tar.gz", &archive),
            models: vec![file("small/det.onnx", b"det"), file("dict.txt", b"dict")],
            tenths_of_mb: 1,
        };
        let names = || fs::read_dir(&parent).unwrap().map(|entry| entry.unwrap().file_name()).collect::<Vec<_>>();
        let serve = |dict: &'static [u8]| {
            let archive = archive.clone();
            move |file: &Download, path: &Path| {
                let content = match &*file.url {
                    "test:engine.tar.gz" => &archive[..],
                    "test:small/det.onnx" => b"det",
                    _ => dict,
                };
                fs::write(path, content).map_err(told)
            }
        };
        let wrong = install_in(&package, &parent, &serve(b"evil")).unwrap_err();
        assert_eq!(wrong, "Downloaded file failed verification. Retry the download.");
        assert!(names().is_empty(), "{:?}", names());

        install_in(&package, &parent, &serve(b"dict")).unwrap();
        assert_eq!(names(), ["qppocr-1"]);
        let installed = parent.join("qppocr-1");
        assert_eq!(fs::read(installed.join(&package.executable)).unwrap(), b"engine");
        assert_eq!(fs::read(installed.join("small/det.onnx")).unwrap(), b"det");
        assert!(!installed.join("engine.tar.gz").exists());
        // Nothing is fetched twice.
        install_in(&package, &parent, &|_, _| panic!("already installed")).unwrap();
    }
}
