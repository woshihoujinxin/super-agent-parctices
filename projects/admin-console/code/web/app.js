/* Super Agent Admin Console 2.0 — independent professional admin SPA (vanilla JS). */
(function () {
  "use strict";

  const state = {
    overview: null,
    tasks: null,
    tasksError: "",
    v3: null,
    v3Metrics: null,
    v3Audit: null,
    v3Error: "",
    v3Filter: { q: "", state: "" },
    v3DirectReply: "",
    page: "overview",
    membersFilter: { q: "", dept: "", kind: "", status: "" },
    teamsFilter: { q: "", kind: "", status: "" },
    projectsFilter: { q: "", status: "" },
    tasksFilter: { q: "", state: "" },
    audit: null,
    auditError: "",
    auditFilter: { q: "", action: "", target_type: "" },
    experience: null,
    experienceError: "",
    experienceFilter: { q: "", status: "", kind: "" },
    experienceSearch: { q: "", result: null, error: "" },
    modal: null,
    modalBusy: false,
    lastError: "",
  };

  const PAGES = {
    overview: { title: "概览", crumb: "工作台 / 概览" },
    guide: { title: "快速上手", crumb: "工作台 / 快速上手" },
    tasks: { title: "任务与运行", crumb: "工作台 / 任务与运行" },
    v3: { title: "v3 任务与事件", crumb: "工作台 / v3 任务与事件" },
    organization: { title: "组织架构", crumb: "组织 / 组织架构" },
    teams: { title: "协作团队", crumb: "组织 / 协作团队" },
    projects: { title: "项目与频道", crumb: "组织 / 项目与频道" },
    members: { title: "成员与数字员工", crumb: "组织 / 成员与数字员工" },
    agents: { title: "ACP Agents", crumb: "平台 / ACP Agents" },
    audit: { title: "审计日志", crumb: "平台 / 审计日志" },
    experience: { title: "经验库", crumb: "知识 / 经验库" },
    system: { title: "系统状态", crumb: "平台 / 系统状态" },
  };

  const $ = (id) => document.getElementById(id);
  const esc = (v) =>
    String(v == null ? "" : v)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;")
      .replaceAll("'", "&#39;");

  function toast(msg, kind) {
    const el = $("toast");
    if (!el) return;
    el.textContent = msg;
    el.className = "toast" + (kind ? " " + kind : "");
    clearTimeout(toast._t);
    toast._t = setTimeout(() => el.classList.add("hidden"), 3200);
  }

  async function api(path, options = {}, retried) {
    const headers = { "Content-Type": "application/json", ...(options.headers || {}) };
    const token = localStorage.getItem("sa_admin_token");
    if (token) headers["X-Admin-Token"] = token;
    let res;
    try {
      res = await fetch(path, { ...options, headers });
    } catch (err) {
      throw new Error(`无法连接 Admin Console 后端：${err.message}`);
    }
    let body = null;
    try {
      body = await res.json();
    } catch (_) {
      body = null;
    }
    if (res.status === 401 && !retried) {
      const entered = window.prompt("该 Admin Console 已启用管理员令牌 (ADMIN_CONSOLE_TOKEN)，请输入：");
      if (entered && entered.trim()) {
        localStorage.setItem("sa_admin_token", entered.trim());
        return api(path, options, true);
      }
      throw new Error("未授权：需要管理员令牌");
    }
    if (!res.ok) {
      const msg = (body && (body.error || body.message)) || `请求失败（HTTP ${res.status}）`;
      throw new Error(msg);
    }
    return body;
  }

  function overview() {
    return state.overview || {};
  }
  function organization() {
    return overview().organization || {};
  }
  function departments() {
    return overview().departments || [];
  }
  function teams() {
    return overview().teams || [];
  }
  function members() {
    return overview().members || [];
  }
  function agents() {
    return overview().agents || [];
  }
  function identities() {
    return overview().identities || [];
  }
  function projects() {
    return overview().projects || [];
  }
  function channelBindings() {
    return overview().channel_bindings || [];
  }
  function teamName(id) {
    if (!id) return "—";
    const t = teams().find((x) => x.id === id);
    return t ? t.name : "未知团队";
  }
  function projectName(id) {
    const p = projects().find((x) => x.id === id);
    return p ? p.name : "未知项目";
  }
  function bindingsForProject(projectId) {
    return channelBindings().filter((b) => b.project_id === projectId);
  }
  function projectStatusPill(status) {
    return String(status) === "archived"
      ? '<span class="pill gray">已归档</span>'
      : '<span class="pill green">启用中</span>';
  }
  function identitiesFor(memberId) {
    return identities().filter((i) => i.member_id === memberId);
  }
  function providerLabel(p) {
    const map = { mattermost: "Mattermost", feishu: "飞书", slack: "Slack", teams: "Teams", wecom: "企业微信", dingtalk: "钉钉" };
    return map[p] || p || "IM";
  }
  function identityChips(m) {
    const list = identitiesFor(m.id);
    if (!list.length) {
      return isDigital(m) ? '<span class="pill amber">未映射 IM 账号</span>' : '<span class="cell-sub">—</span>';
    }
    return `<div class="identity-chips">${list
      .map(
        (i) =>
          `<span class="identity-chip ${i.status === "disabled" ? "disabled" : ""}" title="${esc(providerLabel(i.provider))} · ${esc(i.account_type)} · ${esc(i.external_account_id)}">${esc(providerLabel(i.provider))} ${esc(i.display_name || i.external_account_id)}</span>`
      )
      .join("")}</div>`;
  }
  function teamStatusPill(status) {
    return String(status) === "archived"
      ? '<span class="pill gray">已归档</span>'
      : '<span class="pill green">启用中</span>';
  }
  function services() {
    return overview().services || [];
  }
  function deptName(id) {
    const d = departments().find((x) => x.id === id);
    return d ? d.name : "未分配部门";
  }
  function memberById(id) {
    return members().find((m) => m.id === id) || null;
  }
  function isDigital(m) {
    return Boolean(m && m.kind === "agent");
  }
  function initials(name) {
    const s = String(name || "?").trim();
    return s ? s.slice(0, 1).toUpperCase() : "?";
  }
  function avatar(m, cls) {
    return `<span class="avatar ${cls || ""}" style="background:${esc(m.color || "#64748b")}">${esc(initials(m.name))}</span>`;
  }
  function fmtTime(iso) {
    if (!iso) return "—";
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return String(iso);
    const now = new Date();
    const pad = (n) => String(n).padStart(2, "0");
    const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
    if (d.toDateString() === now.toDateString()) return `今天 ${hm}`;
    return `${d.getMonth() + 1}/${d.getDate()} ${hm}`;
  }
  function memberBadge(m) {
    return isDigital(m)
      ? '<span class="badge digital">数字员工</span>'
      : '<span class="badge human">人类成员</span>';
  }
  function statusPill(status) {
    const s = String(status || "").toLowerCase();
    const map = {
      active: ["green", "启用 / 在职"],
      disabled: ["red", "已停用"],
      archived: ["gray", "已归档"],
      running: ["blue", "运行中"],
      verifying: ["amber", "校验中"],
      closed: ["green", "已完成"],
      failed: ["red", "失败"],
      cancelled: ["gray", "已取消"],
      cancelled_archived: ["gray", "已取消"],
      pending: ["amber", "待处理"],
    };
    const item = map[s] || ["gray", status || "未知"];
    return `<span class="pill ${item[0]}">${esc(item[1])}</span>`;
  }
  function taskStateLabel(s) {
    const map = { running: "运行中", verifying: "校验中", closed: "已完成", failed: "失败", cancelled: "已取消" };
    return map[s] || s || "未知";
  }
  function teamKindLabel(kind) {
    const map = { project: "项目团队", squad: "常设小组", temporary: "临时项目组" };
    return map[kind] || kind || "协作团队";
  }
  function teamKindPill(kind) {
    const cls = kind === "temporary" ? "amber" : kind === "project" ? "blue" : "violet";
    return `<span class="pill ${cls}">${esc(teamKindLabel(kind))}</span>`;
  }
  function hostBase() {
    return `${location.protocol}//${location.hostname}`;
  }

  function updateChrome() {
    const page = PAGES[state.page] || PAGES.overview;
    $("page-title").textContent = page.title;
    $("breadcrumb").textContent = page.crumb;
    document.querySelectorAll(".nav-item").forEach((el) => {
      el.classList.toggle("active", el.getAttribute("data-page") === state.page);
    });
    const org = organization();
    $("org-pill").textContent = org.name || "组织加载中…";
    $("sidebar-org").textContent = org.name || "Super Agent 组织";
    const svc = services();
    const healthy = svc.filter((s) => s.health && s.health.ok).length;
    const box = $("sidebar-health");
    if (box) {
      if (!svc.length) box.innerHTML = '<span class="dot dot-muted"></span><span>检测服务中…</span>';
      else if (healthy === svc.length) box.innerHTML = `<span class="dot dot-ok"></span><span>全部服务正常（${healthy}/${svc.length}）</span>`;
      else box.innerHTML = `<span class="dot ${healthy ? "dot-ok" : "dot-bad"}"></span><span>${healthy}/${svc.length} 服务正常</span>`;
    }
    const webui = $("link-webui");
    if (webui) webui.href = `${hostBase()}:8081/`;
  }

  async function loadOverview(silent) {
    if (!silent) {
      const view = $("view");
      if (view && !state.overview) view.innerHTML = '<div class="loading-state"><span class="spinner"></span><span>正在加载组织与平台数据…</span></div>';
    }
    try {
      const data = await api("/api/overview");
      state.overview = data;
      state.lastError = "";
      updateChrome();
      if (!silent || ["overview", "guide", "organization", "teams", "projects", "members", "agents", "system"].includes(state.page)) {
        renderCurrent();
      }
    } catch (err) {
      state.lastError = err.message;
      if (!silent || !state.overview) renderCurrent();
      if (silent) console.warn("auto refresh failed", err);
    }
  }

  async function loadTasks(force) {
    if (state.tasks && !force) return;
    state.tasks = state.tasks || null;
    try {
      const data = await api("/api/tasks");
      state.tasks = data.tasks || [];
      state.tasksError = data.error || "";
    } catch (err) {
      state.tasks = [];
      state.tasksError = err.message;
    }
  }

  async function loadV3(force) {
    if (state.v3 && !force) return;
    try {
      const [tk, mt, au] = await Promise.all([
        api("/api/v3/tasks"),
        api("/api/v3/metrics").catch(() => null),
        api("/api/v3/audit?limit=120").catch(() => null),
      ]);
      state.v3 = tk.tasks || [];
      state.v3Metrics = mt || null;
      state.v3Audit = au ? (au.items || []) : [];
      state.v3Error = tk.error || "";
    } catch (err) {
      state.v3 = [];
      state.v3Metrics = null;
      state.v3Audit = [];
      state.v3Error = err.message;
    }
  }

  function renderCurrent() {
    const view = $("view");
    if (!view) return;
    const page = state.page;
    if (!state.overview && !state.lastError) return;
    if (state.lastError && !state.overview) {
      view.innerHTML = `<div class="error-banner">无法加载 Admin Console 数据：${esc(state.lastError)}</div>
        <button class="btn primary" data-action="reload">重试</button>`;
      return;
    }
    let html = "";
    if (state.lastError) html += `<div class="error-banner">部分数据刷新失败：${esc(state.lastError)}</div>`;
    if (page === "overview") html += renderOverview();
    else if (page === "guide") html += renderGuide();
    else if (page === "audit") html += renderAudit();
    else if (page === "experience") html += renderExperience();
    else if (page === "organization") html += renderOrganization();
    else if (page === "teams") html += renderTeams();
    else if (page === "projects") html += renderProjects();
    else if (page === "members") html += renderMembers();
    else if (page === "agents") html += renderAgents();
    else if (page === "tasks") html += renderTasks();
    else if (page === "v3") html += renderV3();
    else if (page === "system") html += renderSystem();
    view.innerHTML = html;
    bindPageInputs();
    if (page === "tasks" && !state.tasks) {
      loadTasks(false).then(() => { if (state.page === "tasks") renderCurrent(); });
    }
    if (page === "v3" && !state.v3) {
      loadV3(false).then(() => { if (state.page === "v3") renderCurrent(); });
    }
    if (page === "audit" && !state.audit) {
      loadAudit(false).then(() => { if (state.page === "audit") renderCurrent(); });
    }
    if (page === "experience" && !state.experience) {
      loadExperience(false).then(() => { if (state.page === "experience") renderCurrent(); });
    }
  }

  // ---------------------------------------------------------------------------
  // Overview
  // ---------------------------------------------------------------------------
  function renderOverview() {
    const org = organization();
    const all = members();
    const humans = all.filter((m) => !isDigital(m));
    const digital = all.filter(isDigital);
    const disabled = all.filter((m) => m.status === "disabled");
    const ts = (state.overview && state.overview.tasks) || {};
    const recent = ts.recent || [];
    const agentList = agents();
    const online = agentList.filter((a) => !a.health || a.health.ok !== false);
    const running = recent.filter((r) => r.state === "running" || r.state === "verifying").length;
    const servicesHtml = services()
      .map((s) => {
        const ok = s.health && s.health.ok;
        return `<div class="service-item">
          <span class="dot ${ok ? "dot-ok" : "dot-bad"}"></span>
          <div style="min-width:0;flex:1">
            <div class="service-name">${esc(s.name)}</div>
            <div class="service-role">${esc(s.role || s.url || "")}</div>
          </div>
          <span class="pill ${ok ? "green" : "red"}">${ok ? "正常" : "异常"}</span>
        </div>`;
      })
      .join("");
    const agentsHtml = agentList.length
      ? agentList
          .map((a) => {
            const ok = a.health && a.health.ok !== false;
            return `<div class="agent-row">
              <span class="dot ${ok ? "dot-ok" : "dot-bad"}"></span>
              <div class="agent-main"><div class="agent-name">${esc(a.name || a.agent || a.id)}</div><div class="agent-desc">${esc(a.id || "")} · ${esc(a.description || "")}</div></div>
              <span class="pill ${ok ? "green" : "red"}">${ok ? "在线" : "不可用"}</span>
            </div>`;
          })
          .join("")
      : '<div class="empty">暂无已注册 ACP Agent</div>';
    const tasksHtml = recent.length
      ? `<div class="table-wrap"><table class="data"><thead><tr><th>任务</th><th>状态</th><th>工单</th><th>计划来源</th><th>节点</th><th>创建时间</th></tr></thead><tbody>${recent
          .slice(0, 8)
          .map(
            (r) => `<tr>
              <td><div class="cell-main">${esc(r.title || r.id)}</div><div class="cell-sub mono">${esc(r.id || "")}</div></td>
              <td>${statusPill(r.state)}</td>
              <td>${esc(r.ticket_code || "—")}</td>
              <td>${esc(r.plan_source || "—")}</td>
              <td>${Number(r.node_count || 0) - Number(r.in_progress_nodes || 0)}/${Number(r.node_count || 0)} 完成</td>
              <td>${esc(fmtTime(r.created_at))}</td>
            </tr>`
          )
          .join("")}</tbody></table></div>`
      : '<div class="empty">还没有任务记录</div>';
    return `
      <section class="card section-gap" style="margin-top:0">
        <div class="org-banner">
          <div class="org-logo">${esc(initials(org.name || "SA"))}</div>
          <div style="flex:1;min-width:0">
            <div class="card-title" style="font-size:16px">${esc(org.name || "Super Agent 组织")}</div>
            <div class="card-sub">${esc(org.description || "事实组织边界：成员目录、部门、岗位、汇报线、权限与审计")}</div>
          </div>
          <div class="card-actions">
            <a class="btn sm" href="#/organization">组织架构</a>
            <a class="btn sm" href="#/members">成员目录</a>
            <a class="btn sm primary" href="#/members" data-action="add-member">＋ 添加成员 / 数字员工</a>
          </div>
        </div>
      </section>
      <div class="stat-grid">
        <div class="stat-card accent"><div class="stat-label">组织成员</div><div class="stat-value">${all.length}</div><div class="stat-sub">人类 ${humans.length} · 数字员工 ${digital.length}${disabled.length ? ` · 停用 ${disabled.length}` : ""} · IM 账号 ${identities().length}</div></div>
        <div class="stat-card"><div class="stat-label">组织与协作</div><div class="stat-value">${departments().length}<span style="font-size:14px;font-weight:600;color:var(--ink-faint)"> 部门</span></div><div class="stat-sub">协作团队 ${teams().length} · 项目 ${projects().length} · 频道绑定 ${channelBindings().length}（Org 1:N Team）</div></div>
        <div class="stat-card"><div class="stat-label">任务与运行</div><div class="stat-value">${Number(ts.total || 0)}</div><div class="stat-sub">近期运行中 ${running} · 状态：${esc(Object.entries(ts.states || {}).map(([k, v]) => `${taskStateLabel(k)} ${v}`).join(" / ") || "—")}</div></div>
        <div class="stat-card"><div class="stat-label">ACP Agents</div><div class="stat-value">${online.length}<span style="font-size:14px;font-weight:600;color:var(--ink-faint)"> / ${agentList.length} 在线</span></div><div class="stat-sub">默认：${esc(overview().default_agent || "—")}</div></div>
      </div>
      <div class="grid-2">
        <section class="card">
          <div class="card-head"><div><div class="card-title">系统服务</div><div class="card-sub">Admin Console 作为独立后台，代理 im-service / orchestrator / artifact / gateway / bridge / workitem</div></div><button class="btn sm ghost" data-action="refresh">刷新</button></div>
          <div class="service-grid">${servicesHtml}</div>
        </section>
        <section class="card">
          <div class="card-head"><div><div class="card-title">ACP Agents 能力池</div><div class="card-sub">数字员工通过 acp_agent 绑定到这些适配器</div></div><a class="btn sm" href="#/agents">管理</a></div>
          ${agentsHtml}
        </section>
      </div>
      <section class="card section-gap">
        <div class="card-head"><div><div class="card-title">最近任务</div><div class="card-sub">来自 orchestrator /api/runtime（最新 / 运行中优先）</div></div><a class="btn sm" href="#/tasks">查看全部任务</a></div>
        ${tasksHtml}
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // Organization
  // ---------------------------------------------------------------------------
  function deptTree(parentId) {
    const items = departments().filter((d) => (d.parent_id || "") === (parentId || ""));
    if (!items.length) return "";
    return items
      .map((d) => {
        const count = members().filter((m) => m.department_id === d.id).length;
        const children = deptTree(d.id);
        return `<div class="tree-node">
          <div class="dept-row">
            <div class="dept-icon">${esc(initials(d.name))}</div>
            <div class="dept-main"><div class="dept-name">${esc(d.name)}</div><div class="dept-meta">${count} 名成员${d.description ? ` · ${esc(d.description)}` : ""}</div></div>
            <div class="row-actions">
              <button class="btn sm" data-action="edit-dept" data-id="${esc(d.id)}">编辑</button>
              <button class="btn sm danger" data-action="delete-dept" data-id="${esc(d.id)}">删除</button>
            </div>
          </div>
          ${children ? `<div class="tree-children">${children}</div>` : ""}
        </div>`;
      })
      .join("");
  }

  function renderOrganization() {
    const org = organization();
    const tree = deptTree("") || '<div class="empty"><strong>还没有部门</strong>点击右上角「新增部门」创建组织职能结构</div>';
    return `
      <div class="note-box"><strong>Organization 是事实组织：</strong>成员归属、部门、岗位、汇报线、权限与审计边界都在这里；Mattermost Team 只是临时/项目协作队伍，在「协作团队」中单独管理（Organization 1 : N Team）。</div>
      <div class="grid-2">
        <section class="card">
          <div class="card-head"><div><div class="card-title">组织信息</div><div class="card-sub">长期存在的组织边界，不随 IM Team 增减而变化</div></div></div>
          <form id="org-form">
            <div class="field"><label for="org-name">组织名称</label><input id="org-name" name="name" class="input" maxlength="80" value="${esc(org.name || "")}" required /></div>
            <div class="field"><label for="org-desc">组织说明</label><textarea id="org-desc" name="description" class="input" maxlength="500" rows="3">${esc(org.description || "")}</textarea></div>
            <div class="field"><label>组织 ID</label><div class="code-line">${esc(org.id || "org_default")} · 创建于 ${esc(fmtTime(org.created_at))}</div></div>
            <button class="btn primary" type="submit">保存组织信息</button>
          </form>
        </section>
        <section class="card">
          <div class="card-head"><div><div class="card-title">部门结构</div><div class="card-sub">${departments().length} 个部门 · 支持树形上下级；有成员或子部门时不可删除</div></div><button class="btn sm primary" data-action="add-dept">＋ 新增部门</button></div>
          <div class="dept-list">${tree}</div>
        </section>
      </div>
      <section class="card section-gap">
        <div class="card-head"><div><div class="card-title">部门统计</div><div class="card-sub">按部门查看人类成员与数字员工分布</div></div><a class="btn sm" href="#/members">查看成员目录</a></div>
        <div class="table-wrap"><table class="data"><thead><tr><th>部门</th><th>上级部门</th><th>人类成员</th><th>数字员工</th><th>说明</th></tr></thead><tbody>
          ${departments()
            .map((d) => {
              const ds = members().filter((m) => m.department_id === d.id);
              return `<tr><td><span class="cell-main">${esc(d.name)}</span></td><td>${esc(d.parent_id ? deptName(d.parent_id) : "—")}</td><td>${ds.filter((m) => !isDigital(m)).length}</td><td>${ds.filter(isDigital).length}</td><td class="cell-sub">${esc(d.description || "—")}</td></tr>`;
            })
            .join("") || '<tr><td colspan="5" class="empty">暂无部门</td></tr>'}
        </tbody></table></div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // Teams
  // ---------------------------------------------------------------------------
  function teamFiltered() {
    const f = state.teamsFilter;
    const q = f.q.trim().toLowerCase();
    return teams().filter((t) => {
      if (f.kind && t.kind !== f.kind) return false;
      if (f.status && t.status !== f.status) return false;
      if (q) {
        const hay = [t.name, t.purpose, t.external_team_id, ...(t.member_ids || []).map((id) => (memberById(id) || {}).name || "")].join(" ").toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }

  function teamCardsHtml() {
    const list = teamFiltered();
    if (!list.length) return '<div class="empty"><strong>暂无协作团队</strong>点击「新建协作团队」临时拉起一个跨部门队伍；可绑定 Mattermost Team。</div>';
    return `<div class="team-grid">${list
      .map((t) => {
        const ms = (t.member_ids || []).map(memberById).filter(Boolean);
        const stack = ms
          .slice(0, 5)
          .map((m) => avatar(m, "sm"))
          .join("");
        const extra = ms.length > 5 ? ` +${ms.length - 5}` : "";
        const names = ms.slice(0, 3).map((m) => m.name).join("、") + (ms.length > 3 ? "…" : "");
        return `<article class="card team-card">
          <div class="team-card-head">
            <div><div class="team-name">${esc(t.name)}</div><div class="team-purpose">${esc(t.purpose || "（暂无说明）")}</div></div>
            <div class="row-actions">
              <button class="btn sm" data-action="edit-team" data-id="${esc(t.id)}">编辑</button>
              <button class="btn sm" data-action="toggle-team" data-id="${esc(t.id)}">${t.status === "archived" ? "恢复" : "归档"}</button>
              <button class="btn sm danger" data-action="delete-team" data-id="${esc(t.id)}">删除</button>
            </div>
          </div>
          <div class="team-meta">${teamKindPill(t.kind)} ${teamStatusPill(t.status)} ${t.external_team_id ? `<span class="badge muted">Mattermost Team ${esc(t.external_team_id)}</span>` : ""}</div>
          <div class="team-members">${ms.length ? `<div class="avatar-stack">${stack}</div><span>${esc(names)}${extra}</span>` : "暂无成员"}</div>
        </article>`;
      })
      .join("")}</div>`;
  }

  function renderTeams() {
    const f = state.teamsFilter;
    return `
      <div class="note-box"><strong>协作团队（Team）≠ Organization：</strong>为项目/任务临时拉起的队伍，可跨部门、可归档；Mattermost 的 Team 映射到这里（外部 Team ID 仅作绑定），成员的人事归属仍在 Organization / Department。</div>
      <div class="card" style="padding:14px 16px">
        <div class="toolbar">
          <input id="teams-search" class="input search" placeholder="搜索团队名称 / 说明 / 成员 / Mattermost Team ID" value="${esc(f.q)}" />
          <select id="teams-kind" class="input">
            <option value="">全部类型</option>
            <option value="project"${f.kind === "project" ? " selected" : ""}>项目团队</option>
            <option value="squad"${f.kind === "squad" ? " selected" : ""}>常设小组</option>
            <option value="temporary"${f.kind === "temporary" ? " selected" : ""}>临时项目组</option>
          </select>
          <select id="teams-status" class="input">
            <option value="">全部状态</option>
            <option value="active"${f.status === "active" ? " selected" : ""}>启用</option>
            <option value="archived"${f.status === "archived" ? " selected" : ""}>已归档</option>
          </select>
          <div class="spacer"></div>
          <button class="btn primary" data-action="add-team">＋ 新建协作团队</button>
        </div>
      </div>
      <div id="teams-cards" class="section-gap">${teamCardsHtml()}</div>`;
  }

  // ---------------------------------------------------------------------------
  // Quick start guide (快速上手)
  // ---------------------------------------------------------------------------
  function renderGuide() {
    const base = hostBase();
    const digitalCount = members().filter(isDigital).length;
    const mappedDigital = identities().length;
    const checks = [
      { done: departments().length > 0, optional: false, title: "已建立部门结构", hint: `当前 ${departments().length} 个部门`, href: "#/organization" },
      { done: digitalCount > 0, optional: false, title: "已添加数字员工", hint: `当前 ${digitalCount} 个数字员工`, href: "#/members" },
      { done: mappedDigital > 0, optional: false, title: "数字员工已映射 IM 账号", hint: `当前 ${mappedDigital} 个账号映射（一个数字员工一个账号）`, href: "#/members" },
      { done: teams().length > 0, optional: true, title: "已建立协作团队", hint: `当前 ${teams().length} 个团队（可选，按项目/临时任务拉起）`, href: "#/teams" },
      { done: projects().length > 0, optional: true, title: "已登记项目（仓库）", hint: `当前 ${projects().length} 个项目`, href: "#/projects" },
      { done: channelBindings().length > 0, optional: true, title: "已绑定 IM 频道到项目", hint: `当前 ${channelBindings().length} 个频道绑定`, href: "#/projects" },
    ];
    const checkHtml = checks
      .map(
        (c) => `<div class="checklist-row">
          <span class="dot ${c.done ? "dot-ok" : "dot-muted"}"></span>
          <div class="checklist-main"><div class="checklist-title">${esc(c.title)}</div><div class="checklist-hint">${esc(c.hint)}</div></div>
          ${c.done ? '<span class="pill green">已完成</span>' : c.optional ? '<span class="pill gray">可选</span>' : '<span class="pill amber">建议补充</span>'}
          <a class="btn sm" href="${c.href}">去处理</a>
        </div>`
      )
      .join("");
    const steps = [
      {
        title: "确认组织与部门",
        body: "在「组织架构」确认组织名称与部门（默认：产品部 / 研发部 / 运维部 / 数字员工部）。部门是事实组织的一部分，不会随 IM 团队变化。",
        page: "#/organization",
        label: "打开组织架构",
      },
      {
        title: "（可选）拉起协作团队",
        body: "在「协作团队」为项目或临时任务建 Team，可跨部门勾选人类成员与数字员工；若已有 Mattermost Team，把它的 Team ID 填到「Mattermost Team ID」。Team 可归档，不影响组织归属。",
        page: "#/teams",
        label: "打开协作团队",
      },
      {
        title: "添加人类成员 / 数字员工",
        body: "在「成员与数字员工」点「＋ 添加成员 / 数字员工」；数字员工需选择 ACP 执行后端（如 opencode / codex / claudecode）并填写人设说明；可设置部门、直属上级、工号。",
        page: "#/members",
        label: "打开成员目录",
      },
      {
        title: "给数字员工配 IM 账号（一个数字员工一个账号）",
        body: "在成员列表对应数字员工行点「账号」→ 选择平台（Mattermost / 飞书等）→ 填平台账号 ID（如 Mattermost bot user id）→ 点「添加账号映射」。同一成员在每个平台只能有一个账号，不允许共享 bot。",
        page: "#/members",
        label: "去配 IM 账号",
      },
      {
        title: "登记项目并绑定 IM 频道",
        body: "在「项目与频道」点「＋ 新建项目」填仓库路径 / 默认分支 / 负责部门 / 协作团队；再点「＋ 绑定频道」把 Mattermost 或飞书频道（或话题）ID 绑定到项目。一个频道/话题只能绑一个项目。",
        page: "#/projects",
        label: "打开项目与频道",
      },
      {
        title: "去 IM 里跟数字员工干活",
        body: "日常聊天不在 Admin Console：打开 Mattermost（:8065）或飞书 / H5（:8090/h5）或过渡 IM Web（:8081），在频道 @数字员工 或私聊它；任务完成后在 H5 查看交付物。管理后台只负责配置与观测。",
        external: true,
      },
      {
        title: "数据与重启（不会丢）",
        body: "所有配置自动写入 im-service 的 state.json / journal.jsonl。重启用 pwsh scripts/start-all.ps1（不要带 -Fresh）；-Fresh 在数据非空时默认拒绝，备份在 .run/backups，恢复用 -RestoreBackup latest。",
      },
    ];
    const stepsHtml = steps
      .map(
        (st, idx) => `<div class="guide-step">
          <div class="guide-num">${idx + 1}</div>
          <div style="min-width:0">
            <div class="guide-step-title">${esc(st.title)}</div>
            <div class="guide-step-body">${esc(st.body)}</div>
            ${st.page ? `<div class="guide-step-actions"><a class="btn sm" href="${st.page}">${esc(st.label)}</a></div>` : ""}
          </div>
        </div>`
      )
      .join("");
    return `
      <section class="card guide-hero" style="margin-top:0">
        <div style="display:flex;gap:16px;align-items:flex-start;justify-content:space-between;flex-wrap:wrap">
          <div style="max-width:760px">
            <div class="guide-hero-title">5 分钟上手 Super Agent Admin Console</div>
            <div class="card-sub" style="font-size:12.5px;line-height:1.75">这是独立管理后台（不是聊天窗口）：在这里配置组织、数字员工、IM 账号、项目与频道绑定；日常对话与任务在 Mattermost / 飞书 / H5 里完成。第一次使用按下面 7 步走一遍即可。</div>
          </div>
          <div class="card-actions">
            <a class="btn primary" href="${base}:8065/" target="_blank" rel="noopener">打开 Mattermost</a>
            <a class="btn" href="${base}:8081/" target="_blank" rel="noopener">打开 IM Web</a>
            <a class="btn" href="${base}:8090/h5" target="_blank" rel="noopener">打开 H5</a>
          </div>
        </div>
      </section>
      <div class="grid-2 section-gap">
        <section class="card">
          <div class="card-head"><div><div class="card-title">使用步骤</div><div class="card-sub">按顺序完成一次；之后日常只需要加人 / 改项目 / 看审计</div></div></div>
          <div class="guide-steps">${stepsHtml}</div>
        </section>
        <div>
          <section class="card">
            <div class="card-head"><div><div class="card-title">当前准备情况</div><div class="card-sub">根据当前数据实时判断，点击「去处理」直接跳转</div></div></div>
            ${checkHtml}
          </section>
          <section class="card section-gap">
            <div class="card-head"><div><div class="card-title">入口一览</div><div class="card-sub">Admin Console 只做管理；聊天 / 任务在 IM</div></div></div>
            <div class="entry-list">
              <a class="entry-row" href="${base}:8088/"><div><div class="entry-name">Super Agent Admin Console</div><div class="entry-url">${base}:8088</div></div><span class="pill blue">管理后台</span></a>
              <a class="entry-row" href="${base}:8065/" target="_blank" rel="noopener"><div><div class="entry-name">Mattermost（主 IM）</div><div class="entry-url">${base}:8065</div></div><span class="pill green">聊天 / 任务</span></a>
              <a class="entry-row" href="${base}:8081/" target="_blank" rel="noopener"><div><div class="entry-name">IM Web（过渡聊天 / 调试）</div><div class="entry-url">${base}:8081</div></div><span class="pill gray">过渡</span></a>
              <a class="entry-row" href="${base}:8090/h5" target="_blank" rel="noopener"><div><div class="entry-name">飞书 / H5 任务中心</div><div class="entry-url">${base}:8090/h5</div></div><span class="pill violet">移动 / 外部</span></a>
            </div>
          </section>
        </div>
      </div>
      <section class="card section-gap">
        <div class="card-head"><div><div class="card-title">常见问题</div><div class="card-sub">遇到问题先看这里</div></div></div>
        <div class="faq-grid">
          <div class="faq-item"><div class="faq-q">页面打不开 / 服务没启动怎么办？</div><div class="faq-a">在项目根目录运行 <code>pwsh scripts/open-admin.ps1</code>：会自动启动整套服务并打开本页面；也可以手动运行 <code>pwsh scripts/start-all.ps1</code> 后访问 <code>http://127.0.0.1:8088</code>。</div></div>
          <div class="faq-item"><div class="faq-q">改完配置要重启吗？</div><div class="faq-a">不用。组织、团队、成员、数字员工、IM 账号、项目、频道绑定都实时写入 im-service 的 state.json / journal.jsonl，刷新页面即可看到变化。</div></div>
          <div class="faq-item"><div class="faq-q">数据会不会丢？</div><div class="faq-a">正常重启不会。请使用 <code>pwsh scripts/start-all.ps1</code>（不要带 <code>-Fresh</code>）；<code>-Fresh</code> 在数据非空时会拒绝执行，确认清空需显式 <code>-ForceReset</code>（先备份到 <code>.run/backups</code>）。恢复：<code>pwsh scripts/start-all.ps1 -RestoreBackup latest</code>。</div></div>
          <div class="faq-item"><div class="faq-q">为什么这里没有聊天窗口？</div><div class="faq-a">2.0 决定不自研 IM：聊天在 Mattermost / 飞书 / H5；本后台负责组织、人、数字员工、账号、项目、频道绑定、任务观测与审计。</div></div>
          <div class="faq-item"><div class="faq-q">一个数字员工可以有多个账号吗？</div><div class="faq-a">不可以。每个数字员工在每个 IM 平台只有一个独立账号（如一个 Mattermost Bot Account），通过「成员与数字员工 → 账号」映射；停用/解除会保留历史记录与审计。</div></div>
          <div class="faq-item"><div class="faq-q">操作历史在哪看？</div><div class="faq-a">左侧「平台 → 审计日志」记录组织/部门/团队/成员/数字员工/IM 账号/项目/频道绑定的创建、修改、删除与停用。</div></div>
          <div class="faq-item"><div class="faq-q">现在还没做的能力？</div><div class="faq-a">Mattermost 插件 RHS 升级与 Bot 自动开通（当前账号映射由管理员录入）、任务 worktree 自动创建、审批 / Needs you 收件箱、Skills / 策略、SSO / RBAC 登录；这些在 2.0 路线图中按阶段实现。</div></div>
          <div class="faq-item"><div class="faq-q">可选环境变量（安全）</div><div class="faq-a">设置 <code>$env:ADMIN_CONSOLE_TOKEN = "你的令牌"</code> 后重启，可给 Admin Console API 加 <code>X-Admin-Token</code> 保护；浏览器首次访问会提示输入并记在本地。内网开发可不设。</div></div>
        </div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // Audit log (审计日志)
  // ---------------------------------------------------------------------------
  function auditEvents() {
    return state.audit || [];
  }
  function targetTypeLabel(t) {
    const map = { organization: "组织", department: "部门", team: "协作团队", identity: "IM 账号", project: "项目", channel_binding: "频道绑定", member: "成员" };
    return map[t] || t || "—";
  }
  function auditActionPill(action) {
    const verb = String(action || "").split(".").pop();
    const cls = verb === "deleted" ? "red" : verb === "created" ? "green" : verb === "updated" ? "blue" : "gray";
    return `<span class="pill ${cls}">${esc(action || "—")}</span>`;
  }
  function auditFiltered() {
    const f = state.auditFilter;
    const q = f.q.trim().toLowerCase();
    return auditEvents().filter((e) => {
      if (f.action && e.action !== f.action) return false;
      if (f.target_type && e.target_type !== f.target_type) return false;
      if (q) {
        const hay = [e.action, e.target_type, e.target_id, e.summary, e.actor, e.id].join(" ").toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }
  function auditRowsHtml() {
    const list = auditFiltered();
    if (!list.length) return '<tr><td colspan="6"><div class="empty"><strong>没有符合条件的审计记录</strong>在后台做组织/团队/项目/成员/账号变更后，这里会记录操作历史。</div></td></tr>';
    return list
      .map(
        (e) => `<tr>
        <td>${esc(fmtTime(e.at))}<div class="cell-sub mono">${esc(e.id || "")}</div></td>
        <td>${auditActionPill(e.action)}</td>
        <td>${esc(targetTypeLabel(e.target_type))}</td>
        <td class="mono">${esc(e.target_id || "—")}</td>
        <td>${esc(e.summary || "—")}</td>
        <td>${esc(e.actor || "admin")}</td>
      </tr>`
      )
      .join("");
  }
  function renderAudit() {
    if (!state.audit) {
      return '<div class="loading-state"><span class="spinner"></span><span>正在加载审计日志…</span></div>';
    }
    const f = state.auditFilter;
    const actions = [...new Set(auditEvents().map((e) => e.action))].sort();
    const types = [...new Set(auditEvents().map((e) => e.target_type))].sort();
    return `
      <div class="note-box"><strong>审计日志：</strong>记录组织、部门、协作团队、成员/数字员工、IM 账号映射、项目、频道绑定的创建、修改、删除与停用；保留最近 2000 条并随 im-service 持久化。当前操作者记为 <code>admin</code>（SSO/RBAC 接入后记录真实用户）。</div>
      <div class="card" style="padding:14px 16px">
        <div class="toolbar">
          <input id="audit-search" class="input search" placeholder="搜索摘要 / 对象 ID / 动作 / 操作者" value="${esc(f.q)}" />
          <select id="audit-action" class="input"><option value="">全部动作</option>${actions.map((a) => `<option value="${esc(a)}"${f.action === a ? " selected" : ""}>${esc(a)}</option>`).join("")}</select>
          <select id="audit-target" class="input"><option value="">全部对象类型</option>${types.map((t) => `<option value="${esc(t)}"${f.target_type === t ? " selected" : ""}>${esc(targetTypeLabel(t))}</option>`).join("")}</select>
          <div class="spacer"></div>
          <button class="btn sm" data-action="refresh-audit">↻ 刷新</button>
        </div>
        <div class="card-sub">共 ${auditEvents().length} 条记录${state.auditError ? ` · <span style="color:var(--red)">${esc(state.auditError)}</span>` : ""}</div>
      </div>
      <section class="card section-gap" style="padding-top:6px">
        <div class="table-wrap"><table class="data">
          <thead><tr><th>时间</th><th>动作</th><th>对象类型</th><th>对象 ID</th><th>摘要</th><th>操作者</th></tr></thead>
          <tbody id="audit-tbody">${auditRowsHtml()}</tbody>
        </table></div>
      </section>`;
  }
  async function loadAudit(force) {
    if (state.audit && !force) return;
    try {
      const data = await api("/api/audit");
      state.audit = data.events || [];
      state.auditError = data.error || "";
    } catch (err) {
      state.audit = [];
      state.auditError = err.message;
    }
  }

  // ---------------------------------------------------------------------------
  // Experience library (经验库)
  // ---------------------------------------------------------------------------
  function experienceItems() {
    return state.experience || [];
  }
  function experienceStats() {
    const items = experienceItems();
    const stats = { total: items.length, published: 0, draft: 0, negative: 0, usefulness_up: 0, usefulness_down: 0, reuse_total: 0, accepted: 0 };
    for (const it of items) {
      const s = String(it.status || "");
      if (s === "published") stats.published += 1;
      if (s === "draft") stats.draft += 1;
      if (s === "negative") stats.negative += 1;
      const q = it.quality || {};
      if (q.outcome === "accepted") stats.accepted += 1;
      stats.usefulness_up += Number(q.usefulness_up || 0);
      stats.usefulness_down += Number(q.usefulness_down || 0);
      stats.reuse_total += Number(q.reuse_count || 0);
    }
    return stats;
  }
  function experienceKindLabel(kind) {
    const map = { case: "案例", playbook: "打法", skill: "技能指导", note: "知识", rule: "规则" };
    return map[kind] || kind || "—";
  }
  function experienceStatusPill(status) {
    const map = { published: ["green", "已发布"], draft: ["amber", "待审核"], negative: ["red", "反面教材"], archived: ["gray", "已归档"], rejected: ["gray", "已驳回"] };
    const it = map[String(status || "")] || ["gray", status || "—"];
    return `<span class="pill ${it[0]}">${esc(it[1])}</span>`;
  }
  function experienceOutcomePill(outcome) {
    const map = { accepted: ["green", "验收通过"], failed: ["red", "失败"], cancelled: ["gray", "已取消"], closed_unaccepted: ["amber", "关闭未验收"] };
    const it = map[String(outcome || "")] || ["gray", outcome || "—"];
    return `<span class="pill ${it[0]}">${esc(it[1])}</span>`;
  }
  function experienceFiltered() {
    const f = state.experienceFilter;
    const q = f.q.trim().toLowerCase();
    return experienceItems().filter((it) => {
      if (f.status && it.status !== f.status) return false;
      if (f.kind && it.kind !== f.kind) return false;
      if (q) {
        const hay = [it.title, it.summary, it.id, ...(it.task_types || []), ...(it.keywords || []), ...((it.source || {}).root_ids || []), ...((it.lessons || []).map((l) => l.text))].join(" ").toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }
  function experienceRowsHtml() {
    const list = experienceFiltered();
    if (!list.length) {
      return '<tr><td colspan="7"><div class="empty"><strong>还没有经验条目</strong>任务进入终态后会自动采集为待审核 Case；失败任务作为反面教材保留。也可以运行一个任务后点「刷新」。</div></td></tr>';
    }
    return list
      .map((it) => {
        const q = it.quality || {};
        const rootIds = (it.source && it.source.root_ids) || [];
        const canPublish = it.status === "draft" && q.outcome === "accepted" && Number(q.checks_passed || 0) === Number(q.checks_total || 0);
        return `<tr>
          <td><div class="cell-main">${esc(it.title)}</div><div class="cell-sub">${esc((it.summary || "").slice(0, 90))}${(it.summary || "").length > 90 ? "…" : ""}</div><div class="mono">${esc(it.id)}</div></td>
          <td><span class="badge muted">${esc(experienceKindLabel(it.kind))}</span><div class="cell-sub">${esc((it.task_types || []).join(" / ") || "—")}</div></td>
          <td>${experienceStatusPill(it.status)}<div style="margin-top:4px">${experienceOutcomePill(q.outcome)}</div></td>
          <td><div class="cell-sub">检查 ${Number(q.checks_passed || 0)}/${Number(q.checks_total || 0)} · 节点 ${Number(q.node_count || 0)}</div><div class="cell-sub">有用 ${Number(q.usefulness_up || 0)} / 无用 ${Number(q.usefulness_down || 0)} · 复用 ${Number(q.reuse_count || 0)}</div></td>
          <td class="mono">${esc(rootIds.join(", ") || "—")}</td>
          <td>${esc(fmtTime(it.updated_at))}</td>
          <td><div class="row-actions">
            <button class="btn sm" data-action="view-experience" data-id="${esc(it.id)}">查看</button>
            ${canPublish ? `<button class="btn sm primary" data-action="publish-experience" data-id="${esc(it.id)}">发布</button>` : ""}
            ${it.status === "published" || it.status === "draft" ? `<button class="btn sm danger" data-action="archive-experience" data-id="${esc(it.id)}">归档</button>` : ""}
          </div></td>
        </tr>`;
      })
      .join("");
  }
  function renderExperienceSearchResult() {
    const sr = state.experienceSearch;
    if (sr.error) return `<div class="error-banner" style="margin-top:10px">${esc(sr.error)}</div>`;
    if (!sr.result) return "";
    const r = sr.result;
    const hits = r.items || [];
    return `<div style="margin-top:10px">
      <div class="card-sub">命中 ${Number(r.total || 0)} 条已发布经验（Top ${hits.length}）· 以下内容就是 Planner/Worker 会收到的注入上下文</div>
      ${hits.length ? `<div class="exp-chip-row" style="margin:8px 0">${hits.map((h) => `<a class="identity-chip" href="JavaScript:void(0)" data-action="view-experience" data-id="${esc(h.id)}" title="${esc(h.id)}">${esc(experienceKindLabel(h.kind))} · ${esc(h.title)}（分 ${Number(h.score || 0).toFixed(2)}）</a>`).join("")}</div>` : ""}
      <pre class="experience-context">${esc(r.context || "（没有命中：当前只有「已发布」的经验参与检索；请先在列表中审核并发布一个 Case）")}</pre>
    </div>`;
  }
  function renderExperience() {
    if (!state.experience) {
      return '<div class="loading-state"><span class="spinner"></span><span>正在加载经验库…</span></div>';
    }
    const f = state.experienceFilter;
    const stats = experienceStats();
    const items = experienceItems();
    const kinds = [...new Set(items.map((i) => i.kind))];
    const statuses = [...new Set(items.map((i) => i.status))];
    return `
      <div class="note-box"><strong>经验库：</strong>任务进入终态后由 Orchestrator 自动采集为结构化 Case（问题/计划/节点做法/坑/验证/来源）。成功的 Case 进入<strong>待审核</strong>，人工审核后<strong>发布</strong>才会参与下次任务的 Planner / Worker 注入；失败或返工任务保留为<strong>反面教材</strong>（不可发布）。每个操作写入历史，可追溯来源任务。</div>
      <div class="exp-stats">
        <div class="stat-card accent"><div class="stat-label">经验条目</div><div class="stat-value">${stats.total}</div><div class="stat-sub">验收通过 ${stats.accepted} · 已发布 ${stats.published}</div></div>
        <div class="stat-card"><div class="stat-label">待审核草稿</div><div class="stat-value">${stats.draft}</div><div class="stat-sub">人工审核后可发布参与检索</div></div>
        <div class="stat-card"><div class="stat-label">反面教材</div><div class="stat-value">${stats.negative}</div><div class="stat-sub">来自失败/取消任务，仅作教训</div></div>
        <div class="stat-card"><div class="stat-label">反馈与复用</div><div class="stat-value">${stats.usefulness_up}<span style="font-size:14px;font-weight:600;color:var(--ink-faint)"> 有用 / ${stats.usefulness_down} 无用</span></div><div class="stat-sub">任务引用复用次数 ${stats.reuse_total}</div></div>
      </div>
      <div class="card" style="padding:14px 16px">
        <div class="toolbar">
          <input id="exp-q" class="input search" placeholder="搜索标题 / 摘要 / 关键词 / 来源任务 ID" value="${esc(f.q)}" />
          <select id="exp-status" class="input"><option value="">全部状态</option>${statuses.map((s) => `<option value="${esc(s)}"${f.status === s ? " selected" : ""}>${esc(s)}</option>`).join("")}</select>
          <select id="exp-kind" class="input"><option value="">全部类型</option>${kinds.map((k) => `<option value="${esc(k)}"${f.kind === k ? " selected" : ""}>${esc(experienceKindLabel(k))}</option>`).join("")}</select>
          <div class="spacer"></div>
          <a class="btn sm" href="#/guide">怎么用</a>
          <button class="btn sm" data-action="refresh-experience">↻ 刷新</button>
        </div>
        <div class="card-sub">共 ${items.length} 条（${stats.published} 已发布 / ${stats.draft} 待审核 / ${stats.negative} 反面教材）${state.experienceError ? ` · <span style="color:var(--red)">${esc(state.experienceError)}</span>` : ""}</div>
      </div>
      <section class="card section-gap">
        <div class="card-head"><div><div class="card-title">检索测试（验证注入效果）</div><div class="card-sub">输入一个未来任务描述，查看会命中哪些已发布经验、以及实际注入 Planner 的上下文文本</div></div></div>
        <div class="exp-search-row">
          <input id="exp-search-input" class="input" placeholder="例如：调研 axum / actix-web / Rocket 三个 Rust Web 框架并输出对比报告" value="${esc(state.experienceSearch.q)}" />
          <button class="btn primary" data-action="exp-search">测试检索</button>
        </div>
        ${renderExperienceSearchResult()}
      </section>
      <section class="card section-gap" style="padding-top:6px">
        <div class="table-wrap"><table class="data">
          <thead><tr><th>标题 / 摘要</th><th>类型 / 任务类型</th><th>状态 / 结果</th><th>质量</th><th>来源任务</th><th>更新时间</th><th style="text-align:right">审核操作</th></tr></thead>
          <tbody id="exp-tbody">${experienceRowsHtml()}</tbody>
        </table></div>
      </section>`;
  }
  function experienceDetailHtml(it) {
    const q = it.quality || {};
    const src = it.source || {};
    const history = it.history || [];
    const lessons = it.lessons || [];
    const steps = it.steps || [];
    const verification = it.verification || [];
    const rows = (label, val) => `<dt>${esc(label)}</dt><dd>${val}</dd>`;
    return `
      <div class="exp-chip-row" style="margin-bottom:8px">
        <span class="badge muted">${esc(experienceKindLabel(it.kind))}</span>
        ${experienceStatusPill(it.status)}
        ${experienceOutcomePill(q.outcome)}
        <span class="mono" style="align-self:center">${esc(it.id)}</span>
      </div>
      <p style="font-size:12.5px;line-height:1.7;color:var(--ink-soft);margin:6px 0 4px">${esc(it.summary || "（无摘要）")}</p>
      <div class="exp-section-title">质量与可信度</div>
      <dl class="exp-kv">
        ${rows("结果", `${esc(q.outcome || "—")} · 检查 ${Number(q.checks_passed || 0)}/${Number(q.checks_total || 0)} · 节点 ${Number(q.node_count || 0)} · 重试 ${Number(q.retries || 0)} 次`)}
        ${rows("反馈", `有用 ${Number(q.usefulness_up || 0)} / 无用 ${Number(q.usefulness_down || 0)} · 复用 ${Number(q.reuse_count || 0)} · 人工评分 ${q.human_rating == null ? "—" : esc(String(q.human_rating))}`)}
        ${rows("来源任务", `<span class="mono">${esc((src.root_ids || []).join(", ") || "—")}</span>`)}
        ${rows("工单", esc((src.ticket_codes || []).join(", ") || "—"))}
        ${rows("时间", `创建 ${esc(fmtTime(it.created_at))} · 更新 ${esc(fmtTime(it.updated_at))} · 最近复核 ${esc(it.last_verified_at ? fmtTime(it.last_verified_at) : "—")}`)}
      </dl>
      ${(it.applicability || []).length ? `<div class="exp-section-title">适用条件</div><div class="exp-chip-row">${(it.applicability || []).map((a) => `<span class="identity-chip">${esc(a)}</span>`).join("")}</div>` : ""}
      ${(it.plan_outline || []).length ? `<div class="exp-section-title">计划骨架</div><ol class="exp-list">${(it.plan_outline || []).map((p) => `<li>${esc(p)}</li>`).join("")}</ol>` : ""}
      ${steps.length ? `<div class="exp-section-title">可复用节点做法（${steps.length}）</div><div class="exp-list">${steps.map((st) => `<div style="margin-bottom:5px"><strong>${esc(st.key)} · ${esc(st.title)}</strong> <span class="badge muted">${esc(st.kind)}</span>${st.agent ? ` <span class="cell-sub">agent: ${esc(st.agent)}</span>` : ""}<div class="cell-sub">${esc((st.instruction || "").slice(0, 240))}${(st.instruction || "").length > 240 ? "…" : ""}</div></div>`).join("")}</div>` : ""}
      ${lessons.length ? `<div class="exp-section-title">经验 / 踩坑（${lessons.length}）</div><ul class="exp-list">${lessons.map((l) => `<li><span class="badge ${l.kind === "tip" ? "human" : l.kind === "rejection" || l.kind === "check_failed" || l.kind === "node_failed" ? "digital" : "muted"}">${esc(l.kind)}</span> ${esc(l.text)}</li>`).join("")}</ul>` : ""}
      ${verification.length ? `<div class="exp-section-title">验证参考（${verification.length}）</div><ul class="exp-list">${verification.slice(0, 10).map((v) => `<li>${esc(v)}</li>`).join("")}</ul>` : ""}
      ${(it.tools || []).length ? `<div class="exp-section-title">使用过的工具</div><div class="exp-chip-row">${(it.tools || []).map((t) => `<span class="badge muted">${esc(t)}</span>`).join("")}</div>` : ""}
      <div class="exp-section-title">审核操作</div>
      <div class="card-actions" style="margin-bottom:6px">
        ${it.status !== "published" && q.outcome === "accepted" && Number(q.checks_passed || 0) === Number(q.checks_total || 0) ? `<button class="btn sm primary" type="button" data-action="publish-experience" data-id="${esc(it.id)}">发布（参与检索）</button>` : ""}
        ${it.status === "published" ? `<button class="btn sm" type="button" data-action="archive-experience" data-id="${esc(it.id)}">归档（停止检索）</button>` : ""}
        <button class="btn sm" type="button" data-action="rate-experience" data-id="${esc(it.id)}" data-rating="1">👍 有用</button>
        <button class="btn sm" type="button" data-action="rate-experience" data-id="${esc(it.id)}" data-rating="-1">👎 无用</button>
        <button class="btn sm" type="button" data-action="rate-experience" data-id="${esc(it.id)}" data-rating="0">清除评分</button>
      </div>
      <div class="cell-sub">发布门禁：仅「验收通过且全部 checks 通过」的 Case 可发布；失败/取消任务为反面教材不可发布。当前操作者记为 admin。</div>
      <div class="exp-section-title">操作历史（可审查）</div>
      <ul class="exp-list">${history.slice().reverse().map((h) => `<li><span class="cell-sub">${esc(fmtTime(h.at))} · ${esc(h.actor)} · ${esc(h.action)}</span> — ${esc(h.detail || "")}</li>`).join("") || "<li>（无）</li>"}</ul>`;
  }
  function openExperienceDetail(itemId) {
    const it = experienceItems().find((x) => x.id === itemId);
    if (!it) return;
    openModal({
      kind: "experience",
      itemId,
      title: `经验详情 · ${it.title}`,
      sub: "查看来源、质量、经验要点与审核历史；发布后参与后续任务检索注入",
      size: "lg",
      hideSubmit: true,
      body: experienceDetailHtml(it),
    });
  }
  async function loadExperience(force) {
    if (state.experience && !force) return;
    try {
      const data = await api("/api/experience/items");
      state.experience = data.items || [];
      state.experienceError = data.error || "";
    } catch (err) {
      state.experience = [];
      state.experienceError = err.message;
    }
  }
  async function updateExperienceStatus(itemId, status) {
    try {
      const res = await api(`/api/experience/items/${encodeURIComponent(itemId)}`, { method: "PATCH", body: JSON.stringify({ status }) });
      await loadExperience(true);
      toast(status === "published" ? "已发布，后续任务可检索到这条经验" : "已归档，停止参与检索", "success");
      if (state.modal && state.modal.kind === "experience") {
        if (res && res.item) openExperienceDetail(itemId);
        else closeModal();
      }
      if (state.page === "experience") renderCurrent();
    } catch (err) {
      toast(err.message, "error");
    }
  }
  async function rateExperience(itemId, rating) {
    try {
      if (rating === 0) {
        // Clearing uses PATCH human_rating=0? Use feedback-like rating only for +/-1;
        // for 0 we use PATCH human_rating 0 (neutral).
        await api(`/api/experience/items/${encodeURIComponent(itemId)}`, { method: "PATCH", body: JSON.stringify({ human_rating: 0 }) });
        toast("已清除人工评分", "success");
      } else {
        const useful = rating > 0;
        await api(`/api/experience/items/${encodeURIComponent(itemId)}/feedback`, { method: "POST", body: JSON.stringify({ useful }) });
        toast(useful ? "已记录：有用" : "已记录：无用", "success");
      }
      await loadExperience(true);
      if (state.modal && state.modal.kind === "experience") openExperienceDetail(itemId);
      if (state.page === "experience") renderCurrent();
    } catch (err) {
      toast(err.message, "error");
    }
  }
  async function runExperienceSearch() {
    const input = document.getElementById("exp-search-input");
    const q = input ? input.value.trim() : "";
    if (!q) {
      toast("请输入要测试检索的任务描述", "error");
      return;
    }
    state.experienceSearch.q = q;
    try {
      const result = await api("/api/experience/search", { method: "POST", body: JSON.stringify({ query: q, top_k: 3 }) });
      state.experienceSearch.result = result;
      state.experienceSearch.error = "";
    } catch (err) {
      state.experienceSearch.result = null;
      state.experienceSearch.error = err.message;
    }
    if (state.page === "experience") renderCurrent();
  }

  // ---------------------------------------------------------------------------
  // Projects & channel bindings
  // ---------------------------------------------------------------------------
  function projectFiltered() {
    const f = state.projectsFilter;
    const q = f.q.trim().toLowerCase();
    return projects().filter((p) => {
      if (f.status && (p.status || "active") !== f.status) return false;
      if (q) {
        const hay = [p.name, p.description, p.repo_path, p.default_branch, p.id, p.owner_department_id ? deptName(p.owner_department_id) : "", p.team_id ? teamName(p.team_id) : ""]
          .join(" ")
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }

  function projectRowsHtml() {
    const list = projectFiltered();
    if (!list.length) {
      return '<tr><td colspan="6"><div class="empty"><strong>暂无项目</strong>点击「新建项目」登记仓库、默认分支、负责部门与协作团队；随后把 IM 频道绑定到项目。</div></td></tr>';
    }
    return list
      .map((p) => {
        const bindings = bindingsForProject(p.id);
        const archived = p.status === "archived";
        return `<tr>
          <td><div class="cell-main">${esc(p.name)}${archived ? ' <span class="badge muted">已归档</span>' : ""}</div><div class="cell-sub">${esc(p.description || "—")}</div><div class="mono">${esc(p.id)}</div></td>
          <td>${p.repo_path ? `<span class="mono">${esc(p.repo_path)}</span>` : '<span class="cell-sub">未设置仓库</span>'}<div class="cell-sub">默认分支 ${esc(p.default_branch || "main")}</div></td>
          <td>${esc(p.owner_department_id ? deptName(p.owner_department_id) : "—")}<div class="cell-sub">${p.team_id ? `协作团队：${esc(teamName(p.team_id))}` : "未关联协作团队"}</div></td>
          <td>${bindings.length ? bindings.map((b) => `<span class="identity-chip" title="${esc(b.external_channel_id)}">${esc(providerLabel(b.provider))} ${esc(b.label || b.external_channel_id)}</span>`).join(" ") : '<span class="pill gray">未绑定</span>'}</td>
          <td>${projectStatusPill(p.status)}</td>
          <td><div class="row-actions">
            <button class="btn sm" data-action="edit-project" data-id="${esc(p.id)}">编辑</button>
            <button class="btn sm" data-action="toggle-project" data-id="${esc(p.id)}">${archived ? "恢复" : "归档"}</button>
            <button class="btn sm danger" data-action="delete-project" data-id="${esc(p.id)}">删除</button>
          </div></td>
        </tr>`;
      })
      .join("");
  }

  function bindingRowsHtml() {
    const list = channelBindings();
    if (!list.length) {
      return '<tr><td colspan="6"><div class="empty"><strong>还没有频道绑定</strong>把 Mattermost 或飞书频道/话题绑定到项目，频道内任务将自动归属该项目。</div></td></tr>';
    }
    return list
      .map(
        (b) => `<tr>
        <td><span class="cell-main">${esc(b.label || b.external_channel_id)}</span><div class="cell-sub mono">${esc(b.external_channel_id)}${b.external_thread_id ? ` / thread ${esc(b.external_thread_id)}` : ""}</div></td>
        <td><span class="badge muted">${esc(providerLabel(b.provider))}</span></td>
        <td><span class="cell-main">${esc(projectName(b.project_id))}</span></td>
        <td>${esc(teamName(b.team_id))}</td>
        <td class="mono">${esc(b.external_team_id || "—")}</td>
        <td><div class="row-actions">
          <button class="btn sm" data-action="edit-binding" data-id="${esc(b.id)}">编辑</button>
          <button class="btn sm danger" data-action="delete-binding" data-id="${esc(b.id)}">解绑</button>
        </div></td>
      </tr>`
      )
      .join("");
  }

  function renderProjects() {
    const f = state.projectsFilter;
    return `
      <div class="note-box"><strong>项目（Project）= 软件交付的仓库与上下文边界：</strong>登记 repo_path / 默认分支 / 负责部门 / 协作团队；<strong>频道绑定（ChannelBinding）</strong>把 Mattermost 或飞书频道/话题映射到项目，后续每任务 worktree、产物、权限与审计都归属该项目。一个频道/话题只能绑定一个项目。</div>
      <div class="card" style="padding:14px 16px">
        <div class="toolbar">
          <input id="projects-search" class="input search" placeholder="搜索项目名称 / 说明 / 仓库路径 / 部门 / 团队" value="${esc(f.q)}" />
          <select id="projects-status" class="input">
            <option value="">全部状态</option>
            <option value="active"${f.status === "active" ? " selected" : ""}>启用中</option>
            <option value="archived"${f.status === "archived" ? " selected" : ""}>已归档</option>
          </select>
          <div class="spacer"></div>
          <button class="btn primary" data-action="add-project">＋ 新建项目</button>
        </div>
        <div class="card-sub">共 ${projects().length} 个项目 · ${channelBindings().length} 个频道绑定；删除项目会同时解除其频道绑定</div>
      </div>
      <section class="card section-gap" style="padding-top:6px">
        <div class="table-wrap"><table class="data">
          <thead><tr><th>项目</th><th>仓库 / 默认分支</th><th>负责部门 / 协作团队</th><th>频道绑定</th><th>状态</th><th style="text-align:right">操作</th></tr></thead>
          <tbody id="projects-tbody">${projectRowsHtml()}</tbody>
        </table></div>
      </section>
      <section class="card section-gap">
        <div class="card-head">
          <div><div class="card-title">IM 频道绑定（ChannelBinding）</div><div class="card-sub">平台频道 / 话题 ↔ 项目；当前支持 Mattermost、飞书、Slack、Teams、企业微信、钉钉 key</div></div>
          <button class="btn sm primary" data-action="add-binding"${projects().length ? "" : ' disabled title="请先创建项目"'}>＋ 绑定频道</button>
        </div>
        <div class="table-wrap"><table class="data">
          <thead><tr><th>频道 / 话题</th><th>平台</th><th>绑定项目</th><th>协作团队</th><th>外部 Team ID</th><th style="text-align:right">操作</th></tr></thead>
          <tbody>${bindingRowsHtml()}</tbody>
        </table></div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // Members & digital employees
  // ---------------------------------------------------------------------------
  function membersFiltered() {
    const f = state.membersFilter;
    const q = f.q.trim().toLowerCase();
    return members()
      .filter((m) => !f.dept || m.department_id === f.dept)
      .filter((m) => !f.kind || (f.kind === "agent" ? isDigital(m) : !isDigital(m)))
      .filter((m) => !f.status || (m.status || "active") === f.status)
      .filter((m) => {
        if (!q) return true;
        const hay = [m.name, m.title, m.employee_no, m.id, m.acp_agent || "", deptName(m.department_id)].join(" ").toLowerCase();
        return hay.includes(q);
      })
      .sort((a, b) => {
        if (isDigital(a) !== isDigital(b)) return isDigital(a) ? 1 : -1;
        return String(a.name || "").localeCompare(String(b.name || ""), "zh-CN");
      });
  }

  function memberRowsHtml() {
    const list = membersFiltered();
    if (!list.length) return '<tr><td colspan="9"><div class="empty"><strong>没有符合条件的成员</strong>调整筛选或添加新成员 / 数字员工。</div></td></tr>';
    return list
      .map((m) => {
        const manager = m.manager_id ? memberById(m.manager_id) : null;
        const disabled = m.status === "disabled";
        return `<tr>
          <td><div class="member-cell">${avatar(m)}<div style="min-width:0"><div class="cell-main">${esc(m.name)}${disabled ? ' <span class="badge muted">已停用</span>' : ""}</div><div class="cell-sub mono">${esc(m.id)}</div></div></div></td>
          <td>${memberBadge(m)}</td>
          <td>${esc(deptName(m.department_id))}</td>
          <td><div>${esc(m.title || "—")}</div>${isDigital(m) ? `<div class="cell-sub">ACP ${esc(m.acp_agent ? "acp:" + m.acp_agent : "默认后端")}${m.instructions ? " · 人设已设" : ""}</div>` : ""}</td>
          <td>${esc(m.employee_no || "—")}</td>
          <td>${esc(manager ? manager.name : "—")}</td>
          <td>${identityChips(m)}</td>
          <td>${statusPill(m.status || "active")}</td>
          <td><div class="row-actions"><button class="btn sm" data-action="edit-member" data-id="${esc(m.id)}">编辑</button><button class="btn sm" data-action="identities" data-id="${esc(m.id)}">账号</button><button class="btn sm ${disabled ? "" : "danger"}" data-action="toggle-member" data-id="${esc(m.id)}">${disabled ? "启用" : "停用"}</button></div></td>
        </tr>`;
      })
      .join("");
  }

  function renderMembers() {
    const f = state.membersFilter;
    const all = members();
    const humans = all.filter((m) => !isDigital(m)).length;
    const digital = all.length - humans;
    const disabled = all.filter((m) => m.status === "disabled").length;
    return `
      <div class="card" style="padding:14px 16px">
        <div class="toolbar">
          <input id="members-search" class="input search" placeholder="搜索姓名 / 岗位 / 工号 / ACP 后端" value="${esc(f.q)}" />
          <select id="members-dept" class="input"><option value="">全部部门</option>${departments().map((d) => `<option value="${esc(d.id)}"${f.dept === d.id ? " selected" : ""}>${esc(d.name)}</option>`).join("")}</select>
          <select id="members-kind" class="input"><option value="">全部成员类型</option><option value="human"${f.kind === "human" ? " selected" : ""}>人类成员</option><option value="agent"${f.kind === "agent" ? " selected" : ""}>数字员工</option></select>
          <select id="members-status" class="input"><option value="">全部状态</option><option value="active"${f.status === "active" ? " selected" : ""}>启用 / 在职</option><option value="disabled"${f.status === "disabled" ? " selected" : ""}>已停用</option></select>
          <div class="spacer"></div>
          <button class="btn primary" data-action="add-member">＋ 添加成员 / 数字员工</button>
        </div>
        <div class="card-sub" style="margin-bottom:10px">共 ${all.length} 位成员：人类成员 ${humans} · 数字员工 ${digital} · 停用 ${disabled} · IM 账号映射 ${identities().length}。数字员工 = 组织里的虚拟同事，每人在 IM 平台一个独立账号（Mattermost Bot Account / 飞书 Bot 身份），不共享账号；与人类一样可被 @、私聊、拉群与分配任务。</div>
      </div>
      <section class="card section-gap" style="padding-top:6px">
        <div class="table-wrap"><table class="data">
          <thead><tr><th>成员</th><th>类型</th><th>部门</th><th>岗位 / 职责</th><th>工号</th><th>直属上级</th><th>IM 账号（一数字员工一账号）</th><th>状态</th><th style="text-align:right">操作</th></tr></thead>
          <tbody id="members-tbody">${memberRowsHtml()}</tbody>
        </table></div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // ACP Agents
  // ---------------------------------------------------------------------------
  function renderAgents() {
    const list = agents();
    const digitalMembers = members().filter(isDigital);
    const cards = list.length
      ? list
          .map((a) => {
            const ok = a.health && a.health.ok !== false;
            const aid = a.agent || "";
            const bound = digitalMembers.filter((m) => (m.acp_agent || "") === aid);
            const isDefault = (overview().default_agent || "").replace(/^acp:/, "") === aid;
            return `<article class="card agent-card">
              <div class="agent-card-head">
                <div class="agent-icon">${esc(initials(a.name || aid || "A"))}</div>
                <div style="flex:1;min-width:0"><div class="agent-name">${esc(a.name || a.id || aid)}</div><div class="mono">${esc(a.id || "")}</div></div>
                <span class="pill ${ok ? "green" : "red"}">${ok ? "在线" : "不可用"}</span>
              </div>
              <div class="team-purpose">${esc(a.description || "—")}</div>
              <div class="team-meta">
                ${isDefault ? '<span class="pill blue">默认 Agent</span>' : ""}
                <span class="badge muted">绑定数字员工 ${bound.length}</span>
                ${a.health && a.health.detail ? `<span class="cell-sub">${esc(a.health.detail)}</span>` : ""}
              </div>
              <div class="team-members">${bound.length ? `<div class="avatar-stack">${bound.slice(0, 6).map((m) => avatar(m, "sm")).join("")}</div><span>${esc(bound.slice(0, 3).map((m) => m.name).join("、"))}${bound.length > 3 ? "…" : ""}</span>` : "暂无数字员工绑定此后端"}</div>
            </article>`;
          })
          .join("")
      : '<div class="empty"><strong>暂无 ACP Agent</strong>请检查 orchestrator /api/agents 连接。</div>';
    const defs = (overview().definitions || [])
      .map((d) => `<tr><td><span class="cell-main">${esc(d.id || "—")}</span></td><td>${esc(d.role || "—")}</td><td>${esc(d.runtime || "—")}</td><td>${esc(d.agent || "—")}</td><td>${esc(d.model || "—")}</td><td>${d.shared_context ? "共享上下文" : "—"}</td></tr>`)
      .join("");
    return `
      <div class="note-box"><strong>ACP Agents = 数字员工的执行后端。</strong>一个数字员工拥有自己的组织身份与 IM 账号，并绑定一个 ACP 后端（acp_agent）；可在「成员与数字员工」中编辑绑定与 persona。能力矩阵（vision / session resume）将在后续版本接入 ACP initialize 探测。</div>
      <div class="card" style="padding:12px 16px;margin-bottom:14px"><div class="toolbar" style="margin:0"><div><div class="card-title">Agent 池（${list.length}）</div><div class="card-sub">默认 Agent：${esc(overview().default_agent || "—")} · 后端健康来自 orchestrator /api/agents</div></div><div class="spacer"></div><button class="btn sm" data-action="refresh">刷新</button></div></div>
      <div class="grid-3">${cards}</div>
      <section class="card section-gap">
        <div class="card-head"><div class="card-title">角色绑定（AgentDefinition）</div><div class="card-sub">Planner / Worker 角色配置，与数字员工组织身份分离</div></div>
        <div class="table-wrap"><table class="data"><thead><tr><th>Definition ID</th><th>角色</th><th>运行时</th><th>Agent</th><th>模型</th><th>上下文</th></tr></thead><tbody>${defs || '<tr><td colspan="6" class="empty">暂无 AgentDefinition</td></tr>'}</tbody></table></div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // Tasks
  // ---------------------------------------------------------------------------
  function taskRowsHtml() {
    const f = state.tasksFilter;
    const q = f.q.trim().toLowerCase();
    const list = (state.tasks || []).filter((t) => {
      if (f.state && t.state !== f.state) return false;
      if (q) {
        const hay = [t.title, t.id, t.ticket_code, t.conversation_id, t.plan_source].join(" ").toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    if (!list.length) return '<tr><td colspan="7"><div class="empty"><strong>没有符合条件的任务</strong>可调整筛选条件或等待新任务。</div></td></tr>';
    return list
      .map(
        (t) => `<tr>
        <td><div class="cell-main">${esc(t.title || t.id)}</div><div class="cell-sub mono">${esc(t.id || "")}${(t.experience_refs || []).length ? ` · 引用经验 ${(t.experience_refs || []).length}` : ""}</div></td>
        <td>${statusPill(t.state)}</td>
        <td>${esc(t.ticket_code || "—")}</td>
        <td>${esc(t.plan_source || "—")}</td>
        <td>${Number(t.node_count || 0) - Number(t.in_progress_nodes || 0)}/${Number(t.node_count || 0)} 完成${t.in_progress_nodes ? ` · <span class="pill blue">进行中 ${t.in_progress_nodes}</span>` : ""}</td>
        <td class="mono">${esc(t.conversation_id || "—")}</td>
        <td>${esc(fmtTime(t.created_at))}</td>
      </tr>`
      )
      .join("");
  }

  function renderTasks() {
    if (!state.tasks) {
      return '<div class="loading-state"><span class="spinner"></span><span>正在加载任务列表…</span></div>';
    }
    const f = state.tasksFilter;
    return `
      <div class="card" style="padding:14px 16px">
        <div class="toolbar">
          <input id="tasks-search" class="input search" placeholder="搜索任务标题 / 工单 / 会话 / plan_source" value="${esc(f.q)}" />
          <select id="tasks-state" class="input">
            <option value="">全部状态</option>
            ${["running", "verifying", "closed", "failed", "cancelled"]
              .map((s) => `<option value="${s}"${f.state === s ? " selected" : ""}>${esc(taskStateLabel(s))}</option>`)
              .join("")}
          </select>
          <div class="spacer"></div>
          <button class="btn sm" data-action="refresh-tasks">↻ 刷新</button>
        </div>
        <div class="card-sub">共 ${(state.tasks || []).length} 条任务记录${state.tasksError ? ` · <span style="color:var(--red)">${esc(state.tasksError)}</span>` : ""}</div>
      </div>
      <section class="card section-gap" style="padding-top:6px">
        <div class="table-wrap"><table class="data">
          <thead><tr><th>任务</th><th>状态</th><th>工单</th><th>计划来源</th><th>节点进度</th><th>会话</th><th>创建时间</th></tr></thead>
          <tbody id="tasks-tbody">${taskRowsHtml()}</tbody>
        </table></div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // Super Agent v3 (Router/Worker + Task Tree + Context Service + direct lane)
  // ---------------------------------------------------------------------------
  const V3_STATE = {
    queued: ["amber", "排队中"], running: ["blue", "运行中"], waiting_children: ["amber", "等子任务"],
    waiting_input: ["amber", "等补充信息"], waiting_permission: ["amber", "等权限"], waiting_acceptance: ["violet", "待验收"],
    done: ["green", "已完成"], failed: ["red", "失败"], cancelled: ["gray", "已取消"],
  };
  function v3Pill(state) {
    const it = V3_STATE[state] || ["gray", state || "?"];
    return `<span class="pill ${it[0]}">${esc(it[1])}</span>`;
  }
  function renderV3() {
    if (!state.v3) {
      return '<div class="loading-state"><span class="spinner"></span><span>正在加载 Super Agent v3 任务…</span></div>';
    }
    const f = state.v3Filter;
    const mm = (state.v3Metrics && state.v3Metrics.metrics) || {};
    const tt = (state.v3Metrics && state.v3Metrics.tasks) || {};
    const all = state.v3 || [];
    const q = f.q.trim().toLowerCase();
    const list = all
      .filter((t) => !f.state || t.state === f.state)
      .filter((t) => !q || [t.id, t.title, t.request_text, t.conversation_id, t.requester_id].some((v) => String(v || "").toLowerCase().includes(q)));
    const cards = list
      .map((t) => {
        const res = t.result || {};
        const checks = res.checks || [];
        const kids = t.children || [];
        const inbox = t.inbox || [];
        const perm = t.permission;
        const actions = [];
        if (t.state === "waiting_acceptance") {
          actions.push(`<button class="btn sm primary" data-action="v3-accept" data-id="${esc(t.id)}">✓ 接受</button>`);
          actions.push(`<button class="btn sm danger" data-action="v3-reject" data-id="${esc(t.id)}">✗ 驳回</button>`);
        }
        if (t.state === "waiting_permission") {
          actions.push(`<button class="btn sm primary" data-action="v3-approve" data-id="${esc(t.id)}">✓ 批准</button>`);
          actions.push(`<button class="btn sm danger" data-action="v3-deny" data-id="${esc(t.id)}">✗ 拒绝</button>`);
        }
        if (["queued", "running", "waiting_children", "waiting_input", "waiting_acceptance", "waiting_permission"].includes(t.state)) {
          actions.push(`<button class="btn sm" data-action="v3-cancel" data-id="${esc(t.id)}">取消</button>`);
        }
        if (["failed", "cancelled"].includes(t.state)) {
          actions.push(`<button class="btn sm" data-action="v3-retry" data-id="${esc(t.id)}">重试</button>`);
        }
        actions.push(`<button class="btn sm" data-action="v3-message" data-id="${esc(t.id)}">追加消息</button>`);
        actions.push(`<button class="btn sm" data-action="v3-direct" data-id="${esc(t.id)}">直连会话</button>`);
        const kidsHtml = kids.length
          ? `<div class="card-sub" style="margin-top:6px">子任务：${kids.map((c) => `${v3Pill(c.state)} ${esc(c.title || c.id)}`).join(" · ")}</div>`
          : "";
        const checksHtml = checks.length
          ? `<div class="card-sub" style="margin-top:6px">自检：${checks.map((c) => `${c.passed ? "✓" : "✗"} ${esc(c.name)}`).join(" · ")}</div>`
          : "";
        const inboxHtml = inbox.length
          ? `<div class="card-sub" style="margin-top:6px">Inbox：${inbox.map((i) => `<span class="pill ${i.status === "consumed" ? "green" : "amber"}">${esc(i.kind)} · ${esc(i.status)}</span> ${esc(i.text)}`).join(" ｜ ")}</div>`
          : "";
        const permHtml = perm && perm.status === "pending"
          ? `<div class="card-sub" style="margin-top:6px"><span class="pill amber">权限请求</span> ${esc(perm.action)} — ${esc(perm.detail || "")}</div>`
          : "";
        const accHtml = t.acceptance_policy && t.acceptance_policy !== "auto"
          ? `<span class="pill ${t.acceptance_state === "accepted" ? "green" : "violet"}">验收 ${esc(t.acceptance_state || "—")}${t.rework_count ? ` · 返工 ${t.rework_count}` : ""}</span>`
          : "";
        const live = t.live || null;
        const liveHtml = live
          ? `<div class="card-sub" style="margin-top:6px;color:var(--blue)"><strong>${esc(live.text || live.activity || "执行中")}</strong>${live.last_text ? ` · ${esc(String(live.last_text).slice(0, 140))}` : ""}${(live.events || []).length ? `<div class="mono" style="margin-top:4px">${live.events.slice(0, 4).map((ev) => esc(`${ev.at || ""} ${ev.kind || ""} ${String(ev.text || "").slice(0, 90)}`)).join("<br>")}</div>` : ""}</div>`
          : "";
        const artMetas = t.artifact_metas || [];
        const artHtml = artMetas.length
          ? `<div class="card-sub" style="margin-top:6px">产物：${artMetas.map((a) => a.url ? `<a href="${esc(a.url)}" target="_blank" rel="noopener">${esc(a.name)}</a>` : esc(a.name)).join(" · ")}</div>`
          : "";
        return `<div class="card" style="padding:12px 14px;margin-bottom:10px">
          <div class="card-head" style="margin-bottom:4px">
            <div><div class="card-title">${esc(t.title || t.request_text || t.id)}</div>
              <div class="card-sub mono">${esc(t.id)} · attempt ${t.attempt ?? 0}${t.duration_ms != null ? ` · ${t.duration_ms} ms` : ""} · 会话 ${esc(t.conversation_id || "—")} · 需求人 ${esc(t.requester_id || "—")}</div></div>
            <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">${v3Pill(t.state)}${accHtml}</div>
          </div>
          ${liveHtml}
          ${res.summary ? `<div class="card-sub" style="color:var(--text)">${esc(res.summary)}</div>` : ""}
          ${kidsHtml}${checksHtml}${inboxHtml}${permHtml}${artHtml}
          <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:9px">${actions.join("")}</div>
        </div>`;
      })
      .join("");
    const auditRows = (state.v3Audit || [])
      .slice(-40)
      .reverse()
      .map((e) => `<tr><td class="mono">${esc(e.at || "")}</td><td><span class="pill gray">${esc(e.action || "")}</span></td><td class="mono">${esc(e.task_id || "—")}</td><td>${esc(e.actor || "")}</td><td class="mono" style="word-break:break-all">${esc(JSON.stringify(e.detail || {}))}</td></tr>`)
      .join("");
    return `
      <div class="grid-4" style="display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:10px;margin-bottom:14px">
        <div class="card" style="padding:11px 13px;margin:0"><div class="card-sub">触发 / 路由</div><div style="font-size:20px;font-weight:800">${mm.triggers ?? 0}</div><div class="card-sub">dispatch ${mm.dispatches ?? 0} · 澄清 ${mm.router_clarifies ?? 0}</div></div>
        <div class="card" style="padding:11px 13px;margin:0"><div class="card-sub">Worker 运行</div><div style="font-size:20px;font-weight:800">${mm.worker_runs ?? 0}</div><div class="card-sub">失败 ${mm.worker_failures ?? 0} · 任务 ${tt.done ?? 0}/${tt.total ?? 0} 完成</div></div>
        <div class="card" style="padding:11px 13px;margin:0"><div class="card-sub">后续 / 状态查询</div><div style="font-size:20px;font-weight:800">${mm.followups ?? 0} / ${mm.status_queries ?? 0}</div><div class="card-sub">接受 ${mm.accepted ?? 0} · 驳回 ${mm.rejected ?? 0} · 控制 ${mm.controls ?? 0}</div></div>
        <div class="card" style="padding:11px 13px;margin:0"><div class="card-sub">Context 调用</div><div style="font-size:20px;font-weight:800">${mm.context_calls ?? 0}</div><div class="card-sub">pack ${mm.pack_chars ?? 0} chars · 根 ${tt.root ?? 0} · 子任务 ${tt.children ?? 0}</div></div>
      </div>
      <div class="card" style="padding:12px 14px">
        <div class="toolbar">
          <input id="v3-search" class="input search" placeholder="搜索 v3 任务：标题 / 任务 ID / 会话 / 需求人" value="${esc(f.q)}" />
          <select id="v3-state" class="input">
            <option value="">全部状态</option>
            ${Object.keys(V3_STATE).map((st) => `<option value="${st}"${f.state === st ? " selected" : ""}>${esc(V3_STATE[st][1])}</option>`).join("")}
          </select>
          <div class="spacer"></div>
          <button class="btn sm" data-action="v3-refresh">↻ 刷新</button>
        </div>
        <div class="card-sub">共 ${all.length} 个 v3 任务${state.v3Error ? ` · <span style="color:var(--red)">${esc(state.v3Error)}</span>` : ""} · 数据源：agent-v3 :8092（Router/Worker/任务树/Inbox/验收/直连）</div>
      </div>
      ${state.v3DirectReply ? `<div class="card" style="padding:11px 14px"><div class="card-sub">直连会话最近回复</div><pre class="mono" style="white-space:pre-wrap;margin:6px 0 0">${esc(state.v3DirectReply)}</pre></div>` : ""}
      <div class="section-gap">${cards || '<div class="empty">暂无匹配的 v3 任务：在 IM/WebUI 里 @数字员工 发送消息，或用 /demo 触发。</div>'}</div>
      <section class="card section-gap">
        <div class="card-head"><div><div class="card-title">v3 审计事件</div><div class="card-sub">最近 40 条：绑定/路由、分发、Inbox、验收、权限、取消、直连、经验采集</div></div></div>
        <div class="table-wrap"><table class="data">
          <thead><tr><th>时间</th><th>动作</th><th>任务</th><th>操作者</th><th>详情</th></tr></thead>
          <tbody>${auditRows || '<tr><td colspan="5" class="cell-sub">暂无事件</td></tr>'}</tbody>
        </table></div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // System
  // ---------------------------------------------------------------------------
  function renderSystem() {
    const svc = services();
    const svcHtml = svc
      .map((s) => {
        const ok = s.health && s.health.ok;
        return `<div class="service-item">
          <span class="dot ${ok ? "dot-ok" : "dot-bad"}"></span>
          <div style="flex:1;min-width:0"><div class="service-name">${esc(s.name)}</div><div class="service-role">${esc(s.role || "")}</div><div class="mono" style="margin-top:3px">${esc(s.url || "")}${s.health && s.health.status ? ` · HTTP ${s.health.status}` : ""}${s.health && s.health.error ? ` · ${esc(s.health.error)}` : ""}</div></div>
          <span class="pill ${ok ? "green" : "red"}">${ok ? "正常" : "异常"}</span>
        </div>`;
      })
      .join("");
    const base = `${location.protocol}//${location.hostname}`;
    return `
      <div class="grid-2">
        <section class="card">
          <div class="card-head"><div><div class="card-title">Super Agent 服务健康</div><div class="card-sub">Admin Console 通过 HTTP 探测各服务 /health</div></div><button class="btn sm" data-action="refresh">刷新</button></div>
          <div class="service-grid">${svcHtml || '<div class="empty">暂无服务</div>'}</div>
        </section>
        <section class="card">
          <div class="card-head"><div><div class="card-title">入口与工具</div><div class="card-sub">Admin Console 独立部署；日常聊天在 Mattermost；飞书/H5 为外部/移动入口</div></div></div>
          <div class="system-links">
            <a class="system-link" href="${base}:8081/" target="_blank" rel="noopener"><div><div class="cell-main">IM WebUI</div><div class="cell-sub">${base}:8081</div></div><span>↗</span></a>
            <a class="system-link" href="${base}:8065/" target="_blank" rel="noopener"><div><div class="cell-main">Mattermost</div><div class="cell-sub">${base}:8065</div></div><span>↗</span></a>
            <a class="system-link" href="${base}:8090/h5" target="_blank" rel="noopener"><div><div class="cell-main">H5 任务中心</div><div class="cell-sub">${base}:8090/h5</div></div><span>↗</span></a>
            <a class="system-link" href="${base}:8084/health" target="_blank" rel="noopener"><div><div class="cell-main">Artifact Service</div><div class="cell-sub">${base}:8084</div></div><span>↗</span></a>
          </div>
          <div class="note-box" style="margin-top:14px;margin-bottom:0"><strong>部署说明：</strong>Admin Console 是独立 Web 管理后台（默认 :8088），负责组织/团队/成员/数字员工/配置/审计；Mattermost System Console 只保留插件必要配置；Mattermost 插件 RHS 只承载任务/审批/交付。可在服务端通过 <code>ADMIN_CONSOLE_TOKEN</code> 启用管理员令牌保护（浏览器会提示输入）。</div>
        </section>
      </div>
      <section class="card section-gap">
        <div class="card-head"><div><div class="card-title">运行环境</div><div class="card-sub">2.0 设计：Organization 事实组织；Mattermost Team 映射为协作 Team；一个数字员工一个账号</div></div><span class="pill blue">Admin Console v${esc(overview().version || "2.0")}</span></div>
        <div class="table-wrap"><table class="data"><tbody>
          <tr><td style="width:180px" class="cell-sub">Admin Console 后端</td><td><span class="mono">${esc(location.origin)}</span></td></tr>
          <tr><td class="cell-sub">组织</td><td>${esc(organization().name || "—")} <span class="mono">(${esc(organization().id || "—")})</span></td></tr>
          <tr><td class="cell-sub">成员 / 团队 / 部门</td><td>${members().length} 成员 · ${teams().length} 协作团队 · ${departments().length} 部门</td></tr>
          <tr><td class="cell-sub">项目 / 频道绑定</td><td>${projects().length} 项目 · ${channelBindings().length} 频道绑定</td></tr>
          <tr><td class="cell-sub">数据源</td><td>im-service（组织/成员/团队）+ agent-orchestrator（Agents/任务）+ 各服务健康探针</td></tr>
        </tbody></table></div>
      </section>`;
  }

  // ---------------------------------------------------------------------------
  // Page input binding
  // ---------------------------------------------------------------------------
  function bindPageInputs() {
    const membersSearch = $("members-search");
    if (membersSearch) {
      const update = () => {
        state.membersFilter.q = membersSearch.value;
        state.membersFilter.dept = $("members-dept").value;
        state.membersFilter.kind = $("members-kind").value;
        state.membersFilter.status = $("members-status").value;
        const tbody = $("members-tbody");
        if (tbody) tbody.innerHTML = memberRowsHtml();
      };
      membersSearch.oninput = update;
      ["members-dept", "members-kind", "members-status"].forEach((id) => {
        const el = $(id);
        if (el) el.onchange = update;
      });
    }
    const teamsSearch = $("teams-search");
    if (teamsSearch) {
      const update = () => {
        state.teamsFilter.q = teamsSearch.value;
        state.teamsFilter.kind = $("teams-kind").value;
        state.teamsFilter.status = $("teams-status").value;
        const cards = $("teams-cards");
        if (cards) cards.innerHTML = teamCardsHtml();
      };
      teamsSearch.oninput = update;
      ["teams-kind", "teams-status"].forEach((id) => {
        const el = $(id);
        if (el) el.onchange = update;
      });
    }
    const projectsSearch = $("projects-search");
    if (projectsSearch) {
      const update = () => {
        state.projectsFilter.q = projectsSearch.value;
        state.projectsFilter.status = $("projects-status").value;
        const tbody = $("projects-tbody");
        if (tbody) tbody.innerHTML = projectRowsHtml();
      };
      projectsSearch.oninput = update;
      const statusSel = $("projects-status");
      if (statusSel) statusSel.onchange = update;
    }
    const v3Search = $("v3-search");
    if (v3Search) {
      const apply = () => {
        state.v3Filter.q = v3Search.value;
        state.v3Filter.state = ($("v3-state") || {}).value || "";
        renderCurrent();
      };
      v3Search.oninput = () => { state.v3Filter.q = v3Search.value; };
      v3Search.onchange = apply;
      v3Search.onkeydown = (e) => { if (e.key === "Enter") { e.preventDefault(); apply(); } };
      const sel = $("v3-state");
      if (sel) sel.onchange = apply;
    }
    const expSearchInput = $("exp-search-input");
    if (expSearchInput) {
      expSearchInput.oninput = () => {
        state.experienceSearch.q = expSearchInput.value;
      };
      expSearchInput.onkeydown = (e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          runExperienceSearch();
        }
      };
    }
    const expQ = $("exp-q");
    if (expQ) {
      const update = () => {
        state.experienceFilter.q = expQ.value;
        state.experienceFilter.status = $("exp-status").value;
        state.experienceFilter.kind = $("exp-kind").value;
        const tbody = $("exp-tbody");
        if (tbody) tbody.innerHTML = experienceRowsHtml();
      };
      expQ.oninput = update;
      ["exp-status", "exp-kind"].forEach((id) => {
        const el = $(id);
        if (el) el.onchange = update;
      });
    }
    const auditSearch = $("audit-search");
    if (auditSearch) {
      const update = () => {
        state.auditFilter.q = auditSearch.value;
        state.auditFilter.action = $("audit-action").value;
        state.auditFilter.target_type = $("audit-target").value;
        const tbody = $("audit-tbody");
        if (tbody) tbody.innerHTML = auditRowsHtml();
      };
      auditSearch.oninput = update;
      ["audit-action", "audit-target"].forEach((id) => {
        const el = $(id);
        if (el) el.onchange = update;
      });
    }
    const tasksSearch = $("tasks-search");
    if (tasksSearch) {
      const update = () => {
        state.tasksFilter.q = tasksSearch.value;
        state.tasksFilter.state = $("tasks-state").value;
        const tbody = $("tasks-tbody");
        if (tbody) tbody.innerHTML = taskRowsHtml();
      };
      tasksSearch.oninput = update;
      const sel = $("tasks-state");
      if (sel) sel.onchange = update;
    }
  }

  // ---------------------------------------------------------------------------
  // Modal helpers
  // ---------------------------------------------------------------------------
  function closeModal() {
    state.modal = null;
    state.modalBusy = false;
    $("modal-root").innerHTML = "";
  }

  function openModal(opts) {
    state.modal = opts;
    state.modalBusy = false;
    $("modal-root").innerHTML = `<div class="modal-backdrop" id="modal-backdrop">
      <div class="modal ${opts.size === "lg" ? "lg" : ""}" role="dialog" aria-modal="true" aria-labelledby="modal-title">
        <div class="modal-head">
          <div><div class="modal-title" id="modal-title">${esc(opts.title)}</div>${opts.sub ? `<div class="modal-sub">${esc(opts.sub)}</div>` : ""}</div>
          <button class="icon-btn" type="button" id="modal-close" aria-label="关闭">✕</button>
        </div>
        <form id="modal-form" autocomplete="off">
          <div class="modal-body">${opts.body || ""}</div>
          <div class="modal-foot">
            <button class="btn" type="button" id="modal-cancel">${opts.hideSubmit ? "关闭" : "取消"}</button>
            <button class="btn primary" type="submit" id="modal-submit"${opts.hideSubmit ? " hidden" : ""}>${esc(opts.submitLabel || "保存")}</button>
          </div>
        </form>
      </div>
    </div>`;
    $("modal-close").onclick = closeModal;
    $("modal-cancel").onclick = closeModal;
    $("modal-backdrop").onclick = (e) => {
      if (e.target === $("modal-backdrop")) closeModal();
    };
    const form = $("modal-form");
    form.onsubmit = async (e) => {
      e.preventDefault();
      if (state.modalBusy) return;
      state.modalBusy = true;
      const btn = $("modal-submit");
      if (btn) btn.disabled = true;
      try {
        const keepOpen = await opts.onSubmit(form);
        if (!keepOpen) closeModal();
      } catch (err) {
        toast(err.message, "error");
      } finally {
        state.modalBusy = false;
        if (btn) btn.disabled = false;
      }
    };
    if (opts.afterOpen) opts.afterOpen(form);
    requestAnimationFrame(() => {
      const first = form.querySelector("input:not([type=hidden]),select,textarea");
      if (first) first.focus();
    });
  }

  function formObject(form) {
    const fd = new FormData(form);
    const out = {};
    for (const [k, v] of fd.entries()) {
      if (k.endsWith("[]")) {
        const key = k.slice(0, -2);
        (out[key] = out[key] || []).push(v);
      } else out[k] = typeof v === "string" ? v : v;
    }
    return out;
  }
  function formVal(form, name) {
    const el = form.querySelector(`[name="${name}"]`);
    return el ? el.value : "";
  }
  function checkedMemberIds(form) {
    return Array.from(form.querySelectorAll('input[name="member_ids"]:checked')).map((el) => el.value);
  }
  function deptOptions(selected, includeEmpty) {
    return `${includeEmpty ? '<option value="">不指定部门（按岗位推导）</option>' : ""}${departments()
      .map((d) => `<option value="${esc(d.id)}"${selected === d.id ? " selected" : ""}>${esc(d.name)}</option>`)
      .join("")}`;
  }
  function managerOptions(selected, excludeId) {
    return `<option value="">无直属上级</option>${members()
      .filter((m) => m.id !== excludeId)
      .map((m) => `<option value="${esc(m.id)}"${selected === m.id ? " selected" : ""}>${esc(m.name)}（${isDigital(m) ? "数字员工" : "人类成员"}${m.title ? " · " + m.title : ""}）</option>`)
      .join("")}`;
  }
  function bindingOptions(selected) {
    const seen = new Set();
    let opts = `<option value="">跟随默认执行后端${overview().default_agent ? `（${esc(String(overview().default_agent).replace(/^acp:/, ""))}）` : ""}</option>`;
    for (const a of agents()) {
      const id = String(a.agent || a.id || "").replace(/^acp:/, "");
      if (!id || seen.has(id)) continue;
      seen.add(id);
      opts += `<option value="${esc(id)}"${selected === id ? " selected" : ""}>${esc(a.name || id)}${a.health && a.health.ok === false ? "（离线）" : ""}</option>`;
    }
    return opts;
  }
  function memberCheckList(selectedIds) {
    const sel = new Set(selectedIds || []);
    if (!members().length) return '<div class="empty">暂无成员</div>';
    return members()
      .map(
        (m) => `<label class="check-item"><input type="checkbox" name="member_ids" value="${esc(m.id)}"${sel.has(m.id) ? " checked" : ""} />${avatar(m, "sm")}<span>${esc(m.name)}</span>${memberBadge(m)}</label>`
      )
      .join("");
  }

  // ---------------------------------------------------------------------------
  // Actions
  // ---------------------------------------------------------------------------
  function openDeptModal(dept) {
    const isEdit = Boolean(dept);
    const others = departments().filter((d) => !dept || d.id !== dept.id);
    openModal({
      title: isEdit ? `编辑部门 · ${dept.name}` : "新增部门",
      sub: "部门是事实组织内的常设职能结构；有成员或子部门时不可删除",
      submitLabel: isEdit ? "保存修改" : "创建部门",
      body: `<div class="field"><label>部门名称</label><input class="input" name="name" maxlength="60" required value="${esc(isEdit ? dept.name : "")}" placeholder="如：体验设计部" /></div>
        <div class="field"><label>上级部门</label><select class="input" name="parent_id"><option value="">无上级部门</option>${others.map((d) => `<option value="${esc(d.id)}"${isEdit && dept.parent_id === d.id ? " selected" : ""}>${esc(d.name)}</option>`).join("")}</select></div>
        <div class="field"><label>部门说明</label><input class="input" name="description" maxlength="300" value="${esc(isEdit ? dept.description || "" : "")}" placeholder="部门职责（可选）" /></div>`,
      onSubmit: async (form) => {
        const payload = formObject(form);
        await api(isEdit ? `/api/departments/${encodeURIComponent(dept.id)}` : "/api/departments", {
          method: isEdit ? "PATCH" : "POST",
          body: JSON.stringify(payload),
        });
        await loadOverview(true);
        toast(isEdit ? "已保存部门" : "已创建部门", "success");
      },
    });
  }

  function openTeamModal(team) {
    const isEdit = Boolean(team);
    const t = team || { kind: "temporary", status: "active", member_ids: [] };
    openModal({
      title: isEdit ? `编辑协作团队 · ${t.name}` : "新建协作团队",
      sub: "Team 是项目/临时协作队伍，可跨部门、可归档；可绑定 Mattermost Team（外部 Team ID）",
      size: "lg",
      submitLabel: isEdit ? "保存修改" : "创建团队",
      body: `<div class="form-grid">
          <div class="field"><label>团队名称</label><input class="input" name="name" maxlength="80" required value="${esc(t.name || "")}" placeholder="如：双十一大促临时项目组" /></div>
          <div class="field"><label>Mattermost Team ID（可选）</label><input class="input" name="external_team_id" maxlength="120" value="${esc(t.external_team_id || "")}" placeholder="绑定 Mattermost Team 的 external id" /></div>
          <div class="field"><label>团队类型</label><select class="input" name="kind">${["temporary", "project", "squad"].map((k) => `<option value="${k}"${t.kind === k ? " selected" : ""}>${esc(teamKindLabel(k))}</option>`).join("")}</select></div>
          <div class="field"><label>状态</label><select class="input" name="status"><option value="active"${t.status !== "archived" ? " selected" : ""}>启用</option><option value="archived"${t.status === "archived" ? " selected" : ""}>已归档</option></select></div>
          <div class="field full"><label>团队目标 / 说明</label><textarea class="input" name="purpose" maxlength="500" rows="2" placeholder="这个协作团队为什么成立、要完成什么">${esc(t.purpose || "")}</textarea></div>
        </div>
        <div class="field"><label>团队成员（可跨部门；人类成员 + 数字员工）</label><div class="check-list">${memberCheckList(t.member_ids || [])}</div></div>`,
      onSubmit: async (form) => {
        const payload = formObject(form);
        payload.member_ids = checkedMemberIds(form);
        await api(isEdit ? `/api/teams/${encodeURIComponent(t.id)}` : "/api/teams", {
          method: isEdit ? "PATCH" : "POST",
          body: JSON.stringify(payload),
        });
        await loadOverview(true);
        toast(isEdit ? "已保存协作团队" : "已创建协作团队", "success");
      },
    });
  }

  function openProjectModal(project) {
    const isEdit = Boolean(project);
    const p = project || { name: "", description: "", repo_path: "", default_branch: "main", owner_department_id: "", team_id: "", status: "active" };
    openModal({
      title: isEdit ? `编辑项目 · ${p.name}` : "新建项目",
      sub: "项目 = 仓库 / 分支 / 负责部门 / 协作团队；后续任务 worktree 与产物归属该项目",
      size: "lg",
      submitLabel: isEdit ? "保存修改" : "创建项目",
      body: `<div class="form-grid">
          <div class="field"><label>项目名称</label><input class="input" name="name" maxlength="80" required value="${esc(p.name)}" placeholder="如：Super Agent 2.0" /></div>
          <div class="field"><label>默认分支</label><input class="input" name="default_branch" maxlength="120" value="${esc(p.default_branch || "main")}" placeholder="main" /></div>
          <div class="field full"><label>仓库路径 / Git URL</label><input class="input" name="repo_path" maxlength="500" value="${esc(p.repo_path)}" placeholder="如：C:/Users/woshi/RustroverProjects/super-agent-parctices 或 git@github.com:org/repo.git" /></div>
          <div class="field"><label>负责部门</label><select class="input" name="owner_department_id"><option value="">不指定部门</option>${departments().map((d) => `<option value="${esc(d.id)}"${p.owner_department_id === d.id ? " selected" : ""}>${esc(d.name)}</option>`).join("")}</select></div>
          <div class="field"><label>协作团队（可选）</label><select class="input" name="team_id"><option value="">不关联协作团队</option>${teams().map((t) => `<option value="${esc(t.id)}"${p.team_id === t.id ? " selected" : ""}>${esc(t.name)}</option>`).join("")}</select></div>
          <div class="field"><label>状态</label><select class="input" name="status"><option value="active"${p.status !== "archived" ? " selected" : ""}>启用中</option><option value="archived"${p.status === "archived" ? " selected" : ""}>已归档</option></select></div>
          <div class="field full"><label>项目说明</label><textarea class="input" name="description" maxlength="500" rows="2" placeholder="项目目标、范围与交付内容">${esc(p.description)}</textarea></div>
        </div>`,
      onSubmit: async (form) => {
        const payload = formObject(form);
        await api(isEdit ? `/api/projects/${encodeURIComponent(p.id)}` : "/api/projects", {
          method: isEdit ? "PATCH" : "POST",
          body: JSON.stringify(payload),
        });
        await loadOverview(true);
        toast(isEdit ? "已保存项目" : "已创建项目", "success");
      },
    });
  }

  async function toggleProject(id) {
    const p = projects().find((x) => x.id === id);
    if (!p) return;
    const next = p.status === "archived" ? "active" : "archived";
    try {
      await api(`/api/projects/${encodeURIComponent(id)}`, { method: "PATCH", body: JSON.stringify({ status: next }) });
      await loadOverview(true);
      toast(`项目 ${p.name} 已${next === "archived" ? "归档" : "恢复"}`, "success");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function deleteProject(id) {
    const p = projects().find((x) => x.id === id);
    if (!p) return;
    const n = bindingsForProject(id).length;
    if (!window.confirm(`确定删除项目「${p.name}」吗？${n ? `将同时解除 ${n} 个频道绑定。` : ""}`)) return;
    try {
      await api(`/api/projects/${encodeURIComponent(id)}`, { method: "DELETE" });
      await loadOverview(true);
      toast(`已删除项目 ${p.name}`, "success");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  function openBindingModal(binding) {
    const isEdit = Boolean(binding);
    const list = projects();
    if (!list.length) {
      toast("请先创建项目，再绑定频道", "error");
      return;
    }
    const b = binding || { project_id: list[0].id, provider: "mattermost", external_channel_id: "", external_thread_id: "", external_team_id: "", label: "", team_id: "" };
    const providers = ["mattermost", "feishu", "slack", "teams", "wecom", "dingtalk"];
    openModal({
      title: isEdit ? "编辑频道绑定" : "绑定 IM 频道到项目",
      sub: "一个平台频道/话题只能绑定一个项目；线程（thread）可选，用于把话题精确绑定到项目",
      size: "lg",
      submitLabel: isEdit ? "保存修改" : "创建绑定",
      body: `<div class="form-grid">
          <div class="field"><label>绑定项目</label><select class="input" name="project_id">${list.map((p) => `<option value="${esc(p.id)}"${b.project_id === p.id ? " selected" : ""}>${esc(p.name)}</option>`).join("")}</select></div>
          <div class="field"><label>IM 平台</label><select class="input" name="provider">${providers.map((v) => `<option value="${v}"${b.provider === v ? " selected" : ""}>${esc(providerLabel(v))}</option>`).join("")}</select></div>
          <div class="field"><label>频道 ID（Channel ID / chat_id）</label><input class="input" name="external_channel_id" maxlength="160" required value="${esc(b.external_channel_id)}" placeholder="如 Mattermost channel id / 飞书 chat_id" /></div>
          <div class="field"><label>话题 / 线程 ID（可选）</label><input class="input" name="external_thread_id" maxlength="160" value="${esc(b.external_thread_id)}" placeholder="不填表示整个频道绑定项目" /></div>
          <div class="field"><label>频道显示名（可选）</label><input class="input" name="label" maxlength="160" value="${esc(b.label)}" placeholder="如：#super-agent-dev" /></div>
          <div class="field"><label>外部 Team / Space ID（可选）</label><input class="input" name="external_team_id" maxlength="160" value="${esc(b.external_team_id)}" placeholder="如 Mattermost Team ID" /></div>
          <div class="field full"><label>协作团队（可选，默认继承项目团队）</label><select class="input" name="team_id"><option value="">继承项目团队</option>${teams().map((t) => `<option value="${esc(t.id)}"${b.team_id === t.id ? " selected" : ""}>${esc(t.name)}</option>`).join("")}</select></div>
        </div>`,
      onSubmit: async (form) => {
        const payload = formObject(form);
        await api(isEdit ? `/api/channel-bindings/${encodeURIComponent(b.id)}` : "/api/channel-bindings", {
          method: isEdit ? "PATCH" : "POST",
          body: JSON.stringify(payload),
        });
        await loadOverview(true);
        toast(isEdit ? "已保存频道绑定" : "已绑定频道到项目", "success");
      },
    });
  }

  async function deleteBinding(id) {
    const b = channelBindings().find((x) => x.id === id);
    if (!b) return;
    if (!window.confirm(`确定解除频道「${b.label || b.external_channel_id}」与项目「${projectName(b.project_id)}」的绑定吗？`)) return;
    try {
      await api(`/api/channel-bindings/${encodeURIComponent(id)}`, { method: "DELETE" });
      await loadOverview(true);
      toast("已解除频道绑定", "success");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  function openIdentityModal(member) {
    if (!member) return;
    const list = identitiesFor(member.id);
    const digital = isDigital(member);
    const providers = [
      ["mattermost", "Mattermost（独立 Bot 账号）"],
      ["feishu", "飞书（独立 Bot/App 身份）"],
      ["slack", "Slack"],
      ["teams", "Microsoft Teams"],
      ["wecom", "企业微信"],
      ["dingtalk", "钉钉"],
    ];
    const used = new Set(list.map((i) => i.provider));
    const available = providers.filter(([value]) => !used.has(value));
    const rows = list.length
      ? `<div class="table-wrap"><table class="data">
          <thead><tr><th>平台</th><th>账号 ID</th><th>显示名</th><th>类型</th><th>状态</th><th style="text-align:right">操作</th></tr></thead>
          <tbody>${list
            .map(
              (i) => `<tr>
              <td><span class="cell-main">${esc(providerLabel(i.provider))}</span></td>
              <td><span class="mono">${esc(i.external_account_id)}</span></td>
              <td>${esc(i.display_name || "—")}</td>
              <td><span class="badge ${i.account_type === "bot" ? "digital" : "human"}">${i.account_type === "bot" ? "Bot 账号" : "用户账号"}</span></td>
              <td>${i.status === "disabled" ? '<span class="pill gray">已停用</span>' : '<span class="pill green">启用</span>'}</td>
              <td><div class="row-actions">
                <button class="btn sm" type="button" data-action="toggle-identity" data-id="${esc(i.id)}">${i.status === "disabled" ? "启用" : "停用"}</button>
                <button class="btn sm danger" type="button" data-action="delete-identity" data-id="${esc(i.id)}">解除</button>
              </div></td>
            </tr>`
            )
            .join("")}</tbody></table></div>`
      : '<div class="empty"><strong>还没有 IM 账号映射</strong>数字员工必须拥有自己的独立 Bot 账号，禁止多个数字员工共用一个 bot 再靠卡片文字伪装身份。</div>';
    const addBox = available.length
      ? `<div class="identity-add-box">
          <div class="identity-add-title">添加账号映射</div>
          <div class="form-grid">
            <div class="field"><label>IM 平台</label><select class="input" name="provider">${available.map(([v, l]) => `<option value="${v}">${esc(l)}</option>`).join("")}</select></div>
            <div class="field"><label>账号类型</label><select class="input" name="account_type"><option value="bot"${digital ? " selected" : ""}>Bot 账号（数字员工）</option><option value="user"${!digital ? " selected" : ""}>用户账号（人类成员）</option></select></div>
            <div class="field"><label>平台账号 ID（Bot user id / username / open_id）</label><input class="input" name="external_account_id" maxlength="120" required placeholder="如：mmbot_xxx / ou_xxx" /></div>
            <div class="field"><label>显示名 / 频道内称呼（可选）</label><input class="input" name="display_name" maxlength="120" placeholder="如：@视觉设计员" /></div>
          </div>
          <div class="field" style="margin-bottom:0"><div class="hint">每个成员在每个 IM 平台只能有一个账号映射；数字员工默认使用独立 Bot 账号。</div></div>
        </div>`
      : '<div class="note-box" style="margin-top:12px;margin-bottom:0">该成员已映射全部支持的 IM 平台；如需切换平台账号，先解除旧映射或编辑原账号。</div>';
    openModal({
      kind: "identities",
      memberId: member.id,
      title: `IM 账号 · ${member.name}`,
      sub: "一个数字员工，一个账号：每人在每个 IM 平台拥有独立 Bot/用户账号，与组织身份 Member.id 一对一映射",
      size: "lg",
      submitLabel: available.length ? "添加账号映射" : "",
      hideSubmit: !available.length,
      body: `<div class="note-box"><strong>组织身份：</strong>${esc(member.name)} <span class="mono">(${esc(member.id)})</span> · ${digital ? "数字员工（Digital Employee）" : "人类成员"} · ${esc(member.title || "未设岗位")}。停用账号不会删除历史消息与审计记录。</div>
        ${rows}
        ${addBox}`,
      onSubmit: async (form) => {
        const payload = formObject(form);
        payload.member_id = member.id;
        payload.account_type = payload.account_type || (digital ? "bot" : "user");
        await api("/api/identities", { method: "POST", body: JSON.stringify(payload) });
        await loadOverview(true);
        toast(`已为 ${member.name} 添加 ${providerLabel(payload.provider)} 账号映射`, "success");
        openIdentityModal(memberById(member.id) || member);
        return true;
      },
    });
  }

  async function toggleIdentity(identityId) {
    const ident = identities().find((i) => i.id === identityId);
    if (!ident) return;
    const next = ident.status === "disabled" ? "active" : "disabled";
    try {
      await api(`/api/identities/${encodeURIComponent(identityId)}`, { method: "PATCH", body: JSON.stringify({ status: next }) });
      await loadOverview(true);
      toast(`${providerLabel(ident.provider)} 账号已${next === "disabled" ? "停用" : "启用"}`, "success");
      refreshIdentityModal(ident.member_id);
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function deleteIdentity(identityId) {
    const ident = identities().find((i) => i.id === identityId);
    if (!ident) return;
    if (!window.confirm(`确定解除 ${providerLabel(ident.provider)} 账号「${ident.display_name || ident.external_account_id}」的映射吗？`)) return;
    try {
      await api(`/api/identities/${encodeURIComponent(identityId)}`, { method: "DELETE" });
      await loadOverview(true);
      toast("已解除账号映射", "success");
      refreshIdentityModal(ident.member_id);
    } catch (err) {
      toast(err.message, "error");
    }
  }

  function refreshIdentityModal(memberId) {
    if (state.modal && state.modal.kind === "identities" && state.modal.memberId === memberId) {
      const member = memberById(memberId);
      if (member) openIdentityModal(member);
      else closeModal();
    }
  }

  function openMemberModal(member) {
    const isEdit = Boolean(member);
    const m = member || { kind: "human", status: "active", title: "", department_id: "", manager_id: "", employee_no: "", acp_agent: "", instructions: "" };
    const digital = isDigital(m);
    openModal({
      title: isEdit ? `编辑成员 · ${m.name}` : "添加成员 / 数字员工",
      sub: "人类成员与数字员工都是组织成员；数字员工额外绑定 ACP 执行后端与 persona（一个数字员工一个 IM 账号）",
      size: "lg",
      submitLabel: isEdit ? "保存修改" : "添加",
      body: `<input type="hidden" name="kind" value="${esc(m.kind)}" />
        <div class="form-grid">
          <div class="field"><label>成员类型</label><select class="input" id="member-kind-select" name="kind_select"${isEdit ? " disabled" : ""}>
            <option value="human"${!digital ? " selected" : ""}>人类成员</option>
            <option value="agent"${digital ? " selected" : ""}>数字员工（Digital Employee）</option>
          </select></div>
          <div class="field"><label>姓名 / 数字员工名字（IM @ 使用）</label><input class="input" name="name" maxlength="24" required value="${esc(m.name || "")}" placeholder="如：林晓 / 视觉设计员" /></div>
          <div class="field"><label>岗位 / 职责</label><input class="input" name="title" maxlength="80" value="${esc(m.title || "")}" placeholder="如：产品经理 / 视觉设计数字员工" /></div>
          <div class="field"><label>所属部门</label><select class="input" name="department_id">${deptOptions(m.department_id || "", true)}</select></div>
          <div class="field"><label>直属上级</label><select class="input" name="manager_id">${managerOptions(m.manager_id || "", isEdit ? m.id : null)}</select></div>
          <div class="field"><label>工号</label><input class="input" name="employee_no" maxlength="40" value="${esc(m.employee_no || "")}" placeholder="如：H004 / D002" /></div>
          <div class="field"><label>状态</label><select class="input" name="status"><option value="active"${m.status !== "disabled" ? " selected" : ""}>在职 / 启用</option><option value="disabled"${m.status === "disabled" ? " selected" : ""}>停用</option></select></div>
          <div class="field" id="field-binding"><label>ACP 执行后端（仅数字员工）</label><select class="input" name="acp_agent">${bindingOptions(m.acp_agent || "")}</select></div>
          <div class="field full" id="field-instructions"><label>人设 / 职责说明（仅数字员工，注入 Planner/Worker prompt）</label><textarea class="input" name="instructions" rows="3" maxlength="8000" placeholder="例如：你是一名严谨的视觉设计数字员工，先给方案再给依据…">${esc(m.instructions || "")}</textarea></div>
        </div>`,
      afterOpen: (form) => {
        const kindSel = form.querySelector("#member-kind-select");
        const syncKind = () => {
          const isDet = kindSel && kindSel.value === "agent";
          const fb = form.querySelector("#field-binding");
          const fi = form.querySelector("#field-instructions");
          if (fb) fb.style.display = isDet ? "" : "none";
          if (fi) fi.style.display = isDet ? "" : "none";
          if (!isEdit) {
            const hidden = form.querySelector('input[name="kind"]');
            if (hidden) hidden.value = kindSel.value;
            const deptSel = form.querySelector('select[name="department_id"]');
            if (deptSel && !deptSel.value) {
              deptSel.value = isDet ? "dept_digital" : "dept_engineering";
              if (!deptSel.value && deptSel.options.length) deptSel.selectedIndex = 0;
            }
          }
        };
        if (kindSel && !isEdit) kindSel.onchange = syncKind;
        syncKind();
      },
      onSubmit: async (form) => {
        const payload = formObject(form);
        const kind = isEdit ? m.kind : formVal(form, "kind_select") || "human";
        delete payload.kind_select;
        payload.kind = kind;
        payload.department_id = payload.department_id || "";
        payload.manager_id = payload.manager_id || "";
        payload.employee_no = (payload.employee_no || "").trim();
        if (kind === "agent") {
          payload.acp_agent = payload.acp_agent || "";
          payload.instructions = payload.instructions || "";
        } else {
          delete payload.acp_agent;
          delete payload.instructions;
        }
        if (!isEdit) delete payload.status;
        let path;
        let method = isEdit ? "PATCH" : "POST";
        if (isEdit) path = `/api/members/${encodeURIComponent(m.id)}`;
        else path = kind === "agent" ? "/api/members/digital" : "/api/members/human";
        await api(path, { method, body: JSON.stringify(payload) });
        await loadOverview(true);
        toast(isEdit ? `已保存 ${payload.name}` : `已添加${kind === "agent" ? "数字员工" : "成员"} ${payload.name}`, "success");
      },
    });
  }

  async function toggleMember(member) {
    if (!member) return;
    const next = member.status === "disabled" ? "active" : "disabled";
    if (next === "disabled" && !window.confirm(`确定停用 ${member.name} 吗？停用后该成员无法发送消息，也不会被 @ 触发。`)) return;
    try {
      await api(`/api/members/${encodeURIComponent(member.id)}`, { method: "PATCH", body: JSON.stringify({ status: next }) });
      await loadOverview(true);
      toast(`${member.name} 已${next === "disabled" ? "停用" : "启用"}`, "success");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function deleteDept(id) {
    const d = departments().find((x) => x.id === id);
    if (!d || !window.confirm(`确定删除部门「${d.name}」吗？有成员或子部门时无法删除。`)) return;
    try {
      await api(`/api/departments/${encodeURIComponent(id)}`, { method: "DELETE" });
      await loadOverview(true);
      toast(`已删除部门 ${d.name}`, "success");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function toggleTeam(id) {
    const t = teams().find((x) => x.id === id);
    if (!t) return;
    const next = t.status === "archived" ? "active" : "archived";
    try {
      await api(`/api/teams/${encodeURIComponent(id)}`, { method: "PATCH", body: JSON.stringify({ status: next }) });
      await loadOverview(true);
      toast(`协作团队 ${t.name} 已${next === "archived" ? "归档" : "恢复"}`, "success");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function deleteTeam(id) {
    const t = teams().find((x) => x.id === id);
    if (!t || !window.confirm(`确定删除协作团队「${t.name}」吗？`)) return;
    try {
      await api(`/api/teams/${encodeURIComponent(id)}`, { method: "DELETE" });
      await loadOverview(true);
      toast(`已删除协作团队 ${t.name}`, "success");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  // ---------------------------------------------------------------------------
  // Global events / routing
  // ---------------------------------------------------------------------------
  document.addEventListener("click", async (event) => {
    const target = event.target.closest && event.target.closest("[data-action]");
    if (!target) return;
    const action = target.getAttribute("data-action");
    const id = target.getAttribute("data-id");
    if (action === "refresh-experience") {
      loadExperience(true).then(() => {
        if (state.page === "experience") renderCurrent();
        toast("经验库已刷新", "success");
      });
    }
    else if (action === "view-experience") openExperienceDetail(id);
    else if (action === "publish-experience") updateExperienceStatus(id, "published");
    else if (action === "archive-experience") updateExperienceStatus(id, "archived");
    else if (action === "rate-experience") rateExperience(id, Number(target.getAttribute("data-rating") || 0));
    else if (action === "exp-search") runExperienceSearch();
    else if (action === "add-member") { event.preventDefault(); openMemberModal(null); }
    else if (action === "edit-member") openMemberModal(memberById(id));
    else if (action === "toggle-member") toggleMember(memberById(id));
    else if (action === "identities") openIdentityModal(memberById(id));
    else if (action === "toggle-identity") toggleIdentity(id);
    else if (action === "delete-identity") deleteIdentity(id);
    else if (action === "add-dept") openDeptModal(null);
    else if (action === "edit-dept") openDeptModal(departments().find((d) => d.id === id));
    else if (action === "delete-dept") deleteDept(id);
    else if (action === "add-project") openProjectModal(null);
    else if (action === "edit-project") openProjectModal(projects().find((p) => p.id === id));
    else if (action === "toggle-project") toggleProject(id);
    else if (action === "delete-project") deleteProject(id);
    else if (action === "add-binding") openBindingModal(null);
    else if (action === "edit-binding") openBindingModal(channelBindings().find((b) => b.id === id));
    else if (action === "delete-binding") deleteBinding(id);
    else if (action === "add-team") openTeamModal(null);
    else if (action === "edit-team") openTeamModal(teams().find((t) => t.id === id));
    else if (action === "toggle-team") toggleTeam(id);
    else if (action === "delete-team") deleteTeam(id);
    else if (action === "refresh") loadOverview(false);
    else if (action === "refresh-audit") loadAudit(true).then(() => { if (state.page === "audit") renderCurrent(); toast("审计日志已刷新", "success"); });
    else if (action === "reload") loadOverview(false);
    else if (action === "refresh-tasks") {
      try { await loadTasks(true); if (state.page === "tasks") renderCurrent(); toast("任务列表已刷新", "success"); } catch (err) { toast(err.message, "error"); }
    }
    else if (action === "v3-refresh") {
      try { await loadV3(true); renderCurrent(); toast("v3 任务已刷新", "success"); } catch (err) { toast(err.message, "error"); }
    }
    else if (action === "v3-accept") v3Action(id, "acceptance", { action: "accept", actor: "admin" });
    else if (action === "v3-reject") {
      const reason = window.prompt("驳回原因（会写入任务 Inbox 触发返工）：", "请补充更具体的结论与风险说明");
      if (reason && reason.trim()) v3Action(id, "acceptance", { action: "reject", reason: reason.trim(), actor: "admin" });
    }
    else if (action === "v3-cancel") {
      if (window.confirm("确定取消这个 v3 任务吗？在途 Worker 结果会被忽略。")) v3Action(id, "control", { action: "cancel" });
    }
    else if (action === "v3-retry") v3Action(id, "control", { action: "retry" });
    else if (action === "v3-approve") v3Action(id, "permission", { decision: "approve" });
    else if (action === "v3-deny") {
      const detail = window.prompt("拒绝说明（可选）：", "高风险操作");
      if (detail !== null) v3Action(id, "permission", { decision: "deny", detail });
    }
    else if (action === "v3-message") {
      const text = window.prompt("追加到该任务 Inbox 的消息（进度/修改要求/回答）：", "");
      if (text && text.trim()) v3Action(id, "messages", { text: text.trim(), message_id: "admin_" + Date.now() });
    }
    else if (action === "v3-direct") {
      const message = window.prompt("直连该任务的持久 ACP 会话（可选直连 lane，不经过 Router/Inbox）：", "");
      if (message && message.trim()) v3Direct(id, message.trim());
    }
  });

  document.addEventListener("submit", async (event) => {
    if (event.target.id !== "org-form") return;
    event.preventDefault();
    const form = event.target;
    const name = formVal(form, "name").trim();
    const description = formVal(form, "description").trim();
    if (!name) { toast("请填写组织名称", "error"); return; }
    try {
      await api("/api/organization", { method: "PATCH", body: JSON.stringify({ name, description }) });
      await loadOverview(true);
      toast("已保存组织信息", "success");
    } catch (err) {
      toast(err.message, "error");
    }
  });

  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      if (state.modal) closeModal();
      document.body.classList.remove("sidebar-open");
    }
  });

  function currentRoute() {
    const raw = (location.hash || "#/overview").replace(/^#\/?/, "").split("?")[0];
    return PAGES[raw] ? raw : "overview";
  }

  function handleRoute() {
    state.page = currentRoute();
    document.body.classList.remove("sidebar-open");
    if (!state.overview) return;
    updateChrome();
    renderCurrent();
    if (state.page === "tasks" && state.tasks) renderCurrent();
    if (state.page === "v3") loadV3(false).then(() => { if (state.page === "v3") renderCurrent(); });
  }

  async function v3Action(id, endpoint, body) {
    try {
      const r = await api(`/api/v3/tasks/${encodeURIComponent(id)}/${endpoint}`, { method: "POST", body: JSON.stringify(body) });
      toast(r.reply || r.message || "操作成功", "success");
      await loadV3(true);
      renderCurrent();
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function v3Direct(id, message) {
    try {
      const r = await api(`/api/v3/tasks/${encodeURIComponent(id)}/direct`, { method: "POST", body: JSON.stringify({ message }) });
      state.v3DirectReply = `[${id}] ${r.reply || ""}`;
      toast("直连会话已回复", "success");
      await loadV3(true);
      renderCurrent();
    } catch (err) {
      toast(err.message, "error");
    }
  }

  function bindChrome() {
    $("btn-refresh").onclick = async () => {
      await loadOverview(true);
      if (state.page === "tasks") await loadTasks(true);
      if (state.page === "v3") await loadV3(true);
      if (state.page === "audit") await loadAudit(true);
      if (state.page === "experience") await loadExperience(true);
      renderCurrent();
      toast("已刷新", "success");
    };
    $("btn-theme").onclick = () => {
      const cur = document.documentElement.getAttribute("data-theme") === "dark" ? "light" : "dark";
      document.documentElement.setAttribute("data-theme", cur);
      localStorage.setItem("sa_admin_theme", cur);
    };
    $("btn-sidebar").onclick = () => document.body.classList.toggle("sidebar-open");
    window.addEventListener("hashchange", handleRoute);
    const savedTheme = localStorage.getItem("sa_admin_theme");
    if (savedTheme === "dark" || savedTheme === "light") document.documentElement.setAttribute("data-theme", savedTheme);
  }

  function boot() {
    bindChrome();
    state.page = currentRoute();
    loadOverview(false);
    setInterval(() => {
      if (document.hidden || state.modal) return;
      if (["overview", "tasks", "agents", "system"].includes(state.page)) loadOverview(true);
      if (state.page === "v3") loadV3(true).then(() => { if (state.page === "v3") renderCurrent(); });
    }, 15000);
    setInterval(() => {
      if (document.hidden || state.modal) return;
      if (state.page === "v3") loadV3(true).then(() => { if (state.page === "v3") renderCurrent(); });
    }, 2500);
  }

  boot();
})();
