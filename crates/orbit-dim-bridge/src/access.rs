//! Orbit's access switch mapped onto Dima's permission presets.
//!
//! Orbit owns the user-facing three-mode switch and persists it in
//! `~/.orbit-pi/access.json`. Dima owns enforcement. Keeping the mapping in the
//! shared library means the desktop bridge and the mobile gateway cannot drift:
//! a phone-created session must start with the same policy as a desktop one.
//!
//! Dima has no "ask before every workspace edit" preset. The closest verified
//! mapping is therefore:
//!
//! - `supervised` / `auto-accept-edits` -> `workspace-write`
//! - `full-access` -> `full-access`

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

pub const ACCESS_FILE_ENV: &str = "HIQ_ACCESS_FILE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    Supervised,
    AutoAcceptEdits,
    FullAccess,
}

impl AccessMode {
    pub fn from_wire(value: &str) -> Self {
        match value {
            "full-access" => Self::FullAccess,
            "auto-accept-edits" => Self::AutoAcceptEdits,
            _ => Self::Supervised,
        }
    }

    pub fn dim_preset(self) -> &'static str {
        match self {
            Self::Supervised | Self::AutoAcceptEdits => "workspace-write",
            Self::FullAccess => "full-access",
        }
    }

    pub fn default_path() -> PathBuf {
        env::var_os(ACCESS_FILE_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".orbit-pi")
                    .join("access.json")
            })
    }

    pub fn load() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::Supervised;
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            return Self::Supervised;
        };
        value
            .get("mode")
            .and_then(Value::as_str)
            .map(Self::from_wire)
            .unwrap_or(Self::Supervised)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn access_file(mode: Option<&str>) -> (PathBuf, PathBuf) {
        let directory = env::temp_dir().join(format!(
            "hiq-access-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&directory).expect("create test directory");
        let path = directory.join("access.json");
        if let Some(mode) = mode {
            fs::write(&path, json!({"mode": mode}).to_string()).expect("write access file");
        }
        (path, directory)
    }

    #[test]
    fn missing_or_malformed_access_file_uses_the_strict_default() {
        let (path, directory) = access_file(None);
        assert_eq!(AccessMode::load_from(&path), AccessMode::Supervised);
        fs::write(&path, "not-json").expect("write malformed access file");
        assert_eq!(AccessMode::load_from(&path), AccessMode::Supervised);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn each_orbit_mode_maps_to_the_documented_dima_preset() {
        let (path, directory) = access_file(Some("full-access"));
        assert_eq!(AccessMode::load_from(&path).dim_preset(), "full-access");
        fs::write(&path, json!({"mode": "auto-accept-edits"}).to_string()).unwrap();
        assert_eq!(AccessMode::load_from(&path).dim_preset(), "workspace-write");
        fs::write(&path, json!({"mode": "supervised"}).to_string()).unwrap();
        assert_eq!(AccessMode::load_from(&path).dim_preset(), "workspace-write");
        let _ = fs::remove_dir_all(directory);
    }
}
