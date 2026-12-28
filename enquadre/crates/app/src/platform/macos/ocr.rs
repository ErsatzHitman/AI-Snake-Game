//! Text recognition with Vision.

use super::super::{Error, Result};
use enquadre_core::render::{Format, Image, encode};
use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
};
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};

pub fn recognize(image: &Image) -> Result<Vec<String>> {
    let png = encode(image.width, image.height, &image.pixels, Format::Png, 100).map_err(|trap| Error::Failed(trap.to_string()))?;
    let png = png.ok_or_else(|| "The image is too large.".to_owned())?;
    autoreleasepool(|_| {
        let handler = VNImageRequestHandler::initWithData_options(VNImageRequestHandler::alloc(), &NSData::with_bytes(&png), &NSDictionary::new());
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(true);
        let requests: Retained<NSArray<VNRequest>> = NSArray::from_retained_slice(&[Retained::into_super(Retained::into_super(request.clone()))]);
        handler.performRequests_error(&requests).map_err(|error| Error::Failed(error.localizedDescription().to_string()))?;
        let found = request.results();
        let lines = found.iter().flat_map(|found| found.iter());
        Ok(lines.filter_map(|line| Some(line.topCandidates(1).firstObject()?.string().to_string())).collect())
    })
}
