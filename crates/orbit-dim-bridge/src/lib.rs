//! Shared process-boundary pieces used by the desktop bridge and HIQ gateway.

use std::path::PathBuf;

pub mod access;
pub mod dim_rpc;
pub mod dim_store;
pub mod mcp_setup;
pub mod session_store;

pub fn default_dim_root() -> PathBuf {
    if let Some(root) = std::env::var_os("HIQ_DIM_ROOT") {
        return PathBuf::from(root);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "macos")]
    {
        // HIQ owns its daemon identity and lifecycle. Sharing Dima.app's root
        // makes the first HIQ request adopt Dima's already-running daemon, and
        // DIM_USER_AGENT can then never become `hiq/<version>`.
        home.join("Library/Application Support/HIQ/dima")
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"))
            .join("hiq")
            .join("dima")
    }
}
