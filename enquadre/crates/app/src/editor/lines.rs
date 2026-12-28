//! Text the bundled font can't draw, such as CJK and emoji: shaped and rasterized with the system's
//! fonts, for the core to lay out and compose with.

use crate::{log, theme};
use enquadre_core::render::{self, HostGlyph, HostLine, Image, LineRequest, Renderer};
use rune::text::TextSystem;
use std::cell::RefCell;

thread_local! {
    // Its caches make it one per thread that measures or composes.
    static SYSTEM: RefCell<Option<TextSystem>> = const { RefCell::new(None) };
}

/// Answers the lines a renderer asked for. Quick without any.
pub fn provide(renderer: &mut Renderer, missing: Vec<LineRequest>) {
    for request in missing {
        let line = SYSTEM.with_borrow_mut(|system| {
            // Its own, because a second system must not change what the window measures text with.
            let system = system.get_or_insert_with(TextSystem::for_child_surface);
            shape(system, request)
        });
        log::answer(renderer.provide_line(&line));
    }
}

fn shape(system: &mut TextSystem, request: LineRequest) -> HostLine {
    let LineRequest { line, size, em } = request;
    let style = theme::sans(em, theme::SEMIBOLD);
    let layout = system.layout_rich(&line, &[], style, 1., None);
    let Some(shaped) = layout.line(0) else { return HostLine { line, size, width: 0., glyphs: Vec::new() } };
    let baseline = shaped.baseline().round();
    system.begin_frame();
    let mut quads = Vec::new();
    system.glyphs_for_layout(&layout, 1., [0., 0.], true, &mut quads);

    let mut glyphs = Vec::new();
    for item in shaped.visual_clusters() {
        let bytes = item.cluster.byte_range();
        let rtl = shaped.glyph_runs().any(|run| run.is_rtl() && run.text_range().contains(&bytes.start));
        // Spaces have no picture, but the caret needs to know where they are.
        let empty = |index| HostGlyph { index, x: item.x0, y: 0., left: 0, top: 0, width: 0, height: 0, color: false, rtl, pixels: Vec::new() };
        let before = glyphs.len();
        for quad in quads.iter().filter(|quad| bytes.contains(&(quad.byte as usize))) {
            let picture = match system.color_glyph_opt(quad.color) {
                Some(pixels) => {
                    let fit = |side: f32| side.round().max(1.) as u32;
                    pixels
                        .to_rgba()
                        .map(|(width, height, pixels)| Image { width, height, pixels })
                        .and_then(|image| log::answer(render::resized(&image, fit(quad.rect[2]), fit(quad.rect[3]))).flatten())
                        .map(|image| (true, image))
                }
                None => {
                    let mut mask = Vec::new();
                    let copied = system.copy_glyph_mask(quad, &mut mask);
                    copied.map(|(width, height)| (false, Image { width, height, pixels: mask }))
                }
            };
            let Some((color, Image { width, height, pixels })) = picture else { continue };
            glyphs.push(HostGlyph {
                left: (quad.rect[0] - item.x0.floor()).round() as i32,
                top: (quad.rect[1] - baseline).round() as i32,
                width,
                height,
                color,
                pixels,
                ..empty(bytes.start)
            });
        }
        if glyphs.len() == before {
            glyphs.push(empty(bytes.start));
        }
    }
    if glyphs.iter().all(|glyph| glyph.width == 0) {
        glyphs.clear();
    }
    HostLine { width: shaped.advance(), glyphs, line, size }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_keeps_its_order_and_places_for_the_caret() {
        let mut system = TextSystem::for_child_surface();
        let line = shape(&mut system, LineRequest { line: "a 漢字 😀".into(), size: 20., em: 24. });
        assert_eq!((line.line.as_str(), line.size), ("a 漢字 😀", 20.));
        let at: Vec<usize> = line.glyphs.iter().map(|glyph| glyph.index).collect();
        assert_eq!(at, [0, 1, 2, 5, 8, 9]);
        assert!(line.glyphs.is_sorted_by(|a, b| a.x < b.x), "{:?}", line.glyphs.iter().map(|g| g.x).collect::<Vec<_>>());
        assert!(line.width > line.glyphs[5].x);
        let letter = &line.glyphs[0];
        assert_eq!(letter.pixels.len(), (letter.width * letter.height) as usize);
        // Round letters dip a little below it, which some systems draw as a faint row.
        let last = letter.pixels.iter().rposition(|ink| *ink > 127).unwrap() as u32 / letter.width;
        assert_eq!(letter.top + last as i32, -1, "sits on the baseline");
        assert_eq!((line.glyphs[1].width, line.glyphs[1].color), (0, false));
    }

    #[test]
    fn hebrew_runs_from_right_to_left() {
        let mut system = TextSystem::for_child_surface();
        let line = shape(&mut system, LineRequest { line: "a שלם b".into(), size: 20., em: 24. });
        let order: Vec<_> = line.glyphs.iter().map(|glyph| (glyph.index, glyph.rtl)).collect();
        assert_eq!(order, [(0, false), (1, false), (6, true), (4, true), (2, true), (8, false), (9, false)]);
    }
}
