//! `--countdown N`: the seconds left before a delayed capture, in a small panel by the pointer, on top of
//! everything. The capture waits for this process to exit, so the countdown is never in it.

use crate::{
    platform,
    theme::{self, TEXT, label, panel, rgb},
};
use rune::{Cx, DisplayTarget, El, KeyPolicy, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, el};
use std::{thread, time::Duration};

const SIZE: f32 = 48.;

fn view(left: &u8, cx: &mut Cx<u8>) -> El {
    theme::apply(cx);
    let number = label(left.to_string()).key("left").font(theme::mono(18.)).color(rgb(TEXT));
    el().w_full().h_full().padding(4.).child(panel().w_full().h_full().center().child(number))
}

fn overlay() -> OverlaySpec<u8> {
    OverlaySpec::new("Enquadre countdown", (SIZE, SIZE), view).options(OverlayOptions {
        // Below-right of the pointer.
        placement: Some(OverlayPlacement::AtPointer { offset: (20., 20.) }),
        display: DisplayTarget::UnderPointer,
        level: OverlayLevel::AboveOverlays,
        keys: KeyPolicy::None,
        input: OverlayInput::None,
        ..Default::default()
    })
}

/// Returns when the last second is over.
pub fn run(seconds: u8) {
    let second = Duration::from_secs(1);
    // Wayland has no place by the pointer to give.
    if platform::is_wayland() {
        return thread::sleep(second * seconds.into());
    }
    let mut app = theme::app(theme::spec("Enquadre", (SIZE, SIZE), view)).with_state(0).accessory().windowless().keep_running();
    let handle = app.handle();
    let countdown = app.overlay(overlay(), seconds);
    countdown.show();
    thread::spawn(move || {
        for left in (0..seconds).rev() {
            thread::sleep(second);
            if left > 0 {
                countdown.update(move |shown, _| *shown = left);
            }
        }
        handle.quit();
    });
    app.run();
}
