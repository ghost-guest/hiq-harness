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

/// The platform user home. Windows processes launched from Explorer do not
/// get `HOME`; `USERPROFILE` (or `HOMEDRIVE` + `HOMEPATH`) is the equivalent.
pub fn user_home() -> Option<PathBuf> {
    // Git Bash exports HOME as `/c/Users/name`, which is not a native Windows
    // path. Prefer the profile variables there and keep HOME as the POSIX
    // fallback for macOS/Linux.
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(profile));
    }
    #[cfg(windows)]
    {
        match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
            (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
                return Some(PathBuf::from(drive).join(path));
            }
            _ => {}
        }
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// `~/.hiq` unless a test or a packaged app overrides it.
pub fn hiq_home() -> PathBuf {
    if let Some(path) = std::env::var_os("HIQ_HOME") {
        return PathBuf::from(path);
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("HIQ")
    }
    #[cfg(not(windows))]
    {
        user_home()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".hiq")
    }
}
