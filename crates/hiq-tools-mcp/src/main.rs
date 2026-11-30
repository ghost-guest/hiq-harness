//! HIQ tool sidecar: browser CDP, desktop accessibility, and external agents.
//!
//! Runtime choices follow `docs/CAPABILITY-RESEARCH.md`:
//! - browser: `chromiumoxide 0.9.1` (pure Rust CDP)
//! - desktop: `agent-desktop` CLI (OS accessibility tree; no screenshots)
//! - external agents: verified non-interactive CLI adapters in
//!   `hiq_capabilities::external_agent`
//!
//! The sidecar is registered as a project MCP server, so every HIQ session can
//! discover these tools without changing Dima's core.

use std::{collections::HashSet, env, path::PathBuf, process::Stdio, sync::Arc, time::Duration};

use chromiumoxide::{
    browser::{Browser, BrowserConfig},
    page::Page,
};
use futures::StreamExt;
use hiq_capabilities::external_agent::{AgentKind, AgentPermission, ExternalAgentStore};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router, ServerHandler, ServiceExt,
};
use serde_json::{json, Value};
use tokio::{process::Command, sync::Mutex, time::timeout};

const DESKTOP_TIMEOUT: Duration = Duration::from_secs(90);
const BROWSER_NAV_TIMEOUT: Duration = Duration::from_secs(45);

struct BrowserSession {
    browser: Browser,
    page: Page,
    _handler: tokio::task::JoinHandle<()>,
}

#[derive(Clone)]
struct ToolsServer {
    browser: Arc<Mutex<Option<BrowserSession>>>,
    /// One `agent-desktop` session per HIQ conversation. The CLI scopes its
    /// presentation cursor and ref map by this id; a constant would let two
    /// open conversations cancel each other's overlay.
    desktop_session: Arc<Mutex<Option<String>>>,
    external: ExternalAgentStore,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct BrowserOpenArgs {
    url: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct BrowserClickArgs {
    selector: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct BrowserTypeArgs {
    selector: String,
    text: String,
    #[serde(default)]
    submit: bool,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct BrowserEvalArgs {
    expression: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DesktopSnapshotArgs {
    app: String,
    #[serde(default = "default_true")]
    interactive: bool,
    window_id: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DesktopRefArgs {
    ref_id: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DesktopTypeArgs {
    ref_id: String,
    text: String,
    #[serde(default)]
    replace: bool,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DesktopPressArgs {
    keys: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct AgentStartArgs {
    agent: String,
    prompt: String,
    cwd: Option<String>,
    access_mode: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct AgentIdArgs {
    task_id: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct AgentReadArgs {
    task_id: String,
    max_bytes: Option<usize>,
}

impl ToolsServer {
    fn new() -> Self {
        Self {
            browser: Arc::new(Mutex::new(None)),
            desktop_session: Arc::new(Mutex::new(None)),
            external: ExternalAgentStore::from_env(),
            tool_router: filter_router(tool_allowlist()),
        }
    }

    async fn browser_page(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<BrowserSession>>, String> {
        let mut guard = self.browser.lock().await;
        if guard.is_none() {
            let config = BrowserConfig::builder()
                .new_headless_mode()
                .window_size(1440, 1000)
                .build()
                .map_err(|error| format!("Chrome 配置失败：{error}"))?;
            let (browser, mut handler) = Browser::launch(config)
                .await
                .map_err(|error| format!("启动 Chrome/CDP 失败：{error}"))?;
            let handle = tokio::spawn(async move {
                while let Some(event) = handler.next().await {
                    if event.is_err() {
                        break;
                    }
                }
            });
            let page = browser
                .new_page("about:blank")
                .await
                .map_err(|error| format!("创建浏览器页面失败：{error}"))?;
            *guard = Some(BrowserSession {
                browser,
                page,
                _handler: handle,
            });
        }
        Ok(guard)
    }

    async fn desktop(&self, args: &[String]) -> String {
        let Some(binary) = find_agent_desktop() else {
            return error_json(
                "agent-desktop 未安装",
                "把 agent-desktop 放到 HIQ.app/Contents/Resources/bin，或加入 PATH。",
            );
        };
        let mut command = Command::new(binary);
        if env::var("HIQ_COMPUTER_USE_HEADED").is_ok_and(|value| value == "1") {
            command.arg("--headed");
        }
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hiq_capabilities::hide_console(command.as_std_mut());
        match timeout(DESKTOP_TIMEOUT, command.output()).await {
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                if output.status.success() {
                    if stdout.is_empty() {
                        r#"{"ok":true}"#.to_string()
                    } else {
                        stdout
                    }
                } else {
                    error_json(
                        "agent-desktop 执行失败",
                        &if stdout.is_empty() { stderr } else { stdout },
                    )
                }
            }
            Ok(Err(error)) => error_json("启动 agent-desktop 失败", &error.to_string()),
            Err(_) => error_json(
                "agent-desktop 超时",
                &format!("{} 秒内没有返回", DESKTOP_TIMEOUT.as_secs()),
            ),
        }
    }

    /// Lazily create the per-conversation `agent-desktop` session and turn on
    /// its presentation-only cursor. `--no-trace` keeps the session manifest
    /// light: HIQ uses the session for overlay/ref scoping, not for trace
    /// replay. A session failure must never fail the actual desktop action,
    /// so every error here degrades to "run without a session".
    async fn ensure_desktop_session(&self) -> Option<String> {
        if env::var("HIQ_COMPUTER_CURSOR").is_ok_and(|value| value == "off") {
            return None;
        }
        let mut guard = self.desktop_session.lock().await;
        if let Some(session) = guard.as_ref() {
            return Some(session.clone());
        }
        let Some(binary) = find_agent_desktop() else {
            return None;
        };
        let conversation = env::var("HIQ_SESSION_ID").unwrap_or_else(|_| "hiq".to_string());
        let name = format!("hiq-{conversation}");
        let mut output = start_agent_desktop_session(&binary, &name, true)
            .await
            .ok()?;
        if !output.status.success() {
            // The overlay is best-effort (older builds or a headless host may
            // refuse it); the session itself still scopes refs.
            output = start_agent_desktop_session(&binary, &name, false)
                .await
                .ok()?;
        }
        if !output.status.success() {
            eprintln!(
                "[hiq-tools] agent-desktop session start failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            return None;
        }
        let session = session_id_from_start(&output.stdout)?;
        // `session start --cursor` installs the default look; re-enabling with
        // a label is what makes the overlay read as HIQ rather than an
        // anonymous pointer. Best-effort: the ref-scoped session is still
        // useful when a host cannot render the overlay.
        let mut command = Command::new(&binary);
        command
            .args([
                "cursor-overlay",
                "enable",
                "--session",
                &session,
                "--label",
                "HIQ",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hiq_capabilities::hide_console(command.as_std_mut());
        let _ = command.output().await;
        *guard = Some(session.clone());
        Some(session)
    }

    /// Desktop UI actions share one session. Status/permissions probes stay
    /// session-less: they only read TCC state and must not create an overlay.
    async fn desktop_action(&self, args: &[String]) -> String {
        let session = self.ensure_desktop_session().await;
        let mut scoped = Vec::with_capacity(args.len() + 2);
        if let Some(session) = session {
            scoped.push("--session".to_string());
            scoped.push(session);
        }
        scoped.extend_from_slice(args);
        self.desktop(&scoped).await
    }
}

/// A role may narrow the HIQ MCP surface. The value is a comma-separated list
/// of canonical tool names (`desktop_status`, ...); an absent variable means
/// "all tools", while an empty value means "none". `rmcp`'s `disable_route`
/// both hides the tool from `tools/list` and makes `tools/call` answer
/// "tool not found", so the boundary is enforced by the SDK, not a prompt.
fn tool_allowlist() -> Option<HashSet<String>> {
    env::var("HIQ_TOOL_ALLOW").ok().map(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    })
}

fn filter_router(allowed: Option<HashSet<String>>) -> ToolRouter<ToolsServer> {
    let mut router = ToolsServer::tool_router();
    if let Some(allowed) = allowed {
        for tool in router.list_all() {
            if !allowed.contains(tool.name.as_ref()) {
                router.disable_route(tool.name);
            }
        }
    }
    router
}

#[tool_router]
impl ToolsServer {
    #[tool(
        description = "在无头 Chrome 中打开网页，返回标题、URL 和可交互元素。用于需要浏览器操作的开发/验证任务。"
    )]
    async fn browser_open(
        &self,
        Parameters(BrowserOpenArgs { url }): Parameters<BrowserOpenArgs>,
    ) -> String {
        let guard = match self.browser_page().await {
            Ok(guard) => guard,
            Err(error) => return error_json("浏览器启动失败", &error),
        };
        let session = guard.as_ref().expect("browser session initialized");
        let navigation = timeout(BROWSER_NAV_TIMEOUT, async {
            session.page.goto(url.clone()).await?;
            session.page.wait_for_navigation().await?;
            Ok::<_, chromiumoxide::error::CdpError>(())
        })
        .await;
        match navigation {
            Ok(Ok(())) => browser_snapshot(&session.page).await,
            Ok(Err(error)) => error_json("打开网页失败", &error.to_string()),
            Err(_) => error_json(
                "打开网页超时",
                &format!("{} 秒内没有完成导航", BROWSER_NAV_TIMEOUT.as_secs()),
            ),
        }
    }

    #[tool(description = "读取当前浏览器页面的标题、URL、正文摘要和可交互元素。")]
    async fn browser_snapshot(&self) -> String {
        let guard = match self.browser_page().await {
            Ok(guard) => guard,
            Err(error) => return error_json("浏览器启动失败", &error),
        };
        let session = guard.as_ref().expect("browser session initialized");
        browser_snapshot(&session.page).await
    }

    #[tool(description = "按 CSS selector 点击当前浏览器页面中的元素，然后返回新的页面观察。")]
    async fn browser_click(
        &self,
        Parameters(BrowserClickArgs { selector }): Parameters<BrowserClickArgs>,
    ) -> String {
        let guard = match self.browser_page().await {
            Ok(guard) => guard,
            Err(error) => return error_json("浏览器启动失败", &error),
        };
        let session = guard.as_ref().expect("browser session initialized");
        match session.page.find_element(selector.clone()).await {
            Ok(element) => match element.click().await {
                Ok(_) => {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    browser_snapshot(&session.page).await
                }
                Err(error) => error_json("点击失败", &error.to_string()),
            },
            Err(error) => error_json("找不到目标元素", &format!("selector={selector}; {error}")),
        }
    }

    #[tool(description = "向当前浏览器页面的输入框写入文本；submit=true 时按 Enter。")]
    async fn browser_type(
        &self,
        Parameters(BrowserTypeArgs {
            selector,
            text,
            submit,
        }): Parameters<BrowserTypeArgs>,
    ) -> String {
        let guard = match self.browser_page().await {
            Ok(guard) => guard,
            Err(error) => return error_json("浏览器启动失败", &error),
        };
        let session = guard.as_ref().expect("browser session initialized");
        let element = match session.page.find_element(selector.clone()).await {
            Ok(element) => element,
            Err(error) => {
                return error_json("找不到输入元素", &format!("selector={selector}; {error}"))
            }
        };
        if let Err(error) = element.click().await {
            return error_json("聚焦输入框失败", &error.to_string());
        }
        if let Err(error) = element.type_str(text).await {
            return error_json("写入文本失败", &error.to_string());
        }
        if submit {
            if let Err(error) = session.page.evaluate("document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}))").await {
                return error_json("提交输入失败", &error.to_string());
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        browser_snapshot(&session.page).await
    }

    #[tool(
        description = "在浏览器页面执行 JavaScript 并返回 JSON 结果。只用于用户明确要求的网页读取或自动化。"
    )]
    async fn browser_eval(
        &self,
        Parameters(BrowserEvalArgs { expression }): Parameters<BrowserEvalArgs>,
    ) -> String {
        let guard = match self.browser_page().await {
            Ok(guard) => guard,
            Err(error) => return error_json("浏览器启动失败", &error),
        };
        let session = guard.as_ref().expect("browser session initialized");
        match session.page.evaluate(expression.clone()).await {
            Ok(result) => match result.into_value::<Value>() {
                Ok(value) => json!({"ok": true, "result": value}).to_string(),
                Err(error) => error_json("JavaScript 返回值不是 JSON 兼容类型", &error.to_string()),
            },
            Err(error) => error_json("执行 JavaScript 失败", &error.to_string()),
        }
    }

    #[tool(description = "关闭 HIQ 启动的浏览器进程，释放资源。")]
    async fn browser_close(&self) -> String {
        let mut guard = self.browser.lock().await;
        if let Some(mut session) = guard.take() {
            let _ = session.browser.close().await;
            session._handler.abort();
        }
        r#"{"ok":true,"closed":true}"#.to_string()
    }

    #[tool(
        description = "检查 agent-desktop 与辅助功能权限状态。Computer Use 第一次使用前先调用。"
    )]
    async fn desktop_status(&self) -> String {
        self.desktop(&["status".to_string()]).await
    }

    #[tool(description = "读取 macOS 应用的无障碍树并返回可操作 ref。不会截屏。")]
    async fn desktop_snapshot(
        &self,
        Parameters(DesktopSnapshotArgs {
            app,
            interactive,
            window_id,
        }): Parameters<DesktopSnapshotArgs>,
    ) -> String {
        let mut args = vec!["snapshot".to_string(), "--app".to_string(), app];
        if interactive {
            args.push("-i".to_string());
        }
        if let Some(window_id) = window_id {
            args.push("--window-id".to_string());
            args.push(window_id);
        }
        self.desktop_action(&args).await
    }

    #[tool(description = "点击 desktop_snapshot 返回的完整 ref（例如 @s8f3k2p9:e8）。")]
    async fn desktop_click(
        &self,
        Parameters(DesktopRefArgs { ref_id }): Parameters<DesktopRefArgs>,
    ) -> String {
        self.desktop_action(&["click".to_string(), ref_id]).await
    }

    #[tool(description = "向 desktop_snapshot 返回的输入 ref 写入文本。")]
    async fn desktop_type(
        &self,
        Parameters(DesktopTypeArgs {
            ref_id,
            text,
            replace,
        }): Parameters<DesktopTypeArgs>,
    ) -> String {
        let mut args = vec!["type".to_string(), ref_id];
        if replace {
            args.push("--replace".to_string());
        }
        args.push(text);
        self.desktop_action(&args).await
    }

    #[tool(
        description = "发送键盘快捷键。修饰键用当前平台的主修饰键：macOS 用 cmd+s，Windows/Linux 用 ctrl+s；也支持 enter、ctrl+shift+p。"
    )]
    async fn desktop_press(
        &self,
        Parameters(DesktopPressArgs { keys }): Parameters<DesktopPressArgs>,
    ) -> String {
        self.desktop_action(&["press".to_string(), keys]).await
    }

    #[tool(description = "列出 HIQ 支持的外部 Agent 及本机安装状态。")]
    async fn external_agents(&self) -> String {
        json!({"ok": true, "agents": self.external.list()}).to_string()
    }

    #[tool(
        description = "启动一个外部 coding agent 任务（codex / claude / pi / opencode）。任务在后台运行，返回 task_id。"
    )]
    async fn external_agent_start(
        &self,
        Parameters(AgentStartArgs {
            agent,
            prompt,
            cwd,
            access_mode,
        }): Parameters<AgentStartArgs>,
    ) -> String {
        let Some(agent) = AgentKind::parse(&agent) else {
            return error_json("未知外部 Agent", "可用值：codex / claude / pi / opencode");
        };
        let cwd = cwd
            .map(PathBuf::from)
            .or_else(|| env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let access_mode = access_mode.unwrap_or_else(|| "supervised".to_string());
        match self.external.start(
            agent,
            &cwd,
            &prompt,
            AgentPermission::from_access_mode(&access_mode),
        ) {
            Ok(task) => json!({"ok": true, "task": task}).to_string(),
            Err(error) => error_json("启动外部 Agent 失败", &error.to_string()),
        }
    }

    #[tool(description = "列出本次 HIQ 启动过的外部 Agent 任务。")]
    async fn external_agent_list(&self) -> String {
        json!({"ok": true, "tasks": self.external.list_tasks()}).to_string()
    }

    #[tool(description = "查询外部 Agent 任务状态和输出尾部。")]
    async fn external_agent_status(
        &self,
        Parameters(AgentIdArgs { task_id }): Parameters<AgentIdArgs>,
    ) -> String {
        match self.external.status(&task_id) {
            Ok(status) => json!({"ok": true, "status": status}).to_string(),
            Err(error) => error_json("查询外部 Agent 失败", &error.to_string()),
        }
    }

    #[tool(description = "读取外部 Agent 的完整输出尾部；默认最多 64KB。")]
    async fn external_agent_read(
        &self,
        Parameters(AgentReadArgs { task_id, max_bytes }): Parameters<AgentReadArgs>,
    ) -> String {
        match self.external.read(&task_id, max_bytes.unwrap_or(64 * 1024)) {
            Ok(text) => json!({"ok": true, "text": text}).to_string(),
            Err(error) => error_json("读取外部 Agent 失败", &error.to_string()),
        }
    }

    #[tool(description = "取消外部 Agent 任务：先 TERM，超时后 KILL。")]
    async fn external_agent_cancel(
        &self,
        Parameters(AgentIdArgs { task_id }): Parameters<AgentIdArgs>,
    ) -> String {
        match self.external.cancel(&task_id) {
            Ok(()) => json!({"ok": true, "cancelled": task_id}).to_string(),
            Err(error) => error_json("取消外部 Agent 失败", &error.to_string()),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for ToolsServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(
                "HIQ tools: CDP browser control, accessibility-based desktop control, and external coding-agent tasks.",
            )
            .with_server_info(rmcp::model::Implementation::new(
                "hiq-tools-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
    }
}

async fn browser_snapshot(page: &Page) -> String {
    let expression = r#"JSON.stringify({
      title: document.title,
      url: location.href,
      text: (document.body?.innerText || "").slice(0, 8000),
      elements: [...document.querySelectorAll('a,button,input,textarea,select,[role],[contenteditable="true"]')]
        .slice(0, 200)
        .map((element) => {
          const box = element.getBoundingClientRect();
          const label = element.getAttribute('aria-label') || element.getAttribute('name') ||
            element.getAttribute('placeholder') || element.innerText || element.value || '';
          let selector = element.tagName.toLowerCase();
          if (element.id) selector += '#' + CSS.escape(element.id);
          else if (element.getAttribute('name')) selector += '[name="' + CSS.escape(element.getAttribute('name')) + '"]';
          else if (element.getAttribute('type')) selector += '[type="' + CSS.escape(element.getAttribute('type')) + '"]';
          return {
            tag: element.tagName.toLowerCase(),
            role: element.getAttribute('role'),
            label: String(label).trim().slice(0, 160),
            selector,
            visible: box.width > 0 && box.height > 0,
          };
        })
        .filter((item) => item.visible)
    })"#;
    match page.evaluate(expression).await {
        Ok(result) => match result.into_value::<String>() {
            Ok(text) => format!(r#"{{"ok":true,"snapshot":{text}}}"#),
            Err(error) => error_json("页面观察结果不是字符串", &error.to_string()),
        },
        Err(error) => error_json("读取页面 DOM 失败", &error.to_string()),
    }
}

fn error_json(title: &str, detail: &str) -> String {
    json!({
        "ok": false,
        "error": {
            "title": title,
            "detail": detail,
        }
    })
    .to_string()
}

fn find_agent_desktop() -> Option<PathBuf> {
    if let Some(path) = env::var_os("HIQ_AGENT_DESKTOP_BIN").map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(executable) = env::current_exe() {
        if let Some(directory) = executable.parent() {
            let name = if cfg!(windows) {
                "agent-desktop.exe"
            } else {
                "agent-desktop"
            };
            for candidate in [
                directory.join(name),
                directory.join("../Resources/bin").join(name),
                directory.join("../../Resources/bin").join(name),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let path = env::var_os("PATH")?;
    let name = if cfg!(windows) {
        "agent-desktop.exe"
    } else {
        "agent-desktop"
    };
    env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

/// `session start` answers with the standard CLI envelope; only the id is
/// needed here. Kept pure so the overlay wiring can be tested without macOS.
fn session_id_from_start(stdout: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(stdout).ok()?;
    value
        .pointer("/data/session_id")
        .and_then(Value::as_str)
        .map(str::to_string)
}

async fn start_agent_desktop_session(
    binary: &std::path::Path,
    name: &str,
    cursor: bool,
) -> std::io::Result<std::process::Output> {
    let mut command = Command::new(binary);
    command.args(["session", "start", "--name", name, "--no-trace"]);
    if cursor {
        command.arg("--cursor");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hiq_capabilities::hide_console(command.as_std_mut());
    command.output().await
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let tools = ToolsServer::new();
    let desktop_session = tools.desktop_session.clone();
    // Old sessions are only useful while their overlay child is alive; a
    // killed HIQ window cannot end its session, so sweep provably-stale ones
    // whenever a new sidecar starts.
    if let Some(binary) = find_agent_desktop() {
        tokio::spawn(async move {
            let mut command = Command::new(binary);
            command.args(["session", "gc"]);
            hiq_capabilities::hide_console(command.as_std_mut());
            let _ = command.output().await;
        });
    }
    let server = tools.serve(rmcp::transport::stdio()).await?;
    server.waiting().await?;
    let session = desktop_session.lock().await.clone();
    if let (Some(binary), Some(session)) = (find_agent_desktop(), session) {
        let mut command = Command::new(binary);
        command.args(["session", "end", "--session", &session]);
        hiq_capabilities::hide_console(command.as_std_mut());
        let _ = command.output().await;
    }
    Ok(())
}

#[cfg(test)]
mod desktop_session_tests {
    use super::*;

    #[test]
    fn reads_the_session_id_from_the_cli_envelope() {
        let stdout = br#"{"version":"2.6","ok":true,"command":"session","data":{"session_id":"run-42","name":"hiq-demo"}}"#;
        assert_eq!(session_id_from_start(stdout).as_deref(), Some("run-42"));
    }

    #[test]
    fn a_failed_envelope_has_no_session_id() {
        let stdout = br#"{"version":"2.6","ok":false,"error":{"code":"X"}}"#;
        assert_eq!(session_id_from_start(stdout), None);
    }
}
