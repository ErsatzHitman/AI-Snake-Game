//! Text recognition with Windows.Media.Ocr.

use super::super::{Error, Result};
use enquadre_core::{
    Trap,
    config::{OcrProblem, ocr_fitted, ocr_message},
    render::{Image, resized},
};
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize},
};

pub fn recognize(image: &Image) -> Result<Vec<String>> {
    let trapped = |trap: Trap| Error::Failed(trap.to_string());
    let failed = |error: windows::core::Error| Error::Failed(error.message());
    // SAFETY: this worker thread needs the Windows Runtime before using it. One that has it already
    // keeps its own kind.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() else {
        return Err(ocr_message(OcrProblem::NoLanguage).map_err(trapped)?.into());
    };
    let limit = OcrEngine::MaxImageDimension().map_err(failed)?;
    let fitted;
    let image = if image.width.max(image.height) > limit {
        let (width, height) = ocr_fitted(image.width, image.height, limit).map_err(trapped)?;
        fitted = resized(image, width, height).map_err(trapped)?.ok_or_else(|| "The image is too large.".to_owned())?;
        &fitted
    } else {
        image
    };
    let mut bgra = image.pixels.clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let lines = || {
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bgra)?;
        let pixels = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&pixels, BitmapPixelFormat::Bgra8, image.width as i32, image.height as i32)?;
        let result = engine.RecognizeAsync(&bitmap)?.get()?;
        result.Lines()?.into_iter().map(|line| Ok(line.Text()?.to_string())).collect::<windows::core::Result<Vec<_>>>()
    };
    lines().map_err(failed)
}
