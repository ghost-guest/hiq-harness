//! HIQ 手机互联的公共中继。
//!
//! 设计照 `makecindy/cindy` `packages/device-link-relay`：哑中继只解析信封的路由头
//! （`v` / `kind` / `id` / `src` / `dst`），隧道层 payload 原样转发，不解析业务内容。
//! 这不是端到端加密：中继进程及其部署者仍能看到转发明文，公网部署必须用 HTTPS。
//!
//! - 设备用凭证接入：`Authorization: HiqRelay <凭证>`，浏览器用子协议
//!   `hiq-relay.<凭证>, hiq-relay`（WebSocket 构造函数设不了请求头）。
//! - 新设备加入：主人在桌面签发一次性加入码 → 手机在 `/join` 提交申请 →
//!   桌面核对四位码并同意 → 手机取回凭证（只给一次）。
//! - 手机用的 PWA 不复制一份：非 `/relay/*` 与 `/ws` 的请求由 `http.request`
//!   帧转发给桌面网关，响应原样回给手机。中转不解析页面内容。
//! - TLS 交给前置的 Caddy/Nginx（Cindy 也用 Nginx）；本进程默认只监听明文端口。

mod credentials;
mod hub;
mod pairing;
mod store;

use std::{
    env,
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, Context, Result};
use axum::{
    body::Body,
    extract::{ws::WebSocketUpgrade, ConnectInfo, Path as AxumPath, Query, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use harness_core::wire::PROTOCOL_VERSION;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    hub::Hub,
    pairing::{Pairing, PollOutcome},
    store::Store,
};

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

struct AppState {
    hub: Arc<Hub>,
    join_page: &'static str,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JoinSubmit {
    code: String,
    device_id: String,
    device_name: String,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    app_version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PollQuery {
    token: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = parse_args()?;
    let store_path = options.data.join("store.json");
    let mut store = Store::open(store_path)?;
    let bootstrap_credential = if store.owner().is_none() {
        Some(hub::admit_owner(&mut store, "HIQ desktop", "macos").await?)
    } else {
        None
    };
    let relay_id = store.relay_id().to_string();
    let hub = Hub::new(store, Pairing::new(), options.public_url.clone());

    if let Some(credential) = bootstrap_credential {
        println!("──────────────────────────────────────────────────────────────");
        println!("这台中转还没有主人设备。把下面两条写进桌面的");
        println!("~/.hiq/gateway/config.json（只需要一次，凭证只显示这一次）：");
        println!();
        println!(
            "{{\"relay\": {{\"url\": \"{}\", \"credential\": \"{}\"}}}}",
            hub.public_base(None, None),
            credential
        );
        println!();
        println!("──────────────────────────────────────────────────────────────");
    }

    let state = Arc::new(AppState {
        hub: hub.clone(),
        join_page: include_str!("../web/join.html"),
    });
    let app = Router::new()
        .route("/relay/info", get(relay_info))
        .route("/join", get(join_page))
        .route("/relay/join", post(join_submit))
        .route("/relay/join/{request_id}", get(join_poll))
        .route("/ws", get(ws_upgrade))
        .route("/mobile-ws", get(ws_mobile_upgrade))
        .fallback(proxy)
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(options.listen).await?;
    let local = listener.local_addr()?;
    println!("HIQ relay {relay_id} listening on http://{local}");
    println!("public URL: {}", hub.public_base(None, None));
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

async fn relay_info(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Json<Value> {
    let base = state
        .hub
        .public_base(host_of(&headers), forwarded_proto(&headers));
    let relay_id = {
        let store = state.hub.store.read().await;
        store.relay_id().to_string()
    };
    Json(json!({
        "ok": true,
        "relayId": relay_id,
        "protocolVersion": PROTOCOL_VERSION,
        "publicUrl": base,
        "features": ["hiq-relay-v1"],
        "authScheme": "HiqRelay",
    }))
}

async fn join_page(State(state): State<Arc<AppState>>) -> Html<&'static str> {
    Html(state.join_page)
}

async fn join_submit(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<JoinSubmit>,
) -> Response {
    let source = client_source(&headers, peer);
    let now = now_millis();
    let result = {
        let mut pairing = state.hub.pairing.write().await;
        pairing.submit(
            &source,
            &body.code,
            &body.device_id,
            &body.device_name,
            body.platform,
            body.app_version,
            now,
        )
    };
    match result {
        Ok((request_id, poll_token, verify_code, expires_at)) => Json(json!({
            "ok": true,
            "requestId": request_id,
            "pollToken": poll_token,
            "verifyCode": verify_code,
            "expiresAt": expires_at,
        }))
        .into_response(),
        Err(error) => {
            let status = match error.code() {
                "BAD_REQUEST" => StatusCode::BAD_REQUEST,
                "FORBIDDEN" => StatusCode::FORBIDDEN,
                "RATE_LIMITED" => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::BAD_REQUEST,
            };
            (
                status,
                Json(json!({"ok": false, "code": error.code(), "error": error.message()})),
            )
                .into_response()
        }
    }
}

async fn join_poll(
    State(state): State<Arc<AppState>>,
    AxumPath(request_id): AxumPath<String>,
    Query(query): Query<PollQuery>,
) -> Response {
    let deadline = now_millis() + 25_000;
    loop {
        let now = now_millis();
        let outcome = {
            let mut pairing = state.hub.pairing.write().await;
            pairing.poll(&request_id, &query.token, now)
        };
        match outcome {
            PollOutcome::Pending => {
                if now >= deadline {
                    return Json(json!({"status": "pending"})).into_response();
                }
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            PollOutcome::Expired => {
                return Json(json!({"status": "expired"})).into_response();
            }
            PollOutcome::Rejected => {
                return Json(json!({"status": "rejected"})).into_response();
            }
            PollOutcome::Approved(admitted) => {
                let (credential, device) = {
                    let mut store = state.hub.store.write().await;
                    match hub::admit_member(&mut store, admitted).await {
                        Ok(value) => value,
                        Err(error) => {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({"status": "error", "error": error.to_string()})),
                            )
                                .into_response()
                        }
                    }
                };
                return Json(json!({
                    "status": "approved",
                    "credential": credential,
                    "deviceId": device.device_id,
                    "deviceName": device.display_name(),
                }))
                .into_response();
            }
        }
    }
}

/// 手机用的 PWA：请求转发给桌面网关，中转不解析页面。
async fn proxy(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path.starts_with("/relay/") || path.starts_with("/admin") {
        return (StatusCode::FORBIDDEN, "reserved path").into_response();
    }
    let Some(host) = state.hub.host_device_id().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, Html(OFFLINE_PAGE)).into_response();
    };

    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024 * 1024).await else {
        return (StatusCode::BAD_REQUEST, "body too large").into_response();
    };
    let mut headers = serde_json::Map::new();
    for (name, value) in parts.headers.iter() {
        if let Ok(value) = value.to_str() {
            headers.insert(name.as_str().to_string(), Value::String(value.to_string()));
        }
    }
    let target = match parts.uri.query() {
        Some(query) => format!("{}?{query}", parts.uri.path()),
        None => parts.uri.path().to_string(),
    };
    let args = json!({
        "method": parts.method.as_str(),
        "path": target,
        "headers": headers,
        "body": BASE64.encode(&bytes),
    });

    let timeout = std::time::Duration::from_secs(60);
    match state.hub.invoke(&host, "http.request", args, timeout).await {
        Ok(result) => {
            if std::env::var_os("HIQ_RELAY_DEBUG").is_some() {
                let status = result
                    .pointer("/value/status")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let bytes = result
                    .pointer("/value/body")
                    .and_then(Value::as_str)
                    .map(str::len)
                    .unwrap_or(0);
                eprintln!("[hiq-relay] proxy {path} -> status={status} body_b64={bytes}");
            }
            render_http_result(&result)
        }
        Err(error) => (StatusCode::BAD_GATEWAY, Html(offline_body(&error))).into_response(),
    }
}

fn render_http_result(result: &Value) -> Response {
    if result.get("ok").and_then(Value::as_bool) != Some(true) {
        let error = result
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("桌面网关返回错误");
        return (StatusCode::BAD_GATEWAY, Html(offline_body(error))).into_response();
    }
    let value = result.get("value").cloned().unwrap_or(Value::Null);
    let status = value.get("status").and_then(Value::as_u64).unwrap_or(200) as u16;
    let mut response = Response::new(Body::from(
        value
            .get("body")
            .and_then(Value::as_str)
            .map(|encoded| BASE64.decode(encoded).unwrap_or_default())
            .unwrap_or_default(),
    ));
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    if let Some(headers) = value.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            let (Ok(name), Some(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                value
                    .as_str()
                    .and_then(|value| HeaderValue::from_str(value).ok()),
            ) else {
                continue;
            };
            if is_hop_by_hop(&name) {
                continue;
            }
            response.headers_mut().insert(name, value);
        }
    }
    response
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

async fn ws_upgrade(
    State(state): State<Arc<AppState>>,
    ConnectInfo(_peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(credential) = credential_of(&headers) else {
        return (StatusCode::UNAUTHORIZED, "missing credential").into_response();
    };
    let Some(device) = state.hub.authenticate(&credential).await else {
        return (StatusCode::UNAUTHORIZED, "invalid credential").into_response();
    };
    let hub = state.hub.clone();
    ws.protocols(["hiq-relay"])
        .on_upgrade(move |socket| async move {
            hub.attach(socket, device).await;
        })
}

async fn ws_mobile_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(credential) = credential_of(&headers) else {
        return (StatusCode::UNAUTHORIZED, "missing credential").into_response();
    };
    let Some(device) = state.hub.authenticate(&credential).await else {
        return (StatusCode::UNAUTHORIZED, "invalid credential").into_response();
    };
    let hub = state.hub.clone();
    ws.protocols(["hiq-mobile"])
        .on_upgrade(move |socket| async move {
            hub.attach_mobile(socket, device).await;
        })
}

fn credential_of(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("HiqRelay "))
    {
        return Some(value.trim().to_string());
    }
    headers
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value
                .split(',')
                .map(str::trim)
                .find_map(|protocol| protocol.strip_prefix("hiq-relay."))
                .map(str::to_string)
        })
}

fn host_of(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
}

fn forwarded_proto(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
}

/// 配对来源：前置代理可信时取 `X-Forwarded-For` 的第一个地址，否则用 socket 地址。
fn client_source(headers: &HeaderMap, peer: SocketAddr) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| peer.ip().to_string())
}

struct Options {
    listen: SocketAddr,
    data: PathBuf,
    public_url: Option<String>,
}

fn parse_args() -> Result<Options> {
    let mut listen: SocketAddr = "0.0.0.0:8787".parse().expect("valid default");
    let mut data = default_data_dir();
    let mut public_url = env::var("HIQ_RELAY_PUBLIC_URL").ok();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => listen = args.next().context("--listen 缺值")?.parse()?,
            "--data" => data = PathBuf::from(args.next().context("--data 缺值")?),
            "--public-url" => public_url = Some(args.next().context("--public-url 缺值")?),
            "--help" | "-h" => {
                println!("hiq-relay [--listen 0.0.0.0:8787] [--data DIR] [--public-url https://relay.example.com]");
                std::process::exit(0);
            }
            other => return Err(anyhow!("未知参数：{other}")),
        }
    }
    Ok(Options {
        listen,
        data,
        public_url,
    })
}

fn default_data_dir() -> PathBuf {
    if let Ok(home) = env::var("HIQ_HOME") {
        return PathBuf::from(home).join("relay");
    }
    PathBuf::from(env::var("HOME").unwrap_or_else(|_| ".".into()))
        .join(".hiq")
        .join("relay")
}

const OFFLINE_PAGE: &str = r#"<!doctype html>
<html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>HIQ 中继</title>
<body style="font:16px/1.6 -apple-system,system-ui,sans-serif;margin:0;padding:32px;background:#0f1115;color:#e6e6e6">
<h1 style="font-size:20px">桌面端没有连上中继</h1>
<p>在 Mac 上打开 HIQ 的「能力 → 手机互联」，确认已连上这台中继，然后刷新。</p>
</body></html>"#;

fn offline_body(error: &str) -> String {
    format!(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<body style="font:16px/1.6 -apple-system,system-ui,sans-serif;padding:32px;background:#0f1115;color:#e6e6e6">
<h1 style="font-size:20px">转发失败</h1><p>{error}</p></body></html>"#
    )
}
