//! Shared process-boundary pieces used by the desktop bridge and HIQ gateway.

use std::path::PathBuf;

pub mod access;
pub mod beacon;
pub mod dim_rpc;
pub mod dim_store;
pub mod mcp_setup;
pub mod session_store;

pub fn default_dim_root() -> PathBuf {
    hiq_capabilities::dim_root()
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
