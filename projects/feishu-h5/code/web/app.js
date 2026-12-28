/* Super Agent Feishu H5 task center — dependency-free vanilla JS SPA. */
(function () {
  'use strict';

  const API = '/api/h5';
  const params = new URLSearchParams(window.location.search);
  const TOKEN = params.get('token') || '';
  const CHAT_ID = params.get('chat_id') || '';

  const state = {
    tab: 'tasks',
    scope: CHAT_ID ? 'chat' : 'all',
    roots: [],
    selectedRootId: null,
    rootDetail: null,
    rootDetailSig: '',
    selectedNodeKey: null,
    deliverables: [],
    selectedDelivId: null,
    delivDetail: null,
    delivSig: '',
    kindFilter: 'all',
    search: '',
    error: '',
    actionMsg: null,
    busyAction: '',
    artifactTexts: {},
    lastUpdated: '',
    loading: true,
    rendererStatus: '',
    openDetails: {},
  };
  let lastHtml = '';
  let rendererFrame = null;

  const ROOT_STATE = {
    queued: ['排队中', '#64748b'],
    running: ['执行中', '#d97706'],
    verifying: ['待验收', '#7c3aed'],
    closed: ['已完成', '#16a34a'],
    failed: ['失败', '#dc2626'],
    cancelled: ['已取消', '#64748b'],
  };
  const NODE_STATUS = {
    pending: ['待执行', '#94a3b8'],
    blocked: ['阻塞', '#94a3b8'],
    ready: ['就绪', '#2563eb'],
    running: ['执行中', '#d97706'],
    done: ['完成', '#16a34a'],
    failed: ['失败', '#dc2626'],
    cancelled: ['已取消', '#64748b'],
  };
  const KIND_COLORS = {
    mindmap: '#0ea5e9', report: '#6366f1', code: '#0f766e', presentation: '#d97706',
    spreadsheet: '#16a34a', image: '#db2777', archive: '#64748b', pdf: '#dc2626',
    json: '#7c3aed', generic: '#64748b',
  };
  const KIND_LABELS = {
    mindmap: '思维导图', report: '调研/文档', code: '代码/项目', presentation: '演示文稿',
    spreadsheet: '表格', image: '图片', archive: '压缩包', pdf: 'PDF', json: 'JSON', generic: '文件',
  };

  function esc(v) {
    return String(v == null ? '' : v)
      .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;').replace(/'/g, '&#39;');
  }
  function attr(v) { return esc(v); }
  function truncate(s, n) {
    s = String(s == null ? '' : s);
    return s.length > n ? s.slice(0, Math.max(0, n - 1)) + '…' : s;
  }
  function fmtTime(iso) {
    if (!iso) return '';
    const d = new Date(iso);
    if (isNaN(d.getTime())) return String(iso);
    const p = function (x) { return String(x).padStart(2, '0'); };
    return p(d.getHours()) + ':' + p(d.getMinutes()) + ':' + p(d.getSeconds());
  }
  function fmtDate(iso) {
    if (!iso) return '';
    const d = new Date(iso);
    if (isNaN(d.getTime())) return String(iso);
    return (d.getMonth() + 1) + '/' + d.getDate() + ' ' + fmtTime(iso).slice(0, 5);
  }
  function fmtDuration(ms) {
    const n = Number(ms);
    if (!isFinite(n) || n <= 0) return '';
    if (n < 1000) return Math.round(n) + 'ms';
    const s = n / 1000;
    if (s < 60) return s.toFixed(1) + 's';
    const m = Math.floor(s / 60);
    return m + 'm ' + Math.round(s - m * 60) + 's';
  }
  function fmtBytes(n) {
    const v = Number(n);
    if (!isFinite(v) || v < 0 || n === null || n === undefined) return '';
    if (v < 1024) return v + ' B';
    if (v < 1024 * 1024) return (v / 1024).toFixed(1) + ' KB';
    return (v / 1024 / 1024).toFixed(1) + ' MB';
  }
  function statusStyle(color, alpha) {
    return 'border-color:' + color + '66;background:' + color + (alpha || '1f') + ';color:var(--text);';
  }
  function pill(label, color, alpha) {
    return '<span class="pill" style="' + statusStyle(color, alpha) + '"><i class="dot" style="background:' + color + '"></i>' + esc(label) + '</span>';
  }
  function rootPill(stateName) {
    const meta = ROOT_STATE[stateName] || [stateName || '未知', '#64748b'];
    return pill(meta[0], meta[1]);
  }
  function nodePill(status) {
    const meta = NODE_STATUS[status] || [status || '未知', '#64748b'];
    return pill(meta[0], meta[1]);
  }
  function kindBadge(kind, label) {
    const color = KIND_COLORS[kind] || '#64748b';
    return '<span class="kind-badge" style="border-color:' + color + '55;background:' + color + '18;color:' + color + '">' + esc(label || KIND_LABELS[kind] || kind) + '</span>';
  }
  function originChatId(origin) {
    if (!origin) return '';
    return origin.chat_id || origin.channel_id || '';
  }
  function originLabel(origin) {
    if (!origin) return '';
    if (origin.kind === 'dm') return origin.human_name ? '私聊 · ' + origin.human_name : '私聊';
    return (origin.channel_name || '飞书群聊') + (origin.human_name ? ' · ' + origin.human_name : '');
  }
  function withToken(url) {
    if (!TOKEN) return url;
    return url + (url.indexOf('?') >= 0 ? '&' : '?') + 'token=' + encodeURIComponent(TOKEN);
  }
  function artifactHref(id) { return withToken(API + '/artifacts/' + encodeURIComponent(id) + '/download'); }
  function zipHref(rootId) { return withToken(API + '/deliverables/' + encodeURIComponent(rootId) + '/bundle.zip'); }
  function rendererHref(type, version) {
    return withToken(API + '/renderers/' + encodeURIComponent(type) + '/' + encodeURIComponent(version) + '/bundle.html');
  }

  async function api(path, opts) {
    opts = opts || {};
    const headers = Object.assign({'X-Panel-Token': TOKEN, 'X-Requested-With': 'XMLHttpRequest'}, opts.headers || {});
    if (opts.body && !headers['Content-Type']) headers['Content-Type'] = 'application/json';
    const res = await fetch(API + path, Object.assign({}, opts, {headers: headers, credentials: 'same-origin'}));
    const text = await res.text();
    let data = {};
    if (text) {
      try { data = JSON.parse(text); } catch (e) { data = {error: text}; }
    }
    if (!res.ok) {
      const err = new Error(data.error || data.message || ('HTTP ' + res.status));
      err.status = res.status;
      throw err;
    }
    return data;
  }
  async function apiText(path) {
    const res = await fetch(API + path, {headers: {'X-Panel-Token': TOKEN}, credentials: 'same-origin'});
    if (!res.ok) throw new Error('HTTP ' + res.status);
    return res.text();
  }

  // ---------------- markdown-lite (safe: escape first) ----------------
  function inlineMd(s) {
    let out = esc(s);
    out = out.replace(/`([^`]+)`/g, '<code>$1</code>');
    out = out.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
    out = out.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>');
    return out;
  }
  function renderMarkdownLite(md) {
    const lines = String(md || '').replace(/\r\n/g, '\n').split('\n');
    const out = [];
    let inCode = false, codeBuf = [], inList = false;
    function closeList() { if (inList) { out.push('</ul>'); inList = false; } }
    lines.forEach(function (line) {
      if (/^```/.test(line.trim())) {
        if (inCode) { out.push('<pre><code>' + esc(codeBuf.join('\n')) + '</code></pre>'); codeBuf = []; inCode = false; }
        else { closeList(); inCode = true; }
        return;
      }
      if (inCode) { codeBuf.push(line); return; }
      const t = line.trim();
      if (!t) { closeList(); return; }
      const h = /^(#{1,3})\s+(.*)$/.exec(t);
      if (h) { closeList(); const tag = 'h' + h[1].length; out.push('<' + tag + '>' + inlineMd(h[2]) + '</' + tag + '>'); return; }
      const b = /^[-*]\s+(.*)$/.exec(t);
      if (b) {
        if (!inList) { out.push('<ul>'); inList = true; }
        out.push('<li>' + inlineMd(b[1]) + '</li>'); return;
      }
      closeList(); out.push('<p>' + inlineMd(t) + '</p>');
    });
    if (inCode) out.push('<pre><code>' + esc(codeBuf.join('\n')) + '</code></pre>');
    closeList();
    return out.join('');
  }

  // ---------------- DAG layout -> SVG ----------------
  function computeDag(nodes) {
    const list = Array.isArray(nodes) ? nodes : [];
    const byKey = new Map();
    list.forEach(function (n, i) { byKey.set(n.key || String(i), n); });
    const levels = new Map();
    function levelOf(key, stack) {
      if (levels.has(key)) return levels.get(key);
      const n = byKey.get(key);
      if (!n) return 0;
      if (stack.indexOf(key) >= 0) return 0;
      let lv = 0;
      (n.deps || []).forEach(function (d) {
        if (byKey.has(d)) lv = Math.max(lv, levelOf(d, stack.concat([key])) + 1);
      });
      levels.set(key, lv);
      return lv;
    }
    const keys = Array.from(byKey.keys());
    keys.forEach(function (k) { levelOf(k, []); });
    const groups = [];
    keys.forEach(function (k) {
      const lv = levels.get(k) || 0;
      if (!groups[lv]) groups[lv] = [];
      groups[lv].push(byKey.get(k));
    });
    const W = 124, H = 46, HGAP = 12, VGAP = 30, PAD = 12;
    let maxCols = 1;
    groups.forEach(function (g) { if (g && g.length > maxCols) maxCols = g.length; });
    const width = Math.max(320, PAD * 2 + maxCols * W + (maxCols - 1) * HGAP);
    const items = [], pos = new Map();
    groups.forEach(function (g, li) {
      const row = g || [];
      const offset = (maxCols - row.length) * (W + HGAP) / 2;
      row.forEach(function (n, idx) {
        const p = {node: n, x: PAD + offset + idx * (W + HGAP), y: PAD + li * (H + VGAP), w: W, h: H};
        pos.set(n.key, p);
        items.push(p);
      });
    });
    const height = PAD * 2 + Math.max(1, groups.length) * H + Math.max(0, groups.length - 1) * VGAP;
    const edges = [];
    items.forEach(function (item) {
      (item.node.deps || []).forEach(function (dep) {
        if (pos.has(dep)) edges.push({from: pos.get(dep), to: item, done: pos.get(dep).node.status === 'done'});
      });
    });
    return {width: width, height: height, items: items, edges: edges};
  }

  function dagSvg(nodes, selectedKey) {
    const list = Array.isArray(nodes) ? nodes : [];
    if (!list.length) return '<div class="muted small">暂无节点</div>';
    const dag = computeDag(list);
    let s = '<div class="dag-wrap"><svg width="' + dag.width + '" height="' + dag.height + '" viewBox="0 0 ' + dag.width + ' ' + dag.height + '" role="img" aria-label="任务 DAG">';
    s += '<defs><marker id="h5-arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M0 0 L10 5 L0 10 z" fill="rgba(100,116,139,.7)"/></marker></defs>';
    dag.edges.forEach(function (e) {
      const x1 = e.from.x + e.from.w / 2, y1 = e.from.y + e.from.h, x2 = e.to.x + e.to.w / 2, y2 = e.to.y;
      const mid = (y1 + y2) / 2;
      s += '<path d="M' + x1 + ' ' + y1 + ' C' + x1 + ' ' + mid + ',' + x2 + ' ' + mid + ',' + x2 + ' ' + y2 + '" fill="none" stroke="' + (e.done ? 'rgba(22,163,74,.65)' : 'rgba(100,116,139,.45)') + '" stroke-width="1.5" marker-end="url(#h5-arrow)"/>';
    });
    dag.items.forEach(function (it) {
      const n = it.node;
      const meta = NODE_STATUS[n.status] || NODE_STATUS.pending;
      const color = meta[1];
      const selected = n.key === selectedKey;
      const fill = n.status === 'done' ? 'rgba(22,163,74,.12)'
        : n.status === 'running' ? 'rgba(217,119,6,.16)'
          : n.status === 'failed' ? 'rgba(220,38,38,.14)' : 'rgba(100,116,139,.10)';
      s += '<g class="dag-node" data-node-key="' + attr(n.key) + '" transform="translate(' + it.x + ',' + it.y + ')">';
      s += '<title>' + esc((n.title || n.key) + ' · ' + meta[0]) + '</title>';
      s += '<rect width="' + it.w + '" height="' + it.h + '" rx="9" fill="' + fill + '" stroke="' + (selected ? '#2563eb' : color + '99') + '" stroke-width="' + (selected ? 2 : 1.2) + '"/>';
      s += '<circle cx="13" cy="15" r="3.6" fill="' + color + '"/>';
      s += '<text x="21" y="19" font-size="11" font-weight="600" fill="currentColor">' + esc(truncate(n.title || n.key, 12)) + '</text>';
      s += '<text x="13" y="35" font-size="10" fill="currentColor" opacity="' + (n.status === 'pending' ? 0.55 : 0.8) + '">' + esc(truncate(meta[0] + (n.attempt ? ' · #' + n.attempt : ''), 15)) + '</text>';
      s += '</g>';
    });
    s += '</svg></div>';
    return s;
  }

  // ---------------- reusable HTML fragments ----------------
  function checksHtml(checks) {
    checks = checks || [];
    if (!checks.length) return '';
    const passed = checks.filter(function (c) { return c.passed; }).length;
    return '<div class="section"><div class="section-title">Checks (' + passed + '/' + checks.length + ')</div>' +
      checks.map(function (c) {
        return '<div class="check-row"><span class="' + (c.passed ? 'check-ok' : 'check-fail') + '">' + (c.passed ? '✓' : '✗') + '</span><div><div>' + esc(c.name || 'check') + '</div>' +
          (c.detail ? '<div class="muted tiny">' + esc(c.detail) + '</div>' : '') + '</div></div>';
      }).join('') + '</div>';
  }
  function artifactsHtml(list, compact) {
    list = list || [];
    if (!list.length) return '<div class="muted small">暂无产物</div>';
    return '<div>' + list.map(function (a) {
      if (!a.id) return '';
      const meta = [fmtBytes(a.size_bytes), a.digest ? String(a.digest).slice(0, 10) : ''].filter(Boolean).join(' · ');
      return '<div class="artifact-row"><div style="min-width:0"><div class="ellipsis" title="' + attr(a.name) + '">' + esc(a.name || a.id) + '</div>' +
        (compact ? '' : '<div class="muted tiny">' + esc(meta) + '</div>') + '</div>' +
        '<a class="link small" href="' + attr(artifactHref(a.id)) + '" download="' + attr(a.name || '') + '">下载</a></div>';
    }).join('') + '</div>';
  }
  function traceHtml(trace) {
    trace = trace || [];
    if (!trace.length) return '<div class="muted small">暂无工具调用记录</div>';
    return '<ol class="trace">' + trace.map(function (t) {
      const ok = t.ok !== false && t.status !== 'failed' && t.status !== 'error';
      const dur = fmtDuration(t.duration_ms);
      return '<li class="' + (ok ? '' : 'fail') + '"><div class="row"><span class="pill" style="' + statusStyle(ok ? '#16a34a' : '#dc2626', '14') + '">' + esc(t.tool || 'tool') + '</span>' +
        (dur ? '<span class="muted tiny">' + esc(dur) + '</span>' : '') + '</div>' +
        '<div class="mono tiny" style="word-break:break-word">' + esc(t.summary || t.text || '') + '</div></li>';
    }).join('') + '</ol>';
  }
  function liveHtml(live, detKey) {
    if (!live) return '';
    const acp = live.acp || {};
    const events = Array.isArray(acp.events) && acp.events.length ? acp.events : (live.events || []);
    const running = live.status === 'running';
    const elapsed = running ? fmtDuration(live.elapsed_ms) : '';
    const meta = [
      live.phase || acp.status || '',
      live.agent ? 'acp:' + live.agent + (live.model ? ' · ' + live.model : '') : '',
      live.acp_session_id || acp.acp_session_id || '',
      live.tool_calls != null ? '工具 ' + live.tool_calls + ' 次' : '',
    ].filter(Boolean);
    let s = '<div class="live-box"><div class="row" style="font-weight:600">' +
      (running ? '<span class="spinner"></span>' : '') +
      '<span>' + esc(live.activity || acp.activity || (running ? '运行中' : live.status || '')) + '</span>' +
      (elapsed ? '<span class="muted tiny">' + esc(elapsed) + '</span>' : '') + '</div>';
    if (meta.length) s += '<div class="muted tiny" style="margin-top:2px">' + esc(meta.join(' · ')) + '</div>';
    if (live.summary && (running || !/^历史记录/.test(live.summary))) s += '<div class="small" style="margin-top:4px">' + esc(live.summary) + '</div>';
    if (events.length && running) {
      s += '<details class="det" data-det="live-' + attr(detKey || live.id || 'live') + '"><summary>实时事件 (' + events.length + ')</summary>' + events.slice(-12).map(function (ev) {
        return '<div class="event-row"><span class="muted mono">' + esc(fmtTime(ev.at)) + '</span><span class="' + (ev.kind === 'tool_call' || ev.kind === 'tool_result' ? 'mono' : '') + '">' + esc(ev.text || ev.kind || '') + '</span></div>';
      }).join('') + '</details>';
    }
    return s + '</div>';
  }

  function deliveryCard(root, onActions) {
    const bundle = root.bundle || {};
    const checks = bundle.checks || [];
    const artifacts = bundle.artifacts || [];
    const summary = bundle.summary || '';
    const pending = root.acceptance_state === 'pending';
    const failed = root.state === 'failed';
    if (!summary && !checks.length && !artifacts.length && !pending && !failed && !artifacts.length) return '';
    let buttons = '';
    if (pending || failed) {
      buttons = '<div class="row" style="margin-top:9px">' +
        (pending ? '<button class="btn btn-primary" data-action="accept" data-root="' + attr(root.id) + '"' + (state.busyAction ? ' disabled' : '') + '>' + (state.busyAction === 'accept' ? '提交中…' : '接受') + '</button>' : '') +
        (pending ? '<button class="btn btn-danger" data-action="reject" data-root="' + attr(root.id) + '"' + (state.busyAction ? ' disabled' : '') + '>' + (state.busyAction === 'reject' ? '提交中…' : '驳回') + '</button>' : '') +
        (failed ? '<button class="btn btn-primary" data-action="retry" data-root="' + attr(root.id) + '"' + (state.busyAction ? ' disabled' : '') + '>' + (state.busyAction === 'retry' ? '提交中…' : '重试') + '</button>' : '') +
        '</div>';
    }
    return '<div class="card">' +
      '<div class="between"><div style="font-weight:700">交付汇总</div><span class="muted tiny">' + esc((root.acceptance || '') + ' · ' + (root.acceptance_state || '')) + '</span></div>' +
      (summary ? '<div class="small" style="margin-top:5px;white-space:pre-wrap;word-break:break-word">' + esc(summary) + '</div>' : '') +
      checksHtml(checks) +
      (artifacts.length ? '<div class="section"><div class="section-title">交付物 (' + artifacts.length + ')</div>' + artifactsHtml(artifacts) + '</div>' : '') +
      buttons +
      (state.actionMsg ? '<div class="' + (state.actionMsg.ok ? 'banner-ok' : 'banner-error') + '" style="margin:9px 0 0">' + esc(state.actionMsg.text) + '</div>' : '') +
      '</div>';
  }

  function taskDetailHtml(detail) {
    if (!detail) return '<div class="card"><div class="empty">从左侧选择一个任务查看 DAG 与交付详情</div></div>';
    const root = detail.root || {};
    const nodes = root.nodes || [];
    const origin = detail.origin || {};
    const selected = state.selectedNodeKey && nodes.some(function (n) { return n.key === state.selectedNodeKey; })
      ? state.selectedNodeKey
      : ((nodes.find(function (n) { return n.status === 'running'; }) || nodes.find(function (n) { return n.status === 'failed'; }) || nodes[0] || {}).key);
    const node = nodes.find(function (n) { return n.key === selected; }) || null;
    const prog = computeProgress(root);
    const meta = [root.requester_name ? '发起人 ' + root.requester_name : '', root.ticket_code, root.max_parallel ? '并行 ' + root.max_parallel : '', fmtDuration(root.duration_ms || root.elapsed_ms)].filter(Boolean);
    const bundle = root.bundle || {};
    let html = '<div class="card">' +
      '<div class="between" style="align-items:flex-start"><div style="min-width:0"><div style="font-weight:700;font-size:16px;word-break:break-word">' + esc(root.title || '任务') + '</div>' +
      '<div class="muted tiny" style="margin-top:3px">' + esc(meta.join(' · ')) + '</div></div>' + rootPill(root.state) + '</div>' +
      (root.request_text ? '<div class="muted small" style="margin-top:6px;white-space:pre-wrap">' + esc(root.request_text) + '</div>' : '') +
      '<div class="progress"><i style="width:' + prog.pct + '%"></i></div>' +
      '<div class="between"><span class="muted tiny">' + prog.done + '/' + prog.total + ' 节点完成' + (root.running_nodes ? ' · 运行中 ' + root.running_nodes : '') + (root.failed_nodes ? ' · 失败 ' + root.failed_nodes : '') + '</span>' +
      '<span class="muted tiny mono">' + esc(root.id || '') + '</span></div>' +
      '<div class="row" style="justify-content:space-between;margin-top:5px"><span class="muted tiny">' + esc(originLabel(origin)) + '</span></div>' +
      '</div>';
    html += deliveryCard({id: root.id, state: root.state, acceptance: root.acceptance, acceptance_state: root.acceptance_state, bundle: bundle}, true);
    html += '<div class="card"><div class="section-title">DAG 执行图（点击节点查看详情）</div>' + dagSvg(nodes, selected) + '</div>';
    if (node) {
      const result = node.result || {};
      const output = result.output || {};
      const live = node.live || null;
      const thoughtText = (live && live.acp && live.acp.thought_text) || output.thought_text || (live && live.thought_text) || '';
      const trace = (Array.isArray(result.trace) && result.trace.length) ? result.trace : ((live && live.acp && Array.isArray(live.acp.tool_steps)) ? live.acp.tool_steps : []);
      const toolCount = output.tool_calls != null ? output.tool_calls : (live && live.tool_calls != null ? live.tool_calls : trace.length);
      const nd = [];
      if (node.ticket_code) nd.push(node.ticket_code);
      if (node.attempt) nd.push('attempt ' + node.attempt);
      const dur = fmtDuration(node.duration_ms || node.elapsed_ms || (live && live.elapsed_ms));
      if (dur) nd.push(dur);
      if (node.deps && node.deps.length) nd.push('依赖 ' + node.deps.join(', '));
      html += '<div class="card">' +
        '<div class="between"><div style="min-width:0"><div style="font-weight:700">' + esc(node.title || node.key) + '</div><div class="muted tiny">' + esc(node.key + (nd.length ? ' · ' + nd.join(' · ') : '')) + '</div></div>' + nodePill(node.status) + '</div>' +
        liveHtml(live, 'live-' + node.key) +
        (thoughtText ? '<details class="det thought-det" data-det="thought-' + attr(node.key) + '"><summary>模型思考过程 (' + thoughtText.length + ' 字)</summary><pre class="pre thought-pre">' + esc(thoughtText) + '</pre></details>' : '') +
        (node.last_error ? '<div class="banner-error" style="margin-top:8px">' + esc(node.last_error) + '</div>' : '') +
        (node.instruction ? '<details class="det" data-det="instr-' + attr(node.key) + '"><summary>节点指令</summary><pre class="pre">' + esc(node.instruction) + '</pre></details>' : '') +
        (result.summary ? '<div class="section"><div class="section-title">结果摘要</div><div class="small" style="white-space:pre-wrap;word-break:break-word">' + esc(result.summary) + '</div></div>' : '') +
        checksHtml(result.checks) +
        (result.artifacts && result.artifacts.length ? '<div class="section"><div class="section-title">产物 (' + result.artifacts.length + ')</div>' + artifactsHtml(result.artifacts) + '</div>' : '') +
        '<div class="section"><div class="section-title">工具调用明细 (' + toolCount + ' 次)</div>' + traceHtml(trace) +
        ((output.executor || output.acp_session_id) ? '<div class="muted tiny" style="margin-top:5px">' + esc([output.executor ? 'executor: ' + output.executor : '', output.acp_session_id ? 'session: ' + output.acp_session_id : ''].filter(Boolean).join(' · ')) + '</div>' : '') +
        '</div></div>';
    }
    const events = (detail.history && detail.history.events) || [];
    if (events.length) {
      html += '<details class="card det" data-det="timeline-' + attr(root.id || '') + '"><summary>执行时间线 (' + events.length + ')</summary>' + events.map(function (ev) {
        const data = ev.data || {};
        const bits = [];
        if (data.node_key) bits.push(data.node_key);
        if (data.acceptance) bits.push(data.acceptance.policy + ' · ' + data.acceptance.state);
        if (data.execution_mode) bits.push('mode=' + data.execution_mode);
        return '<div class="event-row"><span class="muted mono">' + esc(fmtTime(ev.at)) + '</span><span>' + esc((ev.kind || '') + (bits.length ? ' · ' + bits.join(' · ') : '')) + '</span></div>';
      }).join('') + '</details>';
    }
    return html;
  }

  function computeProgress(root) {
    const total = Number(root.total_nodes);
    if (total > 0) {
      const done = Number(root.done_nodes || 0);
      return {total: total, done: done, pct: Math.max(0, Math.min(100, Math.round(done / total * 100)))};
    }
    const nodes = root.nodes || [];
    const done = nodes.filter(function (n) { return n.status === 'done'; }).length;
    return {total: nodes.length, done: done, pct: nodes.length ? Math.round(done / nodes.length * 100) : 0};
  }

  function deliverableDetailHtml(detail) {
    if (!detail) return '<div class="card"><div class="empty">从左侧选择一个交付物查看预览与下载</div></div>';
    const root = detail.root || {};
    const dl = detail.deliverable || {};
    const renderer = dl.renderer || {};
    const type = dl.type || 'generic';
    const artifacts = detail.artifacts || [];
    const dynamic = ['report', 'code', 'json', 'generic'].indexOf(type) < 0;
    let html = '<div class="card">' +
      '<div class="row" style="margin-bottom:3px">' + kindBadge(type, dl.kind_label) + (root.ticket_code ? '<span class="muted tiny">' + esc(root.ticket_code) + '</span>' : '') + rootPill(root.state) + '</div>' +
      '<div style="font-weight:700;font-size:16px;word-break:break-word">' + esc(root.title || dl.title || '交付物') + '</div>' +
      '<div class="muted tiny" style="margin-top:3px">' + esc([root.requester_name ? '发起人 ' + root.requester_name : '', fmtDate(root.created_at)].filter(Boolean).join(' · ')) + '</div>' +
      (root.summary ? '<div class="small" style="margin-top:7px;white-space:pre-wrap;word-break:break-word">' + esc(root.summary) + '</div>' : '') +
      '<div class="row" style="margin-top:10px">' +
      '<a class="btn btn-primary" href="' + attr(zipHref(root.id)) + '" download="' + attr((root.ticket_code || root.id) + '-bundle.zip') + '">下载全部 ZIP</a>' +
      artifacts.slice(0, 3).map(function (a) {
        return '<a class="btn" href="' + attr(artifactHref(a.id)) + '" download="' + attr(a.name || '') + '">下载 ' + esc(a.name || '文件') + '</a>';
      }).join('') + '</div>' + checksHtml(root.checks) + '</div>';

    html += '<div class="card"><div class="between"><div class="section-title" style="margin:0">交付物预览</div><span class="muted tiny">' +
      esc(renderer.status === 'builtin' ? '内置视图' : renderer.status === 'promoted' ? '内置动态渲染器' : renderer.status === 'experimental' ? '实验性动态渲染器' : renderer.status === 'generating' ? '正在生成渲染器…' : renderer.status === 'failed' ? '渲染器生成失败' : '通用文件视图') +
      '</span></div>';
    if (dynamic && renderer.status === 'generating') {
      html += '<div class="job-box"><div class="row"><span class="spinner"></span><strong>检测到新交付物类型「' + esc(dl.kind_label || type) + '」</strong></div><div style="margin-top:4px">Agent 正在生成解析/渲染器，完成后这里会自动切换为专用预览。</div></div>';
    } else if (dynamic && renderer.status === 'failed') {
      html += '<div class="banner-error" style="margin-top:8px">渲染器生成失败' + (renderer.job && renderer.job.error ? '：' + esc(renderer.job.error) : '') + '</div>';
    }
    if (dynamic && renderer.available && renderer.version) {
      html += '<iframe class="renderer-frame" data-renderer="1" data-type="' + attr(renderer.type) + '" data-version="' + attr(renderer.version) + '" sandbox="allow-scripts" src="' + attr(rendererHref(renderer.type, renderer.version)) + '" title="动态交付物渲染器"></iframe>' +
        '<div class="muted tiny" style="margin-top:5px">沙箱 iframe 渲染 · renderer ' + esc(renderer.type + '@' + renderer.version) + ' · sandbox=allow-scripts（无同源/无网络/无凭据）</div>';
    } else if (dynamic) {
      html += '<div class="muted small" style="margin-top:8px">该类型暂无专用渲染器，当前显示通用文件列表。</div>';
      html += '<div class="section">' + artifactsHtml(artifacts) + '</div>';
    } else {
      html += builtinPreviewHtml(detail);
    }
    html += '</div>';
    return html;
  }

  function builtinPreviewHtml(detail) {
    const dl = detail.deliverable || {};
    const type = dl.type || 'generic';
    const artifacts = detail.artifacts || [];
    const selectedId = state.selectedArtifactId && artifacts.some(function (a) { return a.id === state.selectedArtifactId; })
      ? state.selectedArtifactId : (dl.primary_artifact_id || (artifacts[0] && artifacts[0].id));
    const selected = artifacts.find(function (a) { return a.id === selectedId; }) || artifacts[0] || null;
    if (!artifacts.length) return '<div class="muted small" style="margin-top:8px">该任务没有产物文件</div>';
    const text = selected ? state.artifactTexts[selected.id] : null;
    let html = '';
    if (type === 'code') {
      html += '<div class="section-title" style="margin-top:8px">代码 / 文件 (' + artifacts.length + ')</div><div style="max-height:150px;overflow:auto;margin-bottom:7px">' +
        artifacts.map(function (a) {
          return '<button class="file-chip' + (selected && a.id === selected.id ? ' is-active' : '') + '" data-artifact-id="' + attr(a.id) + '">' + esc(a.name || a.id) + '</button>';
        }).join('') + '</div>';
      if (selected) html += '<div class="between"><span class="mono tiny muted ellipsis">' + esc(selected.name) + '</span><a class="link small" href="' + attr(artifactHref(selected.id)) + '" download="' + attr(selected.name || '') + '">下载此文件</a></div>';
      html += text == null ? '<div class="muted small">加载源码…</div>' : '<pre class="pre">' + esc(text.slice(0, 80000)) + '</pre>';
      if (detail.deployment) {
        html += '<div class="section"><div class="section-title">部署状态</div><div class="row"><span class="pill" style="' + statusStyle('#16a34a', '14') + '">' + esc(detail.deployment.status || 'unknown') + '</span>' +
          (detail.deployment.url ? '<a class="link small" href="' + attr(detail.deployment.url) + '" target="_blank" rel="noopener">' + esc(detail.deployment.url) + '</a>' : '') + '</div></div>';
      }
      return html;
    }
    if (type === 'report') {
      html += '<div class="section-title" style="margin-top:8px">报告预览</div>';
      if (text == null) return html + '<div class="muted small">加载内容…</div>';
      const isMd = selected && (/\.(md|markdown|rst|txt)$/i.test(selected.name || '') || /markdown/.test(selected.media_type || ''));
      return html + (isMd ? '<div class="md">' + renderMarkdownLite(text) + '</div>' : '<pre class="pre">' + esc(text.slice(0, 60000)) + '</pre>');
    }
    if (type === 'json') {
      return '<div class="section-title" style="margin-top:8px">JSON 数据</div>' + (text == null ? '<div class="muted small">加载内容…</div>' : '<pre class="pre">' + esc(text.slice(0, 80000)) + '</pre>');
    }
    if (type === 'image' && selected) {
      return '<div class="section" style="margin-top:8px"><img src="' + attr(artifactHref(selected.id)) + '" alt="' + attr(selected.name || 'image') + '" style="max-width:100%;border-radius:8px"/></div>';
    }
    return '<div class="section" style="margin-top:8px"><div class="muted small">该类型当前提供文件信息与下载。</div>' + artifactsHtml(artifacts) + '</div>';
  }

  function tasksHtml() {
    const visible = state.roots.filter(function (r) {
      if (state.scope === 'chat' && CHAT_ID && originChatId(r.origin) !== CHAT_ID) return false;
      return true;
    });
    let side = '';
    if (!visible.length) {
      side = '<div class="empty">' + (state.scope === 'chat'
        ? '当前飞书会话暂无任务。给机器人发一条需求即可开始。<div style="margin-top:10px"><button class="btn btn-primary" data-scope="all">查看全部 ' + state.roots.length + ' 个任务</button></div>'
        : '暂无任务。') + '</div>';
    } else {
      side = visible.map(function (r) {
        const prog = computeProgress(r);
        return '<button class="item' + (r.id === state.selectedRootId ? ' is-selected' : '') + '" data-root-id="' + attr(r.id) + '">' +
          '<div class="between"><span class="item-title ellipsis">' + esc(r.title || r.id) + '</span>' + rootPill(r.state) + '</div>' +
          '<div class="between" style="margin-top:2px"><span class="muted tiny ellipsis">' + esc([r.ticket_code, originLabel(r.origin) || r.requester_name].filter(Boolean).join(' · ')) + '</span><span class="muted tiny">' + prog.done + '/' + prog.total + '</span></div>' +
          (r.live_activity ? '<div class="tiny ellipsis" style="color:var(--amber)">● ' + esc(r.live_activity) + '</div>' : '') +
          '</button>';
      }).join('');
    }
    return '<div class="layout"><div class="side"><div class="panel side-panel">' + side + '</div></div><div class="main">' + taskDetailHtml(state.rootDetail) + '</div></div>';
  }

  function deliverablesHtml() {
    const visible = state.deliverables.filter(function (it) {
      if (state.scope === 'chat' && CHAT_ID && originChatId(it.origin) !== CHAT_ID) return false;
      if (state.kindFilter !== 'all' && it.kind !== state.kindFilter) return false;
      const q = state.search.trim().toLowerCase();
      if (q) {
        const hay = [it.title || '', it.ticket_code || '', (it.primary && it.primary.name) || '', it.kind_label || ''].join(' ').toLowerCase();
        if (hay.indexOf(q) < 0) return false;
      }
      return true;
    });
    const kinds = {};
    state.deliverables.forEach(function (it) { kinds[it.kind] = it.kind_label || it.kind; });
    let side = '';
    if (!visible.length) side = '<div class="empty">暂无交付物。</div>';
    else {
      side = visible.map(function (it) {
        const r = it.renderer || {};
        const st = r.status === 'generating' ? '生成渲染器中…' : r.status === 'experimental' ? '动态渲染' : (r.status === 'promoted' || r.status === 'builtin') ? '内置' : r.status === 'failed' ? '渲染器失败' : '';
        return '<button class="item' + (it.root_id === state.selectedDelivId ? ' is-selected' : '') + '" data-deliv-id="' + attr(it.root_id) + '">' +
          '<div class="between"><span class="row" style="min-width:0;gap:5px">' + kindBadge(it.kind, it.kind_label) + '<span class="item-title ellipsis">' + esc(it.title || it.root_id) + '</span></span>' + rootPill(it.state) + '</div>' +
          '<div class="between" style="margin-top:3px"><span class="muted tiny ellipsis">' + esc([it.ticket_code, originLabel(it.origin), (it.primary && it.primary.name) || ''].filter(Boolean).join(' · ')) + '</span>' +
          '<span class="muted tiny">' + (it.artifact_count || 0) + ' 个' + (st ? ' · ' + st : '') + '</span></div></button>';
      }).join('');
    }
    const kindChips = ['<button class="chip' + (state.kindFilter === 'all' ? ' is-active' : '') + '" data-kind="all">全部</button>']
      .concat(Object.keys(kinds).map(function (k) {
        return '<button class="chip' + (state.kindFilter === k ? ' is-active' : '') + '" data-kind="' + attr(k) + '">' + esc(kinds[k]) + '</button>';
      })).join('');
    return '<div class="row" style="margin-bottom:9px">' +
      '<input id="h5-search" class="search" style="flex:1 1 180px" type="search" placeholder="搜索标题 / 工单 / 文件名…" value="' + attr(state.search) + '">' +
      '</div><div class="chips" style="margin-bottom:10px">' + kindChips + '</div>' +
      '<div class="layout"><div class="side"><div class="panel side-panel">' + side + '</div></div><div class="main">' + deliverableDetailHtml(state.delivDetail) + '</div></div>';
  }

  function shellHtml() {
    const tabButtons = [['tasks', '任务'], ['deliverables', '交付物']].map(function (t) {
      return '<button class="tab' + (state.tab === t[0] ? ' is-active' : '') + '" data-tab="' + t[0] + '">' + t[1] + '</button>';
    }).join('');
    const counts = state.tab === 'tasks' ? state.roots.length + ' 个任务' : state.deliverables.length + ' 个交付物';
    return '<div class="shell">' +
      '<div class="topbar"><div class="brand"><div class="logo"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><circle cx="5" cy="12" r="2.4"/><circle cx="18" cy="6" r="2.4"/><circle cx="18" cy="18" r="2.4"/><path d="M7.2 11 15.8 7M7.2 13 15.8 17"/></svg></div>' +
      '<div><h1>Super Agent 任务中心</h1><div class="sub" id="h5-sub">' + (CHAT_ID ? '当前飞书会话' : '全部会话') + ' · 自动刷新 ' + (state.lastUpdated ? '· ' + esc(state.lastUpdated) : '') + ' · ' + counts + '</div></div></div>' +
      '<div class="top-actions"><div class="tabs">' + tabButtons + '</div><button class="btn" data-refresh="1">刷新</button></div></div>' +
      '<div class="row" style="justify-content:space-between;margin-bottom:10px">' +
      '<div class="tabs"><button class="tab' + (state.scope === 'chat' ? ' is-active' : '') + '" data-scope="chat"' + (CHAT_ID ? '' : ' disabled') + '>当前会话</button><button class="tab' + (state.scope === 'all' ? ' is-active' : '') + '" data-scope="all">全部</button></div>' +
      '<span class="muted tiny">' + (state.busyAction ? '提交操作中…' : '每 2 秒自动刷新') + '</span></div>' +
      (state.error ? '<div class="banner-error">' + esc(state.error) + '</div>' : '') +
      (state.tab === 'tasks' ? tasksHtml() : deliverablesHtml()) +
      '<div class="footer-note">Super Agent · Feishu H5 Task Center · 通过 Bridge Integration API 同源读取，不直接暴露内部服务</div>' +
      '</div>';
  }

  function sendRendererRender() {
    if (!rendererFrame || !rendererFrame.contentWindow) return;
    const detail = state.delivDetail;
    if (!detail) return;
    rendererFrame.contentWindow.postMessage({
      source: 'superagent-host',
      type: 'render',
      data: (detail.deliverable && detail.deliverable.data) || {},
      title: (detail.root && detail.root.title) || '',
    }, '*');
  }

  function setupRenderer() {
    const frame = document.querySelector('iframe[data-renderer]');
    rendererFrame = frame || null;
    if (!frame) return;
    const send = function () { sendRendererRender(); };
    frame.addEventListener('load', function () {
      setTimeout(send, 80);
      setTimeout(send, 500);
    });
  }

  window.addEventListener('message', function (ev) {
    if (!rendererFrame || ev.source !== rendererFrame.contentWindow) return;
    const msg = ev.data || {};
    if (msg.source !== 'superagent-renderer') return;
    if (msg.type === 'ready') {
      state.rendererStatus = 'rendering';
      sendRendererRender();
    } else if (msg.type === 'rendered') {
      state.rendererStatus = 'rendered';
    } else if (msg.type === 'error') {
      state.rendererStatus = 'error: ' + String(msg.message || 'renderer error');
    }
  });

  // Capture user toggles immediately (toggle does not bubble; use capture).
  document.addEventListener('toggle', function (ev) {
    const el = ev.target;
    if (el && el.matches && el.matches('details[data-det]')) {
      state.openDetails[el.getAttribute('data-det')] = el.open;
    }
  }, true);

  function render(force) {
    const html = shellHtml();
    if (!force && html === lastHtml) return;
    const sideScroll = document.querySelector('.side-panel') ? document.querySelector('.side-panel').scrollTop : 0;
    const winScroll = window.scrollY;
    // Preserve <details> open state across polling re-renders (otherwise the
    // triangle sections auto-collapse every time live data changes). The state
    // lives in state.openDetails so it also survives tab/node switches.
    document.querySelectorAll('details[data-det]').forEach(function (el) {
      state.openDetails[el.getAttribute('data-det')] = el.open;
    });
    document.getElementById('app').innerHTML = html;
    lastHtml = html;
    document.querySelectorAll('details[data-det]').forEach(function (el) {
      el.open = !!state.openDetails[el.getAttribute('data-det')];
    });
    if (sideScroll) {
      const sp = document.querySelector('.side-panel');
      if (sp) sp.scrollTop = sideScroll;
    }
    if (winScroll) window.scrollTo(0, winScroll);
    setupRenderer();
  }

  async function refresh(force) {
    try {
      if (state.tab === 'tasks') {
        const data = await api('/tasks');
        state.roots = data.roots || [];
        const visible = state.roots.filter(function (r) {
          return !(state.scope === 'chat' && CHAT_ID && originChatId(r.origin) !== CHAT_ID);
        });
        if (!state.selectedRootId || !visible.some(function (r) { return r.id === state.selectedRootId; })) {
          state.selectedRootId = visible.length ? visible[0].id : null;
          state.selectedNodeKey = null;
          state.rootDetail = null;
          state.rootDetailSig = '';
        }
        if (state.selectedRootId) {
          const detail = await api('/tasks/' + encodeURIComponent(state.selectedRootId));
          const sig = JSON.stringify(detail);
          if (sig !== state.rootDetailSig || force) {
            state.rootDetailSig = sig;
            state.rootDetail = detail;
          }
        } else {
          state.rootDetail = null;
          state.rootDetailSig = '';
        }
      } else {
        const data = await api('/deliverables');
        state.deliverables = data.deliverables || [];
        const visible = state.deliverables.filter(function (it) {
          if (state.scope === 'chat' && CHAT_ID && originChatId(it.origin) !== CHAT_ID) return false;
          if (state.kindFilter !== 'all' && it.kind !== state.kindFilter) return false;
          const q = state.search.trim().toLowerCase();
          if (q) {
            const hay = [it.title || '', it.ticket_code || '', (it.primary && it.primary.name) || '', it.kind_label || ''].join(' ').toLowerCase();
            if (hay.indexOf(q) < 0) return false;
          }
          return true;
        });
        if (!state.selectedDelivId || !visible.some(function (it) { return it.root_id === state.selectedDelivId; })) {
          state.selectedDelivId = visible.length ? visible[0].root_id : null;
          state.delivDetail = null;
          state.delivSig = '';
        }
        if (state.selectedDelivId) {
          const detail = await api('/deliverables/' + encodeURIComponent(state.selectedDelivId));
          const dl = detail.deliverable || {};
          const type = dl.type || 'generic';
          const arts = detail.artifacts || [];
          // fetch preview text for built-in text-like types
          if (['report', 'code', 'json', 'generic'].indexOf(type) >= 0 && arts.length) {
            let targetId = dl.primary_artifact_id || (type === 'code' && state.selectedArtifactId) || (arts[0] && arts[0].id);
            if (type === 'code' && state.selectedArtifactId && arts.some(function (a) { return a.id === state.selectedArtifactId; })) targetId = state.selectedArtifactId;
            if (targetId && state.artifactTexts[targetId] === undefined) {
              try { state.artifactTexts[targetId] = await apiText('/artifacts/' + encodeURIComponent(targetId) + '/download'); }
              catch (e) { state.artifactTexts[targetId] = null; }
            }
          }
          const sig = JSON.stringify(detail) + '|' + (state.selectedArtifactId || '') + '|' + Object.keys(state.artifactTexts).length;
          if (sig !== state.delivSig || force) {
            state.delivSig = sig;
            state.delivDetail = detail;
          }
        } else {
          state.delivDetail = null;
          state.delivSig = '';
        }
      }
      state.error = '';
    } catch (e) {
      state.error = String(e.message || e);
      if (e.status === 401) state.error = '面板 token 无效或缺失，请从飞书任务卡片重新打开任务面板。';
    }
    state.loading = false;
    state.lastUpdated = new Date().toLocaleTimeString();
    render(force);
  }

  document.addEventListener('click', function (ev) {
    const target = ev.target.closest ? ev.target.closest('[data-tab],[data-scope],[data-root-id],[data-node-key],[data-deliv-id],[data-kind],[data-action],[data-refresh],[data-artifact-id]') : null;
    if (!target) return;
    if (target.hasAttribute('data-tab')) {
      state.tab = target.getAttribute('data-tab');
      state.actionMsg = null;
      state.error = '';
      render(true);
      refresh(true);
      return;
    }
    if (target.hasAttribute('data-scope')) {
      if (target.disabled) return;
      state.scope = target.getAttribute('data-scope');
      state.selectedRootId = null;
      state.selectedDelivId = null;
      render(true);
      refresh(true);
      return;
    }
    if (target.hasAttribute('data-root-id')) {
      state.selectedRootId = target.getAttribute('data-root-id');
      state.selectedNodeKey = null;
      state.rootDetail = null;
      state.rootDetailSig = '';
      state.actionMsg = null;
      refresh(true);
      return;
    }
    if (target.hasAttribute('data-node-key')) {
      state.selectedNodeKey = target.getAttribute('data-node-key');
      render(true);
      return;
    }
    if (target.hasAttribute('data-deliv-id')) {
      state.selectedDelivId = target.getAttribute('data-deliv-id');
      state.selectedArtifactId = null;
      state.delivDetail = null;
      state.delivSig = '';
      refresh(true);
      return;
    }
    if (target.hasAttribute('data-kind')) {
      state.kindFilter = target.getAttribute('data-kind');
      state.selectedDelivId = null;
      refresh(true);
      return;
    }
    if (target.hasAttribute('data-artifact-id')) {
      const id = target.getAttribute('data-artifact-id');
      state.selectedArtifactId = id;
      state.delivSig = '';
      const detail = state.delivDetail;
      const arts = (detail && detail.artifacts) || [];
      if (id && state.artifactTexts[id] === undefined && arts.some(function (a) { return a.id === id; })) {
        apiText('/artifacts/' + encodeURIComponent(id) + '/download').then(function (text) {
          state.artifactTexts[id] = text;
          refresh(true);
        }).catch(function () { state.artifactTexts[id] = null; refresh(true); });
      } else {
        refresh(true);
      }
      return;
    }
    if (target.hasAttribute('data-refresh')) {
      refresh(true);
      return;
    }
    if (target.hasAttribute('data-action')) {
      const action = target.getAttribute('data-action');
      const rootId = target.getAttribute('data-root');
      if (!rootId || state.busyAction) return;
      state.busyAction = action;
      state.actionMsg = null;
      render(true);
      api('/actions', {
        method: 'POST',
        body: JSON.stringify({root_id: rootId, action: action, text: action === 'reject' ? '飞书 H5 驳回交付' : ''}),
      }).then(function (res) {
        state.actionMsg = {ok: true, text: (res && res.message) || '已完成'};
        state.busyAction = '';
        state.rootDetailSig = '';
        state.delivSig = '';
        refresh(true);
      }).catch(function (e) {
        state.actionMsg = {ok: false, text: String(e.message || e)};
        state.busyAction = '';
        render(true);
      });
    }
  });

  document.addEventListener('input', function (ev) {
    if (ev.target && ev.target.id === 'h5-search') {
      state.search = ev.target.value;
      state.selectedDelivId = null;
      render(true);
      clearTimeout(window.__h5SearchTimer);
      window.__h5SearchTimer = setTimeout(function () { refresh(true); }, 250);
    }
  });

  document.addEventListener('keydown', function (ev) {
    if (ev.key === 'Enter' && ev.target && ev.target.id === 'h5-search') {
      refresh(true);
    }
  });

  render(true);
  refresh(true);
  setInterval(function () { refresh(false); }, 2200);
  setTimeout(function () { refresh(false); }, 300);
})();
