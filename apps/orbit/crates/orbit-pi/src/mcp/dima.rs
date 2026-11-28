//! Dima's MCP management backend.
//!
//! Orbit no longer reads or writes Pi's `mcp.json`. Dima owns configuration,
//! connection lifecycles, OAuth credentials, and tool discovery; Orbit calls
//! the bridge's `mcp` compatibility CLI because it already owns the daemon
//! socket and model runtime environment.
//!
//! The views below deliberately keep Dima's redaction contract: argument
//! values, environment/header values, bearer tokens, and a remote URL's path
//! and query never reach the desktop process. Edits therefore use Dima's
//! sparse patch RPC rather than rebuilding a configuration from the view.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::manager::McpProbeServer;
use super::{
    McpDimaInfo, McpError, McpOAuth, McpScope, McpServer, McpServerDef, McpServerStatus,
    McpTransport, MASK,
};

/// A probe can include several 45-second `mcp.inspect` calls, all run in
/// parallel inside the bridge. The CLI ceiling leaves room for daemon start
/// (up to 90s on a cold machine) plus one inspection wave.
const CLI_TIMEOUT: Duration = Duration::from_secs(150);
const STDERR_CAP: usize = 8 * 1024;

pub(super) struct DimaProbe {
    pub(super) servers: Vec<McpServer>,
    pub(super) runtime: Vec<McpProbeServer>,
    pub(super) errors: Vec<String>,
}

pub(super) fn probe(workspace: &Path) -> Result<DimaProbe, McpError> {
    let cwd = workspace.to_string_lossy().into_owned();
    let result = run_json(workspace, &["mcp", "probe", &cwd])?;
    parse_probe(&result)
}

pub(super) fn save(
    workspace: &Path,
    id: &str,
    source: McpScope,
    expected_version: &str,
    configuration: Value,
) -> Result<(), McpError> {
    let params = scoped_params(
        workspace,
        id,
        source,
        json!({
            "expectedVersion": expected_version,
            "configuration": configuration,
        }),
    );
    rpc(workspace, "mcp.save", params).map(|_| ())
}

pub(super) fn update(
    workspace: &Path,
    id: &str,
    source: McpScope,
    expected_version: &str,
    patch: Value,
) -> Result<(), McpError> {
    let params = scoped_params(
        workspace,
        id,
        source,
        json!({
            "expectedVersion": expected_version,
            "patch": patch,
        }),
    );
    rpc(workspace, "mcp.update", params).map(|_| ())
}

pub(super) fn remove(
    workspace: &Path,
    id: &str,
    source: McpScope,
    expected_version: &str,
) -> Result<(), McpError> {
    let params = scoped_params(
        workspace,
        id,
        source,
        json!({
            "expectedVersion": expected_version,
        }),
    );
    rpc(workspace, "mcp.remove", params).map(|_| ())
}

pub(super) fn set_enabled(
    workspace: &Path,
    id: &str,
    source: McpScope,
    expected_version: &str,
    enabled: bool,
) -> Result<(), McpError> {
    let params = scoped_params(
        workspace,
        id,
        source,
        json!({
            "expectedVersion": expected_version,
            "enabled": enabled,
        }),
    );
    rpc(workspace, "mcp.set_enabled", params).map(|_| ())
}

pub(super) fn move_scope(
    workspace: &Path,
    id: &str,
    from: McpScope,
    to: McpScope,
    expected_from: &str,
    expected_to: &str,
) -> Result<(), McpError> {
    if !from.is_writable() || !to.is_writable() || from == to {
        return Err(McpError::InvalidConfiguration(
            "MCP scope move requires one writable source and one destination".into(),
        ));
    }
    let mut params = json!({
        "id": id,
        "from": from.api_str(),
        "to": to.api_str(),
        "expectedFromVersion": expected_from,
        "expectedToVersion": expected_to,
    });
    params["cwd"] = Value::String(workspace.to_string_lossy().into_owned());
    rpc(workspace, "mcp.move", params).map(|_| ())
}

pub(super) fn disconnect(workspace: &Path, id: &str, source: McpScope) -> Result<(), McpError> {
    rpc(
        workspace,
        "mcp.disconnect",
        scoped_params(workspace, id, source, json!({})),
    )
    .map(|_| ())
}

pub(crate) fn auth_start(workspace: &Path, id: &str, source: McpScope) -> Result<Value, McpError> {
    rpc(
        workspace,
        "mcp.auth.start",
        scoped_params(workspace, id, source, json!({})),
    )
}

pub(crate) fn auth_cancel(workspace: &Path, attempt_id: &str) -> Result<(), McpError> {
    rpc(
        workspace,
        "mcp.auth.cancel",
        json!({"attemptId": attempt_id}),
    )
    .map(|_| ())
}

pub(crate) fn auth_complete(
    workspace: &Path,
    attempt_id: &str,
    callback_url: &str,
) -> Result<(), McpError> {
    rpc(
        workspace,
        "mcp.auth.complete",
        json!({"attemptId": attempt_id, "callbackUrl": callback_url}),
    )
    .map(|_| ())
}

pub(crate) fn auth_logout(workspace: &Path, id: &str, source: McpScope) -> Result<(), McpError> {
    rpc(
        workspace,
        "mcp.auth.logout",
        scoped_params(workspace, id, source, json!({})),
    )
    .map(|_| ())
}

pub(super) fn revision(workspace: &Path, scope: McpScope) -> Result<String, McpError> {
    let cwd = workspace.to_string_lossy().into_owned();
    let catalog = run_json(workspace, &["mcp", "catalog", &cwd])?;
    catalog
        .get(match scope {
            McpScope::Global => "userRevision",
            McpScope::Project => "projectRevision",
            McpScope::Plugin => "userRevision",
        })
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| McpError::ConfigurationSyncFailed("Dima returned no MCP revision".into()))
}

/// Import the legacy Pi `mcp.json` files once. Dima owns the decision to
/// skip (marker exists, or Dima already has servers); Orbit only surfaces
/// the result.
pub(crate) fn import_pi(workspace: &Path) -> Result<Value, McpError> {
    let cwd = workspace.to_string_lossy().into_owned();
    run_json(workspace, &["mcp", "import-pi", &cwd])
}

fn rpc(workspace: &Path, method: &str, params: Value) -> Result<Value, McpError> {
    run_json(workspace, &["mcp", "rpc", method, &params.to_string()])
}

fn scoped_params(workspace: &Path, id: &str, source: McpScope, extra: Value) -> Value {
    let mut params = json!({
        "cwd": workspace.to_string_lossy(),
        "id": id,
        "source": source.api_str(),
    });
    if let (Some(object), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            object.insert(key.clone(), value.clone());
        }
    }
    params
}

fn run_json(workspace: &Path, args: &[&str]) -> Result<Value, McpError> {
    let binary = orbit_rpc::pi_binary();
    let mut command = Command::new(&binary);
    command
        .args(args)
        .current_dir(workspace)
        .env(
            "PATH",
            orbit_rpc::augmented_path(Path::new(&binary).parent()),
        )
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    orbit_rpc::hide_console(&mut command);

    let mut child = command.spawn().map_err(|error| {
        McpError::ProcessStartFailed(format!("start Dima MCP bridge {binary}: {error}"))
    })?;
    let deadline = Instant::now() + CLI_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(McpError::Timeout(
                    "Dima MCP bridge did not answer in time".into(),
                ));
            }
            Err(error) => {
                let _ = child.kill();
                return Err(McpError::ConnectionFailed(format!(
                    "wait for Dima MCP bridge: {error}"
                )));
            }
        }
    }
    let output = child.wait_with_output().map_err(|error| {
        McpError::ConnectionFailed(format!("read Dima MCP bridge output: {error}"))
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let envelope: Value = serde_json::from_str(stdout.trim()).map_err(|error| {
        let detail = stderr.trim();
        let detail = if detail.is_empty() {
            truncate(&stdout, 400)
        } else {
            truncate(detail, 400)
        };
        McpError::ConfigurationSyncFailed(format!(
            "Dima MCP bridge returned invalid JSON: {error}: {detail}"
        ))
    })?;
    if envelope.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(envelope.get("result").cloned().unwrap_or(Value::Null));
    }
    let error = envelope
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            let stderr = stderr.trim();
            (!stderr.is_empty()).then(|| truncate(stderr, 400))
        })
        .unwrap_or_else(|| "Dima MCP bridge failed".into());
    Err(McpError::ConfigurationSyncFailed(error))
}

fn parse_probe(result: &Value) -> Result<DimaProbe, McpError> {
    let catalog = result
        .get("catalog")
        .and_then(Value::as_object)
        .ok_or_else(|| McpError::ConfigurationSyncFailed("Dima probe has no catalog".into()))?;
    let configurations = result
        .get("configurations")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let inspections = result
        .get("inspections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let mut errors = Vec::new();
    for application in ["userApplication", "pluginApplication", "projectApplication"] {
        let Some(state) = catalog.get(application).and_then(Value::as_object) else {
            continue;
        };
        for field in ["error", "cleanupError"] {
            if let Some(error) = state.get(field).and_then(Value::as_str) {
                errors.push(error.to_string());
            }
        }
    }
    if let Some(invalid) = catalog.get("invalid").and_then(Value::as_array) {
        for entry in invalid {
            let id = entry.get("id").and_then(Value::as_str).unwrap_or("?");
            let source = entry.get("source").and_then(Value::as_str).unwrap_or("?");
            let error = entry
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("invalid MCP entry");
            errors.push(format!("{source}:{id}: {error}"));
        }
    }
    if let Some(probe_errors) = result.get("errors").and_then(Value::as_array) {
        for error in probe_errors {
            let key = error
                .get("key")
                .and_then(Value::as_str)
                .or_else(|| error.get("id").and_then(Value::as_str))
                .unwrap_or("mcp");
            let detail = error
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("MCP probe failed");
            errors.push(format!("{key}: {detail}"));
        }
    }

    let mut servers = Vec::new();
    let mut runtime = Vec::new();
    let Some(entries) = catalog.get("servers").and_then(Value::as_array) else {
        return Ok(DimaProbe {
            servers,
            runtime,
            errors,
        });
    };
    for entry in entries {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(scope) = entry
            .get("source")
            .and_then(Value::as_str)
            .and_then(McpScope::from_api)
        else {
            continue;
        };
        let key = format!("{}|{id}", scope.api_str());
        let configuration = configurations.get(&key).cloned().unwrap_or(Value::Null);
        let inspection = inspections.get(&key).cloned();
        let (server, probe) = parse_entry(entry, &configuration, inspection.as_ref())?;
        servers.push(server);
        runtime.push(probe);
    }
    Ok(DimaProbe {
        servers,
        runtime,
        errors,
    })
}

fn parse_entry(
    entry: &Value,
    configuration: &Value,
    inspection: Option<&Value>,
) -> Result<(McpServer, McpProbeServer), McpError> {
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::ConfigurationSyncFailed("MCP entry has no id".into()))?
        .to_string();
    let scope = entry
        .get("source")
        .and_then(Value::as_str)
        .and_then(McpScope::from_api)
        .ok_or_else(|| McpError::ConfigurationSyncFailed("MCP entry has no source".into()))?;
    let enabled = entry
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let api_transport = entry
        .get("transport")
        .and_then(Value::as_str)
        .unwrap_or("stdio")
        .to_string();
    let auth_required = entry
        .get("auth")
        .and_then(|auth| auth.get("status"))
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "required" | "expired"));
    let revision = configuration
        .get("revision")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let secrets_in_user_scope = configuration
        .get("secretsInUserScope")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let view = configuration
        .get("configuration")
        .filter(|view| view.is_object())
        .unwrap_or(&Value::Null);

    let mut info = McpDimaInfo {
        revision,
        api_transport: api_transport.clone(),
        secrets_in_user_scope,
        ..McpDimaInfo::default()
    };
    let transport = if api_transport == "stdio" {
        let command = view
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let args_count = view.get("argsCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        let cwd = view.get("cwd").and_then(Value::as_str).map(str::to_owned);
        let env_names = string_array(view.get("envNames"));
        let env = env_names
            .iter()
            .map(|name| (name.clone(), MASK.to_string()))
            .collect();
        info.args_count = args_count;
        info.env_names = env_names;
        McpTransport::Stdio {
            command,
            args: Vec::new(),
            env,
            cwd,
        }
    } else {
        let endpoint = view
            .get("endpoint")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let header_names = string_array(view.get("headerNames"));
        let headers = header_names
            .iter()
            .map(|name| (name.clone(), MASK.to_string()))
            .collect();
        info.header_names = header_names;
        info.auth_configured = view
            .get("authConfigured")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        info.oauth_configured = view
            .get("oauthConfigured")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        McpTransport::StreamableHttp {
            url: endpoint,
            headers,
        }
    };
    let oauth = if info.oauth_configured {
        view.get("oauth")
            .and_then(Value::as_object)
            .map(|oauth| McpOAuth {
                client_id: oauth
                    .get("clientId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                client_secret: None,
                callback_port: oauth.get("callbackPort").and_then(Value::as_u64),
                callback_url: None,
                scope: oauth
                    .get("scopes")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
    } else {
        None
    };
    let timeout = view.get("timeout").and_then(Value::as_u64);
    let server = McpServer {
        name: id.clone(),
        scope,
        source: PathBuf::from(format!("dima://{}", scope.api_str())),
        description: None,
        def: McpServerDef {
            transport,
            exposure: Default::default(),
            tool_exposure: BTreeMap::new(),
            enabled,
            timeout,
            oauth,
        },
        dima: Some(info),
    };

    let mut tools = BTreeSet::new();
    let mut status = if enabled {
        McpServerStatus::Unknown
    } else {
        McpServerStatus::Disabled
    };
    let mut error = None;
    if let Some(inspection) = inspection {
        let connections = inspection
            .get("connections")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut connected = false;
        let mut connecting = false;
        let mut disconnected = false;
        let mut needs_auth = auth_required;
        let mut failed = false;
        for connection in &connections {
            let state = connection.get("state").unwrap_or(&Value::Null);
            let state = state.get("status").and_then(Value::as_str).unwrap_or("");
            match state {
                "connected" => connected = true,
                "connecting" => connecting = true,
                "auth_required" | "authRequired" => needs_auth = true,
                "failed" => failed = true,
                "closed" | "disconnected" => disconnected = true,
                _ => {}
            }
            if let Some(detail) = connection
                .get("failure")
                .and_then(Value::as_str)
                .or_else(|| connection.get("message").and_then(Value::as_str))
                .or_else(|| connection.get("error").and_then(Value::as_str))
            {
                error.get_or_insert_with(|| detail.to_string());
            }
            if let Some(list) = connection.get("tools").and_then(Value::as_array) {
                for tool in list {
                    if let Some(name) = tool.get("name").and_then(Value::as_str) {
                        tools.insert(name.to_string());
                    }
                }
            }
        }
        if connected {
            status = McpServerStatus::Connected;
        } else if needs_auth {
            status = McpServerStatus::NeedsAuth;
        } else if failed {
            status = McpServerStatus::Failed;
        } else if connecting {
            status = McpServerStatus::Connecting;
        } else if disconnected {
            status = McpServerStatus::Disconnected;
        }
    } else if auth_required {
        status = McpServerStatus::NeedsAuth;
    } else if enabled {
        status = McpServerStatus::Disconnected;
    }
    let runtime = McpProbeServer {
        name: id,
        state: status,
        tools: tools.into_iter().collect(),
        tool_exposure: BTreeMap::new(),
        resources: 0,
        resource_templates: 0,
        error,
    };
    Ok((server, runtime))
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn truncate(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut short: String = text.chars().take(max).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_view_maps_redacted_configuration_and_connection_state() {
        let result = json!({
            "catalog": {
                "userRevision": "user:1",
                "projectRevision": "project:1",
                "userApplication": {"error": null, "cleanupError": null},
                "pluginApplication": {"error": null, "cleanupError": null},
                "projectApplication": {"error": null, "cleanupError": null},
                "servers": [{
                    "id": "docs",
                    "source": "user",
                    "enabled": true,
                    "transport": "stdio",
                    "referencedVariables": ["DOCS_TOKEN"],
                    "unsetVariables": []
                }],
                "invalid": []
            },
            "configurations": {
                "user|docs": {
                    "revision": "user:1",
                    "enabled": true,
                    "secretsInUserScope": false,
                    "configuration": {
                        "type": "stdio",
                        "command": "npx",
                        "argsCount": 2,
                        "cwd": null,
                        "envNames": ["DOCS_TOKEN"],
                        "referencedVariables": ["DOCS_TOKEN"],
                        "unsetVariables": []
                    }
                }
            },
            "inspections": {
                "user|docs": {
                    "enabled": true,
                    "configuration": {"type": "stdio"},
                    "connections": [{
                        "state": {"status": "connected"},
                        "tools": [{"name": "search", "description": "Search"}]
                    }]
                }
            },
            "errors": []
        });
        let probe = parse_probe(&result).unwrap();
        let server = &probe.servers[0];
        assert_eq!(server.scope, McpScope::Global);
        let info = server.dima.as_ref().unwrap();
        assert_eq!(info.args_count, 2);
        assert_eq!(info.env_names, ["DOCS_TOKEN"]);
        assert_eq!(server.def.transport.secret_values()["DOCS_TOKEN"], MASK);
        assert_eq!(probe.runtime[0].state, McpServerStatus::Connected);
        assert_eq!(probe.runtime[0].tools, ["search"]);
    }

    #[test]
    fn disabled_project_entry_is_listed_without_inspection() {
        let result = json!({
            "catalog": {
                "userRevision": "user:1",
                "projectRevision": "project:1",
                "servers": [{
                    "id": "local",
                    "source": "project",
                    "enabled": false,
                    "transport": "http",
                    "referencedVariables": [],
                    "unsetVariables": []
                }],
                "invalid": []
            },
            "configurations": {
                "project|local": {
                    "revision": "project:1",
                    "enabled": false,
                    "secretsInUserScope": true,
                    "configuration": {
                        "type": "http",
                        "endpoint": "https://example.com",
                        "headerNames": ["X-Key"],
                        "authConfigured": false,
                        "oauthConfigured": true,
                        "oauth": {"clientId": "client-1", "callbackPort": 1456, "scopes": "read", "metadataConfigured": false}
                    }
                }
            },
            "inspections": {},
            "errors": []
        });
        let probe = parse_probe(&result).unwrap();
        assert_eq!(probe.servers[0].scope, McpScope::Project);
        assert_eq!(probe.servers[0].def.enabled, false);
        assert_eq!(probe.runtime[0].state, McpServerStatus::Disabled);
        let info = probe.servers[0].dima.as_ref().unwrap();
        assert_eq!(info.header_names, ["X-Key"]);
        assert!(info.oauth_configured);
    }
}
