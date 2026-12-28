//! Global shortcuts: from a key press to an accelerator the core checked and the system has free.

use crate::{output, store};
use enquadre_core::config::{self, KeyPress, Mods, PhysicalKey, Platform};
use rune::{AppHandle, Key, KeyEvent, PhysicalKeyCode, Shortcut, ShortcutError, Tx};

/// The key press of an `on_key` handler as an accelerator, or why it can't be one. `None` for a modifier on
/// its own.
pub fn recorded(event: &KeyEvent, tx: &Tx) -> Option<Result<String, String>> {
    recorded_at(event, tx.key_base(), tx.physical_key(), current)
}

fn recorded_at(event: &KeyEvent, base: Option<char>, place: Option<PhysicalKeyCode>, layout: Layout) -> Option<Result<String, String>> {
    let press = press_of(event, base, place.map(|place| format!("{place:?}")))?;
    let keys = config::accelerator(Platform::HOST, &press).unwrap_or_else(|trap| Err(trap.to_string()));
    Some(keys.and_then(|keys| match placed(&keys, layout) {
        // A number pad's 1 or Insert would register the other one.
        Ok(shortcut) if place.is_none_or(|place| place == shortcut.physical_key()) => Ok(keys),
        _ => Err("That key can't be a global shortcut.".into()),
    }))
}

/// What a key types on its own, in capitals.
type Layout = fn(&Shortcut) -> Option<String>;

/// The layout in use. Only the UI thread knows it.
fn current(shortcut: &Shortcut) -> Option<String> {
    shortcut.keycaps().pop()
}

/// `keys` as the system registers them. Call it on the UI thread.
pub fn registered(keys: &str) -> Result<Shortcut, ShortcutError> {
    placed(keys, current)
}

/// The system knows keys by their place, the settings know letters by what they type.
fn placed(keys: &str, layout: Layout) -> Result<Shortcut, ShortcutError> {
    use PhysicalKeyCode::*;
    const LETTERS: [PhysicalKeyCode; 37] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW,
        KeyX, KeyY, KeyZ, Minus, Equal, Comma, Period, Slash, Semicolon, Quote, BracketLeft, BracketRight, Backslash, Backquote,
    ];
    let none = || ShortcutError::InvalidAccelerator(keys.to_owned());
    let hotkey = config::parse_hotkey(Platform::HOST, keys).ok().flatten().ok_or_else(none)?;
    let own = rune::physical_key_from_dom(&hotkey.code).ok_or_else(none)?;
    let place = hotkey.code.strip_prefix("Key").and_then(|letter| {
        let types = |place: &PhysicalKeyCode| {
            let key = Shortcut::from_physical_key(*place, rune::Mods::NONE);
            key.is_ok_and(|key| layout(&key).as_deref() == Some(letter))
        };
        std::iter::once(own).chain(LETTERS).find(types)
    });
    let Mods { ctrl, alt, shift, meta } = hotkey.mods;
    // An alphabet without the letter: the key where it usually is.
    Shortcut::from_physical_key(place.unwrap_or(own), rune::Mods { ctrl, alt, shift, logo: meta, ..rune::Mods::NONE })
}

fn press_of(event: &KeyEvent, base: Option<char>, code: Option<String>) -> Option<KeyPress> {
    let mods = Mods { ctrl: event.mods.ctrl, alt: event.mods.alt, shift: event.mods.shift, meta: event.mods.logo };
    let name = match &event.key {
        Key::Modifier { .. } => return None,
        Key::Function(n) => format!("f{n}"),
        Key::PrintScreen => "printscreen".into(),
        Key::Insert => "insert".into(),
        Key::Delete => "delete".into(),
        Key::Backspace => "backspace".into(),
        Key::Home => "home".into(),
        Key::End => "end".into(),
        Key::PageUp => "pageup".into(),
        Key::PageDown => "pagedown".into(),
        Key::Up => "up".into(),
        Key::Down => "down".into(),
        Key::Left => "left".into(),
        Key::Right => "right".into(),
        Key::Command(' ') => "space".into(),
        Key::Text(text) if text == " " => "space".into(),
        // The key's own letter, not what it types with Alt or Shift.
        Key::Text(text) => base.map_or_else(|| text.clone(), String::from).to_lowercase(),
        Key::Command(c) => base.unwrap_or(*c).to_lowercase().collect(),
        other => format!("{other:?}").to_lowercase(),
    };
    // Digits keep their place whatever Shift or the layout makes of them, and so do letters of other
    // alphabets.
    let by_place = |code: &String| code.starts_with("Digit") || (code.starts_with("Key") && !name.is_ascii());
    let physical = code.filter(by_place).map(|code| PhysicalKey { code, mods });
    Some(KeyPress { key: name, mods, physical })
}

/// Checks `keys` and saves them as the capture shortcut on a worker thread, then hands `done` what went
/// wrong. The tray must have let go of its shortcuts, or it holds them against this check.
pub fn save_main<S: 'static>(app: &AppHandle<S>, keys: String, done: fn(&mut S, Result<(), String>, &mut Tx)) {
    let app = app.clone();
    let shortcut = registered(&keys);
    output::start(move || {
        let result = check(&app, &keys, shortcut).and_then(|()| {
            // Inside the write, so another window's change to the quick shortcuts counts.
            store::try_update(|settings| {
                config::with_main_shortcut(Platform::HOST, settings, &keys).map_err(|trap| trap.to_string())?
            })
        });
        app.update(move |s, tx| done(s, result, tx));
    });
}

/// Whether the system has `keys` free, by holding them for a moment.
fn check<S: 'static>(app: &AppHandle<S>, keys: &str, shortcut: Result<Shortcut, ShortcutError>) -> Result<(), String> {
    let taken = |_| config::shortcut_taken(Platform::HOST, keys).unwrap_or_else(|trap| trap.to_string());
    match app.register_shortcut(shortcut.map_err(taken)?, |_, _| {}) {
        Ok(id) => {
            let _ = app.unregister_shortcut(id);
            Ok(())
        }
        Err(error @ (ShortcutError::Conflict | ShortcutError::InvalidAccelerator(_))) => Err(taken(error)),
        Err(_) => Err("Could not check the global shortcut.".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(key: Key, mods: rune::Mods, base: Option<char>, code: &str) -> Result<String, String> {
        let press = press_of(&KeyEvent { key, mods }, base, Some(code.into())).unwrap();
        let keys = config::accelerator(Platform::HOST, &press).unwrap();
        // The tray and the check register what the core writes.
        assert!(keys.iter().all(|keys| registered(keys).is_ok()), "{keys:?}");
        keys
    }

    #[test]
    fn key_presses_become_accelerators() {
        let none = rune::Mods::NONE;
        let ctrl = rune::Mods { ctrl: true, cmd: true, ..none };
        let shift = rune::Mods { shift: true, ..ctrl };
        assert_eq!(keys(Key::Command('s'), shift, Some('s'), "KeyS").unwrap(), "ctrl+shift+KeyS");
        assert_eq!(keys(Key::Command('v'), ctrl, Some('м'), "KeyV").unwrap(), "ctrl+KeyV");
        assert_eq!(keys(Key::Command('!'), shift, Some('1'), "Digit1").unwrap(), "ctrl+shift+Digit1");
        assert_eq!(keys(Key::Command('&'), ctrl, Some('&'), "Digit1").unwrap(), "ctrl+Digit1");
        assert_eq!(keys(Key::Function(9), none, None, "F9").unwrap(), "F9");
        // Macs have no such key.
        assert_eq!(keys(Key::PrintScreen, none, None, "PrintScreen").is_ok(), Platform::HOST != Platform::Macos);
        let alt = rune::Mods { alt: true, ..none };
        assert_eq!(keys(Key::Text("ß".into()), alt, Some('s'), "KeyS").unwrap(), "alt+KeyS");
        assert_eq!(keys(Key::Text("a".into()), none, Some('a'), "KeyA").unwrap_err(), "Add a modifier key: that key is needed for typing.");
        assert_eq!(keys(Key::Tab, ctrl, None, "Tab").unwrap_err(), "That key can't be a global shortcut.");
        let modifier = KeyEvent { key: Key::Modifier { modifier: rune::Modifier::ShiftLeft, pressed: true }, mods: none };
        assert_eq!(press_of(&modifier, None, None), None);
    }

    /// The places of the letters and of the signs beside them, and what each types on some layouts.
    const PLACES: [PhysicalKeyCode; 37] = {
        use PhysicalKeyCode::*;
        [
            KeyQ, KeyW, KeyE, KeyR, KeyT, KeyY, KeyU, KeyI, KeyO, KeyP, BracketLeft, BracketRight, Backslash, KeyA, KeyS, KeyD, KeyF, KeyG, KeyH,
            KeyJ, KeyK, KeyL, Semicolon, Quote, KeyZ, KeyX, KeyC, KeyV, KeyB, KeyN, KeyM, Comma, Period, Slash, Minus, Equal, Backquote,
        ]
    };
    const LAYOUTS: [&str; 7] = [
        r"qwertyuiop[]\asdfghjkl;'zxcvbnm,./-=`",
        "qwertzuiopü+#asdfghjklöäyxcvbnm,.-ß´^",
        "azertyuiop^$*qsdfghjklmùwxcvbn,;:!)=²",
        "',.pyfgcrl/=\\aoeuidhtns-;qjkxbmwvz[]`",
        "йцукенгшщзхъ\\фывапролджэячсмитьбю.-=ё",
        "fgğıodrnhpqwxuieaütkmlyşjövcçzsb.,*-+",
        "ضصثقفغعهخحجد\\شسيبلاتنمكطئءؤرﻻىةوزظ-=ذ",
    ];

    fn typed_on(layout: usize, key: PhysicalKeyCode) -> Option<char> {
        let at = PLACES.iter().position(|place| *place == key)?;
        LAYOUTS[layout].chars().nth(at)
    }

    const TYPED: [Layout; 7] = [on::<0>, on::<1>, on::<2>, on::<3>, on::<4>, on::<5>, on::<6>];

    fn on<const LAYOUT: usize>(shortcut: &Shortcut) -> Option<String> {
        typed_on(LAYOUT, shortcut.physical_key()).map(|c| c.to_uppercase().collect())
    }

    #[test]
    fn letters_are_registered_where_the_layout_has_them() {
        use PhysicalKeyCode::*;
        let place = |keys: &str, layout: usize| placed(keys, TYPED[layout]).unwrap().physical_key();
        assert_eq!((place("ctrl+KeyZ", 0), place("ctrl+KeyZ", 1), place("ctrl+KeyA", 2), place("alt+KeyS", 3)), (KeyZ, KeyY, KeyQ, Semicolon));
        assert_eq!((place("ctrl+KeyV", 4), place("ctrl+Digit1", 2)), (KeyV, Digit1));
    }

    #[test]
    fn a_key_of_the_number_pad_is_not_the_other_one() {
        let none = rune::Mods::NONE;
        let ctrl = rune::Mods { ctrl: true, cmd: true, ..none };
        for (key, mods, base, place) in [
            (Key::Insert, none, None, PhysicalKeyCode::Numpad0),
            (Key::Command('1'), ctrl, Some('1'), PhysicalKeyCode::Numpad1),
        ] {
            let answer = recorded_at(&KeyEvent { key, mods }, base, Some(place), TYPED[0]);
            assert_eq!(answer, Some(Err("That key can't be a global shortcut.".into())));
        }
    }

    #[test]
    fn every_spelling_is_registered() {
        for (keys, same) in [("cmdorctrl+shift+KeyS", "ctrl+shift+s"), ("Option + Esc", "alt+escape"), ("ctrl+`", "ctrl+backquote")] {
            let same = if cfg!(target_os = "macos") { same.replace("ctrl+shift", "super+shift") } else { same.into() };
            assert_eq!(registered(keys), same.parse(), "{keys}");
        }
    }

    /// Whatever the layout, the keys pressed to record a shortcut are the ones that capture afterwards.
    #[tear_pbt::test]
    fn the_recorded_keys_are_the_ones_that_capture() {
        use PhysicalKeyCode::*;
        use tear_pbt::prelude::*;
        let others = [
            (Digit1, Key::Text("1".into())), (Digit9, Key::Text("ç".into())), (Numpad1, Key::Text("1".into())), (NumpadAdd, Key::Text("+".into())),
            (Numpad7, Key::Home), (Home, Key::Home), (Insert, Key::Insert), (Numpad0, Key::Insert), (Delete, Key::Delete), (F5, Key::Function(5)),
            (F24, Key::Function(24)), (Space, Key::Text(" ".into())), (Backspace, Key::Backspace), (ArrowUp, Key::Up), (PageDown, Key::PageDown),
            (PrintScreen, Key::PrintScreen), (Tab, Key::Tab), (IntlBackslash, Key::Text("<".into())),
        ];
        let key = gens::one_of([gens::constant_from(PLACES).map(|place| (place, None)), gens::constant_from(others).map(|(place, key)| (place, Some(key)))]);
        let mods = gens::tuple((bool::arbitrary(), bool::arbitrary(), bool::arbitrary(), bool::arbitrary()));
        property(gens::tuple((gens::usize_range(0..=6), key, mods)), |cx, (layout, (place, key), (ctrl, alt, shift, logo))| {
            let mods = rune::Mods { ctrl, alt, shift, logo, cmd: if cfg!(target_os = "macos") { logo } else { ctrl } };
            let base = typed_on(layout, place);
            let key = key.unwrap_or_else(|| if ctrl { Key::Command(base.unwrap()) } else { Key::Text(base.unwrap().into()) });
            let base = base.or(if let Key::Text(text) = &key { text.chars().next() } else { None });
            let Some(Ok(keys)) = recorded_at(&KeyEvent { key, mods }, base, Some(place), TYPED[layout]) else {
                // Turkish has two keys whose capital is an I.
                let letter = base.is_some_and(|base| base.is_ascii_alphabetic() && base != 'i');
                prop_assert!(!letter || !(ctrl || alt || logo), "{base:?} is refused on layout {layout}");
                return cx.collect("refused");
            };
            cx.collect("recorded");
            let shortcut = placed(&keys, TYPED[layout]);
            prop_assert!(shortcut.is_ok(), "{keys} on layout {layout}: {shortcut:?}");
            let shortcut = shortcut.unwrap();
            prop_assert_eq!((shortcut.physical_key(), shortcut.modifiers()), (place, mods), "{keys} on layout {layout}");
        })
        .cover("recorded", 30.)
        .cover("refused", 5.)
        .check();
    }

    /// What the core takes for a shortcut can be registered, however it is written.
    #[tear_pbt::test]
    fn the_system_takes_what_the_core_does() {
        use tear_pbt::prelude::*;
        let modifier = gens::constant_from(["ctrl", "Control", "alt", "Option", "SHIFT", "super", "cmd", "Meta", "CmdOrCtrl", "commandorcontrol", " shift "]);
        let key = gens::constant_from([
            "KeyS", "keyz", "S", "Digit1", "7", "F1", "f24", "F25", "PrintScreen", "Insert", "Delete", "Home", "End", "PageUp", "pagedown", "ArrowUp", "Left",
            "Space", "Enter", "Tab", "Esc", "Backspace", "Semicolon", ";", "`", "Backslash", "Minus", "=", "Numpad1", "Num1", "NumpadEnter", "Pause", "Help",
            "MediaPlayPause", "IntlBackslash", "CapsLock", "Fn", "",
        ]);
        let app = crate::theme::app(rune::AppSpec::new("test", (1., 1.), || (), |(), _| rune::el()));
        let handle = app.handle();
        property(gens::tuple((gens::vec(modifier, 0..=3), key)), |cx, (modifiers, key)| {
            let keys = [modifiers, vec![key]].concat().join("+");
            if config::native_key(Platform::HOST, &keys).unwrap().is_none() {
                return cx.collect("no shortcut");
            }
            cx.collect("shortcut");
            let shortcut = registered(&keys);
            prop_assert!(shortcut.is_ok(), "{keys}: {shortcut:?}");
            let shortcut = shortcut.unwrap();
            prop_assert_eq!(shortcut.modifiers().shift, config::parse_hotkey(Platform::HOST, &keys).unwrap().unwrap().mods.shift);
            // The app doesn't run, so it gets as far as the system.
            prop_assert_eq!(handle.register_shortcut(shortcut, |(), _| {}).unwrap_err(), ShortcutError::NotRunning, "{keys}");
        })
        .cover("shortcut", 30.)
        .cover("no shortcut", 5.)
        .check();
    }
}
