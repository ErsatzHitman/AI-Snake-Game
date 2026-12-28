use enquadre_core::probe::{Probe, Pt};
use tear_pbt::prelude::*;

#[tear_pbt::test(runs = 200)]
fn points_survive_the_trip(points: Vec<(f32, f32)>) {
    let mut probe = Probe::new().unwrap();
    let mut sent = Vec::new();
    for (x, y) in points {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        sent.push(Pt { x, y });
        prop_assert_eq!(probe.push(Pt { x, y }).unwrap(), sent);
    }
}
