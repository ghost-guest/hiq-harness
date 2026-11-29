//! Per-session HIQ MCP registration.
//!
//! HIQ used to register `hiq-memory` and `hiq-tools` as project MCP entries.
//! That cannot express a role's tool boundary: Dima's `session.create.tools`
//! narrows built-in tools, but MCP sources are mounted outside that filter.
//! Project entries are also shared by every session in a workspace.
//!
//! Dima's `session.mcp_temporary` binds servers to one session (see
//! `crates/dim-app-server/src/mcp/temporary.rs`; lease 30 s, `renew` extends).
//! HIQ therefore:
//! 1. disables the legacy project entries so they cannot leak into new sessions;
//! 2. attaches the sidecars to the session with `HIQ_PROJECT_ROOT`,
//!    `HIQ_PERSONA_ID` and `HIQ_TOOL_ALLOW` in their environment;
//! 3. renews the lease while the bridge/gateway owns the session.
//!
//! The HIQ sidecars apply `HIQ_TOOL_ALLOW` with rmcp's `disable_route`, so a
//! tool a role excludes is absent from `tools/list` and rejected by
//! `tools/call`. XERJ's upstream MCP server does not implement HIQ's role
//! filter, so a restricted role only gets the whole XERJ server when it names
//! at least one `xerj_*` tool; otherwise the server is not mounted at all.

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::task::JoinHandle;

use crate::{beacon, dim_rpc::DimClient, executable_name};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpBinding {
    pub session_id: String,
    pub binding_id: String,
}

const SERVERS: [(&str, &str, &str, &str); 4] = [
    (
        "hiq-memory",
        "hiq-memory-mcp",
        "HIQ_MEMORY",
        "HIQ_MEMORY_MCP",
    ),
    ("hiq-tools", "hiq-tools-mcp", "HIQ_TOOLS", "HIQ_TOOLS_MCP"),
    ("hiq-xerj", "hiq-xerj", "HIQ_XERJ", "HIQ_XERJ_LAUNCHER"),
    ("hiq-beacon", "hiq-beacon", "HIQ_BEACON", "HIQ_BEACON"),
];

/// Remove the legacy project entries from the session's view.
///
/// Older HIQ builds wrote `hiq-memory` / `hiq-tools` into the project
/// `.mcp.json`. Leaving them enabled would give every new session the full tool
/// surface in addition to the filtered temporary binding.
pub async fn disable_legacy_project_entries(dim: &DimClient, cwd: &Path) -> Result<()> {
    let cwd_text = canonical(cwd);
    for (id, ..) in SERVERS {
        let catalog = dim.rpc("mcp.catalog", json!({"cwd": cwd_text})).await?;
        if !project_mcp_enabled(&catalog, id) {
            continue;
        }
        let Some(revision) = project_revision(&catalog) else {
            continue;
        };
        if let Err(error) = dim
            .rpc(
                "mcp.set_enabled",
                json!({
                    "cwd": cwd_text,
                    "id": id,
                    "source": "project",
                    "expectedVersion": revision,
                    "enabled": false,
                }),
            )
            .await
        {
            eprintln!("[hiq-mcp] could not disable legacy {id}: {error:#}");
        }
    }
    Ok(())
}

/// Attach the HIQ sidecars to one session.
///
/// A missing sidecar is skipped so a damaged package cannot make the desktop
/// session unusable. The returned binding must be renewed; use
/// [`spawn_renewal`] and [`detach`].
pub async fn attach(
    dim: &DimClient,
    session_id: &str,
    cwd: &Path,
    persona_id: Option<&str>,
    allowed_tools: Option<&[String]>,
) -> Result<Option<McpBinding>> {
    // A bridge restart re-attaches the same Dima session. Dima's lease may
    // still be alive; renewing it is cheaper and avoids mounting a second copy
    // of every tool for the remainder of the old lease.
    if let Some(binding) = load_binding(session_id) {
        let alive = dim
            .rpc(
                "session.mcp_temporary.renew",
                json!({
                    "sessionId": binding.session_id,
                    "bindingId": binding.binding_id,
                }),
            )
            .await
            .is_ok();
        if alive {
            return Ok(Some(binding));
        }
    }
    let executable_dir = env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("HIQ executable has no parent directory"))?;
    let mut servers = serde_json::Map::new();
    for (id, binary, toggle, override_env) in SERVERS {
        if env::var(toggle).is_ok_and(|value| value == "off") {
            continue;
        }
        if id == "hiq-xerj" && !xerj_allowed_for_tools(allowed_tools) {
            continue;
        }
        if id == "hiq-beacon" && !beacon_allowed_for_tools(allowed_tools) {
            continue;
        }
        if id == "hiq-xerj" && discover_sidecar(&executable_dir, "xerj", "HIQ_XERJ_BIN").is_none() {
            eprintln!("[hiq-mcp] xerj not found; hiq-xerj tools disabled");
            continue;
        }
        let Some(executable) = discover_sidecar(&executable_dir, binary, override_env) else {
            eprintln!("[hiq-mcp] {binary} not found; {id} tools disabled");
            continue;
        };
        let mut environment = BTreeMap::new();
        environment.insert("HIQ_PROJECT_ROOT".to_string(), canonical(cwd));
        // The tools sidecar uses this to give every HIQ conversation its own
        // agent-desktop session. Without it, all conversations share one
        // session namespace and the presentation cursor from one thread can
        // disappear under another thread's actions.
        environment.insert("HIQ_SESSION_ID".to_string(), session_id.to_string());
        if let Some(persona_id) = persona_id {
            environment.insert("HIQ_PERSONA_ID".to_string(), persona_id.to_string());
        }
        if let Some(allowed) = allowed_tools {
            // Present but empty means "no HIQ tools"; absent means "all".
            environment.insert("HIQ_TOOL_ALLOW".to_string(), allowed.join(","));
        }
        if id == "hiq-xerj" {
            // The launcher needs the upstream binary and a stable data dir.
            // Both are explicit so a packaged app never depends on the user's
            // shell PATH or on the current working directory.
            if let Some(xerj) = discover_sidecar(&executable_dir, "xerj", "HIQ_XERJ_BIN") {
                environment.insert(
                    "HIQ_XERJ_BIN".to_string(),
                    xerj.to_string_lossy().into_owned(),
                );
            }
            let data_dir = env::var_os("HIQ_DIM_ROOT")
                .map(PathBuf::from)
                .and_then(|root| root.parent().map(Path::to_path_buf))
                .unwrap_or_else(hiq_capabilities::hiq_home)
                .join("xerj");
            environment.insert(
                "HIQ_XERJ_DATA_DIR".to_string(),
                data_dir.to_string_lossy().into_owned(),
            );
        }
        if id == "hiq-beacon" {
            if let Some(upstream) = discover_sidecar(&executable_dir, "beacon", "HIQ_BEACON_BIN") {
                environment.insert(
                    "HIQ_BEACON_BIN".to_string(),
                    upstream.to_string_lossy().into_owned(),
                );
            }
            if let Some(hooks) =
                discover_sidecar(&executable_dir, "beacon-hooks", "HIQ_BEACON_HOOKS")
            {
                environment.insert(
                    "HIQ_BEACON_HOOKS".to_string(),
                    hooks.to_string_lossy().into_owned(),
                );
            }
            environment.insert(
                "HIQ_BEACON_HOME".to_string(),
                beacon::beacon_home().to_string_lossy().into_owned(),
            );
            environment.insert(
                "HIQ_BEACON_LOG".to_string(),
                beacon::log_path().to_string_lossy().into_owned(),
            );
        }
        servers.insert(
            id.to_string(),
            json!({
                "type": "stdio",
                "command": executable,
                "args": [],
                "env": environment,
            }),
        );
    }
    if servers.is_empty() {
        return Ok(None);
    }
    let binding_id = uuid::Uuid::new_v4().to_string();
    dim.rpc(
        "session.mcp_temporary.attach",
        json!({
            "sessionId": session_id,
            "bindingId": binding_id,
            "servers": servers,
        }),
    )
    .await?;
    let binding = McpBinding {
        session_id: session_id.to_string(),
        binding_id,
    };
    save_binding(&binding);
    Ok(Some(binding))
}

/// Dima's temporary binding has a 30 s lease. Renew at 20 s, matching the
/// upstream `LEASE` constant in `mcp/temporary.rs`; a slower cadence would let
/// a long model turn lose its tools mid-call.
pub fn spawn_renewal(dim: DimClient, binding: McpBinding) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            let renewed = dim
                .rpc(
                    "session.mcp_temporary.renew",
                    json!({
                        "sessionId": binding.session_id,
                        "bindingId": binding.binding_id,
                    }),
                )
                .await;
            if renewed.is_err() {
                break;
            }
        }
    })
}

pub async fn detach(dim: &DimClient, binding: &McpBinding) {
    let _ = dim
        .rpc(
            "session.mcp_temporary.detach",
            json!({
                "sessionId": binding.session_id,
                "bindingId": binding.binding_id,
            }),
        )
        .await;
    let _ = fs::remove_file(binding_path(&binding.session_id));
}

fn binding_dir() -> PathBuf {
    hiq_capabilities::hiq_home().join("mcp-bindings")
}

fn binding_path(session_id: &str) -> PathBuf {
    // Session ids are UUIDs from Dima; reject anything that could escape the
    // directory even if a caller hand-crafts the id.
    let safe = session_id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-');
    let name = if safe { session_id } else { "invalid" };
    binding_dir().join(format!("{name}.json"))
}

fn load_binding(session_id: &str) -> Option<McpBinding> {
    let text = fs::read_to_string(binding_path(session_id)).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_binding(binding: &McpBinding) {
    let path = binding_path(&binding.session_id);
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(binding) else {
        return;
    };
    let temporary = path.with_extension("json.tmp");
    if fs::write(&temporary, text).is_ok() {
        let _ = fs::rename(temporary, path);
    }
}

fn canonical(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn project_mcp_entry<'a>(catalog: &'a Value, id: &str) -> Option<&'a Value> {
    catalog
        .get("servers")
        .and_then(Value::as_array)?
        .iter()
        .find(|server| {
            server.get("id").and_then(Value::as_str) == Some(id)
                && server.get("source").and_then(Value::as_str) == Some("project")
        })
}

fn project_mcp_enabled(catalog: &Value, id: &str) -> bool {
    project_mcp_entry(catalog, id)
        .and_then(|server| server.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn project_revision(catalog: &Value) -> Option<&str> {
    catalog.get("projectRevision").and_then(Value::as_str)
}

fn discover_sidecar(executable_dir: &Path, binary_name: &str, env_name: &str) -> Option<PathBuf> {
    if let Some(bin) = env::var_os(env_name).map(PathBuf::from) {
        return bin.is_file().then_some(bin);
    }
    let name = executable_name(binary_name);
    for candidate in [
        executable_dir.join(&name),
        executable_dir.join("../Resources/bin").join(&name),
        executable_dir.join("../../Resources/bin").join(&name),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|dir| dir.join(&name))
            .find(|path| path.is_file())
    })
}

/// XERJ is one upstream MCP server with 25 tools; it cannot enforce a
/// per-tool HIQ allowlist. A role without any `xerj_*` permission must not see
/// it, otherwise `xerj_autoindex_remove` and other write tools would bypass the
/// role boundary. Roles that do opt in accept the upstream server's full
/// surface until XERJ exposes per-tool filtering.
fn xerj_allowed_for_tools(allowed_tools: Option<&[String]>) -> bool {
    allowed_tools.is_none_or(|tools| tools.iter().any(|tool| tool.trim().starts_with("xerj_")))
}

/// Beacon's upstream MCP server has no per-tool filter environment. Mount it
/// only when the role names a Beacon tool, so a restricted role without memory
/// access cannot discover the server at all. A role that opts in receives
/// the upstream server's full surface, including Intel, until Beacon exposes
/// per-tool filtering.
fn beacon_allowed_for_tools(allowed_tools: Option<&[String]>) -> bool {
    const BEACON_TOOLS: [&str; 11] = [
        "search_activity",
        "summarize_activity",
        "get_activity_event",
        "list_activity_filters",
        "search_memory",
        "get_memory",
        "get_memory_context",
        "intel_lookup",
        "intel_get_artifact",
        "intel_check",
        "intel_check_installed",
    ];
    allowed_tools.is_none_or(|tools| {
        tools.iter().any(|tool| {
            let tool = tool.trim();
            let tool = ["mcp__beacon__", "mcp_hiq_beacon_", "mcp_beacon_"]
                .iter()
                .find_map(|prefix| tool.strip_prefix(prefix))
                .unwrap_or(tool);
            tool.starts_with("beacon_") || BEACON_TOOLS.contains(&tool)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_entry_must_exist_and_be_enabled() {
        let disabled = json!({
            "projectRevision": "r1",
            "servers": [{
                "id": "hiq-memory",
                "source": "project",
                "enabled": false
            }]
        });
        assert!(project_mcp_entry(&disabled, "hiq-memory").is_some());
        assert!(!project_mcp_enabled(&disabled, "hiq-memory"));

        let enabled = json!({
            "projectRevision": "r2",
            "servers": [{
                "id": "hiq-memory",
                "source": "project",
                "enabled": true
            }]
        });
        assert!(project_mcp_enabled(&enabled, "hiq-memory"));
        assert_eq!(project_revision(&enabled), Some("r2"));
    }

    #[test]
    fn another_scope_with_the_same_id_does_not_count_as_registered() {
        let catalog = json!({
            "projectRevision": "r1",
            "servers": [{
                "id": "hiq-memory",
                "source": "user",
                "enabled": true
            }]
        });
        assert!(project_mcp_entry(&catalog, "hiq-memory").is_none());
        assert!(!project_mcp_enabled(&catalog, "hiq-memory"));
    }

    #[test]
    fn xerj_is_only_mounted_when_the_role_opts_in() {
        assert!(xerj_allowed_for_tools(None));
        assert!(!xerj_allowed_for_tools(Some(&[])));
        assert!(!xerj_allowed_for_tools(Some(&[
            "desktop_snapshot".to_string(),
            "memory_search".to_string(),
        ])));
        assert!(xerj_allowed_for_tools(Some(&[
            "desktop_snapshot".to_string(),
            "xerj_search".to_string(),
        ])));
    }

    #[test]
    fn beacon_is_only_mounted_when_the_role_opts_in() {
        assert!(beacon_allowed_for_tools(None));
        assert!(!beacon_allowed_for_tools(Some(&[])));
        assert!(!beacon_allowed_for_tools(Some(&[
            "desktop_snapshot".to_string(),
            "memory_search".to_string(),
        ])));
        assert!(beacon_allowed_for_tools(Some(&[
            "desktop_snapshot".to_string(),
            "get_memory_context".to_string(),
        ])));
        assert!(beacon_allowed_for_tools(Some(&[
            "beacon_memory_search".to_string(),
        ])));
        assert!(beacon_allowed_for_tools(Some(&[
            "mcp__beacon__get_memory_context".to_string(),
        ])));
        assert!(beacon_allowed_for_tools(Some(&[
            "mcp_hiq_beacon_get_memory_context".to_string(),
        ])));
        assert!(beacon_allowed_for_tools(Some(&[
            "mcp_beacon_intel_lookup".to_string(),
        ])));
    }
}
