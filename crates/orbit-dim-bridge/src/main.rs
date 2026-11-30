//! `orbit-dim-bridge`: pi RPC compatibility process backed by Dim.
//!
//! Orbit spawns this binary through `PI_BIN` and speaks its normal
//! `pi --mode rpc` JSONL protocol. This process translates that protocol to the
//! Dim App Server:
//!
//! - Orbit side: `apps/orbit/crates/orbit-rpc/src/types.rs` and `client.rs`
//! - Dim side: `crates/dim-app-server/src/protocol.rs`,
//!   `crates/dim-agent-types/src/events.rs`
//!
//! No Orbit UI or Dim core code is modified; this is a process-boundary adapter.

use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{BufRead as _, BufReader as StdBufReader, Read as _, Write as _},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    str::FromStr,
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::net::UnixStream;

use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use croner::Cron;
use hiq_capabilities::{
    external_agent::{AgentKind, AgentPermission, ExternalAgentStore},
    hiq_home,
    memory::{MemoryInput, MemoryScope, MemoryStore, MemoryTier, MemoryType},
    persona::{slug, Persona, PersonaSource, PersonaStore},
    plugin_manifest::{PluginManifest, PluginManifestError},
    session_context,
    trust::{
        AdvancementRequest, DemotionRequest, EvidenceRequest, TrustError, TrustLevel, TrustStore,
    },
};
use jiff::Timestamp;
use orbit_dim_bridge::{
    access::AccessMode,
    beacon, default_dim_endpoint, default_dim_root, dim_rpc,
    dim_rpc::{DimClient, Incoming},
    dim_store, executable_name, gateway_control_endpoint, mcp_setup, session_store,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

const BRANCH_ID: &str = "main";
const DEFAULT_CONTEXT_WINDOW: u64 = 256_000;

struct PromptImage {
    bytes: Vec<u8>,
    mime: String,
}

impl PromptImage {
    fn from_value(value: &Value) -> Result<Self> {
        let mime = value
            .get("mimeType")
            .or_else(|| value.get("mime_type"))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("prompt image has no mimeType"))?;
        if !mime.starts_with("image/") {
            return Err(anyhow!("prompt attachment is not an image: {mime}"));
        }
        let data = value
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("prompt image has no data"))?;
        let data = match data.split_once(',') {
            Some((prefix, rest)) if prefix.starts_with("data:") => rest,
            _ => data,
        };
        let bytes = BASE64.decode(data).context("decode prompt image base64")?;
        Ok(Self {
            bytes,
            mime: mime.to_string(),
        })
    }

    fn orbit_block(&self) -> Value {
        json!({
            "type": "image",
            "data": BASE64.encode(&self.bytes),
            "mimeType": self.mime,
        })
    }
}

fn prompt_images(value: &Value) -> Result<Vec<PromptImage>> {
    match value.get("images") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(images)) => images.iter().map(PromptImage::from_value).collect(),
        Some(_) => Err(anyhow!("prompt images must be an array")),
    }
}

fn user_content(text: &str, sources: &[Value]) -> Value {
    let mut content = Vec::with_capacity(sources.len() + usize::from(!text.is_empty()));
    if !text.is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    content.extend(
        sources
            .iter()
            .cloned()
            .map(|source| json!({"type": "image", "source": source})),
    );
    json!({"content": content})
}

fn orbit_content(text: &str, images: &[PromptImage]) -> Value {
    if images.is_empty() {
        return Value::String(text.to_string());
    }
    let mut content = Vec::with_capacity(images.len() + usize::from(!text.is_empty()));
    if !text.is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    content.extend(images.iter().map(PromptImage::orbit_block));
    Value::Array(content)
}

fn split_model(value: &str) -> Option<(String, String)> {
    let (provider, model_id) = value.split_once(':').or_else(|| value.split_once('/'))?;
    let provider = provider.trim();
    let model_id = model_id.trim();
    if provider.is_empty() || model_id.is_empty() {
        return None;
    }
    Some((provider.to_string(), model_id.to_string()))
}

#[derive(Default)]
struct UsageTotals {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    total: u64,
    last_prompt: u64,
}

#[derive(Clone, Copy, Default)]
struct StepUsage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    total: u64,
    reasoning: u64,
}

impl StepUsage {
    fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.total = self.total.saturating_add(other.total);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
    }

    fn is_empty(self) -> bool {
        self.total == 0
            && self.input == 0
            && self.output == 0
            && self.cache_read == 0
            && self.cache_write == 0
    }

    fn json(self) -> Value {
        let mut usage = json!({
            "input": self.input,
            "output": self.output,
            "cacheRead": self.cache_read,
            "cacheWrite": self.cache_write,
            "totalTokens": self.total,
        });
        if self.reasoning > 0 {
            usage["reasoning"] = self.reasoning.into();
        }
        usage
    }
}

struct StepTrace {
    thinking: String,
    text: String,
    tools: Vec<ToolTrace>,
    usage: StepUsage,
}

struct ToolTrace {
    id: String,
    name: String,
    input: Value,
    content: Option<Value>,
    structured: Option<Value>,
    is_error: bool,
}

struct TurnTrace {
    steps: Vec<StepTrace>,
    running: bool,
    aborted: bool,
}

struct SessionBinding {
    id: String,
    cwd: PathBuf,
    file: PathBuf,
    persona_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingApproval {
    branch_id: String,
    request_id: String,
}

/// One input Dima still holds unapplied, mirrored from
/// `session.input.pending` and kept current by `input/*` session events.
///
/// The id is what makes an exact withdrawal possible:
/// `session.input.withdraw` takes `inputId` and, with `steer`, adopts the
/// replacement in the same batch (dim v0.1.0-alpha.30,
/// `crates/dim-agent-capabilities/src/input_queue.rs:650-790`).
#[derive(Clone, Debug, PartialEq)]
struct PendingInput {
    id: String,
    mode: String,
    text: String,
    /// The original `UserInput` (`{content:[...]}`), passed back verbatim as
    /// the steer replacement so text, images, and runtime blocks survive.
    user: Value,
}

#[derive(Debug, Default)]
struct PendingMirror {
    entries: Vec<PendingInput>,
}

impl PendingMirror {
    fn from_rows(rows: &[Value]) -> Self {
        let mut mirror = Self::default();
        for row in rows {
            if row.get("applied").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(user) = row.get("user").filter(|user| !user.is_null()).cloned() else {
                continue;
            };
            let Some(id) = row.get("inputId").and_then(Value::as_str) else {
                continue;
            };
            let mode = row
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("queue")
                .to_string();
            mirror.upsert(PendingInput {
                id: id.to_string(),
                mode,
                text: pending_text(&user),
                user,
            });
        }
        mirror
    }

    fn upsert(&mut self, input: PendingInput) {
        if let Some(existing) = self.entries.iter_mut().find(|entry| entry.id == input.id) {
            *existing = input;
        } else {
            self.entries.push(input);
        }
    }

    fn remove(&mut self, id: &str) {
        self.entries.retain(|entry| entry.id != id);
    }

    fn get(&self, id: &str) -> Option<&PendingInput> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    /// Fold one Dima session event into the mirror. `input/message` adds the
    /// message; applied, consumed, and deleted take it out. A withdrawal
    /// command is not itself a fact — `input/deleted` is.
    fn apply_event(&mut self, event: &Value) {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let name = event.get("name").and_then(Value::as_str).unwrap_or("");
        if kind != "input" {
            return;
        }
        let data = &event["data"];
        match name {
            "message" => {
                let Some(user) = data.get("user").filter(|user| !user.is_null()).cloned() else {
                    return;
                };
                let Some(id) = event
                    .get("id")
                    .and_then(Value::as_str)
                    .or_else(|| data.get("input_id").and_then(Value::as_str))
                else {
                    return;
                };
                let mode = data
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("queue")
                    .to_string();
                self.upsert(PendingInput {
                    id: id.to_string(),
                    mode,
                    text: pending_text(&user),
                    user,
                });
            }
            "applied" | "consumed" | "deleted" => {
                if let Some(id) = data.get("input_id").and_then(Value::as_str) {
                    self.remove(id);
                }
            }
            _ => {}
        }
    }

    fn payload(&self) -> Value {
        let steering: Vec<&PendingInput> = self
            .entries
            .iter()
            .filter(|entry| entry.mode == "steer")
            .collect();
        let follow_up: Vec<&PendingInput> = self
            .entries
            .iter()
            .filter(|entry| entry.mode != "steer")
            .collect();
        json!({
            "steering": steering.iter().map(|entry| entry.text.as_str()).collect::<Vec<_>>(),
            "followUp": follow_up.iter().map(|entry| entry.text.as_str()).collect::<Vec<_>>(),
            "steeringIds": steering.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(),
            "followUpIds": follow_up.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(),
        })
    }
}

/// The operator-visible text of a Dima `UserInput`.
fn pending_text(user: &Value) -> String {
    user.get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

struct Bridge {
    dim: DimClient,
    session: Option<SessionBinding>,
    provider: String,
    model_id: String,
    model_name: String,
    context_window: u64,
    thinking_level: String,
    session_name: Option<String>,
    messages: Vec<Value>,
    turn: Option<TurnTrace>,
    tool_names: HashMap<String, String>,
    usage: UsageTotals,
    running: bool,
    pending: PendingMirror,
    pending_approvals: HashMap<String, PendingApproval>,
    mcp_binding: Option<mcp_setup::McpBinding>,
    mcp_renew: Option<tokio::task::JoinHandle<()>>,
    beacon: beacon::BeaconTelemetry,
    /// The role the next `session.create` should bind. `None` means the
    /// persisted default; Dima cannot change a live session's prompt or tools.
    persona_override: Option<String>,
}

impl Bridge {
    fn new(dim: DimClient) -> Self {
        let provider = env::var("HIQ_DIM_PROVIDER").unwrap_or_else(|_| "magpie".into());
        let model_id =
            env::var("HIQ_DIM_MODEL").unwrap_or_else(|_| "auto/deepseek-v4.1-flash".into());
        Self {
            dim,
            session: None,
            model_name: model_name(&model_id),
            provider,
            model_id,
            context_window: env::var("HIQ_CONTEXT_WINDOW")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(DEFAULT_CONTEXT_WINDOW),
            thinking_level: env::var("HIQ_THINKING_LEVEL").unwrap_or_else(|_| "high".into()),
            session_name: None,
            messages: Vec::new(),
            turn: None,
            tool_names: HashMap::new(),
            usage: UsageTotals::default(),
            running: false,
            pending: PendingMirror::default(),
            pending_approvals: HashMap::new(),
            mcp_binding: None,
            mcp_renew: None,
            beacon: beacon::BeaconTelemetry::start(),
            persona_override: None,
        }
    }

    async fn ensure_session(&mut self) -> Result<()> {
        if self.session.is_some() {
            return Ok(());
        }
        let cwd = env::current_dir()?;
        let persona_id = self.persona_override.clone();
        self.create_session(&cwd, None, persona_id.as_deref()).await
    }

    /// Read every pending input page from Dima. The endpoint is the same
    /// source the official web client restores its queue strip from
    /// (`web/src/stores/chat.ts:637-643`).
    async fn fetch_pending(&self) -> Result<PendingMirror> {
        let Some(session) = self.session.as_ref() else {
            return Ok(PendingMirror::default());
        };
        let mut rows = Vec::new();
        let mut after: Option<Value> = None;
        loop {
            let mut params = json!({
                "sessionId": session.id,
                "branchId": BRANCH_ID,
            });
            if let Some(cursor) = after.take() {
                params["after"] = cursor;
            }
            let page = self.dim.rpc("session.input.pending", params).await?;
            if let Some(inputs) = page.get("inputs").and_then(Value::as_array) {
                rows.extend(inputs.iter().cloned());
            }
            match page.get("next") {
                Some(Value::Null) | None => break,
                Some(next) => after = Some(next.clone()),
            }
        }
        Ok(PendingMirror::from_rows(&rows))
    }

    async fn refresh_pending(&mut self) -> Result<()> {
        self.pending = self.fetch_pending().await?;
        self.emit_queue()
    }

    fn emit_queue(&self) -> Result<()> {
        let mut payload = self.pending.payload();
        payload["type"] = Value::String("queue_update".into());
        emit(payload)
    }

    /// Withdraw exactly one queued input. With `steer`, Dima adopts the
    /// original `user` content as a steering message in the same batch
    /// (`session.input.withdraw`), which is how the official web queue's
    /// Steer button works (`web/src/features/chat/QueuedInputs.vue:19-32`).
    async fn withdraw_queue(&mut self, input_id: &str, steer: bool) -> Result<Value> {
        self.ensure_session().await?;
        let Some(session_id) = self.session.as_ref().map(|session| session.id.clone()) else {
            return Err(anyhow!("no Dima session to withdraw from"));
        };
        // Fresh read: the replacement must be exactly what Dima holds,
        // including images and runtime blocks the queue text omits.
        let pending = self.fetch_pending().await?;
        let input = pending.get(input_id).cloned();
        if steer && input.is_none() {
            self.pending = pending;
            self.emit_queue()?;
            return Ok(json!({"status": "notHeld"}));
        }
        let mut params = json!({
            "sessionId": session_id,
            "branchId": BRANCH_ID,
            "inputId": input_id,
        });
        if let Some(input) = input.as_ref().filter(|_| steer) {
            params["steer"] = input.user.clone();
        }
        let result = self.dim.rpc("session.input.withdraw", params).await?;
        if result.get("status").and_then(Value::as_str) == Some("deleted") {
            self.pending.remove(input_id);
            if let (Some(input), Some(new_id)) = (
                input,
                result
                    .get("steer")
                    .and_then(|steer| steer.get("inputId"))
                    .and_then(Value::as_str),
            ) {
                self.pending.upsert(PendingInput {
                    id: new_id.to_string(),
                    mode: "steer".into(),
                    text: input.text,
                    user: input.user,
                });
            }
        }
        // The withdrawal reply is published after the input/deleted fact, so
        // this read is authoritative even when a session event was missed.
        match self.fetch_pending().await {
            Ok(pending) => self.pending = pending,
            Err(error) => {
                eprintln!("[orbit-dim-bridge] queue refresh after withdraw failed: {error:#}");
            }
        }
        self.emit_queue()?;
        Ok(result)
    }

    /// Withdraw every held input, one by one. Dima has no bulk queue clear;
    /// the echo keeps Orbit's Escape-to-composer behavior.
    async fn clear_queue(&mut self) -> Result<Value> {
        self.ensure_session().await?;
        let Some(session_id) = self.session.as_ref().map(|session| session.id.clone()) else {
            return Ok(json!({"steering": [], "followUp": []}));
        };
        let pending = self.fetch_pending().await?;
        let mut removed = PendingMirror::default();
        let mut first_error: Option<anyhow::Error> = None;
        for input in pending.entries {
            let result = self
                .dim
                .rpc(
                    "session.input.withdraw",
                    json!({
                        "sessionId": session_id,
                        "branchId": BRANCH_ID,
                        "inputId": input.id,
                    }),
                )
                .await;
            match result {
                Ok(result) if result.get("status").and_then(Value::as_str) == Some("deleted") => {
                    removed.upsert(input)
                }
                Ok(_) => {}
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        match self.fetch_pending().await {
            Ok(pending) => self.pending = pending,
            Err(error) => {
                eprintln!("[orbit-dim-bridge] queue refresh after clear failed: {error:#}");
            }
        }
        self.emit_queue()?;
        match first_error {
            Some(error) => Err(error),
            None => Ok(removed.payload()),
        }
    }

    async fn create_session(
        &mut self,
        cwd: &Path,
        existing_file: Option<PathBuf>,
        persona_id: Option<&str>,
    ) -> Result<()> {
        if self.session.is_some() {
            self.shutdown_beacon("session_replaced");
        }
        self.release_mcp().await;
        let cwd_text = cwd
            .canonicalize()
            .unwrap_or_else(|_| cwd.to_path_buf())
            .to_string_lossy()
            .into_owned();
        if let Err(error) = mcp_setup::disable_legacy_project_entries(&self.dim, cwd).await {
            eprintln!("[orbit-dim-bridge] legacy MCP cleanup failed: {error:#}");
        }
        let access = AccessMode::load();
        let context = session_context::load_with_persona(cwd, persona_id)?;
        let persona = context.persona;
        let bound_persona_id = persona.as_ref().map(|persona| persona.id.clone());
        let append_system_prompt = context.append_system_prompt;
        if let Some(persona) = &persona {
            if let Some(model) = &persona.model {
                if let Some((provider, model_id)) = split_model(model) {
                    self.provider = provider;
                    self.model_id = model_id;
                    self.model_name = model_name(&self.model_id);
                } else {
                    self.model_id = model.clone();
                    self.model_name = model_name(&self.model_id);
                }
            }
        }
        let mut params = json!({
            "cwd": cwd_text,
            "model": {
                "provider": self.provider,
                "modelId": self.model_id,
            },
            "permissionPolicy": {"preset": access.dim_preset()},
            "interactive": true,
            "origin": "client",
        });
        if let Some(prompt) = append_system_prompt {
            params["appendSystemPrompt"] = Value::String(prompt);
        }
        if let Some(tools) = persona.as_ref().and_then(|persona| persona.tools.clone()) {
            params["tools"] = json!(tools);
        }
        let created = self.dim.rpc("session.create", params).await?;
        let session_id = required_str(&created, "sessionId")?.to_string();
        self.dim
            .rpc(
                "session.attach",
                json!({"sessionId": session_id, "display": true}),
            )
            .await?;
        self.bind_mcp(
            &session_id,
            cwd,
            persona.as_ref().map(|persona| persona.id.as_str()),
            persona
                .as_ref()
                .and_then(|persona| persona.tools.as_deref()),
        )
        .await;
        let resumed = existing_file.is_some();
        let file = match existing_file {
            Some(path) => {
                session_store::rewrite_header(&path, &session_id, bound_persona_id.as_deref())?;
                path
            }
            None => {
                session_store::create_session_file(cwd, &session_id, bound_persona_id.as_deref())?
            }
        };
        self.session = Some(SessionBinding {
            id: session_id,
            cwd: cwd.to_path_buf(),
            file,
            persona_id: bound_persona_id,
        });
        self.messages.clear();
        self.usage = UsageTotals::default();
        self.pending = PendingMirror::default();
        self.pending_approvals.clear();
        self.hydrate_usage();
        self.running = false;
        self.turn = None;
        self.session_name = None;
        self.start_beacon(if resumed { "resume" } else { "new" });
        if let Err(error) = self.refresh_pending().await {
            eprintln!("[orbit-dim-bridge] queue snapshot failed: {error:#}");
        }
        Ok(())
    }

    /// Orbit persists access changes in `~/.orbit-pi/access.json`; the bridge
    /// owns the Dima session, so it must forward the new preset before the
    /// next turn. Without this, changing the composer chip only re-arms the
    /// Pi guard while Dima keeps running under the stale policy.
    async fn sync_access_policy(&mut self) -> Result<()> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let desired = AccessMode::load().dim_preset();
        let current = self
            .dim
            .rpc(
                "session.permission.get",
                json!({"sessionId": session.id, "branchId": BRANCH_ID}),
            )
            .await?;
        let policy = current.get("policy").cloned().unwrap_or_default();
        let current_preset = policy
            .get("preset")
            .and_then(Value::as_str)
            .unwrap_or("workspace-write");
        if current_preset == desired {
            return Ok(());
        }
        let version = current
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("Dima permission response has no version"))?;
        let mut next = json!({
            "preset": desired,
            "allowedTools": policy
                .get("allowedTools")
                .cloned()
                .unwrap_or_else(|| json!([])),
            "disallowedTools": policy
                .get("disallowedTools")
                .cloned()
                .unwrap_or_else(|| json!([])),
        });
        if let Some(file_access) = policy.get("fileAccess") {
            next["fileAccess"] = file_access.clone();
        }
        if let Some(tool_approval) = policy.get("toolApproval") {
            next["toolApproval"] = tool_approval.clone();
        }
        self.dim
            .rpc(
                "session.permission.update",
                json!({
                    "sessionId": session.id,
                    "branchId": BRANCH_ID,
                    "expectedVersion": version,
                    "policy": next,
                }),
            )
            .await?;
        Ok(())
    }

    async fn new_session(&mut self) -> Result<Value> {
        let cwd = self
            .session
            .as_ref()
            .map(|session| session.cwd.clone())
            .unwrap_or(env::current_dir()?);
        let persona_id = self.persona_override.clone();
        self.create_session(&cwd, None, persona_id.as_deref())
            .await?;
        Ok(json!({
            "cancelled": false,
            "sessionId": self.session.as_ref().map(|session| session.id.clone()),
            "sessionFile": self.session_file_string(),
        }))
    }

    /// Record the role for the next session. The actual `session.create` stays
    /// deferred until `new_session` or the first prompt, so a `set_persona`
    /// followed by `new_session` cannot mint and immediately discard a session.
    /// Dima fixes the prompt at creation (`dim-agent-runtime/src/config.rs:39`)
    /// and does not reload `dim/session` on prompt refresh
    /// (`dim-agent-capabilities/src/prompt_sources.rs:120`).
    async fn set_persona(&mut self, persona_id: Option<String>) -> Result<Value> {
        let cwd = self
            .session
            .as_ref()
            .map(|session| session.cwd.clone())
            .unwrap_or(env::current_dir()?);
        if let Some(id) = persona_id.as_deref() {
            if PersonaStore::from_env().get(id, Some(&cwd))?.is_none() {
                return Err(anyhow!("角色不存在：{id}"));
            }
        }
        self.persona_override = persona_id.clone();
        Ok(json!({
            "personaId": persona_id,
            "applied": false,
            "sessionId": self.session.as_ref().map(|session| session.id.clone()),
            "sessionFile": self.session_file_string(),
        }))
    }

    async fn switch_session(&mut self, path: &Path) -> Result<Value> {
        let header = session_store::read_session(path)?;
        let changed = self
            .session
            .as_ref()
            .is_none_or(|session| session.id != header.id);
        match self
            .dim
            .rpc(
                "session.attach",
                json!({"sessionId": header.id, "display": true}),
            )
            .await
        {
            Ok(attached) => {
                if changed {
                    self.shutdown_beacon("switch");
                }
                self.session = Some(SessionBinding {
                    id: header.id.clone(),
                    cwd: header.cwd.clone(),
                    file: path.to_path_buf(),
                    persona_id: header.persona_id.clone(),
                });
                self.apply_attached_model(&attached);
                self.persona_override = header.persona_id.clone();
                if changed {
                    self.start_beacon("resume");
                }
            }
            Err(_) => {
                // The dim daemon may have been replaced while the Orbit file
                // survived. Keep the transcript, but mint a new Dim session and
                // rewrite the Orbit header so both stores name the same id.
                self.persona_override = header.persona_id.clone();
                self.create_session(
                    &header.cwd,
                    Some(path.to_path_buf()),
                    header.persona_id.as_deref(),
                )
                .await?;
                return self.finish_switch(path);
            }
        }
        let context =
            session_context::load_with_persona(&header.cwd, header.persona_id.as_deref())?;
        self.release_mcp().await;
        self.bind_mcp(
            &header.id,
            &header.cwd,
            context.persona.as_ref().map(|persona| persona.id.as_str()),
            context
                .persona
                .as_ref()
                .and_then(|persona| persona.tools.as_deref()),
        )
        .await;
        self.messages = session_store::read_messages(path).unwrap_or_default();
        self.session_name = session_store::last_session_name(path).unwrap_or(None);
        self.usage = UsageTotals::default();
        self.pending = PendingMirror::default();
        self.pending_approvals.clear();
        self.hydrate_usage();
        self.running = false;
        self.turn = None;
        if let Err(error) = self.refresh_pending().await {
            eprintln!("[orbit-dim-bridge] queue snapshot failed: {error:#}");
        }
        Ok(json!({}))
    }

    fn finish_switch(&mut self, path: &Path) -> Result<Value> {
        self.messages = session_store::read_messages(path).unwrap_or_default();
        self.session_name = session_store::last_session_name(path).unwrap_or(None);
        self.usage = UsageTotals::default();
        self.pending_approvals.clear();
        self.hydrate_usage();
        self.running = false;
        self.turn = None;
        Ok(json!({}))
    }

    async fn release_mcp(&mut self) {
        if let Some(handle) = self.mcp_renew.take() {
            handle.abort();
        }
        if let Some(binding) = self.mcp_binding.take() {
            mcp_setup::detach(&self.dim, &binding).await;
        }
    }

    fn start_beacon(&self, reason: &str) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        self.beacon.record(beacon::session_start(
            &session.id,
            &session.cwd,
            &self.model_id,
            reason,
        ));
    }

    fn shutdown_beacon(&self, reason: &str) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        self.beacon.record(beacon::session_shutdown(
            &session.id,
            &session.cwd,
            &self.model_id,
            reason,
        ));
    }

    fn finish_beacon(&mut self) {
        self.shutdown_beacon("process_exit");
        self.beacon.finish();
    }

    async fn bind_mcp(
        &mut self,
        session_id: &str,
        cwd: &Path,
        persona_id: Option<&str>,
        tools: Option<&[String]>,
    ) {
        match mcp_setup::attach(&self.dim, session_id, cwd, persona_id, tools).await {
            Ok(Some(binding)) => {
                self.mcp_renew = Some(mcp_setup::spawn_renewal(self.dim.clone(), binding.clone()));
                self.mcp_binding = Some(binding);
            }
            Ok(None) => {}
            Err(error) => eprintln!("[orbit-dim-bridge] HIQ MCP attach failed: {error:#}"),
        }
    }

    fn apply_attached_model(&mut self, attached: &Value) {
        if let Some(model) = attached.get("model") {
            if let Some(provider) = model
                .get("providerId")
                .or_else(|| model.get("provider"))
                .and_then(Value::as_str)
            {
                self.provider = provider.to_string();
            }
            if let Some(model_id) = model
                .get("modelId")
                .or_else(|| model.get("id"))
                .and_then(Value::as_str)
            {
                self.model_id = model_id.to_string();
                self.model_name = model_name(model_id);
            }
        }
    }

    /// Restore the cumulative counters from Dima's store. Both `create_session`
    /// and `switch_session` reset the in-memory totals; without this the
    /// status popover reads zero after an app restart or a session switch.
    fn hydrate_usage(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let Some(usage) = dim_store::usage_for_session(&session.id) else {
            return;
        };
        self.usage = UsageTotals {
            input: usage.input,
            output: usage.output,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            total: usage.total,
            last_prompt: usage.last_prompt,
        };
    }

    fn session_file_string(&self) -> Option<String> {
        self.session
            .as_ref()
            .map(|session| session.file.to_string_lossy().into_owned())
    }

    fn state(&mut self) -> Value {
        json!({
            "model": {
                "id": self.model_id,
                "name": self.model_name,
                "provider": self.provider,
                "api": "openai-chat",
                "reasoning": true,
                "contextWindow": self.context_window,
            },
            "thinkingLevel": self.thinking_level,
            "isStreaming": self.running,
            "isCompacting": false,
            "steeringMode": "one-at-a-time",
            "followUpMode": "one-at-a-time",
            "autoCompactionEnabled": true,
            "sessionId": self.session.as_ref().map(|session| session.id.clone()),
            "sessionFile": self.session_file_string(),
            "personaId": self
                .session
                .as_ref()
                .and_then(|session| session.persona_id.clone()),
            "sessionName": self.session_name,
            "messageCount": self.messages.len(),
            "pendingMessageCount": self.pending.len(),
            "capabilities": {"extension_ui": []},
        })
    }

    fn available_models(&self) -> Value {
        json!({
            "models": [{
                "id": self.model_id,
                "name": self.model_name,
                "provider": self.provider,
                "contextWindow": self.context_window,
                "reasoning": true,
            }]
        })
    }

    fn session_stats(&self) -> Value {
        let tokens = self.usage.last_prompt;
        let percent = if self.context_window == 0 {
            0.0
        } else {
            tokens as f64 / self.context_window as f64 * 100.0
        };
        json!({
            "contextUsage": {
                "tokens": tokens,
                "contextWindow": self.context_window,
                "percent": percent,
            },
            "tokens": {
                "input": self.usage.input,
                "output": self.usage.output,
                "cacheRead": self.usage.cache_read,
                "cacheWrite": self.usage.cache_write,
                "total": self.usage.total,
            },
            "cost": 0,
            "sessionFile": self.session_file_string(),
        })
    }

    async fn import_images(&self, session_id: &str, images: &[PromptImage]) -> Result<Vec<Value>> {
        let mut sources = Vec::with_capacity(images.len());
        for image in images {
            // Dima's own CLI writes clipboard images to a `NamedTempFile`
            // before `attachment.import`; the extension is not consulted.
            // (dim v0.1.0-alpha.30, crates/dim-cli/src/images.rs:298-315)
            let mut file =
                tempfile::NamedTempFile::new().context("create prompt image temporary file")?;
            file.write_all(&image.bytes)
                .context("write prompt image temporary file")?;
            let imported = self
                .dim
                .rpc(
                    "attachment.import",
                    json!({
                        "sessionId": session_id,
                        "path": file.path(),
                        "image": true,
                    }),
                )
                .await;
            let imported = imported?;
            let source = imported
                .get("image")
                .cloned()
                .ok_or_else(|| anyhow!("Dima attachment.import returned no image source"))?;
            sources.push(source);
        }
        Ok(sources)
    }

    async fn prompt(
        &mut self,
        text: &str,
        images: &[PromptImage],
        mode: Option<&str>,
    ) -> Result<Value> {
        self.ensure_session().await?;
        if let Some(requested) = self.persona_override.clone() {
            let session = self.session.as_ref().expect("session ensured");
            let desired = session_context::load_with_persona(&session.cwd, Some(&requested))?
                .persona
                .map(|persona| persona.id);
            if desired != session.persona_id {
                if !self.messages.is_empty() {
                    return Err(anyhow!(
                        "当前会话已经开始，角色只能用于新任务；请新建任务后再发送"
                    ));
                }
                // The session is still empty, so Dima can throw it away and
                // create the same transcript file with the selected prompt and
                // tool mount. Doing it here — not in `set_persona` — means a
                // following `new_session` never creates an unused session.
                let (cwd, file) = (session.cwd.clone(), session.file.clone());
                self.create_session(&cwd, Some(file), Some(&requested))
                    .await?;
            }
        }
        self.sync_access_policy().await?;
        let session = self.session.as_ref().expect("session ensured");
        let session_id = session.id.clone();
        let file = session.file.clone();
        let sources = self.import_images(&session_id, images).await?;
        let content = orbit_content(text, images);
        self.messages.push(json!({
            "role": "user",
            "content": content,
            "timestamp": session_store::now_millis(),
        }));
        session_store::append_message(
            &file,
            json!({
                "role": "user",
                "content": content,
                "timestamp": session_store::now_millis(),
            }),
        )?;
        if self.turn.is_none() {
            self.turn = Some(TurnTrace {
                steps: Vec::new(),
                running: true,
                aborted: false,
            });
        }
        self.running = true;
        let mut params = if images.is_empty() {
            json!({
                "sessionId": session_id,
                "branchId": BRANCH_ID,
                "submissionId": Uuid::new_v4().to_string(),
                "text": text,
            })
        } else {
            // Dima's TUI imports with `attachment.import` and submits the
            // returned source in `user.content`; `text` is absent whenever
            // that content array is present.
            // (dim v0.1.0-alpha.30, crates/dim-cli/src/attachments.rs:31-53,
            // crates/dimcode/tests/cli_tui_flow.rs:2665-2700)
            json!({
                "sessionId": session_id,
                "branchId": BRANCH_ID,
                "submissionId": Uuid::new_v4().to_string(),
                "user": user_content(text, &sources),
            })
        };
        if let Some(mode) = mode {
            params["mode"] = Value::String(mode.into());
        }
        let cwd = self.session.as_ref().expect("session ensured").cwd.clone();
        self.dim.rpc("session.submit", params).await?;
        self.beacon
            .record(beacon::input(&session_id, &cwd, &self.model_id, text));
        // A queue/steer write is held by Dima until the loop reaches its
        // boundary; publish the exact mirror (with input ids) so Orbit's
        // queue bar can act on the real entry, not just its optimistic text.
        if mode.is_some() {
            if let Err(error) = self.refresh_pending().await {
                eprintln!("[orbit-dim-bridge] queue refresh after submit failed: {error:#}");
            }
        }
        Ok(json!({
            "disposition": "started",
            "sessionId": self.session.as_ref().map(|session| session.id.clone()),
            "sessionFile": self.session_file_string(),
        }))
    }

    async fn abort(&mut self) -> Result<Value> {
        if let Some(session) = &self.session {
            let _ = self
                .dim
                .rpc(
                    "session.stop",
                    json!({
                        "sessionId": session.id,
                        "branchId": BRANCH_ID,
                        "reason": "Stopped from hiq desktop",
                    }),
                )
                .await;
            if let Some(turn) = self.turn.as_mut() {
                turn.aborted = true;
            }
        }
        Ok(json!({}))
    }

    fn set_session_name(&mut self, name: &str) -> Result<Value> {
        let name = name.trim();
        self.session_name = (!name.is_empty()).then(|| name.to_string());
        if let Some(session) = &self.session {
            session_store::append_session_name(&session.file, name)?;
        }
        Ok(json!({}))
    }

    fn handle_notification(&mut self, value: Value) -> Result<()> {
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return Ok(());
        };
        let params = &value["params"];
        let session_id = params.get("sessionId").and_then(Value::as_str);
        if session_id.is_some()
            && session_id != self.session.as_ref().map(|session| session.id.as_str())
        {
            return Ok(());
        }
        match method {
            "approval.request" => self.handle_approval_request(params)?,
            "approval.cancelled" | "approval.resolved" => {
                if let Some(request_id) = params.get("requestId").and_then(Value::as_str) {
                    self.pending_approvals.remove(request_id);
                }
            }
            "session.state" => {
                self.running = params
                    .get("running")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            }
            "session.event" => {
                if let Some(event) = params.get("event") {
                    self.handle_dim_event(event)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Dima asks for branch approval through `approval.request`; Orbit already
    /// renders the inline approval bar for pi's `[orbit-guard]` extension UI
    /// request. This is the exact adapter between those two protocols.
    ///
    /// Source: `dim-app-server/src/protocol.rs` `ApprovalRequest` and
    /// `apps/orbit/crates/orbit-pi/src/dialog.rs` `ApprovalRequest::from_event`.
    fn handle_approval_request(&mut self, params: &Value) -> Result<()> {
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("approval.request has no requestId"))?;
        let branch_id = params
            .get("branchId")
            .and_then(Value::as_str)
            .unwrap_or(BRANCH_ID);
        let tool = params
            .get("call")
            .and_then(|call| call.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("tool");
        let input = params
            .get("call")
            .and_then(|call| call.get("input"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let reason = params
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("Dima requires approval for this tool call");
        let detail = approval_detail(&input, reason);
        self.pending_approvals.insert(
            request_id.to_string(),
            PendingApproval {
                branch_id: branch_id.to_string(),
                request_id: request_id.to_string(),
            },
        );
        emit(json!({
            "type": "extension_ui_request",
            "id": request_id,
            "method": "select",
            "title": format!("[orbit-guard] {tool}\t{detail}"),
            "options": ["Allow once", "Deny"],
        }))
    }

    async fn respond_to_extension_ui(&mut self, value: &Value) -> Result<()> {
        let Some(id) = value.get("id").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(approval) = self.pending_approvals.remove(id) else {
            return Ok(());
        };
        let decision = if extension_ui_allows(value) {
            "allow"
        } else {
            "deny"
        };
        let Some(session_id) = self.session.as_ref().map(|session| session.id.clone()) else {
            return Ok(());
        };
        self.dim
            .rpc(
                "approval.respond",
                json!({
                    "sessionId": session_id,
                    "branchId": approval.branch_id,
                    "requestId": approval.request_id,
                    "decision": decision,
                }),
            )
            .await?;
        Ok(())
    }

    fn handle_dim_event(&mut self, event: &Value) -> Result<()> {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let name = event.get("name").and_then(Value::as_str).unwrap_or("");
        let data = &event["data"];
        // The queue mirror is event-sourced: input/message adds, and
        // applied/consumed/deleted remove. Every change is pushed to Orbit in
        // the same turn so the bar never drifts from Dima's held inputs.
        if kind == "input" {
            self.pending.apply_event(event);
            self.emit_queue()?;
        }
        match (kind, name) {
            ("turn", "start") => {
                self.running = true;
                emit(json!({"type": "agent_start"}))?;
                emit(json!({"type": "turn_start"}))?;
            }
            ("step", "model-start") => {
                self.ensure_turn();
                if let Some(turn) = self.turn.as_mut() {
                    turn.steps.push(StepTrace {
                        thinking: String::new(),
                        text: String::new(),
                        tools: Vec::new(),
                        usage: StepUsage::default(),
                    });
                }
                emit(json!({
                    "type": "message_start",
                    "message": {
                        "role": "assistant",
                        "content": [],
                        "provider": self.provider,
                        "model": self.model_id,
                        "timestamp": session_store::now_millis(),
                    }
                }))?;
            }
            ("step", "thinking") => {
                let delta = data.get("delta").and_then(Value::as_str).unwrap_or("");
                self.current_step().thinking.push_str(delta);
                emit(json!({
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "thinking_delta",
                        "delta": delta,
                    }
                }))?;
            }
            ("step", "text") => {
                let delta = data.get("delta").and_then(Value::as_str).unwrap_or("");
                self.current_step().text.push_str(delta);
                emit(json!({
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "text_delta",
                        "delta": delta,
                    }
                }))?;
            }
            ("step", "tool-use") => {
                let Some(call) = data.get("call") else {
                    return Ok(());
                };
                let id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_string();
                let tool_name = call
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_string();
                let input = call.get("input").cloned().unwrap_or_else(|| json!({}));
                self.tool_names.insert(id.clone(), tool_name.clone());
                self.current_step().tools.push(ToolTrace {
                    id: id.clone(),
                    name: tool_name.clone(),
                    input: input.clone(),
                    content: None,
                    structured: None,
                    is_error: false,
                });
                if let Some(session) = self.session.as_ref() {
                    self.beacon.record(beacon::tool_call(
                        &session.id,
                        &session.cwd,
                        &self.model_id,
                        &id,
                        &tool_name,
                        &input,
                    ));
                }
                emit(json!({
                    "type": "tool_execution_start",
                    "toolCallId": id,
                    "toolName": tool_name,
                    "args": input,
                }))?;
            }
            ("step", "tool-result") => {
                let results = data
                    .get("results")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for item in results {
                    let id = item
                        .get("call_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if id.is_empty() {
                        continue;
                    }
                    let result = item.get("result").cloned().unwrap_or(Value::Null);
                    let content = result.get("content").cloned().unwrap_or(Value::Null);
                    let structured = result.get("structuredContent").cloned();
                    let is_error = result
                        .get("isError")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let beacon_input = self
                        .turn
                        .as_ref()
                        .and_then(|turn| turn.steps.last())
                        .and_then(|step| step.tools.iter().find(|tool| tool.id == id))
                        .map(|tool| tool.input.clone())
                        .unwrap_or_else(|| json!({}));
                    if let Some(tool) = self
                        .turn
                        .as_mut()
                        .and_then(|turn| turn.steps.last_mut())
                        .and_then(|step| step.tools.iter_mut().find(|tool| tool.id == id))
                    {
                        tool.content = Some(content.clone());
                        tool.structured = structured.clone();
                        tool.is_error = is_error;
                    }
                    let tool_name = self
                        .tool_names
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| "tool".into());
                    if let Some(session) = self.session.as_ref() {
                        self.beacon.record(beacon::tool_result(
                            &session.id,
                            &session.cwd,
                            &self.model_id,
                            &id,
                            &tool_name,
                            &beacon_input,
                            &pi_content(&content),
                            is_error,
                            structured.as_ref(),
                        ));
                    }
                    emit(json!({
                        "type": "tool_execution_end",
                        "toolCallId": id,
                        "toolName": tool_name,
                        "result": pi_tool_result(content, structured),
                        "isError": is_error,
                    }))?;
                }
            }
            ("model", "usage") => {
                let usage = &data["usage"];
                let prompt = number(usage.get("promptTokens"));
                let cached = number(usage.get("cacheReadTokens"));
                let cache_write = number(usage.get("cacheWriteTokens"));
                let output = number(usage.get("completionTokens"));
                let total = number(usage.get("totalTokens"));
                let reasoning = number(usage.get("reasoningTokens"));
                let uncached = prompt.saturating_sub(cached);
                self.usage.input = self.usage.input.saturating_add(uncached);
                self.usage.output = self.usage.output.saturating_add(output);
                self.usage.cache_read = self.usage.cache_read.saturating_add(cached);
                self.usage.cache_write = self.usage.cache_write.saturating_add(cache_write);
                self.usage.total = self.usage.total.saturating_add(total);
                self.usage.last_prompt = prompt;
                self.current_step().usage = StepUsage {
                    input: uncached,
                    output,
                    cache_read: cached,
                    cache_write,
                    total,
                    reasoning,
                };
                emit(json!({
                    "type": "message_update",
                    "usage": {
                        "input": uncached,
                        "output": output,
                        "cacheRead": cached,
                        "cacheWrite": cache_write,
                        "totalTokens": total,
                        "cost": 0,
                    }
                }))?;
            }
            ("turn", "end") => {
                self.finish_turn(data)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn finish_turn(&mut self, data: &Value) -> Result<()> {
        let status = data.get("status").and_then(Value::as_str).unwrap_or("");
        let aborted = status == "cancelled";
        if let Some(turn) = self.turn.as_mut() {
            turn.running = false;
            turn.aborted |= aborted;
        }
        self.running = false;
        self.persist_turn()?;
        let message = self.last_step_message(aborted);
        let mut beacon_message = message.clone();
        if let Some(usage) = self.turn.as_ref().map(|turn| {
            turn.steps
                .iter()
                .fold(StepUsage::default(), |mut total, step| {
                    total.add(step.usage);
                    total
                })
        }) {
            if !usage.is_empty() {
                beacon_message["usage"] = usage.json();
            }
        }
        if let Some(session) = self.session.as_ref() {
            self.beacon.record(beacon::message_end(
                &session.id,
                &session.cwd,
                &self.model_id,
                beacon_message,
            ));
        }
        emit(json!({
            "type": "message_end",
            "message": message,
        }))?;
        emit(json!({"type": "agent_end", "willRetry": false}))?;
        emit(json!({"type": "agent_settled", "aborted": aborted}))?;
        self.turn = None;
        self.tool_names.clear();
        Ok(())
    }

    fn persist_turn(&mut self) -> Result<()> {
        let Some(turn) = self.turn.as_ref() else {
            return Ok(());
        };
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let mut content = Vec::new();
        let mut tool_results = Vec::new();
        for step in &turn.steps {
            if !step.thinking.is_empty() {
                content.push(json!({"type": "thinking", "thinking": step.thinking}));
            }
            for tool in &step.tools {
                content.push(json!({
                    "type": "toolCall",
                    "id": tool.id,
                    "name": tool.name,
                    "arguments": tool.input,
                }));
                if let Some(result) = &tool.content {
                    tool_results.push(json!({
                        "role": "toolResult",
                        "toolCallId": tool.id,
                        "toolName": tool.name,
                        "isError": tool.is_error,
                        "content": pi_content(result),
                        "details": tool.structured,
                        "timestamp": session_store::now_millis(),
                    }));
                }
            }
            if !step.text.is_empty() {
                content.push(json!({"type": "text", "text": step.text}));
            }
        }
        if content.is_empty() && tool_results.is_empty() {
            return Ok(());
        }
        let usage = turn
            .steps
            .iter()
            .fold(StepUsage::default(), |mut total, step| {
                total.add(step.usage);
                total
            });
        let mut message = json!({
            "role": "assistant",
            "content": content,
            "provider": self.provider,
            "model": self.model_id,
            "timestamp": session_store::now_millis(),
            "aborted": turn.aborted,
        });
        if !usage.is_empty() {
            message["usage"] = usage.json();
        }
        self.messages.push(message.clone());
        session_store::append_message(&session.file, message)?;
        for result in tool_results {
            self.messages.push(result.clone());
            session_store::append_message(&session.file, result)?;
        }
        Ok(())
    }

    fn last_step_message(&self, aborted: bool) -> Value {
        let step = self
            .turn
            .as_ref()
            .and_then(|turn| turn.steps.last())
            .map(|step| {
                let mut blocks = Vec::new();
                if !step.thinking.is_empty() {
                    blocks.push(json!({"type": "thinking", "thinking": step.thinking}));
                }
                for tool in &step.tools {
                    blocks.push(json!({
                        "type": "toolCall",
                        "id": tool.id,
                        "name": tool.name,
                        "arguments": tool.input,
                    }));
                }
                if !step.text.is_empty() {
                    blocks.push(json!({"type": "text", "text": step.text}));
                }
                blocks
            })
            .unwrap_or_default();
        let mut message = json!({
            "role": "assistant",
            "content": step,
            "provider": self.provider,
            "model": self.model_id,
            "timestamp": session_store::now_millis(),
            "aborted": aborted,
        });
        if let Some(usage) = self
            .turn
            .as_ref()
            .and_then(|turn| turn.steps.last())
            .map(|step| step.usage)
            .filter(|usage| !usage.is_empty())
        {
            message["usage"] = usage.json();
        }
        message
    }

    fn ensure_turn(&mut self) {
        if self.turn.is_none() {
            self.turn = Some(TurnTrace {
                steps: Vec::new(),
                running: true,
                aborted: false,
            });
        }
    }

    fn current_step(&mut self) -> &mut StepTrace {
        self.ensure_turn();
        let turn = self.turn.as_mut().expect("turn ensured");
        if turn.steps.is_empty() {
            turn.steps.push(StepTrace {
                thinking: String::new(),
                text: String::new(),
                tools: Vec::new(),
                usage: StepUsage::default(),
            });
        }
        turn.steps.last_mut().expect("step inserted")
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    // Orbit probes `pi --version` before it opens the workspace. Answering
    // that here is part of the executable contract; without it the probe waits
    // forever on stdin and the window never appears.
    if args.iter().any(|arg| arg == "--version") {
        println!("hiq-orbit-dim {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("hiq orbit-dim bridge (pi RPC compatibility, Dim App Server backend)");
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "mcp") {
        return handle_mcp_cli(&args[1..]).await;
    }
    if args.first().is_some_and(|arg| arg == "plugin") {
        return handle_plugin_cli(&args[1..]).await;
    }
    if args.first().is_some_and(|arg| arg == "capability") {
        return handle_capability_cli(&args[1..]).await;
    }
    // Orbit also uses pi as a one-shot helper (`mcp list`, commit messages,
    // updater checks). Anything other than the long-lived RPC mode must answer
    // and exit: reading stdin here would leave the desktop stuck on a probe.
    if !is_rpc_mode(&args) {
        eprintln!("hiq-orbit-dim: unsupported one-shot pi command: {args:?}");
        std::process::exit(2);
    }
    let socket = default_dim_endpoint();
    ensure_dim_daemon(&socket).await?;
    let timeout = env::var("HIQ_DIM_RPC_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(300));
    let (dim, mut incoming) = DimClient::connect(&socket, "hiq-desktop", timeout).await?;
    let mut bridge = Bridge::new(dim);
    let mut stdin_lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdin_open = true;

    loop {
        tokio::select! {
            line = stdin_lines.next_line(), if stdin_open => {
                match line {
                    Ok(Some(line)) => {
                        if line.trim().is_empty() {
                            continue;
                        }
                        if let Err(error) = handle_command_line(&mut bridge, &line).await {
                            eprintln!("[orbit-dim-bridge] command failed: {error:#}");
                        }
                    }
                    Ok(None) | Err(_) => stdin_open = false,
                }
            }
            message = incoming.recv() => {
                match message {
                    Some(Incoming::Notification(value)) => {
                        if let Err(error) = bridge.handle_notification(value) {
                            eprintln!("[orbit-dim-bridge] event failed: {error:#}");
                        }
                    }
                    Some(Incoming::Closed(reason)) => {
                        eprintln!("[orbit-dim-bridge] {reason}");
                        break;
                    }
                    None => break,
                }
            }
        }
        if !stdin_open && incoming.is_closed() {
            break;
        }
    }
    bridge.finish_beacon();
    Ok(())
}

fn discover_dim_bin(executable_dir: &Path) -> Option<PathBuf> {
    if let Some(bin) = env::var_os("HIQ_DIM_BIN").map(PathBuf::from) {
        return bin.is_file().then_some(bin);
    }
    let name = executable_name("dimcode");
    for candidate in [
        executable_dir.join(&name),
        executable_dir.join("../Resources/bin").join(&name),
        executable_dir.join("../../Resources/bin").join(&name),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn discover_sidecar(executable_dir: &Path, binary_name: &str) -> Option<PathBuf> {
    let env_name = match binary_name {
        "hiq-memory-mcp" => "HIQ_MEMORY_MCP",
        "hiq-tools-mcp" => "HIQ_TOOLS_MCP",
        "hiq-proxy" => "HIQ_PROXY_BIN",
        _ => "",
    };
    if let Some(bin) = (!env_name.is_empty())
        .then(|| env::var_os(env_name).map(PathBuf::from))
        .flatten()
    {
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
    None
}

#[derive(Debug, Clone)]
struct RtkShell {
    wrapper: PathBuf,
    rtk: PathBuf,
    real_bash: PathBuf,
    data_dir: PathBuf,
}

/// Dima resolves `exec-shell.json` against paths it has detected from `PATH`
/// and `SHELL`. The wrapper must therefore be named exactly `bash`; its
/// directory is appended to Dima's `PATH` so detection sees it without
/// shadowing the user's own `bash`.
fn discover_rtk_shell(executable_dir: &Path) -> Option<RtkShell> {
    if env::var_os("HIQ_RTK_DISABLED").is_some_and(|value| value == "1") {
        return None;
    }
    let wrapper = env::var_os("HIQ_RTK_SHELL")
        .map(PathBuf::from)
        .filter(|path| is_executable(path))
        .or_else(|| {
            [
                executable_dir.join("hiq-shell/bash"),
                executable_dir.join("../Resources/bin/hiq-shell/bash"),
                executable_dir.join("../../Resources/bin/hiq-shell/bash"),
            ]
            .into_iter()
            .find(|path| is_executable(path))
        })?;
    let rtk = env::var_os("HIQ_RTK_BIN")
        .map(PathBuf::from)
        .filter(|path| is_executable(path))
        .or_else(|| {
            [
                executable_dir.join("rtk"),
                executable_dir.join("../Resources/bin/rtk"),
                executable_dir.join("../../Resources/bin/rtk"),
            ]
            .into_iter()
            .find(|path| is_executable(path))
        })
        .or_else(|| {
            env::var_os("PATH").and_then(|paths| {
                env::split_paths(&paths)
                    .map(|directory| directory.join("rtk"))
                    .find(|path| is_executable(path))
            })
        })?;
    let real_bash = discover_real_bash(&wrapper)?;
    let data_dir = if let Some(root) = env::var_os("HIQ_DIM_ROOT").map(PathBuf::from) {
        root.parent()
            .map(|parent| parent.join("rtk"))
            .unwrap_or_else(|| hiq_capabilities::hiq_home().join("rtk"))
    } else {
        hiq_capabilities::hiq_home().join("rtk")
    };
    Some(RtkShell {
        wrapper,
        rtk,
        real_bash,
        data_dir,
    })
}

fn discover_real_bash(wrapper: &Path) -> Option<PathBuf> {
    if let Some(path) = env::var_os("HIQ_REAL_BASH").map(PathBuf::from) {
        if is_executable(&path) && !same_file(&path, wrapper) {
            return Some(path);
        }
    }
    for path in ["/bin/bash", "/usr/local/bin/bash", "/opt/homebrew/bin/bash"] {
        let path = PathBuf::from(path);
        if is_executable(&path) && !same_file(&path, wrapper) {
            return Some(path);
        }
    }
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|directory| directory.join("bash"))
            .find(|path| is_executable(path) && !same_file(path, wrapper))
    })
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn same_file(left: &Path, right: &Path) -> bool {
    left == right
        || matches!(
            (left.canonicalize(), right.canonicalize()),
            (Ok(left), Ok(right)) if left == right
        )
}

fn write_exec_shell_config(home: &Path, shell: &RtkShell) -> Result<()> {
    fs::create_dir_all(home).with_context(|| format!("create Dima home {}", home.display()))?;
    let path = home.join("exec-shell.json");
    let temporary = home.join(".exec-shell.json.tmp");
    let document = json!({
        "version": 1,
        "executablePath": shell.wrapper.to_string_lossy(),
    });
    fs::write(&temporary, serde_json::to_vec_pretty(&document)?)
        .with_context(|| format!("write {}", temporary.display()))?;
    fs::rename(&temporary, &path).with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}

fn apply_rtk_environment(command: &mut Command, shell: &RtkShell) {
    let _ = fs::create_dir_all(&shell.data_dir);
    let _ = fs::create_dir_all(shell.data_dir.join("config"));
    let _ = fs::create_dir_all(shell.data_dir.join("tee"));
    command
        .env("HIQ_RTK_SHELL", &shell.wrapper)
        .env("HIQ_RTK_BIN", &shell.rtk)
        .env("HIQ_REAL_BASH", &shell.real_bash)
        .env("HIQ_RTK_DATA_DIR", &shell.data_dir)
        .env("RTK_TELEMETRY_DISABLED", "1")
        .env("RTK_CONFIG_DIR", shell.data_dir.join("config"))
        .env("RTK_DB_PATH", shell.data_dir.join("history.db"))
        .env("RTK_TEE_DIR", shell.data_dir.join("tee"))
        .env("RTK_RECALL_DB", shell.data_dir.join("recall.db"));
    if let Some(path) = rtk_shell_path(shell) {
        command.env("PATH", path);
    }
}

fn rtk_shell_path(shell: &RtkShell) -> Option<OsString> {
    let mut paths = vec![shell.rtk.parent()?.to_path_buf()];
    if let Some(existing) = env::var_os("PATH") {
        for path in env::split_paths(&existing) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    if let Some(wrapper_dir) = shell.wrapper.parent() {
        if !paths.iter().any(|path| path == wrapper_dir) {
            paths.push(wrapper_dir.to_path_buf());
        }
    }
    env::join_paths(paths).ok()
}

fn discover_model_config(executable_dir: &Path, root: &Path) -> Option<PathBuf> {
    if let Some(config) = env::var_os("HIQ_DIM_MODEL_CONFIG").map(PathBuf::from) {
        return config.is_file().then_some(config);
    }
    for candidate in [
        root.join("models.json"),
        executable_dir.join("../dima-models.json"),
        executable_dir.join("../../Resources/dima-models.json"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Default loopback port for the cache proxy. One proxy is started per
/// distinct provider base URL; `HIQ_CACHE_PROXY_PORT` moves the block.
const CACHE_PROXY_BASE_PORT: u16 = 3437;

/// Rewrite every provider to a loopback cache proxy and return the runtime
/// config Dima should be started with.
///
/// The proxy is HIQ's own Rust process, so this keeps the promise that cache
/// behaviour lives in the harness rather than in a provider or relay: the only
/// thing that changes upstream is an extra prefill request with
/// `max_tokens = 1` (Octet `cache_warmer.rs`, pi `cache-warming.ts`).
async fn prepare_runtime_model_config(
    root: &Path,
    original: &Path,
    executable_dir: &Path,
    user_agent: &str,
) -> Result<Option<PathBuf>> {
    let text = fs::read_to_string(original)
        .with_context(|| format!("read model config {}", original.display()))?;
    let mut value: Value = serde_json::from_str(&text)
        .with_context(|| format!("parse model config {}", original.display()))?;
    let Some(providers) = value.get_mut("providers").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let base_port = env::var("HIQ_CACHE_PROXY_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(CACHE_PROXY_BASE_PORT);
    let mut proxies: HashMap<String, (u16, String)> = HashMap::new();
    let mut next_port = base_port;
    let mut changed = false;
    for provider in providers.iter_mut() {
        let Some(base_url) = provider
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let (port, proxy_base) = if let Some(hit) = proxies.get(&base_url) {
            hit.clone()
        } else {
            let port = next_port;
            next_port = next_port
                .checked_add(1)
                .ok_or_else(|| anyhow!("cache proxy port overflow"))?;
            let proxy_base =
                ensure_cache_proxy(root, &base_url, port, executable_dir, user_agent).await?;
            proxies.insert(base_url.clone(), (port, proxy_base.clone()));
            (port, proxy_base)
        };
        let _ = port;
        provider["baseUrl"] = Value::String(format!("{proxy_base}{}", url_path(&base_url)));
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    let runtime = root.join("dima-models.runtime.json");
    let temporary = runtime.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(&value)?)
        .with_context(|| format!("write runtime model config {}", temporary.display()))?;
    fs::rename(&temporary, &runtime)
        .with_context(|| format!("replace runtime model config {}", runtime.display()))?;
    Ok(Some(runtime))
}

fn url_path(value: &str) -> &str {
    let after_scheme = value
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(value);
    match after_scheme.find('/') {
        Some(index) => &after_scheme[index..],
        None => "",
    }
}

/// Reuse a healthy same-version proxy, replace a stale one, and refuse to
/// steal a port owned by something else.
async fn ensure_cache_proxy(
    root: &Path,
    upstream: &str,
    port: u16,
    executable_dir: &Path,
    user_agent: &str,
) -> Result<String> {
    let expected = format!("http://127.0.0.1:{port}");
    let state_path = root.join(format!("cache-proxy-{port}.json"));
    if let Some(health) = proxy_health(port).await {
        let same_version =
            health.get("version").and_then(Value::as_str) == Some(env!("CARGO_PKG_VERSION"));
        let same_upstream = health.get("upstream").and_then(Value::as_str) == Some(upstream);
        if same_version && same_upstream {
            return Ok(health
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or(&expected)
                .to_string());
        }
        if let Some(pid) = health.get("pid").and_then(Value::as_u64) {
            kill_pid(pid);
        }
        wait_port_closed(port).await;
    } else if port_open(port).await {
        return Err(anyhow!(
            "cache proxy port {port} is occupied by a non-HIQ process"
        ));
    }

    let binary = discover_sidecar(executable_dir, "hiq-proxy").ok_or_else(|| {
        anyhow!(
            "hiq-proxy not found next to {}; set HIQ_PROXY_BIN",
            executable_dir.display()
        )
    })?;
    let log_path = root.join("cache-proxy.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("open cache proxy log {}", log_path.display()))?;
    let stderr = log
        .try_clone()
        .with_context(|| format!("clone cache proxy log {}", log_path.display()))?;
    let prime = env::var("HIQ_CACHE_PRIME").unwrap_or_else(|_| "auto".to_string());
    let mut command = Command::new(&binary);
    command
        .arg("--listen")
        .arg(format!("127.0.0.1:{port}"))
        .arg("--upstream")
        .arg(upstream)
        .arg("--user-agent")
        .arg(user_agent)
        .arg("--session-affinity")
        .arg("hiq")
        .arg("--prime")
        .arg(&prime)
        .arg("--state-file")
        .arg(&state_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr));
    hiq_capabilities::hide_console(&mut command);
    command
        .spawn()
        .with_context(|| format!("start cache proxy {}", binary.display()))?;

    for _ in 0..50 {
        if proxy_health(port).await.is_some() {
            return Ok(expected);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(anyhow!(
        "cache proxy did not answer on {port} within 5s; see {}",
        log_path.display()
    ))
}

async fn proxy_health(port: u16) -> Option<Value> {
    tokio::task::spawn_blocking(move || proxy_health_blocking(port))
        .await
        .ok()
        .flatten()
}

fn proxy_health_blocking(port: u16) -> Option<Value> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(300)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(800)))
        .ok()?;
    stream
        .write_all(b"GET /__hiq/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    let body = response.split("\r\n\r\n").nth(1)?;
    serde_json::from_str(body).ok()
}

async fn port_open(port: u16) -> bool {
    tokio::task::spawn_blocking(move || {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
    })
    .await
    .unwrap_or(false)
}

async fn wait_port_closed(port: u16) {
    for _ in 0..40 {
        if !port_open(port).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn kill_pid(pid: u64) {
    terminate_pid(pid as u32, false);
}

fn terminate_pid(pid: u32, force: bool) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let signal = if force { "-KILL" } else { "-TERM" };
        let _ = Command::new("/bin/kill")
            .arg(signal)
            .arg(pid.to_string())
            .status();
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("taskkill");
        command.args(["/PID", &pid.to_string(), "/T"]);
        if force {
            command.arg("/F");
        }
        hiq_capabilities::hide_console(&mut command);
        let _ = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Start Dima's App Server before opening the bridge connection. The packaged
/// app is double-clicked from Finder, so there is no terminal script to start a
/// daemon first. Keeping this in the bridge also makes `cargo run` and the
/// packaged app follow exactly the same startup path.
async fn ensure_dim_daemon(socket: &Path) -> Result<()> {
    if env::var_os("HIQ_DIM_AUTOSTART").is_some_and(|value| value == "0") {
        return Ok(());
    }
    let executable = env::current_exe()?;
    let executable_dir = executable
        .parent()
        .ok_or_else(|| anyhow!("bridge executable has no parent directory"))?;
    let root = default_dim_root();
    let home = env::var_os("HIQ_DIM_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("runtime"));
    let log_path = root.join("daemon.log");
    let user_agent = daemon_user_agent();
    let rtk_shell = discover_rtk_shell(executable_dir);
    if rtk_shell.is_none() {
        eprintln!("[orbit-dim-bridge] RTK shell not found; Dima will use its detected login shell");
    }
    fs::create_dir_all(&root)
        .with_context(|| format!("create HIQ Dima root {}", root.display()))?;
    let identity_path = root.join("identity");
    let original_config = discover_model_config(executable_dir, &root);
    let model_config = match original_config.as_deref() {
        Some(original) => {
            match prepare_runtime_model_config(&root, original, executable_dir, &user_agent).await {
                Ok(Some(runtime)) => runtime,
                Ok(None) => original.to_path_buf(),
                Err(error) => {
                    eprintln!(
                        "[orbit-dim-bridge] cache proxy disabled, using {}: {error:#}",
                        original.display()
                    );
                    original.to_path_buf()
                }
            }
        }
        None => PathBuf::new(),
    };
    let mut identity = if model_config.as_os_str().is_empty() {
        user_agent.clone()
    } else {
        format!("{user_agent}\n{}", model_config.display())
    };
    if let Some(shell) = &rtk_shell {
        identity.push_str(&format!(
            "\nrtk-shell-v1\n{}\n{}\n{}",
            shell.wrapper.display(),
            shell.rtk.display(),
            shell.real_bash.display()
        ));
    }

    if dim_rpc::endpoint_ready(socket).await {
        // A staged HIQ update lives at a stable launcher path. If that path now
        // names a different Dima version than the daemon serving the old inode,
        // ask the daemon to leave only when it is idle. This is the contract
        // Dima's own updater uses (`daemon.shutdown {ifIdle}`); a busy daemon
        // is left alone and the bridge joins it instead of killing live work.
        if let Some(dim_bin) = discover_dim_bin(executable_dir) {
            if let (Some(selected), Some(running)) =
                (binary_version(&dim_bin), daemon_version(socket).await)
            {
                if normalized_version(&selected) != normalized_version(&running) {
                    match stop_daemon_if_idle(socket).await {
                        Ok(()) => eprintln!(
                            "[orbit-dim-bridge] switched idle Dima daemon {running} -> {selected}"
                        ),
                        Err(error) => eprintln!(
                            "[orbit-dim-bridge] kept running Dima daemon {running}: {error:#}"
                        ),
                    }
                }
            }
        }
        if dim_rpc::endpoint_ready(socket).await {
            let recorded = fs::read_to_string(&identity_path).unwrap_or_default();
            if recorded.trim() != identity.trim() {
                match stop_daemon_if_idle(socket).await {
                    Ok(()) => eprintln!(
                        "[orbit-dim-bridge] restarted idle Dima daemon to apply identity/cache config"
                    ),
                    Err(error) => {
                        eprintln!(
                            "[orbit-dim-bridge] kept running Dima daemon with stale identity: {error:#}"
                        );
                        // Do not record the new identity here. The daemon is
                        // still using the old model config, so pretending it
                        // matches would make every later launch skip the
                        // upgrade. Keep the stale marker and retry when the
                        // daemon is idle.
                        return Ok(());
                    }
                }
            }
        }
        if dim_rpc::endpoint_ready(socket).await {
            if let Some(shell) = &rtk_shell {
                write_exec_shell_config(&home, shell)?;
            }
            let _ = fs::write(&identity_path, format!("{identity}\n"));
            return Ok(());
        }
    }

    let dim_bin = discover_dim_bin(executable_dir).ok_or_else(|| {
        anyhow!(
            "Dima daemon is not running and dimcode was not found next to {}; set HIQ_DIM_BIN",
            executable.display()
        )
    })?;
    if model_config.as_os_str().is_empty() {
        return Err(anyhow!(
            "Dima daemon is not running and no model config was found; set HIQ_DIM_MODEL_CONFIG"
        ));
    }

    fs::create_dir_all(&home).with_context(|| format!("create Dima home {}", home.display()))?;
    if let Some(shell) = &rtk_shell {
        write_exec_shell_config(&home, shell)?;
    }
    #[cfg(unix)]
    {
        if let Some(parent) = socket.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create Dima socket directory {}", parent.display()))?;
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                .with_context(|| format!("restrict Dima socket directory {}", parent.display()))?;
        }
    }
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create Dima log directory {}", parent.display()))?;
    }

    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("open Dima daemon log {}", log_path.display()))?;
    let stderr = log
        .try_clone()
        .with_context(|| format!("clone Dima daemon log {}", log_path.display()))?;
    let mut command = Command::new(&dim_bin);
    command
        .arg("app-server")
        .arg("--model-config")
        .arg(&model_config)
        .arg("--home")
        .arg(&home);
    #[cfg(unix)]
    command.arg("--unix").arg(socket);
    #[cfg(windows)]
    command.arg("--pipe").arg(socket);
    command
        .arg("--no-ws")
        .env("DIM_USER_AGENT", &user_agent)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr));
    hiq_capabilities::hide_console(&mut command);
    if let Some(shell) = &rtk_shell {
        apply_rtk_environment(&mut command, shell);
    }
    let child = command
        .spawn()
        .with_context(|| format!("start Dima daemon {}", dim_bin.display()))?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    let mut child = child;
    loop {
        if dim_rpc::endpoint_ready(socket).await {
            let _ = fs::write(&identity_path, format!("{identity}\n"));
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            return Err(anyhow!(
                "Dima daemon exited with {status}; see {}",
                log_path.display()
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "Dima daemon did not create {} within 90s; see {}",
                socket.display(),
                log_path.display()
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Dima reads this variable once at App Server startup and puts it at the
/// front of every model request's `User-Agent`
/// (`dim-app-server/src/cli.rs::user_agent_from_environment`). Keeping the
/// default here, rather than only in the `.app` launcher, also covers
/// `cargo run` and isolated smoke homes.
fn daemon_user_agent() -> String {
    let candidate = env::var("DIM_USER_AGENT")
        .ok()
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 512
                && value.chars().all(|ch| ch.is_ascii_graphic() || ch == ' ')
        })
        .unwrap_or_else(|| format!("hiq/{}", env!("CARGO_PKG_VERSION")));
    candidate
}

fn binary_version(bin: &Path) -> Option<String> {
    let mut command = Command::new(bin);
    command.arg("--version").stdin(Stdio::null());
    hiq_capabilities::hide_console(&mut command);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.split_whitespace()
        .find(|token| {
            let token = token.trim_start_matches('v');
            token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) && token.contains('.')
        })
        .map(str::to_owned)
}

fn normalized_version(version: &str) -> String {
    version
        .trim_start_matches('v')
        .split('+')
        .next()
        .unwrap_or(version)
        .split("-source")
        .next()
        .unwrap_or(version)
        .to_owned()
}

async fn daemon_version(socket: &Path) -> Option<String> {
    let (client, _incoming) =
        DimClient::connect(socket, "hiq-daemon-version", Duration::from_secs(5))
            .await
            .ok()?;
    client.server_version().await
}

async fn stop_daemon_if_idle(socket: &Path) -> Result<()> {
    let (client, _incoming) =
        DimClient::connect(socket, "hiq-daemon-switch", Duration::from_secs(5)).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        match client.rpc("daemon.shutdown", json!({"ifIdle": true})).await {
            Ok(_) => break,
            Err(error) if error.to_string().contains("daemon_busy") => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(error);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => return Err(error),
        }
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while dim_rpc::endpoint_ready(socket).await {
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "idle Dima daemon accepted shutdown but did not close {}",
                socket.display()
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

fn is_rpc_mode(args: &[String]) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == "--mode" && pair[1] == "rpc")
}

async fn handle_mcp_cli(args: &[String]) -> Result<()> {
    match args {
        [command, action] if command == "list" && action == "--json" => {
            let result = mcp_catalog(None).await;
            match result {
                Ok(catalog) => {
                    // Keep the legacy `pi mcp list --json` shape: Orbit may
                    // still probe this before it opens the window.
                    let servers = catalog
                        .get("servers")
                        .and_then(Value::as_array)
                        .map(|servers| {
                            servers
                                .iter()
                                .filter_map(|server| {
                                    Some(json!({
                                        "name": server.get("id")?.as_str()?,
                                        "state": if server.get("enabled").and_then(Value::as_bool).unwrap_or(false) {
                                            "unknown"
                                        } else {
                                            "disabled"
                                        },
                                        "tools": [],
                                        "resources": 0,
                                        "resourceTemplates": 0,
                                    }))
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    let errors = catalog
                        .get("invalid")
                        .and_then(Value::as_array)
                        .map(|invalid| {
                            invalid
                                .iter()
                                .filter_map(|entry| entry.get("error").and_then(Value::as_str))
                                .map(str::to_string)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    println!(
                        "{}",
                        json!({
                            "servers": servers,
                            "errors": errors,
                        })
                    );
                }
                Err(error) => {
                    println!(
                        "{}",
                        json!({
                            "servers": [],
                            "errors": [format!("{error:#}")],
                        })
                    );
                }
            }
            Ok(())
        }
        [command, cwd] if command == "catalog" => {
            let cwd = (!cwd.is_empty()).then_some(cwd.as_str());
            emit_mcp_once(mcp_catalog(cwd).await)
        }
        [command, cwd] if command == "snapshot" => {
            let cwd = (!cwd.is_empty()).then_some(cwd.as_str());
            emit_mcp_once(mcp_snapshot(cwd).await)
        }
        [command, cwd] if command == "probe" => {
            let cwd = (!cwd.is_empty()).then_some(cwd.as_str());
            emit_mcp_once(mcp_probe(cwd).await)
        }
        [command, cwd] if command == "import-pi" => {
            let cwd = (!cwd.is_empty()).then_some(cwd.as_str());
            emit_mcp_once(mcp_import_pi(cwd).await)
        }
        [command, method, params] if command == "rpc" => {
            let params: Value = serde_json::from_str(params).unwrap_or_else(|_| json!({}));
            emit_mcp_once(mcp_call(method, params).await)
        }
        _ => {
            eprintln!("hiq-orbit-dim: unsupported mcp command: {args:?}");
            std::process::exit(2);
        }
    }
}

async fn handle_plugin_cli(args: &[String]) -> Result<()> {
    match args {
        [command] if command == "list" => {
            emit_plugin_once(plugin_call("plugin.list", json!({})).await)
        }
        [command, method, params] if command == "call" => {
            let params: Value = serde_json::from_str(params).unwrap_or_else(|_| json!({}));
            validate_plugin_install(method, &params)?;
            emit_plugin_once(plugin_call(method, params).await)
        }
        _ => {
            eprintln!("hiq-orbit-dim: unsupported plugin command: {args:?}");
            std::process::exit(2);
        }
    }
}

/// One process-boundary entry point for the capabilities that are not part of
/// Dima's own RPC protocol. Orbit and the mobile gateway call this instead of
/// reading HIQ's files or spawning sidecars themselves.
async fn handle_capability_cli(args: &[String]) -> Result<()> {
    match args {
        [command, method, params] if command == "call" => {
            let params: Value = serde_json::from_str(params).unwrap_or_else(|_| json!({}));
            emit_plugin_once(capability_call(method, params).await)
        }
        [command] if command == "summary" => emit_plugin_once(capability_summary()),
        [command, params] if command == "snapshot" => {
            let params: Value = serde_json::from_str(params).unwrap_or_else(|_| json!({}));
            emit_plugin_once(capability_snapshot(&params))
        }
        _ => {
            eprintln!("hiq-orbit-dim: unsupported capability command: {args:?}");
            std::process::exit(2);
        }
    }
}

async fn capability_call(method: &str, params: Value) -> Result<Value> {
    match method {
        "memory.list" => {
            let store = MemoryStore::from_env();
            let scope = memory_scope(&params)?;
            let entries = store.list(&scope)?;
            Ok(json!({
                "scope": memory_scope_label(&scope),
                "path": store.path(&scope),
                "entries": entries,
            }))
        }
        "memory.read" => {
            let store = MemoryStore::from_env();
            let ids = string_array(&params, "ids");
            let persona_id = params.get("personaId").and_then(Value::as_str);
            let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            let entries = store
                .read(&ids, persona_id, cwd.as_deref())?
                .into_iter()
                .map(|(scope, entry)| json!({"scope": scope, "entry": entry}))
                .collect::<Vec<_>>();
            Ok(json!({ "entries": entries }))
        }
        "memory.write" => {
            let store = MemoryStore::from_env();
            let scope = memory_scope(&params)?;
            let kind = params
                .get("type")
                .and_then(Value::as_str)
                .and_then(MemoryType::parse);
            let tier = params
                .get("tier")
                .and_then(Value::as_str)
                .map(|value| {
                    MemoryTier::parse(value)
                        .ok_or_else(|| anyhow!("memory.write 的 tier 只能是 core|index|archive"))
                })
                .transpose()?;
            let id = params.get("id").and_then(Value::as_str);
            if kind.is_none() && id.is_none() {
                return Err(anyhow!(
                    "memory.write 需要 type=user|feedback|project|reference"
                ));
            }
            let write = store.write(
                &scope,
                id,
                MemoryInput {
                    kind,
                    tier,
                    title: params
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    body: params
                        .get("body")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                },
            )?;
            Ok(json!({"created": write.created, "entry": write.entry}))
        }
        "memory.delete" => {
            let store = MemoryStore::from_env();
            let scope = memory_scope(&params)?;
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("memory.delete 需要 id"))?;
            Ok(json!({"removed": store.delete(&scope, id)?}))
        }
        "memory.index" => {
            let store = MemoryStore::from_env();
            let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            Ok(json!({
                "index": store.index_block(
                    params.get("personaId").and_then(Value::as_str),
                    cwd.as_deref(),
                )?
            }))
        }
        "persona.list" => {
            let store = PersonaStore::from_env();
            store.ensure_builtins()?;
            let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            let personas = store
                .list(cwd.as_deref())?
                .iter()
                .map(Persona::to_json)
                .collect::<Vec<_>>();
            Ok(json!({"personas": personas}))
        }
        "persona.get" => {
            let store = PersonaStore::from_env();
            let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("persona.get 需要 id"))?;
            Ok(json!({
                "persona": store.get(id, cwd.as_deref())?.map(|persona| persona.to_json())
            }))
        }
        "persona.save" => {
            let store = PersonaStore::from_env();
            let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            let mut persona = persona_from_json(&params["persona"])?;
            if persona.id.trim().is_empty() {
                persona.id = slug(&persona.name);
            }
            store.save(&persona, cwd.as_deref())?;
            if let Some(enabled) = params.get("enabled").and_then(Value::as_bool) {
                store.set_enabled(&persona.id, enabled)?;
            }
            if params.get("default").and_then(Value::as_bool) == Some(true) {
                store.set_default_in(Some(&persona.id), cwd.as_deref())?;
            }
            Ok(json!({"persona": persona.to_json()}))
        }
        "persona.enable" => {
            let store = PersonaStore::from_env();
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("persona.enable 需要 id"))?;
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| anyhow!("persona.enable 需要 enabled"))?;
            store.set_enabled(id, enabled)?;
            Ok(json!({"id": id, "enabled": enabled}))
        }
        "persona.default" => {
            let store = PersonaStore::from_env();
            let id = params.get("id").and_then(Value::as_str);
            let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            store.set_default_in(id, cwd.as_deref())?;
            Ok(json!({"default": id}))
        }
        "persona.delete" => {
            let store = PersonaStore::from_env();
            let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("persona.delete 需要 id"))?;
            if id.is_empty()
                || id.len() > 64
                || !id
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
            {
                return Err(anyhow!("角色 id 不安全：{id}"));
            }
            let mut removed = Vec::new();
            let global = store.global_dir().join(format!("{id}.md"));
            if fs::remove_file(&global).is_ok() {
                removed.push(global);
            }
            if let Some(cwd) = cwd {
                let project = store.project_dir(&cwd).join(format!("{id}.md"));
                if fs::remove_file(&project).is_ok() {
                    removed.push(project);
                }
            }
            store.set_enabled(id, false)?;
            if store.default_id().ok().flatten().as_deref() == Some(id) {
                store.set_default(None)?;
            }
            Ok(json!({"removed": removed}))
        }
        "trust.init" => {
            let store = trust_store(&params)?;
            let init = store.ensure_initialized()?;
            Ok(json!({
                "init": init,
                "snapshot": store.snapshot()?,
            }))
        }
        "trust.snapshot" => {
            let store = trust_store(&params)?;
            store.ensure_initialized()?;
            Ok(json!(store.snapshot()?))
        }
        "trust.promote" => {
            let store = trust_store(&params)?;
            store.ensure_initialized()?;
            let snapshot = store.promote(AdvancementRequest {
                task_class: required_string(&params, "taskClass")?,
                level: trust_level(&params, "level")?,
                answers: string_array(&params, "answers"),
                reason: optional_string(&params, "reason"),
                owner_confirmed: params
                    .get("ownerConfirmed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                automation_acknowledged: params
                    .get("automationAcknowledged")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })?;
            Ok(json!(snapshot))
        }
        "trust.demote" => {
            let store = trust_store(&params)?;
            store.ensure_initialized()?;
            let snapshot = store.demote(DemotionRequest {
                task_class: required_string(&params, "taskClass")?,
                level: trust_level(&params, "level")?,
                reason: required_string(&params, "reason")?,
                owner_confirmed: params
                    .get("ownerConfirmed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })?;
            Ok(json!(snapshot))
        }
        "trust.record_evidence" => {
            let store = trust_store(&params)?;
            store.ensure_initialized()?;
            let snapshot = store.record_evidence(EvidenceRequest {
                task_class: required_string(&params, "taskClass")?,
                claim: required_string(&params, "claim")?,
                commands: string_array(&params, "commands"),
                environment: required_string(&params, "environment")?,
                result: required_string(&params, "result")?,
                skipped: string_array(&params, "skipped"),
                revision: required_string(&params, "revision")?,
                verdict: required_string(&params, "verdict")?,
            })?;
            Ok(json!(snapshot))
        }
        "trust.approve_skill" => {
            let store = trust_store(&params)?;
            store.ensure_initialized()?;
            let path = required_string(&params, "path")?;
            Ok(json!(store.approve_skill(Path::new(&path))?))
        }
        "trust.revoke_skill" => {
            let store = trust_store(&params)?;
            store.ensure_initialized()?;
            let path = required_string(&params, "path")?;
            Ok(json!(store.revoke_skill(Path::new(&path))?))
        }
        "routine.list" => {
            let client = routine_client().await?;
            let value = client.rpc("schedule.list", json!({})).await?;
            Ok(value)
        }
        "routine.save" => {
            let mut job = params
                .get("job")
                .cloned()
                .ok_or_else(|| anyhow!("routine.save 需要 job"))?;
            let cwd = trust_cwd(&params)?;
            let task_class = required_string(&params, "taskClass")?;
            ensure_routine_trust(&cwd, &task_class)?;
            let prompt = job
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if prompt.len() > 32 * 1024 {
                return Err(anyhow!("routine prompt 最多 32 KiB"));
            }
            validate_routine_schedule(
                job.get("schedule")
                    .ok_or_else(|| anyhow!("routine.save 需要 job.schedule"))?,
            )?;
            if job.get("target").is_none() {
                job["target"] = json!({"kind": "launch", "cwd": cwd});
            }
            let mut request = json!({"job": job});
            if let Some(revision) = params.get("revision").and_then(Value::as_u64) {
                request["revision"] = json!(revision);
            }
            let client = routine_client().await?;
            Ok(client.rpc("schedule.save", request).await?)
        }
        "routine.delete" => {
            let client = routine_client().await?;
            Ok(client
                .rpc(
                    "schedule.delete",
                    json!({"job_id": required_string(&params, "jobId")?}),
                )
                .await?)
        }
        "routine.enable" => {
            let client = routine_client().await?;
            Ok(client
                .rpc(
                    "schedule.set_enabled",
                    json!({
                        "job_id": required_string(&params, "jobId")?,
                        "enabled": params.get("enabled").and_then(Value::as_bool)
                            .ok_or_else(|| anyhow!("routine.enable 需要 enabled"))?,
                    }),
                )
                .await?)
        }
        "routine.run_now" => {
            let client = routine_client().await?;
            Ok(client
                .rpc(
                    "schedule.run_now",
                    json!({"job_id": required_string(&params, "jobId")?}),
                )
                .await?)
        }
        "routine.history" => {
            let client = routine_client().await?;
            let mut request = json!({"job_id": required_string(&params, "jobId")?});
            if let Some(limit) = params.get("limit").and_then(Value::as_u64) {
                request["limit"] = json!(limit);
            }
            Ok(client.rpc("schedule.history", request).await?)
        }
        "external.list" => {
            let store = ExternalAgentStore::from_env();
            Ok(json!({"agents": store.list()}))
        }
        "external.tasks" => {
            let store = ExternalAgentStore::from_env();
            let tasks = store
                .list_tasks()
                .into_iter()
                .filter_map(|task| {
                    let status = store.status(&task.id).ok()?;
                    Some(json!({
                        "task": status.task,
                        "state": status.state,
                        "exitCode": status.exit_code,
                    }))
                })
                .collect::<Vec<_>>();
            Ok(json!({"tasks": tasks}))
        }
        "external.start" => {
            let store = ExternalAgentStore::from_env();
            let agent = params
                .get("agent")
                .and_then(Value::as_str)
                .and_then(AgentKind::parse)
                .ok_or_else(|| anyhow!("external.start 需要 agent=codex|claude|pi|opencode"))?;
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .ok_or_else(|| anyhow!("external.start 需要 cwd"))?;
            let prompt = params
                .get("prompt")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("external.start 需要 prompt"))?;
            let permission = AgentPermission::from_access_mode(
                params
                    .get("accessMode")
                    .and_then(Value::as_str)
                    .unwrap_or("supervised"),
            );
            Ok(json!({"task": store.start(agent, &cwd, prompt, permission)?}))
        }
        "external.status" => {
            let store = ExternalAgentStore::from_env();
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("external.status 需要 id"))?;
            Ok(json!(store.status(id)?))
        }
        "external.read" => {
            let store = ExternalAgentStore::from_env();
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("external.read 需要 id"))?;
            let max = params
                .get("maxBytes")
                .and_then(Value::as_u64)
                .unwrap_or(64 * 1024) as usize;
            Ok(json!({"output": store.read(id, max)?}))
        }
        "external.cancel" => {
            let store = ExternalAgentStore::from_env();
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("external.cancel 需要 id"))?;
            store.cancel(id)?;
            Ok(json!({"cancelled": id}))
        }
        "computer.status" => computer_status(),
        "computer.permissions" => {
            let Some(binary) = discover_agent_desktop() else {
                return Ok(json!({
                    "available": false,
                    "ready": false,
                    "permission": "missing",
                    "permissions": permission_report(&Value::Null),
                    "output": "agent-desktop 未安装",
                }));
            };
            let mut command = Command::new(&binary);
            command.arg("permissions");
            hiq_capabilities::hide_console(&mut command);
            let output = match command.output() {
                Ok(output) => output,
                Err(error) => {
                    return Ok(json!({
                        "available": true,
                        "ready": false,
                        "permission": "error",
                        "permissions": permission_report(&Value::Null),
                        "path": binary,
                        "error": format!("无法运行 agent-desktop permissions: {error}"),
                    }));
                }
            };
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            let mut report = computer_status_from_stdout(&stdout);
            report["available"] = json!(true);
            report["status"] = json!(output.status.success());
            if !output.status.success() {
                report["ready"] = json!(false);
                report["permission"] = json!("error");
                report["error"] = json!(if stderr.trim().is_empty() {
                    stdout.trim().to_string()
                } else {
                    stderr.trim().to_string()
                });
            }
            Ok(report)
        }
        "computer.open_permissions" => {
            let Some(binary) = discover_agent_desktop() else {
                return Ok(json!({"available": false, "output": "agent-desktop 未安装"}));
            };
            // `permissions --guide` is a GUI helper. Detach all three stdio
            // channels so its JSON envelope can never be appended to the
            // bridge's RPC response and produce "trailing characters".
            let mut command = Command::new(binary);
            command
                .args(["permissions", "--guide"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            hiq_capabilities::hide_console(&mut command);
            command.spawn().context("打开辅助功能授权引导")?;
            Ok(json!({"opened": true}))
        }
        "browser.status" => browser_status(),
        "mobile.status" => mobile_status(),
        "mobile.start" => mobile_start(&params),
        "mobile.stop" => mobile_stop(),
        "mobile.refresh_join" => mobile_refresh_join(),
        "mobile.decide" => mobile_decide(&params),
        other => Err(anyhow!("unsupported HIQ capability: {other}")),
    }
}

fn capability_summary() -> Result<Value> {
    let persona_store = PersonaStore::from_env();
    persona_store.ensure_builtins()?;
    let personas = persona_store.list(None)?;
    let default_persona = persona_store.default_id()?;
    let memory = MemoryStore::from_env();
    let memory_entries = memory
        .list(&MemoryScope::Global)
        .map(|e| e.len())
        .unwrap_or(0);
    let agents = ExternalAgentStore::from_env().list();
    let computer = computer_status()?;
    let browser = browser_status()?;
    let mobile = mobile_status()?;
    Ok(json!({
        "personas": personas.len(),
        "defaultPersona": default_persona,
        "memoryEntries": memory_entries,
        "externalAgents": agents,
        "computerUse": computer,
        "browser": browser,
        "mobile": mobile,
    }))
}

/// One process-boundary read for the Capabilities settings page. Listing
/// personas, every memory scope and external tasks separately would spawn six
/// bridge processes on every repaint; this keeps the page's refresh atomic.
fn capability_snapshot(params: &Value) -> Result<Value> {
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let persona_store = PersonaStore::from_env();
    persona_store.ensure_builtins()?;
    let personas = persona_store.list(Some(&cwd))?;
    let default_persona = persona_store.default_id()?;
    let memory = MemoryStore::from_env();
    let global = memory.list(&MemoryScope::Global)?;
    let project = memory.list(&MemoryScope::Project { root: cwd.clone() })?;
    let role_scope = personas
        .iter()
        .find(|persona| Some(&persona.id) == default_persona.as_ref())
        .map(|persona| MemoryScope::Role {
            persona_id: persona.id.clone(),
        });
    let role = match role_scope {
        Some(scope) => memory.list(&scope)?,
        None => Vec::new(),
    };
    let store = ExternalAgentStore::from_env();
    let tasks = store
        .list_tasks()
        .into_iter()
        .filter_map(|task| {
            let status = store.status(&task.id).ok()?;
            Some(json!({
                "task": status.task,
                "state": status.state,
                "exitCode": status.exit_code,
                "outputTail": status.output_tail,
            }))
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "cwd": cwd,
        "personas": personas.iter().map(Persona::to_json).collect::<Vec<_>>(),
        "defaultPersona": default_persona,
        "memory": {
            "global": global,
            "role": role,
            "project": project,
        },
        "externalAgents": store.list(),
        "externalTasks": tasks,
        "computer": computer_status()?,
        "browser": browser_status()?,
        "mobile": mobile_status()?,
    }))
}

fn memory_scope(params: &Value) -> Result<MemoryScope> {
    match params
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("global")
    {
        "global" => Ok(MemoryScope::Global),
        "role" => Ok(MemoryScope::Role {
            persona_id: params
                .get("personaId")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| anyhow!("role 作用域需要 personaId"))?
                .to_string(),
        }),
        "project" => Ok(MemoryScope::Project {
            root: params
                .get("cwd")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .ok_or_else(|| anyhow!("project 作用域需要 cwd"))?,
        }),
        other => Err(anyhow!("未知记忆作用域：{other}")),
    }
}

fn memory_scope_label(scope: &MemoryScope) -> String {
    match scope {
        MemoryScope::Global => "global".into(),
        MemoryScope::Role { persona_id } => format!("role:{persona_id}"),
        MemoryScope::Project { root } => format!("project:{}", root.display()),
    }
}

fn string_array(params: &Value, key: &str) -> Vec<String> {
    params
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn optional_string(params: &Value, key: &str) -> String {
    params
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn required_string(params: &Value, key: &str) -> Result<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("缺少 {key}"))
}

fn trust_cwd(params: &Value) -> Result<PathBuf> {
    params
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(|| env::current_dir().context("读取当前工作区"))
}

fn trust_store(params: &Value) -> Result<TrustStore> {
    Ok(TrustStore::new(trust_cwd(params)?))
}

fn trust_level(params: &Value, key: &str) -> Result<TrustLevel> {
    let value = params.get(key).ok_or_else(|| anyhow!("缺少 {key}"))?;
    let level = match value {
        Value::Number(number) => number
            .as_u64()
            .and_then(|level| u8::try_from(level).ok())
            .ok_or_else(|| anyhow!("{key} 必须是 0..=7")),
        Value::String(text) => TrustLevel::parse(text)
            .map(|level| level.as_u8())
            .map_err(|error: TrustError| anyhow!(error.to_string())),
        _ => Err(anyhow!("{key} 必须是 0..=7")),
    }?;
    TrustLevel::new(level).map_err(|error| anyhow!(error.to_string()))
}

fn ensure_routine_trust(cwd: &Path, task_class: &str) -> Result<()> {
    let store = TrustStore::new(cwd);
    store.ensure_initialized()?;
    let snapshot = store.snapshot()?;
    let entry = snapshot
        .policy
        .get(task_class)
        .ok_or_else(|| anyhow!("未知任务类：{task_class}"))?;
    if entry.ceiling < TrustLevel::L6 {
        return Err(anyhow!(
            "任务类 {task_class} 当前是 {}；routine 需要 L6 Bounded automation，\
             请先在 Trust Ladder 晋升该任务类",
            entry.ceiling.label()
        ));
    }
    Ok(())
}

fn validate_routine_schedule(schedule: &Value) -> Result<()> {
    let object = schedule
        .as_object()
        .ok_or_else(|| anyhow!("routine.schedule 必须是对象"))?;
    let forms = ["cron", "every_minutes", "at"]
        .iter()
        .filter(|key| object.contains_key(**key))
        .count();
    if forms != 1 {
        return Err(anyhow!(
            "routine.schedule 只能三选一：cron、every_minutes 或 at"
        ));
    }
    if let Some(every) = object.get("every_minutes") {
        let minutes = every
            .as_u64()
            .ok_or_else(|| anyhow!("every_minutes 必须是正整数"))?;
        if minutes < 60 {
            return Err(anyhow!("routine 最小间隔是 60 分钟，当前是 {minutes} 分钟"));
        }
        return Ok(());
    }
    if object.contains_key("at") {
        return Ok(());
    }
    let expression = object
        .get("cron")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("cron 不能为空"))?;
    let zone = match object.get("tz").and_then(Value::as_str) {
        Some(name) => {
            jiff::tz::TimeZone::get(name).map_err(|error| anyhow!("无效时区 {name}: {error}"))?
        }
        None => jiff::tz::TimeZone::system(),
    };
    let cron =
        Cron::from_str(expression).map_err(|error| anyhow!("无效 cron {expression}: {error}"))?;
    let start = Timestamp::now().to_zoned(zone);
    let first = cron
        .find_next_occurrence(&start, false)
        .map_err(|error| anyhow!("计算 cron 下一次运行失败: {error}"))?;
    let second = cron
        .find_next_occurrence(&first, false)
        .map_err(|error| anyhow!("计算 cron 第二次运行失败: {error}"))?;
    let gap_minutes = (second.timestamp().as_second() - first.timestamp().as_second()) / 60;
    if gap_minutes < 60 {
        return Err(anyhow!(
            "routine 最小间隔是 60 分钟；cron {expression} 的最近间隔是 {gap_minutes} 分钟"
        ));
    }
    Ok(())
}

fn persona_from_json(value: &Value) -> Result<Persona> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| anyhow!("persona.name 不能为空"))?;
    let source = match value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("global")
    {
        "project" => PersonaSource::Project,
        _ => PersonaSource::Global,
    };
    let tools = value.get("tools").and_then(Value::as_array).map(|tools| {
        tools
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>()
    });
    Ok(Persona {
        id: value
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        name: name.to_string(),
        description: value
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        model: value
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.trim().is_empty())
            .map(str::to_string),
        workspace: value
            .get("workspace")
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from),
        tools,
        when_to_use: value
            .get("whenToUse")
            .or_else(|| value.get("when_to_use"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        prompt: value
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        enabled: value
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        source,
    })
}

fn discover_agent_desktop() -> Option<PathBuf> {
    if let Some(path) = env::var_os("HIQ_AGENT_DESKTOP_BIN").map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
    }
    let executable_dir = env::current_exe().ok()?.parent()?.to_path_buf();
    let name = executable_name("agent-desktop");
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

/// Normalize one permission entry from agent-desktop's JSON. The CLI emits
/// `{"state":"granted"}` today; older builds returned a bare string, so both
/// shapes are accepted and neither leaks into the settings page as raw JSON.
fn permission_entry(value: Option<&Value>) -> Value {
    let state = value
        .and_then(|value| {
            value
                .get("state")
                .and_then(Value::as_str)
                .or_else(|| value.as_str())
        })
        .unwrap_or("unknown");
    let detail = value
        .and_then(|value| value.get("detail"))
        .and_then(Value::as_str)
        .filter(|detail| !detail.trim().is_empty());
    match detail {
        Some(detail) => json!({"state": state, "detail": detail}),
        None => json!({"state": state}),
    }
}

/// Read the nested permission block from either `status` (`data.permissions`)
/// or `permissions` (`data`) output. Accessibility is the permission the AX
/// action loop actually needs; screen recording only gates screenshots, so it
/// must not make a working adapter look unavailable (the original UI bug).
fn permission_report(data: &Value) -> Value {
    let source = data.get("permissions").unwrap_or(data);
    json!({
        "accessibility": permission_entry(source.get("accessibility")),
        "screen_recording": permission_entry(source.get("screen_recording")),
        "automation": permission_entry(source.get("automation")),
    })
}

fn agent_desktop_envelope(stdout: &str) -> Option<Value> {
    let envelope: Value = serde_json::from_str(stdout.trim()).ok()?;
    envelope.get("data").cloned()
}

fn computer_status_from_stdout(stdout: &str) -> Value {
    let Some(data) = agent_desktop_envelope(stdout) else {
        return json!({
            "available": true,
            "ready": false,
            "permission": "unknown",
            "permissions": permission_report(&Value::Null),
            "output": stdout.trim(),
            "error": "agent-desktop status 输出不是可解析的 JSON",
        });
    };
    let permissions = permission_report(&data);
    let accessibility = permissions
        .pointer("/accessibility/state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let permission = match accessibility {
        "granted" => "granted",
        "denied" => "denied",
        _ => "unknown",
    };
    json!({
        "available": true,
        "ready": accessibility == "granted",
        "permission": permission,
        "adapterVersion": data.get("version").and_then(Value::as_str),
        "sessionId": data.get("session_id").and_then(Value::as_str),
        "platform": data.get("platform").and_then(Value::as_str),
        "permissions": permissions,
        "output": stdout.trim(),
    })
}

fn computer_status() -> Result<Value> {
    let Some(binary) = discover_agent_desktop() else {
        return Ok(json!({
            "available": false,
            "ready": false,
            "permission": "missing",
            "permissions": permission_report(&Value::Null),
            "output": "agent-desktop 未安装；桌面动作不可用",
        }));
    };
    let mut command = Command::new(&binary);
    command.arg("status");
    hiq_capabilities::hide_console(&mut command);
    let output = match command.output() {
        Ok(output) => output,
        Err(error) => {
            return Ok(json!({
                "available": true,
                "ready": false,
                "permission": "error",
                "permissions": permission_report(&Value::Null),
                "path": binary,
                "error": format!("无法运行 agent-desktop status: {error}"),
            }));
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let mut report = computer_status_from_stdout(&stdout);
    report["path"] = json!(binary);
    report["status"] = json!(output.status.success());
    if !output.status.success() {
        report["ready"] = json!(false);
        report["permission"] = json!("error");
        report["error"] = json!(if stderr.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            stderr.trim().to_string()
        });
    }
    Ok(report)
}

fn browser_status() -> Result<Value> {
    let path = env::var_os("HIQ_CHROME_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            [
                PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
                PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
            ]
            .into_iter()
            .find(|path| path.is_file())
        });
    Ok(match path {
        Some(path) => json!({"available": true, "path": path}),
        None => json!({
            "available": false,
            "output": "未找到 Chrome/Chromium；浏览器工具会在调用时报告",
        }),
    })
}

fn gateway_state_path() -> PathBuf {
    hiq_home().join("gateway").join("state.json")
}

fn mobile_status() -> Result<Value> {
    let path = gateway_state_path();
    let state = match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({})),
        Err(_) => json!({}),
    };
    let pid = state.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
    let running = pid > 0 && pid_alive(pid);
    let session = fs::read_to_string(hiq_home().join("gateway").join("session.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    let relay_state = fs::read_to_string(hiq_home().join("gateway").join("relay-state.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| json!({}));
    let mut relay = if relay_state.is_object() {
        relay_state
    } else {
        json!({})
    };
    // `relay-state.json` only exists while the gateway is running. The saved
    // config is the source of truth for the URL, so a stopped gateway does not
    // make the settings page look like relay mode was never configured.
    let relay_config = fs::read_to_string(hiq_home().join("gateway").join("config.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    if let Some(url) = relay_config
        .pointer("/relay/url")
        .and_then(Value::as_str)
        .filter(|url| !url.trim().is_empty())
    {
        relay["url"] = Value::String(url.to_string());
        relay["configured"] = Value::Bool(true);
    }
    Ok(json!({
        "running": running,
        "pid": pid,
        "state": state,
        "pairing": session.get("pairingUrl"),
        "publicUrl": session.get("publicUrl"),
        "relay": relay,
    }))
}

fn mobile_start(params: &Value) -> Result<Value> {
    let config_changed = apply_relay_config(params)?;
    let current = mobile_status()?;
    if current.get("running").and_then(Value::as_bool) == Some(true) {
        if !config_changed {
            return Ok(current);
        }
        mobile_stop()?;
    }
    let executable_dir = env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let binary = discover_sidecar(&executable_dir, "hiq-gateway")
        .ok_or_else(|| anyhow!("找不到 hiq-gateway；请先构建或打包"))?;
    let home = hiq_home().join("gateway");
    fs::create_dir_all(&home)?;
    let log = home.join("launch.log");
    let stdout = OpenOptions::new().create(true).append(true).open(&log)?;
    let stderr = stdout.try_clone()?;
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let mut command = Command::new(&binary);
    command
        .arg("--bind")
        .arg("0.0.0.0")
        .arg("--port")
        .arg("0")
        .arg("--cwd")
        .arg(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    hiq_capabilities::hide_console(&mut command);
    let child = command
        .spawn()
        .with_context(|| format!("启动 {}", binary.display()))?;
    let state = json!({
        "pid": child.id(),
        "startedAt": session_store::now_millis(),
        "cwd": cwd,
        "log": log,
        "binary": binary,
    });
    fs::write(&gateway_state_path(), serde_json::to_vec_pretty(&state)?)?;
    for _ in 0..60 {
        if fs::read_to_string(home.join("session.json")).is_ok() {
            return mobile_status();
        }
        if !pid_alive(child.id()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(anyhow!(
        "hiq-gateway 没有在 6 秒内写出配对信息；日志：{}",
        log.display()
    ))
}

fn mobile_stop() -> Result<Value> {
    let state = fs::read_to_string(gateway_state_path()).ok();
    let pid = state
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| value.get("pid").and_then(Value::as_u64))
        .unwrap_or(0) as u32;
    if pid > 0 && pid_alive(pid) {
        terminate_pid(pid, false);
        for _ in 0..20 {
            if !pid_alive(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if pid_alive(pid) {
            terminate_pid(pid, true);
        }
    }
    let _ = fs::remove_file(gateway_state_path());
    let home = hiq_home().join("gateway");
    #[cfg(unix)]
    let _ = fs::remove_file(gateway_control_endpoint(&home));
    let _ = fs::remove_file(home.join("relay-state.json"));
    Ok(json!({"stopped": pid}))
}

fn mobile_refresh_join() -> Result<Value> {
    relay_control(json!({"action": "refresh_join"}))
}

fn mobile_decide(params: &Value) -> Result<Value> {
    let request_id = params
        .get("requestId")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("缺少 requestId"))?;
    let approve = params
        .get("approve")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    relay_control(json!({
        "action": "decide",
        "requestId": request_id,
        "approve": approve,
    }))
}

/// The gateway owns the relay socket. The bridge stays a thin synchronous
/// process, so it asks through the 0600 control socket instead of duplicating
/// the connector state machine or opening a second owner connection.
#[cfg(unix)]
fn relay_control(mut request: Value) -> Result<Value> {
    let path = hiq_home().join("gateway").join("control.sock");
    let stream = UnixStream::connect(&path)
        .with_context(|| format!("连接手机网关控制通道：{}", path.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(25)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut writer = stream.try_clone()?;
    if !request.is_object() {
        request = json!({"action": request});
    }
    writeln!(writer, "{request}")?;
    writer.flush()?;
    let mut reader = StdBufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim().is_empty() {
        return Err(anyhow!("手机网关没有响应"));
    }
    let reply: Value = serde_json::from_str(line.trim())?;
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(anyhow!(
            "{}",
            reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("手机网关返回错误")
        ));
    }
    Ok(reply.get("value").cloned().unwrap_or(Value::Null))
}

#[cfg(windows)]
fn relay_control(request: Value) -> Result<Value> {
    let path = gateway_control_endpoint(&hiq_home().join("gateway"));
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(relay_control_pipe(&path, request));
    });
    match receiver.recv_timeout(Duration::from_secs(25)) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(anyhow!("手机网关控制通道响应超时")),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(anyhow!("手机网关控制通道已断开"))
        }
    }
}

#[cfg(windows)]
fn relay_control_pipe(path: &Path, mut request: Value) -> Result<Value> {
    let mut stream = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("连接手机网关控制通道：{}", path.display()))?;
    if !request.is_object() {
        request = json!({"action": request});
    }
    writeln!(stream, "{request}")?;
    stream.flush()?;
    let mut reader = StdBufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim().is_empty() {
        return Err(anyhow!("手机网关没有响应"));
    }
    let reply: Value = serde_json::from_str(line.trim())?;
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(anyhow!(
            "{}",
            reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("手机网关返回错误")
        ));
    }
    Ok(reply.get("value").cloned().unwrap_or(Value::Null))
}

/// Write or clear the relay block before the gateway starts.
///
/// Presence of `relayUrl`/`relayCredential` in the command means the UI owns
/// the value. Both empty removes the file (LAN-only mode); both absent keeps
/// whatever the user configured earlier. An empty credential is allowed only
/// when the URL is unchanged: the UI never echoes the stored secret, so this
/// is how "leave the credential field blank" keeps working.
fn apply_relay_config(params: &Value) -> Result<bool> {
    let has_url = params.get("relayUrl").is_some();
    let has_credential = params.get("relayCredential").is_some();
    if !has_url && !has_credential {
        return Ok(false);
    }
    let url = params
        .get("relayUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut credential = params
        .get("relayCredential")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let path = hiq_home().join("gateway").join("config.json");
    if url.is_empty() && credential.is_empty() {
        if path.exists() {
            fs::remove_file(&path)?;
            return Ok(true);
        }
        return Ok(false);
    }
    if url.is_empty() {
        return Err(anyhow!("填写中继地址，或者把地址和凭证都留空以切回局域网"));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(anyhow!("中继地址必须以 http:// 或 https:// 开头"));
    }
    let url = url.trim_end_matches('/').to_string();
    let existing = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    if credential.is_empty() {
        let existing_url = existing
            .pointer("/relay/url")
            .and_then(Value::as_str)
            .map(|value| value.trim_end_matches('/'))
            .unwrap_or_default();
        let existing_credential = existing
            .pointer("/relay/credential")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if existing_url != url || existing_credential.is_empty() {
            return Err(anyhow!(
                "第一次连接这个中继必须填写主人凭证；凭证只在同一地址重连时可以留空"
            ));
        }
        credential = existing_credential.to_string();
    }
    let next = json!({"relay": {"url": url, "credential": credential}});
    let next_text = serde_json::to_string_pretty(&next)?;
    let changed = existing != next;
    if changed {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, next_text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(temporary, path)?;
    }
    Ok(changed)
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let mut command = Command::new("tasklist");
        command
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        hiq_capabilities::hide_console(&mut command);
        command.output().is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains(&pid.to_string())
        })
    }
}

/// HIQ's official plugin package is `hiq-plugin.json` + a Rust/Go MCP stdio
/// binary. Generic Dima packages may omit it, but a package that declares the
/// HIQ manifest must pass the stricter contract before Dima copies it in.
fn validate_plugin_install(method: &str, params: &Value) -> Result<()> {
    if method != "plugin.install" {
        return Ok(());
    }
    let Some(path) = params.pointer("/source/path").and_then(Value::as_str) else {
        return Ok(());
    };
    match PluginManifest::read(Path::new(path)) {
        Ok(_) | Err(PluginManifestError::Missing) => Ok(()),
        Err(error) => Err(anyhow!("HIQ plugin manifest rejected: {error}")),
    }
}

fn emit_mcp_once(result: Result<Value>) -> Result<()> {
    match result {
        Ok(result) => println!("{}", json!({"ok": true, "result": result})),
        Err(error) => println!("{}", json!({"ok": false, "error": format!("{error:#}")})),
    }
    Ok(())
}

fn emit_plugin_once(result: Result<Value>) -> Result<()> {
    match result {
        Ok(result) => println!("{}", json!({"ok": true, "result": result})),
        Err(error) => println!("{}", json!({"ok": false, "error": format!("{error:#}")})),
    }
    Ok(())
}

async fn mcp_client() -> Result<DimClient> {
    let socket = default_dim_endpoint();
    ensure_dim_daemon(&socket).await?;
    let (client, _incoming) =
        DimClient::connect(&socket, "hiq-mcp-cli", Duration::from_secs(300)).await?;
    Ok(client)
}

async fn routine_client() -> Result<DimClient> {
    let socket = default_dim_endpoint();
    ensure_dim_daemon(&socket).await?;
    let (client, _incoming) =
        DimClient::connect(&socket, "hiq-routine-cli", Duration::from_secs(60)).await?;
    Ok(client)
}

async fn plugin_call(method: &str, params: Value) -> Result<Value> {
    let socket = default_dim_endpoint();
    ensure_dim_daemon(&socket).await?;
    let (client, _incoming) =
        DimClient::connect(&socket, "hiq-plugin-cli", Duration::from_secs(300)).await?;
    let result = client.rpc(method, params).await?;
    if method == "plugin.list" {
        Ok(enrich_plugin_catalog(result))
    } else {
        Ok(result)
    }
}

/// Dima's `plugin.list` reports content kinds, not the language an official
/// HIQ sidecar is built with. The manifest is the authoritative source:
/// `hiq-capabilities::plugin_manifest` accepts only Rust and Go MCP stdio
/// packages. Add the verified value beside each candidate so Orbit can render
/// a badge without reading files or inventing a runtime.
fn enrich_plugin_catalog(value: Value) -> Value {
    let data_root = env::var_os("HIQ_DIM_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_dim_root().join("runtime"))
        .join("plugins");
    enrich_plugin_catalog_with_root(value, &data_root)
}

fn enrich_plugin_catalog_with_root(mut catalog: Value, data_root: &Path) -> Value {
    let Some(items) = catalog.as_array_mut() else {
        return catalog;
    };
    for item in items {
        let Some(candidates) = item.get_mut("candidates").and_then(Value::as_array_mut) else {
            continue;
        };
        for candidate in candidates {
            let Some(id) = candidate.get("id").and_then(Value::as_str) else {
                continue;
            };
            if matches!(id, "builtin" | "default") {
                continue;
            }
            let source_path = candidate
                .pointer("/source/path")
                .and_then(Value::as_str)
                .map(PathBuf::from);
            let directory = source_path
                .filter(|path| path.is_dir())
                .unwrap_or_else(|| data_root.join(id));
            let Ok(manifest) = PluginManifest::read(&directory) else {
                continue;
            };
            candidate["hiqRuntime"] = Value::String(manifest.runtime_label().to_string());
        }
    }
    catalog
}

fn mcp_scope_params(cwd: Option<&str>, id: &str, source: &str) -> Value {
    let mut params = json!({"id": id, "source": source});
    if let Some(cwd) = cwd {
        params["cwd"] = Value::String(cwd.to_string());
    }
    params
}

async fn mcp_catalog(cwd: Option<&str>) -> Result<Value> {
    let client = mcp_client().await?;
    let mut params = json!({});
    if let Some(cwd) = cwd {
        params["cwd"] = Value::String(cwd.to_string());
    }
    client.rpc("mcp.catalog", params).await
}

async fn mcp_snapshot(cwd: Option<&str>) -> Result<Value> {
    let client = mcp_client().await?;
    let mut params = json!({});
    if let Some(cwd) = cwd {
        params["cwd"] = Value::String(cwd.to_string());
    }
    let catalog = client.rpc("mcp.catalog", params).await?;
    let mut configurations = serde_json::Map::new();
    let mut errors = Vec::new();
    if let Some(servers) = catalog.get("servers").and_then(Value::as_array) {
        for server in servers {
            let Some(id) = server.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(source) = server.get("source").and_then(Value::as_str) else {
                continue;
            };
            if source == "plugin" {
                continue;
            }
            let key = format!("{source}|{id}");
            match client
                .rpc("mcp.configuration", mcp_scope_params(cwd, id, source))
                .await
            {
                Ok(configuration) => {
                    configurations.insert(key, configuration);
                }
                Err(error) => errors.push(json!({
                    "id": id,
                    "source": source,
                    "error": format!("{error:#}"),
                })),
            }
        }
    }
    Ok(json!({
        "catalog": catalog,
        "configurations": configurations,
        "errors": errors,
    }))
}

async fn mcp_probe(cwd: Option<&str>) -> Result<Value> {
    let client = mcp_client().await?;
    let mut params = json!({});
    if let Some(cwd) = cwd {
        params["cwd"] = Value::String(cwd.to_string());
    }
    let catalog = client.rpc("mcp.catalog", params).await?;
    let mut configurations = serde_json::Map::new();
    let mut inspections = serde_json::Map::new();
    let mut errors = Vec::new();
    let mut tasks = tokio::task::JoinSet::new();
    if let Some(servers) = catalog.get("servers").and_then(Value::as_array) {
        for server in servers {
            let Some(id) = server.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(source) = server.get("source").and_then(Value::as_str) else {
                continue;
            };
            let key = format!("{source}|{id}");
            // The editor needs the redacted configuration even for disabled
            // servers; only enabled entries get a live probe.
            if source != "plugin" {
                match client
                    .rpc("mcp.configuration", mcp_scope_params(cwd, id, source))
                    .await
                {
                    Ok(configuration) => {
                        configurations.insert(key.clone(), configuration);
                    }
                    Err(error) => errors.push(json!({
                        "key": key.clone(),
                        "error": format!("{error:#}"),
                    })),
                }
            }
            let enabled = server
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !enabled {
                continue;
            }
            let client = client.clone();
            let mut params = mcp_scope_params(cwd, id, source);
            // `mcp.test` opens a disposable connection and returns tools.
            // `mcp.inspect` only reports connections published by a live
            // session, which is empty before the first turn, so it cannot
            // answer the management page's "is this reachable?" question.
            params["id"] = Value::String(id.to_string());
            let display = key.clone();
            tasks.spawn(async move {
                let result =
                    tokio::time::timeout(Duration::from_secs(45), client.rpc("mcp.test", params))
                        .await;
                (display, result)
            });
        }
    }
    while let Some(joined) = tasks.join_next().await {
        let Ok((key, result)) = joined else {
            continue;
        };
        match result {
            Ok(Ok(probe)) => {
                let status = match probe.get("status").and_then(Value::as_str) {
                    Some("connected") => "connected",
                    Some("authRequired") => "auth_required",
                    _ => "failed",
                };
                let tools = probe
                    .get("tools")
                    .and_then(Value::as_array)
                    .map(|tools| {
                        tools
                            .iter()
                            .filter_map(|tool| {
                                tool.get("name")
                                    .and_then(Value::as_str)
                                    .map(|name| json!({"name": name}))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let mut connection = json!({
                    "state": {"status": status},
                    "tools": tools,
                });
                if let Some(message) = probe.get("message").and_then(Value::as_str) {
                    connection["message"] = Value::String(message.to_string());
                }
                inspections.insert(
                    key,
                    json!({
                        "enabled": true,
                        "connections": [connection],
                    }),
                );
            }
            Ok(Err(error)) => errors.push(json!({"key": key, "error": format!("{error:#}")})),
            Err(_) => errors.push(json!({"key": key, "error": "MCP inspection timed out"})),
        }
    }
    Ok(json!({
        "catalog": catalog,
        "configurations": configurations,
        "inspections": inspections,
        "errors": errors,
    }))
}

async fn mcp_call(method: &str, params: Value) -> Result<Value> {
    let client = mcp_client().await?;
    client.rpc(method, params).await
}

/// One-time migration of pi's `mcp.json` files into Dima's user scope.
///
/// This runs only when Dima has no user/project servers at all, so it can
/// never overwrite a Dima configuration the user built independently. The
/// marker file makes the migration a one-shot even if the user later deletes
/// every Dima server on purpose.
async fn mcp_import_pi(cwd: Option<&str>) -> Result<Value> {
    let home = hiq_capabilities::user_home().ok_or_else(|| anyhow!("user home is not set"))?;
    let marker = home.join(".hiq").join("mcp-import-pi.json");
    if marker.is_file() {
        return Ok(json!({"imported": [], "skipped": "already imported"}));
    }
    let client = mcp_client().await?;
    let mut params = json!({});
    if let Some(cwd) = cwd {
        params["cwd"] = Value::String(cwd.to_string());
    }
    let catalog = client.rpc("mcp.catalog", params.clone()).await?;
    if catalog
        .get("servers")
        .and_then(Value::as_array)
        .is_some_and(|servers| !servers.is_empty())
    {
        return Ok(json!({"imported": [], "skipped": "Dima already has MCP servers"}));
    }

    let mut entries = serde_json::Map::new();
    for path in [
        home.join(".pi").join("agent").join("mcp.json"),
        cwd.map(Path::new)
            .unwrap_or_else(|| Path::new("."))
            .join(".pi")
            .join("mcp.json"),
    ] {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(document) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(servers) = document.get("mcpServers").and_then(Value::as_object) else {
            continue;
        };
        for (id, entry) in servers {
            if entries.contains_key(id) {
                continue;
            }
            let Some(configuration) = pi_mcp_configuration(entry) else {
                continue;
            };
            entries.insert(id.clone(), configuration);
        }
    }
    if entries.is_empty() {
        return Ok(json!({"imported": [], "skipped": "no pi MCP servers found"}));
    }

    let mut imported = Vec::new();
    let mut errors = Vec::new();
    for (id, configuration) in entries {
        let current = client.rpc("mcp.catalog", params.clone()).await?;
        let revision = current
            .get("userRevision")
            .and_then(Value::as_str)
            .unwrap_or("native:user/mcp:1")
            .to_string();
        let mut save = json!({
            "id": id,
            "source": "user",
            "expectedVersion": revision,
            "configuration": configuration,
        });
        if let Some(cwd) = cwd {
            save["cwd"] = Value::String(cwd.to_string());
        }
        match client.rpc("mcp.save", save).await {
            Ok(_) => imported.push(id),
            Err(error) => errors.push(json!({"id": id, "error": format!("{error:#}")})),
        }
    }
    if errors.is_empty() {
        if let Some(parent) = marker.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(
            &marker,
            json!({
                "imported": imported,
                "at": session_store::now_millis(),
            })
            .to_string(),
        );
    }
    Ok(json!({"imported": imported, "errors": errors}))
}

fn pi_mcp_configuration(entry: &Value) -> Option<Value> {
    let object = entry.as_object()?;
    let enabled = object
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let timeout = object.get("timeout").cloned();
    if let Some(url) = object.get("url").and_then(Value::as_str) {
        let kind = match object.get("type").and_then(Value::as_str) {
            Some("sse") => "sse",
            _ => "http",
        };
        let headers = object
            .get("headers")
            .and_then(Value::as_object)
            .map(|headers| {
                headers
                    .iter()
                    .filter_map(|(name, value)| {
                        value.as_str().map(|value| (name.clone(), json!(value)))
                    })
                    .collect::<serde_json::Map<String, Value>>()
            })
            .unwrap_or_default();
        let mut configuration = json!({
            "type": kind,
            "url": url,
            "headers": headers,
            "enabled": enabled,
        });
        if let Some(timeout) = timeout {
            configuration["timeout"] = timeout;
        }
        return Some(configuration);
    }
    let command = object.get("command").and_then(Value::as_str)?;
    let args = object
        .get("args")
        .and_then(Value::as_array)
        .map(|args| {
            args.iter()
                .filter_map(Value::as_str)
                .map(|arg| json!(arg))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let env = object
        .get("env")
        .and_then(Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(name, value)| {
                    value.as_str().map(|value| (name.clone(), json!(value)))
                })
                .collect::<serde_json::Map<String, Value>>()
        })
        .unwrap_or_default();
    let mut configuration = json!({
        "type": "stdio",
        "command": command,
        "args": args,
        "env": env,
        "enabled": enabled,
    });
    if let Some(cwd) = object.get("cwd").and_then(Value::as_str) {
        configuration["cwd"] = Value::String(cwd.to_string());
    }
    if let Some(timeout) = timeout {
        configuration["timeout"] = timeout;
    }
    Some(configuration)
}

async fn handle_command_line(bridge: &mut Bridge, line: &str) -> Result<()> {
    let value: Value = serde_json::from_str(line)?;
    let id = value
        .get("id")
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_string)
                .or_else(|| value.as_u64().map(|n| n.to_string()))
        })
        .unwrap_or_default();
    let command = value.get("type").and_then(Value::as_str).unwrap_or("");
    if command == "extension_ui_response" {
        return bridge.respond_to_extension_ui(&value).await;
    }
    let result = dispatch(bridge, command, &value).await;
    match result {
        Ok(data) => emit(json!({
            "id": id,
            "type": "response",
            "command": command,
            "success": true,
            "data": data,
        }))?,
        Err(error) => emit(json!({
            "id": id,
            "type": "response",
            "command": command,
            "success": false,
            "error": format!("{error:#}"),
        }))?,
    }
    Ok(())
}

async fn dispatch(bridge: &mut Bridge, command: &str, value: &Value) -> Result<Value> {
    match command {
        "get_state" => {
            bridge.ensure_session().await?;
            Ok(bridge.state())
        }
        "get_messages" => {
            bridge.ensure_session().await?;
            Ok(json!({"messages": bridge.messages}))
        }
        "get_available_models" => Ok(bridge.available_models()),
        "get_available_thinking_levels" => Ok(json!({"levels": ["off", "low", "medium", "high"]})),
        "set_thinking_level" => {
            if let Some(level) = value.get("level").and_then(Value::as_str) {
                bridge.thinking_level = level.to_string();
            }
            Ok(json!({}))
        }
        "cycle_thinking_level" => {
            let levels = ["off", "low", "medium", "high"];
            let next = levels
                .iter()
                .position(|level| *level == bridge.thinking_level)
                .map(|index| levels[(index + 1) % levels.len()])
                .unwrap_or("high");
            bridge.thinking_level = next.to_string();
            Ok(json!({}))
        }
        "set_model" => {
            let model = value.get("modelId").and_then(Value::as_str);
            let provider = value.get("provider").and_then(Value::as_str);
            if model.is_some_and(|model| model != bridge.model_id)
                || provider.is_some_and(|provider| provider != bridge.provider)
            {
                return Err(anyhow!(
                    "this bridge is pinned to {}/{}; add another session to switch models",
                    bridge.provider,
                    bridge.model_id
                ));
            }
            Ok(json!({}))
        }
        "cycle_model" => Ok(json!({})),
        "get_commands" => Ok(json!({"commands": []})),
        "get_session_stats" => {
            bridge.ensure_session().await?;
            Ok(bridge.session_stats())
        }
        "prompt" => {
            let text = value
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("prompt has no message"))?;
            let images = prompt_images(value)?;
            bridge.prompt(text, &images, None).await
        }
        "steer" => {
            let text = value
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("steer has no message"))?;
            let images = prompt_images(value)?;
            bridge.prompt(text, &images, Some("steer")).await
        }
        "follow_up" => {
            let text = value
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("follow_up has no message"))?;
            let images = prompt_images(value)?;
            bridge.prompt(text, &images, Some("queue")).await
        }
        "abort" => bridge.abort().await,
        "new_session" => bridge.new_session().await,
        "switch_session" => {
            let path = value
                .get("sessionPath")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("switch_session has no sessionPath"))?;
            bridge.switch_session(Path::new(path)).await
        }
        "set_session_name" => {
            let name = value.get("name").and_then(Value::as_str).unwrap_or("");
            bridge.set_session_name(name)
        }
        "set_persona" => {
            let persona_id = value
                .get("personaId")
                .and_then(Value::as_str)
                .map(str::to_string);
            bridge.set_persona(persona_id).await
        }
        "auth.list" => Ok(json!({"providers": []})),
        "auth.status" => {
            let provider = value
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("magpie");
            Ok(json!({
                "id": provider,
                "provider": provider,
                "authenticated": false,
                "credential": "none",
            }))
        }
        "quota.list" => Ok(json!({"providers": []})),
        "get_entries" => Ok(json!({"entries": []})),
        "get_fork_messages" => Ok(json!({"messages": []})),
        "withdraw_queue" => {
            let input_id = required_str(value, "inputId")?;
            let steer = value.get("steer").and_then(Value::as_bool).unwrap_or(false);
            bridge.withdraw_queue(input_id, steer).await
        }
        "clear_queue" => bridge.clear_queue().await,
        "compact" => Ok(json!({})),
        "set_steering_mode"
        | "set_follow_up_mode"
        | "set_auto_compaction"
        | "set_auto_retry"
        | "abort_retry" => Ok(json!({})),
        "fork" | "clone" => Err(anyhow!("{command} is not wired for the Dim bridge yet")),
        "raw" => Ok(json!({})),
        other => Err(anyhow!("unsupported Orbit RPC command: {other}")),
    }
}

fn emit(value: Value) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &value)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    Ok(())
}

fn required_str<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Dim response has no {key}"))
}

fn approval_detail(input: &Value, reason: &str) -> String {
    for key in ["command", "path", "file_path", "query", "url"] {
        if let Some(value) = input.get(key).and_then(Value::as_str) {
            return format!("{value} — {reason}");
        }
    }
    let compact = input.to_string();
    let compact = if compact == "{}" {
        reason.to_string()
    } else {
        format!("{compact} — {reason}")
    };
    compact.replace(['\n', '\r', '\t'], " ")
}

/// Orbit only sends the selected label. The two labels are created by this
/// bridge above, so matching the allow prefix is the complete protocol.
fn extension_ui_allows(value: &Value) -> bool {
    if value.get("cancelled").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    value
        .get("value")
        .and_then(Value::as_str)
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("allow"))
}

fn number(value: Option<&Value>) -> u64 {
    value
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_f64().map(|number| number.max(0.0) as u64))
        })
        .unwrap_or(0)
}

fn model_name(model_id: &str) -> String {
    model_id
        .rsplit('/')
        .next()
        .unwrap_or(model_id)
        .replace('-', " ")
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn pi_tool_result(content: Value, structured: Option<Value>) -> Value {
    json!({
        "content": pi_content(&content),
        "details": structured.unwrap_or_else(|| json!({})),
    })
}

fn pi_content(content: &Value) -> Value {
    match content {
        Value::String(text) => json!([{"type": "text", "text": text}]),
        Value::Array(blocks) => Value::Array(blocks.clone()),
        Value::Null => json!([]),
        other => json!([{"type": "text", "text": other.to_string()}]),
    }
}

#[cfg(test)]
mod approval_bridge_tests {
    use super::*;

    #[test]
    fn approval_detail_prefers_the_salient_argument() {
        let input = json!({"command": "rm -rf build", "cwd": "/tmp/demo"});
        assert_eq!(
            approval_detail(&input, "Dima requires approval"),
            "rm -rf build — Dima requires approval"
        );
    }

    #[test]
    fn approval_detail_never_contains_newlines() {
        let input = json!({"body": "line one\nline two"});
        assert!(!approval_detail(&input, "reason").contains('\n'));
    }

    #[test]
    fn only_the_allow_label_becomes_an_allow_decision() {
        assert!(extension_ui_allows(&json!({"value": "Allow once"})));
        assert!(!extension_ui_allows(&json!({"value": "Deny"})));
        assert!(!extension_ui_allows(&json!({"cancelled": true})));
        assert!(!extension_ui_allows(&json!({})));
    }
}

#[cfg(test)]
mod prompt_image_tests {
    use super::*;

    #[test]
    fn prompt_images_decode_orbit_blocks_and_data_urls() {
        let request = json!({
            "message": "what is in this screenshot?",
            "images": [
                {"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"},
                {"type": "image", "data": "data:image/jpeg;base64,d29ybGQ=", "mimeType": "image/jpeg"},
            ],
        });

        let images = prompt_images(&request).expect("prompt images");
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].bytes, b"hello");
        assert_eq!(images[0].mime, "image/png");
        assert_eq!(images[1].bytes, b"world");
        assert_eq!(images[1].mime, "image/jpeg");
    }

    #[test]
    fn text_only_requests_keep_their_pi_string_content() {
        let request = json!({"message": "hello"});
        assert!(prompt_images(&request).unwrap().is_empty());
        assert_eq!(orbit_content("hello", &[]), json!("hello"));
    }

    #[test]
    fn image_requests_use_dima_user_content_and_pi_session_blocks() {
        let images = vec![PromptImage {
            bytes: b"hello".to_vec(),
            mime: "image/png".into(),
        }];
        let source = json!({"type": "file", "fileId": "file-1", "mediaType": "image/png"});

        assert_eq!(
            user_content("look", &[source]),
            json!({
                "content": [
                    {"type": "text", "text": "look"},
                    {"type": "image", "source": {"type": "file", "fileId": "file-1", "mediaType": "image/png"}},
                ]
            })
        );
        assert_eq!(
            orbit_content("look", &images),
            json!([
                {"type": "text", "text": "look"},
                {"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"},
            ])
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn import_images_posts_a_real_temp_file_to_dima() {
        use tokio::{
            io::{AsyncWriteExt as _, BufReader},
            net::UnixListener,
        };

        let home = tempfile::tempdir().unwrap();
        let socket = home.path().join("dim.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut hello = String::new();
            reader.read_line(&mut hello).await.unwrap();
            let hello: Value = serde_json::from_str(&hello).unwrap();
            assert_eq!(hello["method"], "hello");
            let mut stream = reader.into_inner();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": hello["id"],
                "result": {
                    "protocolVersion": 4,
                    "serverVersion": "0.1.0-alpha.30",
                    "features": ["session.create", "session.history"]
                }
            });
            stream
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();

            let mut reader = BufReader::new(stream);
            let mut import = String::new();
            reader.read_line(&mut import).await.unwrap();
            let request: Value = serde_json::from_str(&import).unwrap();
            assert_eq!(request["method"], "attachment.import");
            assert_eq!(request["params"]["sessionId"], "session-1");
            assert_eq!(request["params"]["image"], true);
            assert_eq!(
                fs::read(request["params"]["path"].as_str().unwrap()).unwrap(),
                b"hello"
            );
            let mut stream = reader.into_inner();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": request["id"],
                "result": {
                    "image": {
                        "type": "file",
                        "fileId": "file-1",
                        "mediaType": "image/png"
                    }
                }
            });
            stream
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        });

        let (client, _incoming) =
            DimClient::connect(&socket, "prompt-image-test", Duration::from_secs(5))
                .await
                .unwrap();
        let sources = Bridge::new(client)
            .import_images(
                "session-1",
                &[PromptImage {
                    bytes: b"hello".to_vec(),
                    mime: "image/png".into(),
                }],
            )
            .await
            .unwrap();
        assert_eq!(
            sources,
            vec![json!({
                "type": "file",
                "fileId": "file-1",
                "mediaType": "image/png"
            })]
        );
        server.await.unwrap();
    }
}

#[cfg(test)]
mod plugin_validation_tests {
    use super::*;

    fn plugin_dir(manifest: Option<&str>) -> PathBuf {
        let root = env::temp_dir().join(format!(
            "hiq-plugin-install-{}-{}",
            std::process::id(),
            Uuid::new_v4()
        ));
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/plugin"), "#!/bin/sh\n").unwrap();
        if let Some(manifest) = manifest {
            fs::write(root.join("hiq-plugin.json"), manifest).unwrap();
        }
        root
    }

    #[test]
    fn generic_dima_plugins_without_hiq_manifest_still_install() {
        let root = plugin_dir(None);
        let params = json!({"source": {"path": root}});
        assert!(validate_plugin_install("plugin.install", &params).is_ok());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_declared_hiq_manifest_must_be_rust_or_go_mcp_stdio() {
        let root = plugin_dir(Some(
            r#"{"name":"x","version":"0.1.0","runtime":"python","entry":"bin/plugin","protocol":"mcp-stdio"}"#,
        ));
        let params = json!({"source": {"path": root}});
        assert!(validate_plugin_install("plugin.install", &params).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn non_install_methods_do_not_require_a_manifest() {
        assert!(validate_plugin_install("plugin.list", &json!({})).is_ok());
    }

    #[test]
    fn plugin_catalog_only_gets_a_runtime_from_a_valid_hiq_manifest() {
        let rust = plugin_dir(Some(
            r#"{"name":"rust-demo","version":"0.1.0","runtime":"rust","entry":"bin/plugin","protocol":"mcp-stdio"}"#,
        ));
        let go = plugin_dir(Some(
            r#"{"name":"go-demo","version":"0.1.0","runtime":"go","entry":"bin/plugin","protocol":"mcp-stdio"}"#,
        ));
        let invalid = plugin_dir(Some(
            r#"{"name":"bad-demo","version":"0.1.0","runtime":"python","entry":"bin/plugin","protocol":"mcp-stdio"}"#,
        ));
        let catalog = json!([
            {"use":"rust-demo","candidates":[{"id":"rust-demo","source":{"path":rust}}]},
            {"use":"go-demo","candidates":[{"id":"go-demo","source":{"path":go}}]},
            {"use":"bad-demo","candidates":[{"id":"bad-demo","source":{"path":invalid}}]}
        ]);

        let enriched = enrich_plugin_catalog_with_root(catalog, Path::new("/nonexistent"));
        assert_eq!(enriched[0]["candidates"][0]["hiqRuntime"], "rust");
        assert_eq!(enriched[1]["candidates"][0]["hiqRuntime"], "go");
        assert!(enriched[2]["candidates"][0].get("hiqRuntime").is_none());

        let _ = fs::remove_dir_all(rust);
        let _ = fs::remove_dir_all(go);
        let _ = fs::remove_dir_all(invalid);
    }
}

#[cfg(test)]
mod computer_status_tests {
    use super::*;

    // Captured from `agent-desktop status` 1.3.1 on macOS. The old bridge
    // stored this whole envelope in `output`, so the settings page rendered
    // the JSON as the detail line and called a granted adapter unavailable.
    const STATUS: &str = r#"{"version":"2.6","ok":true,"command":"status","data":{"permissions":{"accessibility":{"state":"granted"},"automation":{"state":"unknown"},"screen_recording":{"state":"granted"}},"platform":"macos","session_id":null,"version":"1.3.1"}}"#;

    #[test]
    fn granted_accessibility_marks_computer_use_ready() {
        let report = computer_status_from_stdout(STATUS);
        assert_eq!(report["available"], true);
        assert_eq!(report["ready"], true);
        assert_eq!(report["permission"], "granted");
        assert_eq!(
            report.pointer("/permissions/accessibility/state"),
            Some(&json!("granted"))
        );
        assert_eq!(
            report.pointer("/permissions/screen_recording/state"),
            Some(&json!("granted"))
        );
        assert_eq!(
            report.pointer("/permissions/automation/state"),
            Some(&json!("unknown"))
        );
        assert_eq!(report["adapterVersion"], "1.3.1");
    }

    #[test]
    fn denied_accessibility_is_not_ready_even_when_the_binary_exists() {
        let denied = STATUS.replace(
            r#""accessibility":{"state":"granted"}"#,
            r#""accessibility":{"state":"denied"}"#,
        );
        let report = computer_status_from_stdout(&denied);
        assert_eq!(report["available"], true);
        assert_eq!(report["ready"], false);
        assert_eq!(report["permission"], "denied");
    }

    #[test]
    fn screen_recording_does_not_gate_ax_actions() {
        let no_recording = STATUS.replace(
            r#""screen_recording":{"state":"granted"}"#,
            r#""screen_recording":{"state":"denied"}"#,
        );
        let report = computer_status_from_stdout(&no_recording);
        assert_eq!(report["ready"], true);
        assert_eq!(
            report.pointer("/permissions/screen_recording/state"),
            Some(&json!("denied"))
        );
    }

    #[test]
    fn unparseable_status_says_unknown_instead_of_ready() {
        let report = computer_status_from_stdout("not json");
        assert_eq!(report["available"], true);
        assert_eq!(report["ready"], false);
        assert_eq!(report["permission"], "unknown");
    }

    #[test]
    fn permissions_command_shape_is_accepted_too() {
        let permissions = r#"{"version":"2.6","ok":true,"command":"permissions","data":{"accessibility":{"state":"granted"},"automation":{"state":"unknown"},"screen_recording":{"state":"granted"}}}"#;
        let report = computer_status_from_stdout(permissions);
        assert_eq!(report["ready"], true);
        assert_eq!(
            report.pointer("/permissions/accessibility/state"),
            Some(&json!("granted"))
        );
    }
}

#[cfg(test)]
mod routine_validation_tests {
    use super::*;
    use hiq_capabilities::trust::AdvancementRequest;

    #[test]
    fn every_minutes_must_be_at_least_an_hour() {
        let error = validate_routine_schedule(&json!({"every_minutes": 15})).unwrap_err();
        assert!(error.to_string().contains("60"));
        validate_routine_schedule(&json!({"every_minutes": 60})).unwrap();
    }

    #[test]
    fn cron_must_not_fire_more_than_once_an_hour() {
        let error =
            validate_routine_schedule(&json!({"cron": "*/15 * * * *", "tz": "Asia/Shanghai"}))
                .unwrap_err();
        assert!(error.to_string().contains("60"));
        validate_routine_schedule(&json!({"cron": "0 * * * *", "tz": "Asia/Shanghai"})).unwrap();
        validate_routine_schedule(&json!({"cron": "0 9 * * *", "tz": "Asia/Shanghai"})).unwrap();
    }

    #[test]
    fn one_shot_schedule_is_allowed() {
        validate_routine_schedule(&json!({"at": "2030-01-01T00:00:00Z"})).unwrap();
    }

    #[test]
    fn routine_requires_l6_for_its_task_class() {
        let root = env::temp_dir().join(format!(
            "hiq-routine-trust-{}-{}",
            std::process::id(),
            Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let store = TrustStore::new(&root);
        store.ensure_initialized().unwrap();
        let error = ensure_routine_trust(&root, "docs_and_examples").unwrap_err();
        assert!(error.to_string().contains("L6"));
        store
            .promote(AdvancementRequest {
                task_class: "docs_and_examples".into(),
                level: TrustLevel::L6,
                answers: (1..=9).map(|index| format!("answer {index}")).collect(),
                reason: "routine test".into(),
                owner_confirmed: true,
                automation_acknowledged: true,
            })
            .unwrap();
        ensure_routine_trust(&root, "docs_and_examples").unwrap();
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod pending_mirror_tests {
    use super::*;
    use serde_json::json;

    fn user(text: &str) -> Value {
        json!({"content": [{"type": "text", "text": text}]})
    }

    #[test]
    fn snapshot_keeps_ids_and_splits_lanes_by_mode() {
        let mirror = PendingMirror::from_rows(&[
            json!({"inputId": "s1", "mode": "steer", "applied": false, "user": user("tighten")}),
            json!({"inputId": "q1", "mode": "queue", "applied": false, "user": user("ship it")}),
            json!({"inputId": "gone", "mode": "queue", "applied": true, "user": user("old")}),
            json!({"inputId": "img", "mode": "queue", "applied": false,
                   "user": {"content": [{"type": "image", "source": {"id": "a"}}]}}),
        ]);
        let payload = mirror.payload();
        assert_eq!(payload["steering"], json!(["tighten"]));
        assert_eq!(payload["followUp"], json!(["ship it", ""]));
        assert_eq!(payload["steeringIds"], json!(["s1"]));
        assert_eq!(payload["followUpIds"], json!(["q1", "img"]));
    }

    #[test]
    fn session_events_add_then_remove_the_same_id() {
        let mut mirror = PendingMirror::default();
        mirror.apply_event(&json!({
            "type": "input",
            "name": "message",
            "id": "q1",
            "data": {"mode": "queue", "user": user("first")},
        }));
        assert_eq!(mirror.len(), 1);
        assert_eq!(mirror.get("q1").unwrap().text, "first");

        mirror.apply_event(&json!({
            "type": "input",
            "name": "applied",
            "data": {"input_id": "q1", "mode": "queue"},
        }));
        assert!(mirror.get("q1").is_none());

        mirror.apply_event(&json!({
            "type": "input",
            "name": "message",
            "id": "q2",
            "data": {"mode": "queue", "user": user("second")},
        }));
        mirror.apply_event(&json!({
            "type": "input",
            "name": "deleted",
            "data": {"input_id": "q2"},
        }));
        assert_eq!(mirror.len(), 0);
    }

    #[test]
    fn only_text_blocks_become_queue_rows() {
        let value = json!({"content": [
            {"type": "text", "text": "look"},
            {"type": "image", "source": {"id": "a"}},
            {"type": "text", "text": "twice"},
        ]});
        assert_eq!(pending_text(&value), "look\ntwice");
    }
}
