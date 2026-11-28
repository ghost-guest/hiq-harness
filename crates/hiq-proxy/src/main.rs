//! `hiq-proxy` CLI。

use anyhow::{bail, Context, Result};
use clap::Parser;
use hiq_proxy::{PrimeMode, ProxyOptions};
use reqwest::Url;
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::TcpListener;

#[derive(Debug, Parser)]
#[command(
    name = "hiq-proxy",
    version,
    about = "本地 provider 代理：把 User-Agent 统一改写为 hiq/<version>"
)]
struct Args {
    /// 监听地址；`:0` 表示由系统分配空闲端口。
    #[arg(long, default_value = "127.0.0.1:0")]
    listen: String,

    /// provider 基地址，例如 `http://127.0.0.1:3425/v1`。
    #[arg(long)]
    upstream: String,

    /// 发送给上游的 User-Agent。
    #[arg(long, default_value_t = default_user_agent())]
    user_agent: String,

    /// 没有上游会话标识时补的 `x-session-affinity`；空字符串表示不补。
    ///
    /// Magpie 用这个头把同一会话钉在同一个 upstream deployment 上。
    /// 默认值 `hiq` 让 hiq 的所有请求共享一个稳定亲和键，避免在
    /// `deepseek-flash` / `deepseek-v4.1-flash-1017` 之间来回切换。
    #[arg(long, default_value = "hiq")]
    session_affinity: String,

    /// Cache priming: `auto` primes DeepSeek requests, `all` primes every
    /// chat/responses request, `off` forwards untouched.
    #[arg(long, default_value = "auto")]
    prime: String,

    /// Upper bound for one priming round trip.
    #[arg(long, default_value_t = 60)]
    prime_timeout_secs: u64,

    /// 启动后把实际监听地址写入该文件，供启动脚本读取。
    #[arg(long)]
    ready_file: Option<PathBuf>,

    /// 启动后写一份 JSON 状态（url/pid/version/upstream/prime），
    /// 供 bridge 判断复用还是替换旧进程。
    #[arg(long)]
    state_file: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let upstream = Url::parse(&args.upstream).with_context(|| {
        format!(
            "无法解析 upstream `{}`，需要完整 URL，例如 http://127.0.0.1:3425/v1",
            args.upstream
        )
    })?;
    if !matches!(upstream.scheme(), "http" | "https") {
        bail!("upstream 只支持 http/https，收到 `{}`", upstream.scheme());
    }
    if upstream.query().is_some() || upstream.fragment().is_some() {
        bail!("upstream 不能带 query 或 fragment");
    }

    let listener = TcpListener::bind(&args.listen)
        .await
        .with_context(|| format!("无法监听 {}", args.listen))?;
    let address = listener.local_addr().context("读取监听地址失败")?;
    let ready = format!("http://{address}");
    let prime = PrimeMode::parse(&args.prime)
        .with_context(|| format!("--prime 只能是 auto/all/off，收到 `{}`", args.prime))?;

    if let Some(path) = args.ready_file.as_deref() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建 ready-file 目录 {} 失败", parent.display()))?;
        }
        std::fs::write(path, format!("{ready}\n"))
            .with_context(|| format!("写 ready-file {} 失败", path.display()))?;
    }
    if let Some(path) = args.state_file.as_deref() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建 state-file 目录 {} 失败", parent.display()))?;
        }
        let state = serde_json::json!({
            "url": ready,
            "pid": std::process::id(),
            "version": env!("CARGO_PKG_VERSION"),
            "upstream": upstream.as_str(),
            "prime": prime.as_str(),
        });
        std::fs::write(path, serde_json::to_vec_pretty(&state)?)
            .with_context(|| format!("写 state-file {} 失败", path.display()))?;
    }

    let affinity = args.session_affinity.trim();
    let session_affinity = (!affinity.is_empty()).then(|| affinity.to_string());
    println!(
        "hiq-proxy listening on {ready} -> {} (User-Agent: {}, session-affinity: {}, prime: {})",
        upstream,
        args.user_agent,
        session_affinity.as_deref().unwrap_or("off"),
        prime.as_str()
    );
    hiq_proxy::serve_with_options(
        listener,
        upstream,
        args.user_agent,
        session_affinity,
        ProxyOptions {
            prime,
            prime_timeout: Duration::from_secs(args.prime_timeout_secs),
        },
    )
    .await
}

fn default_user_agent() -> String {
    format!("hiq/{}", env!("CARGO_PKG_VERSION"))
}
