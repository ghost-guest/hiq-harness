//! Dima-backed plugin management.
//!
//! HIQ does not read Pi's `settings.json` or `mcp.json`. Dima's PluginManager
//! owns installation records, source acquisition, manifests, and runtime
//! state. Orbit talks to it through the same `dima-bridge` process boundary it
//! already uses for MCP:
//!
//! ```text
//! Orbit -> dima-bridge plugin call plugin.list {}
//!       -> Dim App Server plugin.list
//! ```
//!
//! The manifest contract is Dima's `dim-plugin.json`
//! (`crates/dim-app-server/src/plugin_manager/record.rs`). HIQ deliberately
//! exposes only the sources that contract can verify: a local plugin
//! directory, a Git URL, or a plugin Dima ships as optional. Pi's npm package
//! manager and JavaScript extension path are not part of the desktop.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Plugin operations fetch or clone source; leave enough room for a cold Git
/// connection while still bounding a wedged process.
const TIMEOUT: Duration = Duration::from_secs(240);
/// Listing is a local daemon RPC. A cold daemon may need to start, but it must
/// never make opening Settings hang forever.
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const STDERR_CAP: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageScope {
    User,
}

impl PackageScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            PackageScope::User => "Dima",
        }
    }
}

/// The executable shape declared by a plugin candidate. Dima reports content
/// kinds rather than a language; HIQ renders the same vocabulary so the page
/// never invents a runtime the daemon did not report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PackageKind {
    Code,
    Mcp,
    Skills,
    Hooks,
    Ui,
    Mixed,
    Unknown,
}

impl PackageKind {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            PackageKind::Code => "code",
            PackageKind::Mcp => "MCP",
            PackageKind::Skills => "skills",
            PackageKind::Hooks => "hooks",
            PackageKind::Ui => "UI",
            PackageKind::Mixed => "multi",
            PackageKind::Unknown => "plugin",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PluginPackage {
    /// The Dima installation id. Operations use this, not the display source.
    pub(crate) id: String,
    /// Human-readable source retained for the existing card layout.
    pub(crate) source: String,
    pub(crate) name: String,
    pub(crate) scope: PackageScope,
    pub(crate) kind: PackageKind,
    /// `rust` or `go`, read by the bridge from HIQ's stricter
    /// `hiq-plugin.json`. Generic Dima plugins leave this empty.
    pub(crate) runtime: Option<String>,
    /// Dima keeps the canonical directory private to its managed root; an
    /// empty path means the catalog does not expose one.
    pub(crate) install_path: PathBuf,
    pub(crate) installed: bool,
    pub(crate) version: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) status: String,
    pub(crate) can_update: bool,
}

/// Dima's optional update advertisement. Kept separate so the launch check
/// cannot accidentally reintroduce Pi's npm/Git probing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginUpdate {
    pub(crate) source: String,
    pub(crate) name: String,
    pub(crate) current: String,
    pub(crate) latest: String,
}

/// Read Dima's plugin catalog. Only user-installed candidates are returned:
/// built-in service rows are implementation details, not installable plugins.
pub(crate) fn discover(_workspace: &Path) -> (Vec<PluginPackage>, Option<String>) {
    match call("plugin.list", json!({}), LIST_TIMEOUT) {
        Ok(value) => match parse_catalog(&value) {
            Ok(packages) => (packages, None),
            Err(error) => (Vec::new(), Some(error)),
        },
        Err(error) => (Vec::new(), Some(error)),
    }
}

fn parse_catalog(value: &Value) -> Result<Vec<PluginPackage>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| "Dima returned a non-array plugin catalog".to_string())?;
    let mut packages = Vec::new();
    for item in items {
        let Some(use_id) = item.get("use").and_then(Value::as_str) else {
            continue;
        };
        if matches!(use_id, "builtin" | "default") {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(use_id)
            .to_string();
        let mut candidates = item
            .get("candidates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        let candidate = candidates
            .find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(use_id));
        let kinds = candidate
            .and_then(|candidate| candidate.get("kinds"))
            .and_then(Value::as_array)
            .map(|kinds| {
                kinds
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let source_value = candidate.and_then(|candidate| candidate.get("source"));
        let runtime = candidate
            .and_then(|candidate| candidate.get("hiqRuntime"))
            .and_then(Value::as_str)
            .filter(|runtime| matches!(*runtime, "rust" | "go"))
            .map(str::to_string);
        let source = source_value
            .map(render_source)
            .unwrap_or_else(|| use_id.to_string());
        let install_path = source_value
            .and_then(|source| source.get("path"))
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_default();
        // Dima's `plugin.list` exposes an update's target version, never the
        // installed one. HIQ's official package contract requires a local
        // manifest, so read the installed version from that file instead of
        // displaying the update target as if it were what is on disk.
        let can_update = item.get("update").is_some();
        let version = installed_version(&install_path);
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let enabled = !item.get("off").and_then(Value::as_bool).unwrap_or(false) && status != "off";
        packages.push(PluginPackage {
            id: use_id.to_string(),
            source,
            name,
            scope: PackageScope::User,
            kind: kind_of(&kinds),
            runtime,
            install_path,
            installed: true,
            version,
            enabled,
            status,
            can_update,
        });
    }
    packages.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
    });
    Ok(packages)
}

fn installed_version(path: &std::path::Path) -> Option<String> {
    for name in ["hiq-plugin.json", "dim-plugin.json"] {
        let Ok(text) = std::fs::read_to_string(path.join(name)) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(version) = value.get("version").and_then(Value::as_str) {
            let version = version.trim();
            if !version.is_empty() {
                return Some(version.to_string());
            }
        }
    }
    None
}

fn kind_of(kinds: &[String]) -> PackageKind {
    let has = |needle: &str| kinds.iter().any(|kind| kind == needle);
    match kinds.len() {
        0 => PackageKind::Unknown,
        1 if has("code") => PackageKind::Code,
        1 if has("mcp") => PackageKind::Mcp,
        1 if has("skills") => PackageKind::Skills,
        1 if has("hooks") => PackageKind::Hooks,
        1 if has("ui") => PackageKind::Ui,
        _ => PackageKind::Mixed,
    }
}

fn render_source(source: &Value) -> String {
    if let Some(path) = source.get("path").and_then(Value::as_str) {
        return path.to_string();
    }
    if let Some(git) = source.get("git").and_then(Value::as_str) {
        return git.to_string();
    }
    if let Some(optional) = source.get("optional").and_then(Value::as_str) {
        return format!("optional:{optional}");
    }
    source.to_string()
}

/// Install a local directory or Git plugin through Dima.
pub(crate) fn install(source: &str, _project: bool, workspace: &Path) -> Result<String, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err("Plugin source is empty".into());
    }
    if source.starts_with("npm:") {
        return Err(
            "HIQ desktop plugins use Dima's manifest contract; npm/Pi packages are not supported"
                .into(),
        );
    }
    let source_value = if looks_like_git(source) {
        json!({"git": source})
    } else {
        let path = Path::new(source);
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            workspace.join(path)
        };
        let path = path
            .canonicalize()
            .map_err(|error| format!("Plugin directory {}: {error}", path.display()))?;
        if !path.is_dir() {
            return Err(format!(
                "Plugin source {} is not a directory",
                path.display()
            ));
        }
        json!({"path": path})
    };
    let result = call(
        "plugin.install",
        json!({"source": source_value, "enable": true}),
        TIMEOUT,
    )?;
    Ok(result
        .get("name")
        .and_then(Value::as_str)
        .map(|name| format!("Installed {name}"))
        .unwrap_or_else(|| "Plugin installed".into()))
}

fn looks_like_git(source: &str) -> bool {
    source.starts_with("http://")
        || source.starts_with("https://")
        || source.starts_with("ssh://")
        || source.starts_with("git://")
        || source.starts_with("git@")
}

pub(crate) fn remove(id: &str, _project: bool, _workspace: &Path) -> Result<String, String> {
    call("plugin.remove", json!({"id": id}), TIMEOUT)?;
    Ok(format!("Removed {id}"))
}

pub(crate) fn update(id: &str, _workspace: &Path) -> Result<String, String> {
    call("plugin.update", json!({"id": id}), TIMEOUT)?;
    Ok(format!("Updated {id}"))
}

pub(crate) fn set_enabled(name: &str, enabled: bool) -> Result<String, String> {
    let method = if enabled {
        "plugin.enable"
    } else {
        "plugin.disable"
    };
    call(method, json!({"name": name}), TIMEOUT)?;
    Ok(if enabled {
        format!("Enabled {name}")
    } else {
        format!("Disabled {name}")
    })
}

/// Dima exposes update advertisements in `plugin.list`; HIQ must not perform
/// Pi-style registry probes. The launch check therefore has no source to
/// inspect and reports no separate prompt.
pub(crate) fn find_updates(
    _workspace: &Path,
    _skipped: &HashMap<String, String>,
) -> Vec<PluginUpdate> {
    Vec::new()
}

pub(crate) fn load_skipped_updates() -> HashMap<String, String> {
    HashMap::new()
}

pub(crate) fn save_skipped_updates(_skipped: &HashMap<String, String>) -> Result<(), String> {
    Ok(())
}

fn call(method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    let binary = orbit_rpc::pi_binary();
    let mut command = Command::new(&binary);
    command
        .args(["plugin", "call", method, &params.to_string()])
        .env(
            "PATH",
            orbit_rpc::augmented_path(Path::new(&binary).parent()),
        )
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    orbit_rpc::hide_console(&mut command);

    let mut child = command
        .spawn()
        .map_err(|error| format!("Start Dima plugin bridge {binary}: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Dima plugin bridge stdout unavailable".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Dima plugin bridge stderr unavailable".to_string())?;
    let out_handle = std::thread::spawn(move || read_capped(stdout));
    let err_handle = std::thread::spawn(move || read_capped(stderr));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Dima plugin RPC {method} timed out"));
            }
            Err(error) => return Err(format!("Dima plugin bridge wait failed: {error}")),
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    if !status.success() {
        return Err(first_line(&stderr));
    }
    let envelope: Value = serde_json::from_str(stdout.trim())
        .map_err(|error| format!("Dima plugin bridge returned invalid JSON: {error}"))?;
    if envelope.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(envelope.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(envelope
            .get("error")
            .and_then(Value::as_str)
            .filter(|error| !error.is_empty())
            .unwrap_or("Dima plugin RPC failed")
            .to_string())
    }
}

fn read_capped(mut reader: impl Read) -> String {
    let mut buffer = Vec::new();
    let _ = reader.read_to_end(&mut buffer);
    if buffer.len() > STDERR_CAP {
        buffer.drain(..buffer.len() - STDERR_CAP);
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_item() -> Value {
        json!({
            "name": "hiq-review",
            "use": "hiq-review",
            "off": false,
            "status": "running",
            "candidates": [{
                "id": "hiq-review",
                "kinds": ["mcp", "hooks"],
                "hiqRuntime": "rust",
                "source": {"path": "/tmp/hiq-review"}
            }],
            "update": {"version": "1.2.3"}
        })
    }

    #[test]
    fn catalog_skips_dima_builtins() {
        let parsed = parse_catalog(&json!([
            {"name": "Loop", "use": "builtin", "candidates": [{"id": "builtin"}]},
            catalog_item()
        ]))
        .unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "hiq-review");
        assert_eq!(parsed[0].source, "/tmp/hiq-review");
        assert_eq!(parsed[0].kind, PackageKind::Mixed);
        assert_eq!(parsed[0].runtime.as_deref(), Some("rust"));
        assert!(parsed[0].enabled);
        assert!(parsed[0].can_update);
    }

    #[test]
    fn disabled_candidate_is_reported_as_disabled() {
        let mut item = catalog_item();
        item["off"] = json!(true);
        let parsed = parse_catalog(&json!([item])).unwrap();
        assert!(!parsed[0].enabled);
    }

    #[test]
    fn npm_sources_are_explicitly_refused() {
        let error = install("npm:foo", false, Path::new("/tmp")).unwrap_err();
        assert!(error.contains("npm/Pi packages are not supported"));
    }
}
