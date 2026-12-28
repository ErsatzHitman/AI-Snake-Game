//! Files built into the program.

use enquadre_core::{Trap, render::Renderer};

/// One `rune::Icon` per file in `assets/icons`, named like it: `icons::ALIGN_LEFT`. The element
/// that shows one colors it.
pub mod icons {
    #![allow(dead_code, reason = "a file added to the folder is there before its first use")]
    include!(concat!(env!("OUT_DIR"), "/icons.rs"));
}

const SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");

/// The windows' fonts: Inter in three weights and Ioskeley Mono. For `AppSpec::fonts`, together with
/// [`FAMILIES`] for `AppSpec::families`.
pub static FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../../assets/fonts/Inter-Medium.ttf"),
    SEMIBOLD,
    include_bytes!("../../../assets/fonts/ioskeley-mono-medium.ttf"),
];

pub const FAMILIES: (&str, &str) = ("Inter", "Ioskeley Mono");

/// The core's renderer, with the face that annotations are drawn in.
pub fn renderer() -> Result<Renderer, Trap> {
    Ok(Renderer::new(SEMIBOLD)?.expect("the bundled font loads"))
}

#[test]
fn every_icon_can_be_drawn() {
    assert!(icons::ALL.len() > 30);
    for icon in icons::ALL {
        assert!(icon.view_box().is_some() && icon.body.contains("currentColor"), "{}", icon.name);
    }
}
