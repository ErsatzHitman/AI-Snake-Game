//! The reference binding: an owned handle, a JSON argument and an emitted JSON result.

use crate::raw::{Sink, Trap, call, collected};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;

unsafe extern "C" {
    fn enq_probe_new() -> u64;
    fn enq_probe_free(handle: u64) -> bool;
    fn enq_probe_push(handle: u64, json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

pub struct Probe(u64);

impl Probe {
    pub fn new() -> Result<Self, Trap> {
        call(|| unsafe { enq_probe_new() }).map(Self)
    }

    pub fn push(&mut self, point: Pt) -> Result<Vec<Pt>, Trap> {
        let json = serde_json::to_vec(&point).expect("a point is JSON");
        let (ok, out) = collected(|sink, context| unsafe { enq_probe_push(self.0, json.as_ptr(), json.len(), sink, context) })?;
        assert!(ok, "the core refused a point it should accept");
        Ok(serde_json::from_slice(&out).expect("the core emits valid JSON"))
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_probe_free(self.0) });
    }
}
