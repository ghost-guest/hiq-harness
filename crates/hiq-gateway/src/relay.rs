//! Outbound connector for a self-hosted HIQ relay.
//!
//! The shape follows `makecindy/cindy` `packages/device-link/src/client.ts`:
//! the desktop is the relay *owner*, reconnects with 1s→30s exponential
//! backoff, sends `hello` first, heartbeats every 20s, and treats 90s without
//! an inbound frame as a dead link. The relay itself is the dumb forwarder in
//! `crates/hiq-relay` (same envelope model as Cindy's `device-link-relay`).
//!
//! Two HIQ-specific channels ride on the relay's generic `invoke`:
//!
//! - `http.request` replays the phone's HTTP request against this gateway's
//!   in-process axum router. That is how the PWA assets and `/api/*` work
//!   through the public relay without exposing a LAN port.
//! - `mobile.ws.open/send/close` bridges the phone's `/mobile-ws` socket to
//!   one [`run_client`] session. Event frames go back as `mobile.ws.event`
//!   pushes, so the phone speaks the same JSON protocol as on the LAN.
//!
//! The relay never sees the gateway's Dima socket, device tokens, or memory.

use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context, Result};
use axum::{
    body::Body,
    http::{HeaderName, HeaderValue, Method, Request},
    Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use futures::{SinkExt, StreamExt};
use harness_core::wire::{Envelope, EnvelopeKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot, RwLock},
    time::{interval, timeout, MissedTickBehavior},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest, http::HeaderValue as WsHeaderValue, Message as WsMessage,
    },
};
use tower::ServiceExt;
use url::Url;

use crate::{run_client, GatewayState};

const RELAY_DST: &str = "@relay";
const HEARTBEAT: Duration = Duration::from_secs(20);
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_POLL: Duration = Duration::from_secs(3);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub url: String,
    pub credential: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayStatus {
    pub configured: bool,
    pub url: Option<String>,
    pub connected: bool,
    pub error: Option<String>,
    pub join_code: Option<String>,
    pub join_url: Option<String>,
    pub join_expires_at: Option<i64>,
    pub pending: Vec<Value>,
    pub devices: Vec<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigFile {
    relay: Option<RelaySection>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelaySection {
    url: String,
    credential: String,
}

#[derive(Debug)]
enum RelayCommand {
    RefreshJoin(oneshot::Sender<Result<Value, String>>),
    Decide {
        request_id: String,
        approve: bool,
        reply: oneshot::Sender<Result<Value, String>>,
    },
}

pub struct RelayRuntime {
    status: Arc<RwLock<RelayStatus>>,
    commands: mpsc::Sender<RelayCommand>,
}

impl RelayRuntime {
    pub async fn status(&self) -> RelayStatus {
        self.status.read().await.clone()
    }

    pub async fn refresh_join(&self) -> Result<Value, String> {
        let (reply, wait) = oneshot::channel();
        self.commands
            .send(RelayCommand::RefreshJoin(reply))
            .await
            .map_err(|_| "中继连接已停止".to_string())?;
        match timeout(Duration::from_secs(20), wait).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("中继连接已停止".into()),
            Err(_) => Err("生成加入码超时；请确认中继仍在运行".into()),
        }
    }

    pub async fn decide(&self, request_id: &str, approve: bool) -> Result<Value, String> {
        let (reply, wait) = oneshot::channel();
        self.commands
            .send(RelayCommand::Decide {
                request_id: request_id.to_string(),
                approve,
                reply,
            })
            .await
            .map_err(|_| "中继连接已停止".to_string())?;
        match timeout(Duration::from_secs(20), wait).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("中继连接已停止".into()),
            Err(_) => Err("中继响应超时".into()),
        }
    }
}

pub fn load_config(path: &Path) -> Result<Option<RelayConfig>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let file: ConfigFile =
        serde_json::from_str(&text).with_context(|| format!("解析 {}", path.display()))?;
    let Some(relay) = file.relay else {
        return Ok(None);
    };
    let url = normalize_relay_url(&relay.url)?;
    if relay.credential.trim().is_empty() {
        return Err(anyhow!("中继凭证为空"));
    }
    Ok(Some(RelayConfig {
        url,
        credential: relay.credential.trim().to_string(),
    }))
}

pub fn normalize_relay_url(value: &str) -> Result<String> {
    let mut url = Url::parse(value.trim()).context("中继地址不是合法 URL")?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(anyhow!("中继地址只支持 http/https"));
    }
    if url.username() != "" || url.password().is_some() {
        return Err(anyhow!("中继地址不能带账号密码"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(anyhow!("中继地址不能带查询参数或片段"));
    }
    let path = url.path().trim_end_matches('/').to_string();
    url.set_path(&path);
    Ok(url.to_string().trim_end_matches('/').to_string())
}

fn relay_ws_url(base: &str) -> Result<String> {
    let mut url = Url::parse(base)?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme)
        .map_err(|_| anyhow!("无法从中继地址推导 WebSocket 地址"))?;
    let path = format!("{}/ws", url.path().trim_end_matches('/'));
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

pub fn spawn(
    config: RelayConfig,
    state: Arc<GatewayState>,
    app: Router,
    home: &Path,
) -> Arc<RelayRuntime> {
    let status_path = home.join("relay-state.json");
    let status = Arc::new(RwLock::new(RelayStatus {
        configured: true,
        url: Some(config.url.clone()),
        ..RelayStatus::default()
    }));
    let (commands, command_rx) = mpsc::channel(16);
    let runtime = Arc::new(RelayRuntime {
        status: status.clone(),
        commands,
    });
    tokio::spawn(connector(
        config,
        status,
        status_path,
        command_rx,
        state,
        app,
    ));
    runtime
}

#[cfg(unix)]
pub async fn spawn_control_socket(path: PathBuf, runtime: Arc<RelayRuntime>) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let runtime = runtime.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut read = BufReader::new(read);
                let mut line = String::new();
                if read.read_line(&mut line).await.is_err() {
                    return;
                }
                let request: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                let response = handle_control(&runtime, request).await;
                let _ = write.write_all(response.to_string().as_bytes()).await;
                let _ = write.write_all(b"\n").await;
            });
        }
    });
    Ok(())
}

#[cfg(windows)]
pub async fn spawn_control_socket(path: PathBuf, runtime: Arc<RelayRuntime>) -> Result<()> {
    use tokio::net::windows::named_pipe::ServerOptions;

    let name = path.to_string_lossy().into_owned();
    if !name.starts_with(r"\\.\pipe\") {
        return Err(anyhow!("Windows 控制通道必须是 \\\\.\\pipe\\ 名称：{name}"));
    }
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)?;
    tokio::spawn(async move {
        loop {
            if server.connect().await.is_err() {
                break;
            }
            let connected = server;
            server = match ServerOptions::new().create(&name) {
                Ok(next) => next,
                Err(error) => {
                    eprintln!("[hiq-gateway] recreate control pipe: {error}");
                    break;
                }
            };
            let runtime = runtime.clone();
            tokio::spawn(async move {
                let (read, mut write) = tokio::io::split(connected);
                let mut read = BufReader::new(read);
                let mut line = String::new();
                if read.read_line(&mut line).await.is_err() {
                    return;
                }
                let request: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                let response = handle_control(&runtime, request).await;
                let _ = write.write_all(response.to_string().as_bytes()).await;
                let _ = write.write_all(b"\n").await;
            });
        }
    });
    Ok(())
}

async fn handle_control(runtime: &RelayRuntime, request: Value) -> Value {
    let action = request
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match action {
        "status" => json!({"ok": true, "status": runtime.status().await}),
        "refresh_join" => match runtime.refresh_join().await {
            Ok(value) => json!({"ok": true, "value": value}),
            Err(error) => json!({"ok": false, "error": error}),
        },
        "decide" => {
            let request_id = request
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let approve = request
                .get("approve")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match runtime.decide(request_id, approve).await {
                Ok(value) => json!({"ok": true, "value": value}),
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
        other => json!({"ok": false, "error": format!("未知控制动作：{other}")}),
    }
}

async fn connector(
    config: RelayConfig,
    status: Arc<RwLock<RelayStatus>>,
    status_path: PathBuf,
    mut commands: mpsc::Receiver<RelayCommand>,
    state: Arc<GatewayState>,
    app: Router,
) {
    let endpoint = match relay_ws_url(&config.url) {
        Ok(endpoint) => endpoint,
        Err(error) => {
            set_error(&status, &status_path, format!("{error:#}")).await;
            return;
        }
    };
    let mut attempt = 0u32;
    loop {
        let result = connect_once(
            &endpoint,
            &config,
            status.clone(),
            &status_path,
            &mut commands,
            state.clone(),
            app.clone(),
        )
        .await;
        if let Err(error) = result {
            set_error(&status, &status_path, format!("{error:#}")).await;
        } else {
            set_disconnected(&status, &status_path).await;
        }
        let delay = reconnect_delay(attempt);
        attempt = attempt.saturating_add(1);
        tokio::time::sleep(delay).await;
    }
}

fn reconnect_delay(attempt: u32) -> Duration {
    let base = Duration::from_secs(1u64 << attempt.min(5));
    base.min(RECONNECT_MAX)
}

async fn connect_once(
    endpoint: &str,
    config: &RelayConfig,
    status: Arc<RwLock<RelayStatus>>,
    status_path: &Path,
    commands: &mut mpsc::Receiver<RelayCommand>,
    state: Arc<GatewayState>,
    app: Router,
) -> Result<()> {
    // `IntoClientRequest` adds the required WebSocket handshake headers
    // (notably `Sec-WebSocket-Key`). Building an `http::Request` by hand and
    // calling `into_client_request()` does not add them.
    let mut request = endpoint.into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        WsHeaderValue::from_str(&format!("HiqRelay {}", config.credential))?,
    );
    let (socket, _) = connect_async(request).await?;
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<WsMessage>(256);
    let writer = tokio::spawn(async move {
        while let Some(message) = out_rx.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });

    let hello = Envelope::new(EnvelopeKind::Hello).with_payload(json!({
        "device_name": "HIQ desktop",
        "platform": "macos",
        "app_version": env!("CARGO_PKG_VERSION"),
        "remote_control_enabled": true,
        "busy": false,
    }));
    send_ws(&out_tx, hello).await?;

    let ack = timeout(HANDSHAKE_TIMEOUT, stream.next())
        .await
        .map_err(|_| anyhow!("中继握手超时"))?
        .ok_or_else(|| anyhow!("中继在握手时断开"))??;
    let WsMessage::Text(text) = ack else {
        return Err(anyhow!("中继握手返回了非文本帧"));
    };
    let ack = Envelope::decode(&text)?;
    if ack.kind != EnvelopeKind::HelloAck {
        return Err(anyhow!("中继握手没有返回 hello-ack"));
    }

    {
        let mut status = status.write().await;
        status.connected = true;
        status.error = None;
    }
    write_status(status_path, &status).await;
    println!("[hiq-gateway] relay connected: {}", config.url);

    let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let sessions: Arc<Mutex<HashMap<String, mpsc::Sender<String>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let requesting = Arc::new(AtomicBool::new(false));
    let mut heartbeat = interval(HEARTBEAT);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut poll = interval(REQUEST_POLL);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_inbound = Instant::now();

    // A code is generated on every fresh connection. The old code is
    // single-use and expires after 10 minutes, so replacing it is safe.
    //
    // Do this in a task: `call_relay` waits for a response on `stream`, and
    // awaiting it here would stop the receive loop from ever delivering that
    // response (the original handshake timeout). The same rule applies to
    // every command below.
    {
        let out_tx = out_tx.clone();
        let pending = pending.clone();
        let status = status.clone();
        let status_path = status_path.to_path_buf();
        let base = config.url.clone();
        tokio::spawn(async move {
            if let Ok(value) = call_relay(
                out_tx,
                pending,
                "relay.join_code",
                json!({"base": base}),
                Duration::from_secs(15),
            )
            .await
            {
                apply_join(status, &status_path, value).await;
            }
        });
    }

    let outcome = loop {
        tokio::select! {
            message = stream.next() => {
                let Some(message) = message else { break Ok(()) };
                let message = match message {
                    Ok(message) => message,
                    Err(error) => break Err(anyhow!("中继连接错误：{error}")),
                };
                last_inbound = Instant::now();
                match message {
                    WsMessage::Text(text) => {
                        match Envelope::decode(&text) {
                            Ok(frame) => {
                                handle_frame(
                                    frame,
                                    &out_tx,
                                    &pending,
                                    &sessions,
                                    &state,
                                    &app,
                                    &status,
                                    status_path,
                                ).await;
                            }
                            Err(error) => eprintln!("[hiq-gateway] relay frame: {error}"),
                        }
                    }
                    WsMessage::Ping(payload) => {
                        let _ = out_tx.send(WsMessage::Pong(payload)).await;
                    }
                    WsMessage::Close(_) => break Ok(()),
                    _ => {}
                }
            }
            command = commands.recv() => {
                let Some(command) = command else { break Ok(()) };
                match command {
                    RelayCommand::RefreshJoin(reply) => {
                        let out_tx = out_tx.clone();
                        let pending = pending.clone();
                        let status = status.clone();
                        let status_path = status_path.to_path_buf();
                        let base = config.url.clone();
                        tokio::spawn(async move {
                            let result = call_relay(
                                out_tx,
                                pending,
                                "relay.join_code",
                                json!({"base": base}),
                                Duration::from_secs(15),
                            ).await;
                            if let Ok(value) = &result {
                                apply_join(status, &status_path, value.clone()).await;
                            }
                            let _ = reply.send(result.map_err(|error| format!("{error:#}")));
                        });
                    }
                    RelayCommand::Decide { request_id, approve, reply } => {
                        let out_tx = out_tx.clone();
                        let pending = pending.clone();
                        let status = status.clone();
                        let status_path = status_path.to_path_buf();
                        let requesting = requesting.clone();
                        tokio::spawn(async move {
                            let result = call_relay(
                                out_tx.clone(),
                                pending.clone(),
                                "relay.decide",
                                json!({"requestId": request_id, "approve": approve}),
                                Duration::from_secs(15),
                            ).await;
                            let _ = reply.send(result.map_err(|error| format!("{error:#}")));
                            poll_requests(out_tx, pending, status, &status_path, requesting).await;
                        });
                    }
                }
            }
            _ = heartbeat.tick() => {
                if last_inbound.elapsed() > IDLE_TIMEOUT {
                    break Err(anyhow!("中继心跳超时（90 秒无入站帧）"));
                }
                let ping = Envelope::new(EnvelopeKind::Ping);
                if send_ws(&out_tx, ping).await.is_err() {
                    break Ok(());
                }
            }
            _ = poll.tick() => {
                let out_tx = out_tx.clone();
                let pending = pending.clone();
                let status = status.clone();
                let status_path = status_path.to_path_buf();
                let requesting = requesting.clone();
                tokio::spawn(async move {
                    poll_requests(out_tx, pending, status, &status_path, requesting).await;
                });
            }
        }
    };

    sessions.lock().expect("sessions poisoned").clear();
    drop(out_tx);
    let _ = writer.await;
    println!("[hiq-gateway] relay disconnected: {}", config.url);
    outcome
}

async fn handle_frame(
    frame: Envelope,
    out_tx: &mpsc::Sender<WsMessage>,
    pending: &Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>,
    sessions: &Arc<Mutex<HashMap<String, mpsc::Sender<String>>>>,
    state: &Arc<GatewayState>,
    app: &Router,
    status: &Arc<RwLock<RelayStatus>>,
    status_path: &Path,
) {
    match frame.kind {
        EnvelopeKind::Invoke => {
            let id = frame.id.clone().unwrap_or_default();
            let payload = frame.payload.unwrap_or(Value::Null);
            let channel = payload
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let args = payload.get("args").cloned().unwrap_or(Value::Null);
            match channel.as_str() {
                "http.request" => {
                    let app = app.clone();
                    let out_tx = out_tx.clone();
                    tokio::spawn(async move {
                        let result = proxy_http(app, args).await;
                        let _ = send_result(&out_tx, &id, result).await;
                    });
                }
                "mobile.ws.open" => {
                    let link_id = args
                        .get("linkId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let result =
                        open_mobile(link_id, sessions.clone(), state.clone(), out_tx.clone()).await;
                    let _ = send_result(out_tx, &id, result).await;
                }
                "mobile.ws.send" => {
                    let link_id = args
                        .get("linkId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let data = args
                        .get("data")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let result = send_mobile(sessions, &link_id, data).await;
                    let _ = send_result(out_tx, &id, result).await;
                }
                "mobile.ws.close" => {
                    let link_id = args
                        .get("linkId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    sessions.lock().expect("sessions poisoned").remove(&link_id);
                    let _ = send_result(out_tx, &id, Ok(json!({"ok": true}))).await;
                }
                other => {
                    let _ =
                        send_result(out_tx, &id, Err(format!("未知的中继调用通道：{other}"))).await;
                }
            }
        }
        EnvelopeKind::InvokeResult => {
            if let Some(id) = frame.id {
                let sender = pending.lock().expect("pending poisoned").remove(&id);
                if let Some(sender) = sender {
                    let result = parse_invoke_result(frame.payload);
                    let _ = sender.send(result);
                }
            }
        }
        EnvelopeKind::RelayError => {
            if let Some(id) = frame.id {
                let sender = pending.lock().expect("pending poisoned").remove(&id);
                if let Some(sender) = sender {
                    let error = frame
                        .payload
                        .as_ref()
                        .and_then(|value| value.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("中继返回错误")
                        .to_string();
                    let _ = sender.send(Err(error));
                }
            }
        }
        EnvelopeKind::Ping => {
            let _ = send_ws(out_tx, Envelope::new(EnvelopeKind::Pong)).await;
        }
        _ => {}
    }
    let _ = (status, status_path);
}

async fn open_mobile(
    link_id: String,
    sessions: Arc<Mutex<HashMap<String, mpsc::Sender<String>>>>,
    state: Arc<GatewayState>,
    out_tx: mpsc::Sender<WsMessage>,
) -> Result<Value, String> {
    if link_id.is_empty() {
        return Err("缺少 linkId".into());
    }
    if sessions
        .lock()
        .expect("sessions poisoned")
        .contains_key(&link_id)
    {
        return Err("这个手机连接已经打开".into());
    }
    let (in_tx, in_rx) = mpsc::channel::<String>(128);
    let (event_tx, mut event_rx) = mpsc::channel::<String>(256);
    sessions
        .lock()
        .expect("sessions poisoned")
        .insert(link_id.clone(), in_tx);
    tokio::spawn(run_client(
        state,
        in_rx,
        event_tx,
        format!("relay:{link_id}"),
    ));
    let link = link_id.clone();
    let sessions_for_close = sessions.clone();
    tokio::spawn(async move {
        while let Some(data) = event_rx.recv().await {
            let frame = Envelope::new(EnvelopeKind::Push).with_payload(json!({
                "channel": "mobile.ws.event",
                "args": {"linkId": link, "data": data},
            }));
            if send_ws(&out_tx, frame).await.is_err() {
                break;
            }
        }
        let frame = Envelope::new(EnvelopeKind::Push).with_payload(json!({
            "channel": "mobile.ws.closed",
            "args": {"linkId": link},
        }));
        let _ = send_ws(&out_tx, frame).await;
        sessions_for_close
            .lock()
            .expect("sessions poisoned")
            .remove(&link_id);
    });
    Ok(json!({"ok": true}))
}

async fn send_mobile(
    sessions: &Arc<Mutex<HashMap<String, mpsc::Sender<String>>>>,
    link_id: &str,
    data: String,
) -> Result<Value, String> {
    let sender = sessions
        .lock()
        .expect("sessions poisoned")
        .get(link_id)
        .cloned()
        .ok_or_else(|| "手机连接已经关闭".to_string())?;
    sender
        .send(data)
        .await
        .map_err(|_| "手机连接已经关闭".to_string())?;
    Ok(json!({"ok": true}))
}

async fn proxy_http(app: Router, args: Value) -> Result<Value, String> {
    let method = args.get("method").and_then(Value::as_str).unwrap_or("GET");
    let path = args.get("path").and_then(Value::as_str).unwrap_or("/");
    let mut request = Request::builder()
        .method(Method::from_bytes(method.as_bytes()).map_err(|error| error.to_string())?);
    if let Some(headers) = args.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            let Some(value) = value.as_str() else {
                continue;
            };
            let name =
                HeaderName::from_bytes(name.as_bytes()).map_err(|error| error.to_string())?;
            if matches!(
                name.as_str(),
                "host"
                    | "content-length"
                    | "connection"
                    | "upgrade"
                    | "sec-websocket-key"
                    | "sec-websocket-version"
                    | "sec-websocket-protocol"
            ) {
                continue;
            }
            request = request.header(
                name,
                HeaderValue::from_str(value).map_err(|e| e.to_string())?,
            );
        }
    }
    let body = args
        .get("body")
        .and_then(Value::as_str)
        .map(|encoded| BASE64.decode(encoded))
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let request = request
        .uri(path)
        .body(Body::from(body))
        .map_err(|error| error.to_string())?;
    let response = app.oneshot(request).await.map_err(infallible_to_string)?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_string(), Value::String(value.to_string())))
        })
        .collect::<serde_json::Map<_, _>>();
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .map_err(|error| error.to_string())?;
    if env::var_os("HIQ_GATEWAY_DEBUG").is_some() {
        eprintln!(
            "[hiq-gateway] relay http.request {method} {path} -> {status}, {} bytes",
            body.len()
        );
    }
    // `send_result` wraps every Ok value in `{ok: true, value: ...}`. Return
    // only the HTTP response here, otherwise the relay sees a nested value
    // and cannot find `status`/`body`.
    Ok(json!({
        "status": status,
        "headers": headers,
        "body": BASE64.encode(&body),
    }))
}

fn infallible_to_string(error: std::convert::Infallible) -> String {
    match error {}
}

async fn call_relay(
    out_tx: mpsc::Sender<WsMessage>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>,
    channel: &str,
    args: Value,
    wait: Duration,
) -> Result<Value> {
    let id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = oneshot::channel();
    pending
        .lock()
        .expect("pending poisoned")
        .insert(id.clone(), tx);
    let frame = Envelope::new(EnvelopeKind::Invoke)
        .with_id(id.clone())
        .with_dst(RELAY_DST)
        .with_payload(json!({"channel": channel, "args": args}));
    if let Err(error) = send_ws(&out_tx, frame).await {
        pending.lock().expect("pending poisoned").remove(&id);
        return Err(error);
    }
    match timeout(wait, rx).await {
        Ok(Ok(Ok(value))) => Ok(value),
        Ok(Ok(Err(error))) => Err(anyhow!(error)),
        Ok(Err(_)) => Err(anyhow!("中继调用已取消")),
        Err(_) => {
            pending.lock().expect("pending poisoned").remove(&id);
            Err(anyhow!("中继调用超时"))
        }
    }
}

fn parse_invoke_result(payload: Option<Value>) -> Result<Value, String> {
    let payload = payload.unwrap_or(Value::Null);
    if payload.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(payload.get("value").cloned().unwrap_or(Value::Null));
    }
    Err(payload
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("中继调用失败")
        .to_string())
}

async fn send_result(
    out_tx: &mpsc::Sender<WsMessage>,
    id: &str,
    result: Result<Value, String>,
) -> Result<(), ()> {
    let payload = match result {
        Ok(value) => json!({"ok": true, "value": value}),
        Err(error) => json!({"ok": false, "error": error}),
    };
    let frame = Envelope::new(EnvelopeKind::InvokeResult)
        .with_id(id.to_string())
        .with_payload(payload);
    send_ws(out_tx, frame).await.map_err(|_| ())
}

async fn send_ws(out_tx: &mpsc::Sender<WsMessage>, frame: Envelope) -> Result<()> {
    let text = frame.encode()?;
    out_tx
        .send(WsMessage::Text(text.into()))
        .await
        .map_err(|_| anyhow!("中继写队列已关闭"))
}

async fn poll_requests(
    out_tx: mpsc::Sender<WsMessage>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>,
    status: Arc<RwLock<RelayStatus>>,
    status_path: &Path,
    requesting: Arc<AtomicBool>,
) {
    if requesting.swap(true, Ordering::SeqCst) {
        return;
    }
    let result = call_relay(
        out_tx,
        pending,
        "relay.requests",
        Value::Null,
        Duration::from_secs(10),
    )
    .await;
    requesting.store(false, Ordering::SeqCst);
    match result {
        Ok(value) => {
            {
                let mut guard = status.write().await;
                guard.pending = value
                    .get("requests")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
            }
            write_status(status_path, &status).await;
        }
        Err(error) => {
            eprintln!("[hiq-gateway] relay requests: {error:#}");
        }
    }
}

async fn apply_join(status: Arc<RwLock<RelayStatus>>, status_path: &Path, value: Value) {
    {
        let mut guard = status.write().await;
        guard.join_code = value
            .get("code")
            .and_then(Value::as_str)
            .map(str::to_string);
        guard.join_url = value
            .get("joinUrl")
            .and_then(Value::as_str)
            .map(str::to_string);
        guard.join_expires_at = value.get("expiresAt").and_then(Value::as_i64);
    }
    write_status(status_path, &status).await;
}

async fn set_error(status: &Arc<RwLock<RelayStatus>>, status_path: &Path, error: String) {
    eprintln!("[hiq-gateway] relay: {error}");
    {
        let mut guard = status.write().await;
        guard.connected = false;
        guard.error = Some(error);
    }
    write_status(status_path, &status).await;
}

async fn set_disconnected(status: &Arc<RwLock<RelayStatus>>, status_path: &Path) {
    {
        let mut guard = status.write().await;
        guard.connected = false;
    }
    write_status(status_path, &status).await;
}

async fn write_status(path: &Path, status: &Arc<RwLock<RelayStatus>>) {
    let status = status.read().await.clone();
    if let Err(error) = write_private_json(path, &status) {
        eprintln!("[hiq-gateway] write relay status: {error:#}");
    }
}

fn write_private_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(temporary, path)?;
    Ok(())
}
