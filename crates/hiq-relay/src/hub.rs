//! WebSocket 中转：只理解连接层帧与路由头，隧道层 payload 原样转发。
//!
//! 与 `makecindy/cindy` `packages/device-link-relay/src/hub.ts` 对齐的要点：
//! - `hello` 必须是第一帧，`deviceId` 来自凭证绑定，不采信客户端自报；
//! - 转发时覆写 `src`；目标不在线回 `DEVICE_OFFLINE`，目标关了「允许被控」回 `REMOTE_DISABLED`；
//! - 单帧超 2 MiB 回 `PAYLOAD_TOO_LARGE` 但不断连；协议版本不符用 4400 关闭；
//! - 同一设备新连接顶替旧连接（4409），设备被移除用 4410，积压过多用 1013；
//! - `hello-ack` 不声明额外能力，跨账号帧直接 `BAD_REQUEST`。
//!
//! 与 Cindy 的差别只有一处：中转自己也是可寻址的目标（`dst = "@relay"`），
//! 主人设备用 `invoke` 帧做加入码签发、批准、设备管理，省掉一条 REST 通道。

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use axum::extract::ws::{Message, Utf8Bytes, WebSocket};
use futures::{SinkExt, StreamExt};
use harness_core::wire::{
    Envelope, EnvelopeKind, HelloAckPayload, HelloPayload, Presence, PROTOCOL_VERSION,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, RwLock};

use crate::{
    credentials::{constant_time_eq, create_secret, hash_secret},
    pairing::{AdmittedRequest, Pairing},
    store::{DeviceRole, Store, StoredDevice},
};

pub const CLOSE_VERSION_MISMATCH: u16 = 4400;
pub const CLOSE_HELLO_REQUIRED: u16 = 4401;
pub const CLOSE_REPLACED: u16 = 4409;
pub const CLOSE_DEVICE_REMOVED: u16 = 4410;
pub const CLOSE_TOO_MANY_CONNECTIONS: u16 = 4429;

/// 中转自身的目标 id：主人设备向它发 `invoke` 做管理操作。
pub const RELAY_DST: &str = "@relay";
/// `push` 帧的广播目标：发给所有在线手机。
pub const BROADCAST_DST: &str = "*";

const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_CONNECTIONS: usize = 256;
const OUTBOX_CAPACITY: usize = 512;

#[derive(Clone)]
struct Conn {
    device_id: String,
    role: DeviceRole,
    outbox: mpsc::Sender<Message>,
    remote_control: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
}

struct MobileLink {
    host_device_id: String,
    outbox: mpsc::Sender<Message>,
}

pub struct Hub {
    pub store: RwLock<Store>,
    pub pairing: RwLock<Pairing>,
    active: Mutex<HashMap<String, Conn>>,
    mobile_links: Mutex<HashMap<String, MobileLink>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    pub public_url: Option<String>,
    max_frame_bytes: usize,
}

impl Hub {
    pub fn new(store: Store, pairing: Pairing, public_url: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            store: RwLock::new(store),
            pairing: RwLock::new(pairing),
            active: Mutex::new(HashMap::new()),
            mobile_links: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            public_url,
            max_frame_bytes: harness_core::wire::MAX_FRAME_BYTES,
        })
    }

    pub fn is_online(&self, device_id: &str) -> bool {
        self.active
            .lock()
            .expect("active poisoned")
            .contains_key(device_id)
    }

    pub async fn host_device_id(&self) -> Option<String> {
        let device_id = {
            let store = self.store.read().await;
            store.owner().map(|device| device.device_id.clone())
        }?;
        self.is_online(&device_id).then_some(device_id)
    }

    /// 用凭证换设备。凭证只存哈希，比较走常数时间。
    pub async fn authenticate(&self, credential: &str) -> Option<StoredDevice> {
        if credential.is_empty() {
            return None;
        }
        let hash = hash_secret(credential);
        let store = self.store.read().await;
        store
            .devices()
            .iter()
            .find(|device| constant_time_eq(&device.credential_sha256, &hash))
            .cloned()
    }

    pub fn public_base(&self, request_host: Option<&str>, forwarded_proto: Option<&str>) -> String {
        if let Some(url) = &self.public_url {
            return url.trim_end_matches('/').to_string();
        }
        let scheme = forwarded_proto.unwrap_or("https");
        let host = request_host.unwrap_or("localhost");
        format!("{scheme}://{host}")
    }

    pub async fn create_join_code(&self, base: &str) -> Result<Value, String> {
        let (code, expires_at) = {
            let mut pairing = self.pairing.write().await;
            pairing
                .create_join_code(crate::now_millis())
                .map_err(|error| format!("{}: {}", error.code(), error.message()))?
        };
        Ok(json!({
            "code": code,
            "expiresAt": expires_at,
            "joinUrl": format!("{base}/join?code={code}"),
        }))
    }

    pub async fn pending_requests(&self) -> Vec<Value> {
        let mut pairing = self.pairing.write().await;
        pairing.pending(crate::now_millis())
    }

    pub async fn decide(&self, request_id: &str, approve: bool) -> Result<Value, String> {
        let now = crate::now_millis();
        {
            let mut pairing = self.pairing.write().await;
            pairing
                .decide(request_id, approve, now)
                .map_err(|error| format!("{}: {}", error.code(), error.message()))?;
        }
        Ok(json!({ "requestId": request_id, "approve": approve }))
    }

    pub async fn device_views(&self) -> Vec<Value> {
        let store = self.store.read().await;
        let active = self.active.lock().expect("active poisoned");
        store
            .devices()
            .iter()
            .map(|device| {
                let conn = active.get(&device.device_id);
                device.view(
                    conn.is_some(),
                    conn.map(|conn| conn.remote_control.load(Ordering::Relaxed))
                        .unwrap_or(false),
                    conn.map(|conn| conn.busy.load(Ordering::Relaxed))
                        .unwrap_or(false),
                )
            })
            .collect()
    }

    /// 移除设备：断开它的连接，之后它的凭证失效。
    pub async fn revoke(&self, device_id: &str) -> Result<Value, String> {
        if device_id.is_empty() {
            return Err("BAD_REQUEST: 缺少设备 id".into());
        }
        let removed = {
            let mut store = self.store.write().await;
            if store.get(device_id).map(|device| device.role) == Some(DeviceRole::Owner) {
                return Err("FORBIDDEN: 不能移除主人设备".into());
            }
            store
                .remove(device_id)
                .map_err(|error| format!("INTERNAL: {error}"))?
        };
        let Some(device) = removed else {
            return Err("NOT_FOUND: 没有这台设备".into());
        };
        let conn = self
            .active
            .lock()
            .expect("active poisoned")
            .remove(device_id);
        if let Some(conn) = conn {
            close_conn(&conn, CLOSE_DEVICE_REMOVED, "device removed").await;
        }
        let presence = Presence {
            device_id: device.device_id.clone(),
            device_name: device.display_name(),
            platform: device.platform,
            remote_control_enabled: false,
            busy: false,
            last_seen: crate::now_millis(),
        };
        self.broadcast_presence(&presence).await;
        Ok(json!({ "revoked": device_id }))
    }

    /// 向某台设备发一帧；不在线或积压过多返回 false。
    fn send(&self, device_id: &str, frame: &Envelope) -> bool {
        let Ok(text) = frame.encode() else {
            return false;
        };
        let active = self.active.lock().expect("active poisoned");
        let Some(conn) = active.get(device_id) else {
            return false;
        };
        conn.outbox
            .try_send(Message::Text(Utf8Bytes::from(text)))
            .is_ok()
    }

    /// 以中转身份向一台设备发起 invoke，并等它的 invoke-result。
    pub async fn invoke(
        &self,
        device_id: &str,
        channel: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .expect("pending poisoned")
            .insert(id.clone(), tx);
        let frame = Envelope::new(EnvelopeKind::Invoke)
            .with_id(id.clone())
            .with_dst(device_id)
            .with_payload(json!({ "channel": channel, "args": args }));
        if !self.send(device_id, &frame) {
            self.pending.lock().expect("pending poisoned").remove(&id);
            return Err("DEVICE_OFFLINE: 目标设备不在线".into());
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => Err("INTERNAL: 调用通道已关闭".into()),
            Err(_) => {
                self.pending.lock().expect("pending poisoned").remove(&id);
                Err("INTERNAL: 设备响应超时".into())
            }
        }
    }

    fn complete_pending(&self, id: &str, value: Value) {
        let sender = self.pending.lock().expect("pending poisoned").remove(id);
        if let Some(sender) = sender {
            let _ = sender.send(value);
        }
    }

    async fn presence_of(&self, device_id: &str) -> Presence {
        let store = self.store.read().await;
        let active = self.active.lock().expect("active poisoned");
        let conn = active.get(device_id);
        let device = store.get(device_id);
        Presence {
            device_id: device_id.to_string(),
            device_name: device
                .map(|device| device.display_name())
                .unwrap_or_default(),
            platform: device
                .map(|device| device.platform.clone())
                .unwrap_or_default(),
            remote_control_enabled: conn
                .map(|conn| conn.remote_control.load(Ordering::Relaxed))
                .unwrap_or(false),
            busy: conn
                .map(|conn| conn.busy.load(Ordering::Relaxed))
                .unwrap_or(false),
            last_seen: crate::now_millis(),
        }
    }

    async fn broadcast_presence(&self, presence: &Presence) {
        let frame = Envelope::new(EnvelopeKind::PresenceChanged)
            .with_payload(serde_json::to_value(presence).unwrap_or(Value::Null));
        let targets: Vec<String> = {
            let active = self.active.lock().expect("active poisoned");
            active.keys().cloned().collect()
        };
        for device_id in targets {
            self.send(&device_id, &frame);
        }
    }

    /// 接管一条已通过凭证认证的 WebSocket。
    pub async fn attach(self: &Arc<Self>, socket: WebSocket, device: StoredDevice) {
        let device_id = device.device_id.clone();
        let role = device.role;
        if self.active.lock().expect("active poisoned").len() >= MAX_CONNECTIONS {
            close_socket(socket, CLOSE_TOO_MANY_CONNECTIONS, "too many connections").await;
            return;
        }

        let (mut sink, mut stream) = socket.split();
        let (outbox, mut outbox_rx) = mpsc::channel::<Message>(OUTBOX_CAPACITY);
        let writer = tokio::spawn(async move {
            while let Some(message) = outbox_rx.recv().await {
                if sink.send(message).await.is_err() {
                    break;
                }
            }
        });

        // hello 必须是第一帧。
        let hello = tokio::time::timeout(HELLO_TIMEOUT, stream.next()).await;
        let hello_frame = match hello {
            Ok(Some(Ok(Message::Text(text)))) => Envelope::decode(&text).ok(),
            _ => None,
        };
        let Some(hello_frame) = hello_frame.filter(|frame| frame.kind == EnvelopeKind::Hello)
        else {
            let _ = outbox
                .send(close_message(CLOSE_HELLO_REQUIRED, "hello required"))
                .await;
            drop(outbox);
            let _ = writer.await;
            return;
        };
        let Ok(hello_payload) = serde_json::from_value::<HelloPayload>(
            hello_frame.payload.clone().unwrap_or(Value::Null),
        ) else {
            let _ = outbox
                .send(close_message(CLOSE_VERSION_MISMATCH, "invalid hello"))
                .await;
            drop(outbox);
            let _ = writer.await;
            return;
        };

        let remote_control = Arc::new(AtomicBool::new(hello_payload.remote_control_enabled));
        let busy = Arc::new(AtomicBool::new(hello_payload.busy));
        let conn = Conn {
            device_id: device_id.clone(),
            role,
            outbox: outbox.clone(),
            remote_control,
            busy,
        };

        // 同一设备的新连接顶替旧连接。
        let previous = self
            .active
            .lock()
            .expect("active poisoned")
            .insert(device_id.clone(), conn.clone());
        if let Some(previous) = previous {
            close_conn(&previous, CLOSE_REPLACED, "replaced by a newer connection").await;
        }

        {
            let mut store = self.store.write().await;
            let _ = store.update_hello(
                &device_id,
                &hello_payload.device_name,
                &hello_payload.platform,
                &hello_payload.app_version,
                crate::now_millis(),
            );
        }

        let ack = Envelope::new(EnvelopeKind::HelloAck).with_payload(
            serde_json::to_value(HelloAckPayload {
                server_protocol_version: PROTOCOL_VERSION,
                device_id: device_id.clone(),
                capabilities: vec![],
            })
            .unwrap_or(Value::Null),
        );
        let _ = send_frame(&outbox, &ack).await;

        // 先把已有的在线设备告诉新连接，再广播自己。
        let others: Vec<String> = {
            let active = self.active.lock().expect("active poisoned");
            active
                .keys()
                .filter(|id| **id != device_id)
                .cloned()
                .collect()
        };
        for other in others {
            let presence = self.presence_of(&other).await;
            let frame = Envelope::new(EnvelopeKind::PresenceChanged)
                .with_payload(serde_json::to_value(presence).unwrap_or(Value::Null));
            let _ = send_frame(&outbox, &frame).await;
        }
        let own = self.presence_of(&device_id).await;
        self.broadcast_presence(&own).await;

        loop {
            match tokio::time::timeout(IDLE_TIMEOUT, stream.next()).await {
                Err(_) | Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => break,
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
                Ok(Some(Ok(Message::Binary(_)))) => {
                    self.error(
                        &outbox,
                        None,
                        "BAD_REQUEST",
                        "binary frames are not supported",
                        None,
                    )
                    .await;
                }
                Ok(Some(Ok(Message::Text(text)))) => {
                    if text.len() > self.max_frame_bytes {
                        self.error(
                            &outbox,
                            None,
                            "PAYLOAD_TOO_LARGE",
                            "frame exceeds the size limit",
                            None,
                        )
                        .await;
                        continue;
                    }
                    match Envelope::decode(&text) {
                        Ok(frame) => {
                            self.handle_frame(&conn, &outbox, frame).await;
                        }
                        Err(error) => {
                            let message = error.to_string();
                            if message.contains("版本") {
                                let _ = outbox
                                    .send(close_message(
                                        CLOSE_VERSION_MISMATCH,
                                        "protocol version mismatch",
                                    ))
                                    .await;
                                break;
                            }
                            self.error(&outbox, None, "BAD_REQUEST", &message, None)
                                .await;
                        }
                    }
                }
            }
        }

        // 只在自己的连接仍是被登记的那条时才下线（被顶替的连接不改在线状态）。
        let removed = {
            let mut active = self.active.lock().expect("active poisoned");
            let is_current = active
                .get(&device_id)
                .map(|current| current.outbox.same_channel(&outbox))
                .unwrap_or(false);
            if is_current {
                active.remove(&device_id)
            } else {
                None
            }
        };
        if removed.is_some() {
            {
                let mut store = self.store.write().await;
                let _ = store.touch(&device_id, crate::now_millis());
            }
            if role == DeviceRole::Owner {
                self.close_mobile_links(&device_id).await;
            }
            let presence = self.presence_of(&device_id).await;
            self.broadcast_presence(&presence).await;
        }
        drop(outbox);
        let _ = writer.await;
    }

    async fn handle_frame(&self, conn: &Conn, outbox: &mpsc::Sender<Message>, frame: Envelope) {
        if conn.role == DeviceRole::Owner {
            let channel = frame
                .payload
                .as_ref()
                .and_then(|payload| payload.get("channel"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Some(channel) = channel {
                if matches!(channel.as_str(), "mobile.ws.event" | "mobile.ws.closed") {
                    self.handle_mobile_event(&channel, frame.payload).await;
                    return;
                }
            }
        }
        match frame.kind {
            EnvelopeKind::Ping => {
                let _ = send_frame(outbox, &Envelope::new(EnvelopeKind::Pong)).await;
            }
            EnvelopeKind::PresenceSet => {
                if let Some(payload) = frame.payload.as_ref().and_then(Value::as_object) {
                    if let Some(value) = payload
                        .get("remote_control_enabled")
                        .and_then(Value::as_bool)
                    {
                        conn.remote_control.store(value, Ordering::Relaxed);
                    }
                    if let Some(value) = payload.get("busy").and_then(Value::as_bool) {
                        conn.busy.store(value, Ordering::Relaxed);
                    }
                }
                let presence = self.presence_of(&conn.device_id).await;
                self.broadcast_presence(&presence).await;
            }
            EnvelopeKind::Hello | EnvelopeKind::HelloAck => {
                self.error(
                    outbox,
                    frame.id.clone(),
                    "BAD_REQUEST",
                    "unexpected frame kind",
                    None,
                )
                .await;
            }
            EnvelopeKind::InvokeResult => {
                if let Some(id) = frame.id.clone() {
                    let value = frame
                        .payload
                        .clone()
                        .unwrap_or_else(|| json!({ "ok": false, "error": "empty result" }));
                    self.complete_pending(&id, value);
                }
            }
            EnvelopeKind::Invoke => {
                if frame.dst.as_deref() == Some(RELAY_DST) {
                    self.handle_admin(conn, outbox, frame).await;
                } else {
                    self.route(conn, outbox, frame).await;
                }
            }
            EnvelopeKind::LinkOpen
            | EnvelopeKind::LinkAccept
            | EnvelopeKind::LinkClose
            | EnvelopeKind::Push => self.route(conn, outbox, frame).await,
            EnvelopeKind::Pong | EnvelopeKind::PresenceChanged | EnvelopeKind::RelayError => {}
        }
    }

    async fn handle_mobile_event(&self, channel: &str, payload: Option<Value>) {
        let args = payload
            .as_ref()
            .and_then(|payload| payload.get("args"))
            .cloned()
            .unwrap_or(Value::Null);
        let Some(link_id) = args.get("linkId").and_then(Value::as_str) else {
            return;
        };
        let outbox = {
            let links = self.mobile_links.lock().expect("mobile links poisoned");
            links.get(link_id).map(|link| link.outbox.clone())
        };
        let Some(outbox) = outbox else {
            return;
        };
        if channel == "mobile.ws.event" {
            if let Some(data) = args.get("data").and_then(Value::as_str) {
                let _ = outbox
                    .send(Message::Text(Utf8Bytes::from(data.to_string())))
                    .await;
            }
            return;
        }
        {
            self.mobile_links
                .lock()
                .expect("mobile links poisoned")
                .remove(link_id);
        }
        let _ = outbox
            .send(close_message(1000, "desktop session closed"))
            .await;
    }

    async fn close_mobile_links(&self, host_device_id: &str) {
        let links = {
            let mut links = self.mobile_links.lock().expect("mobile links poisoned");
            let ids: Vec<String> = links
                .iter()
                .filter(|(_, link)| link.host_device_id == host_device_id)
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter()
                .filter_map(|id| links.remove(&id).map(|link| (id, link)))
                .collect::<Vec<_>>()
        };
        for (_, link) in links {
            let _ = link
                .outbox
                .send(close_message(1011, "desktop disconnected"))
                .await;
        }
    }

    fn send_invoke_without_reply(&self, device_id: &str, channel: &str, args: Value) -> bool {
        let frame = Envelope::new(EnvelopeKind::Invoke)
            .with_id(uuid::Uuid::new_v4().to_string())
            .with_dst(device_id)
            .with_payload(json!({"channel": channel, "args": args}));
        self.send(device_id, &frame)
    }

    /// Bridge a phone PWA socket to the owner gateway's `run_client` session.
    ///
    /// The phone speaks the gateway's JSON protocol, not the relay envelope.
    /// The relay therefore forwards text frames opaquely and only adds the
    /// link id needed to route events back to the right phone.
    pub async fn attach_mobile(self: &Arc<Self>, socket: WebSocket, device: StoredDevice) {
        if device.role != DeviceRole::Member {
            close_socket(socket, 4403, "owner cannot use the phone bridge").await;
            return;
        }
        let Some(host) = self.host_device_id().await else {
            close_socket(socket, 1011, "desktop is offline").await;
            return;
        };
        let link_id = uuid::Uuid::new_v4().to_string();
        let (outbox, mut outbox_rx) = mpsc::channel::<Message>(256);
        self.mobile_links
            .lock()
            .expect("mobile links poisoned")
            .insert(
                link_id.clone(),
                MobileLink {
                    host_device_id: host.clone(),
                    outbox: outbox.clone(),
                },
            );
        if let Err(error) = self
            .invoke(
                &host,
                "mobile.ws.open",
                json!({"linkId": link_id}),
                Duration::from_secs(10),
            )
            .await
        {
            self.mobile_links
                .lock()
                .expect("mobile links poisoned")
                .remove(&link_id);
            close_socket(socket, 1011, &format!("desktop bridge failed: {error}")).await;
            return;
        }

        let (mut sink, mut stream) = socket.split();
        let writer = tokio::spawn(async move {
            while let Some(message) = outbox_rx.recv().await {
                if sink.send(message).await.is_err() {
                    break;
                }
            }
        });
        let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_inbound = tokio::time::Instant::now();
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    if last_inbound.elapsed() > Duration::from_secs(90) {
                        break;
                    }
                }
                message = stream.next() => {
                    let Some(message) = message else { break };
                    let message = match message {
                        Ok(message) => message,
                        Err(_) => break,
                    };
                    last_inbound = tokio::time::Instant::now();
                    match message {
                        Message::Text(text) => {
                            self.send_invoke_without_reply(
                                &host,
                                "mobile.ws.send",
                                json!({"linkId": link_id, "data": text.to_string()}),
                            );
                        }
                        Message::Close(_) => break,
                        Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
                    }
                }
            }
        }
        self.mobile_links
            .lock()
            .expect("mobile links poisoned")
            .remove(&link_id);
        self.send_invoke_without_reply(&host, "mobile.ws.close", json!({"linkId": link_id}));
        drop(outbox);
        let _ = writer.await;
    }

    async fn handle_admin(&self, conn: &Conn, outbox: &mpsc::Sender<Message>, frame: Envelope) {
        let id = frame.id.clone().unwrap_or_default();
        let payload = frame.payload.clone().unwrap_or(Value::Null);
        let channel = payload
            .get("channel")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let args = payload.get("args").cloned().unwrap_or(Value::Null);
        if conn.role != DeviceRole::Owner {
            self.result(
                outbox,
                &id,
                Err("FORBIDDEN: 只有主人设备能管理这台中转".into()),
            )
            .await;
            return;
        }
        let outcome = match channel.as_str() {
            "relay.join_code" => {
                let base = self.public_base(
                    args.get("base").and_then(Value::as_str),
                    args.get("proto").and_then(Value::as_str),
                );
                self.create_join_code(&base).await
            }
            "relay.requests" => Ok(json!({ "requests": self.pending_requests().await })),
            "relay.decide" => {
                let request_id = args
                    .get("requestId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let approve = args
                    .get("approve")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.decide(request_id, approve).await
            }
            "relay.devices" => Ok(json!({ "devices": self.device_views().await })),
            "relay.revoke" => {
                let device_id = args
                    .get("deviceId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.revoke(device_id).await
            }
            other => Err(format!("BAD_REQUEST: 未知管理通道 {other}")),
        };
        self.result(outbox, &id, outcome).await;
    }

    async fn route(&self, conn: &Conn, outbox: &mpsc::Sender<Message>, frame: Envelope) {
        let id = frame.id.clone();
        let dst = frame.dst.clone().unwrap_or_default();
        if dst.is_empty() {
            self.error(outbox, id, "BAD_REQUEST", "missing dst", None)
                .await;
            return;
        }
        // 手机订阅的事件：主人设备用 "*" 广播给所有非主人连接。
        if dst == BROADCAST_DST {
            if conn.role != DeviceRole::Owner {
                self.error(
                    outbox,
                    id,
                    "FORBIDDEN",
                    "only the host device may broadcast",
                    None,
                )
                .await;
                return;
            }
            let forwarded = Envelope {
                v: PROTOCOL_VERSION,
                kind: frame.kind,
                id: id.clone(),
                src: Some(conn.device_id.clone()),
                dst: None,
                payload: frame.payload.clone(),
            };
            let targets: Vec<String> = {
                let active = self.active.lock().expect("active poisoned");
                active
                    .iter()
                    .filter(|(device_id, target)| {
                        **device_id != conn.device_id && target.role != DeviceRole::Owner
                    })
                    .map(|(device_id, _)| device_id.clone())
                    .collect()
            };
            for target in targets {
                self.send(&target, &forwarded);
            }
            return;
        }
        let (online, remote_control) = {
            let active = self.active.lock().expect("active poisoned");
            match active.get(&dst) {
                Some(target) => (true, target.remote_control.load(Ordering::Relaxed)),
                None => (false, false),
            }
        };
        if !online {
            self.error(
                outbox,
                id,
                "DEVICE_OFFLINE",
                "target device is offline",
                Some(&dst),
            )
            .await;
            return;
        }
        // A member must never reach the owner gateway through the generic
        // tunnel. The phone uses `/mobile-ws`; only the relay itself issues
        // the owner's `http.request` and `mobile.ws.*` calls.
        if conn.role != DeviceRole::Owner && dst == conn.device_id {
            self.error(
                outbox,
                id,
                "FORBIDDEN",
                "a member cannot invoke the host gateway",
                Some(&dst),
            )
            .await;
            return;
        }
        let target_is_owner = {
            let active = self.active.lock().expect("active poisoned");
            active
                .get(&dst)
                .map(|target| target.role == DeviceRole::Owner)
                .unwrap_or(false)
        };
        if conn.role != DeviceRole::Owner && target_is_owner {
            self.error(
                outbox,
                id,
                "FORBIDDEN",
                "a member cannot invoke the host gateway",
                Some(&dst),
            )
            .await;
            return;
        }
        if matches!(frame.kind, EnvelopeKind::LinkOpen | EnvelopeKind::Invoke) && !remote_control {
            self.error(
                outbox,
                id,
                "REMOTE_DISABLED",
                "target device does not allow remote control",
                Some(&dst),
            )
            .await;
            return;
        }
        let forwarded = Envelope {
            v: PROTOCOL_VERSION,
            kind: frame.kind,
            id: id.clone(),
            src: Some(conn.device_id.clone()),
            dst: Some(dst.clone()),
            payload: frame.payload.clone(),
        };
        if !self.send(&dst, &forwarded) {
            self.error(
                outbox,
                id,
                "DEVICE_OFFLINE",
                "target device is not accepting frames",
                Some(&dst),
            )
            .await;
        }
    }

    async fn error(
        &self,
        outbox: &mpsc::Sender<Message>,
        id: Option<String>,
        code: &str,
        message: &str,
        dst: Option<&str>,
    ) {
        let mut frame = Envelope::new(EnvelopeKind::RelayError).with_payload(json!({
            "code": code,
            "message": message,
            "dst": dst,
        }));
        frame.id = id;
        let _ = send_frame(outbox, &frame).await;
    }

    async fn result(
        &self,
        outbox: &mpsc::Sender<Message>,
        id: &str,
        outcome: Result<Value, String>,
    ) {
        let payload = match outcome {
            Ok(value) => json!({ "ok": true, "value": value }),
            Err(error) => {
                let (code, message) = error
                    .split_once(':')
                    .map(|(code, message)| (code.trim(), message.trim()))
                    .unwrap_or(("INTERNAL", error.as_str()));
                json!({ "ok": false, "error": message, "code": code })
            }
        };
        let mut frame = Envelope::new(EnvelopeKind::InvokeResult).with_payload(payload);
        frame.id = Some(id.to_string());
        let _ = send_frame(outbox, &frame).await;
    }
}

async fn send_frame(outbox: &mpsc::Sender<Message>, frame: &Envelope) -> Result<(), ()> {
    let Ok(text) = frame.encode() else {
        return Err(());
    };
    outbox
        .send(Message::Text(Utf8Bytes::from(text)))
        .await
        .map_err(|_| ())
}

/// 申请通过后写入设备档案：凭证只在这里生成一次。
pub async fn admit_member(
    store: &mut Store,
    admitted: AdmittedRequest,
) -> anyhow::Result<(String, StoredDevice)> {
    let credential = create_secret();
    let device = StoredDevice {
        device_id: admitted.device_id,
        role: DeviceRole::Member,
        reported_name: admitted.device_name,
        custom_name: None,
        platform: admitted.platform,
        app_version: admitted.app_version,
        credential_sha256: hash_secret(&credential),
        created_at: crate::now_millis(),
        last_seen_at: crate::now_millis(),
    };
    let stored = store.upsert(device)?;
    Ok((credential, stored))
}

pub async fn admit_owner(
    store: &mut Store,
    device_name: &str,
    platform: &str,
) -> anyhow::Result<String> {
    let credential = create_secret();
    let device = StoredDevice {
        device_id: format!("host-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        role: DeviceRole::Owner,
        reported_name: device_name.to_string(),
        custom_name: None,
        platform: platform.to_string(),
        app_version: String::new(),
        credential_sha256: hash_secret(&credential),
        created_at: crate::now_millis(),
        last_seen_at: 0,
    };
    store.upsert(device)?;
    Ok(credential)
}

async fn close_conn(conn: &Conn, code: u16, reason: &str) {
    let _ = conn.outbox.send(close_message(code, reason)).await;
}

fn close_message(code: u16, reason: &str) -> Message {
    Message::Close(Some(axum::extract::ws::CloseFrame {
        code,
        reason: Utf8Bytes::from(reason.to_string()),
    }))
}

async fn close_socket(mut socket: WebSocket, code: u16, reason: &str) {
    let _ = socket.send(close_message(code, reason)).await;
    let _ = socket.close().await;
}
