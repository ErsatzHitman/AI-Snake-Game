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

    /// The line for a file, and the path it is for: another one if a shell could misread this one.
    fn line_for(command: &str, path: &str) -> (ShellLine, String) {
        match shell_line(Platform::Linux, command, Path::new(path)).unwrap() {
            Ok(line) => (line, path.to_owned()),
            Err(name) => {
                // The name must do anywhere, also from the folder the file is in.
                shell_line(Platform::Linux, command, &Path::new(".").join(&name)).unwrap().unwrap();
                let path = format!("/tmp/{name}");
                (shell_line(Platform::Linux, command, Path::new(&path)).unwrap().unwrap(), path)
            }
        }
    }

    /// A path no shell can misread. With a space it is several words to a shell in the command whose
    /// code has no quotes around it.
    fn plain_name(has_space: bool) -> Gen<String> {
        let bits = gens::constant_from(["a", if has_space { " " } else { "_" }, "é日", "-", ".", "+", "@", ":", "Z9"]);
        gens::vec(bits, 1..=4).map(|bits| format!("/tmp/{}", bits.concat()))
    }

    /// A command that gives another shell its code gets the path there too.
    #[tear_pbt::test(runs = 100)]
    fn a_shell_in_the_command_gets_the_path_too() {
        let folder = std::env::temp_dir().join(format!("enquadre-tear-nested-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let starts = gens::constant_from(["sh -c", "bash -c", "/bin/sh -ec", "bash -e -c", "eval", "true; x=1 sh  -c", "_A_b2=1 LC_ALL=C sh -c"]);
        property((starts, gens::vec(part(), 1..=2), plain_name(false), gens::bool()), |cx, (start, parts, name, single)| {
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
            let line = shell_line(Platform::Linux, &format!("{start} {quoted}"), Path::new(&name)).unwrap().unwrap();
            let out = std::process::Command::new(&line.program).arg(&line.flag).arg(&line.line).current_dir(&folder).output().unwrap();
            prop_assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{quoted}: {}\n{}", line.line, String::from_utf8_lossy(&out.stderr));
        })
        .cover("single", 5.)
        .cover("double", 5.)
        .check();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// One way to write a piece of a word for the shell.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Quoting {
        Single,
        Double,
        Ansi,
        Backslashes,
    }

    /// `text` as `quoting` writes it, with `{file}` as it is.
    fn quoted(text: &str, quoting: Quoting) -> String {
        let escape = |special: &str| text.chars().map(|c| if special.contains(c) { format!("\\{c}") } else { c.to_string() }).collect::<String>();
        match quoting {
            Quoting::Single => format!("'{}'", text.replace('\'', r"'\''")),
            Quoting::Double => format!("\"{}\"", escape("\"\\$`")),
            Quoting::Ansi => format!("$'{}'", escape("'\\")),
            Quoting::Backslashes => text.split("{file}").map(|text| {
                text.chars().map(|c| if c.is_alphanumeric() { c.to_string() } else { format!("\\{c}") }).collect::<String>()
            }).collect::<Vec<_>>().join("{file}"),
        }
    }

    /// What starts a shell of its own or reads its words as code, and what may come after.
    const STARTS: &[(&str, &str)] = &[
        ("sh -c", ""), ("bash -c", " name {file}"), ("bash -o pipefail -c", ""), ("sh -cx", ""), ("bash -c -e", ""), ("bash -c --", ""),
        ("env -i bash --norc -c", ""), ("true;sh -c", ""), ("true&&bash -ec", ";true {file}"), ("(sh -c", ")"), ("{ bash -c", "; }"),
        ("true|sh -c", "|cat"), ("\"/bin/sh\" '-c'", ""), ("$SHELL -c", ""), ("exec sh -c", " 2>&1"), ("sh 2>/dev/null -c", ""),
        ("eval", ""), ("x=1 eval", ""), ("LC_ALL=C _x2=1 eval", ""), ("if true; then eval", "; fi"), ("eval : a\\;", ""), ("trap", " EXIT"),
        ("true {file}; trap --", " 0"),
        // macOS has no such program.
        #[cfg(target_os = "linux")]
        ("flock /dev/null -c", ""),
    ];

    /// Code for another shell in any quoting, in one piece or several, gets the path.
    #[tear_pbt::test(runs = 150)]
    fn code_in_any_quoting_gets_the_path() {
        let folder = std::env::temp_dir().join(format!("enquadre-tear-code-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let quoting = || gens::constant_from([Quoting::Single, Quoting::Double, Quoting::Ansi, Quoting::Backslashes]);
        let pieces = gens::vec(gens::tuple((gens::usize_range(1..=12), quoting())), 1..=3);
        let start = gens::usize_range(0..=STARTS.len() - 1);
        let whole = gens::constant_from([("", ""), ("printf %s \"$( ", ")\""), ("printf %s \"`", "`\"")]);
        property((start, gens::vec(part(), 1..=2), plain_name(false), pieces, whole), |cx, (start, parts, name, pieces, (open, close))| {
            let (word, want) = written(&parts, &name, Around::Nothing, false);
            if !has_file(&parts) || has_ansi(&word) {
                return cx.collect("other");
            }
            let code = format!("printf %s {word}");
            let mut argument = String::new();
            let mut rest = code.as_str();
            for (i, (length, quoting)) in pieces.iter().enumerate() {
                // Between two characters, but not inside the placeholder.
                let ends = rest.char_indices().map(|(at, _)| at).filter(|at| (1..6).all(|back| !rest[..*at].ends_with(&"{file}"[..back]) || !rest[*at..].starts_with(&"{file}"[back..])));
                let end = if i + 1 == pieces.len() { rest.len() } else { ends.take(*length + 1).last().unwrap_or(rest.len()) };
                argument += &quoted(&rest[..end], *quoting);
                rest = &rest[end..];
            }
            let (start, after) = STARTS[start];
            let command = format!("{open}{start} {argument}{after}{close}");
            // Backticks take a layer of backslashes away and end at the next one, which this doesn't write.
            if open.ends_with('`') && (argument.contains(['`', '\\']) || after.contains('\\') || start.contains('\\') || argument.contains("$'")) {
                return cx.collect("other");
            }
            cx.collect(if pieces.len() > 1 { "pieces" } else { "whole" });
            cx.collect(start);
            let line = shell_line(Platform::Linux, &command, Path::new(&name)).unwrap().unwrap();
            let mut shell = std::process::Command::new("bash");
            let out = shell.arg(&line.flag).arg(&line.line).env("SHELL", "/bin/sh").current_dir(&folder).output().unwrap();
            let want = if open.is_empty() { want.as_str() } else { want.trim_end_matches('\n') };
            prop_assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{command}: {}\n{}", line.line, String::from_utf8_lossy(&out.stderr));
        })
        .cover("pieces", 20.)
        .cover("whole", 5.)
        .check();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Any row of a shell's words and signs, balanced or not: the name never runs, and where a plain name
    /// works, one with signs does the same.
    #[tear_pbt::test(runs = 200)]
    fn no_row_of_signs_runs_the_name() {
        let folder = std::env::temp_dir().join(format!("enquadre-tear-signs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let sign = gens::constant_from([
            "{file}", "{file}", "{file}", " ", " ", "printf %s ", "'", "'", "\"", "\"", "\\", "$'", "$(", ")", "`", "(", "|", ";", "&&", ">", "<", "2>&1", "#",
            "${x:-", "}", "$x", "é", "a", "=", "case a in a) ", ";; esac", "[[ ", " ]]", "<<<", "{ ", "; }", "if ", "then ", "fi", "! ",
            ">& ", "&>", "|&", "<(", ">|", "1", "$((", "))", "$\"", "\t", "x=", "[ -n ", " ]", "exec ", "${x:=", "${x#", "&", "f() ",
        ]);
        let code = gens::constant_from(["{file}", "{file}", "{file}", " ", " ", "printf %s ", "'", "'", "\"", "\"", "\\", "$'", ";", "|", "é", "sh -c ", "eval ", "bash -c '", "trap ", "sh -c \"", "-c ", "--", ">& ", "2>", "&", "x=1 ", "$x", "command ", "exec "]);
        // Code that another command writes is that command's to quote, so shells and substitutions don't meet.
        let signs = gens::one_of(vec![gens::vec(sign, 1..=9), gens::vec(code, 1..=9)]);
        property((signs, name(), gens::constant_from(["sh", "bash"])), |cx, (signs, name, program)| {
            let command = format!("printf %s {}", signs.concat());
            let run = |name: &str| {
                let (line, path) = line_for(&command, name);
                let mut shell = std::process::Command::new(program);
                let shell = shell.arg(&line.flag).arg(&line.line).current_dir(&folder).stdin(std::process::Stdio::null());
                (shell.output().unwrap(), line.line, path)
            };
            let (plain, ..) = run("/tmp/plainname");
            let (out, line, path) = run(&name);
            prop_assert!(std::fs::remove_file(folder.join("pwned")).is_err(), "{command} ran {name:?} in {program}: {line}");
            for entry in std::fs::read_dir(&folder).unwrap() {
                std::fs::remove_file(entry.unwrap().path()).unwrap();
            }
            // A name that redirections write to can't be any.
            if plain.status.success() && plain.stderr.is_empty() && !command.contains(['<', '>']) {
                cx.collect("works");
                let plain = String::from_utf8_lossy(&plain.stdout).into_owned();
                // Without quotes the shell splits what a substitution or a variable holds.
                if !path.contains(' ') {
                    let mut texts = [String::from_utf8_lossy(&out.stdout).into_owned(), plain.replace("/tmp/plainname", &path)].map(|text| text.chars().collect::<Vec<_>>());
                    if command.contains('&') {
                        // What runs behind prints when it likes.
                        texts.iter_mut().for_each(|text| text.sort());
                    }
                    prop_assert_eq!(&texts[0], &texts[1], "{command} in {program}: {line}");
                }
            }
        })
        .cover("works", 10.)
        .check();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Commands that hand the path to a program with a language of its own, or to a shell on its input.
    const OTHERS: [&str; 9] = [
        "python3 -c 'print(\"{file}\", end=\"\")'", "python3 -c \"print('{file}', end='')\"", "perl -e 'print \"{file}\"'", "awk 'BEGIN{printf \"%s\", \"{file}\"}'",
        "echo 'printf %s \"{file}\"' | sh", "echo \"printf %s '{file}'\" | bash", "printf 'printf %%s \"{file}\"' | xargs -0 sh -c",
        "cat <<< \"$(sh -c \"printf %s '{file}'\")\" | tr -d '\\n'", "printf %s \"$(bash -c \"$(echo \"printf %s \\\"{file}\\\"\")\")\"",
    ];

    #[tear_pbt::test(runs = 100)]
    fn no_other_program_runs_the_name() {
        let folder = std::env::temp_dir().join(format!("enquadre-tear-others-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let bits = gens::constant_from([
            "\");open(\"pwned\",\"w\")#", "');open('pwned','w')#", "\".system(\"touch pwned\").\"", "\"; system(\"touch pwned\"); \"", "@{[`touch pwned`]}", "a b", "é日", "-1.", "@x", "\\x22",
        ]);
        let name = gens::one_of(vec![name(), gens::vec(bits, 1..=3).map(|bits| format!("/tmp/{}", bits.concat()))]);
        property((gens::constant_from(OTHERS), name), |cx, (command, name)| {
            let (line, path) = line_for(command, &name);
            if path != name {
                cx.collect("other name");
            }
            let out = std::process::Command::new("bash").arg(&line.flag).arg(&line.line).current_dir(&folder).output().unwrap();
            prop_assert!(std::fs::remove_file(folder.join("pwned")).is_err(), "{command} ran {name:?}: {}", line.line);
            // Perl has names that start with this sign.
            if out.status.success() && !path.contains('@') {
                cx.collect("works");
                prop_assert_eq!(String::from_utf8_lossy(&out.stdout), path, "{command}: {}", line.line);
            }
        })
        .cover("other name", 10.)
        .cover("works", 10.)
        .check();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Whatever a command puts around `{file}`, the shell sees the path there and nothing else.
    #[tear_pbt::test(runs = 150)]
    fn a_command_of_any_shape_gets_the_path() {
        let folder = std::env::temp_dir().join(format!("enquadre-tear-shape-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        property((gens::vec(part(), 1..=3), plain_name(true)), |cx, (parts, name)| {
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
            let line = shell_line(Platform::Linux, &format!("printf %s {word}"), Path::new(&name)).unwrap().unwrap();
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
