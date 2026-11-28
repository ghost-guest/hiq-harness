//! Seam ② over HTTP: the only transport where the engine is *not* tool-free.
//!
//! Why this exists: `codewhale app-server --stdio` is a compatibility control
//! channel and rejects anything that needs tools or approvals
//! ("tool-free turn requests require explicit allowed_tools: []"). The runtime API
//! with tools, approvals and events is `app-server --http` on `/v1/*`.
//!
//! Verified against codewhale 0.10.3 by hand before writing this:
//!   GET  /healthz                    → {"status":"ok","protocol":"v2",…}
//!   GET  /v1/models                  → model catalogue
//!   POST /v1/threads {}              → {"id":"thr_…", "model":"deepseek-flash", …}
//!   POST /v1/threads/{id}/turns      → {"prompt":"…"} accepted; provider error if no key
//!   POST /v1/threads/{id}/turns/{t}/interrupt, …/steer, GET …/events (SSE)
//!
//! `curl` is used instead of an HTTP crate on purpose: this crate stays free of
//! network dependencies, and a supervisor that can be debugged with one shell
//! command is a supervisor that can be debugged at 3am.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use crate::engine::Engine;
use crate::permission::{self, AccessMode};
use crate::protocol::Frame;

/// Read the `POST /v1/threads` body from an operator-supplied source.
///
/// File first: `open --env` (used for the packaged .app) strips embedded
/// quotes, so the JSON has to travel as a file when the app is launched that
/// way. The inline variable remains for `DEV=1` runs, which exec the binary
/// directly and do not go through LaunchServices.
fn thread_body_from_env() -> Result<Value> {
    parse_thread_body(
        std::env::var("HARNESSD_THREAD_BODY").ok(),
        std::env::var_os("HARNESSD_THREAD_BODY_FILE").map(std::path::PathBuf::from),
    )
}

fn parse_thread_body(inline: Option<String>, file: Option<std::path::PathBuf>) -> Result<Value> {
    if let Some(path) = file {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("read HARNESSD_THREAD_BODY_FILE {}", path.display()))?;
        return serde_json::from_str(&text)
            .with_context(|| format!("parse HARNESSD_THREAD_BODY_FILE {}", path.display()));
    }
    match inline {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(&text)
            .context("parse HARNESSD_THREAD_BODY (expected a JSON object)"),
        _ => Ok(json!({})),
    }
}

pub struct HttpEngine {
    base: String,
    token: Option<String>,
    /// Extra fields for `POST /v1/threads` (`model`, `auto_approve`, `mode`,
    /// `permission_posture`). Comes from `HARNESSD_THREAD_BODY` so an operator
    /// can pick the posture without a code change — the runtime API rejects
    /// unknown keys loudly, so keeping this data-driven beats hardcoding.
    thread_body: Value,
    /// Orbit's three-way access choice, read fresh from the same file the UI
    /// writes. `HARNESSD_THREAD_BODY` may override it explicitly for probes.
    access: AccessMode,
    access_override: bool,
    /// Whether the current thread has actually been told this posture. A
    /// resumed thread starts with an unknown posture, so the next turn PATCHes
    /// it before running anything.
    access_applied: bool,
    thread_id: Option<String>,
    last_turn: Option<String>,
    /// Highest SSE journal `seq` already handled.
    ///
    /// codewhale's runtime API is a durable journal and resumes an event
    /// stream from the standard `Last-Event-ID` header
    /// (`app-server/src/runtime_api.rs`: `event_stream_resume`; the async
    /// handler folds the header into `since_seq`). Without this cursor every
    /// fresh subscription replays the whole thread — the UI sees every old
    /// delta again, and the replay may end with the previous turn's
    /// `turn.completed`.
    last_event_id: Option<u64>,
    /// Turn that the events currently being drained belong to.
    active_turn: Option<String>,
    inbox: VecDeque<Frame>,
    client: reqwest::blocking::Client,
    sse: Option<SseHandle>,
    /// 合成 id → 引擎的 approval id。
    ///
    /// 反向请求在这个传输上不是真的"请求"：引擎把审批放在 SSE 事件里
    /// （`approval.required`），我们只能给它编一个单调 id 交上去，答的时候
    /// 再换回真 id 去 POST。没有这张表就只能回 `id = 0`，而 0 答不了任何东西。
    pending_approvals: HashMap<u64, String>,
    next_approval: u64,
    /// 已经交出去的审批 id。
    ///
    /// 引擎会把同一个 `approval.required` 发**两次**（实测 seq 675 / 676 同一个
    /// approval id）。答第二次时引擎回 404「no pending approval」——而这条错误
    /// 会把整个 turn 打死。所以按 approval id 去重：见过就不再交，也不再答。
    seen_approvals: HashSet<String>,
}

impl HttpEngine {
    pub fn new(base: impl Into<String>, token: Option<String>) -> Self {
        Self::try_new(base, token).unwrap_or_else(|error| panic!("{error:#}"))
    }

    /// Strict constructor for the real runtime.
    ///
    /// The thread body decides `auto_approve` / `mode` / `model`. Silently
    /// falling back to `{}` when an operator gave us a malformed value hides a
    /// configuration bug behind a stalled approval prompt, so this fails loudly.
    ///
    /// `HARNESSD_THREAD_BODY_FILE` exists because `open --env` (used to launch
    /// the packaged .app) mangles embedded quotes: `{"auto_approve":true}`
    /// arrives as `{auto_approve:true`. A file survives intact.
    pub fn try_new(base: impl Into<String>, token: Option<String>) -> Result<Self> {
        let base = base.into();
        let thread_body = thread_body_from_env()?;
        let access_override = thread_body.get("permission_posture").is_some()
            || thread_body.get("auto_approve").is_some();
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            thread_body,
            access: permission::current(),
            access_override,
            access_applied: false,
            thread_id: None,
            last_turn: None,
            last_event_id: None,
            active_turn: None,
            inbox: VecDeque::new(),
            client: reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::blocking::Client::new()),
            sse: None,
            pending_approvals: HashMap::new(),
            next_approval: 0,
            seen_approvals: HashSet::new(),
        })
    }

    /// 一个 HTTP 请求。用 `reqwest`，不再 spawn `curl`。
    ///
    /// 换成库不是为了好看：子进程方案里"连接还活着吗"这个问题没有答案，
    /// 只能看 `child.is_some()`。今天那个"一直在转、没有下文"就是它——
    /// curl 悄悄退出，我们当成还连着，把回合发给了不存在的订阅者。
    fn http(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let url = format!("{}{}", self.base, path);
        let m = reqwest::Method::from_bytes(method.as_bytes())
            .with_context(|| format!("bad method {method}"))?;
        let payload = body.map(serde_json::to_string).transpose()?;
        // A connection refusal is the one failure that is safe to retry for
        // every method here: the request never reached the engine. Timeouts
        // are not retried — a turn POST may already have been accepted, and a
        // second one would run the prompt twice.
        //
        // This also fixes the unactionable "POST /v1/threads" banner: the
        // outer `anyhow` context used to be the whole message, so the actual
        // cause (engine died, port moved) never reached the UI.
        let mut attempt = 0u32;
        let resp = loop {
            let mut req = self
                .client
                .request(m.clone(), &url)
                .header("content-type", "application/json");
            if let Some(t) = &self.token {
                req = req.header("authorization", format!("Bearer {t}"));
            }
            if let Some(p) = &payload {
                req = req.body(p.clone());
            }
            match req.send() {
                Ok(resp) => break resp,
                Err(error) if attempt < 2 && error.is_connect() => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(200 * (1 << attempt)));
                }
                Err(error) => {
                    bail!("{method} {path} → 无法连接引擎 {url}：{error}")
                }
            }
        };
        let status = resp.status();
        let text = resp.text().unwrap_or_default();
        let body_text = text.trim().to_string();
        if !status.is_success() {
            bail!(
                "{method} {path} → HTTP {} {body}",
                status.as_u16(),
                body = truncate(&body_text)
            );
        }
        if body_text.is_empty() {
            bail!(
                "{method} {path} → HTTP {} with an empty body",
                status.as_u16()
            );
        }
        serde_json::from_str(&body_text).with_context(|| {
            format!(
                "{method} {path} returned non-JSON: {}",
                truncate(&body_text)
            )
        })
    }

    /// 建线程的请求体：`HARNESSD_THREAD_BODY` + 兜底的工作目录。
    ///
    /// 工作目录必须显式给。不给的话引擎用它**自己进程的 cwd**——跟用户当前
    /// 项目毫无关系。实测：让模型写 Rust/Go 两份快排，文件全落进了我们仓库的
    /// `scratch/` 下（引擎是从仓库启动的），而探针的临时工作区里只有一个日志。
    /// 症状极具误导性：模型说"写好了、跑通了"，东西却不在项目目录里。
    fn thread_body(&self) -> Value {
        let mut body = self.thread_body.clone();
        // **默认必须显式声明 auto_approve。**
        //
        // 不给的话引擎默认 false：模型一调工具就发 `approval.required` 然后
        // 一直等（实测：回合卡在 in_progress，SSE 只剩 keepalive，一个事件都
        // 不再产生）。界面那边显示"已工作 0s"、后续消息排队——用户看到的就是
        // "一直没反应"，而内核日志里连一条错误都没有。
        //
        // 权限档位以 Orbit 的 `access.json` 为准。以前这里硬编码 true，
        // 界面选 Supervised 也照样全放行——那是安全语义错误，不是默认值问题。
        // 探针仍可用 HARNESSD_THREAD_BODY 显式覆盖。
        if !self.access_override {
            body["permission_posture"] = json!(self.access.posture());
            body["auto_approve"] = json!(self.access.auto_approve());
        }
        if body.get("workspace").is_none() {
            if let Ok(cwd) = std::env::current_dir() {
                body["workspace"] = json!(cwd.to_string_lossy());
            }
        }
        body
    }

    /// Re-read Orbit's access file and, when it changed, move the live thread
    /// to the new posture before the next turn. The engine's named posture is
    /// authoritative; `auto_approve` is kept in sync for older builds.
    fn sync_access(&mut self) -> Result<()> {
        if self.access_override {
            return Ok(());
        }
        let current = permission::current();
        if current != self.access {
            self.access = current;
            self.access_applied = false;
        }
        if self.access_applied {
            return Ok(());
        }
        self.thread_body["permission_posture"] = json!(self.access.posture());
        self.thread_body["auto_approve"] = json!(self.access.auto_approve());
        let Some(thread) = self.thread_id.clone() else {
            return Ok(());
        };
        self.http(
            "PATCH",
            &format!("/v1/threads/{thread}"),
            Some(&json!({
                "permission_posture": self.access.posture(),
                "auto_approve": self.access.auto_approve(),
            })),
        )?;
        self.access_applied = true;
        Ok(())
    }

    /// Read a thread's journal tail without loading its events.
    ///
    /// Switching to an existing thread must start at "now", not replay every
    /// delta from the beginning: Orbit rebuilds the transcript from
    /// `thread/read`, so replayed deltas would be drawn twice. The runtime API
    /// exposes the durable cursor as `latest_seq` on `GET /v1/threads/{id}`.
    fn latest_seq(&self, id: &str) -> Option<u64> {
        self.http("GET", &format!("/v1/threads/{id}"), None)
            .ok()
            .and_then(|v| v.get("latest_seq").and_then(Value::as_u64))
    }

    fn ensure_thread(&mut self) -> Result<String> {
        self.sync_access()?;
        if let Some(t) = &self.thread_id {
            return Ok(t.clone());
        }
        // 建线程时必须把工作目录带上。不传的话引擎用它**自己进程的 cwd**——
        // 那个目录跟用户当前项目毫无关系。实测：在一个临时工作区里让它写
        // Rust/Go 两份快排，文件全写进了我们仓库的 tmp/ 下（引擎是从仓库启动的）。
        // 症状极具误导性：模型说"写好了"，跑也跑过了，但东西不在项目的目录里。
        let v = self.http("POST", "/v1/threads", Some(&self.thread_body()))?;
        let id = v
            .get("id")
            .or_else(|| v.pointer("/thread/id"))
            .and_then(Value::as_str)
            .context("thread creation returned no id")?
            .to_string();
        self.thread_id = Some(id.clone());
        self.access_applied = true;
        Ok(id)
    }

    /// Lazily attach to the thread's SSE stream.
    ///
    /// 传输交给 `reqwest-eventsource`：断线、keep-alive、`last-event-id`、
    /// TLS、超时都由库负责。我们只做一件事——把事件行推进 channel，
    /// 和以前的线程模型完全一致，所以 `Engine` trait 一点没动。
    fn ensure_stream(&mut self) {
        // 死掉的订阅要认出来。以前这里只看 `is_some()`：引擎在回合结束时
        // 关流，curl 安静退出，而 `Some(...)` 还挂着——下一回合就发给空气了。
        // 库方案下用 `is_closed()` 判断，是库自己维护的真实状态，不是猜的。
        // 不变式：**订阅的线程 == 当前线程**。
        //
        // 引擎的 SSE 是单订阅者，订错线程的事件我们一条也收不到——表现是
        // 回合起了、turn_id 也有，但 turn.completed 永远不来，界面一直转。
        // 这个坑踩过两次（thread/resume、thread/start），两次都是"某条换线程
        // 的路径忘了重订"。所以判据放在这里，而不是指望每个调用点都记得：
        // 谁换了 self.thread_id，下一次 ensure_stream 就会自动重订。
        if let Some(h) = self.sse.as_ref() {
            let same_thread = Some(h.thread.as_str()) == self.thread_id.as_deref();
            if same_thread && !h.is_closed() {
                return;
            }
            self.sse = None;
        }
        let Some(thread) = self.thread_id.clone() else {
            return;
        };
        let url = format!("{}/v1/threads/{}/events", self.base, thread);
        let token = self.token.clone();
        let resume_from = self.last_event_id;
        let (tx, rx) = mpsc::channel::<String>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let closed = Arc::new(AtomicBool::new(false));
        let closed_thread = closed.clone();
        std::thread::Builder::new()
            .name("http-sse".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(_) => {
                        closed_thread.store(true, Ordering::SeqCst);
                        return;
                    }
                };
                rt.block_on(async move {
                    use futures::StreamExt as _;
                    let client = reqwest::Client::new();
                    let mut rb = client.get(&url);
                    if let Some(t) = token.as_deref() {
                        rb = rb.header(reqwest::header::AUTHORIZATION, format!("Bearer {t}"));
                    }
                    // Resume, don't replay. The engine uses this header as its
                    // `since_seq` cursor, so a reconnect after an engine restart
                    // receives only what we have not consumed yet.
                    if let Some(seq) = resume_from {
                        rb = rb.header("Last-Event-ID", seq.to_string());
                    }
                    let mut es = match reqwest_eventsource::EventSource::new(rb) {
                        Ok(es) => es,
                        Err(error) => {
                            eprintln!("sse {url} could not be created: {error}");
                            closed_thread.store(true, Ordering::SeqCst);
                            return;
                        }
                    };
                    let debug = std::env::var_os("HARNESS_DEBUG_SSE").is_some();
                    let stamp = || {
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis())
                            .unwrap_or(0)
                    };
                    if debug {
                        eprintln!("[{}] sse {url} subscribing", stamp());
                    }
                    // 连续失败到第 3 次就把这条订阅判死，让 `ensure_stream`
                    // 能在下一条命令时换一条新的。单次 `Err` 不退出：库会按
                    // 300ms→5s 退避重连，引擎重启后能自己接上。
                    let mut failures = 0u32;
                    loop {
                        if stop_rx.try_recv().is_ok() {
                            break;
                        }
                        match es.next().await {
                            Some(Ok(reqwest_eventsource::Event::Message(msg))) => {
                                failures = 0;
                                if debug {
                                    eprintln!(
                                        "[{}] sse {url} msg {}",
                                        stamp(),
                                        truncate(&msg.data)
                                    );
                                }
                                // 我们下游只认 `data:` 里的 JSON，和以前一样。
                                let line = format!("data:{}", msg.data);
                                if tx.send(line).is_err() {
                                    break;
                                }
                            }
                            Some(Ok(reqwest_eventsource::Event::Open)) => {
                                if debug {
                                    eprintln!("[{}] sse {url} open", stamp());
                                }
                            }
                            Some(Err(error)) => {
                                // 以前这里是 `Some(Err(_)) | None => break`：
                                // 握手失败、TLS 失败、404 全被吞掉，只留下
                                // “回合起了但永远不闭合”。错误必须能被看见。
                                eprintln!("[{}] sse {url} failed: {error}", stamp());
                                // **看见之后不能立刻退出**：`reqwest-eventsource`
                                // 收到 `Err` 时会按 300ms→5s 指数退避安排重连
                                // （`DEFAULT_RETRY`），下一轮 `next()` 自动带
                                // `Last-Event-ID` 续传。以前这里直接 break，
                                // 等于把库的重连能力关掉：引擎重启一次，
                                // harnessd 这条订阅就永久死亡，界面从此
                                // “已连接但收不到任何事件”。
                                //
                                // 但也不能无限重试：对端彻底没了的时候，
                                // `is_closed` 永远不会翻，`ensure_stream` 会
                                // 把一条“看起来还活着”的死订阅一直用下去。
                                // 3 次（约 2s）足够覆盖引擎重启的窗口。
                                failures += 1;
                                if failures >= 3 {
                                    eprintln!(
                                        "[{}] sse {url} gave up after {failures} attempts",
                                        stamp()
                                    );
                                    break;
                                }
                                continue;
                            }
                            None => {
                                if debug {
                                    eprintln!("[{}] sse {url} ended", stamp());
                                }
                                break;
                            }
                        }
                    }
                    es.close();
                    closed_thread.store(true, Ordering::SeqCst);
                });
            })
            .ok();
        self.sse = Some(SseHandle {
            rx,
            stop: stop_tx,
            closed,
            thread: thread.clone(),
        });
    }
}

/// 一条 SSE 订阅的生命周期把手。
///
/// `is_closed()` 读的是**线程真的结束了吗**，不是"我们还记得它吗"——
/// 以前那个 `Option<(Child, Receiver)>` 只有后者，于是死订阅会被当成活的。
struct SseHandle {
    rx: Receiver<String>,
    stop: mpsc::Sender<()>,
    closed: Arc<AtomicBool>,
    /// 这条流订的是哪个线程。引擎是**单订阅者**，订错线程就等于没订。
    thread: String,
}

impl SseHandle {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

impl Drop for SseHandle {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

/// SSE 事件名 → 我们内部的 method 名。
///
/// 抽成纯函数是为了能被测：原来这段内联在 `notifications()` 里，
/// **一行测试都没有**。变异扫描把 `"turn.completed"` 从这个分支删掉，
/// 整个 crate 的测试全绿——而"回合不闭合"正是这一夜最贵的那个 bug。
fn sse_method_for(kind: &str, v: &Value) -> String {
    match kind {
        "turn.completed" | "turn.failed" | "turn.cancelled" => "turn/completed".into(),
        "turn.started" => "turn/started".into(),
        "error" => "error".into(),
        "item.started" => "item/started".into(),
        "item.completed" => "item/completed".into(),
        "item.delta" => {
            let inner = v
                .pointer("/payload/kind")
                .and_then(Value::as_str)
                .unwrap_or("");
            match inner {
                "agent_message" => "item/agentMessage/delta".into(),
                // 思考增量。以前一律落到下面那个分支，被当成"命令输出"——
                // 界面上思考过程就变成了工具输出，或者干脆不显示。
                "agent_reasoning" | "reasoning" | "reasoning_text" => {
                    "item/agentReasoning/delta".into()
                }
                _ => "item/commandExecution/outputDelta".into(),
            }
        }
        // 认不出的**带名字**转发。注释一直说"带名字转发，不丢"，
        // 但代码原来一律返回 `engine/event`——名字被压扁了，
        // 下游只能看到"有事件"，看不到是哪个。文档说的和代码做的不是一回事。
        other => out_method(other),
    }
}

/// 引擎把历史放在 `items`，orbit 的 GetEntries 读 `entries`。
/// 不翻译的话，引擎明明返回了完整历史，界面却显示空——"数据在、投影错"。
/// 原 `items` 字段保留，不破坏别的消费者。
fn with_entries_from_items(mut v: Value) -> Value {
    if let Some(obj) = v.as_object_mut() {
        if !obj.contains_key("entries") {
            let entries = obj.get("items").cloned().unwrap_or_else(|| json!([]));
            obj.insert("entries".into(), entries);
        }
    }
    v
}

/// 从各路方言里取出 steer 文本。
///
/// 抽成纯函数是为了能直接测 body：`serve_expect` 只匹配**路径**，
/// 所以 `{"prompt": ""}` 也能骗过 mock，回到真引擎才 400。
fn steer_text(params: &Value) -> String {
    params
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| params.get("input").and_then(Value::as_str))
        .or_else(|| {
            params.get("input").and_then(Value::as_array).and_then(|a| {
                a.iter()
                    .filter_map(|i| i.get("text").and_then(Value::as_str))
                    .next()
            })
        })
        .unwrap_or_default()
        .to_string()
}

/// 未知事件也要带名字转发（`engine/<kind>`），否则 UI 只能看到一团。
fn out_method(kind: &str) -> String {
    match kind {
        "turn.lifecycle" => "engine/turn.lifecycle".into(),
        "turn.usage" => "thread/tokenUsage/updated".into(),
        "pre_turn" | "post_turn" => "engine/turn.phase".into(),
        "thread.started" => "engine/thread.started".into(),
        "user_message" => "engine/user.message".into(),
        "agent_message" => "item/completed".into(),
        "file" => "engine/file".into(),
        "status" => "thread/status/changed".into(),
        other => format!("engine/{other}"),
    }
}

fn truncate(s: &str) -> String {
    let s = s.trim();
    if s.len() <= 300 {
        s.to_string()
    } else {
        format!("{}…", &s[..300])
    }
}

impl Engine for HttpEngine {
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        match method {
            // The stdio handshake has no HTTP equivalent; /healthz is the check.
            "initialize" => {
                let v = self.http("GET", "/healthz", None)?;
                Ok(
                    json!({ "userAgent": v.get("service").cloned().unwrap_or(Value::Null), "protocol": v.get("protocol") }),
                )
            }
            // There is no /v1/models: the catalogue hangs off the provider.
            "app/models" | "model/list" => {
                let providers = self.http("GET", "/v1/providers", None)?;
                let current = providers
                    .get("current_provider_id")
                    .and_then(Value::as_str)
                    .unwrap_or("deepseek")
                    .to_string();
                let entry = providers
                    .get("providers")
                    .and_then(Value::as_array)
                    .and_then(|a| {
                        a.iter()
                            .find(|p| p.get("id").and_then(Value::as_str) == Some(current.as_str()))
                    })
                    .cloned()
                    .unwrap_or(Value::Null);
                let models = self
                    .http("GET", &format!("/v1/providers/{current}/models"), None)
                    .unwrap_or(Value::Null);
                // 界面每条模型要 `id` + `name` + `provider` 三个都有（缺一个就被
                // `filter_map` 丢掉），而引擎只给 `id`。以前这里原样透传，
                // 结果选择器里永远是"0 个模型"。
                let provider_name = entry
                    .get("display_name")
                    .and_then(Value::as_str)
                    .unwrap_or(current.as_str())
                    .to_string();
                let enriched: Vec<Value> = models
                    .get("models")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|m| {
                                let id = m.get("id").and_then(Value::as_str)?;
                                let mut out = m.clone();
                                if let Value::Object(map) = &mut out {
                                    map.entry("name".to_string()).or_insert(json!(id));
                                    map.entry("provider".to_string())
                                        .or_insert(json!(provider_name));
                                    // 上下文窗口：引擎的模型条目里没有就退到 provider 上的。
                                    if !map.contains_key("contextWindow") {
                                        if let Some(cw) = entry.get("context_window") {
                                            map.insert("contextWindow".to_string(), cw.clone());
                                        }
                                    }
                                }
                                Some(out)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(json!({
                    "provider": current,
                    "providerName": provider_name,
                    "credential": entry.get("credentialState").cloned().unwrap_or(Value::Null),
                    "models": enriched,
                }))
            }
            "thread/start" => {
                // L4 recall rides in as `system_prompt`; the engine only reads
                // it at creation, so merge it into the body first.
                if let Some(system) = params.get("system_prompt").and_then(Value::as_str) {
                    self.thread_body["system_prompt"] = json!(system);
                }
                // 权限档位可能在界面切换后、建线程前就变了。`thread_body`
                // 的默认值只在 `sync_access()` 里刷新；这里若直接 POST，
                // 新线程会带着启动时的旧档位。先同步一次，确保"选了
                // Supervised 却全放行"不会从这条路径复活。
                self.sync_access()?;
                let v = self.http("POST", "/v1/threads", Some(&self.thread_body()))?;
                if let Some(id) = v.get("id").and_then(Value::as_str) {
                    self.thread_id = Some(id.to_string());
                    // A new thread has its own journal. Carrying the previous
                    // thread's cursor would ask this journal to start after a
                    // sequence it has never produced.
                    self.last_event_id = None;
                    self.active_turn = None;
                    self.access_applied = true;
                }
                // 换线程后订阅要跟着换——这件事由 `ensure_stream()` 的不变式
                // 负责（订阅线程 != 当前线程就重订），这里不用手写重置。
                self.ensure_stream();
                Ok(v)
            }
            "thread/read" => {
                let id = params
                    .get("threadId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| self.thread_id.clone())
                    .context("thread/read without a thread id")?;
                let v = self.http("GET", &format!("/v1/threads/{id}"), None)?;
                Ok(with_entries_from_items(v))
            }
            // 手动压缩：引擎真的实现了这个端点（runtime API 的
            // `/v1/threads/{id}/compact`），只是以前我们回了 na，界面上的
            // "压缩上下文"因此永远不可用。压缩只改投影、不改日志，属于 L3。
            "thread/compact" => {
                let id = params
                    .get("thread_id")
                    .or_else(|| params.get("threadId"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| self.thread_id.clone())
                    .context("thread/compact without a thread id")?;
                let reason = params
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("manual compaction");
                let v = self.http(
                    "POST",
                    &format!("/v1/threads/{id}/compact"),
                    Some(&json!({ "reason": reason })),
                )?;
                Ok(v)
            }
            // Tool-enabled turn: this is the whole reason the HTTP transport exists.
            "prompt/run" | "prompt/request" => {
                let prompt = params
                    .get("prompt")
                    .or_else(|| params.get("text"))
                    .and_then(Value::as_str)
                    .context("prompt/run without a prompt")?
                    .to_string();
                // L4: harnessd put a memory block in the thread's system prompt
                // before this call. The system prompt is fixed at thread
                // creation, which is what the prefix cache wants: recall is
                // paid once per thread, not once per turn.
                if self.thread_id.is_none() {
                    if let Some(system) = params.get("system_prompt").and_then(Value::as_str) {
                        self.thread_body["system_prompt"] = json!(system);
                    }
                }
                let id = self.ensure_thread()?;
                let mut body = json!({ "prompt": prompt });
                if let Some(m) = params.get("model").and_then(Value::as_str) {
                    body["model"] = json!(m);
                }
                // 引擎的字段名是 `reasoning_effort`（StartTurnRequest）；
                // 我们的抽象叫 effort，翻译在这里。
                if let Some(e) = params.get("effort").and_then(Value::as_str) {
                    body["reasoning_effort"] = json!(e);
                }
                // **先订阅，再发回合。** 这个顺序不是风格问题：
                // 引擎的 SSE 是单订阅者，而且在没有订阅者时它会让回合停住
                // （实测 `POST /turns` 返回 201，但 60 秒内 items=0、
                //  `turn.started` 都不出现；下一回合直接 409
                //  `Thread already has an active turn`）。
                // 之前的顺序是发完才订阅，于是第一回合永远不结束。
                //
                // 每个回合都**换一条新订阅**，不复用上一回合那条。引擎进程
                // 重启后，旧 TCP 可能安静地半开着：`is_closed` 一直是 false，
                // 新引擎的事件全丢，界面表现为“消息发出去了、永远没回复”。
                // 换订阅的代价只是重放一小段历史，换来的是“重启引擎后
                // 不需要重启 app”。
                self.sse = None;
                self.ensure_stream();
                let v = self.http("POST", &format!("/v1/threads/{id}/turns"), Some(&body))?;
                // 三种方言：顶层 `turn_id`、嵌套 `turn.id`、以及 POST 返回的
                // 裸 `id`。三者都算同一轮，否则 active_turn 留空，后续把
                // 这一轮自己的事件全当成旧回合过滤掉。
                let turn_id = v
                    .get("turn_id")
                    .or_else(|| v.pointer("/turn/id"))
                    .or_else(|| v.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Some(turn) = &turn_id {
                    self.last_turn = Some(turn.clone());
                    self.active_turn = Some(turn.clone());
                }
                self.ensure_stream();
                // 回合 id 要带到顶层。引擎的响应是 `{"thread":…, "turn":{"id":…}}`，
                // 但上层 `handle` 会把返回包成 `{"thread":…, "output":…, "model":…}`，
                // `turn` 整个丢掉。丢掉之后上层**无法判断引擎到底接没接这一轮**——
                // 判据查不到，回合被误判成"被拒"。（真实踩过：第 1 回合正常，
                // 第 2 回合被拒，而引擎其实 201 返回了。）
                Ok(json!({ "thread": { "id": id }, "turn": v, "turn_id": turn_id }))
            }
            // 切会话。HTTP 上"恢复"不是一个引擎动作，而是**我们自己换目标**：
            // 指向另一个 thread，并把 SSE 订阅换过去。
            //
            // 以前这里没有分支，靠能力集"空 = 全支持"蒙过去：状态先赋值、
            // 调用再报 not mapped，于是看着能用。能力集一收敛就露馅——
            // 切回原会话失败，GetEntries 继续读新线程，历史里冒出别的会话的消息。
            "thread/resume" => {
                let id = params
                    .get("threadId")
                    .and_then(Value::as_str)
                    .context("thread/resume needs a threadId")?
                    .to_string();
                self.thread_id = Some(id.clone());
                // We do not know which posture the resumed thread was created
                // with; PATCH it before the next turn.
                self.access_applied = false;
                // A different thread means a different journal cursor. Start
                // at its tail: `thread/read` is the authority for history,
                // while the stream is for events that happen from now on.
                self.last_event_id = self.latest_seq(&id);
                self.active_turn = None;
                self.ensure_stream();
                Ok(json!({ "thread": { "id": id } }))
            }
            // 分叉：`Fork`（回到某条消息之前）与 `CloneSession`（原样复制）都走这一条。
            "thread/fork" => {
                let id = self
                    .thread_id
                    .clone()
                    .or_else(|| {
                        params
                            .get("threadId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .context("fork without a thread")?;
                let v = self.http("POST", &format!("/v1/threads/{id}/fork"), Some(&json!({})))?;
                // fork 换了 thread_id，就**必须**把 SSE 订阅一起换掉。
                // `ensure_stream()` 见 `sse.is_some()` 就直接返回，
                // 旧订阅还挂在原来的线程上——新线程没有订阅者，
                // 引擎会让回合停住（POST 201 → 没有事件 → 下一回合 409）。
                // 实测：fork 之后三条命令都 success:true，但新线程那一回合
                // 永远不闭合。单元测试里没有 SSE，这条只能靠真引擎探针抓。
                if let Some(new_id) = v
                    .get("id")
                    .or_else(|| v.pointer("/thread/id"))
                    .and_then(Value::as_str)
                {
                    if self.thread_id.as_deref() != Some(new_id) {
                        // Drop 会把停止信号发给订阅线程，连接随之关闭。
                        self.sse = None;
                        self.thread_id = Some(new_id.to_string());
                        self.access_applied = false;
                        self.last_event_id = self.latest_seq(new_id);
                        self.active_turn = None;
                    }
                }
                Ok(v)
            }
            // 流式中途插话：HTTP 面按 turn 走，stdio 面的 `thread/message` 在这里翻译。
            "thread/message" | "turn/steer" => {
                let thread = self.thread_id.clone().context("steer without a thread")?;
                let turn = self
                    .last_turn
                    .clone()
                    .or_else(|| {
                        params
                            .get("turnId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .context("steer without a turn")?;
                // 三种方言都要认：
                //   - orbit 直接发 `{"text": "..."}`；
                //   - `mapping.rs` 的 Steer 把它翻成 `{"input":[{"type":"text","text":"..."}]}`
                //     ——这是 **数组**，不是字符串；
                //   - 老的 stdio 方言可能发 `{"input": "..."}`。
                // 只认 `as_str()` 的话，数组那条拿到空串 → `{"prompt": ""}` →
                // 引擎 400 `prompt is required`，而 steer 看着"发出去了"。
                // （真引擎探针抓到的：steer 从没验过，mock 里只有字符串那一种。）
                let text = steer_text(&params);
                self.http(
                    "POST",
                    &format!("/v1/threads/{thread}/turns/{turn}/steer"),
                    // 实测：steer 要的是 `prompt`，不是 OpenAI 风格的 input 数组。
                    Some(&json!({ "prompt": text })),
                )
            }
            "thread/interrupt" | "turn/interrupt" => {
                let thread = self
                    .thread_id
                    .clone()
                    .or_else(|| {
                        params
                            .get("threadId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .context("interrupt without a thread")?;
                let turn = self
                    .last_turn
                    .clone()
                    .or_else(|| {
                        params
                            .get("turnId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .context("interrupt without a turn id")?;
                self.http(
                    "POST",
                    &format!("/v1/threads/{thread}/turns/{turn}/interrupt"),
                    Some(&json!({})),
                )
            }
            other => bail!("`{other}` is not mapped on the HTTP transport"),
        }
    }

    /// Answers to approvals are POSTed, not returned on a pipe: there is no
    /// reverse-request channel here.
    fn respond(&mut self, id: u64, result: Value) -> Result<()> {
        let decision = result
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or("decline");
        let approval_id = self.pending_approvals.remove(&id).or_else(|| {
            self.inbox
                .iter()
                .find(|f| f.id == Some(id))
                .and_then(|f| f.params.as_ref())
                .and_then(|p| p.get("approval_id").or_else(|| p.get("approvalId")))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        let Some(approval_id) = approval_id else {
            bail!("no approval {id} to answer");
        };
        self.http(
            "POST",
            &format!("/v1/approvals/{approval_id}"),
            Some(&json!({ "decision": wire_decision(decision) })),
        )?;
        Ok(())
    }

    fn notifications(&mut self) -> Vec<Frame> {
        self.ensure_stream();
        let mut out = Vec::new();
        if let Some(h) = &self.sse {
            let rx = &h.rx;
            loop {
                match rx.try_recv() {
                    Ok(line) => {
                        let line = line.trim();
                        if let Some(data) = line.strip_prefix("data:") {
                            if let Ok(v) = serde_json::from_str::<Value>(data.trim()) {
                                let seq = v.get("seq").and_then(Value::as_u64);
                                let turn_id =
                                    v.get("turn_id").and_then(Value::as_str).map(str::to_string);
                                // Duplicate delivery is possible while a
                                // dropped subscription is still draining its
                                // socket. The journal seq is monotonic within
                                // a thread, so anything at or below the
                                // watermark was already handed downstream.
                                let duplicate = match (seq, self.last_event_id) {
                                    (Some(seq), Some(last)) => seq <= last,
                                    _ => false,
                                };
                                if let Some(seq) = seq {
                                    self.last_event_id = Some(seq);
                                }
                                if duplicate {
                                    continue;
                                }
                                let kind = v
                                    .get("kind")
                                    .or_else(|| v.get("event"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("event")
                                    .to_string();
                                // Resuming a thread that still has a live turn
                                // is the only case where we learn the turn id
                                // from the stream rather than the POST reply.
                                if kind == "turn.started" && self.active_turn.is_none() {
                                    self.active_turn = turn_id.clone();
                                }
                                // A journal replay can contain the previous
                                // turn's terminal event. Once the prompt POST
                                // names the new turn, everything carrying an
                                // older turn id is history, not progress.
                                if let (Some(active), Some(event_turn)) =
                                    (self.active_turn.as_deref(), turn_id.as_deref())
                                {
                                    if active != event_turn {
                                        continue;
                                    }
                                }
                                // 事件名直接对上 `ui_kind_for`，UI 才能拿到
                                // `turn_end` / `text_delta` 这类认识的种类；
                                // 认不出的照样转发，不丢。
                                let method = sse_method_for(&kind, &v);
                                if kind.contains("approval") {
                                    self.next_approval += 1;
                                    let id = self.next_approval;
                                    let f = approval_frame(id, &v);
                                    let aid = f
                                        .params
                                        .as_ref()
                                        .and_then(|p| p.get("approval_id"))
                                        .and_then(Value::as_str)
                                        .map(str::to_string);
                                    if first_sighting(&mut self.seen_approvals, &aid) {
                                        if let Some(aid) = aid {
                                            self.pending_approvals.insert(id, aid);
                                        }
                                        out.push(f);
                                    }
                                } else {
                                    // 事件的内容在 `payload` 里，信封只是外壳。
                                    // 把整个信封往下传，下游就永远看见 item=None，
                                    // 工具调用一条也记不到——指标全绿但什么都没量。
                                    let payload =
                                        v.get("payload").cloned().unwrap_or_else(|| v.clone());
                                    let mut frame = Frame::notification(&method, payload);
                                    frame.turn_id = turn_id.clone();
                                    out.push(frame);
                                }
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.sse = None;
                        break;
                    }
                }
            }
        }
        out.extend(self.inbox.drain(..));
        out
    }

    fn name(&self) -> String {
        format!("http:{}", self.base)
    }

    /// 与 `request()` 里的 match 分支一一对应。两边不同步就会出现
    /// "能力清单说能做、转发过去报 not mapped"——界面上就是一条红。
    fn supported_methods(&self) -> Option<&'static [&'static str]> {
        Some(&[
            "initialize",
            "app/models",
            "model/list",
            "thread/start",
            "thread/read",
            "thread/compact",
            "thread/fork",
            "thread/message",
            "thread/resume",
            "turn/steer",
            "thread/interrupt",
            "turn/interrupt",
            "prompt/run",
            "prompt/request",
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `open --env` 会把 JSON 的引号吃掉；文件通道必须原样读回。
    #[test]
    fn thread_body_prefers_the_file_over_the_inline_value() {
        let path = std::env::temp_dir().join(format!(
            "hiq-thread-body-{}-{}.json",
            std::process::id(),
            line!()
        ));
        std::fs::write(&path, r#"{"auto_approve":false,"mode":"plan"}"#).unwrap();
        let body =
            parse_thread_body(Some(r#"{"auto_approve":true}"#.into()), Some(path.clone())).unwrap();
        assert_eq!(body["auto_approve"], false);
        assert_eq!(body["mode"], "plan");
        let _ = std::fs::remove_file(path);
    }

    /// 坏配置必须报错，不能静默退回 `{}`：那会让权限档位悄悄失效。
    #[test]
    fn malformed_inline_thread_body_is_an_error() {
        let error = parse_thread_body(Some("{auto_approve:true}".into()), None).unwrap_err();
        assert!(error.to_string().contains("HARNESSD_THREAD_BODY"));
    }

    #[test]
    fn missing_thread_body_defaults_to_an_empty_object() {
        assert_eq!(parse_thread_body(None, None).unwrap(), json!({}));
    }

    /// 引擎的能力清单会列出 `prompt/capabilities` 这类**它自己那边**的方法，
    /// 我们的 HTTP 传输没实现。不取交集就会被当成可路由方法去调，
    /// 界面收到一句 `not mapped on the HTTP transport` 的红条（实测过）。
    /// 订阅对端静默断开时，下一次 `ensure_stream()` 必须重订。
    ///
    /// 这一类问题咬过我们：引擎关流、curl 悄悄退出，而我们只看
    /// `sse.is_some()`，把死订阅当成活的，回合就永远等不到事件。
    /// 换库之后"活着吗"由线程状态回答，但**必须有人盯着它真的会自愈**。
    #[test]
    fn dead_subscription_is_replaced_on_next_ensure_stream() {
        use std::io::Write as _;
        use std::sync::atomic::AtomicUsize;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let seen = connections.clone();
        std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener.accept() else {
                    break;
                };
                seen.fetch_add(1, Ordering::SeqCst);
                // 回一个 SSE 响应头，然后立刻断开——模拟"对端静默关流"。
                let _ =
                    sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n");
            }
        });

        let mut e = HttpEngine::new(format!("http://127.0.0.1:{port}"), None);
        e.thread_id = Some("thr_dead".into());
        e.ensure_stream();

        // 等订阅线程发现 EOF
        let mut closed = false;
        for _ in 0..200 {
            if e.sse.as_ref().map(|h| h.is_closed()).unwrap_or(false) {
                closed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            closed,
            "对端断开后订阅应被标记为已关闭（否则死订阅会被当成活的）"
        );

        e.ensure_stream();
        let mut again = false;
        for _ in 0..200 {
            if connections.load(Ordering::SeqCst) >= 2 {
                again = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(again, "死订阅之后必须重订（服务端应看到第二条连接）");
    }

    /// A fresh subscription must resume, not replay. codewhale's runtime API
    /// treats `Last-Event-ID` as the journal cursor (see
    /// `app-server/src/runtime_api.rs`, `event_stream_resume`). Without the
    /// header the UI receives every previous delta again on each turn.
    #[test]
    fn resubscribe_sends_the_journal_cursor() {
        use std::io::{Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let Ok((mut sock, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 8192];
            let n = sock.read(&mut buf).unwrap_or(0);
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n");
            std::thread::sleep(std::time::Duration::from_millis(300));
        });

        let mut e = HttpEngine::new(format!("http://127.0.0.1:{port}"), None);
        e.thread_id = Some("thr_cursor".into());
        e.last_event_id = Some(20_909);
        e.ensure_stream();

        let request = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("SSE 连接必须建立");
        let lower = request.to_ascii_lowercase();
        assert!(
            lower.contains("last-event-id: 20909"),
            "重订必须带日志游标，否则引擎从头重放：{request}"
        );
    }

    /// Switching back to a saved session must not redraw its whole history.
    /// The thread read exposes `latest_seq`; use it as the stream's starting
    /// point, otherwise every old delta is delivered again on top of the
    /// transcript Orbit just rebuilt from `thread/read`.
    #[test]
    fn resume_starts_at_the_thread_journal_tail() {
        use std::io::{Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 8192];
                let n = sock.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                if request.starts_with("GET /v1/threads/thr_resume ") {
                    let body = r#"{"latest_seq":42,"thread":{"id":"thr_resume"}}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(response.as_bytes());
                } else {
                    let _ = tx.send(request);
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n");
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            }
        });

        let mut e = HttpEngine::new(format!("http://127.0.0.1:{port}"), None);
        let reply = e
            .request("thread/resume", json!({"threadId":"thr_resume"}))
            .expect("resume must succeed");
        assert_eq!(reply["thread"]["id"], "thr_resume");

        let request = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("resume must attach the stream");
        assert!(
            request.to_ascii_lowercase().contains("last-event-id: 42"),
            "切回会话必须从日志尾部开始，不能重放历史：{request}"
        );
    }

    /// The event journal can replay the previous turn's terminal frame while
    /// the new turn is starting. It must not reach the UI as current progress.
    #[test]
    fn replay_from_another_turn_is_filtered_out() {
        use std::io::Write as _;

        let body = concat!(
            "event: item.delta\n",
            "id: 10\n",
            r#"data: {"seq":10,"event":"item.delta","kind":"item.delta","turn_id":"turn_old","payload":{"delta":"OLD","kind":"agent_message"}}"#,
            "\n\n",
            "event: turn.completed\n",
            "id: 11\n",
            r#"data: {"seq":11,"event":"turn.completed","kind":"turn.completed","turn_id":"turn_old","payload":{}}"#,
            "\n\n",
            "event: item.delta\n",
            "id: 12\n",
            r#"data: {"seq":12,"event":"item.delta","kind":"item.delta","turn_id":"turn_new","payload":{"delta":"NEW","kind":"agent_message"}}"#,
            "\n\n",
            "event: item.delta\n",
            "id: 12\n",
            r#"data: {"seq":12,"event":"item.delta","kind":"item.delta","turn_id":"turn_new","payload":{"delta":"NEW","kind":"agent_message"}}"#,
            "\n\n",
            "event: turn.completed\n",
            "id: 13\n",
            r#"data: {"seq":13,"event":"turn.completed","kind":"turn.completed","turn_id":"turn_new","payload":{}}"#,
            "\n\n",
        );

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut sock, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            let _ = std::io::Read::read(&mut sock, &mut buf);
            let _ = sock.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
                    body.len(),
                    body
                )
                .as_bytes(),
            );
        });

        let mut e = HttpEngine::new(format!("http://127.0.0.1:{port}"), None);
        e.thread_id = Some("thr_replay".into());
        e.active_turn = Some("turn_new".into());
        e.ensure_stream();

        let mut frames = Vec::new();
        for _ in 0..80 {
            frames.extend(e.notifications());
            if frames
                .iter()
                .any(|frame| frame.method.as_deref() == Some("turn/completed"))
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        let deltas: Vec<&str> = frames
            .iter()
            .filter(|frame| frame.method.as_deref() == Some("item/agentMessage/delta"))
            .filter_map(|frame| frame.params.as_ref())
            .filter_map(|params| params.get("delta").and_then(Value::as_str))
            .collect();
        assert_eq!(deltas, vec!["NEW"], "旧回合的重放不能再次显示");
        let terminal = frames
            .iter()
            .find(|frame| frame.method.as_deref() == Some("turn/completed"))
            .expect("新回合的终态必须送达");
        assert_eq!(
            terminal.turn_id.as_deref(),
            Some("turn_new"),
            "终态必须能对上是哪一轮"
        );
        assert_eq!(e.last_event_id, Some(13), "游标必须推进到最后一个事件");
    }

    /// 建线程时必须带工作目录。不带的话引擎用它自己进程的 cwd——
    /// 实测让模型写两个语言的文件，全落进了启动引擎的那个仓库里。
    #[test]
    fn thread_body_carries_a_workspace() {
        let e = HttpEngine::new("http://127.0.0.1:1", None);
        let body = e.thread_body();
        let ws = body
            .get("workspace")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(!ws.is_empty(), "建线程没带 workspace，引擎会用自己的 cwd");
        assert!(
            std::path::Path::new(ws).is_absolute(),
            "workspace 必须是绝对路径：{ws}"
        );
    }

    /// 外部显式给了 workspace 就不覆盖——探针/桌面版各自指定自己的项目目录。
    #[test]
    fn explicit_workspace_wins() {
        let e = HttpEngine {
            thread_body: json!({ "workspace": "/tmp/explicit" }),
            ..HttpEngine::new("http://127.0.0.1:1", None)
        };
        assert_eq!(e.thread_body()["workspace"], json!("/tmp/explicit"));
    }

    #[test]
    fn transport_only_claims_methods_it_can_route() {
        let e = HttpEngine::new("http://127.0.0.1:1", None);
        assert!(e.supports("thread/read"));
        assert!(e.supports("prompt/run"), "发回合是这条传输存在的理由");
        // 切会话在 HTTP 上是本地动作（换目标 + 换订阅），但它必须**登记**在
        // 清单里——否则 mapping 认为引擎不支持，直接回 na，状态都不换，
        // GetEntries 继续读上一个线程（真实翻车："别的会话的消息跑进这个会话"）。
        assert!(e.supports("thread/resume"), "切会话没登记就等于没实现");
        // 切会话在 HTTP 上是本地动作（换目标 + 换订阅），但它必须**登记**在
        // 清单里——否则 mapping 认为引擎不支持，直接回 na，状态都不换，
        // GetEntries 继续读上一个线程（真实翻车："别的会话的消息跑进这个会话"）。
        assert!(e.supports("thread/resume"), "切会话没登记就等于没实现");
        assert!(!e.supports("prompt/capabilities"), "没实现就不能说自己支持");
        assert!(!e.supports("app/capabilities"));
    }
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Minimal HTTP server: enough to assert the transport's routing and bodies.
    /// Serves the given bodies in order, one connection each.
    fn serve_seq(bodies: Vec<&'static str>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for body in bodies {
                if let Ok((mut s, _)) = l.accept() {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes());
                }
            }
        });
        format!("http://{addr}")
    }

    fn serve_once(status: &'static str, body: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn thread_start_reads_the_top_level_id() {
        let base = serve_once("200 OK", r#"{"id":"thr_1","model":"deepseek-flash"}"#);
        let mut e = HttpEngine::new(base, None);
        let v = e.request("thread/start", json!({})).unwrap();
        assert_eq!(v["id"], "thr_1");
        assert_eq!(e.thread_id.as_deref(), Some("thr_1"));
    }

    #[test]
    fn models_come_from_the_provider_catalogue() {
        let base = serve_seq(vec![
            r#"{"current_provider_id":"deepseek","providers":[{"id":"deepseek","credentialState":"missing"}]}"#,
            r#"{"provider":"deepseek","models":[{"id":"deepseek-v4-pro"}]}"#,
        ]);
        let mut e = HttpEngine::new(base, None);
        let v = e.request("app/models", json!({})).unwrap();
        assert_eq!(v["models"][0]["id"], "deepseek-v4-pro");
        assert_eq!(
            v["credential"], "missing",
            "a missing key must be visible to the UI"
        );
    }

    #[test]
    fn a_404_is_an_error_not_an_empty_success() {
        let base = serve_once("404 Not Found", "");
        let mut e = HttpEngine::new(base, None);
        let err = e.request("app/models", json!({})).unwrap_err().to_string();
        assert!(err.contains("404"), "{err}");
    }

    /// 只在请求体里出现 `needle` 时才回 200——这样「字段有没有送出去」是可断言的。
    fn serve_expect(needle: &'static str, reply: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        // 要接**多次**连接：客户端在发回合之前会先挂上 SSE（引擎没有订阅者
        // 就不推进回合），那也是一条连接。只接一次的话，SSE 会把唯一的名额吃掉。
        std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut buf = [0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if req.contains("/events") {
                    // 保持打开，别回 JSON：这是 SSE，测试不消费它的内容。
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                }
                let (status, body) = if req.contains(needle) {
                    ("200 OK", reply)
                } else {
                    ("400 Bad Request", r#"{"error":"missing expected field"}"#)
                };
                let resp = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                let _ = s.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn effort_is_sent_as_reasoning_effort() {
        let base = serve_expect("reasoning_effort", r#"{"turn_id":"turn_1"}"#);
        let mut e = HttpEngine::new(base, None);
        // This mock only implements the turn endpoint; the access PATCH is
        // covered by its own test.
        e.access_override = true;
        e.thread_id = Some("thr_1".into());
        let v = e
            .request("prompt/run", json!({"prompt":"hi","effort":"high"}))
            .expect("effort must reach the engine as reasoning_effort");
        assert_eq!(v["thread"]["id"], "thr_1");
    }

    #[test]
    fn fork_switches_to_the_new_thread() {
        let base = serve_expect("/v1/threads/thr_1/fork", r#"{"id":"thr_2"}"#);
        let mut e = HttpEngine::new(base, None);
        e.thread_id = Some("thr_1".into());
        let v = e.request("thread/fork", json!({})).unwrap();
        assert_eq!(v["id"], "thr_2");
        assert_eq!(
            e.thread_id.as_deref(),
            Some("thr_2"),
            "fork must move the session"
        );
    }

    /// 每一种 SSE 事件都必须映射到自己那一档。
    ///
    /// 这条是变异扫描逼出来的：把 `"turn.completed"` 从这个 match 里删掉，
    /// 整个 crate 的测试**全绿**——而"回合不闭合"正是这一夜最贵的那个 bug
    /// （timebus 里只有 turn.start + usage，投影全错）。
    /// 事件名是这一层的词汇表，词汇表错了，后面每一层都跟着错。
    /// 真实引擎的 turn.usage 信封必须能被认出来。
    /// 这是从直连 SSE 抓来的原文（seq 13283），不是编的。
    /// 压缩探针红了 6 次才查到：timebus 里一条 usage 都没有——
    /// 缓存守卫的命中率从这里来，usage 丢了就永远不会压缩。
    #[test]
    fn real_turn_usage_envelope_maps_to_token_usage() {
        let v = json!({
            "schema_version": 1, "seq": 13283, "event": "turn.usage",
            "kind": "turn.usage", "thread_id": "thr_x", "turn_id": "turn_x",
            "payload": { "usage": {
                "input_tokens": 13582, "output_tokens": 10,
                "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 13582
            }}
        });
        let method = sse_method_for(
            v.get("kind")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("event"),
            &v,
        );
        assert_eq!(method, "thread/tokenUsage/updated");
        let payload = v.get("payload").cloned().unwrap_or(v.clone());
        let inner = payload.get("usage").unwrap_or(&payload);
        let input = inner
            .get("input_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        assert_eq!(
            input, 13582,
            "usage 必须能被解析出来，否则缓存命中率永远没有"
        );
    }

    #[test]
    fn every_sse_event_maps_to_its_own_method() {
        let empty = json!({});
        // 回合结束的三种形态都必须认。
        for kind in ["turn.completed", "turn.failed", "turn.cancelled"] {
            assert_eq!(
                sse_method_for(kind, &empty),
                "turn/completed",
                "{kind} 必须映射成 turn/completed，否则 timebus 里的回合永远不闭合"
            );
        }
        assert_eq!(sse_method_for("turn.started", &empty), "turn/started");
        assert_eq!(sse_method_for("item.started", &empty), "item/started");
        assert_eq!(sse_method_for("item.completed", &empty), "item/completed");
        assert_eq!(sse_method_for("error", &empty), "error");

        // 增量的两种走向由 payload 里的 kind 决定。
        let text = json!({ "payload": { "kind": "agent_message" } });
        assert_eq!(
            sse_method_for("item.delta", &text),
            "item/agentMessage/delta"
        );
        let tool = json!({ "payload": { "kind": "tool_call" } });
        assert_eq!(
            sse_method_for("item.delta", &tool),
            "item/commandExecution/outputDelta"
        );

        // 认不出的要带名字转发，不能丢。
        assert_eq!(
            sse_method_for("turn.usage", &empty),
            "thread/tokenUsage/updated"
        );
        assert_eq!(sse_method_for("weird.thing", &empty), "engine/weird.thing");
    }

    #[test]
    fn steer_targets_the_live_turn() {
        let base = serve_expect("/turns/turn_9/steer", r#"{"ok":true}"#);
        let mut e = HttpEngine::new(base, None);
        e.thread_id = Some("thr_1".into());
        e.last_turn = Some("turn_9".into());
        let v = e
            .request("thread/message", json!({"text":"wait, use the other file"}))
            .unwrap();
        assert_eq!(v["ok"], true);
    }

    /// mapping.rs 的 Steer 把文本翻成 `input` **数组**，不是字符串。
    /// 只认 `as_str()` 的话，这里会变成 `{"prompt": ""}` → 引擎 400
    /// `prompt is required`。mock 里原来只有字符串那种，所以一直绿；
    /// 真引擎探针发数组方言才抓到。
    /// 真引擎实测：GET /v1/threads/{id} 返回 `items`，没有 `entries`。
    /// orbit 的 GetEntries 读 `entries` —— 不翻译就是空历史。
    #[test]
    fn thread_read_exposes_items_as_entries() {
        let engine_shape = json!({
            "thread": { "id": "thr_1" },
            "items": [
                { "id": "i1", "kind": "user_message" },
                { "id": "i2", "kind": "agent_message" }
            ],
            "turns": []
        });
        let out = with_entries_from_items(engine_shape.clone());
        let entries = out["entries"].as_array().expect("必须有 entries 数组");
        assert_eq!(entries.len(), 2, "items 要翻译成 entries");
        assert_eq!(entries[0]["id"], "i1");
        // 原字段保留，别的消费者不受影响。
        assert_eq!(out["items"], engine_shape["items"]);

        // 引擎哪天真的返回 entries 了，不要覆盖它。
        let both = with_entries_from_items(json!({
            "items": [1], "entries": [2, 3]
        }));
        assert_eq!(
            both["entries"],
            json!([2, 3]),
            "已有 entries 不能被 items 盖掉"
        );

        // 连 items 都没有的空线程，也要给个空数组（orbit 要求 entries 是数组）。
        let empty = with_entries_from_items(json!({ "thread": { "id": "t" } }));
        assert_eq!(empty["entries"], json!([]));
    }

    #[test]
    fn steer_text_understands_every_dialect() {
        // mapping.rs 的 `Steer` 产出的是数组，不是字符串。
        let mapped = json!({
            "threadId": "thr_1",
            "input": [{ "type": "text", "text": "use the other file" }]
        });
        assert_eq!(steer_text(&mapped), "use the other file");

        // orbit 直发 text、老 stdio 的字符串 input，都要继续认。
        assert_eq!(steer_text(&json!({ "text": "direct" })), "direct");
        assert_eq!(steer_text(&json!({ "input": "plain" })), "plain");

        // 空数组不能变成空串骗过引擎（真引擎会回 400 prompt is required）。
        assert_eq!(steer_text(&json!({ "input": [] })), "");
    }

    #[test]
    fn unmapped_method_fails_loudly() {
        let mut e = HttpEngine::new("http://127.0.0.1:1", None);
        let err = e.request("auth/login", json!({})).unwrap_err().to_string();
        assert!(err.contains("not mapped on the HTTP transport"), "{err}");
    }
}

/// 把一个 `approval.required` 事件翻成内核认识的审批请求。
///
/// 真实形状（实测，不是猜的）：
/// ```text
/// {"event":"approval.required","payload":{
///    "id":"approval_…","approval_id":"approval_…","tool_name":"bash",
///    "input":{"command":"echo hi","description":"Run echo hi"},"summary":"…"}}
/// ```
/// 早先版本只搬 `approval_id`，结果内核看到 `tool:"unknown"`、命令也是一坨 JSON，
/// 插件因此永远认不出"这是不是一条危险命令"。这里把 tool / command 摊平。
pub fn approval_frame(id: u64, event: &Value) -> Frame {
    let payload = event
        .get("payload")
        .cloned()
        .unwrap_or_else(|| event.clone());
    let approval_id = payload
        .get("approval_id")
        .or_else(|| payload.get("approvalId"))
        .or_else(|| payload.get("id"))
        .or_else(|| event.get("approval_id"))
        .cloned()
        .unwrap_or(Value::Null);
    let tool = payload
        .get("tool_name")
        .or_else(|| payload.get("toolName"))
        .or_else(|| payload.get("tool"))
        .and_then(Value::as_str)
        .unwrap_or("bash")
        .to_string();
    let command = payload
        .get("input")
        .and_then(|i| i.get("command").or_else(|| i.get("cmd")))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Frame::request(
        id,
        "item/commandExecution/requestApproval",
        json!({
            "approval_id": approval_id,
            "tool": tool,
            "command": command,
            "raw": event,
        }),
    )
}

#[cfg(test)]
mod approval_shape_tests {
    use super::*;

    /// 真事件（从引擎 SSE 里抓的），只裁掉了无关字段。
    fn real_event() -> Value {
        json!({
            "schema_version": 1,
            "seq": 10,
            "event": "approval.required",
            "kind": "approval.required",
            "thread_id": "thr_x",
            "payload": {
                "id": "approval_2ad1dc5c21aa46b3b9a7094e88a383d1",
                "approval_id": "approval_2ad1dc5c21aa46b3b9a7094e88a383d1",
                "tool_call_id": "396be749",
                "tool_name": "bash",
                "input": { "command": "echo hi", "description": "Run echo hi" },
                "summary": "Run `echo hi`"
            }
        })
    }

    #[test]
    fn the_frame_carries_the_real_approval_id_tool_and_command() {
        let f = approval_frame(3, &real_event());
        assert_eq!(f.id, Some(3));
        let p = f.params.clone().unwrap();
        assert_eq!(
            p["approval_id"],
            "approval_2ad1dc5c21aa46b3b9a7094e88a383d1"
        );
        assert_eq!(p["tool"], "bash");
        assert_eq!(p["command"], "echo hi");
    }

    /// 插件要看到的就是这串命令：多包一层 JSON 它就不认识了。
    #[test]
    fn the_command_is_flat_not_a_json_blob() {
        let f = approval_frame(1, &real_event());
        let cmd = f.params.as_ref().unwrap()["command"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(cmd, "echo hi");
        assert!(
            !cmd.starts_with('{'),
            "command must not be the whole params: {cmd}"
        );
    }
}

/// 两种方言的审批词表不一样，抄错会被引擎当场骂回来（实测报错：
/// `invalid decision 'decline'; expected "allow" or "deny"`）。
///
/// - stdio / 内核内部：`accept` / `decline` / `cancel`
/// - HTTP `/v1/approvals/{id}`：`allow` / `deny`（只有这两个）
///
/// `cancel` 在 HTTP 面没有对应值，按 deny 处理最保守：宁可不动，也不要替用户
/// 放行一个他自己取消掉的命令。
pub fn wire_decision(decision: &str) -> &'static str {
    match decision {
        "accept" | "allow" | "acceptForSession" | "acceptWithExecpolicyAmendment" => "allow",
        _ => "deny",
    }
}

#[cfg(test)]
mod decision_words_tests {
    use super::*;

    #[test]
    fn the_two_dialects_are_translated() {
        assert_eq!(wire_decision("accept"), "allow");
        assert_eq!(wire_decision("allow"), "allow");
        assert_eq!(wire_decision("decline"), "deny");
        assert_eq!(wire_decision("deny"), "deny");
        // 取消不能变成放行。
        assert_eq!(wire_decision("cancel"), "deny");
        assert_eq!(wire_decision(""), "deny");
    }
}

/// 同一个审批只交一次。
///
/// 引擎实测会把同一个 `approval.required` 发两遍（seq 675 / 676 同一个 id）。
/// 交两遍的后果不是"多问一次"，而是第二次应答 404 之后整个 turn 直接死掉。
/// 没有 approval id 的事件（形状不认识的）一律放行，宁可多问也不要静默吞掉。
fn first_sighting(seen: &mut HashSet<String>, aid: &Option<String>) -> bool {
    match aid {
        Some(id) => seen.insert(id.clone()),
        None => true,
    }
}

#[cfg(test)]
mod approval_dedupe_tests {
    use super::*;

    #[test]
    fn the_same_approval_is_delivered_once() {
        let mut seen = HashSet::new();
        let aid = Some("approval_x".to_string());
        assert!(first_sighting(&mut seen, &aid), "第一次必须交上去");
        assert!(!first_sighting(&mut seen, &aid), "同一条不能交第二遍");
    }

    #[test]
    fn a_different_approval_still_gets_through() {
        let mut seen = HashSet::new();
        assert!(first_sighting(&mut seen, &Some("a".into())));
        assert!(first_sighting(&mut seen, &Some("b".into())));
    }

    #[test]
    fn an_unknown_shape_is_never_swallowed() {
        let mut seen = HashSet::new();
        assert!(first_sighting(&mut seen, &None));
        assert!(first_sighting(&mut seen, &None));
    }
}
