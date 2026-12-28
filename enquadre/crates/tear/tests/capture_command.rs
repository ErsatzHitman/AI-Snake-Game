//! The after-capture command as people write them: nested quotes and substitutions in a real shell,
//! links in real JSON, and what a failure says.

use enquadre_core::config::*;
use tear_pbt::prelude::*;

#[cfg(unix)]
mod shell {
    use super::*;
    use std::path::Path;

    /// A part of a word, whatever it is in.
    #[derive(Clone, Debug)]
    enum Part {
        File,
        Text(&'static str),
        /// A character behind a backslash.
        Escaped(char),
        /// A dollar sign behind a backslash, before what it would start otherwise.
        Dollar(char),
        Single(Vec<Part>),
        /// `$'...'`, which most shells know but not `dash`.
        Ansi(Vec<Part>),
        Double(Vec<Part>),
        /// `$(printf %s ...)`
        Output(Vec<Part>),
        /// The same between backticks.
        Ticks(Vec<Part>),
        /// `${none:-...}`
        Default(Vec<Part>),
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Around {
        Nothing,
        Single,
        Ansi,
        Double,
    }

    /// What `parts` are in the command, and what the shell makes of them for a file called `name`.
    /// `ticks`: inside backticks, where a backslash means something else.
    fn written(parts: &[Part], name: &str, around: Around, ticks: bool) -> (String, String) {
        let (mut line, mut value) = (String::new(), String::new());
        for part in parts {
            let (a, b) = one(part, name, around, ticks);
            line += &a;
            value += &b;
        }
        (line, value)
    }

    fn one(part: &Part, name: &str, around: Around, ticks: bool) -> (String, String) {
        let same = |text: &str| (text.to_owned(), text.to_owned());
        let wrap = |(line, value): (String, String), a: &str, b: &str, is_text: bool| {
            let value = if is_text { format!("{a}{value}{b}") } else { value };
            (format!("{a}{line}{b}"), value)
        };
        // A substitution goes between quotes, or its output would be split.
        let quoted = |(line, value): (String, String)| if around == Around::Nothing { (format!("\"{line}\""), value) } else { (line, value) };
        let printed = |inner: &[Part], open: &str, close: &str, ticks: bool| {
            let (line, value) = written(inner, name, Around::Nothing, ticks);
            quoted((format!("{open}printf %s {line}{close}"), value.trim_end_matches('\n').to_owned()))
        };
        match (part, around) {
            (Part::File, _) => ("{file}".to_owned(), name.to_owned()),
            (Part::Text(text), Around::Nothing) if !text.chars().all(char::is_alphanumeric) => (format!("'{text}'"), (*text).to_owned()),
            (Part::Text(text), _) => same(text),
            (Part::Escaped(_), _) if ticks => same("e"),
            (Part::Escaped(c), Around::Ansi) => if "'\"\\".contains(*c) { (format!("\\{c}"), c.to_string()) } else { ("\\t".to_owned(), "\t".to_owned()) },
            (Part::Escaped(c), Around::Single) => same(&format!("\\{}", if *c == '\'' { 'q' } else { *c })),
            (Part::Escaped(c), Around::Double) if !"$\"\\`".contains(*c) => same(&format!("\\{c}")),
            (Part::Escaped(c), _) => (format!("\\{c}"), c.to_string()),
            (Part::Dollar(_), _) if ticks => same("d"),
            (Part::Dollar(c), Around::Nothing) => (format!("\\$\\{c}"), format!("${c}")),
            (Part::Dollar(c), Around::Double) => (format!("\\${c}"), format!("${c}")),
            (Part::Dollar(_), _) => same("$("),
            (Part::Single(inner), Around::Nothing) => wrap(written(inner, name, Around::Single, ticks), "'", "'", false),
            (Part::Single(inner), Around::Double) => wrap(written(inner, name, around, ticks), "'", "'", true),
            (Part::Double(inner), Around::Nothing) => wrap(written(inner, name, Around::Double, ticks), "\"", "\"", false),
            (Part::Double(inner), Around::Single) => wrap(written(inner, name, around, ticks), "\"", "\"", true),
            (Part::Ansi(inner), Around::Nothing) if !ticks => wrap(written(inner, name, Around::Ansi, ticks), "$'", "'", false),
            (Part::Double(inner), Around::Ansi) => wrap(written(inner, name, around, ticks), "\"", "\"", true),
            // Between backticks bash itself stumbles over this text: "`echo '$(#)'`${HOME}" ends in an error.
            (Part::Ticks(inner), Around::Single) if !ticks => wrap(written(inner, name, around, ticks), "$(", ")", true),
            (Part::Ansi(inner), _) => written(inner, name, around, ticks),
            (Part::Single(inner) | Part::Output(inner) | Part::Default(inner) | Part::Ticks(inner), Around::Single | Around::Ansi)
            | (Part::Double(inner), Around::Double) => written(inner, name, around, ticks),
            (Part::Ticks(inner), _) if !ticks => printed(inner, "`", "`", true),
            (Part::Output(inner) | Part::Ticks(inner), _) => printed(inner, "$(", ")", ticks),
            (Part::Default(inner), _) => {
                let (line, value) = written(inner, name, Around::Double, true);
                // Quotes, braces and backslashes in here mean something else in every shell.
                if line.contains(['"', '\'', '}']) && line.replace("{file}", "").contains(['"', '\'', '}']) {
                    return ("{file}".to_owned(), name.to_owned());
                }
                quoted((format!("${{none:-{line}}}"), value))
            }
        }
    }

    fn has_file(parts: &[Part]) -> bool {
        parts.iter().any(|part| match part {
            Part::File => true,
            Part::Text(_) | Part::Escaped(_) | Part::Dollar(_) => false,
            Part::Single(inner) | Part::Ansi(inner) | Part::Double(inner) | Part::Output(inner) | Part::Ticks(inner) | Part::Default(inner) => has_file(inner),
        })
    }

    fn has_ansi(line: &str) -> bool {
        line.contains("$'")
    }

    fn part() -> Gen<Part> {
        let text = gens::constant_from(["a", "b c", "é", "日 本", "(", ")", "#", " # ", ";", "*", "=@", "@{", "-n"]).map(Part::Text);
        let escaped = gens::constant_from(['"', '\'', '$', '`', '\\', ' ', '(', ')']).map(Part::Escaped);
        let dollar = gens::constant_from(['(', '\'']).map(Part::Dollar);
        let leaf = gens::frequency([(5, gens::constant(Part::File)), (3, text), (1, escaped), (1, dollar)]);
        gens::recursive_with_depth(leaf, 4, |inner| {
            let some = || gens::vec(inner.clone(), 1..=3);
            gens::frequency([
                (2, inner.clone()),
                (2, some().map(Part::Single)),
                (2, some().map(Part::Ansi)),
                (3, some().map(Part::Double)),
                (2, some().map(Part::Output)),
                (2, some().map(Part::Ticks)),
                (2, some().map(Part::Default)),
            ])
        })
    }

    fn name() -> Gen<String> {
        let bits = gens::constant_from([
            "a", " b", "  ", "'", "\"", "\\", "`touch pwned`", "$(touch pwned)", "$HOME", ";touch pwned;", "\n", "*", "?", "~", "#", "{file}", "}", ")", "é日👩‍👧", "$",
        ]);
        gens::vec(bits, 1..=4).map(|bits| format!("/tmp/{}", bits.concat()))
    }

    /// A command that gives another shell its code: the name is no code there either.
    #[tear_pbt::test(runs = 100)]
    fn a_shell_in_the_command_gets_the_path_too() {
        let folder = std::env::temp_dir().join(format!("enquadre-tear-nested-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let starts = gens::constant_from(["sh -c", "bash -c", "/bin/sh -ec", "bash -e -c", "eval", "true; x=1 sh  -c"]);
        property((starts, gens::vec(part(), 1..=2), name(), gens::bool()), |cx, (start, parts, name, single)| {
            let (word, want) = written(&parts, &name, Around::Nothing, false);
            if !has_file(&parts) || has_ansi(&word) {
                return cx.collect("other");
            }
            let code = format!("printf %s {word}");
            let quoted = if single && !code.contains('\'') {
                cx.collect("single");
                format!("'{code}'")
            } else {
                cx.collect("double");
                format!("\"{}\"", code.chars().map(|c| if "\"\\$`".contains(c) { format!("\\{c}") } else { c.to_string() }).collect::<String>())
            };
            let line = shell_line(Platform::Linux, &format!("{start} {quoted}"), Path::new(&name)).unwrap();
            let out = std::process::Command::new(&line.program).arg(&line.flag).arg(&line.line).current_dir(&folder).output().unwrap();
            prop_assert!(std::fs::remove_file(folder.join("pwned")).is_err(), "{quoted} ran {name:?}: {}", line.line);
            prop_assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{quoted}: {}\n{}", line.line, String::from_utf8_lossy(&out.stderr));
        })
        .cover("single", 5.)
        .cover("double", 5.)
        .check();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Whatever a command puts around `{file}`, the shell sees the path there and nothing else.
    #[tear_pbt::test(runs = 150)]
    fn a_command_of_any_shape_gets_the_path() {
        let folder = std::env::temp_dir().join(format!("enquadre-tear-shape-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        property((gens::vec(part(), 1..=3), name()), |cx, (parts, name)| {
            if !has_file(&parts) {
                return cx.collect("no placeholder");
            }
            let (word, want) = written(&parts, &name, Around::Nothing, false);
            if word.contains('`') {
                cx.collect("backticks");
            }
            if word.contains("$(") {
                cx.collect("substitution");
            }
            if word.contains("${") {
                cx.collect("default");
            }
            let line = shell_line(Platform::Linux, &format!("printf %s {word}"), Path::new(&name)).unwrap();
            let ansi = has_ansi(&word);
            if ansi {
                cx.collect("ansi");
            }
            // `sh` is dash on some systems and bash on others.
            for program in [line.program.as_str(), "bash"] {
                if ansi && program != "bash" {
                    continue;
                }
                let mut shell = std::process::Command::new(program);
                let shell = std::os::unix::process::CommandExt::arg0(&mut shell, "sh");
                let Ok(out) = shell.arg(&line.flag).arg(&line.line).current_dir(&folder).output() else { continue };
                prop_assert!(std::fs::remove_file(folder.join("pwned")).is_err(), "{word} ran {name:?}: {}", line.line);
                prop_assert_eq!(String::from_utf8_lossy(&out.stdout), want.as_str(), "{word} in {program}: {}\n{}", line.line, String::from_utf8_lossy(&out.stderr));
            }
        })
        .cover("backticks", 3.)
        .cover("substitution", 3.)
        .cover("default", 1.)
        .cover("ansi", 1.)
        .check();
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

/// Servers write JSON in many ways: any character may be escaped by its number, and Go does so for
/// `&`, Python for everything that isn't ASCII, PHP escapes the slashes.
#[tear_pbt::test]
fn a_link_in_any_json_is_found() {
    let bit = gens::constant_from(["a", "?b=1", "&c=2", "/d", "日", "👩‍👧", "%20", "+", "u0026", "#x", "é"]);
    let link = gens::vec(bit, 1..=6).map(|bits| format!("https://h.example/{}", bits.concat()));
    let how = gens::constant_from(["go", "python", "php", "all", "none"]);
    let around = gens::constant_from([("", ""), ("{\"id\":\"\\u00e9\\\\\",\"data\":{\"link\":", ",\"ok\":true}}"), ("[", ", 1]\n")]);
    property((link, how, around, gens::bool(), gens::bool()), |cx, (link, how, (before, after), upper, nested)| {
        cx.collect(how);
        let number = |c: char| {
            let mut units = [0; 2];
            let units = c.encode_utf16(&mut units).iter();
            units.map(|unit| if upper { format!("\\u{unit:04X}") } else { format!("\\u{unit:04x}") }).collect::<String>()
        };
        let write = |c: char| match (how, c) {
            ("go", '&' | '<' | '>') | ("all", _) => number(c),
            ("python" | "php", c) if !c.is_ascii() => number(c),
            ("php", '/') => "\\/".to_owned(),
            _ => c.to_string(),
        };
        let mut value = format!("{before}\"{}\"{after}", link.chars().map(write).collect::<String>());
        if nested {
            // The answer of one server inside another's.
            value = serde_json::json!({ "body": value }).to_string();
        }
        prop_assert_eq!(command_outcome(true, value.as_bytes(), b"").unwrap(), Ok(Some(link)), "{value}");
    })
    .check();
}

/// What a failed command said is shown in a notification, where a terminal's codes are noise.
#[tear_pbt::test]
fn a_failure_is_told_in_plain_text() {
    let code = || gens::constant_from(["\x1b[31m", "\x1b[0m", "\x1b[1;38;5;9m", "\x1b[K", "\x1b[2K", "\r", "\x07", "\x1b]0;title\x07", "\x1b(B", "\0", "\x1b"]);
    let word = gens::constant_from(["error:", "no", "route", "é日", "[x]", "(7)"]);
    let bit = gens::tuple((gens::vec(code(), 0..=2), word)).map(|(codes, word)| (codes.concat(), word));
    property((gens::vec(bit, 1..=5), gens::vec(code(), 0..=3), gens::bool()), |_, (bits, first, is_first)| {
        // A line that only holds codes says nothing.
        let mut output = if is_first { format!("{}\n", first.concat()) } else { String::new() };
        bits.iter().for_each(|(codes, word)| output += &format!("{codes}{word} "));
        let told = command_outcome(false, b"", output.as_bytes()).unwrap().unwrap_err();
        prop_assert!(!told.contains(char::is_control), "{output:?} is told as {told:?}");
        // A lone escape takes what follows it for a code.
        if !output.contains("\x1b\x1b") && !bits.iter().any(|(codes, _)| codes.ends_with('\x1b')) && !first.ends_with(&["\x1b"]) {
            let words: Vec<&str> = told.split_whitespace().collect();
            prop_assert_eq!(words, bits.iter().map(|(_, word)| *word).collect::<Vec<_>>(), "{output:?}");
        }
    })
    .check();
}
