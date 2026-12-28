//! "Copy text (OCR)": reads the text of the composed image. Everything here blocks.

use crate::{log, paddle, platform};
use enquadre_core::{
    config::{self, OcrProblem},
    edit::OcrEngine,
    render::{self, Image},
};

/// The text in `image`. With `download`, PaddleOCR is installed first if it isn't yet.
pub fn read(image: &Image, engine: OcrEngine, download: bool) -> Result<String, String> {
    match (engine, paddle::package()) {
        (OcrEngine::Paddle, Some(package)) => paddle::recognize(package, image, download),
        (OcrEngine::Paddle, None) => Err(message(OcrProblem::PaddleMissing)),
        (OcrEngine::System, _) => system(image),
    }
}

fn message(problem: OcrProblem) -> String {
    log::answer(config::ocr_message(problem)).unwrap_or_default()
}

fn system(image: &Image) -> Result<String, String> {
    let span = log::span("ocr.system");
    let unreadable = || message(OcrProblem::Unreadable);
    // Every engine reads screen-sized text better at twice the size.
    let (width, height) = log::answer(config::ocr_size(image.width, image.height)).ok_or_else(unreadable)?;
    let enlarged = (width, height) != (image.width, image.height);
    let bigger = if enlarged { log::answer(render::resized(image, width, height)).flatten() } else { None };
    let result = platform::recognize(bigger.as_ref().unwrap_or(image)).map_err(|error| error.to_string());
    let result = result.and_then(|lines| log::answer(config::ocr_text(&lines)).ok_or_else(unreadable));
    span.finish_with(|| format!("{}x{} enlarged={enlarged} ok={}", image.width, image.height, result.is_ok()));
    result
}
