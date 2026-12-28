//! The tray: its menu, the global shortcuts, update checks, and the first-run window. It coordinates
//! every process it starts (see `child`).
//!
//! Everything it knows lives in `Tray` on the UI thread. Slow work runs on other threads, which post
//! what they found back with [`AppHandle::update`].

use crate::{
    child, files, log, output, paddle, platform, shortcuts, site, store, theme,
    updater::{self, Request},
};
use enquadre_core::{
    capture::CLIPBOARD,
    config::{self, Platform, Quick, Settings, Startup, Trigger},
    update::Release,
};
use rune::{AppHandle, AppSpec, ShortcutError, ShortcutId, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, el};
use std::{
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const PINK: u32 = 0xe07a95;
const DELAYS: [u8; 3] = [3, 5, 10];

struct Tray {
    app: AppHandle<Tray>,
    icon: Option<rune::Tray>,
    main: Option<ShortcutId>,
    copy: Option<ShortcutId>,
    save: Option<ShortcutId>,
    /// Open windows that can change shortcuts: until the last one closes, every shortcut is released, so
    /// any of them can be pressed there to choose it.
    shortcut_windows: usize,
    /// Open windows of the processes this one started. On macOS they have a Dock icon of their own.
    windows: usize,
    release: Option<Release>,
    checking: bool,
    updating: bool,
}

/// `relaunched`: an update has just replaced the tray that ran before this one.
pub fn run(relaunched: bool) {
    let Some(_lock) = single_instance(&store::file("tray.lock"), relaunched) else { return log::mark("tray.already_running") };
    updater::clean_up();
    paddle::clean_up();
    output::start(files::clean_up);
    let nothing = |_: &Tray, _: &mut rune::Cx<Tray>| el();
    let app = theme::app(AppSpec::without_init("Enquadre", (1., 1.), nothing)).windowless().accessory().on_reopen(|tray, _, _| {
        capture(&tray.app, Trigger::Main, None);
        true
    });
    let handle = app.handle();
    let tray = Tray {
        app: handle.clone(),
        icon: None,
        main: None,
        copy: None,
        save: None,
        shortcut_windows: 0,
        windows: 0,
        release: None,
        checking: false,
        updating: false,
    };
    handle.update(|tray, _| tray.start());
    app.with_state(tray).run();
    // For an update that was under way: Quit is refused then, but not a logout.
    updater::stop_serving();
}

/// Keeps a second tray from starting, if there is a file to lock.
pub struct Alone(#[expect(dead_code, reason = "held for its lock")] Option<store::Locked>);

/// One tray per user: a second one would fight the first over the shortcuts. `None` when one runs.
pub fn single_instance(path: &Path, relaunched: bool) -> Option<Alone> {
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    // A file that isn't this user's can still be locked. Without any, two trays are better than none.
    let Ok(file) = File::create(path).or_else(|_| File::open(path)) else { return Some(Alone(None)) };
    // Settings holds the lock for an instant when it looks for a tray, and the tray that is exiting for
    // its update gets a moment to let go.
    let until = Instant::now() + Duration::from_millis(if relaunched { 3000 } else { 200 });
    loop {
        match file.try_lock() {
            Ok(()) => return Some(Alone(Some(store::Locked(file)))),
            Err(TryLockError::Error(_)) => return Some(Alone(None)),
            Err(TryLockError::WouldBlock) if Instant::now() > until => return None,
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(5)),
        }
    }
}

impl Tray {
    fn start(&mut self) {
        let app = self.app.clone();
        updater::serve(move |request| app.update(move |tray, _| tray.update_asked(request)));
        let settings = store::load();
        let taken = !platform::is_wayland() && self.register_main(&settings).is_err();
        self.register_shortcuts(&settings);
        self.show_icon();
        match log::answer(config::startup(settings.onboarded, taken)) {
            Some(Startup::Welcome) => self.open_window("--welcome"),
            Some(Startup::Settings) => self.open_window("--settings"),
            Some(Startup::Nothing) | None => {}
        }
        let app = self.app.clone();
        platform::on_dock_icon_change(move || app.update(|tray, _| tray.refresh()));
        let app = self.app.clone();
        updater::check_in_background(move |release| app.update(move |tray, _| tray.found(release)));
        log::trace("tray-ready");
    }

    /// Without a tray the shortcuts still work.
    fn show_icon(&mut self) {
        platform::dark_menus();
        let app = self.app.clone();
        let spec = TraySpec::new("enquadre", site::NAME, icon()).tooltip(site::NAME).menu(self.menu());
        match rune::Tray::new(spec, move |event| match event {
            TrayEvent::Activate { .. } => capture(&app, Trigger::Main, None),
            TrayEvent::Menu(id) => app.update(move |tray, tx| tray.act(&id, tx)),
            TrayEvent::HostChanged(false) => eprintln!("No system tray (nothing shows it); use the shortcut to capture."),
            _ => {}
        }) {
            Ok(icon) => self.icon = Some(icon),
            Err(error) => eprintln!("No system tray ({error}); use the shortcut to capture."),
        }
        self.refresh();
    }

    /// Shows the settings as they are now: other processes change them too.
    fn refresh(&self) {
        if let Some(icon) = &self.icon {
            icon.set_menu(self.menu());
        }
        if cfg!(target_os = "macos") {
            platform::show_dock_icon(store::load().dock_icon && self.windows == 0);
        }
    }

    fn menu(&self) -> Vec<TrayItem> {
        let settings = store::load();
        // On Wayland the desktop holds the key, not this.
        let shortcut = self.main.as_ref().and_then(|_| log::answer(config::main_label(Platform::HOST, &settings, None)));
        menu(&Shown {
            platform: Platform::HOST,
            shortcut,
            login: platform::starts_at_login(),
            update: updater::checks().then(|| self.update_label()),
            updating: self.updating,
            settings,
        })
    }

    fn update_label(&self) -> String {
        let release = self.release.as_ref().map(|release| (release.version.to_string(), updater::can_install(release)));
        update_label(Platform::HOST, self.updating, release)
    }

    // ---- The menu

    fn act(&mut self, id: &str, tx: &mut Tx) {
        match id {
            "capture" => capture(&self.app, Trigger::Main, None),
            "open" => {
                let closed = self.window();
                output::start(|| child::open_image(|| drop(closed)));
            }
            "reveal" => output::start(reveal),
            "paste" => {
                let closed = self.window();
                output::start(|| edit_clipboard(closed));
            }
            "snap" => self.change(|settings| settings.snap = !settings.snap),
            "magnifier" => self.change(|settings| settings.magnifier = !settings.magnifier),
            "icons" => self.change(|settings| settings.icon_only = !settings.icon_only),
            "cursor" => self.change(|settings| settings.cursor = !settings.cursor),
            "dock" => self.then_refresh(|| {
                change(|settings| settings.dock_icon = !settings.dock_icon);
                platform::dock_icon_changed();
            }),
            "login" => self.then_refresh(|| {
                if let Err(error) = platform::set_start_at_login(!platform::starts_at_login()) {
                    output::notify(&format!("Could not change Start at login: {error}"));
                }
            }),
            "settings" => self.open_window("--settings"),
            "update" => self.update_pressed(),
            "quit" if self.updating => output::notify("Enquadre is finishing an update."),
            "quit" => tx.quit(),
            _ => {
                if let Some(seconds) = id.strip_prefix("delay-").and_then(|seconds| seconds.parse().ok()) {
                    capture(&self.app, Trigger::Main, Some(seconds));
                }
            }
        }
    }

    /// Does `work`, which is slow, and shows what came of it.
    fn then_refresh(&self, work: impl FnOnce() + Send + 'static) {
        let app = self.app.clone();
        output::start(move || {
            work();
            app.update(|tray, _| tray.refresh());
        });
    }

    fn change(&self, change: impl FnOnce(&mut Settings) + Send + 'static) {
        self.then_refresh(|| self::change(change));
    }

    /// Counts a window in. What it returns counts it out.
    fn window(&mut self) -> Closed {
        self.windows += 1;
        self.refresh();
        Closed(self.app.clone(), false)
    }

    /// Opens a window that can change shortcuts.
    fn open_window(&mut self, arg: &'static str) {
        self.release_shortcuts();
        self.shortcut_windows += 1;
        let mut closed = self.window();
        closed.1 = true;
        output::start(move || {
            if let Some(child) = child::spawn_plain(&[arg]) {
                child::on_exit(child, || drop(closed));
            }
        });
    }

    fn window_closed(&mut self, shortcuts: bool) {
        self.windows -= 1;
        if shortcuts {
            self.shortcut_windows -= 1;
            self.register_shortcuts(&store::load());
        }
        self.refresh();
    }

    // ---- Shortcuts

    fn register(&self, keys: &str, trigger: Trigger) -> Result<ShortcutId, ShortcutError> {
        self.app.register_shortcut(shortcuts::registered(keys)?, move |tray: &mut Tray, _: &mut Tx| {
            log::trace("hotkey-received");
            capture(&tray.app, trigger, None);
        })
    }

    /// Registers the saved capture shortcut.
    fn register_main(&mut self, settings: &Settings) -> Result<(), ShortcutError> {
        let keys = log::answer(config::main_accelerator(Platform::HOST, settings)).flatten().ok_or(ShortcutError::Unsupported)?;
        self.main = Some(self.register(&keys, Trigger::Main)?);
        Ok(())
    }

    /// Takes the shortcuts back, as the settings are now, unless a window that can change them is open.
    fn register_shortcuts(&mut self, settings: &Settings) {
        if self.shortcut_windows > 0 || platform::is_wayland() {
            return;
        }
        if self.main.is_none() && self.register_main(settings).is_err() {
            self.stand_in(settings);
        }
        for (trigger, quick) in [(Trigger::Copy, settings.quick_copy), (Trigger::Save, settings.quick_save)] {
            if let Some(old) = self.quick(trigger).take() {
                let _ = self.app.unregister_shortcut(old);
            }
            if quick != Quick::Own {
                continue;
            }
            let Some(keys) = log::answer(config::quick_accelerator(Platform::HOST, settings, trigger)).flatten() else { continue };
            match self.register(&keys, trigger) {
                Ok(id) => *self.quick(trigger) = Some(id),
                Err(error) => eprintln!("The quick shortcut {keys} is unavailable: {error}"),
            }
        }
    }

    fn quick(&mut self, trigger: Trigger) -> &mut Option<ShortcutId> {
        if trigger == Trigger::Copy { &mut self.copy } else { &mut self.save }
    }

    /// The saved shortcut is taken, so the default captures until Settings gets one that works.
    fn stand_in(&mut self, settings: &Settings) {
        let label = |keys: &str| config::hotkey_label(Platform::HOST, keys);
        let message = (|| {
            let default = config::default_hotkey(Platform::HOST)?;
            let main = config::main_accelerator(Platform::HOST, settings)?;
            let is_default = main.as_deref().map(|main| config::same_accelerator(Platform::HOST, main, &default)).transpose()?;
            if is_default != Some(true) {
                self.main = self.register(&default, Trigger::Main).ok();
            }
            let standing_in = self.main.is_some().then(|| label(&default)).transpose()?;
            config::main_taken(Platform::HOST, &config::main_label(Platform::HOST, settings, None)?, standing_in.as_deref())
        })();
        if let Some(message) = log::answer(message) {
            output::notify(&message);
        }
    }

    fn release_shortcuts(&mut self) {
        for id in [self.main.take(), self.copy.take(), self.save.take()].into_iter().flatten() {
            let _ = self.app.unregister_shortcut(id);
        }
    }

    // ---- Updates

    fn update_pressed(&mut self) {
        match self.release.clone() {
            _ if self.updating || self.checking => {}
            Some(release) if updater::can_install(&release) => self.install(release, None),
            Some(release) => updater::open_release_page(&release.url),
            None => {
                self.checking = true;
                let app = self.app.clone();
                // Quit doesn't wait for it.
                thread::spawn(move || {
                    let answer = updater::check();
                    app.update(move |tray, _| {
                        tray.checking = false;
                        match answer {
                            Ok(Some(release)) => tray.found(release),
                            Ok(None) => output::notify(&format!("Enquadre {} is up to date.", site::VERSION)),
                            Err(error) => output::notify(&format!("Could not check for updates: {error}")),
                        }
                    });
                });
            }
        }
    }

    fn found(&mut self, release: Release) {
        output::notify(&available(&release.version.to_string(), updater::can_install(&release)));
        self.release = Some(release);
        self.refresh();
    }

    /// Settings asked for an update.
    fn update_asked(&mut self, request: Request) {
        if self.updating {
            return output::start(|| request.reply(Err("An update is already in progress.")));
        }
        self.install(request.release.clone(), Some(request));
    }

    fn install(&mut self, release: Release, request: Option<Request>) {
        self.updating = true;
        self.refresh();
        output::notify(&format!("Updating to Enquadre v{}...", release.version));
        let app = self.app.clone();
        output::start(move || {
            let installed = updater::install(&release);
            app.update(move |tray, tx| {
                // Nothing of this process may be left in the panel when the new one puts its icon there.
                let launched = installed.and_then(|installed| {
                    tray.icon = None;
                    installed.launch()
                });
                match &launched {
                    Ok(()) => {
                        updater::stop_serving();
                        tx.quit();
                    }
                    Err(error) => {
                        tray.updating = false;
                        if tray.icon.is_none() {
                            tray.show_icon();
                        }
                        tray.refresh();
                        output::notify(&format!("Update failed: {error}"));
                    }
                }
                if let Some(request) = request {
                    output::start(move || request.reply(launched.as_ref().copied().map_err(String::as_str)));
                }
            });
        });
    }
}

/// Counts a window out when it is dropped: once its process has ended, or when it couldn't start. The
/// flag says that it could change shortcuts.
struct Closed(AppHandle<Tray>, bool);

impl Drop for Closed {
    fn drop(&mut self) {
        let shortcuts = self.1;
        self.0.update(move |tray, _| tray.window_closed(shortcuts));
    }
}

// ---- What the menu does off the UI thread

fn capture(app: &AppHandle<Tray>, trigger: Trigger, delay: Option<u8>) {
    let app = app.clone();
    output::start(move || child::start_capture(trigger, delay, move || app.update(|tray, _| tray.refresh())));
}

fn change(change: impl FnOnce(&mut Settings)) {
    if let Err(error) = store::update(change) {
        output::notify(&error);
    }
}

fn reveal() {
    match store::load().last_save.map(PathBuf::from).filter(|path| path.exists()) {
        Some(path) => {
            if let Err(error) = platform::reveal(&path) {
                eprintln!("Could not show {}: {error}", path.display());
            }
        }
        None => output::notify("Nothing saved yet."),
    }
}

fn edit_clipboard(closed: Closed) {
    match platform::paste_image() {
        Ok(Some(image)) => child::edit(image, CLIPBOARD, || drop(closed)),
        Ok(None) => output::notify("The clipboard has no image."),
        Err(error) => output::notify(&format!("Could not read the clipboard: {error}")),
    }
}

// ---- What it shows

/// The mark, in the sizes panels ask for. macOS tints a black one itself.
fn icon() -> TrayIcon {
    let (sizes, color): (&[u32], _) = match Platform::HOST {
        Platform::Linux => (&[22, 32, 48], PINK),
        Platform::Macos => (&[22, 44], 0),
        Platform::Windows => (&[16, 20, 24, 32, 48], PINK),
    };
    let mut bitmaps = sizes
        .iter()
        .filter_map(|&px| log::answer(enquadre_core::capture::logo(px, color)))
        .map(|mark| (mark.width, mark.height, mark.rgba));
    let (width, height, rgba) = bitmaps.next().unwrap_or((1, 1, vec![0; 4]));
    let icon = TrayIcon::rgba(width, height, rgba).template(Platform::HOST == Platform::Macos);
    bitmaps.fold(icon, |icon, (width, height, rgba)| icon.with_rgba(width, height, rgba))
}

struct Shown {
    platform: Platform,
    settings: Settings,
    /// The label of the capture shortcut, if one is registered.
    shortcut: Option<String>,
    login: bool,
    /// The label of the update item, in a copy that updates itself.
    update: Option<String>,
    updating: bool,
}

/// The menu, in each system's own order and capitals.
fn menu(shown: &Shown) -> Vec<TrayItem> {
    let Shown { platform, settings, .. } = shown;
    let mac = *platform == Platform::Macos;
    let windows = *platform == Platform::Windows;
    let label = |other: &'static str, on_mac: &'static str| if mac { on_mac } else { other };
    let capture = match &shown.shortcut {
        // Windows menus show accelerators at the right, after a tab.
        Some(keys) if windows => format!("Capture\t{keys}"),
        Some(keys) => format!("Capture ({keys})"),
        None => "Capture".to_owned(),
    };
    let delays = DELAYS.map(|s| TrayItem::action(format!("delay-{s}"), format!("In {s} {}", label("seconds", "Seconds"))));
    let mut items = vec![
        TrayItem::action("capture", capture),
        TrayItem::submenu(label("Delayed capture", "Delayed Capture"), delays),
        TrayItem::action("open", label("Open image...", "Open Image…")),
        TrayItem::action("reveal", label("Show last saved file", "Show Last Saved File in Finder")),
        TrayItem::action("paste", label("Edit clipboard image", "Edit Clipboard Image")),
        TrayItem::Separator,
        TrayItem::check("snap", "Snap to windows", settings.snap),
        TrayItem::check("magnifier", "Magnifier", settings.magnifier),
    ];
    let icons = TrayItem::check("icons", label("Icon-only buttons", "Icon-Only Buttons"), settings.icon_only);
    let cursor = TrayItem::check("cursor", label("Include cursor", "Include Cursor"), settings.cursor);
    items.extend(if windows { [cursor, icons] } else { [icons, cursor] });
    if mac {
        items.push(TrayItem::check("dock", "Show Dock icon", settings.dock_icon));
    }
    let login = if windows { "Start with Windows" } else { label("Start at login", "Start at Login") };
    items.push(TrayItem::check("login", login, shown.login));
    items.push(TrayItem::action("settings", label("Settings...", "Settings…")));
    if let Some(update) = &shown.update {
        items.push(TrayItem::action("update", update.clone()).enabled(!(windows && shown.updating)));
    }
    items.push(TrayItem::Separator);
    items.push(TrayItem::action("quit", label("Quit", "Quit Enquadre")).enabled(!(windows && shown.updating)));
    items
}

/// `release`: the newer version, and whether this copy can install it itself.
fn update_label(platform: Platform, updating: bool, release: Option<(String, bool)>) -> String {
    let mac = platform == Platform::Macos;
    match release {
        _ if updating => if mac { "Updating…" } else { "Updating..." }.to_owned(),
        Some((version, true)) => format!("Update to v{version}"),
        Some((version, false)) if mac => format!("Update Available (v{version})…"),
        Some((version, false)) => format!("Update available (v{version})..."),
        None => if mac { "Check for Updates" } else { "Check for updates" }.to_owned(),
    }
}

fn available(version: &str, can_install: bool) -> String {
    let then = if can_install { format!("Update to v{version} from the menu.") } else { "Update available in the tray menu to download.".to_owned() };
    format!("Enquadre v{version} is available. Choose {then}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(items: &[TrayItem]) -> Vec<String> {
        let mark = |on: &bool| if *on { "x " } else { "- " };
        items
            .iter()
            .map(|item| match item {
                TrayItem::Action { label, .. } => label.clone(),
                TrayItem::Check { label, checked, .. } => format!("{}{label}", mark(checked)),
                TrayItem::Submenu { label, items, .. } => format!("{label}: {}", labels(items).join(", ")),
                _ => String::new(),
            })
            .collect()
    }

    fn shown(platform: Platform) -> Shown {
        let settings = Settings { snap: true, magnifier: false, icon_only: false, cursor: true, ..config::parse("").unwrap() };
        Shown { platform, settings, shortcut: Some("Ctrl+K".into()), login: false, update: None, updating: false }
    }

    #[test]
    fn the_menu_has_every_item_in_the_systems_order() {
        let linux = Shown { update: Some("Check for updates".into()), ..shown(Platform::Linux) };
        assert_eq!(
            labels(&menu(&linux)),
            [
                "Capture (Ctrl+K)",
                "Delayed capture: In 3 seconds, In 5 seconds, In 10 seconds",
                "Open image...",
                "Show last saved file",
                "Edit clipboard image",
                "",
                "x Snap to windows",
                "- Magnifier",
                "- Icon-only buttons",
                "x Include cursor",
                "- Start at login",
                "Settings...",
                "Check for updates",
                "",
                "Quit",
            ]
        );
        let mac = labels(&menu(&Shown { shortcut: None, ..shown(Platform::Macos) }));
        assert_eq!((mac[0].as_str(), mac[10].as_str(), mac.last().unwrap().as_str()), ("Capture", "- Show Dock icon", "Quit Enquadre"));
        let windows = labels(&menu(&shown(Platform::Windows)));
        assert_eq!((windows[0].as_str(), windows[8].as_str(), windows[10].as_str()), ("Capture\tCtrl+K", "x Include cursor", "- Start with Windows"));
    }

    #[test]
    fn the_update_item_says_what_a_click_does() {
        let label = |updating, release: Option<bool>| update_label(Platform::Linux, updating, release.map(|can| ("1.2.3".to_owned(), can)));
        assert_eq!(label(false, None), "Check for updates");
        assert_eq!(label(false, Some(true)), "Update to v1.2.3");
        assert_eq!(label(false, Some(false)), "Update available (v1.2.3)...");
        assert_eq!(label(true, Some(true)), "Updating...");
        assert_eq!(available("1.2.3", true), "Enquadre v1.2.3 is available. Choose Update to v1.2.3 from the menu.");
        assert_eq!(available("1.2.3", false), "Enquadre v1.2.3 is available. Choose Update available in the tray menu to download.");
    }

    #[test]
    fn the_icon_is_the_mark() {
        let icon = icon();
        let solid = icon.rgba.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] > 200).count();
        assert!(solid > 20, "{solid} solid pixels");
        if Platform::HOST == Platform::Linux {
            for pixel in icon.rgba.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] > 100) {
                assert!(pixel[0].abs_diff(0xe0) < 8 && pixel[1].abs_diff(0x7a) < 8, "{pixel:?}");
            }
        }
    }
}
