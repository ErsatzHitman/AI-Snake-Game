//! Image files, and the after-capture command that is run on them. Everything here blocks: call it
//! on a worker thread.

use crate::log;
use enquadre_core::{
    capture,
    config::{self, Platform},
    render::{self, Format, Image},
};
use std::{
    fs::{self, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

/// Reads a PNG, JPEG, WebP, BMP or GIF file.
pub fn open(path: &Path) -> io::Result<Image> {
    let _span = log::span("file.open");
    let image = render::decode(&fs::read(path)?).map_err(io::Error::other)?;
    image.ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "not a PNG, JPEG, WebP, BMP or GIF image"))
}

pub fn encode(image: &Image, format: Format, quality: u8) -> io::Result<Vec<u8>> {
    let span = log::span("file.encode");
    let file = render::encode(image.width, image.height, &image.pixels, format, quality).map_err(io::Error::other)?;
    span.finish_with(|| format!("{}x{} {}", image.width, image.height, format.label()));
    file.ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, format!("the image can't be a {} file", format.label())))
}

/// Saves under the first free name of `stem`, "`stem` (2)", ... in `folder`, never over another
/// file. Makes the folder.
pub fn save_new(image: &Image, folder: &Path, stem: &str, format: Format, quality: u8) -> io::Result<PathBuf> {
    let bytes = encode(image, format, quality)?;
    fs::create_dir_all(folder)?;
    loop {
        let path = capture::free_path(folder, stem, format.extension()).map_err(io::Error::other)?;
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                return file.write_all(&bytes).map(|()| path.clone()).inspect_err(|_| {
                    // Half a file is worse than none.
                    let _ = fs::remove_file(&path);
                });
            }
            // Another save took the name meanwhile.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// Saves at `path`, over what is there.
pub fn save(image: &Image, path: &Path, format: Format, quality: u8) -> io::Result<()> {
    fs::write(path, encode(image, format, quality)?)
}

/// Runs the after-capture command on `file` and waits for it: the link it printed, or what it said
/// was wrong.
pub fn run(command: &str, file: &Path) -> Result<Option<String>, String> {
    let span = log::span("after.run");
    let line = config::shell_line(Platform::HOST, command, file).map_err(|trap| trap.to_string())?;
    let mut shell = Command::new(&line.program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // `cmd` reads the line as it is, without the quoting Rust would add.
        shell.arg(&line.flag).raw_arg(&line.line).creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    shell.arg(&line.flag).arg(&line.line);
    let out = shell.output().map_err(|error| error.to_string())?;
    span.finish_with(|| format!("ok={}", out.status.success()));
    config::command_outcome(out.status.success(), &out.stdout, &out.stderr).map_err(|trap| trap.to_string())?
}

/// Runs the after-capture command on a copied image, as a file that is gone afterwards.
pub fn run_on_image(command: &str, image: &Image) -> Result<Option<String>, String> {
    let folder = Scratch::new().map_err(|error| error.to_string())?;
    let path = folder.0.join(config::SCRATCH_FILE);
    save(image, &path, Format::Png, 100).map_err(|error| error.to_string())?;
    run(command, &path)
}

/// A folder only this user can read, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Scratch> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        loop {
            let name = config::scratch_folder(std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let path = std::env::temp_dir().join(name.map_err(io::Error::other)?);
            match builder.create(&path) {
                Ok(()) => return Ok(Scratch(path)),
                // Left by an earlier process with this id.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(seed: u8) -> Image {
        Image { width: 2, height: 1, pixels: vec![seed, 2, 3, 255, 4, 5, 6, 255] }
    }

    #[test]
    fn saves_never_replace_each_other() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("new/shots");
        let paths: Vec<_> = std::thread::scope(|scope| {
            let save = |seed| save_new(&image(seed), &folder, "shot", Format::Png, 92).unwrap();
            let threads: Vec<_> = (0..6).map(|seed| scope.spawn(move || save(seed))).collect();
            threads.into_iter().map(|thread| thread.join().unwrap()).collect()
        });
        for (seed, path) in paths.iter().enumerate() {
            assert_eq!(open(path).unwrap(), image(seed as u8));
        }
        assert!(folder.join("shot.png").exists() && folder.join("shot (6).png").exists());
        assert!(save_new(&image(0), &folder.join("shot.png"), "x", Format::Png, 92).is_err());
    }

    #[test]
    fn every_format_opens_again() {
        let folder = tempfile::tempdir().unwrap();
        for format in Format::ALL {
            let path = folder.path().join(format.extension());
            save(&image(9), &path, format, 100).unwrap();
            let again = open(&path).unwrap();
            assert_eq!((again.width, again.height), (2, 1));
        }
        fs::write(folder.path().join("x"), "no").unwrap();
        assert_eq!(open(&folder.path().join("x")).unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    #[test]
    fn a_command_gets_a_private_file_that_is_gone_afterwards() {
        let command = r#"f={file}; stat -c %a "$(dirname "$f")"; head -c4 "$f" | tail -c3 >&2; echo "https://a.b/$f""#;
        let link = run_on_image(command, &image(1)).unwrap().unwrap();
        assert!(link.ends_with("/Enquadre") || link.contains("Enquadre-"), "{link}");
        let file = link.strip_prefix("https://a.b/").unwrap();
        assert!(!Path::new(file).exists());
        assert!(run_on_image("test $(stat -c %a \"$(dirname {file})\") = 700 && true", &image(1)).unwrap().is_none());
        assert_eq!(run("echo no >&2; false;", Path::new("/x")).unwrap_err(), "no");
        assert_eq!(run("true", Path::new("/x")).unwrap(), None);
    }
}
