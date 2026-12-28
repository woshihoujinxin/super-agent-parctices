/* Super Agent IM web client — vanilla JS SPA served by im-service. */
(function () {
  "use strict";

  const state = {
    me: "u_me",
    users: [],
    conversations: [],
    messages: {}, // conversationId -> ChatMessage[]
    activeConvId: null,
    selectedRootId: null,
    selectedNodeKey: null,
    followLatest: true,
    ws: null,
    modalMode: "group",
    unread: new Set(),
    instanceId: null,
    // Live runtime overview (polled from /api/runtime)
    runtime: null,
    runtimeError: null,
    runtimeInFlight: false,
    runtimeModalOpen: false,
    rtSelected: null, // { rootId, key } selected DAG node inside runtime overlay
    ticketGraphs: {},
    ticketLoading: {},
    dagZoom: { insp: 1, rt: 1, replay: 1 },
    dagDraggedAt: 0,
    rtView: "tasks", // tasks | agents | replay
    rtAgentFilter: "all",
    rtHistory: null, // { rootId, loading, error, events, runs, fetchedAt }
    replayRootId: null,
    replayRootPinned: false, // true only after the user picks a task in the replay dropdown
    replayIndex: null,
    replayPlaying: false,
    replayTimer: null,
    replayNodeKey: null,
    // Member management modal: null = global "add member/agent" mode, else group conversation id.
    membersModalConvId: null,
    agentSettingsId: null,
    // Composer @ mention autocomplete popup.
    mention: { open: false, items: [], index: 0, start: 0, end: 0, query: "" },
    // WebUI attachments uploaded via /api/uploads and waiting to be sent.
    pendingAttachments: [],
    // 2.0 organization / digital employee directory.
    organization: null,
    departments: [],
  };

  const $ = (id) => document.getElementById(id);

  // -------------------------------------------------------------------------
  // Helpers
  // -------------------------------------------------------------------------

  function escapeHtml(value) {
    return String(value == null ? "" : value)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;")
      .replaceAll("'", "&#39;");
  }

  function nl2br(value) {
    return escapeHtml(value).replaceAll("\n", "<br>");
  }

  function fmtTime(iso) {
    if (!iso) return "";
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return "";
    const now = new Date();
    if (d.toDateString() === now.toDateString()) {
      return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    }
    return `${d.getMonth() + 1}/${d.getDate()}`;
  }

  function fmtBytes(n) {
    if (n == null) return "";
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
    return `${(n / 1024 / 1024).toFixed(1)} MB`;
  }

  function userById(id) {
    return state.users.find((u) => u.id === id);
  }

  function currentUser() {
    return userById(state.me) || { id: state.me, name: "我" };
  }

  function initials(name) {
    const text = (name || "?").trim();
    if (!text) return "?";
    if (/^[A-Za-z]/.test(text)) {
      const parts = text.split(/\s+/);
      return (parts[0][0] + (parts[1] ? parts[1][0] : "")).toUpperCase();
    }
    return text.slice(0, 1);
  }

  const ICON_PATHS = {
    layers:
      '<path d="m12 2 9 5-9 5-9-5 9-5Z"/><path d="m3 12 9 5 9-5"/><path d="m3 17 9 5 9-5"/>',
    verify:
      '<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="m16 11 2 2 4-4"/>',
    package:
      '<path d="m7.5 4.27 9 5.15"/><path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/><path d="m3.3 7 8.7 5 8.7-5"/><path d="M12 22V12"/>',
    help:
      '<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>',
  };

  function svgIcon(name, size = 16) {
    return `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON_PATHS[name] || ""}</svg>`;
  }

  function isAgentUser(user) {
    return Boolean(user && user.kind === "agent");
  }

  function isAgentDirect(conv) {
    if (!conv || conv.kind !== "direct") return false;
    const otherId = conv.member_ids.find((id) => id !== state.me);
    return isAgentUser(userById(otherId));
  }

  function hasAgent(conv) {
    return Boolean(conv && conv.member_ids.some((id) => isAgentUser(userById(id))));
  }

  function agentMembers(conv) {
    if (!conv) return [];
    return conv.member_ids.map((id) => userById(id)).filter((u) => isAgentUser(u));
  }

  function mentionableMembers(conv) {
    if (!conv) return [];
    return conv.member_ids
      .filter((id) => id !== state.me)
      .map((id) => userById(id))
      .filter(Boolean)
      .sort((a, b) => (isAgentUser(a) === isAgentUser(b) ? 0 : isAgentUser(a) ? -1 : 1));
  }

  function defaultAgentUser() {
    return userById("u_agent") || state.users.find((u) => isAgentUser(u)) || { id: "u_agent", name: "超级助手" };
  }

  function mentionToken(user) {
    return `@${(user && user.name) || "成员"}`;
  }

  function convDisplay(conv) {
    if (!conv) return { title: "", subtitle: "", avatar: "?", avatarClass: "group" };
    if (conv.kind === "group") {
      const names = conv.member_ids.map((id) => (userById(id) || {}).name).filter(Boolean);
      return {
        title: conv.title || "群聊",
        subtitle: `群聊 · ${conv.member_ids.length} 人 · ${names.join("、")}`,
        avatar: initials(conv.title || "群"),
        avatarClass: "group",
      };
    }
    const otherId = conv.member_ids.find((id) => id !== state.me) || conv.member_ids[0];
    const other = userById(otherId) || { name: "对话", title: "" };
    const agent = isAgentUser(other);
    return {
      title: other.name,
      subtitle: agent ? other.title || "AI 协作助手" : `${other.title || "成员"} · 单聊`,
      avatar: agent ? "AI" : initials(other.name),
      avatarClass: agent ? "agent" : "human",
    };
  }

  function toast(text) {
    const el = $("toast");
    el.textContent = text;
    el.classList.remove("hidden");
    clearTimeout(toast._timer);
    toast._timer = setTimeout(() => el.classList.add("hidden"), 2600);
  }

  async function api(path, options = {}) {
    const res = await fetch(path, {
      headers: { "Content-Type": "application/json" },
      ...options,
    });
    let body = null;
    try {
      body = await res.json();
    } catch (_) {
      body = null;
    }
    if (!res.ok) {
      const msg = (body && (body.error || body.message)) || `请求失败（HTTP ${res.status}）`;
      throw new Error(msg);
    }
    return body;
  }

  function activeConv() {
    return state.conversations.find((c) => c.id === state.activeConvId) || null;
  }

  function messagesOf(convId) {
    if (!state.messages[convId]) state.messages[convId] = [];
    return state.messages[convId];
  }

  // -------------------------------------------------------------------------
  // Bootstrapping + WebSocket
  // -------------------------------------------------------------------------

  async function init() {
    try {
      const boot = await api("/api/bootstrap");
      state.me = boot.me || "u_me";
      state.users = boot.users || [];
      state.conversations = boot.conversations || [];
      state.messages = boot.recent_messages || {};
      state.organization = boot.organization || null;
      state.departments = boot.departments || [];
      state.instanceId = boot.instance_id || null;
      renderConvList();
      connectWs();
      const preferred =
        state.conversations.find((c) => c.id === "c_agent") || state.conversations[0];
      if (preferred) {
        selectConversation(preferred.id);
      } else {
        renderHeader();
        renderMessages();
        renderInspector();
      }
      refreshRuntime();
      setInterval(() => {
        if (!document.hidden) refreshRuntime();
      }, 1200);
      document.addEventListener("visibilitychange", () => {
        if (!document.hidden) refreshRuntime();
      });
    } catch (err) {
      console.error(err);
      $("messages").innerHTML = `<div class="empty-chat"><div class="big-emoji">⚠️</div><h3>无法连接 IM 服务</h3><p>${escapeHtml(err.message)}</p></div>`;
    }
  }

  function connectWs() {
    const proto = location.protocol === "https:" ? "wss" : "ws";
    let ws;
    try {
      ws = new WebSocket(`${proto}://${location.host}/ws`);
    } catch (err) {
      setTimeout(connectWs, 1500);
      return;
    }
    state.ws = ws;
    ws.onmessage = (event) => {
      try {
        handleEvent(JSON.parse(event.data));
      } catch (err) {
        console.warn("ws event error", err);
      }
    };
    ws.onclose = () => setTimeout(connectWs, 1500);
    ws.onerror = () => {
      try {
        ws.close();
      } catch (_) {
        /* ignore */
      }
    };
  }

  async function resyncFromBootstrap(showToast) {
    try {
      const boot = await api("/api/bootstrap");
      state.me = boot.me || state.me;
      state.users = boot.users || [];
      state.conversations = boot.conversations || [];
      state.messages = boot.recent_messages || {};
      state.organization = boot.organization || state.organization;
      state.departments = boot.departments || [];
      const changed = boot.instance_id && state.instanceId && boot.instance_id !== state.instanceId;
      state.instanceId = boot.instance_id || state.instanceId;
      state.selectedRootId = null;
      state.selectedNodeKey = null;
      state.rtSelected = null;
      state.replayRootPinned = false;
      state.replayRootId = null;
      state.rtHistory = null;
      state.replayIndex = null;
      state.replayNodeKey = null;
      stopReplay();
      state.ticketGraphs = {};
      const conv = state.conversations.find((c) => c.id === state.activeConvId) ||
        state.conversations.find((c) => c.id === "c_agent") ||
        state.conversations[0];
      if (conv) {
        state.activeConvId = conv.id;
        state.selectedRootId = latestRootInConversation(conv.id);
        renderConvList();
        renderHeader();
        renderMessages();
        renderQuickPrompts();
        renderInspector();
      } else {
        renderConvList();
        renderMessages();
        renderInspector();
      }
      refreshRuntime();
      if (showToast && changed) toast("检测到服务端重启 / 数据重载，已同步最新会话状态");
    } catch (err) {
      console.warn("bootstrap resync failed", err);
    }
  }

  function handleEvent(evt) {
    if (!evt || !evt.type) return;
    if (evt.type === "hello") {
      const remote = evt.data && evt.data.instance_id;
      if (remote) {
        if (!state.instanceId) {
          state.instanceId = remote;
        } else if (remote !== state.instanceId) {
          resyncFromBootstrap(true);
        }
      }
      return;
    }
    if (evt.type === "conversation.created" || evt.type === "conversation.updated") {
      upsertConversation(evt.data);
      return;
    }
    if (evt.type === "user.created" || evt.type === "user.updated") {
      upsertUser(evt.data);
      if (isOrgModalOpen()) renderOrgModal();
      return;
    }
    if (evt.type === "organization.updated") {
      state.organization = evt.data;
      if (isOrgModalOpen()) renderOrgModal();
      return;
    }
    if (evt.type === "department.created" || evt.type === "department.updated") {
      const dept = evt.data;
      if (dept && dept.id) {
        const idx = state.departments.findIndex((d) => d.id === dept.id);
        if (idx === -1) state.departments.push(dept);
        else state.departments[idx] = dept;
      }
      if (isOrgModalOpen()) renderOrgModal();
      return;
    }
    if (evt.type === "department.deleted") {
      const id = evt.data && evt.data.id;
      state.departments = state.departments.filter((d) => d.id !== id);
      if (isOrgModalOpen()) renderOrgModal();
      return;
    }
    if (evt.type === "message.created") {
      upsertMessage(evt.data, true);
      return;
    }
    if (evt.type === "message.updated") {
      upsertMessage(evt.data, false);
    }
  }

  function upsertUser(user) {
    if (!user || !user.id) return;
    const idx = state.users.findIndex((u) => u.id === user.id);
    if (idx === -1) state.users.push(user);
    else state.users[idx] = user;
    renderConvList();
    renderHeader();
  }

  function upsertConversation(conv) {
    if (!conv || !conv.id) return;
    const idx = state.conversations.findIndex((c) => c.id === conv.id);
    if (idx === -1) state.conversations.push(conv);
    else state.conversations[idx] = conv;
    renderConvList();
    if (conv.id === state.activeConvId) {
      closeMentionPopup();
      renderHeader();
      renderQuickPrompts();
      renderMessages();
      renderInspector();
    }
  }

  function upsertMessage(msg, isNew) {
    if (!msg || !msg.id) return;
    const list = messagesOf(msg.conversation_id);
    const idx = list.findIndex((m) => m.id === msg.id);
    if (idx === -1) list.push(msg);
    else list[idx] = msg;

    const isActive = msg.conversation_id === state.activeConvId;
    if (!isActive && isNew && msg.sender_id !== state.me) {
      state.unread.add(msg.conversation_id);
    }
    if (isActive) {
      if (msg.card && msg.card.root_id) {
        if (isNew && state.followLatest) state.selectedRootId = msg.card.root_id;
        renderMessages();
        renderInspector();
        refreshRuntime();
      } else if (isNew) {
        renderMessages();
      }
    }
    renderConvList();
  }

  // -------------------------------------------------------------------------
  // Conversations + header
  // -------------------------------------------------------------------------

  function selectConversation(id) {
    state.activeConvId = id;
    state.unread.delete(id);
    state.followLatest = true;
    state.selectedNodeKey = null;
    state.selectedRootId = latestRootInConversation(id);
    closeMentionPopup();
    closeMembersModal();
    closeOrgModal();
    renderConvList();
    renderHeader();
    renderMessages();
    renderQuickPrompts();
    renderInspector();
    if (mobileNavMode()) setSidebarOpen(false);
    closeAgentSettings();
    const input = $("composer-input");
    if (input && !mobileNavMode()) input.focus();
  }

  function latestRootInConversation(convId) {
    const list = messagesOf(convId);
    for (let i = list.length - 1; i >= 0; i--) {
      const card = list[i].card;
      if (card && card.root_id) return card.root_id;
    }
    return null;
  }

  function renderHeader() {
    const conv = activeConv();
    if (!conv) return;
    const display = convDisplay(conv);
    const avatarEl = $("chat-avatar");
    if (avatarEl) {
      avatarEl.textContent = display.avatar;
      avatarEl.className = `chat-avatar ${display.avatarClass}`;
    }
    $("chat-title").textContent = display.title;
    $("chat-subtitle").textContent = display.subtitle;
    const agents = agentMembers(conv).length;
    $("header-badge").textContent =
      conv.kind === "group"
        ? agents
          ? `群聊 · ${agents} Agent`
          : "群聊 · 协作"
        : isAgentDirect(conv)
          ? "单聊 · Agent"
          : "单聊";
    const membersBtn = $("btn-members");
    if (membersBtn) membersBtn.classList.toggle("hidden", conv.kind !== "group");
    const agentSettingsBtn = $("btn-agent-settings");
    if (agentSettingsBtn) {
      const otherId = conv.kind === "direct" ? conv.member_ids.find((id) => id !== state.me) : null;
      const other = userById(otherId);
      const directAgent = isAgentUser(other) ? other : null;
      agentSettingsBtn.classList.toggle("hidden", !directAgent);
      if (directAgent) agentSettingsBtn.setAttribute("data-agent-id", directAgent.id);
    }
  }

  function convPreview(conv) {
    const list = messagesOf(conv.id);
    const last = list[list.length - 1];
    if (!last) return "暂无消息";
    const senderUser = userById(last.sender_id);
    const sender =
      last.sender_id === state.me
        ? "我："
        : last.sender_kind === "agent" || isAgentUser(senderUser)
          ? `${last.sender_name || (senderUser && senderUser.name) || "Agent"}：`
          : "";
    if (last.card) {
      if (last.card.type === "work") return `${sender}[任务] ${last.card.title}`;
      if (last.card.type === "delivery") return `${sender}[交付] ${last.card.title}`;
      if (last.card.type === "confirm") return `${sender}需要确认：${last.card.question}`;
    }
    return `${sender}${last.content || ""}`.replace(/\n/g, " ");
  }

  function renderConvList() {
    const list = $("conv-list");
    if (!list) return;
    const sorted = [...state.conversations].sort((a, b) => {
      const la = lastTime(a.id);
      const lb = lastTime(b.id);
      return lb.localeCompare(la);
    });
    const itemHtml = (conv) => {
      const display = convDisplay(conv);
      const msgs = messagesOf(conv.id);
      const last = msgs[msgs.length - 1];
      const active = conv.id === state.activeConvId;
      const unread = state.unread.has(conv.id) ? '<span class="conv-dot" title="未读"></span>' : "";
      const time = last ? fmtTime(last.created_at) : "";
      return `<button class="conv-item${active ? " active" : ""}" data-conv="${escapeHtml(conv.id)}" type="button" title="${escapeHtml(display.title)}"${active ? ' aria-current="page"' : ""}>
          <div class="conv-avatar ${display.avatarClass}">${escapeHtml(display.avatar)}</div>
          <div class="conv-main">
            <div class="conv-title-row">
              <span class="conv-title">${escapeHtml(display.title)}</span>
              <span class="conv-time">${escapeHtml(time)}</span>
            </div>
            <div class="conv-preview">${escapeHtml(convPreview(conv))}</div>
          </div>
          ${unread}
        </button>`;
    };
    const sections = [
      { key: "group", label: "群聊", items: sorted.filter((c) => c.kind === "group") },
      { key: "direct", label: "私信", items: sorted.filter((c) => c.kind !== "group") },
    ].filter((section) => section.items.length);
    list.innerHTML = sections
      .map(
        (section) => `<div class="conv-section" data-section="${section.key}">
          <div class="conv-section-head">
            <span class="conv-section-label">${section.label}</span>
            <span class="conv-section-count">${section.items.length}</span>
          </div>
          ${section.items.map(itemHtml).join("")}
        </div>`,
      )
      .join("");
  }

  function lastTime(convId) {
    const list = messagesOf(convId);
    const last = list[list.length - 1];
    return last ? last.created_at || "" : "";
  }

  // -------------------------------------------------------------------------
  // Messages rendering
  // -------------------------------------------------------------------------

  const NODE_LABEL = {
    blocked: "等待依赖",
    ready: "就绪",
    running: "执行中",
    done: "完成",
    failed: "失败",
    cancelled: "已取消",
  };

  const ROOT_STATE_LABEL = {
    running: "执行中",
    verifying: "待验收",
    closed: "已关闭",
    failed: "失败",
    cancelled: "已取消",
  };

  const ROOT_STATE_PILL = {
    running: "amber",
    verifying: "blue",
    closed: "green",
    failed: "red",
    cancelled: "gray",
  };

  const POLICY_LABEL = {
    auto: "自动验收",
    rule: "规则验收",
    human: "人工验收",
  };

  const PLANNER_LABEL = {
    llm: "LLM planner",
    heuristic: "启发式 planner",
  };

  function plannerLabelFor(source) {
    if (!source) return "";
    if (source.startsWith("acp:")) return `Agent planner · ${source.slice(4)}`;
    return PLANNER_LABEL[source] || source;
  }

  function renderTraceChips(trace, maxChips = 6) {
    if (!Array.isArray(trace) || !trace.length) return "";
    const shown = trace.slice(-maxChips);
    const hidden = trace.length - shown.length;
    return `<div class="node-trace">${shown
      .map(
        (step) =>
          `<span class="trace-step${step.ok ? "" : " fail"}" title="${escapeHtml(step.summary || step.tool)}">${escapeHtml(step.summary || step.tool)}</span>`,
      )
      .join("")}${hidden > 0 ? `<span class="trace-more">+${hidden} 步</span>` : ""}</div>`;
  }

  const ACCEPTANCE_LABEL = {
    not_required: "无需人工验收",
    pending: "等待人工验收",
    accepted: "已接受",
    rejected: "已驳回",
  };

  function nodeIcon(status) {
    if (status === "done") return "✓";
    if (status === "failed") return "!";
    if (status === "cancelled") return "–";
    if (status === "running") return "●";
    if (status === "ready") return "→";
    return "○";
  }

  function renderWorkCard(card, msg) {
    const nodes = card.nodes || [];
    const done = nodes.filter((n) => n.status === "done").length;
    const pct = nodes.length ? Math.round((done / nodes.length) * 100) : 0;
    const stateLabel = ROOT_STATE_LABEL[card.state] || card.state;
    const pillClass = ROOT_STATE_PILL[card.state] || "gray";
    const selected = state.selectedRootId === card.root_id ? " selected" : "";
    const note = card.note || msg.content || "";
    const nodeRows = nodes
      .map((node) => {
        const status = node.status || "blocked";
        const metaParts = [];
        if (node.attempt > 1) metaParts.push(`第 ${node.attempt} 次尝试`);
        if (node.tool_steps > 0) metaParts.push(`工具 ${node.tool_steps} 步`);
        const meta = metaParts.join("<br>");
        const summary = node.summary ? `<div class="node-summary">${escapeHtml(node.summary)}</div>` : "";
        const traceHtml = renderTraceChips(node.trace, 6);
        const depText =
          node.depends_on && node.depends_on.length
            ? `依赖：${node.depends_on.join("、")}`
            : "无前置依赖";
        const ticketTag = node.ticket_code
          ? `<span class="ticket-tag" title="工单 ${escapeHtml(node.ticket_id || "")}">${escapeHtml(node.ticket_code)}</span>`
          : "";
        return `<div class="node-item">
          <div class="node-dot ${escapeHtml(status)}">${nodeIcon(status)}</div>
          <div class="node-main">
            <div class="node-title">${ticketTag}${escapeHtml(node.title)}</div>
            <div class="node-desc">${escapeHtml(node.description || depText)}</div>
            ${summary}
            ${traceHtml}
          </div>
          <div class="node-meta">${escapeHtml(NODE_LABEL[status] || status)}${meta ? `<br>${escapeHtml(meta)}` : ""}</div>
        </div>`;
      })
      .join("");
    const actions = [`<button class="small-btn" type="button" data-action="inspect" data-root="${escapeHtml(card.root_id)}">在工作台查看</button>`];
    if (card.state === "running") {
      actions.push(`<button class="small-btn danger" type="button" data-action="cancel" data-root="${escapeHtml(card.root_id)}">取消任务</button>`);
    }
    const plannerLabel = plannerLabelFor(card.plan_source);
    const senderName = (msg && msg.sender_name) || defaultAgentUser().name || "Agent";
    const rootTicket = card.ticket_code
      ? `<span class="ticket-tag root" title="根工单">${escapeHtml(card.ticket_code)}</span>`
      : "";
    return `<div class="card-msg${selected}" data-root="${escapeHtml(card.root_id)}">
      <div class="card-top">
        <div class="card-icon work">${svgIcon("layers")}</div>
        <div class="card-title-wrap">
          <div class="card-kicker">Work DAG · ${escapeHtml(senderName)} · ${escapeHtml(POLICY_LABEL[card.acceptance_policy] || card.acceptance_policy)}${plannerLabel ? ` · ${escapeHtml(plannerLabel)}` : ""}</div>
          <div class="card-title">${rootTicket}${escapeHtml(card.title)}</div>
          <div class="card-note">${escapeHtml(note)}</div>
        </div>
        <span class="pill ${pillClass}">${escapeHtml(stateLabel)}</span>
      </div>
      <div class="card-body">
        <div class="progress-track"><div class="progress-fill ${done === nodes.length && nodes.length ? "done" : ""}" style="width:${pct}%"></div></div>
        <div class="node-list">${nodeRows}</div>
        <div class="card-actions">${actions.join("")}</div>
      </div>
    </div>`;
  }

  function renderArtifacts(artifacts, showLabel = true) {
    if (!artifacts || !artifacts.length) return "";
    return `${showLabel ? '<div class="section-label">交付物</div>' : ""}
      <div class="artifact-list">
        ${artifacts
          .map((a) => {
            const ext = (a.name.split(".").pop() || "FILE").toUpperCase().slice(0, 4);
            return `<a class="artifact-item" href="${escapeHtml(a.url)}" target="_blank" rel="noopener" download>
              <span class="artifact-icon">${escapeHtml(ext)}</span>
              <span class="artifact-main">
                <span class="artifact-name">${escapeHtml(a.name)}</span>
                <span class="artifact-meta">${escapeHtml(fmtBytes(a.size_bytes))} · sha256 ${escapeHtml((a.digest || "").slice(0, 12))}…</span>
              </span>
              <span class="artifact-dl">下载 ↓</span>
            </a>`;
          })
          .join("")}
      </div>`;
  }

  function renderChecks(checks, showLabel = true) {
    if (!checks || !checks.length) return "";
    return `${showLabel ? '<div class="section-label">自检结果</div>' : ""}
      <div class="check-list">
        ${checks
          .map(
            (c) => `<div class="check-item">
              <span class="check-mark ${c.passed ? "" : "fail"}">${c.passed ? "✓" : "✗"}</span>
              <span><strong>${escapeHtml(c.name)}</strong> · ${escapeHtml(c.detail)}</span>
            </div>`,
          )
          .join("")}
      </div>`;
  }

  function lanAwareUrl(raw) {
    if (!raw) return "";
    try {
      const u = new URL(raw, window.location.origin);
      const host = window.location.hostname;
      if (
        (u.hostname === "127.0.0.1" || u.hostname === "localhost") &&
        host &&
        host !== "127.0.0.1" &&
        host !== "localhost"
      ) {
        u.hostname = host;
      }
      return u.toString();
    } catch {
      return raw;
    }
  }

  function renderDeploymentBox(dep) {
    if (!dep) return "";
    const url = dep.url ? lanAwareUrl(dep.url) : "";
    const health = dep.health_url ? lanAwareUrl(dep.health_url) : "";
    if (!url && !health) return "";
    const healthy = dep.status === "healthy";
    return `<div class="deploy-box ${healthy ? "ok" : "bad"}">
      <div class="deploy-head">
        <span class="pill ${healthy ? "green" : "red"}">${healthy ? "已部署 · 运行中" : escapeHtml(dep.status || "部署状态未知")}</span>
        <strong>${escapeHtml(dep.name || "deployed service")}</strong>
        ${dep.port ? `<span class="deploy-port">:${escapeHtml(dep.port)}</span>` : ""}
      </div>
      ${url ? `<a class="deploy-link" href="${escapeHtml(url)}" target="_blank" rel="noopener">🚀 直接访问应用：${escapeHtml(url)}</a>` : ""}
      ${health ? `<div class="deploy-health">健康检查：<a href="${escapeHtml(health)}" target="_blank" rel="noopener">${escapeHtml(health)}</a></div>` : ""}
      ${dep.detail ? `<div class="deploy-detail">${escapeHtml(dep.detail)}</div>` : ""}
    </div>`;
  }

  function renderDeliveryCard(card, msg) {
    const acceptance = card.acceptance || { policy: "auto", state: "accepted", by: null };
    const pending = acceptance.state === "pending";
    const rejected = acceptance.state === "rejected";
    const selected = state.selectedRootId === card.root_id ? " selected" : "";
    const pillClass = pending ? "blue" : rejected ? "red" : "green";
    const stateLabel = pending ? "待验收" : rejected ? "返工中" : "已交付";
    const senderName = (msg && msg.sender_name) || defaultAgentUser().name || "Agent";
    const actions = [];
    if (pending) {
      actions.push(`<button class="small-btn primary" type="button" data-action="accept" data-root="${escapeHtml(card.root_id)}">接受交付</button>`);
      actions.push(`<button class="small-btn danger" type="button" data-action="reject" data-root="${escapeHtml(card.root_id)}">驳回并返工</button>`);
    }
    actions.push(`<button class="small-btn" type="button" data-action="inspect" data-root="${escapeHtml(card.root_id)}">在工作台查看</button>`);
    const rejectNote = rejected && card.rejection_reason
      ? `<div class="acceptance-row"><span class="pill red">已驳回</span><span>${escapeHtml(card.rejection_reason)}</span></div>`
      : "";
    return `<div class="card-msg${selected}" data-root="${escapeHtml(card.root_id)}">
      <div class="card-top">
        <div class="card-icon ${pending ? "verify" : "delivery"}">${svgIcon(pending ? "verify" : "package")}</div>
        <div class="card-title-wrap">
          <div class="card-kicker">Delivery Bundle · ${escapeHtml(senderName)} · ${pending ? "Verify Ready · 待人工验收" : "交付汇总"}</div>
          <div class="card-title">${escapeHtml(card.title)}</div>
          <div class="card-note">${escapeHtml(POLICY_LABEL[acceptance.policy] || acceptance.policy)} · ${escapeHtml(ACCEPTANCE_LABEL[acceptance.state] || acceptance.state)}${acceptance.by ? `（${escapeHtml(acceptance.by)}）` : ""}</div>
        </div>
        <span class="pill ${pillClass}">${stateLabel}</span>
      </div>
      <div class="card-body">
        <div class="summary-text">${escapeHtml(card.summary)}</div>
        ${renderDeploymentBox(card.deployment)}
        ${renderArtifacts(card.artifacts)}
        ${renderChecks(card.checks)}
        ${rejectNote}
        <div class="acceptance-row">
          <span>验收策略：<strong>${escapeHtml(POLICY_LABEL[acceptance.policy] || acceptance.policy)}</strong></span>
          <span>·</span>
          <span>节点数：${escapeHtml(card.node_count)}</span>
          ${pending ? '<span>· 无人工操作时任务会保持待验收</span>' : ""}
        </div>
        <div class="card-actions">${actions.join("")}</div>
      </div>
    </div>`;
  }

  function renderConfirmCard(card, msg) {
    const senderName = (msg && msg.sender_name) || defaultAgentUser().name || "Agent";
    const hints = (card.hints || [])
      .map(
        (h) => `<button class="hint-chip" type="button" data-action="hint" data-text="${escapeHtml(h)}">${escapeHtml(h)}</button>`,
      )
      .join("");
    return `<div class="card-msg">
      <div class="card-top">
        <div class="card-icon confirm">${svgIcon("help")}</div>
        <div class="card-title-wrap">
          <div class="card-kicker">Confirm · ${escapeHtml(senderName)} · 先确认再执行</div>
          <div class="card-title">需要补充信息</div>
        </div>
        <span class="pill amber">待确认</span>
      </div>
      <div class="card-body">
        <div class="summary-text">${escapeHtml(card.question)}</div>
        <div class="hint-chips">${hints}</div>
      </div>
    </div>`;
  }

  const BUILTIN_AGENT_ALIASES = ["@agent", "@super-agent"];

  function memberMentionTokens(user) {
    if (!user) return [];
    const tokens = [`@${user.name}`];
    if (user.id === "u_agent") tokens.push("@超级助手", ...BUILTIN_AGENT_ALIASES);
    return [...new Set(tokens)];
  }

  function detectMentionIds(content, conv) {
    if (!content || !conv) return [];
    return conv.member_ids.filter((id) => {
      const user = userById(id);
      return user && memberMentionTokens(user).some((token) => content.includes(token));
    });
  }

  function renderMentionMarkup(content, conv, mentionIds) {
    const ids = new Set([...(Array.isArray(mentionIds) ? mentionIds : []), ...detectMentionIds(content, conv)]);
    const tokens = [];
    for (const id of ids) {
      const user = userById(id);
      if (!user) continue;
      for (const token of memberMentionTokens(user)) {
        if (content.includes(token)) tokens.push(escapeHtml(token));
      }
    }
    const unique = [...new Set(tokens)].sort((a, b) => b.length - a.length);
    if (!unique.length) return nl2br(content);
    const pattern = new RegExp(unique.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|"), "g");
    return escapeHtml(content)
      .replace(pattern, (match) => `<span class="mention">${match}</span>`)
      .replaceAll("\n", "<br>");
  }

  function renderAttachmentChip(a, removable) {
    const isImage = /^image\//.test(String((a && a.media_type) || ""));
    const idx = removable ? Number(a && a._idx) : -1;
    return `<span class="attach-chip" title="${escapeHtml((a && a.media_type) || "")}">${isImage ? "🖼️" : "📎"} ${escapeHtml((a && a.name) || "attachment")} <span class="attach-size">${escapeHtml(fmtBytes(a && a.size_bytes))}</span>${removable ? `<button type="button" data-remove-attach="${idx}" title="移除附件" aria-label="移除附件">✕</button>` : ""}</span>`;
  }

  function renderComposerAttachments() {
    const wrap = $("composer-attachments");
    if (!wrap) return;
    const list = state.pendingAttachments || [];
    if (!list.length) {
      wrap.innerHTML = "";
      wrap.classList.add("hidden");
      return;
    }
    wrap.classList.remove("hidden");
    wrap.innerHTML = list
      .map((a, i) => renderAttachmentChip({ ...a, _idx: i }, true))
      .join("");
  }

  function fileToDataUrl(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result || ""));
      reader.onerror = () => reject(new Error("读取文件失败"));
      reader.readAsDataURL(file);
    });
  }

  async function uploadPendingFiles(files) {
    const list = Array.from(files || []);
    if (!list.length) return;
    const MAX = 20 * 1024 * 1024;
    for (const file of list) {
      if (!file) continue;
      if (file.size > MAX) {
        toast(`${file.name} 超过 20MB 上限`);
        continue;
      }
      if ((state.pendingAttachments || []).length >= 4) {
        toast("单条消息最多 4 个附件");
        break;
      }
      try {
        const dataUrl = await fileToDataUrl(file);
        const att = await api("/api/uploads", {
          method: "POST",
          body: JSON.stringify({
            name: file.name || "attachment",
            media_type: file.type || "application/octet-stream",
            content_base64: dataUrl,
          }),
        });
        if (att && att.path) {
          state.pendingAttachments.push(att);
          renderComposerAttachments();
        }
      } catch (err) {
        toast(`上传 ${file.name || "附件"} 失败：${err.message}`);
      }
    }
  }

  function renderMessages() {
    const container = $("messages");
    const conv = activeConv();
    if (!conv) return;
    const list = messagesOf(conv.id);
    if (!list.length) {
      const display = convDisplay(conv);
      container.innerHTML = `<div class="empty-chat">
        <div class="big-emoji">${isAgentDirect(conv) ? "✨" : "💬"}</div>
        <h3>${escapeHtml(display.title)}</h3>
        <p>${isAgentDirect(conv) || hasAgent(conv) ? "直接描述你要完成的工作，超级助手会拆解 DAG、调度 worker 执行，并把可下载的产出物交给你。" : "开始聊天吧。"}</p>
      </div>`;
      return;
    }
    const dayLabel = (date) => {
      const now = new Date();
      const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
      const target = new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
      const diffDays = Math.round((today - target) / 86400000);
      if (diffDays === 0) return "今天";
      if (diffDays === 1) return "昨天";
      return `${date.getMonth() + 1}月${date.getDate()}日`;
    };
    const renderOne = (msg) => {
      if (msg.card) {
        if (msg.card.type === "work") return renderWorkCard(msg.card, msg);
        if (msg.card.type === "delivery") return renderDeliveryCard(msg.card, msg);
        if (msg.card.type === "confirm") return renderConfirmCard(msg.card, msg);
      }
      const mine = msg.sender_id === state.me;
      const user = userById(msg.sender_id);
      const avatarClass = mine ? "mine" : msg.sender_kind === "agent" || isAgentUser(user) ? "agent" : "human";
      const agentText = avatarClass === "agent" ? " agent-text" : "";
      const avatar = mine ? "我" : initials(user ? user.name : msg.sender_name);
      const senderName = mine ? "我" : user ? user.name : msg.sender_name;
      const atts = Array.isArray(msg.attachments) ? msg.attachments : [];
      const attHtml = atts.length
        ? `<div class="msg-attachments">${atts.map((a) => renderAttachmentChip(a, false)).join("")}</div>`
        : "";
      return `<div class="msg-row${mine ? " mine" : ""}">
          <div class="msg-avatar ${avatarClass}">${escapeHtml(avatar)}</div>
          <div class="msg-body">
            <div class="msg-meta">
              <span class="msg-sender">${escapeHtml(senderName)}</span>
              <span>${escapeHtml(fmtTime(msg.created_at))}</span>
            </div>
            <div class="bubble${agentText}">${renderMentionMarkup(msg.content, conv, msg.mentions)}</div>
            ${attHtml}
          </div>
        </div>`;
    };
    let lastDayKey = "";
    container.innerHTML = list
      .map((msg) => {
        let divider = "";
        const d = msg.created_at ? new Date(msg.created_at) : null;
        if (d && !Number.isNaN(d.getTime())) {
          const key = `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
          if (key !== lastDayKey) {
            lastDayKey = key;
            divider = `<div class="day-divider"><span>${escapeHtml(dayLabel(d))}</span></div>`;
          }
        }
        return divider + renderOne(msg);
      })
      .join("");
    container.scrollTop = container.scrollHeight;
  }

  function renderQuickPrompts() {
    const wrap = $("quick-prompts");
    const conv = activeConv();
    if (!conv) {
      wrap.innerHTML = "";
      updateMentionTrigger();
      return;
    }
    const input = $("composer-input");
    const agents = agentMembers(conv);
    if (isAgentDirect(conv)) {
      const agent = agents.find((a) => a.id === conv.member_ids.find((id) => id !== state.me)) || defaultAgentUser();
      const agentName = agent.name || "超级助手";
      const prompts = [
        "帮我调研 Rust Web 框架并输出对比报告",
        "帮我设计一个待办事项 API 并给出实现步骤",
        "人工验收：整理一份项目周报模板",
      ];
      wrap.innerHTML =
        `<span class="quick-label">试试：</span>` +
        prompts
          .map((p) => `<button class="quick-chip" type="button" data-action="quick" data-text="${escapeHtml(p)}">${escapeHtml(p)}</button>`)
          .join("");
      input.placeholder = `给${agentName}发消息，Enter 发送`;
      $("composer-hint").textContent = `${agentName}会区分 reply / confirm / plan：需要产出物时才拆解 DAG 并执行。Shift+Enter 换行。`;
    } else if (conv.kind === "group" && agents.length) {
      const primary = agents[0];
      const token = mentionToken(primary);
      const prompts = [
        `${token} 帮我调研 Rust Web 框架并输出对比报告`,
        `${token} 帮我设计一个待办事项 API 并给出实现步骤`,
      ];
      wrap.innerHTML =
        `<span class="quick-label">召唤 Agent：</span>` +
        prompts
          .map((p) => `<button class="quick-chip" type="button" data-action="quick" data-text="${escapeHtml(p)}">${escapeHtml(p)}</button>`)
          .join("");
      input.placeholder = "发消息… 输入 @ 可提及成员或 Agent";
      $("composer-hint").textContent =
        agents.length > 1
          ? `群聊中 @ 哪个 Agent 就触发哪个（当前 ${agents.map((a) => a.name).join("、")}）；@ 同事仅作提及。输入 @ 选择成员。`
          : `群聊中只有 @${primary.name} 的消息会触发 Agent；输入 @ 可选择成员，@ 同事仅作提及。Shift+Enter 换行。`;
    } else if (conv.kind === "group") {
      wrap.innerHTML = "";
      input.placeholder = "输入消息，Enter 发送";
      $("composer-hint").textContent = "普通群聊：成员可以正常对话。点右上角「成员」可添加同事或 Agent。Shift+Enter 换行。";
    } else {
      wrap.innerHTML = "";
      input.placeholder = "输入消息，Enter 发送";
      $("composer-hint").textContent = "普通单聊。Shift+Enter 换行。";
    }
    updateMentionTrigger();
  }

  // -------------------------------------------------------------------------
  // Live runtime + interactive DAG graph
  // -------------------------------------------------------------------------

  const ROLE_LABEL = { planner: "Planner Agent", worker: "Worker Agent" };
  const PHASE_LABEL = {
    queued: "排队中",
    running: "Agent 执行中",
    collecting: "收集产物",
    deploying: "部署服务",
    done: "已结束",
  };

  function truncateText(text, max) {
    const s = String(text == null ? "" : text).replace(/\s+/g, " ").trim();
    return s.length > max ? `${s.slice(0, Math.max(0, max - 1))}…` : s;
  }

  function formatDuration(ms) {
    if (ms == null) return "-";
    const s = Math.max(0, Number(ms) / 1000);
    if (s < 60) return `${s.toFixed(1)}s`;
    const m = Math.floor(s / 60);
    return `${m}m${String(Math.floor(s % 60)).padStart(2, "0")}s`;
  }

  function safeId(value) {
    return String(value || "x").replace(/[^a-zA-Z0-9_-]/g, "_");
  }

  function fmtClock(iso) {
    if (!iso) return "-";
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return String(iso);
    return d.toLocaleTimeString([], { hour12: false });
  }

  function estimateRemaining(nodes, root) {
    const list = nodes || [];
    const done = list.filter((n) => nodeStatusForCss(n.status) === "done");
    const remaining = list.filter((n) => ["pending", "blocked", "ready", "running"].includes(nodeStatusForCss(n.status)));
    if (!remaining.length || !done.length) return null;
    const durations = done.map((n) => Number(n.duration_ms || n.elapsed_ms || 0)).filter((v) => v > 0);
    if (!durations.length) return null;
    const avg = durations.reduce((a, b) => a + b, 0) / durations.length;
    const parallel = Math.max(1, Number(root && root.max_parallel) || 1);
    const running = list.filter((n) => nodeStatusForCss(n.status) === "running").length;
    // Remaining work split across up to `parallel` slots; already-running nodes
    // occupy slots, so serialize the overflow.
    const slots = Math.min(parallel, Math.max(1, remaining.length));
    const activeLeft = Math.max(0, (running ? 1 : 0));
    const estimate = avg * Math.max(1, Math.ceil(remaining.length / slots) - (activeLeft ? 0.3 : 0));
    return Math.max(0, estimate);
  }

  function runtimeRoots() {
    return (state.runtime && state.runtime.roots) || [];
  }

  function runtimeRoot(rootId) {
    return runtimeRoots().find((root) => root.id === rootId) || null;
  }

  function runtimeLiveRuns() {
    const rt = state.runtime || {};
    if (rt.gateway_live && Array.isArray(rt.gateway_live.runs)) return rt.gateway_live.runs;
    return Array.isArray(rt.live_runs) ? rt.live_runs : [];
  }

  function mapRuntimeNode(node) {
    const result = node.result || {};
    return {
      key: node.key,
      title: node.title || node.key,
      description: node.description || "",
      instruction: node.instruction || "",
      kind: node.kind || "",
      status: node.status || "pending",
      attempt: node.attempt || 0,
      deps: node.deps || [],
      ticket_code: node.ticket_code || null,
      summary: result.summary || null,
      error: node.last_error || null,
      artifacts: result.artifacts || [],
      checks: result.checks || [],
      trace: result.trace || [],
      output: result.output || null,
      live: node.live || null,
      executing: node.executing || null,
      planned_agent: node.planned_agent || null,
      elapsed_ms: node.elapsed_ms != null ? node.elapsed_ms : null,
      started_at: node.started_at || null,
      finished_at: node.finished_at || null,
      duration_ms: node.duration_ms != null ? node.duration_ms : null,
    };
  }

  function mapCardNode(node) {
    return {
      key: node.key,
      title: node.title || node.key,
      description: node.description || "",
      instruction: "",
      kind: "",
      status: node.status || "blocked",
      attempt: node.attempt || 0,
      deps: node.depends_on || [],
      ticket_code: node.ticket_code || null,
      ticket_id: node.ticket_id || null,
      summary: node.summary || null,
      error: null,
      artifacts: [],
      checks: [],
      trace: node.trace || [],
      output: null,
      live: null,
      executing: null,
      planned_agent: null,
      elapsed_ms: null,
      started_at: null,
      finished_at: null,
      duration_ms: null,
    };
  }

  function nodeStatusForCss(status) {
    const s = String(status || "pending");
    if (["pending", "blocked", "ready", "running", "done", "failed", "cancelled"].includes(s)) return s;
    return "pending";
  }

  function statusPillClass(status) {
    if (status === "done") return "green";
    if (status === "running") return "amber";
    if (status === "failed") return "red";
    if (status === "ready") return "blue";
    if (status === "cancelled") return "gray";
    return "gray";
  }

  function dagLayout(nodes) {
    const W = 186;
    const H = 78;
    const GAP_X = 52;
    const GAP_Y = 14;
    const PAD = 18;
    const list = (nodes || []).filter((n) => n && n.key);
    const byKey = new Map(list.map((n) => [n.key, n]));
    const cache = new Map();
    function layerOf(key, seen) {
      if (cache.has(key)) return cache.get(key);
      if (seen.has(key)) return 0;
      seen.add(key);
      const node = byKey.get(key);
      const deps = (node && Array.isArray(node.deps) ? node.deps : []).filter((d) => byKey.has(d));
      const layer = deps.length ? 1 + Math.max(...deps.map((d) => layerOf(d, seen))) : 0;
      cache.set(key, layer);
      seen.delete(key);
      return layer;
    }
    const layers = [];
    for (const node of list) {
      const l = layerOf(node.key, new Set());
      if (!layers[l]) layers[l] = [];
      layers[l].push(node);
    }
    const actualLayers = layers.filter(Boolean);
    const maxRows = Math.max(1, ...actualLayers.map((l) => l.length));
    const width = PAD * 2 + actualLayers.length * W + Math.max(0, actualLayers.length - 1) * GAP_X;
    const height = PAD * 2 + maxRows * H + Math.max(0, maxRows - 1) * GAP_Y;
    const pos = new Map();
    actualLayers.forEach((layer, col) => {
      const offsetY = ((maxRows - layer.length) * (H + GAP_Y)) / 2;
      layer.forEach((node, row) => {
        pos.set(node.key, {
          x: PAD + col * (W + GAP_X),
          y: PAD + offsetY + row * (H + GAP_Y),
          w: W,
          h: H,
          col,
          row,
        });
      });
    });
    return { list, byKey, pos, width, height, metrics: { W, H, GAP_X, GAP_Y, PAD } };
  }

  function renderDagSvg(nodes, opts = {}) {
    const list = (nodes || []).filter((n) => n && n.key);
    if (!list.length) return "";
    const layout = dagLayout(list);
    const { byKey, pos, width, height, metrics } = layout;
    const scope = opts.scope || "insp";
    const zoom = opts.zoom != null ? opts.zoom : state.dagZoom[scope] || 1;
    const markerId = `${opts.markerId || "dag"}-arrow`;
    const rootIdAttr = escapeHtml(opts.rootId || "");
    const selectedKey = opts.selectedKey || null;
    const edges = [];
    for (const node of list) {
      const target = pos.get(node.key);
      const deps = (node.deps || []).filter((d) => byKey.has(d));
      for (const dep of deps) {
        const source = pos.get(dep);
        if (!source || !target) continue;
        const x1 = source.x + source.w;
        const y1 = source.y + source.h / 2;
        const x2 = target.x;
        const y2 = target.y + target.h / 2;
        const dx = Math.max(30, (x2 - x1) * 0.45);
        const targetStatus = nodeStatusForCss(node.status);
        let edgeClass = "idle";
        if (targetStatus === "running") edgeClass = "active";
        else if (targetStatus === "done") edgeClass = "done";
        else if (targetStatus === "failed") edgeClass = "failed";
        const d = `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
        edges.push(`<path class="dag-edge ${edgeClass}" d="${d}" marker-end="url(#${markerId})" />`);
      }
    }
    const nodeHtml = list
      .map((node) => {
        const p = pos.get(node.key);
        const status = nodeStatusForCss(node.status);
        const live = node.live;
        const acp = live && live.acp ? live.acp : null;
        const selected = selectedKey && selectedKey === node.key;
        const running = status === "running";
        const metaParts = [];
        if (node.ticket_code) metaParts.push(node.ticket_code);
        if (node.kind) metaParts.push(node.kind);
        if (node.attempt > 1) metaParts.push(`第${node.attempt}次`);
        const elapsedMs = live && live.elapsed_ms != null ? live.elapsed_ms : node.elapsed_ms;
        const liveHint = running
          ? ` · ${formatDuration(elapsedMs)}${live && live.tool_calls ? ` · 工具${live.tool_calls}` : ""}`
          : node.status === "done" && (node.duration_ms != null || elapsedMs != null)
            ? ` · ${formatDuration(node.duration_ms != null ? node.duration_ms : elapsedMs)}`
            : "";
        const title = truncateText(node.title || node.key, 15);
        const sub = truncateText(metaParts.join(" · ") || node.key, 18);
        const statusText =
          running && acp && acp.activity
            ? truncateText(acp.activity, 12)
            : statusLabelFor(node.status);
        const titleAttr = `${node.title || node.key} · ${statusLabelFor(node.status)}${live && live.activity ? ` · ${live.activity}` : ""}`;
        return `<g class="dag-node status-${status}${running ? " is-running" : ""}${selected ? " selected" : ""}" data-dag-node="${escapeHtml(node.key)}" data-dag-root="${rootIdAttr}" tabindex="0" role="button" aria-label="${escapeHtml(titleAttr)}">
          <title>${escapeHtml(titleAttr)}</title>
          <rect class="dag-box" x="${p.x}" y="${p.y}" width="${p.w}" height="${p.h}" rx="13" />
          <circle class="dag-dot" cx="${p.x + 18}" cy="${p.y + 22}" r="5.5" />
          <text class="dag-icon" x="${p.x + 18}" y="${p.y + 26}" text-anchor="middle">${escapeHtml(nodeIcon(status))}</text>
          <text class="dag-title" x="${p.x + 32}" y="${p.y + 26}">${escapeHtml(title)}</text>
          <text class="dag-sub" x="${p.x + 14}" y="${p.y + 48}">${escapeHtml(sub)}</text>
          <text class="dag-status-text" x="${p.x + 14}" y="${p.y + 65}">${escapeHtml(statusText)}</text>
          <text class="dag-live-text" x="${p.x + p.w - 12}" y="${p.y + 65}" text-anchor="end">${escapeHtml(liveHint)}</text>
        </g>`;
      })
      .join("");
    return `<div class="dag-wrap" style="--dag-zoom:${zoom}">
      <div class="dag-shell" data-dag-scope="${escapeHtml(scope)}">
        <div class="dag-toolbar">
          <span class="dag-toolbar-label">DAG</span>
          <button type="button" class="dag-tool" data-dag-zoom="out" data-dag-scope="${escapeHtml(scope)}" title="缩小（Ctrl+滚轮）">−</button>
          <span class="dag-zoom-label">${Math.round(zoom * 100)}%</span>
          <button type="button" class="dag-tool" data-dag-zoom="in" data-dag-scope="${escapeHtml(scope)}" title="放大（Ctrl+滚轮）">＋</button>
          <button type="button" class="dag-tool" data-dag-zoom="fit" data-dag-scope="${escapeHtml(scope)}" title="适应容器宽度">适应</button>
          <button type="button" class="dag-tool" data-dag-zoom="reset" data-dag-scope="${escapeHtml(scope)}" title="恢复 100%">100%</button>
          <span class="dag-toolbar-hint">Ctrl+滚轮缩放 · 拖拽平移 · 点击节点</span>
        </div>
        <div class="dag-scroll" data-dag-scroll="${escapeHtml(scope)}" data-dag-width="${width}">
          <svg class="dag-svg" xmlns="http://www.w3.org/2000/svg" width="${Math.round(width * zoom)}" height="${Math.round(height * zoom)}" viewBox="0 0 ${width} ${height}" style="--dag-base-w:${width}" role="img" aria-label="任务 DAG 运行图">
            <defs>
              <marker id="${markerId}" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
                <path d="M 0 0 L 10 5 L 0 10 z" fill="#98a6bd"></path>
              </marker>
            </defs>
            ${edges.join("")}
            ${nodeHtml}
          </svg>
        </div>
      </div>
    </div>`;
  }

  function rerenderDagScope(scope) {
    if (scope === "insp") {
      renderInspector();
    } else {
      renderRuntimeOverlay();
    }
  }

  function setDagZoom(scope, next) {
    const clamped = Math.max(0.3, Math.min(2.5, Math.round(next * 100) / 100));
    state.dagZoom[scope] = clamped;
    rerenderDagScope(scope);
  }

  function handleDagZoomClick(btn) {
    const scope = btn.getAttribute("data-dag-scope") || "insp";
    const op = btn.getAttribute("data-dag-zoom");
    const cur = state.dagZoom[scope] || 1;
    if (op === "in") setDagZoom(scope, cur + 0.15);
    else if (op === "out") setDagZoom(scope, cur - 0.15);
    else if (op === "reset") setDagZoom(scope, 1);
    else if (op === "fit") {
      const shell = btn.closest(".dag-shell");
      const scroll = shell ? shell.querySelector(".dag-scroll") : null;
      const baseWidth = scroll ? Number(scroll.getAttribute("data-dag-width") || 0) : 0;
      const avail = scroll ? Math.max(120, scroll.clientWidth - 8) : 0;
      const next = baseWidth && avail ? avail / baseWidth : 1;
      setDagZoom(scope, Math.max(0.3, Math.min(1.5, next)));
    }
  }

  function statusLabelFor(status) {
    const s = String(status || "pending");
    if (s === "pending") return "待执行";
    return NODE_LABEL[s] || s;
  }

  function renderDagLegend() {
    const items = [
      ["pending", "待执行"],
      ["ready", "就绪"],
      ["running", "执行中"],
      ["done", "完成"],
      ["failed", "失败"],
      ["cancelled", "已取消"],
    ];
    return `<div class="dag-legend">${items
      .map(([s, label]) => `<span class="dag-legend-item"><span class="dag-legend-dot status-${s}"></span>${label}</span>`)
      .join("")}</div>`;
  }

  function renderToolsHtml(steps) {
    if (!Array.isArray(steps) || !steps.length) return "";
    return `<div class="rt-tool-list">${steps
      .map((step) => {
        const status = step.status || (step.ok ? "completed" : "failed");
        const icon = status === "completed" || step.ok === true ? "✓" : status === "failed" ? "✗" : status === "in_progress" ? "◌" : "○";
        const ms = step.duration_ms != null ? ` · ${step.duration_ms}ms` : "";
        return `<div class="rt-tool-step ${escapeHtml(status)}">
          <span class="rt-tool-icon">${icon}</span>
          <span class="rt-tool-name">${escapeHtml(step.tool || "tool")}</span>
          <span class="rt-tool-summary" title="${escapeHtml(step.summary || "")}">${escapeHtml(truncateText(step.summary || "", 70))}${escapeHtml(ms)}</span>
        </div>`;
      })
      .join("")}</div>`;
  }

  function renderEventsHtml(events, max = 12) {
    if (!Array.isArray(events) || !events.length) return "";
    const shown = events.slice(-max);
    return `<div class="rt-event-list">${shown
      .map((evt) => {
        const kind = evt.kind || evt.type || "event";
        return `<div class="rt-event-item">
          <span class="rt-event-time">${escapeHtml(fmtTime(evt.at || evt.created_at))}</span>
          <span class="rt-event-kind">${escapeHtml(kind)}</span>
          <span class="rt-event-text">${escapeHtml(truncateText(evt.text || evt.summary || "", 180))}</span>
        </div>`;
      })
      .join("")}</div>`;
  }

  function renderGatewayLiveHtml(live) {
    if (!live) return "";
    const acp = live.acp || {};
    const status = live.status || "running";
    const phase = live.phase || acp.status || "running";
    const toolSteps = acp.tool_steps || [];
    const combinedEvents = []
      .concat(Array.isArray(acp.events) ? acp.events : [])
      .concat(
        Array.isArray(live.events)
          ? live.events.map((evt) => ({ at: evt.at, kind: "gateway", text: evt.text }))
          : [],
      )
      .sort((a, b) => String(a.at || "").localeCompare(String(b.at || "")));
    const lastText = String(acp.last_text || live.last_text || "").trim();
    const elapsed = live.elapsed_ms != null ? live.elapsed_ms : acp.elapsed_ms;
    const agentLabel = `acp:${live.agent || acp.agent || "?"}${live.model ? ` · ${live.model}` : ""}`;
    const tokens =
      acp.context_tokens != null
        ? `${acp.context_tokens}${acp.context_window ? ` / ${acp.context_window}` : ""} tokens`
        : "";
    const metaParts = [
      live.acp_session_id || acp.acp_session_id ? `session ${live.acp_session_id || acp.acp_session_id}` : "",
      acp.agent_name || acp.agent_version ? `${acp.agent_name || ""}${acp.agent_version ? ` v${acp.agent_version}` : ""}` : "",
      tokens,
      `输出 ${acp.output_chars != null ? acp.output_chars : live.output_chars || 0} 字`,
      `工具 ${acp.tool_count != null ? acp.tool_count : (live.tool_calls || 0)} 次${acp.active_tools ? `（${acp.active_tools} 个进行中）` : ""}`,
    ].filter(Boolean);
    return `<div class="rt-live-block ${escapeHtml(status)}">
      <div class="rt-live-meta-line">${metaParts.map((m) => `<span>${escapeHtml(m)}</span>`).join("")}</div>
      <div class="rt-activity">${status === "running" ? '<span class="rt-spinner"></span>' : ""}<span>${escapeHtml(live.activity || acp.activity || PHASE_LABEL[phase] || phase || "")}</span></div>
      ${renderToolsHtml(toolSteps)}
      ${
        lastText
          ? `<div class="rt-stream-wrap"><div class="rt-stream-label">Agent 实时输出（末尾片段）</div><pre class="rt-stream">${escapeHtml(lastText)}</pre></div>`
          : ""
      }
      ${combinedEvents.length ? `<details class="rt-details" open><summary>执行事件（${combinedEvents.length}）</summary>${renderEventsHtml(combinedEvents, 16)}</details>` : ""}
      ${live.error || acp.error ? `<div class="rt-error">${escapeHtml(live.error || acp.error)}</div>` : ""}
      ${live.summary ? `<div class="rt-summary-line">结果：${escapeHtml(truncateText(live.summary, 220))}</div>` : ""}
    </div>`;
  }

  function renderNodeDetail(node) {
    const status = nodeStatusForCss(node.status);
    const live = node.live;
    const executing = node.executing;
    const agentBits = [];
    if (live && live.agent) {
      agentBits.push(`<span class="agent-chip">acp:${escapeHtml(live.agent)}</span>`);
      if (live.model) agentBits.push(`<span class="agent-chip soft">${escapeHtml(live.model)}</span>`);
      if (live.acp_session_id || (live.acp && live.acp.acp_session_id)) {
        agentBits.push(`<span class="agent-chip soft">${escapeHtml(live.acp_session_id || live.acp.acp_session_id)}</span>`);
      }
    } else if (executing && executing.definition_id) {
      agentBits.push(`<span class="agent-chip">${escapeHtml(executing.definition_id)}</span>`);
      if (executing.runtime) agentBits.push(`<span class="agent-chip soft">${escapeHtml(executing.runtime)}</span>`);
    } else if (node.planned_agent && node.planned_agent.definition_id) {
      agentBits.push(`<span class="agent-chip soft">计划 ${escapeHtml(node.planned_agent.definition_id)}</span>`);
    }
    const timingBits = [];
    if (node.started_at) timingBits.push(`开始 ${fmtClock(node.started_at)}`);
    if (node.finished_at) timingBits.push(`结束 ${fmtClock(node.finished_at)}`);
    const elapsedShown = status === "running" ? node.elapsed_ms : node.duration_ms != null ? node.duration_ms : node.elapsed_ms;
    if (elapsedShown != null) timingBits.push(`${status === "running" ? "已运行" : "耗时"} ${formatDuration(elapsedShown)}`);
    return `<div class="node-detail" data-node-detail="${escapeHtml(node.key)}">
      <div class="node-detail-head">
        <div class="node-detail-title">${escapeHtml(node.title || node.key)}</div>
        <span class="pill ${statusPillClass(status)}">${escapeHtml(statusLabelFor(status))}</span>
      </div>
      <div class="node-detail-meta">
        key <code>${escapeHtml(node.key)}</code>${node.kind ? ` · ${escapeHtml(node.kind)}` : ""}${node.ticket_code ? ` · ${escapeHtml(node.ticket_code)}` : ""}${node.attempt ? ` · attempt ${node.attempt}` : ""}
      </div>
      ${timingBits.length ? `<div class="node-timing">${timingBits.map((t) => `<span>${escapeHtml(t)}</span>`).join("")}</div>` : ""}
      ${agentBits.length ? `<div class="node-agent-line">执行 Agent：${agentBits.join(" ")}</div>` : ""}
      ${node.deps && node.deps.length ? `<div class="node-deps">依赖：${node.deps.map((d) => `<code>${escapeHtml(d)}</code>`).join(" ")}</div>` : ""}
      ${node.instruction ? `<div class="node-instruction"><div class="node-sub-label">节点指令</div><div class="node-instruction-text">${nl2br(node.instruction)}</div></div>` : node.description ? `<div class="node-instruction"><div class="node-sub-label">说明</div><div class="node-instruction-text">${nl2br(node.description)}</div></div>` : ""}
      ${node.error ? `<div class="rt-error">错误：${escapeHtml(node.error)}</div>` : ""}
      ${live ? renderGatewayLiveHtml(live) : ""}
      ${node.summary ? `<div class="node-result-summary"><div class="node-sub-label">结果摘要</div>${escapeHtml(node.summary)}</div>` : ""}
      ${node.artifacts && node.artifacts.length ? `<div class="node-sub-label">产物（${node.artifacts.length}）</div>${renderArtifacts(node.artifacts, false)}` : ""}
      ${node.checks && node.checks.length ? `<div class="node-sub-label">检查（${node.checks.filter((c) => c.passed).length}/${node.checks.length} 通过）</div>${renderChecks(node.checks, false)}` : ""}
      ${node.trace && node.trace.length ? `<div class="node-sub-label">工具 trace（${node.trace.length} 步）</div>${renderTraceChips(node.trace, 20)}` : ""}
      ${node.output && Object.keys(node.output).length ? `<details class="rt-details"><summary>执行输出 JSON</summary><pre class="rt-json">${escapeHtml(JSON.stringify(node.output, null, 2))}</pre></details>` : ""}
    </div>`;
  }

  function renderLiveRunCard(run) {
    const status = run.status || "running";
    const phase = run.phase || "running";
    const scope =
      run.kind === "planner"
        ? `会话 <code>${escapeHtml(run.conversation_id || "-")}</code>${run.trigger_id ? ` · trigger ${escapeHtml(run.trigger_id)}` : ""}`
        : `任务 <code>${escapeHtml(run.root_work_item_id || "-")}</code> · 节点 <strong>${escapeHtml(run.node_title || run.node_key || "")}</strong> <code>${escapeHtml(run.node_key || "")}</code>${run.attempt ? ` · attempt ${run.attempt}` : ""}`;
    return `<div class="rt-live-card ${escapeHtml(status)}">
      <div class="rt-live-head">
        <span class="rt-kind-badge ${escapeHtml(run.kind || "worker")}">${run.kind === "planner" ? "PLANNER" : "WORKER"}</span>
        <span class="rt-live-agent">acp:${escapeHtml(run.agent || "?")}${run.model ? ` · ${escapeHtml(run.model)}` : ""}</span>
        <span class="pill ${status === "error" ? "red" : status === "done" ? "green" : "amber"}">${escapeHtml(PHASE_LABEL[phase] || phase)}</span>
        <span class="rt-elapsed">${formatDuration(run.elapsed_ms)}</span>
      </div>
      <div class="rt-live-scope">${scope}</div>
      ${renderGatewayLiveHtml(run)}
    </div>`;
  }

  function renderAgentsSection() {
    const rt = state.runtime || {};
    const agents = rt.agents || [];
    const definitions = rt.definitions || [];
    const defsByRuntime = {};
    for (const def of definitions) {
      if (!defsByRuntime[def.runtime]) defsByRuntime[def.runtime] = [];
      defsByRuntime[def.runtime].push(def);
    }
    if (!agents.length && !definitions.length) {
      return `<div class="rt-empty-inline">暂无已注册的 Agent（检查 orchestrator 的 ACP gateway 配置）。</div>`;
    }
    const agentCards = agents
      .map((agent) => {
        const health = agent.health || {};
        const defs = defsByRuntime[agent.id] || [];
        return `<div class="rt-agent-card">
          <div class="rt-agent-head">
            <span class="rt-health-dot ${health.ok ? "ok" : "down"}"></span>
            <strong>${escapeHtml(agent.name || agent.id)}</strong>
            <span class="pill ${health.ok ? "green" : "red"}">${health.ok ? "在线" : "异常"}</span>
            <span class="rt-agent-id">${escapeHtml(agent.id)}</span>
          </div>
          <div class="rt-agent-meta">
            <span>kind: ${escapeHtml(agent.kind || "-")}</span>
            <span>agent: ${escapeHtml(agent.agent || "-")}</span>
            ${agent.endpoint ? `<span>endpoint: ${escapeHtml(agent.endpoint)}</span>` : ""}
            ${health.detail ? `<span>健康：${escapeHtml(health.detail)}</span>` : ""}
          </div>
          ${
            defs.length
              ? `<div class="rt-defs">${defs
                  .map(
                    (def) => `<div class="rt-def-item">
                      <span class="rt-kind-badge ${escapeHtml(def.role)}">${escapeHtml(ROLE_LABEL[def.role] || def.role)}</span>
                      <span class="rt-def-id">${escapeHtml(def.id)}</span>
                      <span class="rt-def-meta">runtime ${escapeHtml(def.runtime)} · agent ${escapeHtml(def.agent)}${def.model ? ` · model ${escapeHtml(def.model)}` : ""} · shared_context=${def.shared_context ? "true" : "false"}</span>
                      ${
                        def.instructions
                          ? `<details class="rt-def-inst-details" open><summary>Persona / 指令（${def.instructions.length} 字，注入 ACP agent prompt）</summary><div class="rt-def-inst">${nl2br(def.instructions)}</div></details>`
                          : `<span class="rt-def-inst">（未配置额外指令，使用 gateway prompt 契约）</span>`
                      }
                    </div>`,
                  )
                  .join("")}</div>`
              : ""
          }
        </div>`;
      })
      .join("");
    const ps = rt.persona_sources || {};
    return `${agentCards}
      <div class="rt-persona-note">
        <div class="rt-persona-title">Persona / 人设如何生效</div>
        <div class="rt-inline-note">Planner 人设来源：<strong>${escapeHtml(ps.planner || "内置默认 Planner 人设")}</strong> · Worker 人设来源：<strong>${escapeHtml(ps.worker || "内置默认 Worker 人设")}</strong></div>
        <div class="rt-inline-note">${escapeHtml(ps.injection || "AgentDefinition.instructions → 请求 instructions → acp-gateway 注入 ACP agent prompt")}</div>
        <div class="rt-inline-note">如需自定义 opencode 人设：设置环境变量 <code>PLANNER_INSTRUCTIONS</code> / <code>WORKER_INSTRUCTIONS</code>（全局覆盖，重启 start-all 生效），或用 <code>ACP_AGENTS_CONFIG</code> 给某个 agent 单独配 <code>instructions</code>；也可以修改 opencode 自己的 AGENTS.md，但本系统不依赖它。</div>
      </div>
      <div class="rt-inline-note">默认执行绑定：<code>${escapeHtml(rt.default_agent || "-")}</code>${(rt.fallbacks || []).length ? ` · fallbacks: ${escapeHtml((rt.fallbacks || []).join(" → "))}` : " · 无 fallback"} · Agent SPI <code>${escapeHtml(rt.spi || "-")}</code> · driver <code>${escapeHtml(rt.driver || "-")}</code></div>`;
  }

  function renderSharedContextHtml(entries) {
    if (!Array.isArray(entries) || !entries.length) return "";
    return `<details class="rt-details"><summary>共享上下文（${entries.length} 条）</summary>
      <div class="rt-context-list">${entries
        .slice()
        .reverse()
        .map(
          (entry) => `<div class="rt-context-item">
            <div class="rt-context-head"><span class="rt-context-author">${escapeHtml(entry.author || "")}</span><span class="rt-context-kind">${escapeHtml(entry.kind || "")}</span>${entry.node_key ? `<span class="rt-context-node">node=${escapeHtml(entry.node_key)}</span>` : ""}<span class="rt-context-time">${escapeHtml(fmtTime(entry.at))}</span></div>
            <div class="rt-context-text">${nl2br(entry.text || "")}</div>
          </div>`,
        )
        .join("")}</div>
    </details>`;
  }

  function renderTaskCard(root, opts = {}) {
    const nodes = (root.nodes || []).map((n) => ({ ...mapRuntimeNode(n), _raw: n }));
    const done = nodes.filter((n) => nodeStatusForCss(n.status) === "done").length;
    const runningNode = nodes.find((n) => nodeStatusForCss(n.status) === "running");
    const stateKey = root.state || "running";
    const pillClass = ROOT_STATE_PILL[stateKey] || "gray";
    const selectedKey = opts.selectedKey || null;
    const selectedNode = selectedKey ? nodes.find((n) => n.key === selectedKey) : null;
    const plannerLabel = plannerLabelFor(root.plan_source);
    const rootElapsed = root.elapsed_ms != null ? root.elapsed_ms : null;
    const isActiveTask = ["running", "verifying"].includes(stateKey);
    const etaMs = isActiveTask ? estimateRemaining(nodes, root) : null;
    const rootStarted = root.started_at || root.created_at;
    const timingText = `${
      stateKey === "running" ? "已运行" : stateKey === "verifying" ? "等待验收 · 总耗时" : "总耗时"
    } ${formatDuration(rootElapsed)}${
      rootStarted ? ` · 开始 ${fmtClock(rootStarted)}` : ""
    }${root.finished_at ? ` · 结束 ${fmtClock(root.finished_at)}` : ""}${
      stateKey === "running"
        ? etaMs != null
          ? ` · 预计剩余约 ${formatDuration(etaMs)}（按已完成节点平均耗时估算）`
          : " · 预计剩余：等待首个节点完成后估算"
        : ""
    }`;
    const liveForRoot = runtimeLiveRuns().filter((run) => run.root_work_item_id === root.id && run.status === "running");
    const liveSummary = liveForRoot.length
      ? liveForRoot
          .map((run) => `<span class="agent-chip">acp:${escapeHtml(run.agent || "?")}${run.node_key ? ` · ${escapeHtml(run.node_key)}` : ""}</span>`)
          .join(" ")
      : "";
    return `<div class="rt-task ${escapeHtml(stateKey)}" data-rt-root="${escapeHtml(root.id)}">
      <div class="rt-task-head">
        <div class="rt-task-title-wrap">
          <div class="rt-task-title">${root.ticket_code ? `<span class="ticket-tag root">${escapeHtml(root.ticket_code)}</span>` : ""}${escapeHtml(root.title || root.id)}</div>
          <div class="rt-task-meta">root ${escapeHtml(root.id)} · ${escapeHtml(POLICY_LABEL[root.acceptance] || root.acceptance || "")} · ${escapeHtml(done)}/${nodes.length} 节点完成${root.max_parallel ? ` · max_parallel ${root.max_parallel}` : ""}${plannerLabel ? ` · ${escapeHtml(plannerLabel)}` : ""}</div>
          <div class="rt-task-timing">⏱ ${escapeHtml(timingText)}</div>
          ${root.plan_rationale ? `<div class="rt-task-rationale" title="${escapeHtml(root.plan_rationale)}">${escapeHtml(truncateText(root.plan_rationale, 200))}</div>` : ""}
          ${root.plan_assumptions && root.plan_assumptions.length ? `<div class="rt-task-assumptions">假设：${escapeHtml(root.plan_assumptions.join("；"))}</div>` : ""}
        </div>
        <div class="rt-task-side">
          <span class="pill ${pillClass}">${escapeHtml(ROOT_STATE_LABEL[stateKey] || stateKey)}</span>
          <button class="small-btn" type="button" data-action="rt-open-root" data-root="${escapeHtml(root.id)}">在右侧工作台查看 →</button>
        </div>
      </div>
      <div class="rt-task-agents">
        <span class="rt-label">执行 Agent</span>
        <span class="agent-chip soft">planner ${escapeHtml(root.plan_source || "acp:opencode")}</span>
        <span class="agent-chip soft">${escapeHtml((nodes[0] && nodes[0].planned_agent && nodes[0].planned_agent.definition_id) || "worker:opencode")}</span>
        ${liveSummary}
        ${runningNode ? `<span class="rt-running-hint"><span class="rt-spinner"></span>正在执行：${escapeHtml(runningNode.title)}</span>` : ""}
      </div>
      ${renderDagLegend()}
      ${renderDagSvg(nodes, { selectedKey, markerId: `rt-${safeId(root.id)}`, rootId: root.id, scope: "rt" })}
      ${selectedNode ? renderNodeDetail(selectedNode) : `<div class="dag-hint">点击 DAG 节点查看执行 Agent、节点指令、实时工具调用、产物与检查结果</div>`}
      ${renderSharedContextHtml(root.shared_context)}
      ${
        root.bundle
          ? `<details class="rt-details"><summary>交付汇总 · ${escapeHtml(root.bundle.summary || "")}</summary>
              ${root.bundle.artifacts && root.bundle.artifacts.length ? renderArtifacts(root.bundle.artifacts) : ""}
              ${root.bundle.checks && root.bundle.checks.length ? renderChecks(root.bundle.checks) : ""}
            </details>`
          : ""
      }
    </div>`;
  }

  function stopReplay() {
    if (state.replayTimer) {
      clearInterval(state.replayTimer);
      state.replayTimer = null;
    }
    state.replayPlaying = false;
  }

  function renderViewTabs() {
    const tabs = [
      ["tasks", "任务视图", "Agent 池 · 执行实况 · 任务 DAG"],
      ["agents", "Agent 视角", "按 Agent 聚合运行与负责节点"],
      ["replay", "运行回放", "按审计事件回放 DAG 状态"],
    ];
    return `<div class="rt-tabs">${tabs
      .map(
        ([id, label, hint]) =>
          `<button type="button" class="rt-tab${state.rtView === id ? " active" : ""}" data-action="rt-view" data-view="${id}">${label}<span>${hint}</span></button>`,
      )
      .join("")}</div>`;
  }

  function agentLabel(agent) {
    return agent ? `acp:${agent}` : "acp:?";
  }

  function renderAgentPerspective() {
    const rt = state.runtime || {};
    const liveRuns = runtimeLiveRuns();
    const roots = runtimeRoots();
    const agents = new Set();
    for (const a of rt.agents || []) {
      const id = a.agent || String(a.id || "").replace(/^acp:/, "");
      if (id) agents.add(id);
    }
    for (const run of liveRuns) if (run.agent) agents.add(run.agent);
    for (const root of roots) {
      for (const node of root.nodes || []) {
        const agent =
          (node.live && node.live.agent) ||
          (node.executing && node.executing.agent) ||
          (node.planned_agent && node.planned_agent.agent);
        if (agent) agents.add(agent);
      }
    }
    const list = [...agents].sort();
    let activeFilter = state.rtAgentFilter || "all";
    if (activeFilter !== "all" && !list.includes(activeFilter)) activeFilter = "all";
    const chips = `<div class="rt-agent-filter">
      <button type="button" class="${activeFilter === "all" ? "active" : ""}" data-action="rt-agent-filter" data-agent="all">全部 Agent（${list.length}）</button>
      ${list
        .map(
          (agent) =>
            `<button type="button" class="${activeFilter === agent ? "active" : ""}" data-action="rt-agent-filter" data-agent="${escapeHtml(agent)}">acp:${escapeHtml(agent)}</button>`,
        )
        .join("")}
    </div>`;
    const selected = activeFilter === "all" ? list : [activeFilter];
    if (!selected.length) return `${chips}<div class="rt-empty-inline">暂无 Agent 执行信息。</div>`;
    const cards = selected
      .map((agent) => {
        const descriptor = (rt.agents || []).find(
          (a) => (a.agent || String(a.id || "").replace(/^acp:/, "")) === agent,
        );
        const health = (descriptor && descriptor.health) || {};
        const defs = (rt.definitions || []).filter((def) => def.agent === agent);
        const runs = liveRuns
          .filter((run) => run.agent === agent)
          .slice()
          .sort((a, b) => {
            const rank = (r) => (r.status === "running" ? 0 : 1);
            return rank(a) - rank(b) || String(b.started_at || "").localeCompare(String(a.started_at || ""));
          });
        const running = runs.filter((run) => run.status === "running");
        const done = runs.filter((run) => run.status === "done");
        const failed = runs.filter((run) => run.status === "error");
        const finished = done.concat(failed).filter((run) => run.elapsed_ms != null);
        const avg = finished.length
          ? Math.round(finished.reduce((sum, run) => sum + Number(run.elapsed_ms || 0), 0) / finished.length)
          : null;
        const nodeRows = [];
        for (const root of roots) {
          for (const node of root.nodes || []) {
            const nodeAgent =
              (node.live && node.live.agent) ||
              (node.executing && node.executing.agent) ||
              (node.planned_agent && node.planned_agent.agent);
            if (nodeAgent === agent) nodeRows.push({ root, node });
          }
        }
        const defHtml = defs.length
          ? `<div class="rt-defs">${defs
              .map(
                (def) => `<div class="rt-def-item">
                  <span class="rt-kind-badge ${escapeHtml(def.role)}">${escapeHtml(ROLE_LABEL[def.role] || def.role)}</span>
                  <span class="rt-def-id">${escapeHtml(def.id)}</span>
                  <span class="rt-def-meta">runtime ${escapeHtml(def.runtime)} · agent ${escapeHtml(def.agent)}${def.model ? ` · model ${escapeHtml(def.model)}` : ""} · shared_context=${def.shared_context ? "true" : "false"}</span>
                  ${
                    def.instructions
                      ? `<details class="rt-def-inst-details"><summary>Persona / 指令（${def.instructions.length} 字）</summary><div class="rt-def-inst">${nl2br(def.instructions)}</div></details>`
                      : ""
                  }
                </div>`,
              )
              .join("")}</div>`
          : "";
        return `<div class="rt-agent-view">
          <div class="rt-agent-view-head">
            <span class="rt-health-dot ${health.ok ? "ok" : "down"}"></span>
            <strong>${escapeHtml(agentLabel(agent))}</strong>
            <span class="pill ${health.ok ? "green" : "red"}">${health.ok ? "在线" : "离线/未知"}</span>
            <span class="rt-agent-id">${escapeHtml(descriptor ? descriptor.id || agentLabel(agent) : agentLabel(agent))}</span>
            ${descriptor && descriptor.endpoint ? `<span class="rt-agent-id">${escapeHtml(descriptor.endpoint)}</span>` : ""}
          </div>
          <div class="rt-agent-stats">
            <span class="rt-stat-chip running">执行中 ${running.length}</span>
            <span class="rt-stat-chip done">完成 ${done.length}</span>
            <span class="rt-stat-chip failed">失败 ${failed.length}</span>
            <span class="rt-stat-chip">累计运行 ${runs.length}</span>
            ${avg != null ? `<span class="rt-stat-chip">平均耗时 ${formatDuration(avg)}</span>` : ""}
            ${health.detail ? `<span class="rt-stat-chip">健康：${escapeHtml(health.detail)}</span>` : ""}
          </div>
          ${defHtml}
          <div class="rt-section-sub-title">该 Agent 负责的节点（${nodeRows.length}）</div>
          <div class="rt-agent-node-list">${
            nodeRows.length
              ? nodeRows
                  .map(({ root, node }) => {
                    const status = nodeStatusForCss(node.status);
                    const elapsed = node.elapsed_ms != null ? node.elapsed_ms : node.duration_ms;
                    return `<div class="rt-agent-node-row">
                      <span class="pill ${statusPillClass(status)}">${escapeHtml(statusLabelFor(node.status))}</span>
                      <span class="rt-agent-node-main"><strong>${escapeHtml(node.title || node.key)}</strong> <code>${escapeHtml(node.key)}</code> · ${escapeHtml(root.title || root.id)}</span>
                      <span class="rt-agent-node-meta">${node.kind ? `${escapeHtml(node.kind)} · ` : ""}attempt ${node.attempt || 0}${elapsed != null ? ` · ${formatDuration(elapsed)}` : ""}${node.live && node.live.activity ? ` · ${escapeHtml(truncateText(node.live.activity, 30))}` : ""}</span>
                      <button type="button" class="small-btn" data-action="rt-open-root" data-root="${escapeHtml(root.id)}">工作台查看</button>
                    </div>`;
                  })
                  .join("")
              : `<div class="rt-empty-inline">暂无该 Agent 负责的节点。</div>`
          }</div>
          <div class="rt-section-sub-title">运行记录（实时 + 历史，${runs.length}）</div>
          ${
            runs.length
              ? runs.slice(0, 20).map((run) => renderLiveRunCard(run)).join("")
              : `<div class="rt-empty-inline">暂无运行记录。</div>`
          }
        </div>`;
      })
      .join("");
    return `${chips}<div class="rt-agent-views">${cards}</div>`;
  }

  const REPLAY_HISTORY_TTL_MS = 1500;

  function ensureReplayHistory(rootId, opts = {}) {
    if (!rootId) return;
    const cur = state.rtHistory;
    const sameRoot = Boolean(cur && cur.rootId === rootId);
    const age = sameRoot && cur.fetchedAt ? Date.now() - cur.fetchedAt : Infinity;
    if (sameRoot && cur.loading) return;
    if (sameRoot && !opts.force && age < REPLAY_HISTORY_TTL_MS) return;
    const prevEvents = sameRoot && Array.isArray(cur.events) ? cur.events : [];
    const prevRuns = sameRoot && Array.isArray(cur.runs) ? cur.runs : [];
    const wasAtEnd =
      sameRoot && prevEvents.length
        ? state.replayIndex == null || state.replayIndex >= prevEvents.length - 1
        : true;
    if (!sameRoot) {
      state.replayIndex = null;
      state.replayNodeKey = null;
    }
    state.rtHistory = {
      rootId,
      loading: prevEvents.length === 0,
      error: null,
      events: prevEvents,
      runs: prevRuns,
      runs_error: sameRoot ? cur.runs_error || null : null,
      fetchedAt: sameRoot ? cur.fetchedAt || 0 : 0,
    };
    api(`/api/roots/${encodeURIComponent(rootId)}/history`)
      .then((data) => {
        if (!state.rtHistory || state.rtHistory.rootId !== rootId) return;
        const events = data.events || [];
        state.rtHistory = {
          rootId,
          loading: false,
          error: null,
          events,
          runs: data.runs || [],
          runs_error: data.runs_error || null,
          fetchedAt: Date.now(),
        };
        if (wasAtEnd || state.replayIndex == null) {
          state.replayIndex = Math.max(0, events.length - 1);
        } else {
          state.replayIndex = Math.min(state.replayIndex, Math.max(0, events.length - 1));
        }
        if (state.runtimeModalOpen && state.rtView === "replay") renderRuntimeOverlay();
      })
      .catch((err) => {
        if (!state.rtHistory || state.rtHistory.rootId !== rootId) return;
        if (prevEvents.length) {
          state.rtHistory = {
            rootId,
            loading: false,
            error: null,
            events: prevEvents,
            runs: prevRuns,
            runs_error: null,
            fetchedAt: Date.now(),
          };
        } else {
          state.rtHistory = {
            rootId,
            loading: false,
            error: err.message,
            events: [],
            runs: [],
            runs_error: null,
            fetchedAt: Date.now(),
          };
        }
        if (state.runtimeModalOpen && state.rtView === "replay") renderRuntimeOverlay();
      });
  }

  function computeReplayState(root, events, upto) {
    const nodes = {};
    for (const node of (root && root.nodes) || []) {
      nodes[node.key] = { status: "pending", attempt: 0, error: null, summary: null };
    }
    let rootState = "running";
    const limit = Math.max(0, Math.min(upto, (events || []).length - 1));
    for (let i = 0; i <= limit; i++) {
      const evt = events[i] || {};
      const kind = evt.kind || "";
      const data = evt.data || {};
      const key = data.node_key;
      const node = key && nodes[key] ? nodes[key] : null;
      if (kind === "root.failed") rootState = "failed";
      else if (kind === "root.cancelled") rootState = "cancelled";
      else if (kind === "root.verify_ready") rootState = "verifying";
      else if (kind === "root.closed" || kind === "acceptance.accepted") rootState = "closed";
      else if (kind === "acceptance.rejected" || kind === "root.retried") {
        rootState = "running";
        if (kind === "root.retried") {
          for (const n of Object.values(nodes)) {
            if (n.status === "failed") {
              n.status = "pending";
              n.error = null;
            }
          }
        }
      } else if (kind === "root.created") rootState = "running";
      if (!node) continue;
      if (kind === "node.started") {
        node.status = "running";
        node.attempt = data.attempt || node.attempt + 1;
        node.error = null;
      } else if (kind === "node.completed") {
        node.status = "done";
        node.summary = data.summary || node.summary;
        node.error = null;
      } else if (kind === "node.retry_scheduled") {
        node.status = "pending";
        node.error = data.error || node.error;
        node.attempt = data.attempt || node.attempt;
      } else if (kind === "node.failed") {
        node.status = "failed";
        node.error = data.error || node.error;
        node.attempt = data.attempt || node.attempt;
      }
    }
    return { nodes, rootState };
  }

  function replayEventsBrief(evt) {
    const data = evt.data || {};
    const parts = [];
    if (data.node_key) parts.push(`node=${data.node_key}`);
    if (data.attempt) parts.push(`attempt ${data.attempt}`);
    if (data.summary) parts.push(truncateText(data.summary, 90));
    if (data.error) parts.push(truncateText(data.error, 120));
    if (data.from || data.to) parts.push(`${data.from || "?"} → ${data.to || "?"}`);
    if (data.decision) parts.push(`decision=${data.decision}`);
    if (data.title) parts.push(data.title);
    if (data.reason) parts.push(truncateText(data.reason, 90));
    return parts.join(" · ");
  }

  function renderReplayView() {
    const roots = runtimeRoots()
      .slice()
      .sort((a, b) => String(b.created_at || "").localeCompare(String(a.created_at || "")));
    if (!roots.length) return `<div class="rt-empty-inline">还没有可回放的历史任务。</div>`;
    const selectedId =
      state.selectedRootId && roots.some((r) => r.id === state.selectedRootId) ? state.selectedRootId : null;
    let rootId = state.replayRootId;
    // Follow the task currently selected in the workspace (new task / new
    // conversation / message card) unless the user explicitly picked another
    // task from the replay dropdown.
    if (selectedId && !state.replayRootPinned && rootId !== selectedId) {
      rootId = selectedId;
      state.replayRootId = rootId;
      state.replayIndex = null;
      state.replayNodeKey = null;
      state.rtHistory = null;
      stopReplay();
    }
    if (!rootId || !roots.some((r) => r.id === rootId)) {
      rootId = selectedId || roots[0].id;
      state.replayRootId = rootId;
      state.replayIndex = null;
      state.replayNodeKey = null;
      state.rtHistory = null;
    }
    ensureReplayHistory(rootId);
    const root = roots.find((r) => r.id === rootId) || roots[0];
    const hist = state.rtHistory && state.rtHistory.rootId === rootId ? state.rtHistory : null;
    const selector = `<div class="replay-controls">
      <label class="replay-label">任务
        <select id="replay-root-select" class="replay-select">
          ${roots
            .map(
              (r) =>
                `<option value="${escapeHtml(r.id)}"${r.id === rootId ? " selected" : ""}>${escapeHtml(
                  r.ticket_code ? `${r.ticket_code} · ` : "",
                )}${escapeHtml(r.title || r.id)}</option>`,
            )
            .join("")}
        </select>
      </label>
    </div>`;
    if (!hist || (hist.loading && !hist.events.length)) {
      return `${selector}<div class="rt-empty-inline">正在加载该任务的历史事件…</div>`;
    }
    if (hist.error) return `${selector}<div class="rt-error">加载历史失败：${escapeHtml(hist.error)}</div>`;
    const events = hist.events || [];
    if (!events.length) {
      return `${selector}<div class="rt-empty-inline">该任务还没有可回放的审计事件。</div>`;
    }
    let index = state.replayIndex;
    if (index == null || index < 0 || index >= events.length) index = events.length - 1;
    state.replayIndex = index;
    const { nodes: computedNodes, rootState } = computeReplayState(root, events, index);
    const replayNodes = (root.nodes || []).map((n) => {
      const comp = computedNodes[n.key] || {};
      const useCurrent = index === events.length - 1;
      const status = useCurrent ? n.status || comp.status : comp.status || n.status || "pending";
      const mapped = mapRuntimeNode({
        ...n,
        status,
        attempt: useCurrent ? n.attempt : comp.attempt || 0,
        last_error: useCurrent ? n.last_error : comp.error || null,
        result: n.result
          ? { ...n.result, summary: useCurrent ? n.result.summary : comp.summary || n.result.summary }
          : null,
        live: null,
        executing: null,
      });
      return mapped;
    });
    const selectedKey = state.replayNodeKey;
    const selectedNode = replayNodes.find((n) => n.key === selectedKey) || null;
    const evt = events[index];
    const shownEvents = events.slice(Math.max(0, index - 12), index + 1);
    const runs = (hist.runs || [])
      .slice()
      .sort((a, b) => String(a.created_at || "").localeCompare(String(b.created_at || "")));
    const replayRootStateLabel = ROOT_STATE_LABEL[rootState] || rootState;
    const controls = `<div class="replay-playback">
      <button type="button" class="small-btn" data-action="replay-prev" ${index <= 0 ? "disabled" : ""}>◀ 上一步</button>
      <button type="button" class="small-btn primary" data-action="replay-toggle-play">${state.replayPlaying ? "⏸ 暂停" : "▶ 播放"}</button>
      <button type="button" class="small-btn" data-action="replay-next" ${index >= events.length - 1 ? "disabled" : ""}>下一步 ▶</button>
      <button type="button" class="small-btn" data-action="replay-end">跳到最新</button>
      <span class="replay-frame">第 ${index + 1} / ${events.length} 帧 · 根状态 ${escapeHtml(replayRootStateLabel)}</span>
    </div>
    <div class="replay-slider-row">
      <input id="replay-slider" class="replay-slider" type="range" min="0" max="${events.length - 1}" value="${index}" step="1" />
      <span class="replay-current-event"><span class="rt-event-time">${escapeHtml(fmtClock(evt.at))}</span> <span class="rt-event-kind">${escapeHtml(evt.kind || "")}</span> ${escapeHtml(replayEventsBrief(evt))}</span>
    </div>`;
    const runsHtml = runs.length
      ? `<div class="replay-runs">${runs
          .map((run) => {
            const status = run.status || "";
            const label = status === "done" ? "完成" : status === "error" ? "失败" : status;
            return `<div class="replay-run-row">
              <span class="pill ${status === "done" ? "green" : status === "error" ? "red" : "amber"}">${escapeHtml(label)}</span>
              <span class="rt-kind-badge ${escapeHtml(run.kind || "worker")}">${escapeHtml(String(run.kind || "").toUpperCase())}</span>
              ${run.node_key ? `<code>${escapeHtml(run.node_key)}</code>` : ""}
              <span>acp:${escapeHtml(run.agent || "?")}</span>
              ${run.attempt ? `<span>attempt ${run.attempt}</span>` : ""}
              <span>${formatDuration(run.duration_ms)}</span>
              <span>工具 ${run.tool_calls || 0}</span>
              ${run.acp_session_id ? `<code>${escapeHtml(run.acp_session_id)}</code>` : ""}
              ${run.error ? `<span class="rt-error-inline" title="${escapeHtml(run.error)}">${escapeHtml(truncateText(run.error, 80))}</span>` : ""}
            </div>`;
          })
          .join("")}</div>`
      : `<div class="rt-empty-inline">暂无 gateway 运行记录${hist.runs_error ? `：${escapeHtml(hist.runs_error)}` : "。"}</div>`;
    return `${selector}
      ${controls}
      <div class="rt-section">
        <div class="rt-section-title">DAG 回放 <span class="rt-section-sub">第 ${index + 1}/${events.length} 帧 · 点击节点查看该时刻详情</span></div>
        <div class="replay-stage">
          ${renderDagLegend()}
          ${renderDagSvg(replayNodes, { selectedKey, markerId: `replay-${safeId(root.id)}`, rootId: root.id, scope: "replay", zoom: state.dagZoom.replay })}
          ${selectedNode ? renderNodeDetail(selectedNode) : `<div class="dag-hint">拖动时间滑块或点击播放，查看 DAG 节点随事件变化；点击节点查看该帧状态与详情。</div>`}
        </div>
      </div>
      <div class="rt-replay-grid">
        <div class="rt-section">
          <div class="rt-section-title">事件回放（截至当前帧）</div>
          <div class="rt-event-list replay-events">${shownEvents
            .map(
              (e) => `<div class="rt-event-item${e === evt ? " current" : ""}">
                <span class="rt-event-time">${escapeHtml(fmtClock(e.at))}</span>
                <span class="rt-event-kind">${escapeHtml(e.kind || "")}</span>
                <span class="rt-event-text">${escapeHtml(replayEventsBrief(e))}</span>
              </div>`,
            )
            .join("")}</div>
        </div>
        <div class="rt-section">
          <div class="rt-section-title">Gateway 运行历史（${runs.length}）</div>
          ${runsHtml}
        </div>
      </div>`;
  }

  // Preserve <details> open state when polling replaces a container's innerHTML.
  function captureOpenDetails(container) {
    const states = [];
    if (!container) return states;
    const counts = new Map();
    container.querySelectorAll("details").forEach((d) => {
      const summary = (d.querySelector("summary") ? d.querySelector("summary").textContent : "").trim().slice(0, 100);
      const seen = counts.get(summary) || 0;
      counts.set(summary, seen + 1);
      states.push({ key: summary + "|" + seen, open: d.open });
    });
    return states;
  }

  function restoreOpenDetails(container, states) {
    if (!container || !states || !states.length) return;
    const openByKey = new Map(states.map((s) => [s.key, s.open]));
    const counts = new Map();
    container.querySelectorAll("details").forEach((d) => {
      const summary = (d.querySelector("summary") ? d.querySelector("summary").textContent : "").trim().slice(0, 100);
      const seen = counts.get(summary) || 0;
      counts.set(summary, seen + 1);
      const key = summary + "|" + seen;
      if (openByKey.has(key)) d.open = openByKey.get(key);
    });
  }

  function renderRuntimeOverlay() {
    const body = $("rt-body");
    if (!body) return;
    const rt = state.runtime;
    if (!rt) {
      body.innerHTML = `<div class="rt-empty">${
        state.runtimeError ? `无法获取运行实况：${escapeHtml(state.runtimeError)}` : "正在加载运行实况…"
      }</div>`;
      return;
    }
    const scrollTop = body.scrollTop;
    const roots = rt.roots || [];
    const liveRuns = runtimeLiveRuns();
    const activeRoots = roots.filter((root) => ["running", "verifying"].includes(root.state));
    const runningNodes = roots.reduce(
      (sum, root) => sum + (root.nodes || []).filter((n) => nodeStatusForCss(n.status) === "running").length,
      0,
    );
    const busy = liveRuns.filter((run) => run.status === "running");
    const agents = rt.agents || [];
    const onlineAgents = agents.filter((agent) => agent.health && agent.health.ok).length;
    const selected = state.rtSelected;
    const sortedRoots = roots.slice().sort((a, b) => {
      const activeA = ["running", "verifying"].includes(a.state) ? 0 : 1;
      const activeB = ["running", "verifying"].includes(b.state) ? 0 : 1;
      if (activeA !== activeB) return activeA - activeB;
      return String(b.created_at || "").localeCompare(String(a.created_at || ""));
    });
    const sortedLive = liveRuns.slice().sort((a, b) => {
      const rank = (r) => (r.status === "running" ? 0 : 1);
      if (rank(a) !== rank(b)) return rank(a) - rank(b);
      return String(b.started_at || "").localeCompare(String(a.started_at || ""));
    });
    const events = (rt.events || []).slice().reverse();
    const summaryHtml = `<div class="rt-summary">
      <div class="rt-stat"><div class="rt-stat-num">${activeRoots.length}</div><div class="rt-stat-label">活跃任务</div></div>
      <div class="rt-stat"><div class="rt-stat-num">${runningNodes}</div><div class="rt-stat-label">运行中节点</div></div>
      <div class="rt-stat"><div class="rt-stat-num">${busy.length}</div><div class="rt-stat-label">执行中 Agent 调用</div></div>
      <div class="rt-stat"><div class="rt-stat-num">${onlineAgents}/${agents.length}</div><div class="rt-stat-label">在线 Agent 后端</div></div>
      <div class="rt-stat wide"><div class="rt-stat-num small">${escapeHtml(rt.default_agent || "-")}</div><div class="rt-stat-label">默认执行绑定</div></div>
    </div>`;
    const liveSection = sortedLive.length
      ? sortedLive.map((run) => renderLiveRunCard(run)).join("")
      : `<div class="rt-empty-inline">暂无 planner / worker 执行记录（gateway /api/live 不可用${rt.gateway_error ? `：${escapeHtml(rt.gateway_error)}` : ""}）。</div>`;
    const taskSection = sortedRoots.length
      ? sortedRoots
          .slice(0, 20)
          .map((root) => {
            const sel = selected && selected.rootId === root.id ? selected.key : null;
            return renderTaskCard(root, { selectedKey: sel });
          })
          .join("")
      : `<div class="rt-empty-inline">还没有任务。在会话里让「超级助手」拆解一个 DAG 后，这里会实时显示。</div>`;
    const eventsSection = events.length
      ? events
          .slice(0, 40)
          .map((evt) => {
            const data = evt.data || {};
            const brief =
              data.node_key ||
              data.decision ||
              data.title ||
              data.reason ||
              data.error ||
              (data.actions ? "" : "");
            return `<div class="rt-event-item">
              <span class="rt-event-time">${escapeHtml(fmtTime(evt.at))}</span>
              <span class="rt-event-kind">${escapeHtml(evt.kind || "")}</span>
              <span class="rt-event-text">${escapeHtml(brief ? `${brief}` : "")}${evt.root_work_item_id ? ` <code>${escapeHtml(evt.root_work_item_id)}</code>` : ""}</span>
            </div>`;
          })
          .join("")
      : `<div class="rt-empty-inline">暂无编排事件。</div>`;
    const tabsHtml = renderViewTabs();
    let viewHtml;
    if (state.rtView === "agents") {
      viewHtml = `<div class="rt-section">
        <div class="rt-section-title">Agent 视角 <span class="rt-section-sub">按 acp:<agent> 聚合：谁在执行、执行了什么、进度与历史</span></div>
        ${renderAgentPerspective()}
      </div>`;
    } else if (state.rtView === "replay") {
      viewHtml = renderReplayView();
    } else {
      viewHtml = `
      <div class="rt-section">
        <div class="rt-section-title">Agent 池与角色定义 <span class="rt-section-sub">哪些 Agent 可以执行 Planner / Worker</span></div>
        ${renderAgentsSection()}
      </div>
      <div class="rt-section">
        <div class="rt-section-title">Agent 执行实况 <span class="rt-section-sub">planner / worker 调用 · opencode 实时工具调用与输出</span></div>
        ${liveSection}
      </div>
      <div class="rt-section">
        <div class="rt-section-title">任务与 DAG 运行图 <span class="rt-section-sub">点击节点查看指令、Agent、工具调用与验收</span></div>
        ${taskSection}
      </div>
      <div class="rt-section">
        <div class="rt-section-title">编排审计事件 <span class="rt-section-sub">orchestrator events.jsonl 最近记录</span></div>
        <div class="rt-timeline">${eventsSection}</div>
      </div>`;
    }
    const openDetails = captureOpenDetails(body);
    body.innerHTML = `
      ${summaryHtml}
      ${tabsHtml}
      ${state.runtimeError ? `<div class="rt-error">运行实况刷新异常：${escapeHtml(state.runtimeError)}</div>` : ""}
      ${viewHtml}`;
    restoreOpenDetails(body, openDetails);
    body.scrollTop = scrollTop;
    const sub = $("rt-sub");
    if (sub) {
      sub.innerHTML = `每 1.2 秒刷新 · 最近刷新 ${escapeHtml(new Date().toLocaleTimeString())}<span class="rt-sub-detail"> · 数据源 orchestrator /api/runtime + gateway /api/live + bridge /api/acp/live</span>`;
    }
  }

  function updateRuntimeBadge() {
    const badge = $("runtime-badge");
    const entry = $("btn-runtime");
    if (!badge || !entry) return;
    const rt = state.runtime;
    let count = 0;
    if (rt) {
      const roots = rt.roots || [];
      count += roots.filter((root) => ["running", "verifying"].includes(root.state)).length;
      count += runtimeLiveRuns().filter((run) => run.status === "running").length;
    }
    entry.classList.toggle("is-live", count > 0);
    if (count > 0) {
      badge.textContent = String(count);
      badge.classList.remove("hidden");
    } else {
      badge.classList.add("hidden");
    }
  }

  function renderRuntimeAware() {
    updateRuntimeBadge();
    renderInspector();
    if (state.runtimeModalOpen) renderRuntimeOverlay();
  }

  async function refreshRuntime() {
    if (state.runtimeInFlight) return;
    state.runtimeInFlight = true;
    try {
      const data = await api("/api/runtime");
      state.runtime = data || {};
      state.runtimeError = null;
      renderRuntimeAware();
    } catch (err) {
      state.runtimeError = err.message;
      updateRuntimeBadge();
      if (state.runtimeModalOpen) renderRuntimeOverlay();
    } finally {
      state.runtimeInFlight = false;
    }
  }

  function openRuntimeModal() {
    state.runtimeModalOpen = true;
    // Reopening the overlay always follows the currently selected task unless
    // the user changes the task inside the replay dropdown.
    state.replayRootPinned = false;
    if (state.selectedRootId && state.replayRootId !== state.selectedRootId) {
      state.replayRootId = state.selectedRootId;
      state.rtHistory = null;
      state.replayIndex = null;
      state.replayNodeKey = null;
      stopReplay();
    }
    const overlay = $("runtime-overlay");
    if (overlay) overlay.classList.remove("hidden");
    renderRuntimeOverlay();
    refreshRuntime();
  }

  function closeRuntimeModal() {
    stopReplay();
    state.runtimeModalOpen = false;
    const overlay = $("runtime-overlay");
    if (overlay) overlay.classList.add("hidden");
  }

  function selectDagNode(rootId, key, inOverlay) {
    if (inOverlay) {
      state.rtSelected = rootId && key ? { rootId, key } : null;
      renderRuntimeOverlay();
      return;
    }
    if (rootId) state.selectedRootId = rootId;
    state.selectedNodeKey = key;
    state.followLatest = false;
    renderMessages();
    renderInspector();
  }

  // -------------------------------------------------------------------------
  // Inspector (DAG + delivery workbench)
  // -------------------------------------------------------------------------

  function collectRoots() {
    const map = new Map();
    for (const conv of state.conversations) {
      const list = messagesOf(conv.id);
      for (const msg of list) {
        const card = msg.card;
        if (!card || !card.root_id) continue;
        let record = map.get(card.root_id);
        if (!record) {
          record = { rootId: card.root_id, work: null, delivery: null, convId: conv.id, ts: msg.created_at };
          map.set(card.root_id, record);
        }
        if (card.type === "work") record.work = card;
        if (card.type === "delivery") record.delivery = card;
        record.ts = msg.created_at || record.ts;
      }
    }
    return map;
  }

  function renderInspector() {
    const body = $("inspector-body");
    if (!body) return;
    const roots = collectRoots();
    const rtRoots = runtimeRoots();
    let rootId = state.selectedRootId || null;
    if (rootId && !roots.has(rootId) && !runtimeRoot(rootId)) rootId = null;
    if (!rootId) {
      let fallbackId = null;
      for (const conv of state.conversations) {
        const list = messagesOf(conv.id);
        for (let i = list.length - 1; i >= 0; i--) {
          const card = list[i].card;
          if (card && card.root_id) {
            fallbackId = card.root_id;
            break;
          }
        }
        if (fallbackId) break;
      }
      if (!fallbackId && rtRoots.length) fallbackId = rtRoots[0].id;
      rootId = fallbackId;
    }
    let record = rootId ? roots.get(rootId) : null;
    const rd = rootId ? runtimeRoot(rootId) : null;
    if (!record && rd) {
      record = { rootId: rd.id, work: null, delivery: null, convId: rd.conversation_id, ts: rd.created_at };
    }
    if (!record) {
      body.innerHTML = `<div class="insp-empty">
        <h4>还没有任务</h4>
        <div>在左侧与「超级助手」对话，或到群里 @超级助手 说出你要的产出物，这里会实时显示：</div>
        <div class="flow-steps">
          <div class="flow-step"><div class="flow-num">1</div><div><div class="flow-title">入口意图识别</div><div class="flow-desc">reply 直接回复 / confirm 先澄清 / plan 创建任务</div></div></div>
          <div class="flow-step"><div class="flow-num">2</div><div><div class="flow-title">拆解 DAG</div><div class="flow-desc">root + 子节点 + 依赖边，建图后不可变</div></div></div>
          <div class="flow-step"><div class="flow-num">3</div><div><div class="flow-title">调度 Worker</div><div class="flow-desc">并行有上限、失败按退避重试、超时显式收口</div></div></div>
          <div class="flow-step"><div class="flow-num">4</div><div><div class="flow-title">验收与交付汇总</div><div class="flow-desc">BFA 自检 → 按策略自动/人工验收 → 交付产物可下载</div></div></div>
        </div>
        <div class="section-label">试试这些指令</div>
        <div class="hint-chips">
          <button class="hint-chip" type="button" data-action="suggest" data-text="帮我调研 Rust Web 框架并输出对比报告">帮我调研 Rust Web 框架并输出对比报告</button>
          <button class="hint-chip" type="button" data-action="suggest" data-text="人工验收：整理一份项目周报模板">人工验收：整理一份项目周报模板</button>
        </div>
      </div>`;
      return;
    }

    const rid = record.rootId;
    const work = record.work;
    const delivery = record.delivery;
    const rootData = rd || runtimeRoot(rid);
    const title = (rootData && rootData.title) || (work && work.title) || (delivery && delivery.title) || "任务";
    let stateKey =
      (rootData && rootData.state) ||
      (work && work.state) ||
      (delivery && delivery.acceptance && delivery.acceptance.state === "pending" ? "verifying" : "closed");
    if (!(rootData && rootData.state)) {
      if (delivery && delivery.acceptance && delivery.acceptance.state === "pending") stateKey = "verifying";
      if (work && work.state === "running" && delivery && delivery.acceptance && delivery.acceptance.state === "rejected") stateKey = "running";
    }
    const pillClass = ROOT_STATE_PILL[stateKey] || "gray";
    const stateLabel = ROOT_STATE_LABEL[stateKey] || stateKey;
    const policy =
      (rootData && rootData.acceptance) ||
      (work && work.acceptance_policy) ||
      (delivery && delivery.acceptance && delivery.acceptance.policy) ||
      "auto";
    const planSource = (rootData && rootData.plan_source) || (work && work.plan_source) || "";
    const planRationale = (rootData && rootData.plan_rationale) || (work && work.plan_rationale) || "";
    const plannerLabel = plannerLabelFor(planSource);
    const nodes = rootData ? (rootData.nodes || []).map(mapRuntimeNode) : ((work && work.nodes) || []).map(mapCardNode);
    const doneCount = nodes.filter((n) => nodeStatusForCss(n.status) === "done").length;
    const pct = nodes.length ? Math.round((doneCount / nodes.length) * 100) : 0;
    const selectedKey = state.selectedNodeKey;
    const selectedNode = nodes.find((n) => n.key === selectedKey) || null;
    const rootElapsed = rootData && rootData.elapsed_ms != null ? rootData.elapsed_ms : null;
    const etaMs = stateKey === "running" ? estimateRemaining(nodes, rootData || { max_parallel: rootData && rootData.max_parallel }) : null;
    const rootStarted = rootData && (rootData.started_at || rootData.created_at);
    const rootFinished = rootData && rootData.finished_at;
    const timingText = `${
      stateKey === "running" ? "已运行" : stateKey === "verifying" ? "等待验收 · 总耗时" : "总耗时"
    } ${formatDuration(rootElapsed)}${
      rootStarted ? ` · 开始 ${fmtClock(rootStarted)}` : ""
    }${rootFinished ? ` · 结束 ${fmtClock(rootFinished)}` : ""}${
      stateKey === "running"
        ? etaMs != null
          ? ` · 预计剩余约 ${formatDuration(etaMs)}（估算）`
          : " · 预计剩余：等待首个节点完成后估算"
        : ""
    }`;
    const pendingAccept = delivery && delivery.acceptance && delivery.acceptance.state === "pending";
    const deliveryInfo =
      delivery ||
      (rootData && rootData.bundle
        ? {
            summary: rootData.bundle.summary,
            artifacts: rootData.bundle.artifacts || [],
            checks: rootData.bundle.checks || [],
            acceptance: {
              policy: rootData.acceptance || policy,
              state: rootData.acceptance_state || "",
              by: rootData.acceptance_by || null,
            },
          }
        : null);
    const rootTicket = (rootData && rootData.ticket_code) || (work && work.ticket_code) || "";
    let html = `<div class="insp-card">
      <div class="insp-card-title">${rootTicket ? `<span class="ticket-tag root">${escapeHtml(rootTicket)}</span>` : ""}${escapeHtml(title)}</div>
      <div class="insp-card-meta">root ${escapeHtml(rid)} · ${escapeHtml(POLICY_LABEL[policy] || policy)}${plannerLabel ? ` · ${escapeHtml(plannerLabel)}` : ""}${state.runtime ? ` · <span class="insp-live-flag"><span class="rt-live-dot"></span>实时</span>` : ""}</div>
      ${planRationale ? `<div class="insp-plan-note" title="${escapeHtml(planRationale)}">${escapeHtml(planRationale)}</div>` : ""}
      ${rootData && rootData.plan_assumptions && rootData.plan_assumptions.length ? `<div class="insp-plan-assumptions">${escapeHtml(rootData.plan_assumptions.join("；"))}</div>` : ""}
      <div class="acceptance-row" style="border-top:0;padding-top:6px;margin-top:6px">
        <span class="pill ${pillClass}">${escapeHtml(stateLabel)}</span>
        <span>${nodes.length} 个节点 · ${doneCount} 完成</span>
      </div>
      <div class="progress-track"><div class="progress-fill ${doneCount === nodes.length && nodes.length ? "done" : ""}" style="width:${pct}%"></div></div>
      <div class="insp-timing">⏱ ${escapeHtml(timingText)}</div>
      <div class="insp-section">
        <div class="insp-section-title">DAG 运行图 <span class="insp-section-hint">点击节点查看详情</span></div>
        ${
          nodes.length
            ? `${renderDagLegend()}${renderDagSvg(nodes, { selectedKey, markerId: `insp-${safeId(rid)}`, rootId: rid, scope: "insp" })}`
            : `<div class="insp-empty" style="font-size:11.5px">暂无节点</div>`
        }
        ${selectedNode ? renderNodeDetail(selectedNode) : `<div class="dag-hint">点击上方节点查看执行 Agent、实时工具调用、产物与检查结果</div>`}
      </div>
      <div class="card-actions">
        ${stateKey === "running" ? `<button class="small-btn danger" type="button" data-action="cancel" data-root="${escapeHtml(rid)}">取消任务</button>` : ""}
        ${stateKey === "failed" ? `<button class="small-btn primary" type="button" data-action="retry" data-root="${escapeHtml(rid)}">重试失败任务</button>` : ""}
        <button class="small-btn" type="button" data-action="open-runtime" data-root="${escapeHtml(rid)}">打开运行实况</button>
      </div>
      ${
        pendingAccept
          ? `<div class="card-actions">
               <button class="small-btn primary" type="button" data-action="accept" data-root="${escapeHtml(rid)}">接受交付</button>
               <button class="small-btn danger" type="button" data-action="reject" data-root="${escapeHtml(rid)}">驳回并返工</button>
             </div>`
          : ""
      }
      ${rootData && rootData.rejection_reason ? `<div class="acceptance-row"><span class="pill red">已驳回</span><span>${escapeHtml(rootData.rejection_reason)}</span></div>` : ""}
    </div>`;

    const deploymentInfo =
      (deliveryInfo && deliveryInfo.deployment) ||
      (rootData &&
        (rootData.nodes || [])
          .slice()
          .reverse()
          .map((n) => n && n.result && n.result.output && n.result.output.deployment)
          .find(Boolean)) ||
      null;
    if (deploymentInfo) {
      html += `<div class="insp-section"><div class="insp-section-title">已部署服务</div>${renderDeploymentBox(deploymentInfo)}</div>`;
    }
    if (deliveryInfo) {
      if (deliveryInfo.summary) {
        html += `<div class="insp-section"><div class="insp-section-title">交付摘要</div><div class="summary-text" style="font-size:12.5px">${escapeHtml(deliveryInfo.summary)}</div></div>`;
      }
      if (deliveryInfo.artifacts && deliveryInfo.artifacts.length) {
        html += `<div class="insp-section"><div class="insp-section-title">交付物</div>${renderArtifacts(deliveryInfo.artifacts, false)}</div>`;
      }
      if (deliveryInfo.checks && deliveryInfo.checks.length) {
        html += `<div class="insp-section"><div class="insp-section-title">自检结果</div>${renderChecks(deliveryInfo.checks, false)}</div>`;
      }
    }
    if (rootData) {
      html += `<div class="insp-section insp-context-section">${renderSharedContextHtml(rootData.shared_context)}</div>`;
    }
    html += `<div class="insp-section" id="insp-tickets-section">
      <div class="insp-section-title">工单组件 · WorkItem + blocks DAG</div>
      <div id="insp-tickets-body" class="ticket-list">${renderTicketGraphHtml(rid)}</div>
    </div>`;
    html += `<hr class="insp-divider" />
      <div class="insp-empty" style="font-size:11.5px">任务状态实时同步自 orchestrator（每 1.2s 轮询 /api/runtime）；实时 Agent 执行来自 gateway /api/live 与 bridge /api/acp/live；工单来自 workitem-service；产物由 artifact-service 按 SHA-256 存储。</div>`;
    const prevScroll = body.scrollTop;
    const openDetails = captureOpenDetails(body);
    body.innerHTML = html;
    restoreOpenDetails(body, openDetails);
    body.scrollTop = prevScroll;
    ensureTicketGraph(rid);
  }

  const TICKET_STATUS_LABEL = {
    idle: "待执行",
    running: "执行中",
    done: "完成",
    failed: "失败",
    cancelled: "已取消",
  };

  function renderTicketGraphHtml(rootId) {
    const cached = state.ticketGraphs[rootId];
    if (!cached) return `<div class="insp-empty" style="font-size:11.5px">加载工单组件…</div>`;
    if (cached.status === "error") {
      return `<div class="insp-empty" style="font-size:11.5px">工单组件不可用：${escapeHtml(cached.error)}</div>`;
    }
    const graph = cached.graph || {};
    const root = graph.root || {};
    const tasks = graph.items || [];
    const all = [root, ...tasks].filter((item) => item && item.id);
    const codeById = {};
    for (const item of all) codeById[item.id] = item.code || item.id;
    const ready = new Set(graph.ready_ids || []);
    const rows = all
      .map((item) => {
        const isRoot = item.kind === "root";
        const blocks = (item.blocks || []).map((id) => codeById[id] || id);
        const blockText = blocks.length
          ? `blocks 前驱：${blocks.join("、")} → 本工单`
          : isRoot
            ? "根工单（验收容器 + DAG 根）"
            : "无前置依赖（根节点）";
        const isReady = !isRoot && ready.has(item.id);
        const label = isRoot
          ? ROOT_STATE_LABEL[item.root_state] || TICKET_STATUS_LABEL[item.status] || item.status || ""
          : isReady
            ? "就绪"
            : TICKET_STATUS_LABEL[item.status] || item.status || "";
        const pill = isRoot
          ? ROOT_STATE_PILL[item.root_state] || "gray"
          : item.status === "done"
            ? "green"
            : item.status === "failed"
              ? "red"
              : item.status === "running"
                ? "amber"
                : isReady
                  ? "blue"
                  : "gray";
        const attempt = item.attempt > 0 ? ` · attempt ${item.attempt}` : "";
        return `<div class="ticket-item ${escapeHtml(item.kind || "")} ${escapeHtml(item.status || "")}" data-ticket="${escapeHtml(item.code || "")}">
          <div class="ticket-head">
            <span class="ticket-code">${escapeHtml(item.code || "")}</span>
            <span class="ticket-kind">${isRoot ? "根工单" : "子工单"}</span>
            <span class="pill ${pill}">${escapeHtml(label)}</span>
          </div>
          <div class="ticket-title">${escapeHtml(item.title || "")}</div>
          <div class="ticket-meta">${escapeHtml(blockText)}${escapeHtml(attempt)}</div>
        </div>`;
      })
      .join("");
    const blockEdges = (graph.relations || [])
      .filter((rel) => rel.kind === "blocks")
      .map((rel) => `${codeById[rel.from_id] || rel.from_id} → ${codeById[rel.to_id] || rel.to_id}`);
    const readyCodes = [...ready].map((id) => codeById[id] || id);
    return (
      rows +
      `<div class="ticket-edges">blocks 依赖边（DAG）：${blockEdges.length ? escapeHtml(blockEdges.join(" · ")) : "无"}<br>ready 集合：${readyCodes.length ? escapeHtml(readyCodes.join("、")) : "（无）"}</div>`
    );
  }

  function ensureTicketGraph(rootId) {
    if (!rootId) return;
    const cached = state.ticketGraphs[rootId];
    const fresh = cached && Date.now() - (cached.fetchedAt || 0) < 4000;
    if (fresh || state.ticketLoading[rootId]) return;
    state.ticketLoading[rootId] = true;
    api(`/api/roots/${encodeURIComponent(rootId)}/tickets`)
      .then((graph) => {
        state.ticketGraphs[rootId] = { status: "ok", graph, fetchedAt: Date.now() };
      })
      .catch((err) => {
        state.ticketGraphs[rootId] = { status: "error", error: err.message, fetchedAt: Date.now() };
      })
      .finally(() => {
        state.ticketLoading[rootId] = false;
        renderInspector();
      });
  }

  // -------------------------------------------------------------------------
  // Sending messages + agent actions
  // -------------------------------------------------------------------------

  async function sendMessage(explicitText) {
    const input = $("composer-input");
    const explicit = explicitText != null;
    const text = (explicit ? explicitText : input.value).trim();
    const pending = (state.pendingAttachments || []).slice();
    if (!text && !(!explicit && pending.length)) return;
    const conv = activeConv();
    if (!conv) return;
    const sendBtn = $("send-btn");
    sendBtn.disabled = true;
    try {
      const payload = { sender_id: state.me, content: text };
      if (pending.length) payload.attachments = pending;
      const msg = await api(`/api/conversations/${encodeURIComponent(conv.id)}/messages`, {
        method: "POST",
        body: JSON.stringify(payload),
      });
      if (!explicit) {
        input.value = "";
        state.pendingAttachments = [];
        renderComposerAttachments();
        closeMentionPopup();
      }
      autoResizeInput();
      if (msg && msg.id) upsertMessage(msg, true);
    } catch (err) {
      toast(err.message);
    } finally {
      sendBtn.disabled = false;
      input.focus();
    }
  }

  async function doAction(action, rootId) {
    let text = null;
    if (action === "reject") {
      const reason = window.prompt("请输入驳回意见（会交给 worker 返工）：", "请补充更具体的结论、风险说明与下一步行动");
      if (reason == null) return;
      text = reason.trim() || "人工驳回，请修订交付物";
    }
    if (action === "cancel") {
      if (!window.confirm("确定取消这个任务吗？取消后旧 DAG 只读归档，如需继续请重新发起需求。")) return;
    }
    try {
      const result = await api("/api/agent/actions", {
        method: "POST",
        body: JSON.stringify({
          root_work_item_id: rootId,
          action,
          user_id: state.me,
          user_name: currentUser().name || "需求人",
          text,
        }),
      });
      if (result && result.message) toast(result.message);
      refreshRuntime();
      setTimeout(refreshRuntime, 600);
    } catch (err) {
      toast(err.message);
    }
  }

  async function ensureAgentDirectAndSend(text) {
    const agent = defaultAgentUser();
    let conv = state.conversations.find((c) => c.kind === "direct" && c.member_ids.includes(agent.id));
    if (!conv) {
      try {
        conv = await api("/api/conversations", {
          method: "POST",
          body: JSON.stringify({ kind: "direct", title: "", member_ids: [state.me, agent.id] }),
        });
        upsertConversation(conv);
      } catch (err) {
        toast(err.message);
        return;
      }
    }
    if (state.activeConvId !== conv.id) selectConversation(conv.id);
    await sendMessage(text);
  }

  // -------------------------------------------------------------------------
  // Modal: create group / direct conversation
  // -------------------------------------------------------------------------

  function openModal(mode) {
    state.modalMode = mode;
    $("modal-title").textContent = mode === "group" ? "发起群聊" : "发起单聊";
    $("modal-submit").textContent = mode === "group" ? "创建群聊" : "开始聊天";
    $("modal-name").value = "";
    const nameLabel = document.querySelector('label[for="modal-name"]');
    const nameInput = $("modal-name");
    if (mode === "group") {
      nameLabel.style.display = "";
      nameInput.style.display = "";
    } else {
      nameLabel.style.display = "none";
      nameInput.style.display = "none";
    }
    const candidates = state.users.filter((u) => u.id !== state.me);
    const inputType = mode === "group" ? "checkbox" : "radio";
    $("modal-members").innerHTML = candidates
      .map((u) => {
        const color = u.color || "#d6d3cb";
        return `<label class="member-option">
          <input type="${inputType}" name="member" value="${escapeHtml(u.id)}" />
          <span class="mini-avatar" style="background:${escapeHtml(color)}">${escapeHtml(initials(u.name))}</span>
          <span>${escapeHtml(u.name)}${isAgentUser(u) ? ` · Agent${u.acp_agent ? ` (${escapeHtml(u.acp_agent)})` : ""}` : ""}</span>
        </label>`;
      })
      .join("");
    $("modal-note").textContent =
      mode === "group"
        ? "群聊支持多人 + 多个 Agent；在群里 @ 某个 Agent 才会触发它。没有合适成员？去左侧「添加 Agent / 同事」。"
        : "选择一位成员开始单聊；与 Agent 单聊时消息会自动触发对应 Agent。";
    $("modal-backdrop").classList.remove("hidden");
  }

  function closeModal() {
    $("modal-backdrop").classList.add("hidden");
  }

  async function submitModal() {
    const mode = state.modalMode;
    const selected = Array.from(document.querySelectorAll("#modal-members input:checked")).map((el) => el.value);
    const name = $("modal-name").value.trim();
    if (mode === "group" && !name) {
      toast("请填写群聊名称");
      return;
    }
    if (!selected.length) {
      toast(mode === "group" ? "请至少选择一位成员" : "请选择一位聊天对象");
      return;
    }
    const payload =
      mode === "group"
        ? { kind: "group", title: name, member_ids: [state.me, ...selected] }
        : { kind: "direct", title: "", member_ids: [state.me, selected[0]] };
    try {
      const conv = await api("/api/conversations", {
        method: "POST",
        body: JSON.stringify(payload),
      });
      upsertConversation(conv);
      closeModal();
      selectConversation(conv.id);
      toast(mode === "group" ? "群聊已创建" : "已开始单聊");
    } catch (err) {
      toast(err.message);
    }
  }

  // -------------------------------------------------------------------------
  // Members modal: group membership + create human / Agent identities
  // -------------------------------------------------------------------------

  function closeMembersModal() {
    state.membersModalConvId = null;
    const backdrop = $("members-backdrop");
    if (backdrop) backdrop.classList.add("hidden");
  }

  function memberRowHtml(user, opts = {}) {
    const color = user.color || "#d6d3cb";
    const isMe = user.id === state.me;
    const role = isAgentUser(user)
      ? `Agent${user.acp_agent ? ` · acp:${user.acp_agent}` : " · 默认后端"}${user.instructions ? " · 已设人设" : ""}`
      : user.title || "成员";
    const editAction = isAgentUser(user)
      ? `<button class="small-btn member-action" type="button" data-agent-edit="${escapeHtml(user.id)}">${opts.directory ? "设置人设" : "设置"}</button>`
      : "";
    let action = "";
    if (!opts.directory) {
      action = opts.remove
        ? `<button class="small-btn danger member-action" type="button" data-member-remove="${escapeHtml(user.id)}"${isMe ? " disabled" : ""}>${isMe ? "我" : "移除"}</button>`
        : `<button class="small-btn member-action" type="button" data-member-add="${escapeHtml(user.id)}">添加到群聊</button>`;
    }
    return `<div class="member-row">
      <span class="mini-avatar" style="background:${escapeHtml(color)}">${escapeHtml(initials(user.name))}</span>
      <div class="member-row-main">
        <div class="member-row-name">${escapeHtml(user.name)}${isMe ? ' <span class="member-self">（我）</span>' : ""}</div>
        <div class="member-row-title">${escapeHtml(role)}</div>
      </div>
      <div class="member-row-actions">${editAction}${action}</div>
    </div>`;
  }

  function agentBindingOptions(selected) {
    const rt = state.runtime || {};
    const selectedValue = selected || "";
    const defaultName = rt.default_agent ? String(rt.default_agent).replace(/^acp:/, "") : "";
    const opts = [
      `<option value="">跟随默认执行后端${defaultName ? `（${escapeHtml(defaultName)}）` : ""}</option>`,
    ];
    const seen = new Set();
    for (const agent of rt.agents || []) {
      const value = String(agent.agent || agent.id || "").replace(/^acp:/, "");
      if (!value || seen.has(value)) continue;
      seen.add(value);
      const offline = agent.health && agent.health.ok === false ? "（离线）" : "";
      const label = `${agent.name || value}${offline}`;
      opts.push(`<option value="${escapeHtml(value)}"${value === selectedValue ? " selected" : ""}>${escapeHtml(label)}</option>`);
    }
    return opts.join("");
  }

  function refreshAgentBindingSelect() {
    const sel = $("new-agent-binding");
    if (!sel) return;
    const prev = sel.value;
    sel.innerHTML = agentBindingOptions(prev);
    if (prev) sel.value = prev;
  }

  function renderMembersModal() {
    const conv = state.membersModalConvId
      ? state.conversations.find((c) => c.id === state.membersModalConvId)
      : null;
    const title = $("members-title");
    if (title) title.textContent = conv ? `群成员 · ${conv.title}` : "添加 Agent / 同事";
    const groupSections = $("members-group-sections");
    if (groupSections) groupSections.classList.toggle("hidden", !conv);
    const directory = $("members-agent-directory");
    if (directory) {
      const showDirectory = !conv;
      directory.classList.toggle("hidden", !showDirectory);
      if (showDirectory) {
        const agents = state.users.filter((u) => isAgentUser(u));
        $("members-agents").innerHTML = agents.length
          ? agents.map((u) => memberRowHtml(u, { directory: true })).join("")
          : `<div class="members-empty">还没有 Agent；在下方创建一个。</div>`;
      }
    }
    if (conv) {
      const current = conv.member_ids.map((id) => userById(id)).filter(Boolean);
      const currentIds = new Set(conv.member_ids);
      const count = $("members-count");
      if (count) count.textContent = `${current.length} 人`;
      $("members-current").innerHTML = current.map((u) => memberRowHtml(u, { remove: true })).join("");
      const candidates = state.users.filter((u) => !currentIds.has(u.id));
      $("members-candidates").innerHTML = candidates.length
        ? candidates.map((u) => memberRowHtml(u, { remove: false })).join("")
        : `<div class="members-empty">所有已注册成员都在群里；可在下方创建新同事或 Agent。</div>`;
    }
    refreshAgentBindingSelect();
  }

  function openMembersModal(convId) {
    state.membersModalConvId = convId || null;
    renderMembersModal();
    $("members-backdrop").classList.remove("hidden");
    refreshRuntime().then(() => {
      if (!$("members-backdrop").classList.contains("hidden")) refreshAgentBindingSelect();
    });
  }

  // -------------------------------------------------------------------------
  // Agent settings modal: persona / ACP binding (PATCH /api/agents/{id})
  // -------------------------------------------------------------------------

  function closeAgentSettings() {
    state.agentSettingsId = null;
    const backdrop = $("agent-settings-backdrop");
    if (backdrop) backdrop.classList.add("hidden");
  }

  function openAgentSettings(agentId) {
    const user = userById(agentId);
    if (!isAgentUser(user)) {
      toast("找不到这个 Agent");
      return;
    }
    state.agentSettingsId = agentId;
    $("agent-settings-heading").textContent = `Agent 设置 · ${user.name}`;
    $("agent-settings-meta").textContent = `${user.id} · ${user.instructions ? "已配置专属人设" : "使用默认人设"}`;
    $("agent-settings-name").value = user.name;
    $("agent-settings-role").value = user.title || "";
    const bindingSelect = $("agent-settings-binding");
    bindingSelect.innerHTML = agentBindingOptions(user.acp_agent || "");
    bindingSelect.value = user.acp_agent || "";
    $("agent-settings-instructions").value = user.instructions || "";
    $("agent-settings-backdrop").classList.remove("hidden");
    refreshRuntime().then(() => {
      if (state.agentSettingsId !== agentId || $("agent-settings-backdrop").classList.contains("hidden")) return;
      const select = $("agent-settings-binding");
      if (!select) return;
      const prev = select.value;
      select.innerHTML = agentBindingOptions(prev);
      select.value = prev;
    });
    const nameInput = $("agent-settings-name");
    if (nameInput && !mobileNavMode()) nameInput.focus();
  }

  async function saveAgentSettings() {
    const agentId = state.agentSettingsId;
    if (!agentId) return;
    const name = $("agent-settings-name").value.trim();
    const title = $("agent-settings-role").value.trim();
    const binding = $("agent-settings-binding").value;
    const instructions = $("agent-settings-instructions").value.trim();
    if (!name) {
      toast("请填写 Agent 名字");
      $("agent-settings-name").focus();
      return;
    }
    const button = $("agent-settings-save");
    button.disabled = true;
    try {
      const updated = await api(`/api/agents/${encodeURIComponent(agentId)}`, {
        method: "PATCH",
        body: JSON.stringify({ name, title, acp_agent: binding, instructions }),
      });
      upsertUser(updated);
      closeAgentSettings();
      if (!$("members-backdrop").classList.contains("hidden")) renderMembersModal();
      toast(`已保存 ${updated.name} 的 Agent 设置`);
    } catch (err) {
      toast(err.message);
    } finally {
      button.disabled = false;
    }
  }

  // -------------------------------------------------------------------------
  // CSV people import (POST /api/users/import)
  // -------------------------------------------------------------------------

  function parsePeopleCsv(text) {
    const rows = [];
    const lines = String(text || "")
      .replace(/^\uFEFF/, "")
      .split(/\r?\n/);
    for (const raw of lines) {
      const line = raw.trim();
      if (!line || line.startsWith("#")) continue;
      const parts = line.split(/[,，\t]/).map((part) => part.trim());
      const name = parts[0] || "";
      const title = parts[1] || "";
      if (!rows.length && /^(name|姓名)$/i.test(name) && /^(title|职位|职责)$/i.test(title)) continue;
      if (!name && !title) continue;
      rows.push({ name, title });
    }
    return rows;
  }

  async function importPeopleCsv() {
    const textarea = $("import-people");
    const button = $("btn-import-people");
    const resultEl = $("import-result");
    const rows = parsePeopleCsv(textarea.value);
    if (!rows.length) {
      toast("请粘贴 CSV 内容：每行 姓名,职位");
      textarea.focus();
      return;
    }
    button.disabled = true;
    try {
      const result = await api("/api/users/import", {
        method: "POST",
        body: JSON.stringify({ users: rows }),
      });
      const created = result.created || [];
      const skipped = result.skipped || [];
      for (const user of created) upsertUser(user);
      const inGroup = Boolean(
        state.membersModalConvId &&
          state.conversations.some((c) => c.id === state.membersModalConvId && c.kind === "group"),
      );
      resultEl.textContent =
        `成功导入 ${created.length} 位同事` +
        (inGroup && created.length ? "，可在上方「添加已有成员」加入本群" : "") +
        (skipped.length ? `；跳过 ${skipped.length} 行：${skipped.map((s) => `${s.name || "(空)"}（${s.error}）`).join("；")}` : "");
      if (created.length) {
        textarea.value = "";
        renderMembersModal();
      }
      toast(`已导入 ${created.length} 位同事${skipped.length ? `，跳过 ${skipped.length} 行` : ""}`);
    } catch (err) {
      toast(err.message);
    } finally {
      button.disabled = false;
    }
  }

  async function addExistingMember(userId) {
    const convId = state.membersModalConvId;
    if (!convId || !userId) return;
    try {
      const conv = await api(`/api/conversations/${convId}/members`, {
        method: "POST",
        body: JSON.stringify({ user_ids: [userId] }),
      });
      upsertConversation(conv);
      renderMembersModal();
      const user = userById(userId);
      toast(`已把 ${user ? user.name : "成员"} 加入群聊`);
    } catch (err) {
      toast(err.message);
    }
  }

  async function removeGroupMember(userId) {
    const convId = state.membersModalConvId;
    if (!convId || !userId) return;
    try {
      const conv = await api(`/api/conversations/${convId}/members/${encodeURIComponent(userId)}`, {
        method: "DELETE",
      });
      upsertConversation(conv);
      renderMembersModal();
      const user = userById(userId);
      toast(`已把 ${user ? user.name : "成员"} 移出群聊`);
    } catch (err) {
      toast(err.message);
    }
  }

  async function createMemberFromForm(kind) {
    const isAgent = kind === "agent";
    const nameInput = $(isAgent ? "new-agent-name" : "new-human-name");
    const titleInput = $(isAgent ? "new-agent-title" : "new-human-title");
    const button = $(isAgent ? "btn-create-agent" : "btn-create-human");
    const name = nameInput.value.trim();
    const title = titleInput.value.trim();
    if (!name) {
      toast(isAgent ? "请填写 Agent 名字" : "请填写同事姓名");
      nameInput.focus();
      return;
    }
    button.disabled = true;
    try {
      let user;
      if (isAgent) {
        const binding = $("new-agent-binding").value;
        user = await api("/api/agents", {
          method: "POST",
          body: JSON.stringify({ name, title: title || undefined, acp_agent: binding || null }),
        });
      } else {
        user = await api("/api/users", {
          method: "POST",
          body: JSON.stringify({ name, title: title || undefined }),
        });
      }
      upsertUser(user);
      const convId = state.membersModalConvId;
      const inGroup = convId && state.conversations.some((c) => c.id === convId && c.kind === "group");
      if (inGroup) {
        const conv = await api(`/api/conversations/${convId}/members`, {
          method: "POST",
          body: JSON.stringify({ user_ids: [user.id] }),
        });
        upsertConversation(conv);
      }
      nameInput.value = "";
      titleInput.value = "";
      renderMembersModal();
      toast(
        isAgent
          ? `已创建 Agent ${user.name}${inGroup ? " 并加入群聊" : "，可在发起群聊/单聊时选择"}`
          : `已添加同事 ${user.name}${inGroup ? " 并加入群聊" : "，可在发起群聊/单聊时选择"}`,
      );
    } catch (err) {
      toast(err.message);
    } finally {
      button.disabled = false;
    }
  }

  // -------------------------------------------------------------------------
  // 2.0 Organization & digital employee management
  // -------------------------------------------------------------------------

  function isOrgModalOpen() {
    const backdrop = $("org-backdrop");
    return Boolean(backdrop && !backdrop.classList.contains("hidden"));
  }

  function deptById(id) {
    return (state.departments || []).find((d) => d.id === id) || null;
  }

  function deptName(id) {
    const dept = deptById(id);
    return dept ? dept.name : "未分配部门";
  }

  function closeOrgModal() {
    const backdrop = $("org-backdrop");
    if (backdrop) backdrop.classList.add("hidden");
  }

  function orgDeptOptions(selected, allLabel) {
    const current = selected || "";
    const opts = allLabel ? [`<option value="">${escapeHtml(allLabel)}</option>`] : [];
    for (const dept of state.departments || []) {
      opts.push(`<option value="${escapeHtml(dept.id)}"${dept.id === current ? " selected" : ""}>${escapeHtml(dept.name)}</option>`);
    }
    return opts.join("");
  }

  function orgManagerOptions(selected, excludeId) {
    const current = selected || "";
    const opts = [`<option value="">无直属上级</option>`];
    for (const user of state.users || []) {
      if (excludeId && user.id === excludeId) continue;
      const label = `${user.name}（${isAgentUser(user) ? "数字员工" : "人类成员"}${user.title ? ` · ${user.title}` : ""}）`;
      opts.push(`<option value="${escapeHtml(user.id)}"${user.id === current ? " selected" : ""}>${escapeHtml(label)}</option>`);
    }
    return opts.join("");
  }

  function syncOrgEditorKind() {
    const kindEl = $("org-new-kind");
    const isAgent = Boolean(kindEl && kindEl.value === "agent");
    const binding = $("org-new-binding");
    const instructions = $("org-new-instructions");
    if (binding) binding.classList.toggle("hidden", !isAgent);
    if (instructions) instructions.classList.toggle("hidden", !isAgent);
    const editId = $("org-edit-id") && $("org-edit-id").value;
    if (!editId) {
      const deptSel = $("org-new-dept");
      if (deptSel) {
        const preferred = isAgent ? "dept_digital" : "dept_engineering";
        if (deptById(preferred) && (!deptSel.value || !deptById(deptSel.value))) {
          deptSel.value = preferred;
        }
      }
    }
  }

  function resetOrgEditor() {
    const editId = $("org-edit-id");
    if (editId) editId.value = "";
    const kindEl = $("org-new-kind");
    if (kindEl) {
      kindEl.disabled = false;
      kindEl.value = "human";
    }
    for (const id of ["org-new-name", "org-new-title", "org-new-employee-no", "org-new-instructions"]) {
      const el = $(id);
      if (el) el.value = "";
    }
    const deptSel = $("org-new-dept");
    if (deptSel) deptSel.value = "dept_engineering";
    const managerSel = $("org-new-manager");
    if (managerSel) managerSel.value = "";
    const statusSel = $("org-new-status");
    if (statusSel) statusSel.value = "active";
    const bindingSel = $("org-new-binding");
    if (bindingSel) bindingSel.innerHTML = agentBindingOptions("");
    const title = $("org-editor-title");
    if (title) title.textContent = "添加成员 / 数字员工";
    const saveBtn = $("org-member-save");
    if (saveBtn) saveBtn.textContent = "添加成员";
    for (const id of ["org-member-cancel", "org-editor-reset"]) {
      const el = $(id);
      if (el) el.classList.add("hidden");
    }
    syncOrgEditorKind();
  }

  function startEditOrgMember(user) {
    if (!user) return;
    const editId = $("org-edit-id");
    if (editId) editId.value = user.id;
    const kindEl = $("org-new-kind");
    if (kindEl) {
      kindEl.value = isAgentUser(user) ? "agent" : "human";
      kindEl.disabled = true;
    }
    $("org-new-name").value = user.name || "";
    $("org-new-title").value = user.title || "";
    $("org-new-dept").innerHTML = orgDeptOptions(user.department_id || "");
    $("org-new-dept").value = user.department_id || "";
    $("org-new-manager").innerHTML = orgManagerOptions(user.manager_id || "", user.id);
    $("org-new-manager").value = user.manager_id || "";
    $("org-new-employee-no").value = user.employee_no || "";
    $("org-new-status").value = user.status === "disabled" ? "disabled" : "active";
    $("org-new-binding").innerHTML = agentBindingOptions(user.acp_agent || "");
    $("org-new-binding").value = user.acp_agent || "";
    $("org-new-instructions").value = user.instructions || "";
    $("org-editor-title").textContent = `编辑成员 · ${user.name}`;
    $("org-member-save").textContent = "保存修改";
    $("org-member-cancel").classList.remove("hidden");
    $("org-editor-reset").classList.remove("hidden");
    syncOrgEditorKind();
  }

  function renderOrgModal() {
    const org = state.organization || { id: "org_default", name: "Super Agent 组织", description: "" };
    const nameInput = $("org-name");
    if (nameInput && document.activeElement !== nameInput) nameInput.value = org.name || "";
    const descInput = $("org-description");
    if (descInput && document.activeElement !== descInput) descInput.value = org.description || "";

    const users = state.users || [];
    const departments = state.departments || [];
    const humans = users.filter((u) => !isAgentUser(u)).length;
    const agents = users.filter((u) => isAgentUser(u)).length;
    const disabled = users.filter((u) => u.status === "disabled").length;
    const statsEl = $("org-stats");
    if (statsEl) {
      statsEl.textContent = `组织成员 ${users.length} 人 · 人类成员 ${humans} · 数字员工 ${agents} · 停用 ${disabled} · 部门 ${departments.length}`;
    }

    // Department list with member counts.
    const deptList = $("org-dept-list");
    if (deptList) {
      const currentDeptFilter = $("org-filter-dept") ? $("org-filter-dept").value : "";
      const counts = {};
      for (const u of users) {
        const key = u.department_id || "";
        counts[key] = (counts[key] || 0) + 1;
      }
      deptList.innerHTML = departments.length
        ? departments
            .map((dept) => {
              const parent = dept.parent_id ? deptById(dept.parent_id) : null;
              const meta = `${counts[dept.id] || 0} 人${parent ? ` · 上级 ${parent.name}` : ""}${dept.description ? ` · ${dept.description}` : ""}`;
              return `<div class="org-dept-row${currentDeptFilter === dept.id ? " active" : ""}" data-org-dept-row="${escapeHtml(dept.id)}">
                <div class="org-dept-main">
                  <div class="org-dept-name">${escapeHtml(dept.name)}</div>
                  <div class="org-dept-meta" title="${escapeHtml(meta)}">${escapeHtml(meta)}</div>
                </div>
                <div class="org-dept-actions">
                  <button class="small-btn member-action" type="button" data-org-dept-edit="${escapeHtml(dept.id)}">编辑</button>
                  <button class="small-btn danger member-action" type="button" data-org-dept-delete="${escapeHtml(dept.id)}">删除</button>
                </div>
              </div>`;
            })
            .join("")
        : `<div class="members-empty">暂无部门，点击「新增部门」创建</div>`;
    }

    // Filter selects preserve current values.
    const filterDept = $("org-filter-dept");
    if (filterDept) {
      const prev = filterDept.value;
      filterDept.innerHTML = orgDeptOptions(prev, "全部部门");
      filterDept.value = prev && deptById(prev) ? prev : "";
    }
    const newDept = $("org-new-dept");
    if (newDept) {
      const prev = newDept.value;
      newDept.innerHTML = orgDeptOptions(prev);
      if (prev && deptById(prev)) newDept.value = prev;
    }
    const deptParent = $("org-dept-parent");
    if (deptParent) {
      const prev = deptParent.value;
      deptParent.innerHTML = orgDeptOptions(prev, "无上级部门");
      deptParent.value = prev && deptById(prev) ? prev : "";
    }
    const managerSel = $("org-new-manager");
    if (managerSel) {
      const prev = managerSel.value;
      const editId = $("org-edit-id") ? $("org-edit-id").value : "";
      managerSel.innerHTML = orgManagerOptions(prev, editId);
      managerSel.value = prev;
    }
    const bindingSel = $("org-new-binding");
    if (bindingSel) {
      const prev = bindingSel.value;
      bindingSel.innerHTML = agentBindingOptions(prev);
      bindingSel.value = prev;
    }
    syncOrgEditorKind();

    // Member list with filters.
    const filterKind = $("org-filter-kind") ? $("org-filter-kind").value : "";
    const deptFilter = $("org-filter-dept") ? $("org-filter-dept").value : "";
    const q = $("org-search") ? $("org-search").value.trim().toLowerCase() : "";
    const qMatch = (u) => {
      if (!q) return true;
      const hay = [u.name, u.title, u.employee_no, u.id, deptName(u.department_id), u.acp_agent || ""].join(" ").toLowerCase();
      return hay.includes(q);
    };
    const filtered = users
      .filter((u) => !deptFilter || u.department_id === deptFilter)
      .filter((u) => !filterKind || (filterKind === "agent" ? isAgentUser(u) : !isAgentUser(u)))
      .filter(qMatch)
      .sort((a, b) => {
        if (isAgentUser(a) !== isAgentUser(b)) return isAgentUser(a) ? 1 : -1;
        return String(a.name || "").localeCompare(String(b.name || ""), "zh-CN");
      });
    const memberList = $("org-member-list");
    if (memberList) {
      memberList.innerHTML = filtered.length
        ? filtered
            .map((user) => {
              const isMe = user.id === state.me;
              const isDigital = isAgentUser(user);
              const disabled = user.status === "disabled";
              const manager = user.manager_id ? userById(user.manager_id) : null;
              const metaParts = [deptName(user.department_id), user.title || "成员"];
              if (user.employee_no) metaParts.push(`工号 ${user.employee_no}`);
              if (manager) metaParts.push(`上级 ${manager.name}`);
              if (isDigital) metaParts.push(`ACP ${user.acp_agent ? "acp:" + user.acp_agent : "默认后端"}${user.instructions ? " · 已设人设" : ""}`);
              return `<div class="org-member-row" data-org-member-row="${escapeHtml(user.id)}">
                <span class="mini-avatar" style="background:${escapeHtml(user.color || "#d6d3cb")}">${escapeHtml(initials(user.name))}</span>
                <div class="org-member-main">
                  <div class="org-member-name">
                    <span>${escapeHtml(user.name)}</span>
                    <span class="org-badge${isDigital ? " digital" : ""}">${isDigital ? "数字员工" : "人类成员"}</span>
                    ${disabled ? '<span class="org-badge disabled">已停用</span>' : ""}
                    ${isMe ? '<span class="member-self">（我）</span>' : ""}
                  </div>
                  <div class="org-member-meta" title="${escapeHtml(metaParts.join(" · "))}">${escapeHtml(metaParts.join(" · "))}</div>
                </div>
                <div class="org-member-actions">
                  ${isMe ? "" : `<button class="small-btn member-action" type="button" data-org-member-chat="${escapeHtml(user.id)}">单聊</button>`}
                  <button class="small-btn member-action" type="button" data-org-member-edit="${escapeHtml(user.id)}">编辑</button>
                  ${isMe ? "" : `<button class="small-btn ${disabled ? "" : "danger"} member-action" type="button" data-org-member-toggle="${escapeHtml(user.id)}">${disabled ? "启用" : "停用"}</button>`}
                </div>
              </div>`;
            })
            .join("")
        : `<div class="members-empty">没有符合条件的成员</div>`;
    }
  }

  async function refreshOrgData() {
    const data = await api("/api/organization");
    if (!data) return;
    state.organization = data.organization || state.organization;
    state.departments = data.departments || [];
    if (Array.isArray(data.members)) state.users = data.members;
    renderOrgModal();
    renderConvList();
    renderHeader();
  }

  async function openOrgModal() {
    resetOrgEditor();
    renderOrgModal();
    $("org-backdrop").classList.remove("hidden");
    try {
      await refreshOrgData();
    } catch (err) {
      toast(err.message);
    }
  }

  async function saveOrganizationInfo() {
    const name = $("org-name").value.trim();
    const description = $("org-description").value.trim();
    if (!name) {
      toast("请填写组织名称");
      $("org-name").focus();
      return;
    }
    const button = $("org-save");
    button.disabled = true;
    try {
      const org = await api("/api/organization", {
        method: "PATCH",
        body: JSON.stringify({ name, description }),
      });
      state.organization = org;
      renderOrgModal();
      toast("已保存组织信息");
    } catch (err) {
      toast(err.message);
    } finally {
      button.disabled = false;
    }
  }

  function openDeptForm(dept) {
    const form = $("org-dept-form");
    if (!form) return;
    form.classList.remove("hidden");
    $("org-dept-id").value = dept ? dept.id : "";
    $("org-dept-name").value = dept ? dept.name : "";
    $("org-dept-desc").value = dept ? dept.description || "" : "";
    const parentSel = $("org-dept-parent");
    parentSel.innerHTML = orgDeptOptions(dept ? dept.parent_id || "" : "", "无上级部门");
    parentSel.value = dept ? dept.parent_id || "" : "";
    const saveBtn = $("org-dept-save");
    if (saveBtn) saveBtn.textContent = dept ? "保存部门修改" : "创建部门";
    $("org-dept-name").focus();
  }

  function closeDeptForm() {
    const form = $("org-dept-form");
    if (form) form.classList.add("hidden");
    $("org-dept-id").value = "";
  }

  async function saveOrgDept() {
    const id = $("org-dept-id").value;
    const name = $("org-dept-name").value.trim();
    const description = $("org-dept-desc").value.trim();
    const parent_id = $("org-dept-parent").value;
    if (!name) {
      toast("请填写部门名称");
      $("org-dept-name").focus();
      return;
    }
    const button = $("org-dept-save");
    button.disabled = true;
    try {
      const dept = await api(id ? `/api/departments/${encodeURIComponent(id)}` : "/api/departments", {
        method: id ? "PATCH" : "POST",
        body: JSON.stringify({ name, description, parent_id }),
      });
      if (dept && dept.id) {
        const idx = state.departments.findIndex((d) => d.id === dept.id);
        if (idx === -1) state.departments.push(dept);
        else state.departments[idx] = dept;
      }
      closeDeptForm();
      renderOrgModal();
      toast(id ? "已保存部门" : "已创建部门");
    } catch (err) {
      toast(err.message);
    } finally {
      button.disabled = false;
    }
  }

  async function deleteOrgDept(id) {
    const dept = deptById(id);
    if (!dept || !window.confirm(`确定删除部门「${dept.name}」吗？部门下有成员或子部门时无法删除。`)) return;
    try {
      await api(`/api/departments/${encodeURIComponent(id)}`, { method: "DELETE" });
      state.departments = state.departments.filter((d) => d.id !== id);
      renderOrgModal();
      toast(`已删除部门 ${dept.name}`);
    } catch (err) {
      toast(err.message);
    }
  }

  async function saveOrgMember() {
    const id = $("org-edit-id").value;
    const kind = $("org-new-kind").value;
    const isAgent = kind === "agent";
    const name = $("org-new-name").value.trim();
    const title = $("org-new-title").value.trim();
    if (!name) {
      toast(isAgent ? "请填写数字员工名字" : "请填写成员姓名");
      $("org-new-name").focus();
      return;
    }
    const payload = {
      name,
      title,
      department_id: $("org-new-dept").value,
      manager_id: $("org-new-manager").value,
      employee_no: $("org-new-employee-no").value.trim(),
    };
    if (id) payload.status = $("org-new-status").value;
    if (isAgent) {
      payload.acp_agent = $("org-new-binding").value;
      payload.instructions = $("org-new-instructions").value.trim();
    }
    const button = $("org-member-save");
    button.disabled = true;
    try {
      let saved;
      if (id) {
        saved = await api(`/api/users/${encodeURIComponent(id)}`, {
          method: "PATCH",
          body: JSON.stringify(payload),
        });
      } else if (isAgent) {
        saved = await api("/api/agents", { method: "POST", body: JSON.stringify(payload) });
      } else {
        saved = await api("/api/users", { method: "POST", body: JSON.stringify(payload) });
      }
      upsertUser(saved);
      resetOrgEditor();
      await refreshOrgData();
      toast(id ? `已保存 ${saved.name} 的成员信息` : `已添加${isAgent ? "数字员工" : "成员"} ${saved.name}`);
    } catch (err) {
      toast(err.message);
    } finally {
      button.disabled = false;
    }
  }

  async function toggleOrgMember(user) {
    if (!user || user.id === state.me) return;
    const nextStatus = user.status === "disabled" ? "active" : "disabled";
    try {
      const updated = await api(`/api/users/${encodeURIComponent(user.id)}`, {
        method: "PATCH",
        body: JSON.stringify({ status: nextStatus }),
      });
      upsertUser(updated);
      renderOrgModal();
      toast(`${updated.name} 已${nextStatus === "disabled" ? "停用" : "启用"}`);
    } catch (err) {
      toast(err.message);
    }
  }

  async function openDirectWithOrgMember(userId) {
    if (!userId || userId === state.me) return;
    try {
      const conv = await api("/api/conversations", {
        method: "POST",
        body: JSON.stringify({ kind: "direct", member_ids: [state.me, userId] }),
      });
      upsertConversation(conv);
      closeOrgModal();
      selectConversation(conv.id);
      const user = userById(userId);
      toast(`已打开与 ${user ? user.name : "成员"} 的单聊`);
    } catch (err) {
      toast(err.message);
    }
  }

  // -------------------------------------------------------------------------
  // Composer @ mention autocomplete (members = humans + Agents)
  // -------------------------------------------------------------------------

  function updateMentionTrigger() {
    const button = $("btn-mention");
    if (!button) return;
    const conv = activeConv();
    button.classList.toggle("hidden", !(conv && mentionableMembers(conv).length));
  }

  function getMentionQuery() {
    const input = $("composer-input");
    if (!input) return null;
    const pos = input.selectionStart == null ? input.value.length : input.selectionStart;
    const endPos = input.selectionEnd == null ? pos : input.selectionEnd;
    if (pos !== endPos) return null;
    const before = input.value.slice(0, pos);
    const match = before.match(/(^|[^\w@])@([^\s@]*)$/);
    if (!match) return null;
    return { start: pos - match[2].length - 1, end: pos, query: match[2] };
  }

  function closeMentionPopup() {
    state.mention = { open: false, items: [], index: 0, start: 0, end: 0, query: "" };
    const popup = $("mention-popup");
    if (popup) {
      popup.classList.add("hidden");
      popup.innerHTML = "";
    }
  }

  function renderMentionPopup() {
    const popup = $("mention-popup");
    if (!popup) return;
    if (!state.mention.open) {
      popup.classList.add("hidden");
      popup.innerHTML = "";
      return;
    }
    popup.classList.remove("hidden");
    if (!state.mention.items.length) {
      popup.innerHTML = `<div class="mention-empty">没有匹配的成员</div>`;
      return;
    }
    popup.innerHTML = state.mention.items
      .map((user, index) => {
        const role = isAgentUser(user)
          ? `Agent${user.acp_agent ? ` · ${user.acp_agent}` : ""}`
          : user.title || "成员";
        return `<button type="button" class="mention-item${index === state.mention.index ? " active" : ""}" role="option" aria-selected="${index === state.mention.index}" data-mention-id="${escapeHtml(user.id)}">
          <span class="mini-avatar" style="background:${escapeHtml(user.color || "#d6d3cb")}">${escapeHtml(initials(user.name))}</span>
          <span class="mention-main"><span class="mention-name">${escapeHtml(user.name)}</span><span class="mention-role">${escapeHtml(role)}</span></span>
        </button>`;
      })
      .join("");
    const active = popup.querySelector(".mention-item.active");
    if (active && active.scrollIntoView) active.scrollIntoView({ block: "nearest" });
  }

  function updateMentionPopup() {
    const conv = activeConv();
    const info = getMentionQuery();
    if (!conv || !info) {
      closeMentionPopup();
      return;
    }
    const query = info.query.toLowerCase();
    const items = mentionableMembers(conv).filter((user) => {
      if (!query) return true;
      return (
        user.name.toLowerCase().includes(query) ||
        (user.title || "").toLowerCase().includes(query) ||
        (isAgentUser(user) && "agent".includes(query))
      );
    });
    const sameQuery = state.mention.open && state.mention.query === query && state.mention.start === info.start;
    const index = sameQuery && state.mention.items.length ? Math.min(state.mention.index, items.length - 1) : 0;
    state.mention = {
      open: true,
      items,
      index: Math.max(0, index),
      start: info.start,
      end: info.end,
      query,
    };
    renderMentionPopup();
  }

  function selectMention(user) {
    if (!user) return;
    const input = $("composer-input");
    const info = state.mention;
    const start = Number.isInteger(info.start) ? info.start : input.selectionStart || 0;
    const end = Number.isInteger(info.end) ? info.end : input.selectionStart || 0;
    const before = input.value.slice(0, start);
    const after = input.value.slice(end);
    const inserted = `${mentionToken(user)} `;
    input.value = before + inserted + after;
    const caret = (before + inserted).length;
    try {
      input.setSelectionRange(caret, caret);
    } catch (_) {
      /* ignore */
    }
    closeMentionPopup();
    input.focus();
    autoResizeInput();
  }

  function insertMentionTrigger() {
    const input = $("composer-input");
    if (!input) return;
    const pos = input.selectionStart == null ? input.value.length : input.selectionStart;
    const before = input.value.slice(0, pos);
    const after = input.value.slice(pos);
    const needsSpace = before && !/[\s(（,，。；;]$/.test(before);
    const inserted = `${needsSpace ? " " : ""}@`;
    input.value = before + inserted + after;
    const caret = (before + inserted).length;
    try {
      input.setSelectionRange(caret, caret);
    } catch (_) {
      /* ignore */
    }
    input.focus();
    autoResizeInput();
    updateMentionPopup();
  }

  // -------------------------------------------------------------------------
  // Responsive shell: sidebar drawer (<=900px) + workbench drawer (<=1280px)
  // -------------------------------------------------------------------------

  const INSPECTOR_DRAWER_MQ = window.matchMedia("(max-width: 1280px)");
  const MOBILE_NAV_MQ = window.matchMedia("(max-width: 900px)");

  function inspectorIsDrawer() {
    return INSPECTOR_DRAWER_MQ.matches;
  }

  function mobileNavMode() {
    return MOBILE_NAV_MQ.matches;
  }

  function isInspectorVisible() {
    if (inspectorIsDrawer()) return document.body.classList.contains("inspector-open");
    return !document.body.classList.contains("inspector-collapsed");
  }

  function setSidebarOpen(open) {
    document.body.classList.toggle("sidebar-open", Boolean(open));
    syncShellUi();
  }

  function setInspectorOpen(open) {
    if (inspectorIsDrawer()) {
      document.body.classList.toggle("inspector-open", Boolean(open));
      document.body.classList.remove("inspector-collapsed");
    } else {
      document.body.classList.toggle("inspector-collapsed", !open);
      document.body.classList.remove("inspector-open");
    }
    syncShellUi();
  }

  function syncShellUi() {
    const drawerOpen =
      document.body.classList.contains("sidebar-open") || document.body.classList.contains("inspector-open");
    const backdrop = $("shell-backdrop");
    if (backdrop) backdrop.classList.toggle("is-visible", drawerOpen);
    const workbenchBtn = $("btn-workbench");
    if (workbenchBtn) workbenchBtn.setAttribute("aria-expanded", String(isInspectorVisible()));
    const menuBtn = $("btn-sidebar-toggle");
    if (menuBtn) menuBtn.setAttribute("aria-expanded", String(document.body.classList.contains("sidebar-open")));
  }

  function closeShellDrawers() {
    document.body.classList.remove("sidebar-open", "inspector-open");
    syncShellUi();
  }

  function handleViewportModeChange() {
    if (!inspectorIsDrawer()) document.body.classList.remove("inspector-open");
    if (!mobileNavMode()) document.body.classList.remove("sidebar-open");
    syncShellUi();
  }

  if (typeof INSPECTOR_DRAWER_MQ.addEventListener === "function") {
    INSPECTOR_DRAWER_MQ.addEventListener("change", handleViewportModeChange);
    MOBILE_NAV_MQ.addEventListener("change", handleViewportModeChange);
  }
  window.addEventListener("resize", handleViewportModeChange);

  // -------------------------------------------------------------------------
  // Event wiring
  // -------------------------------------------------------------------------

  function autoResizeInput() {
    const input = $("composer-input");
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 140)}px`;
  }

  document.addEventListener("click", (event) => {
    if (state.mention.open && !(event.target.closest && event.target.closest(".composer"))) {
      closeMentionPopup();
    }
    const mentionItem = event.target.closest && event.target.closest("[data-mention-id]");
    if (mentionItem) {
      selectMention(userById(mentionItem.getAttribute("data-mention-id")));
      return;
    }
    const addMemberEl = event.target.closest && event.target.closest("[data-member-add]");
    if (addMemberEl) {
      addExistingMember(addMemberEl.getAttribute("data-member-add"));
      return;
    }
    const removeMemberEl = event.target.closest && event.target.closest("[data-member-remove]");
    if (removeMemberEl) {
      removeGroupMember(removeMemberEl.getAttribute("data-member-remove"));
      return;
    }
    const agentEditEl = event.target.closest && event.target.closest("[data-agent-edit]");
    if (agentEditEl) {
      openAgentSettings(agentEditEl.getAttribute("data-agent-edit"));
      return;
    }
    const zoomBtn = event.target.closest && event.target.closest("[data-dag-zoom]");
    if (zoomBtn) {
      handleDagZoomClick(zoomBtn);
      return;
    }
    const dagEl = event.target.closest && event.target.closest("[data-dag-node]");
    if (dagEl) {
      if (Date.now() - (state.dagDraggedAt || 0) < 250) return;
      const shell = dagEl.closest ? dagEl.closest(".dag-shell") : null;
      const scope = shell ? shell.getAttribute("data-dag-scope") : null;
      if (scope === "replay") {
        state.replayNodeKey = dagEl.getAttribute("data-dag-node");
        renderRuntimeOverlay();
        return;
      }
      const inOverlay = Boolean(dagEl.closest("#runtime-overlay"));
      selectDagNode(dagEl.getAttribute("data-dag-root") || null, dagEl.getAttribute("data-dag-node"), inOverlay);
      return;
    }
    const target = event.target.closest("[data-conv]");
    if (target) {
      selectConversation(target.getAttribute("data-conv"));
      return;
    }
    const actionEl = event.target.closest("[data-action]");
    if (actionEl) {
      const action = actionEl.getAttribute("data-action");
      if (action === "inspect") {
        const nextRoot = actionEl.getAttribute("data-root");
        if (state.selectedRootId !== nextRoot) state.selectedNodeKey = null;
        state.selectedRootId = nextRoot;
        state.followLatest = false;
        renderMessages();
        renderInspector();
        if (inspectorIsDrawer()) setInspectorOpen(true);
      } else if (action === "open-runtime") {
        if (actionEl.getAttribute("data-root")) state.selectedRootId = actionEl.getAttribute("data-root");
        openRuntimeModal();
      } else if (action === "rt-open-root") {
        const rootId = actionEl.getAttribute("data-root");
        state.selectedRootId = rootId;
        state.selectedNodeKey = null;
        state.followLatest = false;
        closeRuntimeModal();
        renderMessages();
        renderInspector();
        if (inspectorIsDrawer()) setInspectorOpen(true);
      } else if (action === "rt-view") {
        const nextView = actionEl.getAttribute("data-view") || "tasks";
        if (nextView !== "replay") stopReplay();
        state.rtView = nextView;
        renderRuntimeOverlay();
      } else if (action === "rt-agent-filter") {
        state.rtAgentFilter = actionEl.getAttribute("data-agent") || "all";
        renderRuntimeOverlay();
      } else if (action === "replay-prev") {
        stopReplay();
        if (state.replayIndex != null) state.replayIndex = Math.max(0, state.replayIndex - 1);
        renderRuntimeOverlay();
      } else if (action === "replay-next") {
        stopReplay();
        const total = (state.rtHistory && state.rtHistory.events && state.rtHistory.events.length) || 0;
        if (state.replayIndex != null && total) state.replayIndex = Math.min(total - 1, state.replayIndex + 1);
        renderRuntimeOverlay();
      } else if (action === "replay-end") {
        stopReplay();
        const total = (state.rtHistory && state.rtHistory.events && state.rtHistory.events.length) || 0;
        state.replayIndex = Math.max(0, total - 1);
        renderRuntimeOverlay();
      } else if (action === "replay-toggle-play") {
        if (state.replayPlaying) {
          stopReplay();
          renderRuntimeOverlay();
        } else {
          const events = (state.rtHistory && state.rtHistory.events) || [];
          if (!events.length) return;
          if (state.replayIndex == null || state.replayIndex >= events.length - 1) state.replayIndex = 0;
          state.replayPlaying = true;
          state.replayTimer = setInterval(() => {
            const currentEvents = (state.rtHistory && state.rtHistory.events) || [];
            if (!state.runtimeModalOpen || state.rtView !== "replay") {
              stopReplay();
              return;
            }
            if (state.replayIndex == null || state.replayIndex >= currentEvents.length - 1) {
              stopReplay();
              renderRuntimeOverlay();
              return;
            }
            state.replayIndex += 1;
            renderRuntimeOverlay();
          }, 800);
          renderRuntimeOverlay();
        }
      } else if (action === "quick") {
        event.preventDefault();
        sendMessage(actionEl.getAttribute("data-text"));
      } else if (action === "hint") {
        const text = actionEl.getAttribute("data-text") || "";
        const conv = activeConv();
        const agents = agentMembers(conv);
        const prefix = conv && conv.kind === "group" && agents.length ? `${mentionToken(agents[0])} ` : "";
        $("composer-input").value = prefix + text;
        closeMentionPopup();
        $("composer-input").focus();
        autoResizeInput();
      } else if (action === "suggest") {
        ensureAgentDirectAndSend(actionEl.getAttribute("data-text"));
      } else if (action === "accept" || action === "reject" || action === "cancel" || action === "retry") {
        doAction(action, actionEl.getAttribute("data-root"));
      }
      return;
    }
    if (event.target.closest(".artifact-item")) {
      return;
    }
  });

  $("send-btn").addEventListener("click", () => sendMessage());
  const attachBtn = $("btn-attach");
  const attachInput = $("composer-file");
  if (attachBtn && attachInput) {
    attachBtn.addEventListener("click", () => attachInput.click());
    attachInput.addEventListener("change", async () => {
      const files = Array.from(attachInput.files || []);
      attachInput.value = "";
      await uploadPendingFiles(files);
    });
  }
  $("composer-input").addEventListener("paste", async (event) => {
    const files = Array.from((event.clipboardData && event.clipboardData.files) || []);
    if (!files.length) return;
    event.preventDefault();
    await uploadPendingFiles(files);
  });
  document.addEventListener("click", (event) => {
    const removeBtn = event.target && event.target.closest && event.target.closest("[data-remove-attach]");
    if (!removeBtn) return;
    const idx = Number(removeBtn.getAttribute("data-remove-attach"));
    if (Number.isInteger(idx) && idx >= 0) {
      state.pendingAttachments.splice(idx, 1);
      renderComposerAttachments();
    }
  });
  $("composer-input").addEventListener("keydown", (event) => {
    const mention = state.mention;
    if (mention.open) {
      if (event.key === "ArrowDown" && mention.items.length) {
        event.preventDefault();
        mention.index = (mention.index + 1) % mention.items.length;
        renderMentionPopup();
        return;
      }
      if (event.key === "ArrowUp" && mention.items.length) {
        event.preventDefault();
        mention.index = (mention.index - 1 + mention.items.length) % mention.items.length;
        renderMentionPopup();
        return;
      }
      if ((event.key === "Enter" || event.key === "Tab") && mention.items.length) {
        event.preventDefault();
        selectMention(mention.items[Math.min(mention.index, mention.items.length - 1)]);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        closeMentionPopup();
        return;
      }
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      sendMessage();
    }
  });
  $("composer-input").addEventListener("input", () => {
    autoResizeInput();
    updateMentionPopup();
  });
  $("composer-input").addEventListener("click", () => updateMentionPopup());
  const mentionBtn = $("btn-mention");
  if (mentionBtn) mentionBtn.addEventListener("click", insertMentionTrigger);
  $("btn-new-group").addEventListener("click", () => openModal("group"));
  $("btn-new-direct").addEventListener("click", () => openModal("direct"));
  const newMemberBtn = $("btn-new-member");
  if (newMemberBtn) newMemberBtn.addEventListener("click", () => openMembersModal(null));
  const membersBtn = $("btn-members");
  if (membersBtn) {
    membersBtn.addEventListener("click", () => {
      const conv = activeConv();
      if (conv && conv.kind === "group") openMembersModal(conv.id);
    });
  }
  const membersClose = $("members-close");
  if (membersClose) membersClose.addEventListener("click", closeMembersModal);
  const membersBackdrop = $("members-backdrop");
  if (membersBackdrop) {
    membersBackdrop.addEventListener("click", (event) => {
      if (event.target === membersBackdrop) closeMembersModal();
    });
  }
  const createHumanBtn = $("btn-create-human");
  if (createHumanBtn) createHumanBtn.addEventListener("click", () => createMemberFromForm("human"));
  const createAgentBtn = $("btn-create-agent");
  if (createAgentBtn) createAgentBtn.addEventListener("click", () => createMemberFromForm("agent"));
  const importPeopleBtn = $("btn-import-people");
  if (importPeopleBtn) importPeopleBtn.addEventListener("click", importPeopleCsv);
  const agentSettingsBtn = $("btn-agent-settings");
  if (agentSettingsBtn) {
    agentSettingsBtn.addEventListener("click", () => {
      const agentId = agentSettingsBtn.getAttribute("data-agent-id");
      if (agentId) openAgentSettings(agentId);
    });
  }
  const agentSettingsClose = $("agent-settings-close");
  if (agentSettingsClose) agentSettingsClose.addEventListener("click", closeAgentSettings);
  const agentSettingsCancel = $("agent-settings-cancel");
  if (agentSettingsCancel) agentSettingsCancel.addEventListener("click", closeAgentSettings);
  const agentSettingsSave = $("agent-settings-save");
  if (agentSettingsSave) agentSettingsSave.addEventListener("click", saveAgentSettings);
  const agentSettingsBackdrop = $("agent-settings-backdrop");
  if (agentSettingsBackdrop) {
    agentSettingsBackdrop.addEventListener("click", (event) => {
      if (event.target === agentSettingsBackdrop) closeAgentSettings();
    });
  }
  $("modal-close").addEventListener("click", closeModal);
  $("modal-cancel").addEventListener("click", closeModal);
  $("modal-submit").addEventListener("click", submitModal);
  $("modal-backdrop").addEventListener("click", (event) => {
    if (event.target === $("modal-backdrop")) closeModal();
  });
  const btnOrg = $("btn-org");
  if (btnOrg) btnOrg.addEventListener("click", openOrgModal);
  const orgClose = $("org-close");
  if (orgClose) orgClose.addEventListener("click", closeOrgModal);
  const orgBackdrop = $("org-backdrop");
  if (orgBackdrop) {
    orgBackdrop.addEventListener("click", (event) => {
      if (event.target === orgBackdrop) closeOrgModal();
    });
  }
  const orgSave = $("org-save");
  if (orgSave) orgSave.addEventListener("click", saveOrganizationInfo);
  const orgDeptAdd = $("org-dept-add");
  if (orgDeptAdd) orgDeptAdd.addEventListener("click", () => openDeptForm(null));
  const orgDeptCancel = $("org-dept-cancel");
  if (orgDeptCancel) orgDeptCancel.addEventListener("click", closeDeptForm);
  const orgDeptSave = $("org-dept-save");
  if (orgDeptSave) orgDeptSave.addEventListener("click", saveOrgDept);
  const orgDeptList = $("org-dept-list");
  if (orgDeptList) {
    orgDeptList.addEventListener("click", (event) => {
      const editBtn = event.target.closest && event.target.closest("[data-org-dept-edit]");
      if (editBtn) {
        openDeptForm(deptById(editBtn.getAttribute("data-org-dept-edit")));
        return;
      }
      const delBtn = event.target.closest && event.target.closest("[data-org-dept-delete]");
      if (delBtn) deleteOrgDept(delBtn.getAttribute("data-org-dept-delete"));
    });
  }
  const orgFilterDept = $("org-filter-dept");
  if (orgFilterDept) orgFilterDept.addEventListener("change", renderOrgModal);
  const orgFilterKind = $("org-filter-kind");
  if (orgFilterKind) orgFilterKind.addEventListener("change", renderOrgModal);
  const orgSearch = $("org-search");
  if (orgSearch) orgSearch.addEventListener("input", renderOrgModal);
  const orgMemberList = $("org-member-list");
  if (orgMemberList) {
    orgMemberList.addEventListener("click", (event) => {
      const editBtn = event.target.closest && event.target.closest("[data-org-member-edit]");
      if (editBtn) {
        startEditOrgMember(userById(editBtn.getAttribute("data-org-member-edit")));
        return;
      }
      const chatBtn = event.target.closest && event.target.closest("[data-org-member-chat]");
      if (chatBtn) {
        openDirectWithOrgMember(chatBtn.getAttribute("data-org-member-chat"));
        return;
      }
      const toggleBtn = event.target.closest && event.target.closest("[data-org-member-toggle]");
      if (toggleBtn) toggleOrgMember(userById(toggleBtn.getAttribute("data-org-member-toggle")));
    });
  }
  const orgNewKind = $("org-new-kind");
  if (orgNewKind) orgNewKind.addEventListener("change", syncOrgEditorKind);
  const orgMemberSave = $("org-member-save");
  if (orgMemberSave) orgMemberSave.addEventListener("click", saveOrgMember);
  const orgMemberCancel = $("org-member-cancel");
  if (orgMemberCancel) orgMemberCancel.addEventListener("click", resetOrgEditor);
  const orgEditorReset = $("org-editor-reset");
  if (orgEditorReset) orgEditorReset.addEventListener("click", resetOrgEditor);
  const sidebarToggle = $("btn-sidebar-toggle");
  if (sidebarToggle) sidebarToggle.addEventListener("click", () => setSidebarOpen(true));
  const sidebarClose = $("btn-sidebar-close");
  if (sidebarClose) sidebarClose.addEventListener("click", () => setSidebarOpen(false));
  const workbenchToggle = $("btn-workbench");
  if (workbenchToggle) workbenchToggle.addEventListener("click", () => setInspectorOpen(!isInspectorVisible()));
  const inspectorClose = $("btn-inspector-close");
  if (inspectorClose) inspectorClose.addEventListener("click", () => setInspectorOpen(false));
  const shellBackdrop = $("shell-backdrop");
  if (shellBackdrop) shellBackdrop.addEventListener("click", closeShellDrawers);
  const runtimeBtn = $("btn-runtime");
  if (runtimeBtn) runtimeBtn.addEventListener("click", openRuntimeModal);
  const runtimeClose = $("rt-close");
  if (runtimeClose) runtimeClose.addEventListener("click", closeRuntimeModal);
  const runtimeRefresh = $("rt-refresh");
  if (runtimeRefresh) {
    runtimeRefresh.addEventListener("click", () => {
      state.runtimeInFlight = false;
      refreshRuntime();
    });
  }
  const runtimeOverlay = $("runtime-overlay");
  if (runtimeOverlay) {
    runtimeOverlay.addEventListener("click", (event) => {
      if (event.target === runtimeOverlay) closeRuntimeModal();
    });
  }
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    if (state.runtimeModalOpen) {
      closeRuntimeModal();
      return;
    }
    const modalBackdrop = $("modal-backdrop");
    if (modalBackdrop && !modalBackdrop.classList.contains("hidden")) {
      closeModal();
      return;
    }
    const orgBackdropEsc = $("org-backdrop");
    if (orgBackdropEsc && !orgBackdropEsc.classList.contains("hidden")) {
      closeOrgModal();
      return;
    }
    const agentBackdrop = $("agent-settings-backdrop");
    if (agentBackdrop && !agentBackdrop.classList.contains("hidden")) {
      closeAgentSettings();
      return;
    }
    const membersBackdrop = $("members-backdrop");
    if (membersBackdrop && !membersBackdrop.classList.contains("hidden")) {
      closeMembersModal();
      return;
    }
    if (state.mention.open) {
      closeMentionPopup();
      return;
    }
    if (document.body.classList.contains("sidebar-open") || document.body.classList.contains("inspector-open")) {
      closeShellDrawers();
    }
  });
  document.addEventListener("change", (event) => {
    const el = event.target;
    if (!el) return;
    if (el.id === "replay-slider") {
      stopReplay();
      state.replayIndex = Number(el.value);
      renderRuntimeOverlay();
    } else if (el.id === "replay-root-select") {
      stopReplay();
      state.replayRootPinned = true;
      state.replayRootId = el.value;
      state.replayIndex = null;
      state.replayNodeKey = null;
      state.rtHistory = null;
      renderRuntimeOverlay();
    }
  });
  document.addEventListener(
    "wheel",
    (event) => {
      if (!event.ctrlKey && !event.metaKey) return;
      const shell = event.target.closest && event.target.closest(".dag-shell");
      if (!shell) return;
      event.preventDefault();
      const scope = shell.getAttribute("data-dag-scope") || "insp";
      const cur = state.dagZoom[scope] || 1;
      setDagZoom(scope, cur + (event.deltaY < 0 ? 0.12 : -0.12));
    },
    { passive: false },
  );
  let dagDrag = null;
  document.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    const scroll = event.target.closest && event.target.closest(".dag-scroll");
    if (!scroll) return;
    dagDrag = {
      scroll,
      x: event.clientX,
      y: event.clientY,
      left: scroll.scrollLeft,
      top: scroll.scrollTop,
      moved: false,
    };
  });
  document.addEventListener("pointermove", (event) => {
    if (!dagDrag) return;
    const dx = event.clientX - dagDrag.x;
    const dy = event.clientY - dagDrag.y;
    if (!dagDrag.moved && Math.hypot(dx, dy) > 4) {
      dagDrag.moved = true;
      dagDrag.scroll.classList.add("dragging");
    }
    if (dagDrag.moved) {
      dagDrag.scroll.scrollLeft = dagDrag.left - dx;
      dagDrag.scroll.scrollTop = dagDrag.top - dy;
    }
  });
  const endDagDrag = () => {
    if (dagDrag && dagDrag.moved) {
      state.dagDraggedAt = Date.now();
      dagDrag.scroll.classList.remove("dragging");
    }
    dagDrag = null;
  };
  document.addEventListener("pointerup", endDagDrag);
  document.addEventListener("pointercancel", endDagDrag);

  syncShellUi();
  init();
})();
