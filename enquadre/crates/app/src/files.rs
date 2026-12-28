//! Image files, and the after-capture command that is run on them. Everything here blocks: call it
//! on a worker thread.

use crate::{log, store};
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

/// Saves at `path`, over what is there. That stays as it is until the new file is complete.
pub fn save(image: &Image, path: &Path, format: Format, quality: u8) -> io::Result<()> {
    let bytes = encode(image, format, quality)?;
    let path = &store::through_links(path);
    let old = fs::metadata(path).ok();
    if old.as_ref().is_some_and(|old| !old.is_file()) {
        // A device or a pipe has nothing to keep.
        return fs::write(path, bytes);
    }
    if old.is_some() {
        // One that may not be written is not replaced either.
        fs::OpenOptions::new().write(true).open(path)?;
    }
    #[cfg_attr(windows, expect(unused_mut))]
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(match &old {
        Some(old) => old.permissions(),
        None => std::os::unix::fs::PermissionsExt::from_mode(0o666),
    });
    let mut file = match builder.tempfile_in(path.parent().unwrap_or(Path::new(""))) {
        Ok(file) => file,
        // The file may be the user's even where the folder isn't.
        Err(error) if error.kind() == ErrorKind::PermissionDenied && old.is_some() => return fs::write(path, bytes),
        Err(error) => return Err(error),
    };
    file.write_all(&bytes)?;
    #[cfg(unix)]
    if let Some(old) = old {
        // Whatever the user's mask took away.
        file.as_file().set_permissions(old.permissions())?;
    }
    store::replace(file, path)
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
    match file.to_str() {
        Some(_) => shell.arg(&line.flag).arg(&line.line),
        None => shell.arg(&line.flag).arg(raw_line(command, file)?),
    };
    let out = shell.output().map_err(|error| error.to_string())?;
    span.finish_with(|| format!("ok={}", out.status.success()));
    config::command_outcome(out.status.success(), &out.stdout, &out.stderr).map_err(|trap| trap.to_string())?
}

/// The shell line for a path that isn't text, which the core can't hold. Characters that the command has
/// none of stand in for its bytes that aren't ASCII: all that means something to a shell is.
#[cfg(not(windows))]
fn raw_line(command: &str, file: &Path) -> Result<std::ffi::OsString, String> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let page = |c: char| c as u32 >> 8;
    let private = (0xe0..0xf8).find(|&free| !command.chars().any(|c| page(c) == free)).ok_or("The command can't be read.")?;
    let stand_in = |&byte: &u8| if byte.is_ascii() { Some(byte.into()) } else { char::from_u32(private << 8 | u32::from(byte)) };
    let path: String = file.as_os_str().as_bytes().iter().filter_map(stand_in).collect();
    let line = config::shell_line(Platform::HOST, command, Path::new(&path)).map_err(|trap| trap.to_string())?.line;
    let mut out = Vec::new();
    for c in line.chars() {
        if page(c) == private { out.push(c as u32 as u8) } else { out.extend(c.encode_utf8(&mut [0; 4]).bytes()) }
    }
    Ok(std::ffi::OsString::from_vec(out))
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
    use tear_pbt::prelude::*;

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
        let command = r#"f={file}; head -c4 "$f" | tail -c3 >&2; echo "https://a.b/$f""#;
        let link = run_on_image(command, &image(1)).unwrap().unwrap();
        assert!(link.ends_with("/Enquadre") || link.contains("Enquadre-"), "{link}");
        let file = link.strip_prefix("https://a.b/").unwrap();
        assert!(!Path::new(file).exists());
        assert!(run_on_image("ls -ld \"$(dirname {file})\" | grep -q '^drwx------'", &image(1)).unwrap().is_none());
        assert_eq!(run("echo no >&2; false;", Path::new("/x")).unwrap_err(), "no");
        assert_eq!(run("true", Path::new("/x")).unwrap(), None);
    }

    /// A path that is hard on a shell.
    #[cfg(unix)]
    fn odd_path() -> Gen<PathBuf> {
        let odd = [&b"a"[..], b" ", b"'", b"\"", b"$HOME", b"`id`", b"$(id)", b"\\", b"\n", b"\r", b";", b"&", b"|", b"*", b"{file}", b"%", b"-", b"#", b"~", b"!", "é漢👩‍👩‍👧e\u{301}".as_bytes(), b"\xff", b"\xc3"];
        gens::vec(gens::constant_from(odd), 1..=6).map(|bits| {
            use std::os::unix::ffi::OsStringExt;
            Path::new("/tmp").join(std::ffi::OsString::from_vec(bits.concat()))
        })
    }

    /// The after-capture command gets the path as one word, whatever is in it.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn the_command_gets_the_very_path() {
        use std::os::unix::ffi::OsStrExt;
        let folder = tempfile::tempdir().unwrap();
        let out = folder.path().join("out");
        // Also where another shell reads the path a second and a third time.
        let commands = gens::constant_from([
            "printf %s {file} > OUT; echo", "exec > OUT; printf %s", "sh -c 'printf %s \"{file}\" > OUT'", "eval \"printf %s {file}\" > OUT",
            "env -i sh -c \"sh -c 'printf %s {file} > OUT'\"",
        ]);
        property(gens::tuple((odd_path(), commands)), |cx, (path, command)| {
            cx.collect(if path.to_str().is_some() { "text" } else { "not text" });
            let command = command.replace("OUT", &out.display().to_string());
            prop_assert_eq!(run(&command, &path), Ok(None));
            prop_assert_eq!(fs::read(folder.path().join("out")).unwrap(), path.as_os_str().as_bytes().to_vec());
        })
        .cover("not text", 5.)
        .runs(100)
        .check();
    }

    /// Whatever has the names already, and with several saves at once, each gets a file of its own.
    #[tear_pbt::test]
    fn saves_keep_out_of_the_way() {
        let taken = gens::vec(gens::tuple((gens::u8_range(1..=6), gens::u8_range(0..=2))), 0..=5);
        property(gens::tuple((taken, gens::usize_range(1..=4))), |_cx, (taken, count)| {
            let folder = tempfile::tempdir().unwrap();
            let folder = folder.path();
            for (n, kind) in taken {
                let path = folder.join(if n == 1 { "shot.png".to_owned() } else { format!("shot ({n}).png") });
                if fs::symlink_metadata(&path).is_ok() {
                    continue;
                }
                match kind {
                    0 => fs::write(path, "mine").unwrap(),
                    1 => fs::create_dir(path).unwrap(),
                    // A link to nothing.
                    #[cfg(unix)]
                    _ => std::os::unix::fs::symlink("nowhere", path).unwrap(),
                    #[cfg(windows)]
                    _ => fs::write(path, "mine").unwrap(),
                }
            }
            let list = || fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name()).collect::<std::collections::BTreeSet<_>>();
            let before = list();
            let save = |seed| save_new(&image(seed), folder, "shot", Format::Png, 92).unwrap();
            let paths: Vec<_> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..count as u8).map(|seed| scope.spawn(move || save(seed))).collect();
                threads.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            for (seed, path) in paths.iter().enumerate() {
                prop_assert_eq!(open(path).unwrap(), image(seed as u8));
                prop_assert!(!before.contains(path.file_name().unwrap()));
            }
            prop_assert_eq!(list().len(), before.len() + count);
        })
        .runs(60)
        .check();
    }

    /// macOS has no such files.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_that_is_not_text_reaches_the_command() {
        use std::os::unix::ffi::OsStrExt;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(std::ffi::OsStr::from_bytes(b"it's \xff.png"));
        fs::write(&file, "https://example.com/a").unwrap();
        assert_eq!(run("cat", &file), Ok(Some("https://example.com/a".into())));
        // Quoted once more for the shell inside, where the quote of the name counted twice.
        assert_eq!(run("sh -c 'cat \"{file}\"'", &file), Ok(Some("https://example.com/a".into())));
    }

    /// Not a test by itself: `a_save_that_fails_leaves_the_file_there` runs it in a process that can't
    /// write large files.
    #[cfg(unix)]
    #[test]
    fn a_saver() {
        let (Some(path), Ok(side)) = (std::env::var_os("TEST_SAVE"), std::env::var("TEST_SIDE")) else { return };
        let side: u32 = side.parse().unwrap();
        println!("\nsaved {}", save(&noise(side), Path::new(&path), Format::Png, 90).is_ok());
    }

    /// A picture that doesn't get smaller.
    #[cfg(unix)]
    fn noise(side: u32) -> Image {
        let mut x = 1u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        };
        Image { width: side, height: side, pixels: (0..side * side * 4).map(|i| if i % 4 == 3 { 255 } else { next() }).collect() }
    }

    /// A save over a file on a disk that may be full: the new picture is there or the old file, whole.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn a_save_that_fails_leaves_the_file_there() {
        use std::os::unix::fs::PermissionsExt;
        let scene = gens::tuple((gens::u32_range(1..=40), gens::u32_range(0..=9), gens::option(gens::bytes()), bool::arbitrary(), gens::constant_from([0o600, 0o644, 0o640])));
        property(scene, |cx, (side, blocks, old, is_link, mode)| {
            let folder = tempfile::tempdir().unwrap();
            let real = folder.path().join("real.png");
            if let Some(old) = &old {
                fs::write(&real, old).unwrap();
                fs::set_permissions(&real, fs::Permissions::from_mode(mode)).unwrap();
            }
            let path = if is_link { folder.path().join("link.png") } else { real.clone() };
            if is_link {
                std::os::unix::fs::symlink("real.png", &path).unwrap();
            }
            let names = || {
                let mut names: Vec<_> = fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
                names.sort();
                names
            };
            let before = names();
            let out = Command::new("sh")
                .args(["-c", "trap '' XFSZ; ulimit -f $TEST_BLOCKS; exec \"$0\" files::tests::a_saver --exact --nocapture"])
                .arg(std::env::current_exe().unwrap())
                .envs([("TEST_SAVE", path.as_os_str()), ("TEST_SIDE", side.to_string().as_ref()), ("TEST_BLOCKS", blocks.to_string().as_ref())])
                .stdout(std::process::Stdio::piped())
                .output()
                .unwrap();
            let is_saved = String::from_utf8_lossy(&out.stdout).contains("saved true");
            assert!(is_saved || String::from_utf8_lossy(&out.stdout).contains("saved false"), "{out:?}");
            cx.collect(if is_saved { "saved" } else { "failed" });
            if is_saved {
                prop_assert_eq!(open(&path).unwrap(), noise(side));
                prop_assert_eq!(names().len(), before.len().max(1 + usize::from(is_link)));
            } else {
                prop_assert_eq!(fs::read(&real).ok(), old.clone());
                prop_assert_eq!(names(), before);
            }
            if old.is_some() {
                prop_assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, mode);
            }
            prop_assert!(!is_link || fs::symlink_metadata(&path).unwrap().is_symlink());
        })
        .cover("saved", 10.)
        .cover("failed", 10.)
        .runs(60)
        .check();
    }

    /// What TEAR found: the old file was gone before the new one was whole.
    #[cfg(unix)]
    #[test]
    fn a_full_disk_leaves_the_old_picture() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.png");
        fs::write(&path, "old").unwrap();
        let out = Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 0; exec \"$0\" files::tests::a_saver --exact"])
            .arg(std::env::current_exe().unwrap())
            .env("TEST_SAVE", &path)
            .env("TEST_SIDE", "8")
            .output();
        out.unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    /// A save goes to the end of a chain of links, and every link stays.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn a_save_keeps_every_link() {
        let link = gens::constant_from(["plain", "deeper", "absolute", "around"]);
        property(gens::tuple((gens::vec(link, 1..=4), bool::arbitrary())), |cx, (links, is_there)| {
            cx.collect(if is_there { "old file" } else { "nothing yet" });
            let folder = tempfile::tempdir().unwrap();
            fs::create_dir(folder.path().join("deep")).unwrap();
            let end = folder.path().join("end.png");
            if is_there {
                fs::write(&end, "old").unwrap();
            }
            let mut last = end.clone();
            let mut made = Vec::new();
            for (n, kind) in links.iter().enumerate() {
                let name = last.file_name().unwrap().to_str().unwrap();
                let was_deep = last.parent() != Some(folder.path());
                let is_deep = *kind == "deeper";
                let link = folder.path().join(if is_deep { "deep" } else { "" }).join(format!("link{n}.png"));
                let target = match (*kind, was_deep) {
                    ("absolute", _) => last.clone(),
                    ("around", true) => format!("deep/../deep/{name}").into(),
                    ("around", false) => format!("deep/../{name}").into(),
                    (_, true) if is_deep => name.into(),
                    (_, true) => format!("deep/{name}").into(),
                    (_, false) if is_deep => format!("../{name}").into(),
                    (_, false) => PathBuf::from(name),
                };
                std::os::unix::fs::symlink(&target, &link).unwrap();
                made.push((link.clone(), target));
                last = link;
            }
            save(&image(5), &last, Format::Png, 100).unwrap();
            for (link, target) in made {
                prop_assert_eq!(fs::read_link(&link).ok(), Some(target), "{} is no link any more", link.display());
            }
            prop_assert_eq!(open(&end).unwrap(), image(5));
        })
        .cover("nothing yet", 20.)
        .check();
    }

    /// The middle link of a chain to a file that isn't there yet became the image.
    #[cfg(unix)]
    #[test]
    fn a_chain_of_links_to_nothing_stays() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name: &str| folder.path().join(name);
        std::os::unix::fs::symlink("b.png", place("a.png")).unwrap();
        std::os::unix::fs::symlink("c.png", place("b.png")).unwrap();
        save(&image(5), &place("a.png"), Format::Png, 100).unwrap();
        assert!(place("a.png").is_symlink() && place("b.png").is_symlink() && !place("c.png").is_symlink());
        assert_eq!(open(&place("c.png")).unwrap(), image(5));
    }
}
