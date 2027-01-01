//! Shared Collie client and Rex integration.
#![deny(unsafe_code)]

#[cfg(target_os = "android")]
const CLIENT_VERSION: &str = env!("COLLIE_ANDROID_VERSION");
#[cfg(not(target_os = "android"))]
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// "release COMMIT" for a published build, otherwise "local [COMMIT]" (see build.rs).
const CLIENT_BUILD: &str = env!("COLLIE_BUILD");

#[cfg(feature = "client")]
extern crate self as collie;

#[cfg(any(
    all(target_os = "android", collie_webview),
    all(test, feature = "client")
))]
mod android_credentials;
#[cfg(all(target_os = "android", collie_webview))]
mod android_host;
#[cfg(feature = "embedded-ssh")]
mod ssh;

#[cfg(all(feature = "android-client", target_os = "android"))]
#[allow(unsafe_code)]
mod android_entry {
    rune::android_main!(crate::run_android_client);
}

pub mod backend;
pub mod epic;
pub mod server_api;
pub mod legacy;
#[cfg(feature = "client")]
mod image_processing;
mod polling;
pub mod protocol;
pub use collie_protocol::report_link;
pub mod server_id;
pub mod repos;
pub mod review;
pub mod review_diff;
pub mod terminal_screen;
pub mod terminal_stream;
pub mod today;
pub mod worker;
pub mod worktree;

// The window modules share State and are scoped to the same crate root.
// The macOS executable and Android loader supply entry points to this client.
#[cfg(feature = "client")]
include!("client.rs");
