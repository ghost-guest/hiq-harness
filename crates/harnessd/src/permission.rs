//! Access-mode projection shared by the UI, harnessd, and the engine.
//!
//! Orbit already owns the user-facing three-way choice
//! (`apps/orbit/crates/orbit-pi/src/access.rs`) and persists it to
//! `~/.orbit-pi/access.json`. Harnessd used to ignore that file and always send
//! `auto_approve: true`, so choosing Supervised in the UI still let every tool
//! run. This module reads the same file and projects it onto codewhale's
//! `permission_posture` contract:
//!
//! | Orbit            | Engine          | auto_approve |
//! |------------------|-----------------|--------------|
//! | Supervised       | `ask`           | false        |
//! | Auto-accept edits| `accept_edits`  | false        |
//! | Full access      | `full_access`   | true         |
//!
//! Owner decision (2026-11-21): a first launch defaults to Full access, and the
//! UI must show the same thing the backend enforces. Unknown or malformed
//! values still fall back to Supervised — a corrupted preference must never
//! widen access by accident.

use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AccessMode {
    Supervised,
    AutoAcceptEdits,
    #[default]
    FullAccess,
}

impl AccessMode {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Supervised => "supervised",
            Self::AutoAcceptEdits => "auto-accept-edits",
            Self::FullAccess => "full-access",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "full-access" | "full_access" => Self::FullAccess,
            "auto-accept-edits" | "auto_accept_edits" | "accept-edits" | "accept_edits" => {
                Self::AutoAcceptEdits
            }
            _ => Self::Supervised,
        }
    }

    /// The engine's named posture. This is authoritative: codewhale's
    /// `runtime_policy::from_request` gives a named posture precedence over the
    /// legacy `auto_approve` bit.
    pub fn posture(self) -> &'static str {
        match self {
            Self::Supervised => "ask",
            Self::AutoAcceptEdits => "accept_edits",
            Self::FullAccess => "full_access",
        }
    }

    pub fn auto_approve(self) -> bool {
        self == Self::FullAccess
    }

    /// Ask the user before this tool runs in Supervised mode.
    ///
    /// Auto-accept-edits only widens file edits; shell, MCP, and other side
    /// effects still need an answer. Unknown tools are treated as mutating.
    pub fn needs_ui_approval(self, tool: &str) -> bool {
        match self {
            Self::FullAccess => false,
            Self::AutoAcceptEdits => !is_edit_tool(tool),
            Self::Supervised => true,
        }
    }
}

fn is_edit_tool(tool: &str) -> bool {
    matches!(
        tool,
        "apply_patch" | "edit" | "write" | "write_file" | "create_file"
    )
}

/// Current access mode.
///
/// `HIQ_ACCESS_MODE` is for smoke tests and explicit operator overrides.
/// `HIQ_ACCESS_FILE` isolates tests from the user's real preference; production
/// reads the same file Orbit writes.
pub fn current() -> AccessMode {
    if let Ok(value) = std::env::var("HIQ_ACCESS_MODE") {
        if !value.trim().is_empty() {
            return AccessMode::parse(&value);
        }
    }
    let path = access_file();
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return AccessMode::default();
        }
        Err(_) => return AccessMode::Supervised,
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return AccessMode::Supervised;
    };
    match value.get("mode").and_then(Value::as_str) {
        Some(mode) => AccessMode::parse(mode),
        None => AccessMode::Supervised,
    }
}

pub fn access_file() -> PathBuf {
    std::env::var_os("HIQ_ACCESS_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".orbit-pi")
                .join("access.json")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_maps_to_the_engines_named_posture() {
        assert_eq!(AccessMode::Supervised.posture(), "ask");
        assert_eq!(AccessMode::AutoAcceptEdits.posture(), "accept_edits");
        assert_eq!(AccessMode::FullAccess.posture(), "full_access");
        assert!(!AccessMode::Supervised.auto_approve());
        assert!(!AccessMode::AutoAcceptEdits.auto_approve());
        assert!(AccessMode::FullAccess.auto_approve());
    }

    #[test]
    fn first_launch_is_full_access_but_corruption_is_not() {
        assert_eq!(AccessMode::default(), AccessMode::FullAccess);
        assert_eq!(AccessMode::parse("yolo"), AccessMode::Supervised);
    }

    #[test]
    fn unknown_wire_values_fail_closed() {
        assert_eq!(AccessMode::parse("yolo"), AccessMode::Supervised);
        assert_eq!(AccessMode::parse(""), AccessMode::Supervised);
        assert_eq!(AccessMode::parse("full_access"), AccessMode::FullAccess);
        assert_eq!(
            AccessMode::parse("accept-edits"),
            AccessMode::AutoAcceptEdits
        );
    }

    #[test]
    fn auto_accept_edits_only_widens_edits() {
        assert!(AccessMode::Supervised.needs_ui_approval("shell"));
        assert!(!AccessMode::AutoAcceptEdits.needs_ui_approval("apply_patch"));
        assert!(AccessMode::AutoAcceptEdits.needs_ui_approval("shell"));
        assert!(!AccessMode::FullAccess.needs_ui_approval("shell"));
    }
}
