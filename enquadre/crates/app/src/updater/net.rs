//! Requests to the release server.

#[cfg(windows)]
pub use winhttp::{download, manifest};

/// Whether requests can be made: always on Windows; the others need `curl`. Quick.
pub fn has_transport() -> bool {
    #[cfg(windows)]
    return true;
    #[cfg(target_os = "macos")]
    return std::path::Path::new("/usr/bin/curl").is_file();
    #[cfg(target_os = "linux")]
    std::env::var_os("PATH").is_some_and(|path| is_in_path("curl", &path))
}

#[cfg(target_os = "linux")]
fn is_in_path(name: &str, path: &std::ffi::OsStr) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path)
        .any(|folder| folder.join(name).metadata().is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0))
}

#[cfg(unix)]
pub use curl::{download, manifest};

#[cfg(unix)]
mod curl {
    use enquadre_core::update::{self, Action, MAX_RESPONSE_BYTES, ManifestRequest, Reply, Sha256};
    use std::{
        fs::File,
        io::Read,
        process::{Command, Stdio},
    };

    /// The release manifest's text.
    pub fn manifest(request: &ManifestRequest) -> Result<String, String> {
        let mut curl = Command::new(&request.program)
            .args(&request.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "Install curl to check for updates.")?;
        // The status line comes after the most the core reads.
        let limit = MAX_RESPONSE_BYTES + 16;
        // Read at the same time, or a tool that complains at length waits for ever.
        let mut errors = curl.stderr.take().expect("piped");
        let errors = std::thread::spawn(move || {
            let mut said = Vec::new();
            let _ = errors.read_to_end(&mut said);
            said
        });
        let mut out = Vec::new();
        let read = curl.stdout.take().expect("piped").take(limit as u64 + 1).read_to_end(&mut out);
        if read.is_err() || out.len() > limit {
            let _ = curl.kill();
        }
        let status = curl.wait().map_err(|error| format!("curl failed: {error}"))?;
        read.map_err(|error| format!("Could not read curl output: {error}"))?;
        if out.len() <= limit && !status.success() {
            return Err(update::first_line(&errors.join().unwrap_or_default(), "Could not reach the update server.").map_err(|trap| trap.to_string())?);
        }
        update::manifest_output(&out).map_err(|error| error.to_string())
    }

    /// Does an `Action::Download`.
    pub fn download(action: &Action) -> Reply {
        let Action::Download { dest, program, args, .. } = action else { return Reply::Failed { error: "not a download".into() } };
        match fetch(program, args, dest) {
            Ok((bytes, sha256)) => Reply::Downloaded { bytes, sha256 },
            Err(error) => {
                let _ = std::fs::remove_file(dest);
                Reply::Failed { error }
            }
        }
    }

    fn fetch(program: &str, args: &[String], dest: &str) -> Result<(u64, String), String> {
        let out = Command::new(program).args(args).stdin(Stdio::null()).output().map_err(|_| "Install curl to download updates.")?;
        if !out.status.success() {
            return Err(update::first_line(&out.stderr, "Could not download the update.").map_err(|trap| trap.to_string())?);
        }
        digest(dest)
    }

    /// The size and digest of a file.
    pub fn digest(path: impl AsRef<std::path::Path>) -> Result<(u64, String), String> {
        let mut file = File::open(path).map_err(|error| format!("Could not open downloaded update: {error}"))?;
        let mut sha256 = Sha256::new().map_err(|trap| trap.to_string())?;
        let (mut size, mut chunk) = (0, vec![0; 1 << 16]);
        loop {
            let read = file.read(&mut chunk).map_err(|error| format!("Could not verify downloaded update: {error}"))?;
            if read == 0 {
                return Ok((size, sha256.finish().map_err(|trap| trap.to_string())?));
            }
            sha256.push(&chunk[..read]).map_err(|trap| trap.to_string())?;
            size += read as u64;
        }
    }
}

#[cfg(windows)]
mod winhttp {
    use enquadre_core::update::{self, Action, MAX_RESPONSE_BYTES, ManifestRequest, Reply, Sha256};
    use std::{
        ffi::c_void,
        fs::File,
        io::Write,
        ptr::{null, null_mut},
    };
    use windows_sys::{Win32::Networking::WinHttp::*, w};

    struct Handle(*mut c_void);

    impl Handle {
        fn new(handle: *mut c_void, problem: &str) -> Result<Handle, String> {
            if handle.is_null() { Err(problem.to_owned()) } else { Ok(Handle(handle)) }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: a handle WinHTTP gave, closed once.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }

    /// What to say when a step fails.
    struct Words {
        connect: &'static str,
        open: &'static str,
        send: &'static str,
        read: &'static str,
    }

    /// A response being read. Fields drop in order: the request before its connection and session.
    struct Response {
        request: Handle,
        _connection: Handle,
        _session: Handle,
        status: u32,
        words: Words,
    }

    impl Response {
        fn get(agent: &str, host: &str, path: &str, timeouts: [i32; 4], words: Words) -> Result<Response, String> {
            let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
            let (agent, host, path) = (wide(agent), wide(host), wide(path));
            // SAFETY: every pointer is null where WinHTTP allows it, or a string or variable of this function
            // that outlives the call. The handles close in `Handle::drop`.
            unsafe {
                let session = WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0);
                let session = Handle::new(session, "Could not initialize WinHTTP.")?;
                let [resolve, connect, send, receive] = timeouts;
                WinHttpSetTimeouts(session.0, resolve, connect, send, receive);
                let connection = Handle::new(WinHttpConnect(session.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0), words.connect)?;
                let request = WinHttpOpenRequest(connection.0, w!("GET"), path.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE);
                let request = Handle::new(request, words.open)?;
                // Follow redirects between HTTPS servers, never to plain HTTP.
                let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
                if WinHttpSetOption(request.0, WINHTTP_OPTION_REDIRECT_POLICY, (&raw const policy).cast(), size_of::<u32>() as u32) == 0 {
                    return Err("Could not configure HTTPS redirect policy.".to_owned());
                }
                if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(request.0, null_mut()) == 0 {
                    return Err(words.send.to_owned());
                }
                let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
                let query = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
                if WinHttpQueryHeaders(request.0, query, null(), (&raw mut status).cast(), &mut size, null_mut()) == 0 {
                    return Err("Could not read HTTP status.".to_owned());
                }
                Ok(Response { request, _connection: connection, _session: session, status, words })
            }
        }

        /// The next bytes, as many as fit. 0 at the end.
        fn read(&self, into: &mut [u8]) -> Result<usize, String> {
            let mut read = 0;
            // SAFETY: WinHTTP writes at most the given length into `into`.
            if unsafe { WinHttpReadData(self.request.0, into.as_mut_ptr().cast(), into.len() as u32, &mut read) } == 0 {
                return Err(self.words.read.to_owned());
            }
            Ok(read as usize)
        }
    }

    /// The release manifest's text.
    pub fn manifest(request: &ManifestRequest) -> Result<String, String> {
        let words = Words {
            connect: "Could not connect to the update server.",
            open: "Could not open release check request.",
            send: "Could not reach the update server.",
            read: "Could not read response from the update server.",
        };
        let response = Response::get(&super::super::agent(), &request.host, &request.path, [10_000, 10_000, 10_000, 15_000], words)?;
        let (mut body, mut chunk) = (Vec::new(), [0; 8192]);
        // One chunk too much is enough for the core to refuse it.
        while response.status == 200 && body.len() <= MAX_RESPONSE_BYTES {
            match response.read(&mut chunk)? {
                0 => break,
                read => body.extend_from_slice(&chunk[..read]),
            }
        }
        update::manifest_response(response.status, &body).map_err(|error| error.to_string())
    }

    /// Does an `Action::Download`.
    pub fn download(action: &Action) -> Reply {
        let Action::Download { host, path, dest, size, .. } = action else { return Reply::Failed { error: "not a download".into() } };
        match fetch(host, path, dest, *size) {
            Ok(sha256) => Reply::Downloaded { bytes: *size, sha256 },
            Err(error) => {
                let _ = std::fs::remove_file(dest);
                Reply::Failed { error }
            }
        }
    }

    fn fetch(host: &str, path: &str, dest: &str, size: u64) -> Result<String, String> {
        let words = Words {
            connect: "Could not connect to the update server.",
            open: "Could not open download request.",
            send: "Could not download the update.",
            read: "Download interrupted while reading the update.",
        };
        let response = Response::get(&super::super::agent(), host, path, [15_000, 15_000, 30_000, 120_000], words)?;
        if response.status != 200 {
            return Err(update::manifest_response(response.status, &[]).map_or_else(|error| error.to_string(), |_| "Could not download the update.".into()));
        }
        let mut file = File::create(dest).map_err(|error| format!("Could not write temporary update file: {error}"))?;
        let mut sha256 = Sha256::new().map_err(|trap| trap.to_string())?;
        let (mut written, mut chunk) = (0, vec![0; 1 << 16]);
        loop {
            let read = response.read(&mut chunk)?;
            if read == 0 {
                break;
            }
            written += read as u64;
            if written > size {
                return Err("Downloaded update exceeded expected size.".to_owned());
            }
            file.write_all(&chunk[..read]).map_err(|error| format!("Could not write update file: {error}"))?;
            sha256.push(&chunk[..read]).map_err(|trap| trap.to_string())?;
        }
        if written != size {
            return Err("Downloaded update failed checksum verification.".to_owned());
        }
        sha256.finish().map_err(|trap| trap.to_string())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use enquadre_core::update::{Action, ManifestRequest, Reply};
    use tear_pbt::prelude::*;

    fn sh(script: &str) -> ManifestRequest {
        ManifestRequest { host: String::new(), path: String::new(), program: "/bin/sh".into(), args: vec!["-c".into(), script.into()] }
    }

    #[test]
    fn manifests_are_read_with_their_status() {
        assert_eq!(manifest(&sh("printf '{}\\n200'")).unwrap(), "{}");
        assert_eq!(manifest(&sh("printf 'no\\n404'")).unwrap_err(), "Update server returned HTTP 404.");
        assert_eq!(manifest(&sh("echo 'curl: (6) no host' >&2; exit 6")).unwrap_err(), "curl: (6) no host");
        assert_eq!(manifest(&sh("exit 6")).unwrap_err(), "Could not reach the update server.");
        // Endless output is cut off.
        assert_eq!(manifest(&sh("exec yes")).unwrap_err(), "Release response exceeded size limit.");
        let missing = ManifestRequest { program: "/no/curl".into(), ..sh("") };
        assert_eq!(manifest(&missing).unwrap_err(), "Install curl to check for updates.");
    }

    #[test]
    fn downloads_are_measured_and_failed_ones_removed() {
        let folder = tempfile::tempdir().unwrap();
        let dest = folder.path().join("file");
        let run = |script: &str| {
            let args = vec!["-c".into(), script.into(), "sh".into(), dest.to_string_lossy().into_owned()];
            download(&Action::Download {
                url: String::new(),
                host: String::new(),
                path: String::new(),
                dest: dest.to_string_lossy().into_owned(),
                size: 3,
                program: "/bin/sh".into(),
                args,
            })
        };
        let sha256 = "a665a45920422f9d417e4867efdc4fb8a04a1f3fff1fa07e998e86f7f7a27ae3".into();
        assert_eq!(run("printf 123 > \"$1\""), Reply::Downloaded { bytes: 3, sha256 });
        assert_eq!(run("printf 1 > \"$1\"; echo slow >&2; exit 28"), Reply::Failed { error: "slow".into() });
        assert!(!dest.exists());
    }

    /// The words of a tool that failed.
    fn first_words(output: &[u8], or: &str) -> String {
        String::from_utf8_lossy(output).lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or(or).to_owned()
    }

    /// Whatever `curl` prints and however it ends, a manifest comes whole or not at all, and an error
    /// has words.
    #[tear_pbt::test]
    fn a_manifest_comes_whole_or_not_at_all() {
        const MOST: usize = enquadre_core::update::MAX_RESPONSE_BYTES;
        let body = gens::one_of(vec![
            gens::string().map(String::into_bytes),
            gens::bytes(),
            gens::constant_from([1 << 16, MOST - 1, MOST, MOST + 1, MOST + 200, 4 * MOST]).map(|len| vec![b'x'; len]),
        ]);
        let end = gens::constant_from(["\n200", "\n200", "\n200", "\n404", "\n000", "200", "\n", ""]);
        let code = gens::constant_from([0, 0, 0, 6, 28]);
        let folder = tempfile::tempdir().unwrap();
        let (out, err) = (folder.path().join("out"), folder.path().join("err"));
        let error = gens::frequency([(4, gens::string()), (1, gens::constant("slow\n".repeat(20_000)))]);
        property(gens::tuple((body, end, error, code)), |cx, (body, end, error, code)| {
            std::fs::write(&out, [&body[..], end.as_bytes()].concat()).unwrap();
            std::fs::write(&err, &error).unwrap();
            let request = ManifestRequest {
                args: ["-c", "cat \"$1\"; cat \"$2\" >&2; exit $3", "sh", out.to_str().unwrap(), err.to_str().unwrap(), &code.to_string()].map(String::from).into(),
                ..sh("")
            };
            let (tell, told) = std::sync::mpsc::channel();
            std::thread::spawn(move || tell.send(manifest(&request)));
            let got = told.recv_timeout(std::time::Duration::from_secs(10)).expect("the check never ends");
            cx.collect(if got.is_ok() { "whole" } else { "refused" });
            let fits = body.len() <= MOST;
            match got {
                Ok(text) => {
                    prop_assert_eq!(code, 0);
                    // Without a line of its own the status is the last line of the body.
                    let is_body = text.as_bytes() == body || !end.starts_with("\n200") && body.starts_with(text.as_bytes());
                    prop_assert!(is_body, "{} of {} bytes", text.len(), body.len());
                }
                Err(problem) => {
                    prop_assert!(!problem.is_empty());
                    prop_assert!(!(fits && code == 0 && end == "\n200" && String::from_utf8(body.clone()).is_ok()), "{problem}");
                    if fits && code != 0 {
                        prop_assert_eq!(problem, first_words(error.as_bytes(), "Could not reach the update server."));
                    }
                }
            }
        })
        .cover("whole", 5.)
        .cover("refused", 10.)
        .runs(60)
        .check();
    }

    /// What `curl` saved is measured and hashed in full; after a failure nothing stays.
    #[tear_pbt::test]
    fn a_download_is_measured_in_full() {
        let sizes = gens::constant_from([0, 1, (1 << 16) - 1, 1 << 16, (1 << 16) + 1, 3 << 16]);
        let body = gens::one_of(vec![gens::bytes(), gens::tuple((sizes, u8::arbitrary())).map(|(len, byte)| vec![byte; len])]);
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("source");
        property(gens::tuple((gens::option(body), gens::constant_from([0, 0, 22]), gens::constant_from(["it's a file", "a\nb", "-o", "漢"]))), |cx, (body, code, name)| {
            let dest = folder.path().join(name);
            let _ = std::fs::remove_file(&source);
            if let Some(body) = &body {
                std::fs::write(&source, body).unwrap();
            }
            let script = "if [ -f \"$1\" ]; then cat \"$1\" > \"$2\"; fi; exit $3";
            let reply = download(&Action::Download {
                url: String::new(),
                host: String::new(),
                path: String::new(),
                dest: dest.to_str().unwrap().into(),
                size: 1,
                program: "/bin/sh".into(),
                args: ["-c", script, "sh", source.to_str().unwrap(), dest.to_str().unwrap(), &code.to_string()].map(String::from).into(),
            });
            match (body, reply) {
                (Some(body), Reply::Downloaded { bytes, sha256 }) => {
                    cx.collect("saved");
                    let mut hash = enquadre_core::update::Sha256::new().unwrap();
                    hash.push(&body).unwrap();
                    prop_assert_eq!((code, bytes, sha256), (0, body.len() as u64, hash.finish().unwrap()));
                    std::fs::remove_file(&dest).unwrap();
                }
                (body, Reply::Failed { error }) => {
                    cx.collect("failed");
                    prop_assert!(!error.is_empty() && (body.is_none() || code != 0), "{error}");
                    prop_assert!(!dest.exists());
                }
                odd => panic!("{odd:?}"),
            }
        })
        .cover("saved", 20.)
        .cover("failed", 20.)
        .runs(60)
        .check();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn curl_counts_only_if_it_can_run() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let curl = folder.path().join("curl");
        assert!(!is_in_path("curl", folder.path().as_os_str()));
        std::fs::write(&curl, "#!/bin/sh\n").unwrap();
        for (mode, found) in [(0o644, false), (0o755, true)] {
            std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(is_in_path("curl", folder.path().as_os_str()), found);
        }
    }

    /// Nobody read the errors before the answer was over, and a full pipe stops the tool.
    #[cfg(unix)]
    #[test]
    fn a_tool_may_complain_at_length() {
        let (tell, told) = std::sync::mpsc::channel();
        let request = ManifestRequest { program: "/bin/sh".into(), ..sh("head -c 200000 /dev/zero >&2; exit 6") };
        std::thread::spawn(move || tell.send(manifest(&request)));
        assert!(told.recv_timeout(std::time::Duration::from_secs(10)).expect("the check never ends").is_err());
    }
}
