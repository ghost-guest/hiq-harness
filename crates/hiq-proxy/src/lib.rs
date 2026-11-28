//! 本地 provider 反向代理，只做三件事：
//!
//! 1. 把出站 `User-Agent` 改写为 `hiq/<version>`，让 Magpie 等用量面板
//!    能识别成 hiq，而不是 codewhale 硬编码的 Mozilla；
//! 2. 给每个会话补一个稳定的 `x-session-affinity`，让中转层把同一会话钉在
//!    同一个 upstream deployment 上；
//! 3. 原样转发请求与响应，并保持 SSE/chunked 流式，不缓冲整段模型输出。
//!
//! 传输层来自成熟开源实现，不手写 HTTP 解析：
//! - `axum`（MIT）负责入站 HTTP 与流式响应 body；
//! - `reqwest`（MIT/Apache-2.0）负责出站 HTTP、连接池与 streaming bytes；
//! - 路径合并逻辑参考 `hyper-reverse-proxy` 的 base-path 处理思路
//!   <https://github.com/sozu-proxy/sozu>，这里简化为 provider 代理所需的最小集合。
//!
//! 为什么需要 affinity：DeepSeek 的前缀缓存按「同一模型 + 同一账号 + 同一
//! 字节前缀」匹配。实测（2026-11-22，Magpie `usage.jsonl`）同一个 hiq
//! 会话在 `xinxinyuntu` 的 `deepseek-v4.1-flash-1017` 与 `deepseek-flash`
//! 之间来回切，0% 命中的行全部落在切换后的请求上。Magpie 用
//! `x-session-affinity` 做粘性路由；带该头的三次受控请求稳定落在同一个
//! `served` deployment。
//!
//! 会话键不能是常量，否则 Magpie 会把所有 hiq 线程当成同一个会话，旧线程
//! 的粘性会污染新线程。引擎（D4 红线，不改源码）不发送 thread id，所以这里
//! 采用 LiteLLM `PromptCachingCache` 的做法：对稳定前缀做 SHA-256。
//! 前缀取 `model + 第一条 user 消息`，后续轮次只追加 assistant/tool 消息，
//! 前缀不变，键就不变；不同会话的首条消息不同，键也不同。
//! 参考：
//! - LiteLLM `litellm/router_utils/prompt_caching_cache.py`：canonical prefix
//!   → SHA-256 → deployment pin；
//! - Codex：`prompt_cache_key` 默认取 session id，并同时发 `session-id`；
//! - OpenCode：`x-session-affinity` / `prompt_cache_key` 取 session id。

use anyhow::{Context, Result};
use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use futures_util::StreamExt;
use reqwest::Url;
use serde_json::json;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::Instant;
use tokio::net::TcpListener;

const MAX_REQUEST_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone)]
struct ProxyState {
    upstream: Url,
    user_agent: HeaderValue,
    session_affinity: Option<HeaderValue>,
    client: reqwest::Client,
    requests: Arc<AtomicU64>,
}

/// 启动代理服务，返回实际监听地址。
///
/// `listen` 支持 `127.0.0.1:0`，由系统分配空闲端口；调用方可以从
/// ready-file 或 `local_addr()` 读取真实端口。
pub async fn serve(
    listener: TcpListener,
    upstream: Url,
    user_agent: impl Into<String>,
    session_affinity: Option<String>,
) -> Result<()> {
    let user_agent = HeaderValue::from_str(&user_agent.into())
        .context("user-agent 必须是合法的 HTTP header 值")?;
    let session_affinity = session_affinity
        .map(|value| {
            HeaderValue::from_str(&value).context("session-affinity 必须是合法的 HTTP header 值")
        })
        .transpose()?;
    let app = build_router(upstream, user_agent, session_affinity);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("hiq-proxy server 退出")
}

/// 构造可测试的 Router。
pub fn build_router(
    upstream: Url,
    user_agent: HeaderValue,
    session_affinity: Option<HeaderValue>,
) -> Router {
    let state = Arc::new(ProxyState {
        upstream,
        user_agent,
        session_affinity,
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .expect("reqwest client 配置固定，不应失败"),
        requests: Arc::new(AtomicU64::new(0)),
    });

    Router::new()
        .route("/__hiq/health", get(health))
        .fallback(proxy)
        .with_state(state)
}

async fn health(State(state): State<Arc<ProxyState>>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "service": "hiq-proxy",
        "version": env!("CARGO_PKG_VERSION"),
        "upstream": state.upstream.as_str(),
        "user_agent": state.user_agent.to_str().unwrap_or_default(),
        "session_affinity": state
            .session_affinity
            .as_ref()
            .and_then(|value| value.to_str().ok()),
        "requests": state.requests.load(Ordering::Relaxed),
    }))
}

async fn proxy(State(state): State<Arc<ProxyState>>, request: Request) -> Response {
    let id = state.requests.fetch_add(1, Ordering::Relaxed) + 1;
    let started = Instant::now();
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    match forward(state, request).await {
        Ok(response) => {
            // 访问日志是判断“引擎到底有没有走代理”的唯一证据。
            // 没有它时，Magpie 的最新行可能来自残留的旧引擎进程，会把
            // “端口被占用”误判成“UA 改写失效”。
            eprintln!(
                "[hiq-proxy] #{id} {method} {path} -> {} ({} ms)",
                response.status().as_u16(),
                started.elapsed().as_millis()
            );
            response
        }
        Err((status, message)) => {
            eprintln!(
                "[hiq-proxy] #{id} {method} {path} -> {} ({} ms): {message}",
                status.as_u16(),
                started.elapsed().as_millis()
            );
            (
                status,
                Json(json!({
                    "error": {
                        "message": message,
                        "type": "hiq_proxy_error",
                    }
                })),
            )
                .into_response()
        }
    }
}

async fn forward(
    state: Arc<ProxyState>,
    request: Request,
) -> Result<Response, (StatusCode, String)> {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, MAX_REQUEST_BODY).await.map_err(|error| {
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("请求体读取失败或超过 {MAX_REQUEST_BODY} 字节: {error}"),
        )
    })?;

    let target = upstream_url(&state.upstream, &parts.uri).map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            format!("无法构造上游 URL: {error:#}"),
        )
    })?;

    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in parts.headers.iter() {
        if is_hop_by_hop(name) || name == header::CONTENT_LENGTH || name == header::USER_AGENT {
            continue;
        }
        let name = reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes())
            .map_err(|error| (StatusCode::BAD_REQUEST, format!("非法请求头: {error}")))?;
        let value = reqwest::header::HeaderValue::from_bytes(value.as_bytes())
            .map_err(|error| (StatusCode::BAD_REQUEST, format!("非法请求头值: {error}")))?;
        headers.append(name, value);
    }
    headers.insert(
        reqwest::header::USER_AGENT,
        reqwest::header::HeaderValue::from_bytes(state.user_agent.as_bytes())
            .expect("已校验的 user-agent"),
    );
    if !parts
        .headers
        .contains_key(reqwest::header::HeaderName::from_static(
            "x-session-affinity",
        ))
    {
        let affinity = derive_session_affinity(&body, state.session_affinity.as_ref());
        inject_session_affinity(&mut headers, affinity.as_ref());
    }
    mirror_native_session_headers(&mut headers, &body);

    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())
        .map_err(|error| (StatusCode::BAD_REQUEST, format!("非法 HTTP 方法: {error}")))?;
    let response = state
        .client
        .request(method, target.clone())
        .headers(headers)
        .body(body)
        .send()
        .await
        .map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("上游 {target} 请求失败: {error}"),
            )
        })?;

    let status = StatusCode::from_u16(response.status().as_u16())
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("上游状态码非法: {error}")))?;
    let mut response_headers = HeaderMap::new();
    for (name, value) in response.headers().iter() {
        if is_hop_by_hop(name) || name == header::CONTENT_LENGTH {
            continue;
        }
        let name = HeaderName::from_bytes(name.as_str().as_bytes())
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("上游响应头非法: {error}")))?;
        let value = HeaderValue::from_bytes(value.as_bytes()).map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("上游响应头值非法: {error}"),
            )
        })?;
        response_headers.append(name, value);
    }

    let stream = response
        .bytes_stream()
        .map(|chunk| chunk.map_err(std::io::Error::other));
    let body = Body::from_stream(stream);
    Ok((status, response_headers, body).into_response())
}

/// 只在上游没有自带 affinity 时补默认值。OpenCode 一类已经会发
/// `x-session-affinity` 的 provider 必须保留它自己的会话标识。
fn inject_session_affinity(
    headers: &mut reqwest::header::HeaderMap,
    affinity: Option<&reqwest::header::HeaderValue>,
) {
    let Some(affinity) = affinity else {
        return;
    };
    headers
        .entry(reqwest::header::HeaderName::from_static(
            "x-session-affinity",
        ))
        .or_insert_with(|| affinity.clone());
}

/// Mirror an explicit `prompt_cache_key` into the native session headers.
///
/// The harness owns the key; the proxy never invents one. The ChatGPT
/// subscription backend places requests by `session_id`, while the body key
/// alone still missed 5 of 6 identical requests in Galley's probe. Other
/// OpenAI-compatible relays simply ignore the extra headers.
fn mirror_native_session_headers(headers: &mut reqwest::header::HeaderMap, body: &[u8]) {
    if std::env::var("HIQ_MIRROR_SESSION_HEADER").ok().as_deref() == Some("off") {
        return;
    }
    if headers.contains_key(reqwest::header::HeaderName::from_static("session_id"))
        || headers.contains_key(reqwest::header::HeaderName::from_static("session-id"))
    {
        return;
    }
    let Some(key) = explicit_prompt_cache_key(body) else {
        return;
    };
    let Ok(value) = reqwest::header::HeaderValue::from_str(&key) else {
        return;
    };
    headers.insert(
        reqwest::header::HeaderName::from_static("session_id"),
        value.clone(),
    );
    headers.insert(
        reqwest::header::HeaderName::from_static("session-id"),
        value,
    );
}

/// Only the fields whose meaning is exactly "this request belongs to this
/// cache/session". Metadata ids are deliberately excluded here: mirroring a
/// display or conversation id into `session_id` would silently change
/// provider-side placement.
fn explicit_prompt_cache_key(body: &[u8]) -> Option<String> {
    let value = serde_json::from_slice::<Value>(body).ok()?;
    for key in ["prompt_cache_key", "promptCacheKey"] {
        if let Some(key) = value.get(key).and_then(Value::as_str) {
            let key = key.trim();
            if !key.is_empty() {
                return Some(key.chars().take(MAX_SESSION_KEY_CHARS).collect());
            }
        }
    }
    None
}

/// 从一个模型请求体里生成会话键。
///
/// 优先级：
/// 1. 客户端已经给了 `prompt_cache_key` 或 `metadata.session_id/thread_id`，
///    直接用它（Codex / OpenCode 的成熟做法）；
/// 2. 否则对 `model + 第一条 user 消息` 做 SHA-256（LiteLLM 的前缀 pin 思路）；
/// 3. 无法识别请求体时退回固定前缀，保证不会因为解析失败而拒绝请求。
fn derive_session_affinity(
    body: &[u8],
    prefix: Option<&reqwest::header::HeaderValue>,
) -> Option<reqwest::header::HeaderValue> {
    let prefix = prefix?;
    let prefix = prefix.to_str().ok()?.trim();
    if prefix.is_empty() {
        return None;
    }
    if body.is_empty() {
        return reqwest::header::HeaderValue::from_str(prefix).ok();
    }
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return reqwest::header::HeaderValue::from_str(prefix).ok();
    };

    if let Some(explicit) = explicit_session_key(&value) {
        return affinity_value(prefix, explicit);
    }

    let Some(anchor) = first_user_anchor(&value) else {
        return reqwest::header::HeaderValue::from_str(prefix).ok();
    };
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();

    let mut hasher = Sha256::new();
    hasher.update(b"hiq-session-v1\0");
    hasher.update(model.as_bytes());
    hasher.update(b"\0");
    if let Ok(anchor) = serde_json::to_vec(&anchor) {
        hasher.update(anchor);
    }
    let digest = hex(&hasher.finalize());
    affinity_value(prefix, &digest)
}

/// 显式会话标识：这些字段的含义就是“同一会话”，不需要再猜。
fn explicit_session_key(value: &Value) -> Option<&str> {
    for key in [
        "prompt_cache_key",
        "promptCacheKey",
        "session_id",
        "sessionId",
        "thread_id",
        "threadId",
    ] {
        if let Some(key) = value.get(key).and_then(Value::as_str) {
            if !key.trim().is_empty() {
                return Some(key.trim());
            }
        }
    }
    let metadata = value.get("metadata")?;
    for key in [
        "session_id",
        "sessionId",
        "thread_id",
        "threadId",
        "conversation_id",
        "conversationId",
    ] {
        if let Some(key) = metadata.get(key).and_then(Value::as_str) {
            if !key.trim().is_empty() {
                return Some(key.trim());
            }
        }
    }
    None
}

fn affinity_value(prefix: &str, key: &str) -> Option<reqwest::header::HeaderValue> {
    let raw = if key.starts_with(prefix) {
        key.to_string()
    } else {
        format!("{prefix}-{key}")
    };
    // OpenAI's `prompt_cache_key` is capped at 64 characters; native session
    // headers inherit the same practical limit. Truncating the derived form
    // keeps the value valid without changing it between turns (the digest is
    // fixed length, so truncation is deterministic).
    let raw: String = raw.chars().take(MAX_SESSION_KEY_CHARS).collect();
    reqwest::header::HeaderValue::from_str(&raw).ok()
}

const MAX_SESSION_KEY_CHARS: usize = 64;

/// 取第一条 user 消息。它属于会话的稳定前缀：后续轮次只在它后面追加，
/// 不会改写它；因此同一会话每轮算出的摘要相同。
fn first_user_anchor(value: &Value) -> Option<Value> {
    if let Some(messages) = value.get("messages").and_then(Value::as_array) {
        if let Some(message) = messages
            .iter()
            .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        {
            return Some(message.clone());
        }
    }

    if let Some(input) = value.get("input") {
        if let Some(text) = input.as_str() {
            if !text.is_empty() {
                return Some(Value::String(text.to_string()));
            }
        }
        if let Some(items) = input.as_array() {
            if let Some(text) = items
                .iter()
                .find(|item| item.get("role").and_then(Value::as_str) == Some("user"))
                .or_else(|| {
                    items
                        .iter()
                        .find(|item| item.get("type").and_then(Value::as_str) == Some("input_text"))
                })
                .and_then(input_item_text)
            {
                return Some(Value::String(text));
            }
        }
    }

    if let Some(prompt) = value.get("prompt").and_then(Value::as_str) {
        if !prompt.is_empty() {
            return Some(Value::String(prompt.to_string()));
        }
    }
    None
}

/// Responses API 的 `input` 有两种等价写法：字符串，或
/// `[{type:"input_text", text:"…"}]`。两者必须产出同一个会话摘要，
/// 否则同一线程在两种协议间切换就会换 affinity。
fn input_item_text(item: &Value) -> Option<String> {
    if let Some(text) = item.as_str() {
        return (!text.is_empty()).then(|| text.to_string());
    }
    if let Some(text) = item.get("text").and_then(Value::as_str) {
        return (!text.is_empty()).then(|| text.to_string());
    }
    let content = item.get("content")?;
    if let Some(text) = content.as_str() {
        return (!text.is_empty()).then(|| text.to_string());
    }
    content.as_array()?.iter().find_map(|part| {
        let text = part.get("text").and_then(Value::as_str)?;
        (!text.is_empty()).then(|| text.to_string())
    })
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

/// 把上游 base path 与入站 path 合并，避免 `/v1` 被拼成 `/v1/v1`。
///
/// 例：
/// - base `/v1` + request `/v1/chat/completions` -> `/v1/chat/completions`
/// - base `/api/v1` + request `/v1/models` -> `/api/v1/models`
/// - base `/v1` + request `/chat/completions` -> `/v1/chat/completions`
pub fn merge_upstream_path(base_path: &str, request_path: &str) -> String {
    let base = base_path.trim_end_matches('/').trim_start_matches('/');
    let request = request_path.trim_start_matches('/');
    if base.is_empty() {
        return format!("/{request}");
    }
    if request == base || request.starts_with(&format!("{base}/")) {
        return format!("/{request}");
    }

    let base_segments: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    let request_segments: Vec<&str> = request.split('/').filter(|s| !s.is_empty()).collect();
    let max_overlap = base_segments.len().min(request_segments.len());
    let overlap = (1..=max_overlap)
        .rev()
        .find(|n| base_segments[base_segments.len() - n..] == request_segments[..*n])
        .unwrap_or(0);

    let mut merged = base_segments;
    merged.extend_from_slice(&request_segments[overlap..]);
    format!("/{}", merged.join("/"))
}

fn upstream_url(upstream: &Url, uri: &axum::http::Uri) -> Result<Url> {
    let mut target = upstream.clone();
    target.set_path(&merge_upstream_path(upstream.path(), uri.path()));
    target.set_query(uri.query());
    target.set_fragment(None);
    Ok(target)
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "host"
    )
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("install ctrl-c handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    use super::{
        derive_session_affinity, first_user_anchor, inject_session_affinity, merge_upstream_path,
        mirror_native_session_headers, MAX_SESSION_KEY_CHARS,
    };
    use reqwest::header::{HeaderMap, HeaderValue};
    use serde_json::json;

    #[test]
    fn merge_path_does_not_double_version_prefix() {
        assert_eq!(
            merge_upstream_path("/v1", "/v1/chat/completions"),
            "/v1/chat/completions"
        );
    }

    #[test]
    fn merge_path_adds_missing_version_prefix() {
        assert_eq!(
            merge_upstream_path("/v1", "/chat/completions"),
            "/v1/chat/completions"
        );
    }

    #[test]
    fn merge_path_handles_nested_base() {
        assert_eq!(
            merge_upstream_path("/api/v1", "/v1/models"),
            "/api/v1/models"
        );
    }

    #[test]
    fn merge_path_keeps_unrelated_request_path() {
        assert_eq!(merge_upstream_path("/v1", "/health"), "/v1/health");
    }

    #[test]
    fn affinity_is_added_when_the_engine_did_not_send_one() {
        let mut headers = HeaderMap::new();
        inject_session_affinity(&mut headers, Some(&HeaderValue::from_static("hiq")));
        assert_eq!(
            headers
                .get("x-session-affinity")
                .and_then(|value| value.to_str().ok()),
            Some("hiq")
        );
    }

    #[test]
    fn affinity_never_overwrites_the_provider_session() {
        let mut headers = HeaderMap::new();
        headers.insert("x-session-affinity", HeaderValue::from_static("ses_user"));
        inject_session_affinity(&mut headers, Some(&HeaderValue::from_static("hiq")));
        assert_eq!(
            headers
                .get("x-session-affinity")
                .and_then(|value| value.to_str().ok()),
            Some("ses_user"),
            "a provider-specific session id must win over the proxy default"
        );
    }

    fn affinity(body: serde_json::Value) -> String {
        let body = serde_json::to_vec(&body).unwrap();
        derive_session_affinity(&body, Some(&HeaderValue::from_static("hiq")))
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn same_conversation_keeps_the_same_affinity_as_history_grows() {
        let first = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "messages": [
                {"role": "user", "content": "修复登录接口"},
                {"role": "assistant", "content": "先看代码"}
            ]
        }));
        let second = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "messages": [
                {"role": "user", "content": "修复登录接口"},
                {"role": "assistant", "content": "先看代码"},
                {"role": "tool", "content": "src/auth.rs"},
                {"role": "user", "content": "继续"}
            ]
        }));
        assert_eq!(first, second);
        assert!(first.starts_with("hiq-"));
    }

    #[test]
    fn different_first_user_message_gets_a_different_affinity() {
        let a = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "messages": [{"role": "user", "content": "修复登录接口"}]
        }));
        let b = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "messages": [{"role": "user", "content": "修复支付接口"}]
        }));
        assert_ne!(a, b);
    }

    #[test]
    fn explicit_prompt_cache_key_wins_over_prefix_hash() {
        let key = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "prompt_cache_key": "ses_explicit_123",
            "messages": [{"role": "user", "content": "同一句话"}]
        }));
        assert_eq!(key, "hiq-ses_explicit_123");
    }

    #[test]
    fn derived_affinity_never_exceeds_the_provider_key_limit() {
        let long = "x".repeat(200);
        let key = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "prompt_cache_key": long,
            "messages": [{"role": "user", "content": "同一句话"}]
        }));
        assert_eq!(key.chars().count(), MAX_SESSION_KEY_CHARS);
    }

    #[test]
    fn native_session_headers_mirror_only_an_explicit_body_key() {
        let mut headers = HeaderMap::new();
        mirror_native_session_headers(
            &mut headers,
            br#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert!(headers.get("session_id").is_none());

        mirror_native_session_headers(
            &mut headers,
            br#"{"model":"m","prompt_cache_key":"hiq-abc","messages":[]}"#,
        );
        assert_eq!(
            headers.get("session_id").and_then(|v| v.to_str().ok()),
            Some("hiq-abc")
        );
        assert_eq!(
            headers.get("session-id").and_then(|v| v.to_str().ok()),
            Some("hiq-abc")
        );
    }

    #[test]
    fn explicit_metadata_thread_id_wins_over_prefix_hash() {
        let key = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "metadata": {"thread_id": "thr_explicit_456"},
            "messages": [{"role": "user", "content": "同一句话"}]
        }));
        assert_eq!(key, "hiq-thr_explicit_456");
    }

    #[test]
    fn malformed_json_falls_back_without_rejecting_the_request() {
        let affinity =
            derive_session_affinity(br#"{"messages":"#, Some(&HeaderValue::from_static("hiq")))
                .unwrap();
        assert_eq!(affinity, HeaderValue::from_static("hiq"));
    }

    #[test]
    fn empty_body_falls_back_without_rejecting_the_request() {
        let affinity =
            derive_session_affinity(b"", Some(&HeaderValue::from_static("hiq"))).unwrap();
        assert_eq!(affinity, HeaderValue::from_static("hiq"));
    }

    #[test]
    fn responses_input_uses_the_same_prefix_rule() {
        let a = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "input": "修复登录接口"
        }));
        let b = affinity(json!({
            "model": "deepseek-v4.1-flash",
            "input": [{"type": "input_text", "text": "修复登录接口"}]
        }));
        assert_eq!(a, b);
    }

    #[test]
    fn first_user_anchor_ignores_earlier_system_and_assistant_messages() {
        let value = json!({
            "messages": [
                {"role": "system", "content": "system"},
                {"role": "assistant", "content": "old"},
                {"role": "user", "content": "the anchor"},
                {"role": "user", "content": "later"}
            ]
        });
        assert_eq!(
            first_user_anchor(&value),
            Some(json!({"role": "user", "content": "the anchor"}))
        );
    }
}
