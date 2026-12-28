//! The model tests that `tear test crates/tear` runs: each drives one stateful part of the core
//! with random actions and compares it with a small model.

mod capture;
mod edit;
mod render;
mod update;

fn main() -> std::io::Result<()> {
    tear_host::serve_tests(vec![
        Box::new(capture::CaptureScreen),
        Box::new(edit::Session),
        Box::new(render::Caches),
        Box::new(render::Sounds),
        Box::new(update::Updates),
    ])
}
