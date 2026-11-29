//! HIQ capability layer shared by the bridge, MCP sidecars, and the desktop.
//!
//! The product rules live here, not in the UI:
//! - memory scopes and budgets copied from Deva
//! - persona files copied from Deva and narrowed by Roo Code's tool groups
//! - the HIQ plugin manifest (`hiq-plugin.json`) that keeps official plugins
//!   on the Rust/Go sidecar path.
//!
//! No FFI, no CGO, no WASM.

pub mod external_agent;
pub mod memory;
pub mod persona;
pub mod plugin_manifest;
pub mod session_context;
pub mod trust;

use std::path::PathBuf;

/// `~/.hiq` unless a test or a packaged app overrides it.
pub fn hiq_home() -> PathBuf {
    if let Some(path) = std::env::var_os("HIQ_HOME") {
        return PathBuf::from(path);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hiq")
}
