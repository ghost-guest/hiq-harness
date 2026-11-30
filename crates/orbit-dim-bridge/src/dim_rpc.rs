//! Minimal client for Dim's App Server RPC v4.
//!
//! The wire contract is taken from `dim-app-server`:
//! - framing and request/response envelopes: `crates/dim-app-server/src/transport.rs`
//! - hello and protocol version: `crates/dim-app-server/src/protocol.rs`
//! - the public Rust client's routing rules: `crates/dim-client/src/lib.rs`
//!
//! We keep this adapter on the wire rather than linking `dim-client`: Orbit is a
//! separate process tree and the bridge must stay a small, independently
//! packageable executable.

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

#[cfg(windows)]
use std::process::Stdio;

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot, Mutex},
};

#[cfg(unix)]
use tokio::net::UnixStream;

enum Reply {
    Ok(Value),
    Err(String),
}

pub enum Incoming {
    Notification(Value),
    Closed(String),
}

#[derive(Clone)]
pub struct DimClient {
    outgoing: mpsc::UnboundedSender<Value>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>,
    next_id: Arc<AtomicU64>,
    server_version: Arc<Mutex<Option<String>>>,
    timeout: Duration,
    #[cfg(windows)]
    _bridge: Arc<Mutex<tokio::process::Child>>,
}

impl DimClient {
    pub async fn connect(
        socket: &Path,
        client_name: &str,
        timeout: Duration,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Incoming>)> {
        #[cfg(unix)]
        let (read_half, mut write_half): (
            Box<dyn AsyncRead + Unpin + Send>,
            Box<dyn AsyncWrite + Unpin + Send>,
        ) = {
            let stream = UnixStream::connect(socket)
                .await
                .with_context(|| format!("connect Dim socket {}", socket.display()))?;
            let (read, write) = tokio::io::split(stream);
            (Box::new(read), Box::new(write))
        };

        #[cfg(windows)]
        let (read_half, mut write_half, bridge): (
            Box<dyn AsyncRead + Unpin + Send>,
            Box<dyn AsyncWrite + Unpin + Send>,
            tokio::process::Child,
        ) = {
            let mut command = tokio::process::Command::new(default_dim_bin()?);
            command
                .arg("app-server")
                .arg("--connect-pipe")
                .arg(socket)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            hiq_capabilities::hide_console(command.as_std_mut());
            let mut bridge = command
                .spawn()
                .with_context(|| format!("start Dim pipe bridge {}", socket.display()))?;
            let mut readiness = BufReader::new(
                bridge
                    .stderr
                    .take()
                    .ok_or_else(|| anyhow!("Dim pipe bridge has no stderr"))?,
            );
            let mut line = String::new();
            tokio::time::timeout(Duration::from_secs(5), readiness.read_line(&mut line))
                .await
                .map_err(|_| anyhow!("Dim pipe authentication timed out"))??;
            #[derive(serde::Deserialize)]
            struct Ready {
                status: String,
                code: Option<String>,
            }
            let ready: Ready = serde_json::from_str(line.trim())
                .map_err(|_| anyhow!("Dim pipe bridge returned an invalid readiness frame"))?;
            if ready.status != "ready" {
                return Err(anyhow!(
                    "Dim pipe authentication failed{}",
                    ready
                        .code
                        .map(|code| format!(" ({code})"))
                        .unwrap_or_default()
                ));
            }
            (
                Box::new(
                    bridge
                        .stdout
                        .take()
                        .ok_or_else(|| anyhow!("Dim pipe bridge has no stdout"))?,
                ),
                Box::new(
                    bridge
                        .stdin
                        .take()
                        .ok_or_else(|| anyhow!("Dim pipe bridge has no stdin"))?,
                ),
                bridge,
            )
        };
        let (outgoing, mut outgoing_rx) = mpsc::unbounded_channel::<Value>();
        let (incoming, incoming_rx) = mpsc::unbounded_channel::<Incoming>();
        let writer_incoming = incoming.clone();
        let pending = Arc::new(Mutex::new(HashMap::<u64, oneshot::Sender<Reply>>::new()));

        tokio::spawn(async move {
            while let Some(value) = outgoing_rx.recv().await {
                let Ok(mut line) = serde_json::to_string(&value) else {
                    continue;
                };
                line.push('\n');
                if let Err(error) = write_half.write_all(line.as_bytes()).await {
                    let _ = writer_incoming
                        .send(Incoming::Closed(format!("Dim write failed: {error}")));
                    break;
                }
            }
        });

        let reader_pending = pending.clone();
        let reader_incoming = incoming.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read_half).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let value: Value = match serde_json::from_str(&line) {
                            Ok(value) => value,
                            Err(_) => continue,
                        };
                        if let Some(id) = value.get("id").and_then(Value::as_u64) {
                            let sender = reader_pending.lock().await.remove(&id);
                            if let Some(sender) = sender {
                                let reply = if let Some(result) = value.get("result") {
                                    Reply::Ok(result.clone())
                                } else {
                                    Reply::Err(error_text(&value))
                                };
                                let _ = sender.send(reply);
                                continue;
                            }
                        }
                        if value.get("method").is_some() {
                            let _ = reader_incoming.send(Incoming::Notification(value));
                        }
                    }
                    Ok(None) => {
                        let _ = reader_incoming.send(Incoming::Closed(
                            "Dim App Server closed the connection".into(),
                        ));
                        break;
                    }
                    Err(error) => {
                        let _ = reader_incoming
                            .send(Incoming::Closed(format!("Dim read failed: {error}")));
                        break;
                    }
                }
            }
            let mut waiting = reader_pending.lock().await;
            for (_, sender) in waiting.drain() {
                let _ = sender.send(Reply::Err("Dim connection closed".into()));
            }
        });

        let client = Self {
            outgoing,
            pending,
            next_id: Arc::new(AtomicU64::new(1)),
            server_version: Arc::new(Mutex::new(None)),
            timeout,
            #[cfg(windows)]
            _bridge: Arc::new(Mutex::new(bridge)),
        };
        client.hello(client_name).await?;
        Ok((client, incoming_rx))
    }

    async fn hello(&self, client_name: &str) -> Result<()> {
        let hello = self
            .rpc(
                "hello",
                json!({
                    "protocolVersion": 4,
                    "clientKind": "other",
                    "clientName": client_name,
                }),
            )
            .await
            .context("Dim hello failed")?;
        let negotiated = hello
            .get("protocolVersion")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if negotiated != 4 {
            return Err(anyhow!(
                "Dim protocol mismatch: expected v4, daemon reported v{negotiated}"
            ));
        }
        if let Some(version) = hello.get("serverVersion").and_then(Value::as_str) {
            *self.server_version.lock().await = Some(version.to_string());
        }
        ensure_feature(&hello, "session.create")?;
        ensure_feature(&hello, "session.history")?;
        Ok(())
    }

    pub async fn server_version(&self) -> Option<String> {
        self.server_version.lock().await.clone()
    }

    pub async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if self.outgoing.send(request).is_err() {
            self.pending.lock().await.remove(&id);
            return Err(anyhow!("Dim connection is closed"));
        }
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(Reply::Ok(value))) => Ok(value),
            Ok(Ok(Reply::Err(error))) => Err(anyhow!(error)),
            Ok(Err(_)) => Err(anyhow!("Dim request {method} was cancelled")),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(anyhow!(
                    "Dim request {method} timed out after {}s",
                    self.timeout.as_secs()
                ))
            }
        }
    }
}

/// Locate the `dimcode` executable used by the authenticated Windows pipe
/// bridge. HIQ's packaged layout puts it beside the bridge under `bin/`.
#[cfg(windows)]
pub fn default_dim_bin() -> Result<std::path::PathBuf> {
    if let Some(bin) = std::env::var_os("HIQ_DIM_BIN").map(std::path::PathBuf::from) {
        if bin.is_file() {
            return Ok(bin);
        }
    }
    let executable = std::env::current_exe()?;
    let dir = executable
        .parent()
        .ok_or_else(|| anyhow!("HIQ executable has no parent directory"))?;
    let name = crate::executable_name("dimcode");
    for candidate in [
        dir.join(&name),
        dir.join("../Resources/bin").join(&name),
        dir.join("../../Resources/bin").join(&name),
    ] {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    let found = std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|directory| directory.join(&name))
                .find(|path| path.is_file())
        })
        .ok_or_else(|| anyhow!("dimcode.exe not found; set HIQ_DIM_BIN"))?;
    Ok(found)
}

/// Probe the endpoint without sending RPC bytes. On Windows each Dima client
/// is a freshly spawned `--connect-pipe` bridge (the upstream `dim-client`
/// contract); a failed bridge start means no daemon owns the pipe.
pub async fn endpoint_ready(endpoint: &Path) -> bool {
    #[cfg(unix)]
    {
        UnixStream::connect(endpoint).await.is_ok()
    }
    #[cfg(windows)]
    {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(endpoint)
            .is_ok()
    }
}

fn ensure_feature(hello: &Value, feature: &str) -> Result<()> {
    let offered = hello
        .get("features")
        .and_then(Value::as_array)
        .is_some_and(|features| features.iter().any(|value| value.as_str() == Some(feature)));
    if offered {
        Ok(())
    } else {
        Err(anyhow!("Dim daemon does not advertise {feature}"))
    }
}

fn error_text(value: &Value) -> String {
    let error = &value["error"];
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("Dim RPC failed");
    let code = error
        .get("code")
        .and_then(Value::as_i64)
        .map(|code| code.to_string())
        .or_else(|| {
            error
                .get("data")
                .and_then(|data| data.get("code"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    match code {
        Some(code) => format!("{message} ({code})"),
        None => message.to_string(),
    }
}
