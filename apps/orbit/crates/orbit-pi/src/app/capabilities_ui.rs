//! Settings → capabilities: one page per HIQ extension.
//!
//! The pages are deliberately controllers, not a second source of truth:
//! `orbit-dim-bridge capability` owns memory/persona files, external process
//! lifecycle, the mobile gateway and the two computer-use probes. They share
//! one snapshot, but each settings entry renders only its own capability.
//! Plugins stay on their existing Dima-backed page.
//!
//! Visual vocabulary is reused from Settings: boards, rows, fields and
//! buttons. No new CSS or ad-hoc components.

use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};

use super::*;
use crate::theme::tokens::{ButtonSize, DynamicSpacing, TextSize};
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::field::{FormRow, TextField};

/// Six rows keeps the memory tab readable without turning the settings page
/// into a scrollbar treadmill. The page is a UI choice, not a memory budget.
const MEMORY_PAGE_SIZE: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MemoryTab {
    Global,
    Role,
    Project,
}

impl MemoryTab {
    fn label(self) -> String {
        match self {
            Self::Global => tr!("capabilities.memory_global"),
            Self::Role => tr!("capabilities.memory_role"),
            Self::Project => tr!("capabilities.memory_project"),
        }
    }

    fn wire(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Role => "role",
            Self::Project => "project",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MemoryKind {
    User,
    Feedback,
    Project,
    Reference,
}

impl MemoryKind {
    const ALL: [Self; 4] = [Self::User, Self::Feedback, Self::Project, Self::Reference];

    fn wire(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Feedback => "feedback",
            Self::Project => "project",
            Self::Reference => "reference",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::User => "用户",
            Self::Feedback => "做事方式",
            Self::Project => "项目",
            Self::Reference => "资料",
        }
    }

    fn next(self) -> Self {
        let index = Self::ALL.iter().position(|kind| *kind == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MemoryTier {
    Core,
    Index,
    Archive,
}

impl MemoryTier {
    const ALL: [Self; 3] = [Self::Core, Self::Index, Self::Archive];

    fn wire(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Index => "index",
            Self::Archive => "archive",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Core => "核心",
            Self::Index => "索引",
            Self::Archive => "归档",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "core" => Self::Core,
            "archive" => Self::Archive,
            _ => Self::Index,
        }
    }

    fn next(self) -> Self {
        let index = Self::ALL.iter().position(|tier| *tier == self).unwrap_or(1);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct PersonaView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub model: Option<String>,
    pub tools: Vec<String>,
    pub enabled: bool,
    pub source: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct MemoryEntryView {
    pub id: String,
    pub kind: String,
    pub tier: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct AgentView {
    pub id: String,
    pub label: String,
    pub available: bool,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ExternalTaskView {
    pub id: String,
    pub agent: String,
    pub state: String,
    pub exit_code: Option<i64>,
    pub prompt: String,
    pub output_tail: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ToolView {
    pub available: bool,
    pub detail: String,
}

/// One TCC permission reported by `agent-desktop`. `Automation` is often
/// `unknown` even on a healthy host: macOS only resolves it after the first
/// Apple Events call, so it must be displayed as "not checked", never denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum PermissionState {
    #[default]
    Unknown,
    Granted,
    Denied,
    NotRequired,
}

impl PermissionState {
    fn parse(state: &str) -> Self {
        match state {
            "granted" | "authorized" | "allowed" => Self::Granted,
            "denied" | "restricted" => Self::Denied,
            "not_required" | "notRequired" | "not-applicable" => Self::NotRequired,
            _ => Self::Unknown,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Granted => tr!("capabilities.permission_granted"),
            Self::Denied => tr!("capabilities.permission_denied"),
            Self::Unknown => tr!("capabilities.permission_unknown"),
            Self::NotRequired => tr!("capabilities.permission_not_required"),
        }
    }
}

/// The Computer Use page's model. `available` means the sidecar binary
/// exists; `ready` means macOS actually granted Accessibility. Keeping those
/// separate is the fix for the page claiming "unavailable" after the user had
/// already granted permission.
#[derive(Debug, Clone, Default)]
pub(super) struct ComputerView {
    pub available: bool,
    pub ready: bool,
    pub adapter_version: Option<String>,
    pub path: Option<String>,
    pub error: Option<String>,
    pub accessibility: PermissionState,
    pub screen_recording: PermissionState,
    pub automation: PermissionState,
}

impl ComputerView {
    fn parse(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        let permission = |key: &str| {
            value
                .pointer(&format!("/permissions/{key}/state"))
                .and_then(Value::as_str)
                .map(PermissionState::parse)
        };
        // Bridge versions before the structured report only had one aggregate
        // string. Map it onto Accessibility, the permission that gates actions.
        let aggregate = value.get("permission").and_then(Value::as_str);
        let accessibility = permission("accessibility")
            .or_else(|| aggregate.map(PermissionState::parse))
            .unwrap_or_default();
        Self {
            available: value
                .get("available")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ready: value.get("ready").and_then(Value::as_bool).unwrap_or(false),
            adapter_version: value
                .get("adapterVersion")
                .and_then(Value::as_str)
                .map(str::to_string),
            path: value
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_string),
            error: value
                .get("error")
                .and_then(Value::as_str)
                .filter(|error| !error.trim().is_empty())
                .map(str::to_string),
            accessibility,
            screen_recording: permission("screen_recording").unwrap_or_default(),
            automation: permission("automation").unwrap_or_default(),
        }
    }

    fn status_title(&self) -> String {
        if !self.available {
            return tr!("capabilities.computer_missing");
        }
        if self.ready || self.accessibility == PermissionState::Granted {
            return tr!("capabilities.computer_ready");
        }
        match self.accessibility {
            PermissionState::Denied => tr!("capabilities.computer_needs_permission"),
            _ if self.error.is_some() => tr!("capabilities.computer_error"),
            _ => tr!("capabilities.computer_unknown"),
        }
    }

    fn detail(&self) -> Option<String> {
        if !self.available {
            return Some(tr!("capabilities.computer_missing_hint"));
        }
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        self.adapter_version
            .as_ref()
            .map(|version| format!("agent-desktop {version}"))
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct MobileView {
    pub running: bool,
    pub pid: u32,
    pub pairing_url: Option<String>,
    pub public_url: Option<String>,
    pub relay_configured: bool,
    pub relay_url: Option<String>,
    pub relay_connected: bool,
    pub relay_error: Option<String>,
    pub join_code: Option<String>,
    pub join_url: Option<String>,
    pub pending: Vec<RelayRequestView>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RelayRequestView {
    pub request_id: String,
    pub device_name: String,
    pub platform: String,
    pub verify_code: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct CapabilitySnapshot {
    pub personas: Vec<PersonaView>,
    pub default_persona: Option<String>,
    pub memory_global: Vec<MemoryEntryView>,
    pub memory_role: Vec<MemoryEntryView>,
    pub memory_project: Vec<MemoryEntryView>,
    pub agents: Vec<AgentView>,
    pub tasks: Vec<ExternalTaskView>,
    pub computer: ComputerView,
    pub browser: ToolView,
    pub mobile: MobileView,
}

impl CapabilitySnapshot {
    fn parse(value: &Value) -> Self {
        Self {
            personas: array(value, "personas").iter().map(parse_persona).collect(),
            default_persona: value
                .get("defaultPersona")
                .and_then(Value::as_str)
                .map(str::to_string),
            memory_global: nested_array(value, "/memory/global")
                .iter()
                .map(parse_memory)
                .collect(),
            memory_role: nested_array(value, "/memory/role")
                .iter()
                .map(parse_memory)
                .collect(),
            memory_project: nested_array(value, "/memory/project")
                .iter()
                .map(parse_memory)
                .collect(),
            agents: array(value, "externalAgents")
                .iter()
                .map(parse_agent)
                .collect(),
            tasks: array(value, "externalTasks")
                .iter()
                .map(parse_task)
                .collect(),
            computer: ComputerView::parse(value.get("computer")),
            browser: parse_tool(value.get("browser")),
            mobile: parse_mobile(value.get("mobile")),
        }
    }

    fn memory(&self, tab: MemoryTab) -> &[MemoryEntryView] {
        match tab {
            MemoryTab::Global => &self.memory_global,
            MemoryTab::Role => &self.memory_role,
            MemoryTab::Project => &self.memory_project,
        }
    }
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn nested_array<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn text(value: Option<&Value>, key: &str) -> String {
    value
        .and_then(|value| value.get(key))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn parse_persona(value: &Value) -> PersonaView {
    PersonaView {
        id: text(Some(value), "id"),
        name: text(Some(value), "name"),
        description: text(Some(value), "description"),
        model: value
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
        tools: value
            .get("tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        enabled: value
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        source: text(Some(value), "source"),
    }
}

fn parse_memory(value: &Value) -> MemoryEntryView {
    MemoryEntryView {
        id: text(Some(value), "id"),
        kind: text(Some(value), "type"),
        tier: text(Some(value), "tier"),
        title: text(Some(value), "title"),
        body: text(Some(value), "body"),
    }
}

fn parse_agent(value: &Value) -> AgentView {
    AgentView {
        id: text(Some(value), "id"),
        label: text(Some(value), "label"),
        available: value
            .get("available")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        path: value
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

fn parse_task(value: &Value) -> ExternalTaskView {
    let task = value.get("task").unwrap_or(value);
    ExternalTaskView {
        id: text(Some(task), "id"),
        agent: task
            .get("agent")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        state: text(Some(value), "state"),
        exit_code: value.get("exitCode").and_then(Value::as_i64),
        prompt: text(Some(task), "promptPreview"),
        output_tail: text(Some(value), "outputTail"),
    }
}

fn parse_tool(value: Option<&Value>) -> ToolView {
    let Some(value) = value else {
        return ToolView::default();
    };
    ToolView {
        available: value
            .get("available")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        detail: value
            .get("output")
            .or_else(|| value.get("path"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    }
}

fn parse_mobile(value: Option<&Value>) -> MobileView {
    let Some(value) = value else {
        return MobileView::default();
    };
    let relay = value.get("relay");
    let pending = relay
        .and_then(|relay| relay.get("pending"))
        .and_then(Value::as_array)
        .map(|requests| {
            requests
                .iter()
                .map(|request| RelayRequestView {
                    request_id: request
                        .get("requestId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    device_name: request
                        .get("deviceName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    platform: request
                        .get("platform")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    verify_code: request
                        .get("verifyCode")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    MobileView {
        running: value
            .get("running")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        pid: value.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32,
        pairing_url: value
            .get("pairing")
            .and_then(Value::as_str)
            .map(str::to_string),
        public_url: value
            .get("publicUrl")
            .and_then(Value::as_str)
            .map(str::to_string),
        relay_url: relay
            .and_then(|relay| relay.get("url"))
            .and_then(Value::as_str)
            .map(str::to_string),
        relay_configured: relay
            .and_then(|relay| relay.get("configured"))
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                relay
                    .and_then(|relay| relay.get("url"))
                    .and_then(Value::as_str)
                    .is_some()
            }),
        relay_connected: relay
            .and_then(|relay| relay.get("connected"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        relay_error: relay
            .and_then(|relay| relay.get("error"))
            .and_then(Value::as_str)
            .map(str::to_string),
        join_code: relay
            .and_then(|relay| relay.get("joinCode"))
            .and_then(Value::as_str)
            .map(str::to_string),
        join_url: relay
            .and_then(|relay| relay.get("joinUrl"))
            .and_then(Value::as_str)
            .map(str::to_string),
        pending,
    }
}

#[derive(Clone)]
pub(super) enum CapabilityAction {
    Refresh,
    PersonaToggle { id: String, enabled: bool },
    PersonaDefault { id: String },
    PersonaDelete { id: String },
    PersonaCreate,
    MemoryTab(MemoryTab),
    MemoryKindCycle,
    MemoryTierCycle,
    MemoryAdd,
    MemoryDelete { id: String },
    MemorySetTier { id: String, tier: MemoryTier },
    MemoryPagePrev,
    MemoryPageNext,
    MobileStart,
    MobileApply,
    MobileStop,
    MobileRefreshJoin,
    MobileDecide { request_id: String, approve: bool },
    CopyPairing,
    OpenPairing,
    OpenPermissions,
    ExternalAgentSelect(String),
    ExternalStart,
    ExternalCancel { id: String },
}

/// Fields and cached state are one value on `OrbitApp`, keeping the settings
/// surface's state model in one place.
pub(super) struct CapabilitiesUi {
    pub snapshot: Option<CapabilitySnapshot>,
    pub loading: bool,
    pub error: Option<String>,
    pub action: Option<String>,
    pub memory_tab: MemoryTab,
    pub memory_kind: MemoryKind,
    pub memory_tier: MemoryTier,
    pub memory_page: usize,
    pub external_agent: String,
    pub persona_name: Entity<ComposerInput>,
    pub persona_model: Entity<ComposerInput>,
    pub persona_tools: Entity<ComposerInput>,
    pub persona_prompt: Entity<ComposerInput>,
    pub memory_title: Entity<ComposerInput>,
    pub memory_body: Entity<ComposerInput>,
    pub external_prompt: Entity<ComposerInput>,
    pub relay_url: Entity<ComposerInput>,
    pub relay_credential: Entity<ComposerInput>,
    _subs: Vec<Subscription>,
}

impl CapabilitiesUi {
    pub(super) fn new(cx: &mut Context<OrbitApp>) -> Self {
        let field = |cx: &mut Context<OrbitApp>,
                     id: &'static str,
                     lines: usize,
                     placeholder: &'static str| {
            cx.new(|cx| {
                ComposerInput::new(cx)
                    .with_element_id(id)
                    .with_key_context("Composer Picker")
                    .with_max_lines(lines)
                    .with_wrap(lines > 1)
                    .with_placeholder(placeholder)
            })
        };
        let persona_name = field(cx, "capability-persona-name", 1, "例如：代码审查");
        let persona_model = field(cx, "capability-persona-model", 1, "留空沿用当前模型");
        let persona_tools = field(
            cx,
            "capability-persona-tools",
            1,
            "逗号分隔；留空=继承全部工具",
        );
        let persona_prompt = field(cx, "capability-persona-prompt", 8, "角色指令正文");
        let memory_title = field(cx, "capability-memory-title", 1, "一句话标题");
        let memory_body = field(cx, "capability-memory-body", 6, "记忆正文（最多 1500 字）");
        let external_prompt = field(cx, "capability-external-prompt", 5, "交给外部 Agent 的任务");
        let relay_url = field(
            cx,
            "capability-relay-url",
            1,
            "https://relay.example.com（留空=局域网）",
        );
        let relay_credential = field(
            cx,
            "capability-relay-credential",
            1,
            "中继首次启动时显示的主人凭证",
        );
        let mut subs = Vec::new();
        for input in [
            &persona_name,
            &persona_model,
            &persona_tools,
            &persona_prompt,
            &memory_title,
            &memory_body,
            &external_prompt,
            &relay_url,
            &relay_credential,
        ] {
            subs.push(cx.observe(input, |_, _, cx| cx.notify()));
        }
        Self {
            snapshot: None,
            loading: false,
            error: None,
            action: None,
            memory_tab: MemoryTab::Global,
            memory_kind: MemoryKind::User,
            memory_tier: MemoryTier::Index,
            memory_page: 0,
            external_agent: "codex".into(),
            persona_name,
            persona_model,
            persona_tools,
            persona_prompt,
            memory_title,
            memory_body,
            external_prompt,
            relay_url,
            relay_credential,
            _subs: subs,
        }
    }
}

pub(super) fn bridge_call(method: &str, params: Value) -> Result<Value, String> {
    let binary = orbit_rpc::pi_binary();
    let mut command = Command::new(&binary);
    command
        .args(["capability", "call", method, &params.to_string()])
        .env(
            "PATH",
            orbit_rpc::augmented_path(Path::new(&binary).parent()),
        )
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    orbit_rpc::hide_console(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("启动 Dima bridge {binary}: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(stderr.lines().next().unwrap_or("Dima bridge failed").into());
    }
    let envelope: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Dima bridge 返回了无效 JSON: {error}"))?;
    if envelope.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(envelope.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(envelope
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("能力调用失败")
            .to_string())
    }
}

fn snapshot_call(cwd: &Path) -> Result<Value, String> {
    let binary = orbit_rpc::pi_binary();
    let mut command = Command::new(&binary);
    command
        .args(["capability", "snapshot", &json!({"cwd": cwd}).to_string()])
        .env(
            "PATH",
            orbit_rpc::augmented_path(Path::new(&binary).parent()),
        )
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    orbit_rpc::hide_console(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("启动 Dima bridge {binary}: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr)
            .lines()
            .next()
            .unwrap_or("能力快照失败")
            .into());
    }
    let envelope: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Dima bridge 返回了无效 JSON: {error}"))?;
    if envelope.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(envelope.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(envelope
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("能力快照失败")
            .to_string())
    }
}

fn persona_choices_from_value(value: &Value) -> Vec<crate::mentions::PersonaChoice> {
    array(value, "personas")
        .iter()
        .filter(|persona| {
            persona
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .filter_map(|persona| {
            let id = text(Some(persona), "id");
            let name = text(Some(persona), "name");
            if id.is_empty() || name.is_empty() {
                return None;
            }
            Some(crate::mentions::PersonaChoice {
                id,
                name,
                description: text(Some(persona), "description"),
            })
        })
        .collect()
}

impl OrbitApp {
    /// Load the `@` menu's role catalog once per workspace. `persona.list` is a
    /// single bridge process; the full capability snapshot would also probe
    /// memory, external agents and computer use on the first keystroke.
    pub(super) fn ensure_persona_choices(&mut self, cx: &mut Context<Self>) {
        let cwd = self.workspace_dir();
        if self.persona_choices_workspace.as_ref() == Some(&cwd) || self.persona_choices_loading {
            return;
        }
        self.persona_choices_loading = true;
        cx.spawn(async move |this, cx| {
            let probe_cwd = cwd.clone();
            let result = cx
                .background_executor()
                .spawn(async move { bridge_call("persona.list", json!({"cwd": probe_cwd})) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.persona_choices_loading = false;
                // A workspace switch while the probe was in flight leaves the
                // new folder unloaded rather than stamping the old roles on it.
                if app.workspace_dir() != cwd {
                    return;
                }
                app.persona_choices = result
                    .map(|value| persona_choices_from_value(&value))
                    .unwrap_or_default();
                app.persona_choices_workspace = Some(cwd);
                // The trigger may still be open; let the menu adopt the new
                // count without requiring another keystroke.
                app.sync_autocomplete(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_capabilities(&mut self, cx: &mut Context<Self>) {
        if self.capabilities.loading {
            return;
        }
        self.capabilities.loading = true;
        self.capabilities.error = None;
        let cwd = self.workspace_dir();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { snapshot_call(&cwd) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.capabilities.loading = false;
                match result {
                    Ok(value) => {
                        app.capabilities.snapshot = Some(CapabilitySnapshot::parse(&value));
                        app.sync_mobile_fields(cx);
                        app.capabilities.error = None;
                    }
                    Err(error) => app.capabilities.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The saved relay URL is visible; the credential is deliberately not.
    /// Filling only an empty field keeps an in-progress edit from being
    /// overwritten when another capability action refreshes the snapshot.
    fn sync_mobile_fields(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self
            .capabilities
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.mobile.relay_url.clone())
        else {
            return;
        };
        if self
            .capabilities
            .relay_url
            .read(cx)
            .text()
            .trim()
            .is_empty()
        {
            self.capabilities
                .relay_url
                .update(cx, |input, cx| input.set_text(url, cx));
        }
    }

    fn capability_run(
        &mut self,
        label: impl Into<SharedString>,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
    ) {
        let label: SharedString = label.into();
        let label = label.to_string();
        self.capabilities.action = Some(label.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { bridge_call(method, params) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.capabilities.action = None;
                match result {
                    Ok(_) => app.toast_success(label),
                    Err(error) => app.toast_error(error),
                }
                if method.starts_with("persona.") {
                    app.persona_choices.clear();
                    app.persona_choices_workspace = None;
                }
                app.refresh_capabilities(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_capability_action(
        &mut self,
        action: CapabilityAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            CapabilityAction::Refresh => self.refresh_capabilities(cx),
            CapabilityAction::PersonaToggle { id, enabled } => self.capability_run(
                if enabled {
                    tr!("capabilities.role_enabled")
                } else {
                    tr!("capabilities.role_disabled")
                },
                "persona.enable",
                json!({"id": id, "enabled": enabled}),
                cx,
            ),
            CapabilityAction::PersonaDefault { id } => self.capability_run(
                tr!("capabilities.default_set"),
                "persona.default",
                json!({"id": id, "cwd": self.workspace_dir()}),
                cx,
            ),
            CapabilityAction::PersonaDelete { id } => self.capability_run(
                tr!("capabilities.role_deleted"),
                "persona.delete",
                json!({"id": id, "cwd": self.workspace_dir()}),
                cx,
            ),
            CapabilityAction::PersonaCreate => {
                let name = self
                    .capabilities
                    .persona_name
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let prompt = self
                    .capabilities
                    .persona_prompt
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                if name.is_empty() || prompt.is_empty() {
                    self.toast_warning(tr!("capabilities.role_required"));
                    cx.notify();
                    return;
                }
                let model = self
                    .capabilities
                    .persona_model
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let tools_raw = self.capabilities.persona_tools.read(cx).text().to_string();
                let tools = tools_raw
                    .split(',')
                    .map(str::trim)
                    .filter(|tool| !tool.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                let params = json!({
                    "cwd": self.workspace_dir(),
                    "enabled": true,
                    "default": self.capabilities.snapshot.as_ref().is_none_or(|snapshot| snapshot.personas.is_empty()),
                    "persona": {
                        "name": name,
                        "description": "",
                        "prompt": prompt,
                        "model": (!model.is_empty()).then_some(model),
                        "tools": (!tools.is_empty()).then_some(tools),
                        "source": "global",
                    }
                });
                self.capabilities
                    .persona_name
                    .update(cx, |input, cx| input.clear(cx));
                self.capabilities
                    .persona_model
                    .update(cx, |input, cx| input.clear(cx));
                self.capabilities
                    .persona_tools
                    .update(cx, |input, cx| input.clear(cx));
                self.capabilities
                    .persona_prompt
                    .update(cx, |input, cx| input.clear(cx));
                self.capability_run(tr!("capabilities.role_created"), "persona.save", params, cx);
            }
            CapabilityAction::MemoryTab(tab) => {
                self.capabilities.memory_tab = tab;
                self.capabilities.memory_page = 0;
                cx.notify();
            }
            CapabilityAction::MemoryKindCycle => {
                self.capabilities.memory_kind = self.capabilities.memory_kind.next();
                cx.notify();
            }
            CapabilityAction::MemoryTierCycle => {
                self.capabilities.memory_tier = self.capabilities.memory_tier.next();
                cx.notify();
            }
            CapabilityAction::MemoryAdd => {
                let title = self
                    .capabilities
                    .memory_title
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                let body = self
                    .capabilities
                    .memory_body
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                if title.is_empty() || body.is_empty() {
                    self.toast_warning(tr!("capabilities.memory_required"));
                    cx.notify();
                    return;
                }
                let mut params = json!({
                    "scope": self.capabilities.memory_tab.wire(),
                    "type": self.capabilities.memory_kind.wire(),
                    "tier": self.capabilities.memory_tier.wire(),
                    "title": title,
                    "body": body,
                    "cwd": self.workspace_dir(),
                });
                if self.capabilities.memory_tab == MemoryTab::Role {
                    let Some(persona) = self
                        .capabilities
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.default_persona.clone())
                    else {
                        self.toast_warning(tr!("capabilities.scope_unavailable"));
                        cx.notify();
                        return;
                    };
                    params["personaId"] = Value::String(persona);
                }
                self.capabilities
                    .memory_title
                    .update(cx, |input, cx| input.clear(cx));
                self.capabilities
                    .memory_body
                    .update(cx, |input, cx| input.clear(cx));
                self.capabilities.memory_page = 0;
                self.capability_run(tr!("capabilities.memory_added"), "memory.write", params, cx);
            }
            CapabilityAction::MemoryDelete { id } => {
                let mut params = json!({
                    "scope": self.capabilities.memory_tab.wire(),
                    "id": id,
                    "cwd": self.workspace_dir(),
                });
                if self.capabilities.memory_tab == MemoryTab::Role {
                    let Some(persona) = self
                        .capabilities
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.default_persona.clone())
                    else {
                        self.toast_warning(tr!("capabilities.scope_unavailable"));
                        cx.notify();
                        return;
                    };
                    params["personaId"] = Value::String(persona);
                }
                self.capability_run(
                    tr!("capabilities.memory_deleted"),
                    "memory.delete",
                    params,
                    cx,
                );
            }
            CapabilityAction::MemorySetTier { id, tier } => {
                let mut params = json!({
                    "scope": self.capabilities.memory_tab.wire(),
                    "id": id,
                    "tier": tier.wire(),
                    "cwd": self.workspace_dir(),
                });
                if self.capabilities.memory_tab == MemoryTab::Role {
                    let Some(persona) = self
                        .capabilities
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.default_persona.clone())
                    else {
                        self.toast_warning(tr!("capabilities.scope_unavailable"));
                        cx.notify();
                        return;
                    };
                    params["personaId"] = Value::String(persona);
                }
                self.capability_run(tr!("capabilities.memory_added"), "memory.write", params, cx);
            }
            CapabilityAction::MemoryPagePrev => {
                self.capabilities.memory_page = self.capabilities.memory_page.saturating_sub(1);
                cx.notify();
            }
            CapabilityAction::MemoryPageNext => {
                let total = self
                    .capabilities
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.memory(self.capabilities.memory_tab).len())
                    .unwrap_or(0);
                let pages = total.div_ceil(MEMORY_PAGE_SIZE).max(1);
                self.capabilities.memory_page = (self.capabilities.memory_page + 1).min(pages - 1);
                cx.notify();
            }
            CapabilityAction::MobileStart => {
                // Starting must not rewrite relay config. The separate Apply
                // action is the only one that owns the URL/credential fields.
                self.capability_run(
                    tr!("capabilities.mobile_started"),
                    "mobile.start",
                    json!({"cwd": self.workspace_dir()}),
                    cx,
                );
            }
            CapabilityAction::MobileApply => {
                let params = json!({
                    "cwd": self.workspace_dir(),
                    "relayUrl": self.capabilities.relay_url.read(cx).text().trim().to_string(),
                    "relayCredential": self
                        .capabilities
                        .relay_credential
                        .read(cx)
                        .text()
                        .trim()
                        .to_string(),
                });
                self.capability_run(tr!("capabilities.mobile_apply"), "mobile.start", params, cx);
            }
            CapabilityAction::MobileStop => self.capability_run(
                tr!("capabilities.mobile_stop_success"),
                "mobile.stop",
                json!({}),
                cx,
            ),
            CapabilityAction::MobileRefreshJoin => self.capability_run(
                tr!("capabilities.mobile_join_refreshed"),
                "mobile.refresh_join",
                json!({}),
                cx,
            ),
            CapabilityAction::MobileDecide {
                request_id,
                approve,
            } => self.capability_run(
                if approve {
                    tr!("capabilities.mobile_approved")
                } else {
                    tr!("capabilities.mobile_rejected")
                },
                "mobile.decide",
                json!({"requestId": request_id, "approve": approve}),
                cx,
            ),
            CapabilityAction::CopyPairing => {
                if let Some(url) = self.capabilities.snapshot.as_ref().and_then(|snapshot| {
                    snapshot
                        .mobile
                        .join_url
                        .clone()
                        .or_else(|| snapshot.mobile.pairing_url.clone())
                }) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    self.toast_success(tr!("capabilities.copied"));
                }
            }
            CapabilityAction::OpenPairing => {
                if let Some(url) = self.capabilities.snapshot.as_ref().and_then(|snapshot| {
                    snapshot
                        .mobile
                        .join_url
                        .clone()
                        .or_else(|| snapshot.mobile.pairing_url.clone())
                }) {
                    cx.open_url(&url);
                }
            }
            CapabilityAction::OpenPermissions => {
                self.capability_run(
                    tr!("capabilities.permissions_opened"),
                    "computer.open_permissions",
                    json!({}),
                    cx,
                );
            }
            CapabilityAction::ExternalAgentSelect(id) => {
                self.capabilities.external_agent = id;
                cx.notify();
            }
            CapabilityAction::ExternalStart => {
                let prompt = self
                    .capabilities
                    .external_prompt
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                if prompt.is_empty() {
                    self.toast_warning(tr!("capabilities.agent_prompt_required"));
                    cx.notify();
                    return;
                }
                let params = json!({
                    "agent": self.capabilities.external_agent,
                    "cwd": self.workspace_dir(),
                    "prompt": prompt,
                    "accessMode": crate::access::AccessMode::load().as_wire(),
                });
                self.capabilities
                    .external_prompt
                    .update(cx, |input, cx| input.clear(cx));
                self.capability_run(
                    tr!("capabilities.agent_started"),
                    "external.start",
                    params,
                    cx,
                );
            }
            CapabilityAction::ExternalCancel { id } => self.capability_run(
                tr!("capabilities.agent_cancelled"),
                "external.cancel",
                json!({"id": id}),
                cx,
            ),
        }
    }

    fn capability_snapshot<'a>(
        &'a self,
        theme: Theme,
        rows: &mut Vec<AnyElement>,
    ) -> Option<&'a CapabilitySnapshot> {
        if let Some(error) = &self.capabilities.error {
            rows.push(self.provider_error_card(theme, &tr!("capabilities.refresh_failed"), error));
        }
        let Some(snapshot) = &self.capabilities.snapshot else {
            if self.capabilities.error.is_none() {
                rows.push(self.empty_resource_card(
                    theme,
                    "icons/spark.svg",
                    &tr!("capabilities.loading"),
                    &tr!("capabilities.loading_hint"),
                ));
            }
            return None;
        };
        Some(snapshot)
    }

    pub(super) fn roles_rows(&self, theme: Theme, this: Entity<OrbitApp>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(snapshot) = self.capability_snapshot(theme, &mut rows) {
            rows.push(self.persona_section(snapshot, theme, this));
        }
        rows
    }

    pub(super) fn memory_rows(&self, theme: Theme, this: Entity<OrbitApp>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(snapshot) = self.capability_snapshot(theme, &mut rows) {
            rows.push(self.memory_section(snapshot, theme, this));
        }
        rows
    }

    pub(super) fn mobile_rows(&self, theme: Theme, this: Entity<OrbitApp>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(snapshot) = self.capability_snapshot(theme, &mut rows) {
            rows.push(self.mobile_section(snapshot, theme, this));
        }
        rows
    }

    pub(super) fn computer_use_rows(
        &self,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(snapshot) = self.capability_snapshot(theme, &mut rows) {
            rows.push(self.computer_use_section(snapshot, theme, this));
        }
        rows
    }

    pub(super) fn browser_rows(&self, theme: Theme) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(snapshot) = self.capability_snapshot(theme, &mut rows) {
            rows.push(self.browser_section(snapshot, theme));
        }
        rows
    }

    pub(super) fn external_agent_rows(
        &self,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(snapshot) = self.capability_snapshot(theme, &mut rows) {
            rows.push(self.external_section(snapshot, theme, this));
        }
        rows
    }

    fn capability_action_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        primary: bool,
        theme: Theme,
        this: Entity<OrbitApp>,
        action: CapabilityAction,
    ) -> AnyElement {
        let variant = if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        Button::new(id, variant)
            .size(ButtonSize::Medium)
            .label(label)
            .on_mouse_up(&theme, move |_, _, cx| {
                this.update(cx, |app, cx| {
                    app.apply_capability_action(action.clone(), cx)
                });
            })
            .into_any_element()
    }

    fn persona_section(
        &self,
        snapshot: &CapabilitySnapshot,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> AnyElement {
        let mut rows = Vec::new();
        if snapshot.personas.is_empty() {
            rows.push(self.empty_resource_card(
                theme,
                "icons/spark.svg",
                &tr!("capabilities.no_roles"),
                &tr!("capabilities.no_roles_hint"),
            ));
        }
        for persona in &snapshot.personas {
            let is_default = snapshot.default_persona.as_deref() == Some(persona.id.as_str());
            let detail = format!(
                "{}{}",
                if persona.tools.is_empty() {
                    tr!("capabilities.all_tools")
                } else {
                    persona.tools.join(", ")
                },
                persona
                    .model
                    .as_ref()
                    .map(|model| format!(" · {model}"))
                    .unwrap_or_default()
            );
            let mut actions = div()
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base06.px(&theme));
            actions = actions.child(self.capability_action_button(
                format!("cap-persona-toggle-{}", persona.id),
                if persona.enabled {
                    tr!("capabilities.disable")
                } else {
                    tr!("capabilities.enable")
                },
                false,
                theme,
                this.clone(),
                CapabilityAction::PersonaToggle {
                    id: persona.id.clone(),
                    enabled: !persona.enabled,
                },
            ));
            if !is_default {
                actions = actions.child(self.capability_action_button(
                    format!("cap-persona-default-{}", persona.id),
                    tr!("capabilities.make_default"),
                    false,
                    theme,
                    this.clone(),
                    CapabilityAction::PersonaDefault {
                        id: persona.id.clone(),
                    },
                ));
            }
            actions = actions.child(self.capability_action_button(
                format!("cap-persona-delete-{}", persona.id),
                tr!("capabilities.delete"),
                false,
                theme,
                this.clone(),
                CapabilityAction::PersonaDelete {
                    id: persona.id.clone(),
                },
            ));
            rows.push(self.setting_row(
                theme,
                &persona.name,
                Some(if persona.description.is_empty() {
                    persona.id.as_str()
                } else {
                    persona.description.as_str()
                }),
                Some(&detail),
                Some(actions.into_any_element()),
            ));
        }
        let form = div()
            .w_full()
            .px(DynamicSpacing::Base16.px(&theme))
            .py(DynamicSpacing::Base12.px(&theme))
            .flex()
            .flex_col()
            .gap(DynamicSpacing::Base12.px(&theme))
            .child(
                FormRow::new(
                    tr!("capabilities.role_name"),
                    TextField::new(self.capabilities.persona_name.clone(), theme.background)
                        .render(&theme),
                )
                .render(&theme),
            )
            .child(
                FormRow::new(
                    tr!("capabilities.role_model"),
                    TextField::new(self.capabilities.persona_model.clone(), theme.background)
                        .render(&theme),
                )
                .render(&theme),
            )
            .child(
                FormRow::new(
                    tr!("capabilities.role_tools"),
                    TextField::new(self.capabilities.persona_tools.clone(), theme.background)
                        .render(&theme),
                )
                .render(&theme),
            )
            .child(
                FormRow::new(
                    tr!("capabilities.role_prompt"),
                    TextField::new(self.capabilities.persona_prompt.clone(), theme.background)
                        .multiline(gpui::px(110.))
                        .render(&theme),
                )
                .render(&theme),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(self.capability_action_button(
                        "cap-persona-create",
                        tr!("capabilities.create_role"),
                        true,
                        theme,
                        this,
                        CapabilityAction::PersonaCreate,
                    )),
            )
            .into_any_element();
        rows.push(form);
        self.settings_section(
            theme,
            &tr!("capabilities.role_count", count = snapshot.personas.len()),
            rows,
        )
    }

    fn memory_section(
        &self,
        snapshot: &CapabilitySnapshot,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> AnyElement {
        let mut tabs = div()
            .flex()
            .items_center()
            .gap(DynamicSpacing::Base06.px(&theme));
        for tab in [MemoryTab::Global, MemoryTab::Role, MemoryTab::Project] {
            tabs = tabs.child(self.capability_action_button(
                format!("cap-memory-tab-{}", tab.wire()),
                tab.label(),
                self.capabilities.memory_tab == tab,
                theme,
                this.clone(),
                CapabilityAction::MemoryTab(tab),
            ));
        }
        let role_unavailable =
            self.capabilities.memory_tab == MemoryTab::Role && snapshot.default_persona.is_none();
        let entries = snapshot.memory(self.capabilities.memory_tab);
        let mut rows = vec![div()
            .w_full()
            .px(DynamicSpacing::Base16.px(&theme))
            .py(DynamicSpacing::Base12.px(&theme))
            .flex()
            .items_center()
            .justify_between()
            .child(tabs)
            .when(role_unavailable, |row| {
                row.child(
                    div()
                        .text_size(TextSize::Small.px(&theme))
                        .text_color(theme.warning)
                        .child(tr!("capabilities.scope_unavailable")),
                )
            })
            .into_any_element()];
        if entries.is_empty() {
            rows.push(self.empty_resource_card(
                theme,
                "icons/info.svg",
                &tr!("capabilities.no_memory"),
                &tr!("capabilities.no_memory_hint"),
            ));
        }
        let pages = entries.len().div_ceil(MEMORY_PAGE_SIZE).max(1);
        let page = self.capabilities.memory_page.min(pages - 1);
        let start = page * MEMORY_PAGE_SIZE;
        let end = (start + MEMORY_PAGE_SIZE).min(entries.len());
        for entry in &entries[start..end] {
            let tier = MemoryTier::parse(&entry.tier);
            let actions = div()
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base06.px(&theme))
                .child(self.capability_action_button(
                    format!("cap-memory-tier-{}", entry.id),
                    format!("层：{}", tier.label()),
                    false,
                    theme,
                    this.clone(),
                    CapabilityAction::MemorySetTier {
                        id: entry.id.clone(),
                        tier: tier.next(),
                    },
                ))
                .child(self.capability_action_button(
                    format!("cap-memory-delete-{}", entry.id),
                    tr!("capabilities.delete"),
                    false,
                    theme,
                    this.clone(),
                    CapabilityAction::MemoryDelete {
                        id: entry.id.clone(),
                    },
                ))
                .into_any_element();
            rows.push(self.setting_row(
                theme,
                &entry.title,
                Some(&entry.body),
                Some(&format!("{} · {} · {}", entry.kind, tier.label(), entry.id)),
                Some(actions),
            ));
        }
        if pages > 1 {
            rows.push(
                div()
                    .w_full()
                    .px(DynamicSpacing::Base16.px(&theme))
                    .py(DynamicSpacing::Base08.px(&theme))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(self.capability_action_button(
                        "cap-memory-page-prev",
                        "上一页",
                        false,
                        theme,
                        this.clone(),
                        CapabilityAction::MemoryPagePrev,
                    ))
                    .child(
                        div()
                            .text_size(TextSize::Small.px(&theme))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "第 {}/{} 页 · 共 {} 条",
                                page + 1,
                                pages,
                                entries.len()
                            )),
                    )
                    .child(self.capability_action_button(
                        "cap-memory-page-next",
                        "下一页",
                        false,
                        theme,
                        this.clone(),
                        CapabilityAction::MemoryPageNext,
                    ))
                    .into_any_element(),
            );
        }
        let form = div()
            .w_full()
            .px(DynamicSpacing::Base16.px(&theme))
            .py(DynamicSpacing::Base12.px(&theme))
            .flex()
            .flex_col()
            .gap(DynamicSpacing::Base12.px(&theme))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(DynamicSpacing::Base08.px(&theme))
                    .child(
                        div()
                            .text_size(TextSize::Small.px(&theme))
                            .text_color(theme.text_muted)
                            .child(tr!("capabilities.memory_type")),
                    )
                    .child(self.capability_action_button(
                        "cap-memory-kind",
                        self.capabilities.memory_kind.label(),
                        false,
                        theme,
                        this.clone(),
                        CapabilityAction::MemoryKindCycle,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(DynamicSpacing::Base08.px(&theme))
                    .child(
                        div()
                            .text_size(TextSize::Small.px(&theme))
                            .text_color(theme.text_muted)
                            .child("记忆层级"),
                    )
                    .child(self.capability_action_button(
                        "cap-memory-tier",
                        self.capabilities.memory_tier.label(),
                        false,
                        theme,
                        this.clone(),
                        CapabilityAction::MemoryTierCycle,
                    ))
                    .child(
                        div()
                            .text_size(TextSize::Small.px(&theme))
                            .text_color(theme.text_muted)
                            .child("核心=正文常驻；索引=只带标题；归档=不注入"),
                    ),
            )
            .child(
                FormRow::new(
                    tr!("capabilities.memory_title"),
                    TextField::new(self.capabilities.memory_title.clone(), theme.background)
                        .render(&theme),
                )
                .render(&theme),
            )
            .child(
                FormRow::new(
                    tr!("capabilities.memory_body"),
                    TextField::new(self.capabilities.memory_body.clone(), theme.background)
                        .multiline(gpui::px(90.))
                        .render(&theme),
                )
                .render(&theme),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(self.capability_action_button(
                        "cap-memory-add",
                        tr!("capabilities.add_memory"),
                        true,
                        theme,
                        this,
                        CapabilityAction::MemoryAdd,
                    )),
            )
            .into_any_element();
        rows.push(form);
        self.settings_section(
            theme,
            &tr!(
                "capabilities.memory_count",
                count = snapshot.memory_global.len()
                    + snapshot.memory_role.len()
                    + snapshot.memory_project.len()
            ),
            rows,
        )
    }

    fn mobile_section(
        &self,
        snapshot: &CapabilitySnapshot,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> AnyElement {
        let mut rows = Vec::new();
        let mut actions = div()
            .flex()
            .items_center()
            .gap(DynamicSpacing::Base06.px(&theme));
        actions = actions.child(self.capability_action_button(
            "cap-mobile-toggle",
            if snapshot.mobile.running {
                tr!("capabilities.stop")
            } else {
                tr!("capabilities.start")
            },
            !snapshot.mobile.running,
            theme,
            this.clone(),
            if snapshot.mobile.running {
                CapabilityAction::MobileStop
            } else {
                CapabilityAction::MobileStart
            },
        ));
        if snapshot.mobile.pairing_url.is_some() || snapshot.mobile.join_url.is_some() {
            actions = actions
                .child(self.capability_action_button(
                    "cap-mobile-copy",
                    tr!("capabilities.copy"),
                    false,
                    theme,
                    this.clone(),
                    CapabilityAction::CopyPairing,
                ))
                .child(self.capability_action_button(
                    "cap-mobile-open",
                    tr!("capabilities.open"),
                    false,
                    theme,
                    this.clone(),
                    CapabilityAction::OpenPairing,
                ));
        }
        let detail = snapshot
            .mobile
            .pairing_url
            .clone()
            .or_else(|| snapshot.mobile.public_url.clone())
            .or_else(|| snapshot.mobile.relay_url.clone())
            .unwrap_or_else(|| tr!("capabilities.mobile_stopped"));
        let mobile_title = if snapshot.mobile.running {
            tr!("capabilities.mobile_running", pid = snapshot.mobile.pid)
        } else {
            tr!("capabilities.mobile_stopped")
        };
        rows.push(self.setting_row(
            theme,
            &tr!("capabilities.mobile"),
            Some(&tr!("capabilities.mobile_desc")),
            Some(&detail),
            Some(actions.into_any_element()),
        ));

        let relay_status = if snapshot.mobile.relay_connected {
            tr!("capabilities.mobile_connected")
        } else if let Some(error) = snapshot.mobile.relay_error.as_deref() {
            error.to_string()
        } else if snapshot.mobile.relay_configured {
            tr!("capabilities.mobile_disconnected")
        } else {
            tr!("capabilities.mobile_relay_hint")
        };
        let relay_form = div()
            .w_full()
            .px(DynamicSpacing::Base16.px(&theme))
            .py(DynamicSpacing::Base12.px(&theme))
            .flex()
            .flex_col()
            .gap(DynamicSpacing::Base12.px(&theme))
            .child(
                FormRow::new(
                    tr!("capabilities.mobile_relay_url"),
                    TextField::new(self.capabilities.relay_url.clone(), theme.background)
                        .render(&theme),
                )
                .hint(tr!("capabilities.mobile_relay_url_hint"))
                .render(&theme),
            )
            .child(
                FormRow::new(
                    tr!("capabilities.mobile_relay_credential"),
                    TextField::new(self.capabilities.relay_credential.clone(), theme.background)
                        .render(&theme),
                )
                .hint(tr!("capabilities.mobile_relay_credential_hint"))
                .render(&theme),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(DynamicSpacing::Base08.px(&theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(TextSize::Small.px(&theme))
                            .text_color(if snapshot.mobile.relay_error.is_some() {
                                theme.error
                            } else {
                                theme.text_muted
                            })
                            .child(relay_status),
                    )
                    .child(self.capability_action_button(
                        "cap-mobile-apply",
                        tr!("capabilities.mobile_apply"),
                        true,
                        theme,
                        this.clone(),
                        CapabilityAction::MobileApply,
                    )),
            )
            .into_any_element();
        rows.push(relay_form);

        if snapshot.mobile.relay_configured {
            let mut join_actions = div()
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base06.px(&theme));
            join_actions = join_actions.child(self.capability_action_button(
                "cap-mobile-refresh-join",
                tr!("capabilities.mobile_refresh_join"),
                false,
                theme,
                this.clone(),
                CapabilityAction::MobileRefreshJoin,
            ));
            if snapshot.mobile.join_url.is_some() {
                join_actions = join_actions
                    .child(self.capability_action_button(
                        "cap-mobile-copy-join",
                        tr!("capabilities.copy"),
                        false,
                        theme,
                        this.clone(),
                        CapabilityAction::CopyPairing,
                    ))
                    .child(self.capability_action_button(
                        "cap-mobile-open-join",
                        tr!("capabilities.open"),
                        false,
                        theme,
                        this.clone(),
                        CapabilityAction::OpenPairing,
                    ));
            }
            let join_detail = snapshot
                .mobile
                .join_url
                .clone()
                .unwrap_or_else(|| tr!("capabilities.mobile_join_expired"));
            let join_title = snapshot
                .mobile
                .join_code
                .clone()
                .map(|code| format!("{} {code}", tr!("capabilities.mobile_join_code")))
                .unwrap_or_else(|| tr!("capabilities.mobile_join_code"));
            rows.push(self.setting_row(
                theme,
                &join_title,
                Some(&join_detail),
                Some(&tr!("capabilities.mobile_join_hint")),
                Some(join_actions.into_any_element()),
            ));
        }

        for request in &snapshot.mobile.pending {
            let mut request_actions = div()
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base06.px(&theme));
            request_actions = request_actions
                .child(self.capability_action_button(
                    format!("cap-mobile-approve-{}", request.request_id),
                    tr!("capabilities.mobile_approve"),
                    true,
                    theme,
                    this.clone(),
                    CapabilityAction::MobileDecide {
                        request_id: request.request_id.clone(),
                        approve: true,
                    },
                ))
                .child(self.capability_action_button(
                    format!("cap-mobile-reject-{}", request.request_id),
                    tr!("capabilities.mobile_reject"),
                    false,
                    theme,
                    this.clone(),
                    CapabilityAction::MobileDecide {
                        request_id: request.request_id.clone(),
                        approve: false,
                    },
                ));
            let meta = format!(
                "{} {}",
                tr!("capabilities.mobile_verify_code"),
                request.verify_code
            );
            rows.push(self.setting_row(
                theme,
                &request.device_name,
                Some(&request.platform),
                Some(&meta),
                Some(request_actions.into_any_element()),
            ));
        }

        self.settings_section(theme, &mobile_title, rows)
    }

    fn computer_use_section(
        &self,
        snapshot: &CapabilitySnapshot,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> AnyElement {
        let computer = &snapshot.computer;
        let mut actions = div()
            .flex()
            .items_center()
            .gap(DynamicSpacing::Base06.px(&theme));
        if computer.available {
            actions = actions.child(self.capability_action_button(
                "cap-computer-refresh",
                tr!("capabilities.computer_refresh"),
                false,
                theme,
                this.clone(),
                CapabilityAction::Refresh,
            ));
            actions = actions.child(self.capability_action_button(
                "cap-computer-permissions",
                tr!("capabilities.permissions"),
                false,
                theme,
                this,
                CapabilityAction::OpenPermissions,
            ));
        }
        let permission_row = |title: String,
                              detail: String,
                              state: PermissionState|
         -> AnyElement {
            let (dot, ink) = match state {
                PermissionState::Granted => (theme.success, theme.text_secondary),
                PermissionState::Denied => (theme.error, theme.error),
                PermissionState::Unknown | PermissionState::NotRequired => {
                    (theme.text_muted, theme.text_muted)
                }
            };
            let status = div()
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base06.px(&theme))
                .child(div().size(px(7.)).rounded_full().bg(dot))
                .child(
                    div()
                        .text_size(TextSize::Small.px(&theme))
                        .text_color(ink)
                        .child(state.label()),
                )
                .into_any_element();
            self.setting_row(theme, &title, Some(&detail), None, Some(status))
        };
        let detail = computer.detail();
        let mut rows = vec![self.setting_row(
            theme,
            &tr!("capabilities.desktop_access"),
            Some(&tr!("capabilities.computer_desc")),
            detail.as_deref(),
            Some(actions.into_any_element()),
        )];
        if computer.available {
            rows.push(permission_row(
                tr!("capabilities.computer_accessibility"),
                tr!("capabilities.computer_accessibility_desc"),
                computer.accessibility,
            ));
            rows.push(permission_row(
                tr!("capabilities.computer_screen_recording"),
                tr!("capabilities.computer_screen_recording_desc"),
                computer.screen_recording,
            ));
            rows.push(permission_row(
                tr!("capabilities.computer_automation"),
                tr!("capabilities.computer_automation_desc"),
                computer.automation,
            ));
        }
        self.settings_section(
            theme,
            &computer.status_title(),
            rows,
        )
    }

    fn browser_section(&self, snapshot: &CapabilitySnapshot, theme: Theme) -> AnyElement {
        let detail = if snapshot.browser.detail.is_empty() {
            None
        } else {
            Some(snapshot.browser.detail.as_str())
        };
        self.settings_section(
            theme,
            &if snapshot.browser.available {
                tr!("capabilities.browser_ready")
            } else {
                tr!("capabilities.browser_missing")
            },
            vec![self.setting_row(
                theme,
                &tr!("capabilities.browser"),
                Some(&tr!("capabilities.browser_desc")),
                detail,
                None,
            )],
        )
    }

    fn external_section(
        &self,
        snapshot: &CapabilitySnapshot,
        theme: Theme,
        this: Entity<OrbitApp>,
    ) -> AnyElement {
        let mut rows = Vec::new();
        for agent in &snapshot.agents {
            let selected = self.capabilities.external_agent == agent.id;
            rows.push(self.setting_row(
                theme,
                &agent.label,
                Some(agent.path.as_deref().unwrap_or("未在 PATH 中找到")),
                None,
                Some(self.capability_action_button(
                    format!("cap-agent-{}", agent.id),
                    if selected {
                        tr!("capabilities.selected")
                    } else {
                        tr!("capabilities.select")
                    },
                    selected,
                    theme,
                    this.clone(),
                    CapabilityAction::ExternalAgentSelect(agent.id.clone()),
                )),
            ));
        }
        for task in &snapshot.tasks {
            let mut actions = div()
                .flex()
                .items_center()
                .gap(DynamicSpacing::Base06.px(&theme));
            if task.state == "running" {
                actions = actions.child(self.capability_action_button(
                    format!("cap-task-cancel-{}", task.id),
                    tr!("capabilities.cancel"),
                    false,
                    theme,
                    this.clone(),
                    CapabilityAction::ExternalCancel {
                        id: task.id.clone(),
                    },
                ));
            }
            rows.push(self.setting_row(
                theme,
                &format!("{} · {}", task.agent, task.id),
                Some(
                    &(if task.output_tail.is_empty() {
                        task.prompt.clone()
                    } else {
                        task.output_tail.clone()
                    }),
                ),
                Some(&format!(
                    "{}{}",
                    task.state,
                    task.exit_code
                        .map(|code| format!(" · exit {code}"))
                        .unwrap_or_default()
                )),
                Some(actions.into_any_element()),
            ));
        }
        if snapshot.tasks.is_empty() {
            rows.push(self.empty_resource_card(
                theme,
                "icons/task.svg",
                &tr!("capabilities.no_tasks"),
                &tr!("capabilities.no_tasks_hint"),
            ));
        }
        let form = div()
            .w_full()
            .px(DynamicSpacing::Base16.px(&theme))
            .py(DynamicSpacing::Base12.px(&theme))
            .flex()
            .flex_col()
            .gap(DynamicSpacing::Base12.px(&theme))
            .child(
                FormRow::new(
                    tr!("capabilities.agent_prompt"),
                    TextField::new(self.capabilities.external_prompt.clone(), theme.background)
                        .multiline(gpui::px(84.))
                        .render(&theme),
                )
                .hint(tr!("capabilities.agent_hint"))
                .render(&theme),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(self.capability_action_button(
                        "cap-external-start",
                        tr!("capabilities.launch_agent"),
                        true,
                        theme,
                        this,
                        CapabilityAction::ExternalStart,
                    )),
            )
            .into_any_element();
        rows.push(form);
        self.settings_section(
            theme,
            &tr!(
                "capabilities.external_count",
                count = snapshot
                    .agents
                    .iter()
                    .filter(|agent| agent.available)
                    .count()
            ),
            rows,
        )
    }
}

#[cfg(test)]
mod computer_view_tests {
    use super::*;

    fn report(accessibility: &str) -> Value {
        json!({
            "available": true,
            "ready": accessibility == "granted",
            "permission": accessibility,
            "adapterVersion": "1.3.1",
            "permissions": {
                "accessibility": {"state": accessibility},
                "screen_recording": {"state": "granted"},
                "automation": {"state": "unknown"}
            }
        })
    }

    #[test]
    fn a_binary_with_denied_accessibility_is_not_ready() {
        let view = ComputerView::parse(Some(&report("denied")));
        assert!(view.available);
        assert!(!view.ready);
        assert_eq!(view.accessibility, PermissionState::Denied);
    }

    #[test]
    fn granted_accessibility_is_ready_even_when_automation_is_unknown() {
        let view = ComputerView::parse(Some(&report("granted")));
        assert!(view.ready);
        assert_eq!(view.accessibility, PermissionState::Granted);
        assert_eq!(view.automation, PermissionState::Unknown);
    }

    #[test]
    fn the_detail_line_never_contains_raw_status_json() {
        let view = ComputerView::parse(Some(&report("granted")));
        let detail = view.detail().unwrap_or_default();
        assert_eq!(detail, "agent-desktop 1.3.1");
        assert!(!detail.contains('{'));
    }

    #[test]
    fn an_old_aggregate_report_still_maps_to_accessibility() {
        let view = ComputerView::parse(Some(&json!({
            "available": true,
            "permission": "granted"
        })));
        assert_eq!(view.accessibility, PermissionState::Granted);
    }
}
