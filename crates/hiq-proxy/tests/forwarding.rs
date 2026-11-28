use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{any, post},
    Router,
};
use futures_util::StreamExt;
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::mpsc};

#[derive(Clone)]
struct Capture {
    tx: Arc<tokio::sync::Mutex<mpsc::UnboundedSender<String>>>,
}

async fn echo(State(capture): State<Capture>, headers: HeaderMap, body: String) -> String {
    let ua = headers
        .get("user-agent")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let _ = capture.tx.lock().await.send(format!("{ua}\n{body}"));
    format!("ua={ua};body={body}")
}

async fn sse() -> axum::response::Response {
    let upstream = futures_util::stream::unfold(0, |step| async move {
        if step >= 3 {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        Some((
            Ok::<_, std::io::Error>(format!("data: chunk-{step}\n\n")),
            step + 1,
        ))
    });
    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(upstream))
        .unwrap()
}

async fn echo_affinity(headers: HeaderMap) -> String {
    headers
        .get("x-session-affinity")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("none")
        .to_string()
}

async fn spawn_upstream() -> (String, mpsc::UnboundedReceiver<String>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let app = Router::new()
        .route("/v1/chat/completions", post(echo))
        .route("/v1/sse", any(sse))
        .route("/v1/affinity", any(echo_affinity))
        .with_state(Capture {
            tx: Arc::new(tokio::sync::Mutex::new(tx)),
        });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/v1"), rx)
}

async fn spawn_proxy_with_affinity(
    upstream: &str,
    user_agent: &str,
    affinity: Option<&str>,
) -> String {
    let upstream = reqwest::Url::parse(upstream).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = hiq_proxy::build_router(
        upstream,
        reqwest::header::HeaderValue::from_str(user_agent).unwrap(),
        affinity.map(|value| reqwest::header::HeaderValue::from_str(value).unwrap()),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

async fn spawn_proxy(upstream: &str, user_agent: &str) -> String {
    spawn_proxy_with_affinity(upstream, user_agent, Some("hiq-test")).await
}

async fn spawn_proxy_with_prime(upstream: &str, user_agent: &str) -> String {
    let upstream = reqwest::Url::parse(upstream).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = hiq_proxy::build_router_with_options(
        upstream,
        reqwest::header::HeaderValue::from_str(user_agent).unwrap(),
        Some(reqwest::header::HeaderValue::from_static("hiq-test")),
        hiq_proxy::ProxyOptions {
            prime: hiq_proxy::PrimeMode::All,
            prime_timeout: Duration::from_secs(5),
        },
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn rewrites_user_agent_and_forwards_body() {
    let (upstream, mut captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let client = reqwest::Client::new();
    let body = client
        .post(format!("{proxy}/v1/chat/completions"))
        .header("user-agent", "Mozilla/5.0 codewhale")
        .body(r#"{"model":"x"}"#)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, r#"ua=hiq/test-version;body={"model":"x"}"#);
    assert_eq!(
        captured.recv().await.unwrap(),
        "hiq/test-version\n{\"model\":\"x\"}"
    );
}

#[tokio::test]
async fn primes_the_same_prefix_before_the_real_request() {
    let (upstream, mut captured) = spawn_upstream().await;
    let proxy = spawn_proxy_with_prime(&upstream, "hiq/test-version").await;
    let client = reqwest::Client::new();
    let response = client
        .post(format!("{proxy}/v1/chat/completions"))
        .body(
            r#"{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"hi"}],"tools":[{"type":"function","function":{"name":"echo"}}],"stream":true,"max_tokens":64}"#,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let warm = captured.recv().await.unwrap();
    // Same agent as the real request: the upstream cache is keyed by UA.
    assert!(warm.starts_with("hiq/test-version\n"));
    assert!(warm.contains(r#""max_tokens":1"#));
    assert!(warm.contains(r#""stream":true"#));
    let real = captured.recv().await.unwrap();
    assert!(real.starts_with("hiq/test-version\n"));
    assert!(real.contains(r#""max_tokens":64"#));
    assert!(real.contains(r#""stream":true"#));
}

#[tokio::test]
async fn keeps_sse_streaming() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let response = reqwest::Client::new()
        .get(format!("{proxy}/v1/sse"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.bytes_stream();
    let first = tokio::time::timeout(Duration::from_millis(200), stream.next())
        .await
        .expect("首块必须在上游结束前到达，证明没有被整段缓冲")
        .unwrap()
        .unwrap();
    assert!(!first.is_empty());
}

#[tokio::test]
async fn adds_the_default_session_affinity() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let body = reqwest::Client::new()
        .get(format!("{proxy}/v1/affinity"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "hiq-test");
}

#[tokio::test]
async fn an_incoming_session_affinity_wins() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let body = reqwest::Client::new()
        .get(format!("{proxy}/v1/affinity"))
        .header("x-session-affinity", "ses_provider")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "ses_provider");
}

#[tokio::test]
async fn derives_stable_affinity_from_the_same_first_user_message() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let client = reqwest::Client::new();
    let first = client
        .post(format!("{proxy}/v1/affinity"))
        .body(
            r#"{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"修复登录接口"}]}"#,
        )
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let second = client
        .post(format!("{proxy}/v1/affinity"))
        .body(
            r#"{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"修复登录接口"},{"role":"assistant","content":"先看代码"},{"role":"user","content":"继续"}]}"#,
        )
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(first, second);
    assert!(first.starts_with("hiq-test-"));
}

#[tokio::test]
async fn different_first_user_messages_get_different_affinity() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let client = reqwest::Client::new();
    let a = client
        .post(format!("{proxy}/v1/affinity"))
        .body(r#"{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"修复登录接口"}]}"#)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let b = client
        .post(format!("{proxy}/v1/affinity"))
        .body(r#"{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"修复支付接口"}]}"#)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_ne!(a, b);
}

#[tokio::test]
async fn an_incoming_affinity_still_wins_over_a_derived_one() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let body = reqwest::Client::new()
        .post(format!("{proxy}/v1/affinity"))
        .header("x-session-affinity", "ses_provider")
        .body(r#"{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"修复登录接口"}]}"#)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "ses_provider");
}

#[tokio::test]
async fn health_does_not_hit_upstream() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let response = reqwest::Client::new()
        .get(format!("{proxy}/__hiq/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["service"], "hiq-proxy");
    assert_eq!(body["requests"], 0);
}

#[tokio::test]
async fn health_counts_proxied_requests() {
    let (upstream, _captured) = spawn_upstream().await;
    let proxy = spawn_proxy(&upstream, "hiq/test-version").await;
    let client = reqwest::Client::new();
    client
        .post(format!("{proxy}/v1/chat/completions"))
        .body("{}")
        .send()
        .await
        .unwrap();
    let text = reqwest::Client::new()
        .get(format!("{proxy}/__hiq/health"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["requests"], 1);
}
