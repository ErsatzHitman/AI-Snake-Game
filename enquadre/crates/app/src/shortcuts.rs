//! Global shortcuts: from a key press to an accelerator the core checked and the system has free.

use crate::{output, store};
use enquadre_core::config::{self, KeyPress, Mods, PhysicalKey, Platform};
use rune::{AppHandle, Key, KeyEvent, ShortcutError, Tx};

/// The key press of an `on_key` handler as the core reads it. `None` for a modifier on its own.
pub fn key_press(event: &KeyEvent, tx: &Tx) -> Option<KeyPress> {
    let code = tx.physical_key().map(|code| format!("{code:?}"));
    press_of(event, tx.key_base(), code)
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
    output::start(move || {
        let result = check(&app, &keys).and_then(|()| {
            // Inside the write, so another window's change to the quick shortcuts counts.
            store::try_update(|settings| {
                config::with_main_shortcut(Platform::HOST, settings, &keys).map_err(|trap| trap.to_string())?
            })
        });
        app.update(move |s, tx| done(s, result, tx));
    });
}

/// Whether the system has `keys` free, by holding them for a moment.
fn check<S: 'static>(app: &AppHandle<S>, keys: &str) -> Result<(), String> {
    let taken = |_| config::shortcut_taken(Platform::HOST, keys).unwrap_or_else(|trap| trap.to_string());
    match app.register_shortcut(keys.parse().map_err(taken)?, |_, _| {}) {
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
        assert!(keys.iter().all(|keys| keys.parse::<rune::Shortcut>().is_ok()), "{keys:?}");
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
        assert_eq!(keys(Key::PrintScreen, none, None, "PrintScreen").unwrap(), "PrintScreen");
        let alt = rune::Mods { alt: true, ..none };
        assert_eq!(keys(Key::Text("ß".into()), alt, Some('s'), "KeyS").unwrap(), "alt+KeyS");
        assert_eq!(keys(Key::Text("a".into()), none, Some('a'), "KeyA").unwrap_err(), "Add a modifier key: that key is needed for typing.");
        assert_eq!(keys(Key::Tab, ctrl, None, "Tab").unwrap_err(), "That key can't be a global shortcut.");
        let modifier = KeyEvent { key: Key::Modifier { modifier: rune::Modifier::ShiftLeft, pressed: true }, mods: none };
        assert_eq!(press_of(&modifier, None, None), None);
    }
}
