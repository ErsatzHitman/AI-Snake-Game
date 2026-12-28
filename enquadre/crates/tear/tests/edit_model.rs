//! The document types and their geometry.

mod edit_support;

use edit_support::*;
use enquadre_core::model::{Document, HandleDrag, Kind, Orient, Pt, Rect, Shape, Size, pt};
use std::ffi::c_void;
use tear_pbt::prelude::*;

unsafe extern "C" {
    fn enq_model_document_echo(json: *const u8, len: usize, sink: abi::Sink, context: *mut c_void) -> bool;
    fn enq_model_document_turn(json: *const u8, len: usize, flip: bool, width: u32, height: u32, sink: abi::Sink, context: *mut c_void) -> bool;
    fn enq_model_shape_facts(json: *const u8, len: usize, text_w: f32, text_h: f32, sink: abi::Sink, context: *mut c_void) -> bool;
    fn enq_model_shape_drag(json: *const u8, len: usize, sink: abi::Sink, context: *mut c_void) -> bool;
    fn enq_model_orient(json: *const u8, len: usize, x: f32, y: f32, inverse: bool, sink: abi::Sink, context: *mut c_void) -> bool;
}

fn whole() -> Gen<f32> {
    gens::i32_range(-300..=900).map(|v| v as f32)
}

fn orient() -> Gen<Orient> {
    let side = || gens::i32_range(1..=900).map(|v| v as f32);
    gens::tuple((gens::u8_range(0..=3), gens::bool(), side(), side()))
        .map(|(turns, flip, width, height)| Orient { turns, flip, width, height })
}

fn size(o: &Orient) -> (f32, f32) {
    if o.turns % 2 == 1 { (o.height, o.width) } else { (o.width, o.height) }
}

/// Where a point lands, one step at a time.
fn walked(o: &Orient, p: Pt) -> Pt {
    let mut p = if o.flip { pt(o.width - p.x, p.y) } else { p };
    let mut h = o.height;
    let mut w = o.width;
    for _ in 0..o.turns {
        p = pt(h - p.y, p.x);
        (w, h) = (h, w);
    }
    p
}

#[tear_pbt::test]
fn orienting_goes_there_and_back() {
    property((orient(), point(whole)), |_, (o, p)| {
        let there = o.fwd(p).unwrap().unwrap();
        prop_assert_eq!(there, walked(&o, p));
        prop_assert_eq!(o.inv(there).unwrap(), Some(p));
        let (w, h) = size(&o);
        let inside = |p: Pt, w: f32, h: f32| p.x >= 0. && p.y >= 0. && p.x <= w && p.y <= h;
        prop_assert_eq!(inside(p, o.width, o.height), inside(there, w, h));
    })
    .check();
}

#[tear_pbt::test]
fn turns_and_flips_undo_themselves() {
    let side = || gens::u32_range(1..=900);
    property((document(whole), side(), side()), |_, (document, w, h)| {
        let turn = |d: &Document| d.rotated(w, h).unwrap().unwrap();
        let flip = |d: &Document| d.flipped(w, h).unwrap().unwrap();
        prop_assert_eq!(turn(&turn(&turn(&turn(&document)))), document);
        prop_assert_eq!(flip(&flip(&document)), document);
        // Turning a mirrored picture right is mirroring one turned left.
        prop_assert_eq!(turn(&flip(&document)), flip(&turn(&turn(&turn(&document)))));
        prop_assert_eq!(turn(&document).shapes, document.shapes);
    })
    .check();
}

#[tear_pbt::test]
fn any_document_survives_the_trip() {
    property(document(number), |cx, document| {
        cx.collect(if document.shapes.is_empty() { "empty" } else { "shapes" });
        prop_assert_eq!(document.echo().unwrap(), Some(document));
    })
    .check();
}

#[tear_pbt::test]
fn broken_json_is_refused_quietly() {
    let json = document(number).map(|document| serde_json::to_vec(&document).unwrap());
    property((mangled(json), gens::bool(), wild(), wild()), |cx, (json, flag, x, y)| {
        let (p, n) = (json.as_ptr(), json.len());
        let (ok, out) = abi::call(|sink, context| unsafe { enq_model_document_echo(p, n, sink, context) });
        cx.collect(if ok { "accepted" } else { "refused" });
        prop_assert_eq!(ok, !out.is_empty());
        if ok {
            let echo: serde_json::Value = serde_json::from_slice(&out).unwrap();
            let again = serde_json::to_vec(&echo).unwrap();
            let (_, twice) = abi::call(|sink, context| unsafe { enq_model_document_echo(again.as_ptr(), again.len(), sink, context) });
            prop_assert_eq!(serde_json::from_slice::<serde_json::Value>(&twice).unwrap(), echo);
        }
        abi::call(|sink, context| unsafe { enq_model_document_turn(p, n, flag, u32::MAX, 0, sink, context) });
        abi::call(|sink, context| unsafe { enq_model_shape_facts(p, n, x, y, sink, context) });
        abi::call(|sink, context| unsafe { enq_model_shape_drag(p, n, sink, context) });
        abi::call(|sink, context| unsafe { enq_model_orient(p, n, x, y, flag, sink, context) });
    })
    .cover("accepted", 5.)
    .cover("refused", 30.)
    .check();
}

#[tear_pbt::test]
fn broken_shapes_and_drags_are_refused_quietly() {
    let drag = gens::tuple((shape(number), point(number), point(number), point(number), orient())).map(|(shape, fixed, from, to, orient)| {
        HandleDrag { shape, index: 1, fixed, from, to, orient, bitmap_width: 3, bitmap_height: 5 }
    });
    property((mangled(drag.map(|drag| serde_json::to_vec(&drag).unwrap())), mangled(shape(number).map(|s| serde_json::to_vec(&s).unwrap()))), |_, (drag, shape)| {
        abi::call(|sink, context| unsafe { enq_model_shape_drag(drag.as_ptr(), drag.len(), sink, context) });
        abi::call(|sink, context| unsafe { enq_model_shape_facts(shape.as_ptr(), shape.len(), 1., 1., sink, context) });
    })
    .check();
}

/// The points that define a shape.
fn points(shape: &Shape) -> Vec<Pt> {
    match &shape.kind {
        Kind::Pen { points } => points.clone(),
        Kind::Arrow { a, b } | Kind::Line { a, b } => vec![*a, *b],
        Kind::Text { at, .. } | Kind::Step { at, .. } => vec![*at],
        Kind::Rectangle { rect, .. } | Kind::Circle { rect, .. } | Kind::Highlight { rect } | Kind::Redact { rect, .. }
        | Kind::Spotlight { rect } | Kind::Image { rect, .. } => vec![pt(rect.x, rect.y), pt(rect.x + rect.w, rect.y + rect.h)],
    }
}

fn holds(r: Rect, p: Pt, pad: f32) -> bool {
    p.x >= r.x - pad && p.x <= r.x + r.w + pad && p.y >= r.y - pad && p.y <= r.y + r.h + pad
}

fn sane() -> Gen<Shape> {
    gens::tuple((shape(whole), gens::i32_range(1..=24))).map(|(mut shape, size)| {
        // The editor draws and resizes circles in squares only.
        if let Kind::Circle { rect, .. } = &mut shape.kind {
            rect.h = rect.w;
        }
        Shape { size: size as f32, ..shape }
    })
}

#[tear_pbt::test]
fn bounds_hold_the_shape_and_everything_it_answers_to() {
    property((sane(), gens::vec(point(whole), 1..=20), gens::i32_range(0..=9)), |cx, (shape, tries, tolerance)| {
        let text = Size { w: 90., h: 40. };
        let tolerance = tolerance as f32;
        let facts = shape.facts(text).unwrap().unwrap();
        let points = points(&shape);
        for p in &points {
            prop_assert!(holds(facts.bounds, *p, 0.));
        }
        // A click on the bounds' border counts for boxes only.
        let near = points.iter().flat_map(|p| [*p, pt(p.x + 3., p.y - 2.)]);
        for p in near.chain(tries) {
            if shape.hit(p, tolerance, text).unwrap().unwrap() {
                cx.collect("hit");
                prop_assert!(holds(facts.bounds, p, tolerance + 0.01), "{p:?} hits outside {:?}", facts.bounds);
            }
        }
        for p in points {
            let edge = !matches!(shape.kind, Kind::Circle { .. });
            prop_assert!(!edge || shape.hit(p, tolerance, text).unwrap().unwrap(), "{p:?} belongs to the shape");
        }
        prop_assert_eq!(facts.rect.is_some(), facts.handles.len() == 4);
        prop_assert!(facts.handles.len() != 2 || matches!(shape.kind, Kind::Arrow { .. } | Kind::Line { .. }));
    })
    .cover("hit", 40.)
    .check();
}

#[tear_pbt::test]
fn hits_grow_with_the_tolerance() {
    property((sane(), point(whole), gens::i32_range(0..=60), gens::i32_range(0..=60)), |_, (shape, p, a, b)| {
        let text = Size { w: 90., h: 40. };
        let hit = |t: i32| shape.hit(p, t as f32, text).unwrap().unwrap();
        prop_assert!(!hit(a.min(b)) || hit(a.max(b)));
    })
    .check();
}

#[tear_pbt::test]
fn extreme_shapes_never_trap() {
    let place = || gens::tuple((point(wild), point(wild), point(wild)));
    let odd = gens::tuple((gens::u8_range(0..=255), gens::bool(), wild(), wild()))
        .map(|(turns, flip, width, height)| Orient { turns, flip, width, height });
    property((shape(wild), place(), odd, gens::u64_range(0..=6), gens::u32_range(0..=u32::MAX), wild()), |_, (shape, (a, b, c), o, index, side, t)| {
        shape.facts(Size { w: a.x, h: a.y }).unwrap();
        shape.hit(a, t, Size { w: b.x, h: b.y }).unwrap();
        o.fwd(a).unwrap();
        o.inv(a).unwrap();
        HandleDrag { shape, index, fixed: a, from: b, to: c, orient: o, bitmap_width: side, bitmap_height: side / 7 }.apply().unwrap();
    })
    .check();
}

#[tear_pbt::test]
fn a_dragged_handle_goes_to_the_pointer_and_the_other_side_stays() {
    let bitmap = gens::tuple((gens::u32_range(1..=400), gens::u32_range(1..=400)));
    property((sane(), gens::usize_range(0..=3), point(whole), orient(), bitmap), |cx, (shape, index, to, o, (bw, bh))| {
        let facts = shape.facts(Size::default()).unwrap().unwrap();
        let n = facts.handles.len();
        assume!(n > 0);
        let (from, fixed) = (facts.handles[index % n], facts.handles[(index + n / 2) % n]);
        let drag = HandleDrag { shape: shape.clone(), index: (index % n) as u64, fixed, from, to, orient: o, bitmap_width: bw, bitmap_height: bh };
        let after = drag.apply().unwrap().unwrap();
        prop_assert_eq!((after.color, after.size), (shape.color, shape.size));
        let corners = after.facts(Size::default()).unwrap().unwrap().handles;
        let near = |a: Pt, b: Pt| (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01;
        prop_assert!(corners.iter().any(|c| near(*c, fixed)), "{fixed:?} moved: {corners:?}");
        match &after.kind {
            Kind::Image { rect, .. } => {
                cx.collect("image");
                let (w, h) = if o.turns % 2 == 1 { (bh, bw) } else { (bw, bh) };
                let (width, height) = size(&o);
                // Each side is as exact as an f32 that far from the origin.
                let far = [fixed.x, fixed.y, rect.x, rect.y].into_iter().fold(0., |far: f32, v| far.max(v.abs()));
                let step = 2. * f32::EPSILON * (far + rect.w + rect.h);
                prop_assert!((rect.w * h as f32 - rect.h * w as f32).abs() <= step * (w + h) as f32, "stretched {rect:?}");
                prop_assert!(rect.w <= 2. * width + 0.01 && rect.h <= 2. * height + 0.01, "too big {rect:?}");
            }
            Kind::Circle { rect, .. } => prop_assert_eq!(rect.w, rect.h),
            _ => prop_assert!(corners.contains(&to)),
        }
    })
    .check();
}
