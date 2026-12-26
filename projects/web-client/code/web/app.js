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
    followLatest: true,
    ws: null,
    modalMode: "group",
    unread: new Set(),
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

  function isAgentDirect(conv) {
    return conv && conv.kind === "direct" && conv.member_ids.includes("u_agent");
  }

  function hasAgent(conv) {
    return conv && conv.member_ids.includes("u_agent");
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
    return {
      title: other.name,
      subtitle: otherId === "u_agent" ? "AI 协作助手 · 拆解 / 执行 / 交付" : `${other.title || "成员"} · 单聊`,
      avatar: initials(other.name),
      avatarClass: otherId === "u_agent" ? "agent" : "human",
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

  function handleEvent(evt) {
    if (!evt || !evt.type) return;
    if (evt.type === "conversation.created") {
      upsertConversation(evt.data);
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

  function upsertConversation(conv) {
    if (!conv || !conv.id) return;
    const idx = state.conversations.findIndex((c) => c.id === conv.id);
    if (idx === -1) state.conversations.push(conv);
    else state.conversations[idx] = conv;
    renderConvList();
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
    state.selectedRootId = latestRootInConversation(id);
    renderConvList();
    renderHeader();
    renderMessages();
    renderQuickPrompts();
    renderInspector();
    const input = $("composer-input");
    if (input) input.focus();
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
    $("chat-avatar").textContent = display.avatar;
    $("chat-title").textContent = display.title;
    $("chat-subtitle").textContent = display.subtitle;
    $("header-badge").textContent = conv.kind === "group" ? "群聊 · Agent" : "单聊 · Agent";
  }

  function convPreview(conv) {
    const list = messagesOf(conv.id);
    const last = list[list.length - 1];
    if (!last) return "暂无消息";
    const sender = last.sender_id === state.me ? "我：" : last.sender_id === "u_agent" ? "超级助手：" : "";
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
    list.innerHTML = sorted
      .map((conv) => {
        const display = convDisplay(conv);
        const msgs = messagesOf(conv.id);
        const last = msgs[msgs.length - 1];
        const active = conv.id === state.activeConvId ? " active" : "";
        const unread = state.unread.has(conv.id) ? '<span class="conv-dot"></span>' : "";
        const time = last ? fmtTime(last.created_at) : "";
        return `<button class="conv-item${active}" data-conv="${escapeHtml(conv.id)}" type="button">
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
      })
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
    const rootTicket = card.ticket_code
      ? `<span class="ticket-tag root" title="根工单">${escapeHtml(card.ticket_code)}</span>`
      : "";
    return `<div class="card-msg${selected}" data-root="${escapeHtml(card.root_id)}">
      <div class="card-top">
        <div class="card-icon">⚙</div>
        <div class="card-title-wrap">
          <div class="card-kicker">Work DAG · ${escapeHtml(POLICY_LABEL[card.acceptance_policy] || card.acceptance_policy)}${plannerLabel ? ` · ${escapeHtml(plannerLabel)}` : ""}</div>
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

  function renderDeliveryCard(card) {
    const acceptance = card.acceptance || { policy: "auto", state: "accepted", by: null };
    const pending = acceptance.state === "pending";
    const rejected = acceptance.state === "rejected";
    const selected = state.selectedRootId === card.root_id ? " selected" : "";
    const pillClass = pending ? "blue" : rejected ? "red" : "green";
    const stateLabel = pending ? "待验收" : rejected ? "返工中" : "已交付";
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
        <div class="card-icon ${pending ? "verify" : "delivery"}">${pending ? "👤" : "📦"}</div>
        <div class="card-title-wrap">
          <div class="card-kicker">${pending ? "Verify Ready · 待人工验收" : "Delivery Bundle · 交付汇总"}</div>
          <div class="card-title">${escapeHtml(card.title)}</div>
          <div class="card-note">${escapeHtml(POLICY_LABEL[acceptance.policy] || acceptance.policy)} · ${escapeHtml(ACCEPTANCE_LABEL[acceptance.state] || acceptance.state)}${acceptance.by ? `（${escapeHtml(acceptance.by)}）` : ""}</div>
        </div>
        <span class="pill ${pillClass}">${stateLabel}</span>
      </div>
      <div class="card-body">
        <div class="summary-text">${escapeHtml(card.summary)}</div>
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

  function renderConfirmCard(card) {
    const hints = (card.hints || [])
      .map(
        (h) => `<button class="hint-chip" type="button" data-action="hint" data-text="${escapeHtml(h)}">${escapeHtml(h)}</button>`,
      )
      .join("");
    return `<div class="card-msg">
      <div class="card-top">
        <div class="card-icon">❓</div>
        <div class="card-title-wrap">
          <div class="card-kicker">Confirm · 先确认再执行</div>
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
    container.innerHTML = list
      .map((msg) => {
        if (msg.card) {
          if (msg.card.type === "work") return renderWorkCard(msg.card, msg);
          if (msg.card.type === "delivery") return renderDeliveryCard(msg.card);
          if (msg.card.type === "confirm") return renderConfirmCard(msg.card);
        }
        const mine = msg.sender_id === state.me;
        const user = userById(msg.sender_id);
        const avatarClass = mine ? "mine" : msg.sender_kind === "agent" ? "agent" : "human";
        const agentText = msg.sender_kind === "agent" ? " agent-text" : "";
        const avatar = mine ? "我" : initials(user ? user.name : msg.sender_name);
        return `<div class="msg-row${mine ? " mine" : ""}">
          <div class="msg-avatar ${avatarClass}">${escapeHtml(avatar)}</div>
          <div class="msg-body">
            <div class="msg-meta">
              <span class="msg-sender">${escapeHtml(mine ? "我" : msg.sender_name)}</span>
              <span>${escapeHtml(fmtTime(msg.created_at))}</span>
            </div>
            <div class="bubble${agentText}">${nl2br(msg.content)}</div>
          </div>
        </div>`;
      })
      .join("");
    container.scrollTop = container.scrollHeight;
  }

  function renderQuickPrompts() {
    const wrap = $("quick-prompts");
    const conv = activeConv();
    if (!conv) {
      wrap.innerHTML = "";
      return;
    }
    const input = $("composer-input");
    if (isAgentDirect(conv)) {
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
      input.placeholder = "给超级助手发消息，Enter 发送，Shift+Enter 换行";
      $("composer-hint").textContent = "超级助手会区分 reply / confirm / plan：需要产出物时才拆解 DAG 并执行。";
    } else if (conv.kind === "group" && hasAgent(conv)) {
      const prompts = [
        "@超级助手 帮我调研 Rust Web 框架并输出对比报告",
        "@超级助手 帮我设计一个待办事项 API 并给出实现步骤",
      ];
      wrap.innerHTML =
        `<span class="quick-label">召唤 Agent：</span>` +
        prompts
          .map((p) => `<button class="quick-chip" type="button" data-action="quick" data-text="${escapeHtml(p)}">${escapeHtml(p)}</button>`)
          .join("");
      input.placeholder = "发消息… 在群里 @超级助手 可召唤 Agent";
      $("composer-hint").textContent = "群聊中只有 @超级助手 的消息会触发 Agent，其他消息作为普通协作消息。";
    } else {
      wrap.innerHTML = "";
      input.placeholder = "输入消息，Enter 发送，Shift+Enter 换行";
      $("composer-hint").textContent = conv.kind === "group" ? "普通群聊：成员可以正常对话。" : "普通单聊。";
    }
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
    const roots = collectRoots();
    let record = state.selectedRootId ? roots.get(state.selectedRootId) : null;
    if (!record) {
      // Prefer the latest root in the active conversation, then any conversation.
      let fallback = null;
      for (const conv of state.conversations) {
        const list = messagesOf(conv.id);
        for (let i = list.length - 1; i >= 0; i--) {
          const card = list[i].card;
          if (card && card.root_id) {
            fallback = roots.get(card.root_id);
            break;
          }
        }
        if (fallback) break;
      }
      record = fallback;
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

    const work = record.work;
    const delivery = record.delivery;
    const title = (work && work.title) || (delivery && delivery.title) || "任务";
    let stateKey = (work && work.state) || (delivery && delivery.acceptance && delivery.acceptance.state === "pending" ? "verifying" : "closed");
    if (delivery && delivery.acceptance && delivery.acceptance.state === "pending") stateKey = "verifying";
    if (work && work.state === "running" && delivery && delivery.acceptance && delivery.acceptance.state === "rejected") stateKey = "running";
    const pillClass = ROOT_STATE_PILL[stateKey] || "gray";
    const stateLabel = ROOT_STATE_LABEL[stateKey] || stateKey;
    const policy = (work && work.acceptance_policy) || (delivery && delivery.acceptance && delivery.acceptance.policy) || "auto";

    const nodes = (work && work.nodes) || delivery && delivery.nodes || [];
    const nodeHtml = nodes
      .map((node) => {
        const status = node.status || "blocked";
        const traceHtml = renderTraceChips(node.trace, 4);
        const ticketTag = node.ticket_code
          ? `<span class="ticket-tag" title="工单 ${escapeHtml(node.ticket_id || "")}">${escapeHtml(node.ticket_code)}</span>`
          : "";
        return `<div class="insp-node">
          <div class="node-dot ${escapeHtml(status)}">${nodeIcon(status)}</div>
          <div class="node-main">
            <div class="insp-node-title">${ticketTag}${escapeHtml(node.title)}</div>
            <div class="insp-node-desc">${escapeHtml(node.description || "")}${node.summary ? ` · ${escapeHtml(node.summary)}` : ""}</div>
            ${traceHtml}
          </div>
        </div>`;
      })
      .join("");

    const planSource = (work && work.plan_source) || "";
    const planRationale = (work && work.plan_rationale) || "";
    const plannerLabel = plannerLabelFor(planSource);
    let html = `<div class="insp-card">
      <div class="insp-card-title">${escapeHtml(title)}</div>
      <div class="insp-card-meta">root ${escapeHtml(record.rootId)} · ${escapeHtml(POLICY_LABEL[policy] || policy)}${plannerLabel ? ` · ${escapeHtml(plannerLabel)}` : ""}</div>
      ${planRationale ? `<div class="insp-plan-note" title="${escapeHtml(planRationale)}">${escapeHtml(planRationale)}</div>` : ""}
      <div class="acceptance-row" style="border-top:0;padding-top:6px;margin-top:6px">
        <span class="pill ${pillClass}">${escapeHtml(stateLabel)}</span>
        <span>${nodes.length} 个节点</span>
      </div>
      ${nodeHtml ? `<div class="insp-nodes">${nodeHtml}</div>` : ""}
      ${
        work && work.state === "running"
          ? `<div class="card-actions"><button class="small-btn danger" type="button" data-action="cancel" data-root="${escapeHtml(record.rootId)}">取消任务</button></div>`
          : ""
      }
      ${
        delivery && delivery.acceptance && delivery.acceptance.state === "pending"
          ? `<div class="card-actions">
               <button class="small-btn primary" type="button" data-action="accept" data-root="${escapeHtml(record.rootId)}">接受交付</button>
               <button class="small-btn danger" type="button" data-action="reject" data-root="${escapeHtml(record.rootId)}">驳回并返工</button>
             </div>`
          : ""
      }
    </div>`;

    if (delivery) {
      if (delivery.summary) {
        html += `<div class="insp-section"><div class="insp-section-title">交付摘要</div><div class="summary-text" style="font-size:12.5px">${escapeHtml(delivery.summary)}</div></div>`;
      }
      if (delivery.artifacts && delivery.artifacts.length) {
        html += `<div class="insp-section"><div class="insp-section-title">交付物</div>${renderArtifacts(delivery.artifacts, false)}</div>`;
      }
      if (delivery.checks && delivery.checks.length) {
        html += `<div class="insp-section"><div class="insp-section-title">自检结果</div>${renderChecks(delivery.checks, false)}</div>`;
      }
    }
    html += `<div class="insp-section" id="insp-tickets-section">
      <div class="insp-section-title">工单组件 · WorkItem + blocks DAG</div>
      <div id="insp-tickets-body" class="ticket-list"><div class="insp-empty" style="font-size:11.5px">加载工单组件…</div></div>
    </div>`;
    html += `<hr class="insp-divider" />
      <div class="insp-empty" style="font-size:11.5px">任务状态实时同步自 orchestrator；工单与 blocks 关系来自 workitem-service；产物由 artifact-service 独立存储并按 SHA-256 校验。</div>`;
    body.innerHTML = html;
    loadTicketGraph(record.rootId);
  }

  const TICKET_STATUS_LABEL = {
    idle: "待执行",
    running: "执行中",
    done: "完成",
    failed: "失败",
    cancelled: "已取消",
  };

  async function loadTicketGraph(rootId) {
    try {
      const graph = await api(`/api/roots/${encodeURIComponent(rootId)}/tickets`);
      if (state.selectedRootId && state.selectedRootId !== rootId) return;
      const target = $("insp-tickets-body");
      if (!target) return;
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
          const statusKey = isRoot ? item.root_state || item.status : isReady ? "ready" : item.status;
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
      target.innerHTML =
        rows +
        `<div class="ticket-edges">blocks 依赖边（DAG）：${blockEdges.length ? escapeHtml(blockEdges.join(" · ")) : "无"}<br>ready 集合：${readyCodes.length ? escapeHtml(readyCodes.join("、")) : "（无）"}</div>`;
    } catch (err) {
      const target = $("insp-tickets-body");
      if (target) {
        target.innerHTML = `<div class="insp-empty" style="font-size:11.5px">工单组件不可用：${escapeHtml(err.message)}</div>`;
      }
    }
  }

  // -------------------------------------------------------------------------
  // Sending messages + agent actions
  // -------------------------------------------------------------------------

  async function sendMessage(explicitText) {
    const input = $("composer-input");
    const text = (explicitText != null ? explicitText : input.value).trim();
    if (!text) return;
    const conv = activeConv();
    if (!conv) return;
    const sendBtn = $("send-btn");
    sendBtn.disabled = true;
    try {
      const msg = await api(`/api/conversations/${encodeURIComponent(conv.id)}/messages`, {
        method: "POST",
        body: JSON.stringify({ sender_id: state.me, content: text }),
      });
      if (explicitText == null) input.value = "";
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
    } catch (err) {
      toast(err.message);
    }
  }

  async function ensureAgentDirectAndSend(text) {
    let conv = state.conversations.find((c) => c.kind === "direct" && c.member_ids.includes("u_agent"));
    if (!conv) {
      try {
        conv = await api("/api/conversations", {
          method: "POST",
          body: JSON.stringify({ kind: "direct", title: "", member_ids: [state.me, "u_agent"] }),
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
          <span>${escapeHtml(u.name)}${u.kind === "agent" ? " · Agent" : ""}</span>
        </label>`;
      })
      .join("");
    $("modal-note").textContent =
      mode === "group"
        ? "群聊支持多人 + Agent 协作；在群里 @超级助手 即可调用 Agent。"
        : "选择一位成员开始单聊；与超级助手单聊时消息会自动触发 Agent。";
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
  // Event wiring
  // -------------------------------------------------------------------------

  function autoResizeInput() {
    const input = $("composer-input");
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 140)}px`;
  }

  document.addEventListener("click", (event) => {
    const target = event.target.closest("[data-conv]");
    if (target) {
      selectConversation(target.getAttribute("data-conv"));
      return;
    }
    const actionEl = event.target.closest("[data-action]");
    if (actionEl) {
      const action = actionEl.getAttribute("data-action");
      if (action === "inspect") {
        state.selectedRootId = actionEl.getAttribute("data-root");
        state.followLatest = false;
        renderMessages();
        renderInspector();
      } else if (action === "quick") {
        event.preventDefault();
        sendMessage(actionEl.getAttribute("data-text"));
      } else if (action === "hint") {
        const text = actionEl.getAttribute("data-text") || "";
        const conv = activeConv();
        const prefix = conv && conv.kind === "group" && hasAgent(conv) ? "@超级助手 " : "";
        $("composer-input").value = prefix + text;
        $("composer-input").focus();
        autoResizeInput();
      } else if (action === "suggest") {
        ensureAgentDirectAndSend(actionEl.getAttribute("data-text"));
      } else if (action === "accept" || action === "reject" || action === "cancel") {
        doAction(action, actionEl.getAttribute("data-root"));
      }
      return;
    }
    if (event.target.closest(".artifact-item")) {
      return;
    }
  });

  $("send-btn").addEventListener("click", () => sendMessage());
  $("composer-input").addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      sendMessage();
    }
  });
  $("composer-input").addEventListener("input", autoResizeInput);
  $("btn-new-group").addEventListener("click", () => openModal("group"));
  $("btn-new-direct").addEventListener("click", () => openModal("direct"));
  $("modal-close").addEventListener("click", closeModal);
  $("modal-cancel").addEventListener("click", closeModal);
  $("modal-submit").addEventListener("click", submitModal);
  $("modal-backdrop").addEventListener("click", (event) => {
    if (event.target === $("modal-backdrop")) closeModal();
  });

  init();
})();
