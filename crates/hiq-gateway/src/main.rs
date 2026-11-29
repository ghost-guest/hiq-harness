//! HIQ mobile gateway.
//!
//! Security model follows `K9i-0/ccpocket` (`docs/CAPABILITY-RESEARCH.md`):
//! - QR carries a one-time pairing secret, not a long-lived password.
//! - The server stores only SHA-256 hashes of device tokens.
//! - `/admin/*` is loopback-only.
//! - The mobile surface exposes session send/stream/approval/cancel only.
//!
//! The server is Rust + axum; the phone UI is a static PWA served by the same
//! process. No Node service is involved.

mod relay;

use std::{
    env, fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, Context, Result};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, Path as AxumPath, State,
    },
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use futures::{SinkExt, StreamExt};
use hiq_capabilities::{hiq_home, session_context};
use orbit_dim_bridge::{
    access::AccessMode,
    dim_rpc::{DimClient, Incoming},
    mcp_setup,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast, mpsc, RwLock};
use uuid::Uuid;

const PROTOCOL_VERSION: u32 = 1;
const DEFAULT_PORT: u16 = 8787;

struct GatewayState {
    dim: DimClient,
    events: broadcast::Sender<Value>,
    devices: RwLock<DevicesFile>,
    pairing: RwLock<PairingInfo>,
    devices_path: PathBuf,
    session_path: PathBuf,
    cwd: PathBuf,
    public_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeviceRecord {
    id: String,
    name: String,
    token_sha256: String,
    created_at: u64,
    last_seen: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DevicesFile {
    version: u32,
    #[serde(default)]
    devices: Vec<DeviceRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingInfo {
    secret: String,
    pairing_url: String,
    public_url: String,
    port: u16,
    started_at: u64,
    pid: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairRequest {
    secret: String,
    device_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PairResponse {
    token: String,
    device_id: String,
    device_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientCommand {
    Hello,
    Ping,
    SessionList,
    SessionAttach {
        #[serde(rename = "sessionId")]
        session_id: String,
    },
    SessionNew {
        cwd: Option<String>,
    },
    SessionHistory {
        #[serde(rename = "sessionId")]
        session_id: String,
        limit: Option<usize>,
    },
    SessionSend {
        #[serde(rename = "sessionId")]
        session_id: String,
        text: String,
    },
    SessionCancel {
        #[serde(rename = "sessionId")]
        session_id: String,
    },
    ApprovalRespond {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "requestId")]
        request_id: String,
        decision: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let (bind, port, cwd, socket) = parse_args()?;
    let (dim, mut incoming) =
        DimClient::connect(&socket, "hiq-gateway", std::time::Duration::from_secs(120))
            .await
            .with_context(|| format!("连接 Dima：{}", socket.display()))?;
    let (events, _) = broadcast::channel(512);
    let event_sender = events.clone();
    tokio::spawn(async move {
        loop {
            match incoming.recv().await {
                Some(Incoming::Notification(value)) => {
                    if env::var("HIQ_GATEWAY_DEBUG").is_ok() {
                        eprintln!(
                            "[hiq-gateway] notification {}",
                            value.get("method").and_then(Value::as_str).unwrap_or("?")
                        );
                    }
                    let _ = event_sender.send(value);
                }
                Some(Incoming::Closed(reason)) => {
                    eprintln!("[hiq-gateway] Dima closed: {reason}");
                    break;
                }
                None => break,
            }
        }
    });

    let gateway_home = hiq_home().join("gateway");
    fs::create_dir_all(&gateway_home)?;
    let devices_path = gateway_home.join("devices.json");
    let session_path = gateway_home.join("session.json");
    let devices = load_devices(&devices_path)?;
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(bind, port)).await?;
    let actual_port = listener.local_addr()?.port();
    let reachable = reachable_addresses();
    let public_host = reachable.first().map(|(_, ip)| *ip).unwrap_or(bind);
    let public_url = format!("http://{public_host}:{actual_port}");
    let secret = random_token(18);
    let pairing_url = format!("{public_url}/pair?secret={secret}");
    let pairing = PairingInfo {
        secret: secret.clone(),
        pairing_url: pairing_url.clone(),
        public_url: public_url.clone(),
        port: actual_port,
        started_at: now_secs(),
        pid: std::process::id(),
    };
    write_private_json(&session_path, &pairing)?;

    println!("HIQ mobile gateway: {public_url}");
    println!("Pairing URL: {pairing_url}");
    print_qr(&pairing_url);
    for (label, ip) in reachable.iter().skip(1) {
        let url = format!("http://{ip}:{actual_port}/pair?secret={secret}");
        println!("Pairing URL ({label}): {url}");
        print_qr(&url);
    }

    let state = Arc::new(GatewayState {
        dim,
        events,
        devices: RwLock::new(devices),
        pairing: RwLock::new(pairing),
        devices_path,
        session_path,
        cwd,
        public_url,
    });
    let app = router(state.clone());
    let relay_config_path = gateway_home.join("config.json");
    match relay::load_config(&relay_config_path) {
        Ok(Some(config)) => {
            let runtime = relay::spawn(config, state.clone(), app.clone(), &gateway_home);
            if let Err(error) = relay::spawn_control_socket(
                orbit_dim_bridge::gateway_control_endpoint(&gateway_home),
                runtime,
            )
            .await
            {
                eprintln!("[hiq-gateway] relay control socket: {error:#}");
            }
        }
        Ok(None) => {}
        Err(error) => eprintln!("[hiq-gateway] relay config: {error:#}"),
    }
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn router(state: Arc<GatewayState>) -> Router {
    Router::new()
        .route("/", get(pwa_index))
        .route("/pair", get(pwa_index))
        .route("/app.css", get(pwa_css))
        .route("/app.js", get(pwa_js))
        .route("/vendor/pico.min.css", get(pwa_pico))
        .route("/manifest.webmanifest", get(pwa_manifest))
        .route("/icon-192.png", get(pwa_icon_192))
        .route("/icon-512.png", get(pwa_icon_512))
        .route("/sw.js", get(pwa_service_worker))
        .route("/api/status", get(api_status))
        .route("/api/pair", post(api_pair))
        .route("/ws", get(ws_upgrade))
        .route("/admin/devices", get(admin_devices))
        .route("/admin/devices/{id}", delete(admin_revoke))
        .route("/admin/pairing/rotate", post(admin_rotate))
        .with_state(state)
}

async fn pwa_index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

async fn pwa_css() -> Response {
    static_asset(include_str!("../web/app.css"), "text/css; charset=utf-8")
}

async fn pwa_js() -> Response {
    static_asset(
        include_str!("../web/app.js"),
        "text/javascript; charset=utf-8",
    )
}

async fn pwa_pico() -> Response {
    static_asset(
        include_str!("../web/vendor/pico.min.css"),
        "text/css; charset=utf-8",
    )
}

async fn pwa_manifest() -> Response {
    static_asset(
        include_str!("../web/manifest.webmanifest"),
        "application/manifest+json; charset=utf-8",
    )
}

async fn pwa_icon_192() -> Response {
    (
        [(axum::http::header::CONTENT_TYPE, "image/png")],
        include_bytes!("../web/icon-192.png").as_slice(),
    )
        .into_response()
}

async fn pwa_icon_512() -> Response {
    (
        [(axum::http::header::CONTENT_TYPE, "image/png")],
        include_bytes!("../web/icon-512.png").as_slice(),
    )
        .into_response()
}

async fn pwa_service_worker() -> Response {
    static_asset(
        include_str!("../web/sw.js"),
        "text/javascript; charset=utf-8",
    )
}

fn static_asset(body: &'static str, content_type: &'static str) -> Response {
    ([(axum::http::header::CONTENT_TYPE, content_type)], body).into_response()
}

async fn api_status(State(state): State<Arc<GatewayState>>) -> Json<Value> {
    let devices = state.devices.read().await;
    Json(json!({
        "ok": true,
        "protocol": PROTOCOL_VERSION,
        "publicUrl": state.public_url,
        "devices": devices.devices.len(),
    }))
}

async fn api_pair(
    State(state): State<Arc<GatewayState>>,
    Json(request): Json<PairRequest>,
) -> Response {
    let expected = state.pairing.read().await.secret.clone();
    if !constant_time_eq(&request.secret, &expected) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok":false,"error":"无效配对码"})),
        )
            .into_response();
    }
    let token = random_token(32);
    let device = DeviceRecord {
        id: format!("dev-{}", &Uuid::new_v4().simple().to_string()[..12]),
        name: request
            .device_name
            .map(|name| name.trim().chars().take(60).collect())
            .filter(|name: &String| !name.is_empty())
            .unwrap_or_else(|| "Mobile browser".into()),
        token_sha256: token_hash(&token),
        created_at: now_secs(),
        last_seen: now_secs(),
    };
    let response = PairResponse {
        token,
        device_id: device.id.clone(),
        device_name: device.name.clone(),
    };
    {
        let mut devices = state.devices.write().await;
        devices.version = 1;
        devices.devices.push(device);
        if let Err(error) = write_private_json(&state.devices_path, &*devices) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"ok":false,"error":format!("保存设备失败：{error}")})),
            )
                .into_response();
        }
    }
    rotate_pairing(&state).await;
    Json(json!({"ok":true,"pair":response})).into_response()
}

async fn ws_upgrade(
    State(state): State<Arc<GatewayState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let token = headers
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok())
        .and_then(websocket_token)
        .or_else(|| {
            headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("Bearer "))
        });
    let Some(token) = token else {
        return (StatusCode::UNAUTHORIZED, "missing token").into_response();
    };
    if !device_allowed(&state, token).await {
        return (StatusCode::UNAUTHORIZED, "invalid token").into_response();
    }
    let peer_text = peer.to_string();
    ws.protocols(["hiq-mobile"])
        .on_upgrade(move |socket| handle_socket(socket, state, peer_text))
}

/// Browsers put every offered subprotocol in one comma-separated header.
/// The token rides there because the WebSocket constructor cannot set an
/// `Authorization` header. Source: `K9i-0/ccpocket` stores a bridge token in
/// the connection URL; this keeps it out of the request path and access logs.
fn websocket_token(value: &str) -> Option<&str> {
    value
        .split(',')
        .map(str::trim)
        .find_map(|protocol| protocol.strip_prefix("hiq-token."))
}

async fn handle_socket(socket: WebSocket, state: Arc<GatewayState>, peer: String) {
    let (mut sender, mut receiver) = socket.split();
    let (in_tx, in_rx) = mpsc::channel::<String>(128);
    let (out_tx, mut out_rx) = mpsc::channel::<String>(256);
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if sender.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });
    let reader = tokio::spawn(async move {
        while let Some(Ok(message)) = receiver.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            if in_tx.send(text.to_string()).await.is_err() {
                break;
            }
        }
    });
    run_client(state, in_rx, out_tx, peer).await;
    reader.abort();
    let _ = writer.await;
}

/// One mobile session, independent of the transport that carries it.
///
/// The LAN WebSocket and the relay's `mobile.ws.open` bridge both feed this
/// function. Keeping command dispatch here is what makes the phone's protocol
/// identical on both paths; the relay only forwards opaque text frames.
pub(crate) async fn run_client(
    state: Arc<GatewayState>,
    mut incoming: mpsc::Receiver<String>,
    outgoing: mpsc::Sender<String>,
    peer: String,
) {
    let mut events = state.events.subscribe();
    let hello = json!({
        "type": "hello",
        "protocol": PROTOCOL_VERSION,
        "peer": peer,
    });
    if outgoing.send(hello.to_string()).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            text = incoming.recv() => {
                let Some(text) = text else { break };
                let Ok(command) = serde_json::from_str::<ClientCommand>(&text) else {
                    let _ = outgoing.send(json!({
                        "type":"error",
                        "error":"invalid command"
                    }).to_string()).await;
                    continue;
                };
                let response = command_response(&state, command).await;
                if outgoing.send(response.to_string()).await.is_err() {
                    break;
                }
            }
            event = events.recv() => {
                match event {
                    Ok(value) => {
                        if env::var("HIQ_GATEWAY_DEBUG").is_ok() {
                            eprintln!(
                                "[hiq-gateway] ws event {}",
                                value.get("method").and_then(Value::as_str).unwrap_or("?")
                            );
                        }
                        let envelope = json!({"type":"event","notification":value});
                        if outgoing.send(envelope.to_string()).await.is_err() {
                            eprintln!("[hiq-gateway] ws event send failed");
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = outgoing.send(json!({
                            "type":"resync",
                            "reason":"event stream lagged"
                        }).to_string()).await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

async fn command_response(state: &GatewayState, command: ClientCommand) -> Value {
    match command {
        ClientCommand::Hello => json!({"type":"hello","protocol":PROTOCOL_VERSION}),
        ClientCommand::Ping => json!({"type":"pong","at":now_secs()}),
        ClientCommand::SessionList => match state
            .dim
            .rpc("session.catalog", json!({"limit": 50, "withPreview": true}))
            .await
        {
            Ok(value) => json!({"type":"session_list","result":value}),
            Err(error) => rpc_error("session_list", error),
        },
        ClientCommand::SessionAttach { session_id } => {
            match state
                .dim
                .rpc(
                    "session.attach",
                    json!({"sessionId": session_id, "display": true}),
                )
                .await
            {
                Ok(value) => {
                    json!({"type":"session_attached","sessionId":session_id,"result":value})
                }
                Err(error) => rpc_error("session_attached", error),
            }
        }
        ClientCommand::SessionNew { cwd } => {
            let cwd = cwd.map(PathBuf::from).unwrap_or_else(|| state.cwd.clone());
            // Dima owns the default model. Omitting `model` lets the mobile
            // session follow the daemon's configured default instead of
            // freezing a second, stale model id in the gateway.
            let context = match session_context::load(&cwd) {
                Ok(context) => context,
                Err(error) => return rpc_error("session_created", error.into()),
            };
            let persona_id = context.persona.as_ref().map(|persona| persona.id.clone());
            let tools = context
                .persona
                .as_ref()
                .and_then(|persona| persona.tools.clone());
            if let Err(error) = mcp_setup::disable_legacy_project_entries(&state.dim, &cwd).await {
                eprintln!("[hiq-gateway] legacy MCP cleanup failed: {error:#}");
            }
            let mut params = json!({
                "cwd": cwd,
                "permissionPolicy": {"preset": AccessMode::load().dim_preset()},
                "interactive": true,
                "origin": "client",
            });
            if let Some(prompt) = &context.append_system_prompt {
                params["appendSystemPrompt"] = Value::String(prompt.clone());
            }
            if let Some(tools) = &tools {
                params["tools"] = json!(tools);
            }
            match state.dim.rpc("session.create", params).await {
                Ok(value) => {
                    let session_id = value
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if !session_id.is_empty() {
                        match mcp_setup::attach(
                            &state.dim,
                            &session_id,
                            &cwd,
                            persona_id.as_deref(),
                            tools.as_deref(),
                        )
                        .await
                        {
                            Ok(Some(binding)) => {
                                mcp_setup::spawn_renewal(state.dim.clone(), binding);
                            }
                            Ok(None) => {}
                            Err(error) => {
                                eprintln!("[hiq-gateway] HIQ MCP attach failed: {error:#}");
                            }
                        }
                    }
                    json!({"type":"session_created","result":value})
                }
                Err(error) => rpc_error("session_created", error),
            }
        }
        ClientCommand::SessionHistory { session_id, limit } => {
            match state
                .dim
                .rpc(
                    "session.history",
                    json!({
                        "sessionId": session_id,
                        "branchId": "main",
                        "limit": limit.unwrap_or(80),
                    }),
                )
                .await
            {
                Ok(value) => {
                    json!({"type":"session_history","sessionId":session_id,"result":value})
                }
                Err(error) => rpc_error("session_history", error),
            }
        }
        ClientCommand::SessionSend { session_id, text } => {
            if text.trim().is_empty() {
                return json!({"type":"error","error":"消息为空"});
            }
            match state
                .dim
                .rpc(
                    "session.submit",
                    json!({
                        "sessionId": session_id,
                        "branchId": "main",
                        "submissionId": Uuid::new_v4().to_string(),
                        "text": text,
                    }),
                )
                .await
            {
                Ok(value) => json!({"type":"session_sent","sessionId":session_id,"result":value}),
                Err(error) => rpc_error("session_sent", error),
            }
        }
        ClientCommand::SessionCancel { session_id } => {
            match state
                .dim
                .rpc(
                    "session.stop",
                    json!({
                        "sessionId": session_id,
                        "branchId": "main",
                        "reason": "Cancelled from HIQ mobile",
                    }),
                )
                .await
            {
                Ok(value) => {
                    json!({"type":"session_cancelled","sessionId":session_id,"result":value})
                }
                Err(error) => rpc_error("session_cancelled", error),
            }
        }
        ClientCommand::ApprovalRespond {
            session_id,
            request_id,
            decision,
        } => {
            let decision = if decision == "allow" { "allow" } else { "deny" };
            match state
                .dim
                .rpc(
                    "approval.respond",
                    json!({
                        "sessionId": session_id,
                        "branchId": "main",
                        "requestId": request_id,
                        "decision": decision,
                    }),
                )
                .await
            {
                Ok(value) => json!({"type":"approval_answered","result":value}),
                Err(error) => rpc_error("approval_answered", error),
            }
        }
    }
}

fn rpc_error(kind: &str, error: anyhow::Error) -> Value {
    json!({"type":kind,"ok":false,"error":format!("{error:#}")})
}

async fn admin_devices(
    State(state): State<Arc<GatewayState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !peer.ip().is_loopback() {
        return (StatusCode::FORBIDDEN, "loopback only").into_response();
    }
    if !admin_secret_ok(&state, &headers).await {
        return (StatusCode::FORBIDDEN, "pairing secret required").into_response();
    }
    let devices = state.devices.read().await;
    Json(json!({
        "ok": true,
        "devices": devices.devices.iter().map(|device| json!({
            "id": device.id,
            "name": device.name,
            "createdAt": device.created_at,
            "lastSeen": device.last_seen,
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

async fn admin_revoke(
    State(state): State<Arc<GatewayState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !peer.ip().is_loopback() {
        return (StatusCode::FORBIDDEN, "loopback only").into_response();
    }
    if !admin_secret_ok(&state, &headers).await {
        return (StatusCode::FORBIDDEN, "pairing secret required").into_response();
    }
    let mut devices = state.devices.write().await;
    let before = devices.devices.len();
    devices.devices.retain(|device| device.id != id);
    if devices.devices.len() == before {
        return (StatusCode::NOT_FOUND, "device not found").into_response();
    }
    if let Err(error) = write_private_json(&state.devices_path, &*devices) {
        return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
    }
    Json(json!({"ok":true,"revoked":id})).into_response()
}

async fn admin_rotate(
    State(state): State<Arc<GatewayState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !peer.ip().is_loopback() {
        return (StatusCode::FORBIDDEN, "loopback only").into_response();
    }
    if !admin_secret_ok(&state, &headers).await {
        return (StatusCode::FORBIDDEN, "pairing secret required").into_response();
    }
    let pairing = rotate_pairing(&state).await;
    Json(json!({"ok":true,"pairingUrl":pairing.pairing_url})).into_response()
}

/// The plan's admin boundary is loopback **and** the pairing secret. Loopback
/// alone is not enough on a shared Mac: any local process could revoke the
/// user's phone otherwise. `K9i-0/ccpocket` sends its pairing secret as a
/// header for the same reason (`PAIRING_SECRET_HEADER` in `bridge-auth.ts`).
async fn admin_secret_ok(state: &GatewayState, headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get("x-hiq-pairing")
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let expected = state.pairing.read().await.secret.clone();
    constant_time_eq(value, &expected)
}

async fn rotate_pairing(state: &GatewayState) -> PairingInfo {
    let mut pairing = state.pairing.write().await;
    let secret = random_token(18);
    pairing.secret = secret.clone();
    pairing.pairing_url = format!("{}/pair?secret={secret}", state.public_url);
    pairing.started_at = now_secs();
    let _ = write_private_json(&state.session_path, &*pairing);
    pairing.clone()
}

async fn device_allowed(state: &GatewayState, token: &str) -> bool {
    let hash = token_hash(token);
    let mut devices = state.devices.write().await;
    let mut allowed = false;
    for device in &mut devices.devices {
        if constant_time_eq(&device.token_sha256, &hash) {
            device.last_seen = now_secs();
            allowed = true;
            break;
        }
    }
    if allowed {
        let _ = write_private_json(&state.devices_path, &*devices);
    }
    allowed
}

fn load_devices(path: &Path) -> Result<DevicesFile> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DevicesFile::default());
        }
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_str(&text)?)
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

fn token_hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

fn random_token(bytes: usize) -> String {
    let mut buffer = vec![0_u8; bytes];
    rand::rng().fill_bytes(&mut buffer);
    buffer
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Every address a phone can reach, LAN first.
///
/// The enumeration and the 169.254 filter come from
/// `K9i-0/ccpocket` `packages/bridge/src/startup-info.ts`
/// (`getReachableAddresses`). The extra 198.18.0.0/15 filter is required on
/// macOS because Clash/Mihomo's TUN interface takes that RFC 2544 benchmarking
/// range and wins the default route, which is exactly how the old
/// `UdpSocket::connect(8.8.8.8)` probe produced an unreachable pairing URL.
fn reachable_addresses() -> Vec<(&'static str, IpAddr)> {
    let Ok(interfaces) = local_ip_address::list_afinet_netifas() else {
        return Vec::new();
    };
    let mut lan = Vec::new();
    let mut tailscale = Vec::new();
    for (name, ip) in interfaces {
        let IpAddr::V4(ip) = ip else {
            continue;
        };
        if ip.is_loopback() || ip.is_link_local() {
            continue;
        }
        let octets = ip.octets();
        // RFC 2544 benchmarking range, used by Clash/Mihomo TUN devices.
        if octets[0] == 198 && (octets[1] == 18 || octets[1] == 19) {
            continue;
        }
        let is_tailscale = name.starts_with("utun")
            || name.to_ascii_lowercase().contains("tailscale")
            || octets[0] == 100;
        if is_tailscale {
            tailscale.push(("Tailscale", IpAddr::V4(ip)));
        } else {
            lan.push(("LAN", IpAddr::V4(ip)));
        }
    }
    // `en0` is Wi-Fi on Apple Silicon; when several LAN addresses exist, it is
    // the one a phone on the same Wi-Fi can reach most reliably.
    lan.sort_by_key(|(_, ip)| !matches!(ip, IpAddr::V4(ip) if ip.octets()[0] == 192));
    let mut all = lan;
    all.extend(tailscale);
    all
}

fn print_qr(url: &str) {
    if let Ok(code) = qrcode::QrCode::new(url) {
        let image = code
            .render::<qrcode::render::unicode::Dense1x2>()
            .quiet_zone(true)
            .build();
        println!("{image}");
    }
}

fn parse_args() -> Result<(IpAddr, u16, PathBuf, PathBuf)> {
    let mut bind = IpAddr::from([0, 0, 0, 0]);
    let mut port = DEFAULT_PORT;
    let mut cwd = env::current_dir()?;
    let mut socket = orbit_dim_bridge::default_dim_endpoint();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => bind = args.next().context("--bind 缺值")?.parse()?,
            "--port" => port = args.next().context("--port 缺值")?.parse()?,
            "--cwd" => cwd = PathBuf::from(args.next().context("--cwd 缺值")?),
            "--dim-socket" => socket = PathBuf::from(args.next().context("--dim-socket 缺值")?),
            "--help" | "-h" => {
                println!(
                    "hiq-gateway [--bind 0.0.0.0] [--port 8787] [--cwd PATH] [--dim-socket PATH]"
                );
                std::process::exit(0);
            }
            other => return Err(anyhow!("未知参数：{other}")),
        }
    }
    Ok((bind, port, cwd, socket))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_hashes_are_stable_and_not_plaintext() {
        let hash = token_hash("secret");
        assert_eq!(hash, token_hash("secret"));
        assert_ne!(hash, "secret");
        assert!(constant_time_eq(&hash, &token_hash("secret")));
        assert!(!constant_time_eq(&hash, &token_hash("other")));
    }

    #[test]
    fn private_state_file_is_owner_only() {
        let path = env::temp_dir().join(format!(
            "hiq-gateway-test-{}-{}.json",
            std::process::id(),
            Uuid::new_v4()
        ));
        write_private_json(&path, &json!({"ok": true})).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_file(path);
    }

    #[test]
    fn websocket_token_reads_one_of_several_protocols() {
        assert_eq!(
            websocket_token("hiq-token.abc123, hiq-mobile"),
            Some("abc123")
        );
        assert_eq!(websocket_token("hiq-mobile"), None);
    }
}
