//! The screenshot of the display under the pointer, the pointer, and the windows to snap to.
//! The desktop is in points, measured from the top left of the main display.

use super::super::{Error, Result, Shot, pixels::Window};
use enquadre_core::{
    capture::{Monitor, Rect, display_targets},
    render::Image,
};
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_app_kit::NSCursor;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, ns_string};

fn location() -> CGPoint {
    CGEvent::location(CGEvent::new(None).as_deref())
}

pub fn cursor() -> Option<(i32, i32)> {
    let at = location();
    Some((at.x as i32, at.y as i32))
}

/// The display at a point, else the main one.
fn display_at(point: CGPoint) -> CGDirectDisplayID {
    let (mut display, mut count) = (0, 0);
    // SAFETY: there is room for the one display asked for.
    let found = unsafe { CGGetDisplaysWithPoint(point, 1, &mut display, &mut count) };
    if found == CGError::Success && count > 0 { display } else { CGMainDisplayID() }
}

pub fn shoot(cursor: bool) -> Result<Vec<Shot>> {
    let at = location();
    let display = display_at(at);
    let failed = || Error::Failed("macOS did not give a picture of the screen.".into());
    autoreleasepool(|_| {
        // ScreenCaptureKit replaces this; it asks for the permission again and again, and is slower.
        #[allow(deprecated)]
        let picture = CGDisplayCreateImage(display).ok_or_else(failed)?;
        let (width, height) = (CGImage::width(Some(&picture)) as i32, CGImage::height(Some(&picture)) as i32);
        let bounds = CGDisplayBounds(display);
        let (left, top) = (bounds.origin.x as i32, bounds.origin.y as i32);
        // Pictures are in pixels, displays in points.
        let scale = f64::from(width) / f64::from((bounds.size.width as i32).max(1));
        let pointer = if cursor { pointer(CGPoint::new(at.x - bounds.origin.x, at.y - bounds.origin.y), scale) } else { None };
        let pixels = read(&picture, width as usize, height as usize, pointer.as_ref()).ok_or_else(failed)?;
        let all = Rect::new(0, 0, width, height);
        let name = format!("display {:x}-{:x}-{:x}", CGDisplayVendorNumber(display), CGDisplayModelNumber(display), CGDisplaySerialNumber(display));
        Ok(vec![Shot {
            name,
            image: Image { width: width as u32, height: height as u32, pixels },
            area: Rect::new(left, top, left + bounds.size.width as i32, top + bounds.size.height as i32),
            scale: scale as f32,
            monitors: vec![Monitor { area: all, work: all, scale: scale as f32 }],
        }])
    })
}

/// The pointer's picture and where it goes, in pixels from the display's top left.
struct Pointer(CFRetained<CGImage>, Rect);

/// Pictures of a display leave the pointer out. `at` is in points on the display.
fn pointer(at: CGPoint, scale: f64) -> Option<Pointer> {
    // `currentCursor` would only give this app's own.
    #[allow(deprecated)]
    let cursor = NSCursor::currentSystemCursor()?;
    let picture = cursor.image();
    let (size, hot) = (picture.size(), cursor.hotSpot());
    let (width, height) = (size.width * scale, size.height * scale);
    // Asked for at the display's pixel size, so a Retina pointer stays sharp.
    let mut wanted = CGRect::new(CGPoint::ZERO, CGSize::new(width, height));
    // SAFETY: `wanted` lives through the call, and no hints are passed.
    let image = unsafe { picture.CGImageForProposedRect_context_hints(&mut wanted, None, None) }?;
    let (left, top) = ((at.x * scale) as i32 - (hot.x * scale) as i32, (at.y * scale) as i32 - (hot.y * scale) as i32);
    Some(Pointer(image.into(), Rect::new(left, top, left + width as i32, top + height as i32)))
}

/// The picture's pixels as RGBA in its own color space, so the values are the captured ones.
fn read(picture: &CGImage, width: usize, height: usize, pointer: Option<&Pointer>) -> Option<Vec<u8>> {
    let mut rgba = vec![0u8; width * height * 4];
    let space = CGImage::color_space(Some(picture));
    let size = CGSize::new(width as f64, height as f64);
    // SAFETY: the context writes `height` rows of `width * 4` bytes, which `rgba` has, and is gone before
    // `rgba` is used again.
    let context = unsafe {
        CGBitmapContextCreate(rgba.as_mut_ptr().cast(), width, height, 8, width * 4, space.as_deref(), CGImageAlphaInfo::PremultipliedLast.0)
    }?;
    CGContext::draw_image(Some(&context), CGRect::new(CGPoint::ZERO, size), Some(picture));
    if let Some(Pointer(image, area)) = pointer {
        // The context counts from its bottom left corner.
        let at = CGPoint::new(area.left.into(), size.height - f64::from(area.bottom));
        let size = CGSize::new(area.width().into(), area.height().into());
        CGContext::draw_image(Some(&context), CGRect::new(at, size), Some(image));
    }
    drop(context);
    // The screen is opaque, so premultiplied and straight alpha agree.
    Some(rgba)
}

/// One window-list call: asking for each window's properties looks the whole list up again.
pub fn snap_targets(shot: &Shot) -> Result<Vec<Rect>> {
    let options = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let windows = autoreleasepool(|_| {
        CGWindowListCopyWindowInfo(options, 0).map(|list| {
            // SAFETY: CFArray and CFDictionary are the same objects as their Foundation counterparts, and
            // this list holds dictionaries with string keys.
            let list: &NSArray<Info> = unsafe { &*CFRetained::as_ptr(&list).as_ptr().cast() };
            list.iter().filter_map(|info| window(&info)).collect::<Vec<_>>()
        })
    });
    let dock = CGWindowLevelForKey(CGWindowLevelKey::DockWindowLevelKey);
    let windows = Window::to_snap_to(&windows.unwrap_or_default(), std::process::id(), dock, shot.area);
    display_targets(&windows, shot.area, shot.scale).map_err(|trap| Error::Failed(trap.to_string()))
}

type Info = NSDictionary<NSString, AnyObject>;

fn window(info: &Info) -> Option<Window> {
    let number = |info: &Info, key: &NSString| Some(info.objectForKey(key)?.downcast::<NSNumber>().ok()?.doubleValue());
    let name: Option<Retained<NSString>> = info.objectForKey(ns_string!("kCGWindowName")).and_then(|name| name.downcast().ok());
    let bounds = info.objectForKey(ns_string!("kCGWindowBounds"))?.downcast::<NSDictionary>().ok()?;
    // SAFETY: the bounds are a dictionary of numbers under string keys.
    let bounds: &Info = unsafe { &*Retained::as_ptr(&bounds).cast() };
    let side = |key: &NSString| Some(number(bounds, key)? as i32);
    let (left, top) = (side(ns_string!("X"))?, side(ns_string!("Y"))?);
    Some(Window {
        process: number(info, ns_string!("kCGWindowOwnerPID"))? as u32,
        shared: number(info, ns_string!("kCGWindowSharingState"))? != 0.,
        alpha: number(info, ns_string!("kCGWindowAlpha")).unwrap_or(1.),
        name: name.map(|name| name.to_string()),
        level: number(info, ns_string!("kCGWindowLayer")).map(|level| level as i32),
        area: Rect::new(left, top, left + side(ns_string!("Width"))?, top + side(ns_string!("Height"))?),
    })
}
