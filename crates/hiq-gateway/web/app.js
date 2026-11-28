/*
 * HIQ mobile client.
 *
 * The wire shape mirrors `K9i-0/ccpocket`'s bridge session:
 *   pair -> store device token -> WebSocket -> attach -> history -> submit.
 * It intentionally has no bundler or Node runtime; this file is served by the
 * Rust gateway and cached by the browser.
 */
(() => {
  "use strict";

  const TOKEN_KEY = "hiq.gateway.token";
  const RELAY_KEY = "hiq.relay";
  const SESSION_KEY = "hiq.gateway.session";
  const state = {
    token: localStorage.getItem(TOKEN_KEY) || "",
    relay: readRelay(),
    sessionId: localStorage.getItem(SESSION_KEY) || "",
    sessionTitle: "",
    sessions: [],
    socket: null,
    reconnectDelay: 800,
    reconnectTimer: null,
    currentAssistant: null,
    pendingUserText: "",
    running: false,
    toastTimer: null,
  };

  const $ = (id) => document.getElementById(id);
  const setupView = $("setup-view");
  const chatView = $("chat-view");
  const transcript = $("transcript");
  const approvals = $("approvals");
  const composer = $("composer");
  const input = $("composer-input");
  const sendButton = $("send-button");
  const stopButton = $("stop-button");
  const connectionLabel = $("connection-label");
  const connectionDot = $("connection-dot");
  const sessionTitle = $("session-title");
  const sessionMeta = $("session-meta");

  function readRelay() {
    const raw = localStorage.getItem(RELAY_KEY);
    if (!raw) return null;
    try {
      const relay = JSON.parse(raw);
      if (!relay || typeof relay.credential !== "string" || !relay.credential) return null;
      // A relay credential is scoped to the relay origin that issued it.
      // Opening the LAN URL with a relay credential must not silently work.
      if (relay.url !== location.origin) return null;
      return relay;
    } catch {
      return null;
    }
  }

  function toast(message, ms = 3200) {
    const node = $("toast");
    node.textContent = message;
    node.hidden = false;
    clearTimeout(state.toastTimer);
    state.toastTimer = setTimeout(() => {
      node.hidden = true;
    }, ms);
  }

  function setConnected(connected) {
    connectionDot.classList.toggle("connected", connected);
    connectionLabel.textContent = connected ? "已连接" : "未连接";
  }

  function showSetup(message) {
    chatView.hidden = true;
    setupView.hidden = false;
    if (message) toast(message);
  }

  function showChat() {
    setupView.hidden = true;
    chatView.hidden = false;
  }

  function wsUrl() {
    const scheme = location.protocol === "https:" ? "wss:" : "ws:";
    return `${scheme}//${location.host}/${state.relay ? "mobile-ws" : "ws"}`;
  }

  function wsProtocols() {
    if (state.relay) {
      return [`hiq-relay.${state.relay.credential}`, "hiq-mobile"];
    }
    return [`hiq-token.${state.token}`, "hiq-mobile"];
  }

  function connect() {
    if (!state.token && !state.relay) {
      showSetup();
      return;
    }
    clearTimeout(state.reconnectTimer);
    if (state.socket) {
      state.socket.onclose = null;
      state.socket.close();
    }
    setConnected(false);
    const socket = new WebSocket(wsUrl(), wsProtocols());
    state.socket = socket;

    socket.addEventListener("open", () => {
      state.reconnectDelay = 800;
      setConnected(true);
      showChat();
      sendRaw({ type: "hello" });
      sendRaw({ type: "session_list" });
      if (state.sessionId) attachSession(state.sessionId, true);
    });

    socket.addEventListener("message", (event) => {
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      handleMessage(message);
    });

    socket.addEventListener("close", () => {
      if (state.socket !== socket) return;
      setConnected(false);
      scheduleReconnect();
    });

    socket.addEventListener("error", () => {
      setConnected(false);
    });
  }

  function scheduleReconnect() {
    clearTimeout(state.reconnectTimer);
    state.reconnectTimer = setTimeout(() => {
      state.reconnectDelay = Math.min(state.reconnectDelay * 1.7, 12000);
      connect();
    }, state.reconnectDelay);
  }

  function sendRaw(value) {
    if (!state.socket || state.socket.readyState !== WebSocket.OPEN) {
      toast("连接尚未就绪");
      return false;
    }
    state.socket.send(JSON.stringify(value));
    return true;
  }

  function pair(secret, deviceName) {
    return fetch("/api/pair", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ secret, deviceName }),
    }).then(async (response) => {
      const body = await response.json().catch(() => ({}));
      if (!response.ok || !body.ok) {
        throw new Error(body.error || `配对失败（HTTP ${response.status}）`);
      }
      state.token = body.pair.token;
      localStorage.setItem(TOKEN_KEY, state.token);
      return body.pair;
    });
  }

  function attachSession(sessionId, quiet = false) {
    state.sessionId = sessionId;
    localStorage.setItem(SESSION_KEY, sessionId);
    transcript.replaceChildren();
    approvals.replaceChildren();
    state.currentAssistant = null;
    if (!sendRaw({ type: "session_attach", sessionId })) return;
    sendRaw({ type: "session_history", sessionId, limit: 120 });
    const item = state.sessions.find((session) => session.sessionId === sessionId);
    if (item) setSessionMeta(item);
    if (!quiet) toast("已切换会话");
  }

  function newSession() {
    sendRaw({ type: "session_new" });
  }

  function setSessionMeta(item) {
    state.sessionTitle = item?.title || item?.sessionId || "";
    sessionTitle.textContent = state.sessionTitle || "未选择会话";
    sessionMeta.textContent = item?.cwd || "";
  }

  function handleMessage(message) {
    switch (message.type) {
      case "hello":
        break;
      case "pong":
        break;
      case "error":
        toast(message.error || "网关返回错误");
        break;
      case "session_list":
        if (message.ok === false) {
          toast(message.error || "读取会话失败");
          break;
        }
        applySessions(message.result?.sessions || []);
        break;
      case "session_attached":
        if (message.ok === false) {
          toast(message.error || "附加会话失败");
          break;
        }
        {
          const item = message.result || {};
          item.sessionId ||= message.sessionId;
          setSessionMeta(item);
        }
        break;
      case "session_created":
        if (message.ok === false) {
          toast(message.error || "新建会话失败");
          break;
        }
        {
          const id = message.result?.sessionId;
          if (id) {
            attachSession(id);
            sendRaw({ type: "session_list" });
          }
        }
        break;
      case "session_history":
        if (message.ok === false) {
          toast(message.error || "读取历史失败");
          break;
        }
        if (message.sessionId !== state.sessionId) break;
        renderHistory(message.result?.events || []);
        break;
      case "session_sent":
        if (message.ok === false) toast(message.error || "发送失败");
        break;
      case "session_cancelled":
        if (message.ok === false) toast(message.error || "取消失败");
        break;
      case "approval_answered":
        if (message.ok === false) toast(message.error || "审批失败");
        break;
      case "event":
        handleNotification(message.notification);
        break;
      case "resync":
        if (state.sessionId) {
          attachSession(state.sessionId, true);
        }
        break;
      default:
        break;
    }
  }

  function applySessions(sessions) {
    state.sessions = sessions.filter((session) => session.closed !== true);
    const list = $("session-list");
    list.replaceChildren();
    if (!state.sessions.length) {
      const empty = document.createElement("p");
      empty.textContent = "还没有会话，点右上角＋新建。";
      empty.className = "hiq-hint";
      list.append(empty);
      return;
    }
    for (const session of state.sessions) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "hiq-session-item";
      if (session.sessionId === state.sessionId) button.classList.add("active");
      const title = document.createElement("strong");
      title.textContent = session.title || session.preview || session.sessionId;
      const meta = document.createElement("small");
      meta.textContent = session.cwd || "";
      button.append(title, meta);
      button.addEventListener("click", () => {
        $("sessions-dialog").close();
        attachSession(session.sessionId);
      });
      list.append(button);
    }
    if (!state.sessionId && state.sessions.length) {
      attachSession(state.sessions[0].sessionId, true);
    }
  }

  function handleNotification(notification) {
    if (!notification || typeof notification !== "object") return;
    const method = notification.method;
    const params = notification.params || {};
    if (params.sessionId && params.sessionId !== state.sessionId) return;
    if (method === "session.state") {
      setRunning(Boolean(params.running));
      return;
    }
    if (method === "approval.request") {
      renderApproval(params);
      return;
    }
    if (method === "approval.cancelled" || method === "approval.resolved") {
      removeApproval(params.requestId);
      return;
    }
    if (method === "session.event" && params.event) {
      renderEvent(params.event);
    }
  }

  function renderHistory(events) {
    transcript.replaceChildren();
    state.currentAssistant = null;
    state.pendingUserText = "";
    for (const event of events) renderEvent(event, true);
    scrollToBottom(true);
  }

  function renderEvent(event, fromHistory = false) {
    const type = event?.type;
    const name = event?.name;
    const data = event?.data || {};
    if (type === "input" && name === "message") {
      const text = inputMessageText(data.user);
      if (!text) return;
      // The optimistic local bubble is already on screen. Dima's canonical
      // input event is the acknowledgement, not a second message.
      if (state.pendingUserText && text === state.pendingUserText) {
        state.pendingUserText = "";
        return;
      }
      appendUser(text);
      return;
    }
    if (type === "turn" && name === "start") {
      setRunning(true);
      state.currentAssistant = null;
      return;
    }
    if (type === "turn" && name === "end") {
      setRunning(false);
      return;
    }
    if (type === "step" && name === "text") {
      appendAssistant(String(data.delta || ""));
      return;
    }
    if (type === "step" && name === "tool-use" && data.call) {
      appendTool(`${data.call.name || "tool"} ${compactJson(data.call.input)}`);
      return;
    }
    if (type === "step" && name === "tool-result" && Array.isArray(data.results)) {
      for (const result of data.results) {
        if (result.result?.isError) appendTool("工具失败", true);
      }
      return;
    }
    if (type === "step" && name === "model-start") {
      state.currentAssistant = null;
      return;
    }
    if (type === "model" && name === "usage") {
      // Token usage is intentionally not in the phone transcript. It is a
      // desktop diagnostics detail and would make the chat surface noisy.
      return;
    }
    // Replaying history can start in the middle of a turn. The transcript is
    // still readable from text deltas, so no synthetic message is invented.
    if (!fromHistory && type === "step" && name === "thinking") {
      // Thinking is deliberately not rendered into the chat surface.
    }
  }

  function inputMessageText(user) {
    if (!user || !Array.isArray(user.content)) return "";
    return user.content
      .map((block) => {
        if (block?.type === "text") return String(block.text || "");
        return "";
      })
      .filter(Boolean)
      .join("\n")
      .trim();
  }

  function appendAssistant(text) {
    if (!text) return;
    if (!state.currentAssistant) {
      const row = document.createElement("div");
      row.className = "hiq-message assistant";
      const bubble = document.createElement("div");
      bubble.className = "hiq-bubble";
      row.append(bubble);
      transcript.append(row);
      state.currentAssistant = bubble;
    }
    state.currentAssistant.textContent += text;
    scrollToBottom();
  }

  function appendTool(text, isError = false) {
    const row = document.createElement("div");
    row.className = "hiq-message";
    const bubble = document.createElement("div");
    bubble.className = `hiq-tool${isError ? " error" : ""}`;
    bubble.textContent = text;
    row.append(bubble);
    transcript.append(row);
    scrollToBottom();
  }

  function appendUser(text) {
    const row = document.createElement("div");
    row.className = "hiq-message user";
    const bubble = document.createElement("div");
    bubble.className = "hiq-bubble";
    bubble.textContent = text;
    row.append(bubble);
    transcript.append(row);
    state.currentAssistant = null;
    scrollToBottom(true);
  }

  function renderApproval(params) {
    const id = params.requestId;
    if (!id || approvals.querySelector(`[data-request-id="${CSS.escape(id)}"]`)) return;
    const call = params.call || {};
    const reason = params.reason || "该工具需要审批";
    const card = document.createElement("section");
    card.className = "hiq-approval";
    card.dataset.requestId = id;
    const text = document.createElement("p");
    text.textContent = `${call.name || "tool"}：${reason}`;
    const actions = document.createElement("div");
    actions.className = "hiq-approval-actions";
    const allow = document.createElement("button");
    allow.type = "button";
    allow.textContent = "允许";
    allow.addEventListener("click", () => answer(id, "allow"));
    const deny = document.createElement("button");
    deny.type = "button";
    deny.className = "secondary";
    deny.textContent = "拒绝";
    deny.addEventListener("click", () => answer(id, "deny"));
    actions.append(allow, deny);
    card.append(text, actions);
    approvals.append(card);
    scrollToBottom();
  }

  function answer(requestId, decision) {
    if (!state.sessionId) return;
    sendRaw({ type: "approval_respond", sessionId: state.sessionId, requestId, decision });
    removeApproval(requestId);
  }

  function removeApproval(requestId) {
    if (!requestId) return;
    approvals.querySelector(`[data-request-id="${CSS.escape(requestId)}"]`)?.remove();
  }

  function setRunning(running) {
    state.running = running;
    stopButton.hidden = !running;
    sendButton.hidden = running;
  }

  function scrollToBottom(force = false) {
    const near = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 180;
    if (force || near) transcript.scrollTop = transcript.scrollHeight;
  }

  function compactJson(value) {
    if (value == null) return "";
    try {
      const text = JSON.stringify(value);
      return text.length > 180 ? `${text.slice(0, 180)}…` : text;
    } catch {
      return "";
    }
  }

  $("pair-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const secret = $("pair-secret").value.trim();
    if (!secret) return;
    const deviceName = $("device-name").value.trim() || "Mobile browser";
    $("pair-button").disabled = true;
    try {
      await pair(secret, deviceName);
      const url = new URL(location.href);
      url.searchParams.delete("secret");
      history.replaceState(null, "", url);
      toast("配对成功");
      connect();
    } catch (error) {
      toast(error.message || String(error));
    } finally {
      $("pair-button").disabled = false;
    }
  });

  $("token-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const token = $("manual-token").value.trim();
    if (!token) return;
    state.token = token;
    localStorage.setItem(TOKEN_KEY, token);
    connect();
  });

  composer.addEventListener("submit", (event) => {
    event.preventDefault();
    const text = input.value.trim();
    if (!text || !state.sessionId) return;
    if (!sendRaw({ type: "session_send", sessionId: state.sessionId, text })) return;
    state.pendingUserText = text;
    appendUser(text);
    input.value = "";
    input.style.height = "auto";
    setRunning(true);
  });

  input.addEventListener("input", () => {
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 144)}px`;
  });

  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      composer.requestSubmit();
    }
  });

  stopButton.addEventListener("click", () => {
    if (!state.sessionId) return;
    sendRaw({ type: "session_cancel", sessionId: state.sessionId });
  });

  $("sessions-button").addEventListener("click", () => {
    sendRaw({ type: "session_list" });
    $("sessions-dialog").showModal();
  });
  $("sessions-close").addEventListener("click", () => $("sessions-dialog").close());
  $("new-session-button").addEventListener("click", newSession);

  const query = new URLSearchParams(location.search);
  const secret = query.get("secret");
  if (secret) {
    $("pair-secret").value = secret;
    $("device-name").value = navigator.platform || "Mobile browser";
    showSetup();
  } else if (state.token || state.relay) {
    showChat();
    connect();
  } else {
    showSetup();
  }

  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("/sw.js").catch(() => {
      // Installation is an enhancement. The direct WebSocket path still works
      // when a browser or LAN policy refuses service workers.
    });
  }
})();
