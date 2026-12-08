pub mod cli;
pub mod config;
pub mod dns;
pub mod latency;
pub mod model;
pub mod profiles;
pub mod runtime;
pub mod service;
pub mod snapshot;
pub mod sources;
pub mod store;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PROTOCOL_VERSION: u32 = 2;
/// Compatibility label for the protocol-2 envelope, independent of UI/package releases.
/// Keep this stable while the wire contract remains compatible with the 0.7.0 helper.
pub const HELPER_WIRE_VERSION: &str = "0.7.0";
