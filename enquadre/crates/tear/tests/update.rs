//! Versions, manifests, signatures, addresses and tray messages, checked against serde_json, semver,
//! url and minisign.

#[path = "../src/update/disk.rs"]
#[allow(dead_code)]
mod disk;

use disk::*;
use enquadre_core::update::*;
use serde_json::{Map, Value, json};
use std::{cmp::Ordering, time::Duration};
use tear_pbt::prelude::*;

/// Text with a bit of everything that breaks parsers.
fn odd_text() -> Gen<String> {
    let bits = [
        "a", "0", "00", "9", "18446744073709551615", "18446744073709551616", ".", "-", "+", "v", "V", " ", "\t", "\r", "\n", "\r\n", "\u{0}", "\u{7f}", "\u{85}", "\u{a0}",
        "\u{2028}", "\u{3000}", "\u{feff}", "é", "e\u{301}", "漢", "👩‍👩‍👧", "%2e", "%2F", "%5c", "/", "//", "..", "\\", "?", "#", "@", ":", "\"", "'", "{", "}", "[", "]", ",", "*", "=",
    ];
    let piece = gens::frequency([(5, gens::constant_from(bits.map(String::from))), (1, gens::string())]);
    gens::frequency([(6, gens::vec(piece, 0..=8).map(|bits| bits.concat())), (1, gens::string()), (1, gens::constant("x".repeat(70_000)))])
}

// ---- versions -----------------------------------------------------------------------------------

fn number() -> Gen<String> {
    let odd = ["0", "00", "01", "", "18446744073709551615", "18446744073709551616", "99999999999999999999", "100000000000000000000", "-1", "+1", "1_0", "x"];
    gens::frequency([(6, gens::u32_range(0..=12).map(|n| n.to_string())), (1, gens::constant_from(odd.map(String::from)))])
}

fn tag() -> Gen<String> {
    let big = gens::constant_from(["18446744073709551615", "18446744073709551616", "99999999999999999999", "100000000000000000000"].map(String::from));
    let part = gens::frequency([(3, number()), (1, big), (3, gens::string_of(gens::constant_from(['a', 'B', '-', '0', '1', 'z']), 1..=3))]);
    let pre = gens::vec(part, 1..=4).map(|parts| format!("-{}", parts.join(".")));
    let core = gens::tuple((number(), number(), number())).map(|(a, b, c)| format!("{a}.{b}.{c}"));
    let end = gens::constant_from(["", "", "", "+b", "+0.01-x", " ", "\n", ".1", "-", "+"]);
    let whole = gens::tuple((gens::constant_from(["", "v", "V", " v", "vv"]), core, gens::option(pre), end))
        .map(|(v, core, pre, end)| format!("{v}{core}{}{end}", pre.unwrap_or_default()));
    gens::frequency([(9, whole), (1, odd_text())])
}

/// What the semver crate makes of a tag. It is strict, so the rest is cut off here.
fn model_version(tag: &str) -> Option<semver::Version> {
    let tag = tag.trim();
    let tag = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    semver::Version::parse(tag.split('+').next().unwrap()).ok()
}

#[tear_pbt::test]
fn tags_read_as_semver() {
    property(tag(), |cx, tag| {
        let version = Version::parse(&tag).unwrap();
        cx.collect(if version.is_some() { "version" } else { "not one" });
        let model = model_version(&tag);
        let Some(model) = model else {
            // The core also lets letters pass that no tag of ours has; they never make an update.
            if let Some(version) = version {
                prop_assert!(version.prerelease.is_some_and(|pre| !pre.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')), "{tag:?}");
            }
            return;
        };
        let version = version.expect("a SemVer version is one");
        prop_assert_eq!((version.major, version.minor, version.patch), (model.major, model.minor, model.patch));
        prop_assert_eq!(version.prerelease.as_deref().unwrap_or_default(), model.pre.as_str());
        prop_assert_eq!(version.to_string(), model.to_string());
        prop_assert_eq!(Version::parse(&format!("v{version}")).unwrap(), Some(version), "it survives its own text");
    })
    .cover("version", 30.)
    .cover("not one", 10.)
    .runs(500)
    .check();
}

#[tear_pbt::test]
fn versions_sort_as_semver_says() {
    let near = gens::tuple((tag(), tag(), bool::arbitrary())).map(|(a, b, same_core)| {
        // Most pairs should get past the three numbers.
        let b = if same_core { format!("1.2.3-{}", b.split_once('-').map_or("0", |(_, pre)| pre)) } else { b };
        let a = if same_core { format!("1.2.3-{}", a.split_once('-').map_or("0", |(_, pre)| pre)) } else { a };
        (a, b)
    });
    property(near, |cx, (a, b)| {
        let (Some(first), Some(second)) = (model_version(&a), model_version(&b)) else { return };
        let (a, b) = (Version::parse(&a).unwrap().unwrap(), Version::parse(&b).unwrap().unwrap());
        let order = a.order(&b).unwrap();
        cx.collect(format!("{order:?}"));
        prop_assert_eq!(order, first.cmp_precedence(&second), "{a} and {b}");
        prop_assert_eq!(b.order(&a).unwrap(), order.reverse());
    })
    .cover("Less", 10.)
    .cover("Greater", 10.)
    .runs(500)
    .check();
}

// ---- addresses ----------------------------------------------------------------------------------

fn address() -> Gen<String> {
    let start = gens::constant_from([
        PAGE, PAGE, PAGE, "https://enquadre.example/releases/", "https://enquadre.example/releases/download/", "https://enquadre.example/releases/download/",
        "https://enquadre.example/releases/tag/v1.2.3", "https://enquadre.example", "https://enquadre.example/releasesx/", "https://enquadre.example.evil.com/releases/",
        "https://enquadre.example@evil.com/releases/", "http://enquadre.example/releases/", "HTTPS://enquadre.example/releases/", "javascript:", "file:///", "//enquadre.example/releases/", "",
    ]);
    let piece = gens::constant_from([
        "v1.0/a.zip", "/", "/download/", "..", ".", "/../", "/./", "%2e%2e", "%2E", "%2f", "%5C", "\\", "\\..\\", "?", "#", "a", "é", " ", "\t", "\u{0}", "\n", "@evil.com/", ":80/", "%", "%25%32%65", "\u{3000}", ";",
    ]);
    let any = gens::tuple((start, gens::vec(piece, 0..=5))).map(|(start, pieces)| format!("{start}{}", pieces.concat()));
    let part = gens::constant_from(["v1.0", "a.zip", "é", "%41", "...", "a..b", "%2", "@x:80", ";=&"]);
    let download = gens::vec(part, 1..=3).map(|parts| format!("{PAGE}/download/{}", parts.join("/")));
    gens::frequency([(4, any), (1, download)])
}

/// Whether a browser would open `text` below the releases page.
fn stays_on_page(text: &str) -> bool {
    let (url, page) = (url::Url::parse(text).unwrap(), url::Url::parse(PAGE).unwrap());
    url.origin() == page.origin() && url.username().is_empty() && (url.path() == page.path() || url.path().starts_with(&format!("{}/", page.path())))
}

#[tear_pbt::test]
fn links_and_downloads_stay_on_the_releases_page() {
    property(address(), |cx, link| {
        let config = config();
        let safe = config.safe_release_url(&link).unwrap();
        cx.collect(if safe == link { "kept" } else { "replaced" });
        prop_assert!(safe == link || safe == PAGE, "{safe}");
        prop_assert!(stays_on_page(&safe), "{safe}");
        prop_assert_eq!(config.safe_release_url(&safe).unwrap(), safe.clone());
        // A manifest lists a package only at an address that can be downloaded.
        let manifest = json!({"tag_name": "v9.0.0", "html_url": link, "sha256sums": "s", "sha256sums_sig": "s", "assets": {"a": {"url": link, "size": 1}}});
        let release = config.evaluate(&version("0.1.0"), &manifest.to_string()).unwrap().unwrap();
        prop_assert_eq!(release.url, safe);
        if let Some(signed) = release.manifest {
            cx.collect("download");
            prop_assert_eq!(&signed.assets[0].url, &link);
            prop_assert!(link.starts_with(&format!("{PAGE}/download/")) && stays_on_page(&link), "{link}");
            prop_assert!(url::Url::parse(&link).unwrap().path().starts_with("/releases/download/"), "{link}");
        }
    })
    .cover("kept", 5.)
    .cover("replaced", 20.)
    .cover("download", 2.)
    .runs(500)
    .check();
}

#[tear_pbt::test]
fn a_server_is_only_what_a_browser_would_ask() {
    let site = gens::frequency([(2, address()), (1, gens::constant(PAGE.to_owned())), (1, odd_text())]);
    property(gens::tuple((site.clone(), site, odd_text())), |cx, (manifest_url, releases_url, agent)| {
        let config = Config { manifest_url, releases_url, ..Config::default() };
        let is_enabled = config.is_enabled().unwrap();
        cx.collect(if is_enabled { "on" } else { "off" });
        for platform in [Platform::Windows, Platform::MacOs, Platform::Linux] {
            let request = config.manifest_request(platform, &agent).unwrap();
            prop_assert_eq!(request.is_some(), is_enabled);
            let Some(request) = request else { continue };
            let url = config.manifest_url.trim();
            // No host has a name such as `a.0`, or one that Unicode's rules refuse, so asking it is a
            // plain network error.
            let parsed = match url::Url::parse(url) {
                Err(url::ParseError::InvalidIpv4Address) => continue,
                Err(url::ParseError::IdnaError) if !request.host.is_ascii() => continue,
                parsed => parsed.unwrap(),
            };
            prop_assert_eq!(parsed.scheme(), "https");
            prop_assert_eq!(parsed.host_str().unwrap(), url::Url::parse(&format!("https://{}", request.host)).unwrap().host_str().unwrap());
            prop_assert_eq!(parsed.port(), None);
            prop_assert!(url.ends_with(&request.path) || request.path == "/", "{} of {url}", request.path);
            prop_assert_eq!(request.args.first().map(String::as_str), Some("-q"));
            prop_assert_eq!(request.args.last().map(String::as_str), Some(url));
            prop_assert!(!url.starts_with('-'));
            prop_assert_eq!(&request.args[request.args.iter().position(|arg| arg == "--user-agent").unwrap() + 1], &agent);
        }
    })
    .cover("on", 3.)
    .runs(300)
    .check();
}

// ---- manifests ----------------------------------------------------------------------------------

/// The original's reader, on serde_json.
fn model_release(text: &str) -> Result<Option<Release>, ()> {
    // JSON sets no limit to numbers. The core reads one too large for a float; serde_json refuses it.
    let mut text = text.replace("1e999", "1e99");
    if text.contains(&"[".repeat(120)) {
        // The core reads 128 levels, one more than serde_json.
        text = text.replace("[]", "0");
    }
    let value: Value = serde_json::from_str(&text).map_err(drop)?;
    let object = value.as_object().ok_or(())?;
    let flag = |key: &str| object.get(key).and_then(Value::as_bool).unwrap_or_default();
    if flag("draft") || flag("prerelease") {
        return Ok(None);
    }
    let tag = object.get("tag_name").and_then(Value::as_str).ok_or(())?;
    let version = Version::parse(tag).unwrap().ok_or(())?;
    let link = object.get("html_url").and_then(Value::as_str).map_or_else(|| format!("{PAGE}/tag/{tag}"), String::from);
    let manifest = || {
        let text = |key: &str| object.get(key)?.as_str().filter(|text| !text.is_empty()).map(String::from);
        let assets: Vec<ReleaseAsset> = object.get("assets")?.as_object()?.iter().filter_map(|(name, entry)| {
            let url = entry.as_object()?.get("url")?.as_str()?;
            let size = entry.get("size")?.as_u64().filter(|size| (1..=64 << 20).contains(size))?;
            is_download(url).then(|| ReleaseAsset { name: name.clone(), url: url.into(), size })
        }).collect();
        (!assets.is_empty()).then_some(SignedManifest { sha256sums: text("sha256sums")?, sha256sums_sig: text("sha256sums_sig")?, assets })
    };
    Ok(Some(Release { version, url: config().safe_release_url(&link).unwrap(), manifest: manifest() }))
}

fn is_download(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://enquadre.example/releases/download/") else { return false };
    let lower = rest.to_ascii_lowercase();
    !url.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '?' | '#'))
        && !["%2e", "%2f", "%5c"].iter().any(|escape| lower.contains(escape))
        && !rest.split('/').any(|part| matches!(part, "" | "." | ".."))
}

fn any_json() -> Gen<Value> {
    let number = gens::constant_from([json!(0), json!(-1), json!(1), json!(67_108_864), json!(67_108_865), json!(u64::MAX), json!(1.0), json!(1.5), json!(1e300), json!(-0.0)]);
    let leaf = gens::one_of(vec![number, gens::constant_from([json!(null), json!(true), json!(false), json!([]), json!({})]), odd_text().map(Value::from)]);
    gens::frequency([(6, leaf.clone()), (1, gens::vec(leaf, 0..=3).map(Value::from))])
}

fn mostly<T: Clone + 'static>(good: Gen<T>, bad: Gen<T>) -> Gen<T> {
    gens::frequency([(9, good), (1, bad)])
}

fn asset_entry() -> Gen<Value> {
    let link = mostly(gens::constant(json!(format!("{PAGE}/download/v0.2.0/a"))), gens::one_of(vec![address().map(Value::from), any_json()]));
    let size = mostly(gens::u32_range(1..=99).map(Value::from), any_json());
    let entry = gens::tuple((mostly(link.map(Some), gens::constant(None)), mostly(size.map(Some), gens::constant(None)))).map(|(link, size)| {
        let mut entry = Map::new();
        link.map(|link| entry.insert("url".into(), link));
        size.map(|size| entry.insert("size".into(), size));
        Value::Object(entry)
    });
    mostly(entry, any_json())
}

/// The members of a manifest as text, which may repeat a name.
fn manifest_text() -> Gen<String> {
    let name = gens::one_of(vec![odd_text(), gens::constant_from(["a", "b", "enquadre-0.2.0-linux-amd64.tar.xz"].map(String::from))]);
    let assets = gens::vec(gens::tuple((name, asset_entry())), 0..=4)
        .map(|entries| format!("{{{}}}", entries.iter().map(|(name, entry)| format!("{}: {entry}", json!(name))).collect::<Vec<_>>().join(",")));
    let text = |value: Gen<Value>| value.map(|value| value.to_string());
    let member = |key: &'static str, value: Gen<String>| value.map(move |value| (key, value));
    let final_tag = gens::u32_range(0..=9).map(|n| format!("v0.{n}.0"));
    let tags = mostly(gens::frequency([(2, final_tag), (1, tag())]).map(Value::from), any_json());
    let members = gens::tuple((
        mostly(gens::constant(None), member("draft", text(any_json())).map(Some)),
        gens::option(member("prerelease", text(gens::constant_from([json!(false), json!(false), json!(true), json!("true"), json!(1)])))),
        mostly(member("tag_name", text(tags.clone())).map(Some), gens::constant(None)),
        gens::option(member("html_url", text(mostly(address().map(Value::from), any_json())))),
        mostly(member("sha256sums", text(mostly(odd_text().map(Value::from), any_json()))).map(Some), gens::constant(None)),
        mostly(member("sha256sums_sig", text(mostly(gens::constant(json!("sig")), any_json()))).map(Some), gens::constant(None)),
        mostly(member("assets", mostly(assets, text(any_json()))).map(Some), gens::constant(None)),
        mostly(gens::constant(None), member("tag_name", text(tags)).map(Some)),
    ));
    members.map(|(a, b, c, d, e, f, g, h)| {
        let members: Vec<String> = [a, b, c, d, e, f, g, h].into_iter().flatten().map(|(key, value)| format!("\"{key}\": {value}")).collect();
        format!("{{{}}}", members.join(", "))
    })
}

fn broken_text(text: Gen<String>) -> Gen<String> {
    let deep = [100usize, 127, 128, 129, 5000, 200_000].map(|depth| "[".repeat(depth) + &"]".repeat(depth));
    let rough = gens::constant_from([
        "1e999", "[1e999]", r#""\ud800""#, r#"{"tag_name":"v1.0.0\udfff"}"#, r#""\ud83d\ude00""#, "nul", "{\"a\":}", "[1,]", "\u{feff}{}", "01", "{\"a\":1 \"b\":2}", "\"\u{1}\"", "-", "0.", "1e", "\"\\x\"",
    ].map(String::from)).map(|text| if text.starts_with('{') { text } else { format!("{{\"x\": {text}, \"tag_name\": \"v0.3.0\"}}") });
    let cut = gens::tuple((text.clone(), gens::usize_range(0..=400))).map(|(text, at)| text.chars().take(at).collect());
    let deep = gens::constant_from(deep).map(|deep| format!("{{\"tag_name\": \"v0.3.0\", \"x\": {deep}}}"));
    gens::frequency([(8, text), (1, cut), (1, rough), (1, deep), (1, odd_text())])
}

#[tear_pbt::test]
fn manifests_read_as_serde_json_reads_them() {
    property(broken_text(manifest_text()), |cx, text| {
        let model = model_release(&text);
        let release = config().evaluate(&Version { major: 0, minor: 0, patch: 0, prerelease: Some("0".into()) }, &text);
        let release = match release {
            Ok(release) => Ok(release),
            Err(Error::Refused(message)) => {
                prop_assert!(!message.is_empty());
                Err(())
            }
            Err(Error::Trap(trap)) => panic!("{trap}"),
        };
        cx.collect(match &model {
            Ok(Some(Release { manifest: Some(_), .. })) => "signed",
            Ok(Some(_)) => "unsigned",
            Ok(None) => "draft",
            Err(()) => "broken",
        });
        let model = model.map(|release| release.filter(|release| release.version.prerelease.is_none()));
        prop_assert_eq!(&release, &model);
        // What Settings forwards to the tray arrives unchanged.
        if let Ok(Some(release)) = release {
            prop_assert_eq!(config().read_socket_request(&release.socket_line().unwrap()).unwrap(), Some(release.clone()));
            let request = TrayRequest { reply_id: "1-2".into(), release };
            prop_assert_eq!(config().read_tray_request(&request.encode().unwrap()).unwrap(), Some(request));
        }
    })
    .cover("signed", 5.)
    .cover("broken", 5.)
    .cover("draft", 1.)
    .runs(600)
    .check();
}

#[tear_pbt::test]
fn only_a_newer_final_release_is_offered() {
    let plain = || gens::tuple((gens::u32_range(0..=2), gens::u32_range(0..=2), gens::u32_range(0..=2), gens::option(gens::constant_from(["rc.1", "rc.2", "0"]))));
    property(gens::tuple((plain(), plain())), |cx, (current, other)| {
        let text = |(a, b, c, pre): (u32, u32, u32, Option<&str>)| format!("{a}.{b}.{c}{}", pre.map(|pre| format!("-{pre}")).unwrap_or_default());
        let (current, other) = (version(&text(current)), version(&text(other)));
        let manifest = json!({"tag_name": format!("v{other}")}).to_string();
        let offered = config().evaluate(&current, &manifest).unwrap().is_some();
        cx.collect(if offered { "offered" } else { "kept back" });
        prop_assert_eq!(offered, other.prerelease.is_none() && other.order(&current).unwrap() == Ordering::Greater);
    })
    .cover("offered", 5.)
    .cover("kept back", 10.)
    .runs(200)
    .check();
}

#[tear_pbt::test]
fn answers_of_the_server_pass_whole_or_not_at_all() {
    let status = gens::constant_from(["200", "200", "200", "404", "0", "+200", " 200 ", "", "x", "4294967295", "4294967296", "99999999999999999999", "2 00"]);
    let body = gens::one_of(vec![
        gens::bytes(),
        odd_text().map(String::into_bytes),
        gens::constant_from([MAX_RESPONSE_BYTES - 1, MAX_RESPONSE_BYTES, MAX_RESPONSE_BYTES + 1, MAX_RESPONSE_BYTES + 40]).map(|len| vec![b' '; len]),
    ]);
    property(gens::tuple((body, status, bool::arbitrary())), |cx, (body, status, has_line)| {
        let text = String::from_utf8(body.clone()).ok();
        let fits = body.len() <= MAX_RESPONSE_BYTES;
        cx.collect(if fits { "fits" } else { "too long" });
        let answer = manifest_response(200, &body);
        prop_assert_eq!(answer.ok(), text.clone().filter(|_| fits));
        prop_assert!(manifest_response(status.trim().parse().unwrap_or(500), &body).is_ok() <= (status.trim().trim_start_matches('+') == "200"));
        let output = if has_line { [&body[..], b"\n", status.as_bytes()].concat() } else { body.clone() };
        match manifest_output(&output) {
            Ok(manifest) if has_line => {
                prop_assert_eq!(status.trim().trim_start_matches('+'), "200");
                prop_assert_eq!(Some(manifest), text);
            }
            Ok(manifest) => prop_assert!(output.starts_with(manifest.as_bytes()) && output.ends_with(b"200")),
            Err(Error::Refused(message)) => {
                prop_assert!(!message.is_empty());
                prop_assert!(!(has_line && status.trim() == "200" && fits && text.is_some()), "{message}");
            }
            Err(Error::Trap(trap)) => panic!("{trap}"),
        }
    })
    .cover("too long", 5.)
    .runs(200)
    .check();
}

// ---- signatures ---------------------------------------------------------------------------------

const ASSET: &str = "enquadre-0.2.0-linux-amd64.tar.xz";

/// The original's search through checksum lines.
fn model_sum(sums: &str, asset: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for line in sums.lines().map(str::trim) {
        let Some((hash, rest)) = line.split_once(|c: char| c.is_ascii_whitespace()) else { continue };
        let rest = rest.trim_start();
        if rest.strip_prefix('*').unwrap_or(rest) != asset {
            continue;
        }
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || found.as_ref().is_some_and(|found| *found != hash.to_ascii_lowercase()) {
            return None;
        }
        found = Some(hash.to_ascii_lowercase());
    }
    found
}

fn sums() -> Gen<String> {
    let hash = gens::one_of(vec![
        gens::constant_from(["a".repeat(64), "A".repeat(64), "0f".repeat(32), "a".repeat(63), "a".repeat(65), "g".repeat(64), String::new()]),
        odd_text(),
    ]);
    let hash = mostly(gens::constant("a".repeat(64)), hash);
    let name = mostly(gens::constant(ASSET.to_owned()), gens::one_of(vec![odd_text(), gens::constant_from(["other.zip", "enquadre-0.2.0-linux-amd64.tar.xz2", "x/enquadre-0.2.0-linux-amd64.tar.xz"].map(String::from))]));
    let gap = gens::constant_from(["  ", " ", " *", "\t", "\u{b}", "\u{a0}", "", "\r", "  * "]);
    let line = gens::tuple((hash, gap, name, gens::constant_from(["\n", "\r\n", "\r", ""]))).map(|(hash, gap, name, end)| format!("{hash}{gap}{name}{end}"));
    gens::vec(line, 0..=4).map(|lines| lines.concat())
}

#[tear_pbt::test]
fn the_digest_is_the_one_signed_for_the_package() {
    property(sums(), |cx, sums| {
        let got = match verify_sums(&public_key(), &version("0.2.0"), &sums, &sign(&sums, "enquadre-release:v0.2.0"), ASSET) {
            Ok(digest) => Some(digest),
            Err(Error::Refused(message)) => {
                prop_assert!(message.contains(ASSET), "{message}");
                None
            }
            Err(Error::Trap(trap)) => panic!("{trap}"),
        };
        cx.collect(if got.is_some() { "found" } else { "refused" });
        prop_assert_eq!(got, model_sum(&sums, ASSET));
    })
    .cover("found", 20.)
    .cover("refused", 20.)
    .runs(300)
    .check();
}

/// Any change to what was signed, the signature, the key or the version is refused. The comment
/// that nobody signs may change.
#[tear_pbt::test]
fn a_changed_signature_never_passes() {
    let edit = gens::tuple((gens::u8_range(0..=4), gens::usize_range(0..=999), gens::u8_range(0..=2), char::arbitrary()));
    property(gens::tuple((edit, gens::option(odd_text()))), |cx, ((what, at, how, c), whole)| {
        let sums = format!("{}  {ASSET}\n", "a".repeat(64));
        let good = [sums.clone(), sign(&sums, "enquadre-release:v0.2.0"), public_key(), "0.2.0".into()];
        prop_assert!(verify_sums(&good[2], &version(&good[3]), &good[0], &good[1], ASSET).is_ok());
        let mut texts = good.clone();
        if let Some(text) = texts.get_mut(what as usize) {
            let mut chars: Vec<char> = text.chars().collect();
            let at = at % chars.len();
            match how {
                0 => drop(chars.remove(at)),
                1 => chars[at] = c,
                _ => chars.insert(at, c),
            }
            *text = whole.unwrap_or_else(|| chars.into_iter().collect());
        }
        let [sums, signature, key, name] = &texts;
        let Some(version) = Version::parse(name).unwrap() else { return };
        let passes = match verify_sums(key, &version, sums, signature, ASSET) {
            Ok(digest) => digest == "a".repeat(64),
            Err(Error::Refused(_)) => false,
            Err(Error::Trap(trap)) => panic!("{trap}"),
        };
        cx.collect(if passes { "passes" } else { "refused" });
        // What the signature is about: everything but the first line and white space at the ends.
        let essence = |signature: &str| signature.lines().skip(1).take(3).map(|line| line.trim_end().to_owned()).collect::<Vec<_>>();
        let same = sums == &good[0] && key.trim() == good[2] && version.to_string() == good[3] && essence(signature) == essence(&good[1]);
        if passes {
            prop_assert!(same, "{texts:?}");
        } else if texts == good {
            panic!("the untouched signature is refused");
        }
    })
    .cover("refused", 50.)
    .cover("passes", 5.)
    .runs(200)
    .check();
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    for part in bytes.chunks(3) {
        let bits = part.iter().chain([&0; 2]).take(3).fold(0, |bits, &byte| bits << 8 | byte as usize);
        text.extend((0..4).map(|i| if i <= part.len() { BASE64[bits >> (18 - 6 * i) & 63] as char } else { '=' }));
    }
    text
}

fn unbase64(text: &str) -> Vec<u8> {
    let bits: Vec<u8> = text.bytes().filter_map(|c| BASE64.iter().position(|&d| d == c)).flat_map(|n| (0..6).rev().map(move |i| (n >> i & 1) as u8)).collect();
    bits.as_chunks::<8>().0.iter().map(|byte| byte.iter().fold(0, |byte, bit| byte << 1 | bit)).collect()
}

/// Adds the order of the curve's group: the equation of the signature still holds.
fn add_order(scalar: &mut [u8]) {
    let mut order = [0u8; 32];
    order[..16].copy_from_slice(&0x14de_f9de_a2f7_9cd6_5812_631a_5cf5_d3ed_u128.to_le_bytes());
    order[31] = 0x10;
    let mut carry = 0;
    for (byte, add) in scalar.iter_mut().zip(order) {
        let sum = u16::from(*byte) + u16::from(add) + carry;
        (*byte, carry) = (sum as u8, sum >> 8);
    }
}

#[derive(Clone, Debug)]
enum Forge {
    /// Flips a bit of the key, the signature or the comment's signature.
    Flip(usize, usize),
    /// Another number for the same scalar.
    Order(usize),
    /// A point of small order, by its number, for the key or a signature's point; with a scalar of 0.
    Small(usize, usize, bool),
    /// The signature of another text, or of another comment.
    Other(usize),
    Lines(&'static str),
    Cut(usize),
}

/// The identity, the point of order 2, those of order 4, and one that is no canonical number: the first
/// byte, those between, and the last.
const SMALL: [(u8, u8, u8); 5] = [(1, 0, 0), (0xec, 0xff, 0x7f), (0, 0, 0), (0, 0, 0x80), (0xee, 0xff, 0x7f)];

fn small(low: u8, middle: u8, high: u8) -> [u8; 32] {
    let mut point = [middle; 32];
    (point[0], point[31]) = (low, high);
    point
}

/// The core accepts the signatures that minisign itself accepts.
#[tear_pbt::test]
fn signatures_pass_as_minisign_says() {
    let forge = gens::one_of(vec![
        gens::tuple((gens::usize_range(0..=2), gens::usize_range(0..=599))).map(|(what, bit)| Forge::Flip(what, bit)),
        gens::usize_range(1..=2).map(Forge::Order),
        gens::tuple((gens::usize_range(0..=2), gens::usize_range(0..=4), bool::arbitrary())).map(|(what, n, zero)| Forge::Small(what, n, zero)),
        gens::usize_range(1..=2).map(Forge::Other),
        gens::constant_from(["\r\n", "\n\n", "\r", " \n", "\n "]).map(Forge::Lines),
        gens::usize_range(0..=5).map(Forge::Cut),
    ]);
    property(gens::tuple((gens::vec(forge, 0..=3), odd_text())), |cx, (forges, more)| {
        let sums = format!("{}  {ASSET}\n{more}", "a".repeat(64));
        let comment = "enquadre-release:v0.2.0";
        let signature = sign(&sums, comment);
        let lines: Vec<&str> = signature.lines().collect();
        let mut parts = [unbase64(&public_key()), unbase64(lines[1]), unbase64(lines[3])];
        let (mut end, mut kept) = ("\n", 4);
        // Where the point starts in each.
        const POINTS: [usize; 3] = [10, 10, 0];
        for forge in &forges {
            match *forge {
                Forge::Flip(what, bit) => {
                    let bytes = &mut parts[what];
                    let bit = bit % (bytes.len() * 8);
                    bytes[bit / 8] ^= 1 << (bit % 8);
                }
                Forge::Order(what) => add_order(&mut parts[what][POINTS[what] + 32..]),
                Forge::Small(what, n, has_no_scalar) => {
                    let (low, middle, high) = SMALL[n];
                    parts[what][POINTS[what]..][..32].copy_from_slice(&small(low, middle, high));
                    if what > 0 && has_no_scalar {
                        parts[what][POINTS[what] + 32..].fill(0);
                    }
                }
                Forge::Other(what) => {
                    let other = if what == 1 { sign("other", comment) } else { sign(&sums, "enquadre-release:v0.1.0") };
                    parts[what] = unbase64(other.lines().nth(what * 2 - 1).unwrap());
                }
                Forge::Lines(with) => end = with,
                Forge::Cut(n) => kept = n,
            }
        }
        let key = base64(&parts[0]);
        let mut lines = vec![lines[0].to_owned(), base64(&parts[1]), lines[2].to_owned(), base64(&parts[2]), "more".into()];
        lines.truncate(kept);
        let signature = lines.join(end);
        // Minisign takes the points of small order as a key, which no secret key has.
        let is_real = !SMALL.iter().any(|&(low, middle, high)| parts[0].get(10..42) == Some(&small(low, middle, high)));
        // Minisign reads a key of any algorithm, and then checks with its own, and it takes spaces after a
        // line. The core refuses all of these.
        let is_known = parts[0].starts_with(b"Ed") || parts[0].starts_with(b"ED");
        let is_exact = !signature.lines().take(4).any(|line| line.ends_with([' ', '\r']));
        let says = is_real && is_known && is_exact && minisign::PublicKey::from_base64(&key).is_ok_and(|key| {
            minisign::SignatureBox::from_string(&signature)
                .is_ok_and(|signature| minisign::verify(&key, &signature, std::io::Cursor::new(&sums), true, false, false).is_ok())
        });
        let passes = match verify_sums(&key, &version("0.2.0"), &sums, &signature, ASSET) {
            Ok(_) => true,
            Err(Error::Refused(why)) => !why.contains("ignature") && !why.contains("key"),
            Err(Error::Trap(trap)) => panic!("{trap}"),
        };
        cx.collect(if says { "passes" } else { "refused" });
        prop_assert_eq!(passes, says, "{forges:?} {signature:?}");
    })
    .cover("refused", 30.)
    .cover("passes", 5.)
    .runs(300)
    .check();
}

// ---- kinds of installs --------------------------------------------------------------------------

/// The original's classification of an executable's path. But a program is only of the
/// Flatpak, snap or AppImage that it is in, whatever the variables say.
fn model_method(platform: Platform, exe: &str, found: &InstallContext) -> InstallMethod {
    let normal = |path: &str| {
        let path = path.replace('\\', "/");
        match path.strip_prefix("//?/UNC/").or_else(|| path.strip_prefix("//?/unc/")) {
            Some(rest) => format!("//{rest}"),
            None => path.strip_prefix("//?/").unwrap_or(&path).to_owned(),
        }
    };
    let exe = normal(exe);
    let is_inside = |folder: &str| {
        let folder = normal(folder);
        let folder = folder.trim_end_matches('/');
        !folder.is_empty() && exe.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
    };
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| exe.starts_with(prefix));
    match platform {
        Platform::Linux if starts(&["/app/"]) => InstallMethod::Flatpak,
        Platform::Linux if is_inside(&found.snap) || starts(&["/snap/"]) => InstallMethod::Snap,
        Platform::Linux if !found.appimage.is_empty() && is_inside(&found.appdir) => InstallMethod::AppImage,
        Platform::Linux if exe.contains("/linuxbrew/") || exe.contains("/Cellar/") => InstallMethod::HomebrewFormula,
        Platform::Linux if starts(&["/usr/"]) && !starts(&["/usr/local/"]) => InstallMethod::DistroPackage,
        Platform::Linux if starts(&["/bin/", "/sbin/", "/nix/store/", "/gnu/store/", "/run/current-system/"]) => InstallMethod::DistroPackage,
        Platform::Linux => InstallMethod::Direct,
        Platform::MacOs => {
            let own = format!("{}/Applications/Enquadre.app/", normal(&found.home).trim_end_matches('/'));
            let is_app = starts(&["/Applications/Enquadre.app/"]) || !found.home.is_empty() && starts(&[&own]);
            if exe.contains("/Cellar/") {
                InstallMethod::HomebrewFormula
            } else if exe.contains("/Caskroom/") || found.homebrew_cask_present && is_app {
                InstallMethod::HomebrewCask
            } else if starts(&["/nix/store/", "/opt/local/"]) {
                InstallMethod::DistroPackage
            } else {
                InstallMethod::Direct
            }
        }
        Platform::Windows => {
            let exe = exe.to_ascii_lowercase();
            let is_scoop = [&found.scoop, &found.scoop_global].into_iter().any(|root| {
                let root = root.replace('\\', "/").to_ascii_lowercase();
                let root = root.trim_end_matches('/');
                !root.is_empty() && ["apps", "shims"].iter().any(|folder| exe.starts_with(&format!("{root}/{folder}/")))
            });
            if is_scoop || exe.contains("/scoop/apps/enquadre/") || exe.contains("/scoop/shims/") { InstallMethod::Scoop } else { InstallMethod::Direct }
        }
    }
}

/// A terminal or an editor that is a snap, an AppImage or a Flatpak hands its variables to all it starts. They say
/// nothing about this copy.
#[tear_pbt::test]
fn variables_of_another_app_change_nothing() {
    let exe = gens::constant_from(["/opt/enquadre/Enquadre", "/home/me/bin/Enquadre", "/usr/bin/enquadre", "/home/linuxbrew/bin/Enquadre", "/nix/store/x/bin/Enquadre", "/tmp/.mount_Other/Enquadre"]);
    let other = |values: &'static [&'static str]| gens::constant_from(values.to_vec()).map(String::from);
    let others = gens::tuple((other(&["", "/snap/code/170", "/snap/code/170/"]), other(&["", "/home/me/Editor.AppImage"]), other(&["", "com.example.Editor"])));
    property(gens::tuple((exe, others)), |cx, (exe, (snap, appimage, flatpak_id))| {
        cx.collect(if snap.is_empty() && appimage.is_empty() && flatpak_id.is_empty() { "none" } else { "inherited" });
        let info = |found: &InstallContext| install_info(Platform::Linux, exe, found).unwrap();
        let appdir = if appimage.is_empty() { "" } else { "/tmp/.mount_EditorX" }.into();
        let found = InstallContext { snap, appimage, appdir, flatpak_id, ..InstallContext::default() };
        prop_assert_eq!(info(&found), info(&InstallContext::default()));
    })
    .cover("inherited", 30.)
    .check();
}

#[tear_pbt::test]
fn installs_are_told_apart_as_before() {
    let bits = [
        "/", "\\", "/", "\\\\?\\", "//?/UNC/", "C:", "D:/Scoop", "usr", "/usr/", "local/", "app", "snap", "/snap/", "bin", "nix/store", "run/current-system", "gnu/store", "opt/local", "Cellar", "/Cellar/", "/Caskroom/", "/linuxbrew/",
        "/Applications/Enquadre.app/", "Contents/MacOS/Enquadre", "home/me", "/scoop/apps/enquadre/", "scoop\\shims\\", "apps/", "shims/", "Enquadre.exe", "É", "..",
    ];
    let first = gens::constant_from(["", "/", "/usr/", "/usr/local/", "/nix/store/", "/opt/local/", "/Applications/Enquadre.app/", "D:/Scoop/"]);
    let path = move || {
        let whole = gens::tuple((first.clone(), gens::vec(gens::constant_from(bits), 0..=5))).map(|(first, bits)| format!("{first}{}", bits.concat()));
        gens::frequency([(4, whole), (1, odd_text())])
    };
    let variable = || gens::frequency([(6, gens::constant(String::new())), (1, path())]);
    let roots = gens::constant_from(["", "D:\\Scoop\\", "D:/Scoop", "/", "\\\\"].map(String::from));
    let packages = gens::tuple((variable(), variable(), variable(), gens::u8_range(0..=4)));
    let found = gens::tuple((variable(), packages, roots, path(), bool::arbitrary()));
    let platform = gens::constant_from([Platform::Windows, Platform::MacOs, Platform::Linux]);
    property(gens::tuple((platform, path(), found)), |cx, (platform, exe, found)| {
        let (flatpak_id, (mut snap, mut appimage, mut appdir, own), scoop, home, homebrew_cask_present) = found;
        // Often enough it really is that package.
        let folder = exe.rsplit_once('/').map_or("", |(folder, _)| folder).to_owned();
        match own {
            0 => snap = folder,
            1 | 2 => (appimage, appdir) = ("/home/me/Enquadre.AppImage".into(), folder),
            _ => {}
        }
        let found = InstallContext { flatpak_id, snap, appimage, appdir, scoop_global: scoop.clone(), scoop, home, homebrew_cask_present };
        let info = install_info(platform, &exe, &found).unwrap();
        cx.collect(format!("{:?}", info.method));
        prop_assert_eq!(info.method, model_method(platform, &exe, &found));
    })
    .cover("HomebrewCask", 1.)
    .cover("DistroPackage", 1.)
    .cover("Scoop", 1.)
    .cover("AppImage", 1.)
    .cover("Snap", 1.)
    .runs(500)
    .check();
}

// ---- the rest -----------------------------------------------------------------------------------

#[tear_pbt::test]
fn checks_come_once_a_day_whatever_the_clock_says() {
    let time = gens::frequency([(5, gens::u32_range(0..=1_000_000).map(u64::from)), (1, gens::constant_from([0, 1, 86_399, 86_400, u64::MAX - 1, u64::MAX]))]);
    let saved = gens::one_of(vec![
        gens::constant(String::new()),
        time.clone().map(|time| format!("{time}\n")),
        gens::constant_from(["x", "-1", "+5", "18446744073709551616", "1 2", " 7 "].map(String::from)),
        odd_text(),
    ]);
    let polls = gens::vec(gens::tuple((mostly(gens::constant(true), gens::constant(false)), mostly(gens::constant(true), gens::constant(false)), saved.clone(), time)), 0..=12);
    property(gens::tuple((saved, polls)), |cx, (first, polls)| {
        let recorded = |text: &str| text.trim().parse::<u64>().unwrap_or(0);
        let mut checker = Checker::new(&first).unwrap();
        let (mut last, mut is_logged) = (recorded(&first), false);
        for (has_transport, is_allowed, saved, now) in polls {
            let want = if has_transport {
                is_logged = false;
                // A time a day or more ahead is a clock that was wrong.
                let believable = |at: u64| if at.saturating_sub(now) >= 86_400 { 0 } else { at };
                last = believable(last).max(believable(recorded(&saved)));
                if is_allowed && (last == 0 || now.saturating_sub(last) >= 86_400) {
                    last = now;
                    Poll::Check
                } else {
                    Poll::Sleep
                }
            } else if std::mem::replace(&mut is_logged, true) {
                Poll::Sleep
            } else {
                Poll::LogMissingTransport
            };
            cx.collect(format!("{want:?}"));
            prop_assert_eq!(checker.poll(has_transport, is_allowed, &saved, now).unwrap(), want);
        }
    })
    .cover("Check", 10.)
    .runs(300)
    .check();
}

#[tear_pbt::test]
fn no_text_traps_the_small_calls() {
    let method = gens::constant_from([
        InstallMethod::Direct, InstallMethod::AppImage, InstallMethod::HomebrewCask, InstallMethod::HomebrewFormula, InstallMethod::Scoop, InstallMethod::Flatpak, InstallMethod::Snap, InstallMethod::DistroPackage,
    ]);
    property(gens::tuple((odd_text(), odd_text(), odd_text(), gens::bytes(), method, u64::arbitrary())), |_cx, (a, b, c, bytes, method, n)| {
        first_line(&bytes, &a).unwrap();
        // An error without words helps nobody.
        prop_assert_eq!(first_line(b.as_bytes(), &a).unwrap(), b.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or(a.trim()));
        for platform in [Platform::Windows, Platform::MacOs, Platform::Linux] {
            let found = InstallContext { flatpak_id: a.clone(), snap: b.clone(), appimage: c.clone(), scoop: b.clone(), scoop_global: c.clone(), home: a.clone(), ..InstallContext::default() };
            let info = install_info(platform, &c, &found).unwrap();
            prop_assert_eq!(info.is_managed, !matches!(info.method, InstallMethod::Direct | InstallMethod::AppImage));
            prop_assert_eq!(info.is_managed, info.manager_name.is_some());
            let site = Site {
                platform, cpu: "x86_64".into(), method, exe: c.clone(), has_uninstaller: n % 2 == 0, appimage: a.clone(), updates_dir: b.clone(),
                system_root: a.clone(), home: b.clone(), temp_dir: c.clone(), agent: a.clone(), pid: n as u32,
            };
            site.package().unwrap();
        }
        cask_probes(&a, &b).unwrap();
        config().read_socket_request(&bytes).unwrap();
        config().read_tray_request(&bytes).unwrap();
        prop_assert_eq!(config().checks_in_background(method).unwrap(), matches!(method, InstallMethod::Direct | InstallMethod::AppImage));
        prop_assert_eq!(is_reply_id(&a).unwrap(), (1..=48).contains(&a.len()) && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)));
        prop_assert_eq!(keeps_leftover(&a, Some(Duration::from_secs(n))).unwrap(), a.starts_with("reply-") && n < 60);
        // The tray's answer gives the same words on the other side.
        for platform in [Platform::Windows, Platform::MacOs, Platform::Linux] {
            let answer = |result| {
                let reply = String::from_utf8(tray_reply(result).unwrap()).unwrap();
                assert!(!reply.contains('\n'), "one line");
                read_tray_reply(platform, Some(&reply)).unwrap()
            };
            prop_assert_eq!(answer(Ok(())), TrayDispatch::Completed);
            let error = if a.is_empty() { "The update failed.".to_owned() } else { a.clone() };
            prop_assert_eq!(answer(Err(&a)), TrayDispatch::Error { error });
            prop_assert!(!matches!(read_tray_reply(platform, Some(&b)).unwrap(), TrayDispatch::Completed));
        }
        if let Some(path) = tray_socket(&a, &b, &c).unwrap() {
            prop_assert!(path.len() <= 95);
        }
    })
    .runs(150)
    .check();
}

#[tear_pbt::test]
fn digests_do_not_depend_on_the_pieces(pieces: Vec<Vec<u8>>, repeat: u8) {
    let mut hash = Sha256::new().unwrap();
    let mut whole = Vec::new();
    for piece in &pieces {
        let piece = piece.repeat(usize::from(repeat));
        hash.push(&piece).unwrap();
        whole.extend_from_slice(&piece);
    }
    prop_assert_eq!(hash.finish().unwrap(), digest(&whole));
}
