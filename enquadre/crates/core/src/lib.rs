//! Safe Rust bindings to the Blood core. Logic lives in `core/`; this crate only moves bytes.
//!
//! Every call returns `Err(Trap)` if the Blood code trapped, so a bug in the core never takes the
//! app down and Tear can shrink it.

pub mod capture;
pub mod config;
pub mod edit;
pub mod media;
pub mod model;
pub mod probe;
mod raw;
pub mod render;
pub mod update;

pub use raw::Trap;
