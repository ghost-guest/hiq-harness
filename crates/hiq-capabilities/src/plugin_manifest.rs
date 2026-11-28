//! The HIQ side of a plugin package.
//!
//! Dima owns installation records and `dim-plugin.json`; HIQ owns the stricter
//! delivery contract: official plugins are Rust or Go binaries speaking MCP
//! over stdio. This module is the only place that interprets
//! `hiq-plugin.json`.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const HIQ_MANIFEST: &str = "hiq-plugin.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginRuntime {
    Rust,
    Go,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginProtocol {
    #[serde(rename = "mcp-stdio")]
    McpStdio,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    pub runtime: PluginRuntime,
    pub entry: String,
    pub protocol: PluginProtocol,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Debug, Error)]
pub enum PluginManifestError {
    #[error("插件缺少 {HIQ_MANIFEST}")]
    Missing,
    #[error("{HIQ_MANIFEST} 格式无效：{0}")]
    Invalid(String),
    #[error("插件入口不在插件目录内：{0}")]
    EntryOutside(String),
    #[error("插件入口不存在或不是文件：{0}")]
    EntryMissing(String),
}

impl PluginManifest {
    pub fn read(directory: &Path) -> Result<Self, PluginManifestError> {
        let directory = directory
            .canonicalize()
            .unwrap_or_else(|_| directory.to_path_buf());
        let path = directory.join(HIQ_MANIFEST);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(PluginManifestError::Missing);
            }
            Err(error) => return Err(PluginManifestError::Invalid(error.to_string())),
        };
        let manifest: Self = serde_json::from_str(&text)
            .map_err(|error| PluginManifestError::Invalid(error.to_string()))?;
        manifest.validate(&directory)?;
        Ok(manifest)
    }

    pub fn validate(&self, directory: &Path) -> Result<(), PluginManifestError> {
        if self.name.trim().is_empty() {
            return Err(PluginManifestError::Invalid("name 不能为空".into()));
        }
        if self.version.trim().is_empty() {
            return Err(PluginManifestError::Invalid("version 不能为空".into()));
        }
        let entry = Path::new(&self.entry);
        if entry.is_absolute()
            || entry
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(PluginManifestError::EntryOutside(self.entry.clone()));
        }
        let entry = directory.join(entry);
        let canonical = entry
            .canonicalize()
            .map_err(|_| PluginManifestError::EntryMissing(self.entry.clone()))?;
        if !canonical.starts_with(directory) || !canonical.is_file() {
            return Err(PluginManifestError::EntryMissing(self.entry.clone()));
        }
        if self.tools.iter().any(|tool| tool.trim().is_empty()) {
            return Err(PluginManifestError::Invalid(
                "tools 里不能有空字符串".into(),
            ));
        }
        Ok(())
    }

    /// The executable path, canonicalized under the plugin directory.
    pub fn entry_path(&self, directory: &Path) -> PathBuf {
        directory.join(&self.entry)
    }

    pub fn runtime_label(&self) -> &'static str {
        match self.runtime {
            PluginRuntime::Rust => "rust",
            PluginRuntime::Go => "go",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(manifest: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "hiq-plugin-manifest-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/plugin"), "#!/bin/sh\n").unwrap();
        fs::write(root.join(HIQ_MANIFEST), manifest).unwrap();
        root
    }

    #[test]
    fn accepts_rust_and_go_mcp_stdio_manifests() {
        for runtime in ["rust", "go"] {
            let root = package(&format!(
                r#"{{"name":"x","version":"0.1.0","runtime":"{runtime}","entry":"bin/plugin","protocol":"mcp-stdio","tools":["echo"],"permissions":[]}}"#
            ));
            let manifest = PluginManifest::read(&root).unwrap();
            assert_eq!(manifest.runtime_label(), runtime);
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn rejects_other_runtimes_protocols_and_escaping_entries() {
        let root = package(
            r#"{"name":"x","version":"0.1.0","runtime":"python","entry":"bin/plugin","protocol":"mcp-stdio"}"#,
        );
        assert!(PluginManifest::read(&root).is_err());
        fs::write(
            root.join(HIQ_MANIFEST),
            r#"{"name":"x","version":"0.1.0","runtime":"rust","entry":"../escape","protocol":"mcp-stdio"}"#,
        )
        .unwrap();
        assert!(matches!(
            PluginManifest::read(&root),
            Err(PluginManifestError::EntryOutside(_))
        ));
        fs::write(
            root.join(HIQ_MANIFEST),
            r#"{"name":"x","version":"0.1.0","runtime":"rust","entry":"bin/plugin","protocol":"http"}"#,
        )
        .unwrap();
        assert!(PluginManifest::read(&root).is_err());
        let _ = fs::remove_dir_all(root);
    }
}
