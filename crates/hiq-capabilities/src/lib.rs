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

/// Suppress the console Windows attaches to a console child started by a
/// GUI-subsystem process. No-op elsewhere. Every sidecar that launches a
/// console program from the desktop process tree must call this before spawn.
pub fn hide_console(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}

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

/// HIQ's private Dima data root.
///
/// HIQ owns its daemon identity and lifecycle. Sharing Dima.app's root makes
/// the first HIQ request adopt Dima's already-running daemon, and
/// `DIM_USER_AGENT` can then never become `hiq/<version>`.
pub fn dim_root() -> PathBuf {
    if let Some(root) = std::env::var_os("HIQ_DIM_ROOT") {
        return PathBuf::from(root);
    }
    #[cfg(target_os = "macos")]
    {
        user_home()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support/HIQ/dima")
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("HIQ")
            .join("dima")
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                user_home()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".local/state")
            })
            .join("hiq")
            .join("dima")
    }
}

/// HIQ's Dima SQLite database. `HIQ_DIM_DB` remains the test and maintenance
/// override so scanners never need a second path implementation.
pub fn dim_database_path() -> PathBuf {
    if let Some(path) = std::env::var_os("HIQ_DIM_DB") {
        return PathBuf::from(path);
    }
    dim_root().join("runtime").join("dimcode.sqlite")
}
