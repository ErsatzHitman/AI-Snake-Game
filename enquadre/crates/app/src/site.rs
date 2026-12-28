//! What whoever ships a build fills in, as environment variables at build time. Everything is
//! empty by default: then nothing is downloaded, and links have nowhere to go and are hidden.

use enquadre_core::update;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The app's id on every system: desktop entry, bundle, single instance, notifications. The scripts in
/// `packaging` read the same variable. `ENQUADRE_APP_ID`
pub const APP_ID: &str = env!("ENQUADRE_APP_ID");
pub const NAME: &str = "Enquadre";

/// The project's page, for "Star on GitHub" and release notes. `ENQUADRE_REPOSITORY_URL`
pub const REPOSITORY_URL: &str = env!("ENQUADRE_REPOSITORY_URL");

/// Where updates come from: `ENQUADRE_UPDATE_URL`, `ENQUADRE_RELEASES_URL` and
/// `ENQUADRE_UPDATE_PUBKEY`. Ask its `is_enabled` before anything else.
pub fn updates() -> update::Config {
    update::Config {
        manifest_url: env!("ENQUADRE_UPDATE_URL").into(),
        releases_url: env!("ENQUADRE_RELEASES_URL").into(),
        public_key: env!("ENQUADRE_UPDATE_PUBKEY").into(),
        bundle_id: APP_ID.into(),
    }
}

#[test]
fn a_plain_build_never_asks_for_updates() {
    if env!("ENQUADRE_UPDATE_URL").is_empty() {
        assert!(!updates().is_enabled().unwrap());
    }
}
