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
    let home = hiq_capabilities::user_home().unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "macos")]
    {
        // HIQ owns its daemon identity and lifecycle. Sharing Dima.app's root
        // makes the first HIQ request adopt Dima's already-running daemon, and
        // DIM_USER_AGENT can then never become `hiq/<version>`.
        home.join("Library/Application Support/HIQ/dima")
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or(home)
            .join("HIQ")
            .join("dima")
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"))
            .join("hiq")
            .join("dima")
    }
}

/// Executable filename on the current platform. Dima's npm packages and HIQ's
/// Windows installer both use `.exe`; probing the extensionless Unix name on
/// Windows would miss every sidecar.
pub fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// The Dima local transport: a Unix socket or a Windows named pipe.
pub fn default_dim_endpoint() -> PathBuf {
    if let Some(endpoint) = std::env::var_os("HIQ_DIM_SOCKET") {
        return PathBuf::from(endpoint);
    }
    #[cfg(windows)]
    {
        PathBuf::from(r"\\.\pipe\hiq-dim")
    }
    #[cfg(not(windows))]
    {
        default_dim_root().join("daemon.sock")
    }
}

/// The private local control channel between the bridge and HIQ's mobile
/// gateway. Unix uses the gateway home's owner-only socket. Windows follows
/// Dima's local transport convention and uses a named pipe; the gateway home
/// argument is ignored there because named pipes are not filesystem paths.
pub fn gateway_control_endpoint(gateway_home: &std::path::Path) -> PathBuf {
    if let Some(endpoint) = std::env::var_os("HIQ_GATEWAY_CONTROL") {
        return PathBuf::from(endpoint);
    }
    #[cfg(windows)]
    {
        let _ = gateway_home;
        PathBuf::from(r"\\.\pipe\hiq-gateway-control")
    }
    #[cfg(not(windows))]
    {
        gateway_home.join("control.sock")
    }
}
