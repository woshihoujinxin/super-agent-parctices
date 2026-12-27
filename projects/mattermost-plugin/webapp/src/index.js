/* Super Agent Tasks — Mattermost webapp plugin (no build step; uses host React via window.React). */
(function () {
  'use strict';

  const PLUGIN_ID = 'com.superagent.mattermost';
  const API_BASE = '/plugins/' + PLUGIN_ID + '/api/v1';
  const React = window.React;
  if (!React) {
    return;
  }
  const ReactRedux = window.ReactRedux || {};
  const h = React.createElement;
  const useState = React.useState;
  const useEffect = React.useEffect;
  const useMemo = React.useMemo;
  const useRef = React.useRef;

  const STYLE = `
.sa-root { font-size: 13px; line-height: 1.45; color: var(--center-channel-color, #1b1d22); padding: 12px; box-sizing: border-box; height: 100%; overflow-y: auto; }
.sa-root * { box-sizing: border-box; }
.sa-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 8px; }
.sa-title { font-size: 15px; font-weight: 700; }
.sa-sub { font-size: 11px; opacity: .65; }
.sa-btn { border: 1px solid rgba(128,128,128,.35); background: transparent; color: inherit; border-radius: 6px; padding: 4px 8px; font-size: 12px; cursor: pointer; }
.sa-btn:hover { background: rgba(128,128,128,.12); }
.sa-btn:disabled { opacity: .5; cursor: default; }
.sa-btn-primary { background: var(--button-bg, #166de0); border-color: var(--button-bg, #166de0); color: var(--button-color, #fff); }
.sa-btn-danger { border-color: rgba(239,68,68,.6); color: #dc2626; }
.sa-tabs { display: inline-flex; border: 1px solid rgba(128,128,128,.3); border-radius: 7px; overflow: hidden; margin-bottom: 8px; }
.sa-tab { border: 0; background: transparent; color: inherit; padding: 4px 10px; font-size: 12px; cursor: pointer; opacity: .75; }
.sa-tab.is-active { background: rgba(22,109,224,.14); opacity: 1; font-weight: 600; }
.sa-card { border: 1px solid rgba(128,128,128,.25); border-radius: 8px; padding: 9px; margin-bottom: 8px; background: var(--center-channel-bg, transparent); }
.sa-card.is-selected { border-color: var(--button-bg, #166de0); box-shadow: 0 0 0 1px var(--button-bg, #166de0) inset; }
.sa-row { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.sa-between { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
.sa-ellipsis { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sa-pill { display: inline-flex; align-items: center; gap: 4px; border-radius: 999px; padding: 1px 7px; font-size: 11px; line-height: 1.5; white-space: nowrap; border: 1px solid transparent; }
.sa-dot { width: 7px; height: 7px; border-radius: 50%; display: inline-block; flex: 0 0 auto; }
.sa-progress { height: 5px; border-radius: 3px; background: rgba(128,128,128,.22); overflow: hidden; margin-top: 6px; }
.sa-progress > i { display: block; height: 100%; background: var(--button-bg, #166de0); border-radius: 3px; }
.sa-list { max-height: 170px; overflow-y: auto; border: 1px solid rgba(128,128,128,.22); border-radius: 8px; padding: 4px; margin-bottom: 10px; }
.sa-item { width: 100%; text-align: left; border: 1px solid transparent; background: transparent; color: inherit; padding: 6px 7px; border-radius: 6px; cursor: pointer; display: block; }
.sa-item:hover { background: rgba(128,128,128,.1); }
.sa-item.is-selected { background: rgba(22,109,224,.12); border-color: rgba(22,109,224,.45); }
.sa-section { margin-top: 10px; }
.sa-section-title { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: .04em; opacity: .62; margin-bottom: 5px; }
.sa-muted { opacity: .68; }
.sa-mono { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 11px; }
.sa-pre { white-space: pre-wrap; word-break: break-word; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 11px; background: rgba(128,128,128,.1); border-radius: 6px; padding: 6px; max-height: 190px; overflow: auto; margin: 4px 0 0; }
.sa-trace { list-style: none; margin: 0; padding: 0; border-left: 2px solid rgba(128,128,128,.25); }
.sa-trace li { position: relative; padding: 4px 0 4px 10px; }
.sa-trace li:before { content: ''; position: absolute; left: -4px; top: 9px; width: 6px; height: 6px; border-radius: 50%; background: #22c55e; }
.sa-trace li.is-fail:before { background: #ef4444; }
.sa-check { display: flex; gap: 6px; padding: 2px 0; align-items: flex-start; }
.sa-artifact { display: flex; justify-content: space-between; gap: 8px; align-items: center; padding: 4px 0; border-bottom: 1px dashed rgba(128,128,128,.2); }
.sa-artifact:last-child { border-bottom: 0; }
.sa-link { color: var(--link-color, #166de0); text-decoration: none; cursor: pointer; }
.sa-link:hover { text-decoration: underline; }
.sa-error { border: 1px solid rgba(239,68,68,.45); background: rgba(239,68,68,.1); color: #dc2626; border-radius: 7px; padding: 7px 8px; margin-bottom: 8px; font-size: 12px; word-break: break-word; }
.sa-ok { border: 1px solid rgba(34,197,94,.45); background: rgba(34,197,94,.1); color: #15803d; border-radius: 7px; padding: 7px 8px; margin-bottom: 8px; font-size: 12px; }
.sa-live { border: 1px solid rgba(245,158,11,.45); background: rgba(245,158,11,.1); border-radius: 7px; padding: 7px 8px; margin: 6px 0; }
.sa-event { display: flex; gap: 6px; font-size: 11px; padding: 1px 0; }
.sa-details > summary { cursor: pointer; font-weight: 600; font-size: 12px; margin: 6px 0; }
.sa-spinner { display: inline-block; width: 10px; height: 10px; border: 2px solid rgba(245,158,11,.3); border-top-color: #f59e0b; border-radius: 50%; animation: sa-spin .9s linear infinite; vertical-align: -1px; }
@keyframes sa-spin { to { transform: rotate(360deg); } }
.sa-main-tabs { display: flex; gap: 4px; margin-bottom: 10px; border-bottom: 1px solid rgba(128,128,128,.25); }
.sa-main-tab { border: 0; background: transparent; color: inherit; padding: 6px 10px; font-size: 13px; cursor: pointer; opacity: .65; border-bottom: 2px solid transparent; margin-bottom: -1px; }
.sa-main-tab.is-active { opacity: 1; font-weight: 700; border-bottom-color: var(--button-bg, #166de0); }
.sa-kind-badge { display: inline-flex; align-items: center; gap: 3px; font-size: 11px; padding: 1px 6px; border-radius: 5px; border: 1px solid rgba(128,128,128,.3); }
.sa-deliv-item { display: block; width: 100%; text-align: left; border: 1px solid rgba(128,128,128,.25); border-radius: 8px; padding: 8px; margin-bottom: 6px; background: transparent; color: inherit; cursor: pointer; }
.sa-deliv-item.is-selected { border-color: var(--button-bg, #166de0); background: rgba(22,109,224,.08); }
.sa-deliv-preview { border: 1px solid rgba(128,128,128,.25); border-radius: 8px; padding: 8px; margin-top: 8px; background: rgba(128,128,128,.03); }
.sa-renderer-frame { width: 100%; height: 430px; border: 1px solid rgba(128,128,128,.25); border-radius: 8px; background: var(--center-channel-bg, #fff); display: block; margin-top: 8px; }
.sa-md { font-size: 13px; line-height: 1.6; word-break: break-word; }
.sa-md h1 { font-size: 17px; margin: 8px 0 4px; }
.sa-md h2 { font-size: 15px; margin: 8px 0 4px; }
.sa-md h3 { font-size: 13px; margin: 8px 0 4px; }
.sa-md p { margin: 4px 0; }
.sa-md ul { margin: 4px 0; padding-left: 18px; }
.sa-md pre { background: rgba(128,128,128,.12); border-radius: 6px; padding: 6px; overflow: auto; font-size: 11px; }
.sa-md code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 11px; background: rgba(128,128,128,.12); border-radius: 3px; padding: 0 3px; }
.sa-md a { color: var(--link-color, #166de0); }
.sa-file-btn { display: block; width: 100%; text-align: left; border: 1px solid transparent; background: transparent; color: inherit; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 11px; padding: 3px 6px; border-radius: 4px; cursor: pointer; }
.sa-file-btn:hover { background: rgba(128,128,128,.1); }
.sa-file-btn.is-active { background: rgba(22,109,224,.12); border-color: rgba(22,109,224,.4); }
.sa-card-actions { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; align-items: center; }
a.sa-btn { display: inline-flex; align-items: center; text-decoration: none; }
.sa-job { border: 1px dashed rgba(245,158,11,.6); background: rgba(245,158,11,.08); border-radius: 8px; padding: 8px; margin-top: 8px; font-size: 12px; }
`;

  const ROOT_STATE = {
    queued: ['排队中', '#64748b'],
    running: ['执行中', '#f59e0b'],
    verifying: ['待验收', '#8b5cf6'],
    closed: ['已完成', '#22c55e'],
    failed: ['失败', '#ef4444'],
    cancelled: ['已取消', '#64748b'],
  };
  const NODE_STATUS = {
    pending: ['待执行', '#94a3b8'],
    blocked: ['阻塞', '#94a3b8'],
    ready: ['就绪', '#3b82f6'],
    running: ['执行中', '#f59e0b'],
    done: ['完成', '#22c55e'],
    failed: ['失败', '#ef4444'],
    cancelled: ['已取消', '#64748b'],
  };
  const ACCEPTANCE_STATE = {
    pending: '待人工验收',
    accepted: '已验收',
    rejected: '已驳回',
    not_required: '无需验收',
  };

  function getCookie(name) {
    try {
      const parts = document.cookie ? document.cookie.split('; ') : [];
      for (let i = 0; i < parts.length; i++) {
        const idx = parts[i].indexOf('=');
        if (idx > 0 && parts[i].slice(0, idx) === name) {
          return decodeURIComponent(parts[i].slice(idx + 1));
        }
      }
    } catch (e) {
      // ignore
    }
    return '';
  }

  async function api(path, options) {
    const opts = Object.assign({}, options || {});
    const method = (opts.method || 'GET').toUpperCase();
    const headers = Object.assign({'X-Requested-With': 'XMLHttpRequest'}, opts.headers || {});
    if (method !== 'GET') {
      const csrf = getCookie('MMCSRF');
      if (csrf) {
        headers['X-CSRF-Token'] = csrf;
      }
    }
    if (opts.body && !headers['Content-Type']) {
      headers['Content-Type'] = 'application/json';
    }
    const res = await fetch(API_BASE + path, Object.assign({}, opts, {method: method, headers: headers, credentials: 'same-origin'}));
    const text = await res.text();
    let data = {};
    if (text) {
      try {
        data = JSON.parse(text);
      } catch (e) {
        data = {error: text};
      }
    }
    if (!res.ok) {
      const err = new Error(data.error || data.message || ('HTTP ' + res.status));
      err.status = res.status;
      err.data = data;
      throw err;
    }
    return data;
  }

  function useCurrentChannel() {
    if (ReactRedux.useSelector) {
      return ReactRedux.useSelector(function (state) {
        try {
          const id = state.entities.channels.currentChannelId;
          return id ? state.entities.channels.channels[id] : null;
        } catch (e) {
          return null;
        }
      });
    }
    return null;
  }

  function truncate(text, n) {
    const s = String(text == null ? '' : text);
    return s.length > n ? s.slice(0, Math.max(0, n - 1)) + '…' : s;
  }

  function formatTime(iso) {
    if (!iso) return '';
    const d = new Date(iso);
    if (isNaN(d.getTime())) return String(iso);
    const pad = function (x) { return String(x).padStart(2, '0'); };
    return pad(d.getHours()) + ':' + pad(d.getMinutes()) + ':' + pad(d.getSeconds());
  }

  function formatDuration(ms) {
    const n = Number(ms);
    if (!isFinite(n) || n <= 0) return '';
    if (n < 1000) return n + 'ms';
    const s = n / 1000;
    if (s < 60) return s.toFixed(1) + 's';
    const m = Math.floor(s / 60);
    return m + 'm ' + Math.round(s - m * 60) + 's';
  }

  function formatBytes(n) {
    const v = Number(n);
    if (!isFinite(v) || v < 0) return '';
    if (v < 1024) return v + ' B';
    if (v < 1024 * 1024) return (v / 1024).toFixed(1) + ' KB';
    return (v / 1024 / 1024).toFixed(1) + ' MB';
  }

  function statusStyle(color, bgAlpha) {
    return {
      borderColor: color + '66',
      background: color + (bgAlpha || '1f'),
      color: 'var(--center-channel-color, #1b1d22)',
    };
  }

  function Pill(props) {
    const label = props.label;
    const color = props.color || '#64748b';
    return h('span', {className: 'sa-pill', style: statusStyle(color, props.bg)},
      h('i', {className: 'sa-dot', style: {background: color}}),
      label
    );
  }

  function RootPill(props) {
    const meta = ROOT_STATE[props.state] || [props.state || '未知', '#64748b'];
    return h(Pill, {label: props.label || meta[0], color: meta[1]});
  }

  function NodePill(props) {
    const meta = NODE_STATUS[props.status] || [props.status || '未知', '#64748b'];
    return h(Pill, {label: meta[0], color: meta[1]});
  }

  function progressOf(root) {
    const total = Number(root.total_nodes);
    if (total > 0) {
      const done = Number(root.done_nodes || 0);
      return {total: total, done: done, pct: Math.max(0, Math.min(100, Math.round((done / total) * 100)))};
    }
    const nodes = root.nodes || [];
    const done = nodes.filter(function (n) { return n.status === 'done'; }).length;
    return {total: nodes.length, done: done, pct: nodes.length ? Math.round((done / nodes.length) * 100) : 0};
  }

  function originLabel(origin) {
    if (!origin) return '';
    if (origin.kind === 'dm') return '私聊 · ' + (origin.dm_bot_key || origin.human_name || '');
    return (origin.channel_name || '频道') + (origin.human_name ? ' · ' + origin.human_name : '');
  }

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
      const deps = (n.deps || []).filter(function (d) { return byKey.has(d); });
      let lv = 0;
      deps.forEach(function (d) {
        lv = Math.max(lv, levelOf(d, stack.concat([key])) + 1);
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
    const W = 112, H = 44, HGAP = 12, VGAP = 30, PAD = 12;
    let maxCols = 1;
    groups.forEach(function (g) { if (g && g.length > maxCols) maxCols = g.length; });
    const width = Math.max(300, PAD * 2 + maxCols * W + (maxCols - 1) * HGAP);
    const items = [];
    const pos = new Map();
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
        if (pos.has(dep)) {
          edges.push({from: pos.get(dep), to: item, done: pos.get(dep).node.status === 'done'});
        }
      });
    });
    return {width: width, height: height, items: items, edges: edges};
  }

  function DagView(props) {
    const nodes = props.nodes || [];
    const dag = useMemo(function () { return computeDag(nodes); }, [nodes]);
    if (!dag.items.length) {
      return h('div', {className: 'sa-muted'}, '暂无节点');
    }
    const defs = h('defs', null,
      h('marker', {id: 'sa-arrow', viewBox: '0 0 10 10', refX: '8', refY: '5', markerWidth: '6', markerHeight: '6', orient: 'auto-start-reverse'},
        h('path', {d: 'M 0 0 L 10 5 L 0 10 z', fill: 'rgba(128,128,128,.6)'})
      )
    );
    const edgesEls = dag.edges.map(function (e, i) {
      const x1 = e.from.x + e.from.w / 2;
      const y1 = e.from.y + e.from.h;
      const x2 = e.to.x + e.to.w / 2;
      const y2 = e.to.y;
      const mid = (y1 + y2) / 2;
      const d = 'M ' + x1 + ' ' + y1 + ' C ' + x1 + ' ' + mid + ', ' + x2 + ' ' + mid + ', ' + x2 + ' ' + y2;
      return h('path', {
        key: 'edge-' + i,
        d: d,
        fill: 'none',
        stroke: e.done ? 'rgba(34,197,94,.65)' : 'rgba(128,128,128,.45)',
        strokeWidth: '1.5',
        markerEnd: 'url(#sa-arrow)',
      });
    });
    const nodeEls = dag.items.map(function (it) {
      const n = it.node;
      const meta = NODE_STATUS[n.status] || NODE_STATUS.pending;
      const color = meta[1];
      const selected = props.selectedKey === n.key;
      const fill = n.status === 'done' ? 'rgba(34,197,94,.12)'
        : n.status === 'running' ? 'rgba(245,158,11,.16)'
          : n.status === 'failed' ? 'rgba(239,68,68,.14)'
            : 'rgba(128,128,128,.10)';
      return h('g', {
        key: 'node-' + n.key,
        transform: 'translate(' + it.x + ',' + it.y + ')',
        style: {cursor: 'pointer'},
        onClick: function () { props.onSelect && props.onSelect(n.key); },
      },
      h('title', null, (n.title || n.key) + ' · ' + meta[0] + (n.attempt ? ' · attempt ' + n.attempt : '')),
      h('rect', {
        width: it.w,
        height: it.h,
        rx: '8',
        fill: fill,
        stroke: selected ? 'var(--button-bg, #166de0)' : color + '99',
        strokeWidth: selected ? '2' : '1.2',
      }),
      h('circle', {cx: '12', cy: '14', r: '3.5', fill: color}),
      h('text', {
        x: '20',
        y: '18',
        style: {fontSize: '11px', fontWeight: 600, fill: 'var(--center-channel-color, #1b1d22)'},
      }, truncate(n.title || n.key, 11)),
      h('text', {
        x: '12',
        y: '34',
        style: {fontSize: '10px', fill: 'var(--center-channel-color, #1b1d22)', opacity: n.status === 'pending' ? 0.55 : 0.8},
      }, truncate(meta[0] + (n.attempt ? ' · #' + n.attempt : ''), 14)),
      selected ? h('rect', {width: it.w, height: it.h, rx: '8', fill: 'none', stroke: 'var(--button-bg, #166de0)', strokeWidth: '1', opacity: 0.35}) : null
      );
    });
    return h('div', {style: {overflowX: 'auto', overflowY: 'hidden', border: '1px solid rgba(128,128,128,.2)', borderRadius: '8px', background: 'rgba(128,128,128,.04)', padding: '2px'}},
      h('svg', {width: dag.width, height: dag.height, role: 'img', 'aria-label': 'Super Agent 任务 DAG'},
        defs,
        edgesEls,
        nodeEls
      )
    );
  }

  function ArtifactList(props) {
    const list = props.artifacts || [];
    if (!list.length) {
      return h('div', {className: 'sa-muted'}, '暂无产物');
    }
    return h('div', null, list.map(function (a, i) {
      const href = a.id ? (API_BASE + '/artifacts/' + encodeURIComponent(a.id) + '/download') : (a.url || '#');
      const meta = [formatBytes(a.size_bytes), a.digest ? String(a.digest).slice(0, 10) : ''].filter(Boolean).join(' · ');
      return h('div', {className: 'sa-artifact', key: 'art-' + (a.id || i)},
        h('div', {style: {minWidth: 0}},
          h('div', {className: 'sa-ellipsis', title: a.name}, a.name || 'artifact'),
          h('div', {className: 'sa-muted', style: {fontSize: '11px'}}, meta)
        ),
        h('a', {className: 'sa-link', href: href, download: a.name || '', rel: 'noopener'}, '下载')
      );
    }));
  }

  function ChecksList(props) {
    const checks = props.checks || [];
    if (!checks.length) return null;
    return h('div', null, checks.map(function (c, i) {
      return h('div', {className: 'sa-check', key: 'check-' + i},
        h('span', {style: {color: c.passed ? '#16a34a' : '#dc2626', fontWeight: 700}}, c.passed ? '✓' : '✗'),
        h('div', {style: {minWidth: 0}},
          h('div', {style: {fontSize: '12px'}}, c.name || 'check'),
          c.detail ? h('div', {className: 'sa-muted', style: {fontSize: '11px'}}, c.detail) : null
        )
      );
    }));
  }

  function TraceList(props) {
    const trace = props.trace || [];
    if (!trace.length) {
      return h('div', {className: 'sa-muted'}, '暂无工具调用记录');
    }
    return h('ol', {className: 'sa-trace'}, trace.map(function (t, i) {
      const ok = t.ok !== false && t.status !== 'failed' && t.status !== 'error';
      const dur = formatDuration(t.duration_ms);
      return h('li', {key: 'trace-' + i, className: ok ? '' : 'is-fail'},
        h('div', {className: 'sa-row'},
          h('span', {className: 'sa-pill', style: statusStyle(ok ? '#22c55e' : '#ef4444', '14')}, t.tool || 'tool'),
          dur ? h('span', {className: 'sa-muted', style: {fontSize: '11px'}}, dur) : null
        ),
        h('div', {className: 'sa-mono', style: {wordBreak: 'break-word'}}, t.summary || t.text || '')
      );
    }));
  }

  function LiveBlock(props) {
    const live = props.live;
    if (!live) return null;
    const acp = live.acp || {};
    const events = Array.isArray(acp.events) && acp.events.length ? acp.events : (live.events || []);
    const running = live.status === 'running';
    // Gateway live elapsed keeps counting after completion; only show it while still running.
    const elapsed = running ? formatDuration(live.elapsed_ms) : '';
    const meta = [
      live.phase || acp.status || '',
      live.agent ? 'acp:' + live.agent + (live.model ? ' · ' + live.model : '') : '',
      live.acp_session_id || acp.acp_session_id || '',
      live.tool_calls != null ? '工具 ' + live.tool_calls + ' 次' : '',
    ].filter(Boolean);
    return h('div', {className: 'sa-live'},
      h('div', {className: 'sa-row', style: {fontWeight: 600}},
        running ? h('span', {className: 'sa-spinner'}) : null,
        h('span', null, live.activity || acp.activity || (running ? '运行中' : live.status || '')),
        elapsed ? h('span', {className: 'sa-muted', style: {fontWeight: 400}}, elapsed) : null
      ),
      meta.length ? h('div', {className: 'sa-muted', style: {fontSize: '11px', marginTop: '2px'}}, meta.join(' · ')) : null,
      (live.summary && (running || !/^历史记录/.test(live.summary))) ? h('div', {style: {marginTop: '4px', fontSize: '12px'}}, live.summary) : null,
      (events.length && running) ? h('details', {className: 'sa-details'},
        h('summary', null, '实时事件 (' + events.length + ')'),
        events.slice(-12).map(function (ev, i) {
          return h('div', {className: 'sa-event', key: 'ev-' + i},
            h('span', {className: 'sa-muted sa-mono'}, formatTime(ev.at)),
            h('span', {className: ev.kind === 'tool_call' || ev.kind === 'tool_result' ? 'sa-mono' : ''}, ev.text || ev.kind || '')
          );
        })
      ) : null
    );
  }

  function NodeDetail(props) {
    const node = props.node;
    if (!node) return null;
    const result = node.result || {};
    const output = result.output || {};
    const live = node.live || null;
    const trace = (Array.isArray(result.trace) && result.trace.length) ? result.trace
      : ((live && live.acp && Array.isArray(live.acp.tool_steps)) ? live.acp.tool_steps : []);
    const toolCount = output.tool_calls != null ? output.tool_calls : (live && live.tool_calls != null ? live.tool_calls : trace.length);
    const metaParts = [];
    if (node.ticket_code) metaParts.push(node.ticket_code);
    if (node.attempt) metaParts.push('attempt ' + node.attempt);
    const dur = formatDuration(node.duration_ms || node.elapsed_ms || (live && live.elapsed_ms));
    if (dur) metaParts.push(dur);
    if (node.deps && node.deps.length) metaParts.push('依赖 ' + node.deps.join(', '));
    return h('div', {className: 'sa-card'},
      h('div', {className: 'sa-between'},
        h('div', {style: {minWidth: 0}},
          h('div', {style: {fontWeight: 700, fontSize: '13px'}}, node.title || node.key),
          h('div', {className: 'sa-sub'}, node.key + (metaParts.length ? ' · ' + metaParts.join(' · ') : ''))
        ),
        h(NodePill, {status: node.status})
      ),
      live ? h(LiveBlock, {live: live}) : null,
      node.last_error ? h('div', {className: 'sa-error', style: {marginTop: '6px'}}, node.last_error) : null,
      node.instruction ? h('details', {className: 'sa-details'},
        h('summary', null, '节点指令'),
        h('pre', {className: 'sa-pre'}, node.instruction)
      ) : null,
      result.summary ? h('div', {className: 'sa-section'},
        h('div', {className: 'sa-section-title'}, '结果摘要'),
        h('div', {style: {fontSize: '12px', whiteSpace: 'pre-wrap', wordBreak: 'break-word'}}, result.summary)
      ) : null,
      (result.checks && result.checks.length) ? h('div', {className: 'sa-section'},
        h('div', {className: 'sa-section-title'}, 'Checks (' + result.checks.filter(function (c) { return c.passed; }).length + '/' + result.checks.length + ')'),
        h(ChecksList, {checks: result.checks})
      ) : null,
      (result.artifacts && result.artifacts.length) ? h('div', {className: 'sa-section'},
        h('div', {className: 'sa-section-title'}, '产物 (' + result.artifacts.length + ')'),
        h(ArtifactList, {artifacts: result.artifacts})
      ) : null,
      h('div', {className: 'sa-section'},
        h('div', {className: 'sa-section-title'}, '工具调用明细 (' + toolCount + ' 次)'),
        h(TraceList, {trace: trace}),
        (output.executor || output.acp_session_id) ? h('div', {className: 'sa-muted', style: {fontSize: '11px', marginTop: '4px'}},
          [output.executor ? 'executor: ' + output.executor : '', output.acp_session_id ? 'session: ' + output.acp_session_id : ''].filter(Boolean).join(' · ')
        ) : null
      )
    );
  }

  function DeliverySummary(props) {
    const root = props.root;
    const bundle = root.bundle || {};
    const artifacts = bundle.artifacts || [];
    const checks = bundle.checks || [];
    const summary = bundle.summary || '';
    const acceptance = ACCEPTANCE_STATE[root.acceptance_state] || root.acceptance_state || '';
    const pending = root.acceptance_state === 'pending';
    const failed = root.state === 'failed';
    if (!summary && !artifacts.length && !checks.length && !pending && !failed) return null;
    return h('div', {className: 'sa-card'},
      h('div', {className: 'sa-between'},
        h('div', {style: {fontWeight: 700}}, '交付汇总'),
        h('span', {className: 'sa-sub'}, (root.acceptance || '') + ' · ' + acceptance)
      ),
      summary ? h('div', {style: {fontSize: '12px', whiteSpace: 'pre-wrap', wordBreak: 'break-word', marginTop: '4px'}}, summary) : null,
      checks.length ? h('div', {className: 'sa-section'},
        h('div', {className: 'sa-section-title'}, 'Checks (' + checks.filter(function (c) { return c.passed; }).length + '/' + checks.length + ')'),
        h(ChecksList, {checks: checks})
      ) : null,
      artifacts.length ? h('div', {className: 'sa-section'},
        h('div', {className: 'sa-section-title'}, '交付物 (' + artifacts.length + ')'),
        h(ArtifactList, {artifacts: artifacts})
      ) : null,
      (pending || failed) ? h('div', {className: 'sa-row', style: {marginTop: '8px'}},
        pending ? h('button', {
          className: 'sa-btn sa-btn-primary',
          disabled: !!props.busyAction,
          onClick: function () { props.onAction('accept', ''); },
        }, props.busyAction === 'accept' ? '提交中…' : '接受') : null,
        pending ? h('button', {
          className: 'sa-btn sa-btn-danger',
          disabled: !!props.busyAction,
          onClick: function () { props.onAction('reject', 'Mattermost 中驳回交付'); },
        }, props.busyAction === 'reject' ? '提交中…' : '驳回') : null,
        failed ? h('button', {
          className: 'sa-btn sa-btn-primary',
          disabled: !!props.busyAction,
          onClick: function () { props.onAction('retry', ''); },
        }, props.busyAction === 'retry' ? '提交中…' : '重试') : null
      ) : null,
      props.actionMsg ? h('div', {className: props.actionMsg.ok ? 'sa-ok' : 'sa-error', style: {marginTop: '8px', marginBottom: 0}}, props.actionMsg.text) : null
    );
  }

  function Timeline(props) {
    const events = (props.history && props.history.events) || [];
    if (!events.length) return null;
    return h('details', {className: 'sa-details sa-card'},
      h('summary', null, '执行时间线 (' + events.length + ')'),
      events.map(function (ev, i) {
        const data = ev.data || {};
        const bits = [];
        if (data.node_key) bits.push(data.node_key);
        if (data.acceptance) bits.push(data.acceptance.policy + ' · ' + data.acceptance.state);
        if (data.execution_mode) bits.push('mode=' + data.execution_mode);
        return h('div', {className: 'sa-event', key: 'hist-' + i},
          h('span', {className: 'sa-muted sa-mono'}, formatTime(ev.at)),
          h('span', null, (ev.kind || '') + (bits.length ? ' · ' + bits.join(' · ') : ''))
        );
      })
    );
  }

  function TaskDetail(props) {
    const detail = props.detail;
    const root = detail.root || {};
    const nodes = root.nodes || [];
    const picked = props.pickedNodeKey;
    const activeNode = (picked && nodes.find(function (n) { return n.key === picked; }))
      || nodes.find(function (n) { return n.status === 'running'; })
      || nodes.find(function (n) { return n.status === 'failed'; })
      || nodes[0] || null;
    const prog = progressOf(root);
    const meta = [];
    if (root.requester_name) meta.push('发起人 ' + root.requester_name);
    if (root.ticket_code) meta.push(root.ticket_code);
    if (root.max_parallel) meta.push('并行 ' + root.max_parallel);
    const dur = formatDuration(root.duration_ms || root.elapsed_ms);
    if (dur) meta.push(dur);
    const postId = root.trigger_message_id || (detail.origin && detail.origin.thread_root_id) || '';
    const threadLink = postId ? '/_redirect/pl/' + encodeURIComponent(postId) : '';
    return h('div', null,
      h('div', {className: 'sa-card'},
        h('div', {className: 'sa-between', style: {alignItems: 'flex-start'}},
          h('div', {style: {minWidth: 0}},
            h('div', {style: {fontWeight: 700, fontSize: '14px', wordBreak: 'break-word'}}, root.title || '任务'),
            h('div', {className: 'sa-sub'}, meta.join(' · '))
          ),
          h(RootPill, {state: root.state})
        ),
        root.request_text ? h('div', {className: 'sa-muted', style: {fontSize: '12px', marginTop: '4px', whiteSpace: 'pre-wrap'}}, root.request_text) : null,
        h('div', {className: 'sa-progress'}, h('i', {style: {width: prog.pct + '%'}})),
        h('div', {className: 'sa-between', style: {marginTop: '4px'}},
          h('span', {className: 'sa-sub'}, prog.done + '/' + prog.total + ' 节点完成' + (root.running_nodes ? ' · 运行中 ' + root.running_nodes : '') + (root.failed_nodes ? ' · 失败 ' + root.failed_nodes : '')),
          h('span', {className: 'sa-sub sa-mono'}, root.id || '')
        ),
        (detail.origin && (detail.origin.channel_name || detail.origin.kind)) || threadLink ? h('div', {className: 'sa-row', style: {marginTop: '6px', justifyContent: 'space-between'}},
          h('span', {className: 'sa-sub'}, originLabel(detail.origin)),
          threadLink ? h('a', {className: 'sa-link', href: threadLink, target: '_blank', rel: 'noopener', style: {fontSize: '12px'}}, '查看原帖') : null
        ) : null
      ),
      h(DeliverySummary, {root: root, busyAction: props.busyAction, actionMsg: props.actionMsg, onAction: props.onAction}),
      h('div', {className: 'sa-section'},
        h('div', {className: 'sa-section-title'}, 'DAG 执行图（点击节点查看详情）'),
        h(DagView, {nodes: nodes, selectedKey: activeNode && activeNode.key, onSelect: props.onSelectNode})
      ),
      activeNode ? h(NodeDetail, {node: activeNode}) : null,
      h(Timeline, {history: detail.history})
    );
  }

  function TaskRow(props) {
    const r = props.root;
    const prog = progressOf(r);
    const selected = props.selected;
    return h('button', {
      type: 'button',
      className: 'sa-item' + (selected ? ' is-selected' : ''),
      onClick: props.onClick,
    },
    h('div', {className: 'sa-between'},
      h('span', {className: 'sa-ellipsis', style: {fontWeight: 600, fontSize: '12px'}}, r.title || r.id),
      h(RootPill, {state: r.state})
    ),
    h('div', {className: 'sa-between', style: {marginTop: '2px'}},
      h('span', {className: 'sa-sub sa-ellipsis'}, (r.ticket_code ? r.ticket_code + ' · ' : '') + (originLabel(r.origin) || r.requester_name || '')),
      h('span', {className: 'sa-sub'}, prog.done + '/' + prog.total)
    ),
    r.live_activity ? h('div', {className: 'sa-sub sa-ellipsis', style: {color: '#b45309'}}, '● ' + r.live_activity) : null
    );
  }

  const KIND_COLORS = {
    mindmap: '#0ea5e9',
    report: '#6366f1',
    code: '#0f766e',
    presentation: '#d97706',
    spreadsheet: '#16a34a',
    image: '#db2777',
    archive: '#64748b',
    pdf: '#dc2626',
    json: '#7c3aed',
    generic: '#64748b',
  };

  function KindBadge(props) {
    const kind = props.kind || 'generic';
    const color = KIND_COLORS[kind] || '#64748b';
    return h('span', {className: 'sa-kind-badge', style: statusStyle(color, '14')},
      props.label || kind
    );
  }

  function escapeHtml(s) {
    return String(s == null ? '' : s)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function inlineMd(s) {
    let out = escapeHtml(s);
    out = out.replace(/`([^`]+)`/g, '<code>$1</code>');
    out = out.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
    out = out.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>');
    return out;
  }

  function renderMarkdownLite(md) {
    const lines = String(md || '').replace(/\r\n/g, '\n').split('\n');
    const html = [];
    let inCode = false;
    let codeBuf = [];
    let inList = false;
    function closeList() {
      if (inList) {
        html.push('</ul>');
        inList = false;
      }
    }
    lines.forEach(function (line) {
      if (/^```/.test(line.trim())) {
        if (inCode) {
          html.push('<pre><code>' + escapeHtml(codeBuf.join('\n')) + '</code></pre>');
          codeBuf = [];
          inCode = false;
        } else {
          closeList();
          inCode = true;
        }
        return;
      }
      if (inCode) {
        codeBuf.push(line);
        return;
      }
      const trimmed = line.trim();
      if (!trimmed) {
        closeList();
        return;
      }
      const heading = /^(#{1,3})\s+(.*)$/.exec(trimmed);
      if (heading) {
        closeList();
        const tag = 'h' + heading[1].length;
        html.push('<' + tag + '>' + inlineMd(heading[2]) + '</' + tag + '>');
        return;
      }
      const bullet = /^[-*]\s+(.*)$/.exec(trimmed);
      if (bullet) {
        if (!inList) {
          html.push('<ul>');
          inList = true;
        }
        html.push('<li>' + inlineMd(bullet[1]) + '</li>');
        return;
      }
      closeList();
      html.push('<p>' + inlineMd(trimmed) + '</p>');
    });
    if (inCode) {
      html.push('<pre><code>' + escapeHtml(codeBuf.join('\n')) + '</code></pre>');
    }
    closeList();
    return html.join('');
  }

  function useArtifactText(artifactId) {
    const [state, setState] = useState({loading: false, text: '', error: ''});
    useEffect(function () {
      if (!artifactId) {
        setState({loading: false, text: '', error: ''});
        return undefined;
      }
      let alive = true;
      setState({loading: true, text: '', error: ''});
      fetch(API_BASE + '/artifacts/' + encodeURIComponent(artifactId) + '/file', {credentials: 'same-origin'})
        .then(function (res) {
          if (!res.ok) throw new Error('HTTP ' + res.status);
          return res.text();
        })
        .then(function (text) {
          if (alive) setState({loading: false, text: text, error: ''});
        })
        .catch(function (e) {
          if (alive) setState({loading: false, text: '', error: String(e.message || e)});
        });
      return function () { alive = false; };
    }, [artifactId]);
    return state;
  }

  function SandboxRenderer(props) {
    const frameRef = useRef(null);
    const readyRef = useRef(false);
    const dataRef = useRef(props.data);
    const [status, setStatus] = useState('loading');
    const [errMsg, setErrMsg] = useState('');
    dataRef.current = props.data;

    function sendRender() {
      const frame = frameRef.current;
      if (!frame || !frame.contentWindow) return;
      frame.contentWindow.postMessage({
        source: 'superagent-host',
        type: 'render',
        data: dataRef.current || {},
        title: props.title || '',
      }, '*');
    }

    useEffect(function () {
      function onMessage(ev) {
        const frame = frameRef.current;
        if (!frame || ev.source !== frame.contentWindow) return;
        const msg = ev.data || {};
        if (msg.source !== 'superagent-renderer') return;
        if (msg.type === 'ready') {
          readyRef.current = true;
          setStatus('rendering');
          sendRender();
        } else if (msg.type === 'rendered') {
          setStatus('rendered');
        } else if (msg.type === 'error') {
          setStatus('error');
          setErrMsg(String(msg.message || 'renderer error'));
        }
      }
      window.addEventListener('message', onMessage);
      return function () { window.removeEventListener('message', onMessage); };
    }, []);

    useEffect(function () {
      if (readyRef.current) {
        sendRender();
      }
    }, [props.data]);

    // The plugin server assembles a self-contained bundle.html (inline CSS/JS,
    // own CSP) so the sandboxed iframe needs no subresource requests and avoids
    // both parent CSP (script-src 'self') and Chromium ORB blocking.
    const src = API_BASE + '/renderers/' + encodeURIComponent(props.type) + '/' + encodeURIComponent(props.version) + '/bundle.html';
    return h('div', null,
      h('iframe', {
        ref: frameRef,
        className: 'sa-renderer-frame',
        sandbox: 'allow-scripts',
        src: src,
        title: '动态交付物渲染器：' + (props.type || ''),
        onLoad: function () {
          // Handshake race guard: renderer.js may post "ready" before React
          // attaches the parent message listener. Load fires after scripts run.
          setTimeout(sendRender, 80);
          setTimeout(sendRender, 500);
        },
      }),
      status === 'loading' ? h('div', {className: 'sa-sub', style: {marginTop: '4px'}}, '加载动态渲染器…') : null,
      status === 'error' ? h('div', {className: 'sa-error', style: {marginTop: '6px'}}, '动态渲染器错误：' + errMsg) : null
    );
  }

  function BuiltinPreview(props) {
    const detail = props.detail;
    const deliverable = detail.deliverable || {};
    const type = deliverable.type || 'generic';
    const artifacts = detail.artifacts || [];
    const [selectedId, setSelectedId] = useState(deliverable.primary_artifact_id || (artifacts[0] && artifacts[0].id) || null);
    useEffect(function () {
      const ids = artifacts.map(function (a) { return a.id; });
      if (!selectedId || ids.indexOf(selectedId) < 0) {
        setSelectedId(deliverable.primary_artifact_id || (artifacts[0] && artifacts[0].id) || null);
      }
    }, [detail.root && detail.root.id]);
    const selected = artifacts.find(function (a) { return a.id === selectedId; }) || artifacts[0] || null;
    const textState = useArtifactText(type === 'report' || type === 'code' || type === 'json' || type === 'generic' || type === 'spreadsheet' ? (selected && selected.id) : null);

    if (!artifacts.length) {
      return h('div', {className: 'sa-muted'}, '该任务没有产物文件');
    }
    const isMarkdown = selected && (/\.(md|markdown|rst|txt)$/i.test(selected.name || '') || /markdown/.test(selected.media_type || ''));
    const isHtml = selected && /\.html?$/i.test(selected.name || '');

    if (type === 'report') {
      return h('div', {className: 'sa-deliv-preview'},
        h('div', {className: 'sa-section-title'}, '报告预览'),
        textState.loading ? h('div', {className: 'sa-muted'}, '加载内容…') : null,
        textState.error ? h('div', {className: 'sa-error'}, textState.error) : null,
        (!textState.loading && !textState.error) ? h('div', null,
          isMarkdown ? h('div', {className: 'sa-md', dangerouslySetInnerHTML: {__html: renderMarkdownLite(textState.text)}})
            : h('pre', {className: 'sa-pre', style: {maxHeight: '420px'}}, textState.text.slice(0, 60000))
        ) : null,
        isHtml ? h('div', {className: 'sa-sub', style: {marginTop: '4px'}}, 'HTML 报告当前以源码方式预览；下载后可完整打开。') : null
      );
    }
    if (type === 'code') {
      return h('div', {className: 'sa-deliv-preview'},
        h('div', {className: 'sa-section-title'}, '代码 / 文件 (' + artifacts.length + ')'),
        h('div', {style: {maxHeight: '140px', overflowY: 'auto', marginBottom: '6px'}}, artifacts.map(function (a) {
          return h('button', {
            key: a.id,
            type: 'button',
            className: 'sa-file-btn' + (selected && a.id === selected.id ? ' is-active' : ''),
            onClick: function () { setSelectedId(a.id); },
          }, a.name || a.id);
        })),
        selected ? h('div', {className: 'sa-between', style: {marginBottom: '4px'}},
          h('span', {className: 'sa-sub sa-mono'}, selected.name),
          h('a', {className: 'sa-link', href: API_BASE + '/artifacts/' + encodeURIComponent(selected.id) + '/file', download: selected.name || '', style: {fontSize: '12px'}}, '下载此文件')
        ) : null,
        textState.loading ? h('div', {className: 'sa-muted'}, '加载源码…') : null,
        textState.error ? h('div', {className: 'sa-error'}, textState.error) : null,
        (!textState.loading && !textState.error) ? h('pre', {className: 'sa-pre sa-code', style: {maxHeight: '360px'}}, textState.text.slice(0, 80000)) : null,
        detail.deployment ? h('div', {className: 'sa-section', style: {marginTop: '8px'}},
          h('div', {className: 'sa-section-title'}, '部署状态'),
          h('div', {className: 'sa-row'},
            h('span', {className: 'sa-pill', style: statusStyle('#22c55e', '14')}, detail.deployment.status || 'unknown'),
            detail.deployment.url ? h('a', {className: 'sa-link', href: detail.deployment.url, target: '_blank', rel: 'noopener'}, detail.deployment.url) : null
          )
        ) : null
      );
    }
    if (type === 'json') {
      return h('div', {className: 'sa-deliv-preview'},
        h('div', {className: 'sa-section-title'}, 'JSON 数据'),
        h('pre', {className: 'sa-pre', style: {maxHeight: '420px'}}, textState.text.slice(0, 80000))
      );
    }
    return h('div', {className: 'sa-deliv-preview'},
      h('div', {className: 'sa-section-title'}, '文件预览'),
      h('div', {className: 'sa-muted', style: {fontSize: '12px'}}, '该内置类型暂只提供文件信息与下载；动态类型会由 Agent 生成专用渲染器。'),
      selected ? h('div', {className: 'sa-row', style: {marginTop: '6px'}},
        h('a', {className: 'sa-btn', href: API_BASE + '/artifacts/' + encodeURIComponent(selected.id) + '/file', download: selected.name || ''}, '下载 ' + (selected.name || '文件'))
      ) : null
    );
  }

  function DeliverableDetail(props) {
    const rootId = props.rootId;
    const [detail, setDetail] = useState(null);
    const [error, setError] = useState('');
    const [loading, setLoading] = useState(true);
    useEffect(function () {
      if (!rootId) {
        setDetail(null);
        return undefined;
      }
      let alive = true;
      async function load() {
        try {
          const data = await api('/deliverables/' + encodeURIComponent(rootId));
          if (!alive) return;
          setDetail(data);
          setError('');
          setLoading(false);
        } catch (e) {
          if (alive) {
            setError(String(e.message || e));
            setLoading(false);
          }
        }
      }
      setLoading(true);
      setDetail(null);
      load();
      const timer = setInterval(load, 2500);
      return function () { alive = false; clearInterval(timer); };
    }, [rootId]);

    if (loading) return h('div', {className: 'sa-muted'}, '加载交付物详情…');
    if (error && !detail) return h('div', {className: 'sa-error'}, error);
    if (!detail) return null;
    const root = detail.root || {};
    const deliverable = detail.deliverable || {};
    const renderer = deliverable.renderer || {};
    const type = deliverable.type || 'generic';
    const artifacts = detail.artifacts || [];
    const isDynamic = type !== 'report' && type !== 'code' && type !== 'json' && type !== 'generic' && type !== 'spreadsheet' && type !== 'image' && type !== 'archive' && type !== 'pdf' && type !== 'presentation';
    const zipHref = API_BASE + '/deliverables/' + encodeURIComponent(rootId) + '/bundle.zip';
    return h('div', null,
      h('div', {className: 'sa-card'},
        h('div', {className: 'sa-between', style: {alignItems: 'flex-start'}},
          h('div', {style: {minWidth: 0}},
            h('div', {className: 'sa-row', style: {marginBottom: '2px'}},
              h(KindBadge, {kind: type, label: deliverable.kind_label || type}),
              root.ticket_code ? h('span', {className: 'sa-sub'}, root.ticket_code) : null
            ),
            h('div', {style: {fontWeight: 700, fontSize: '14px', wordBreak: 'break-word'}}, root.title || deliverable.title || '交付物'),
            h('div', {className: 'sa-sub'}, [root.requester_name ? '发起人 ' + root.requester_name : '', root.created_at ? formatTime(root.created_at) : ''].filter(Boolean).join(' · '))
          ),
          h(RootPill, {state: root.state})
        ),
        root.summary ? h('div', {style: {fontSize: '12px', whiteSpace: 'pre-wrap', wordBreak: 'break-word', marginTop: '6px'}}, root.summary) : null,
        h('div', {className: 'sa-card-actions'},
          h('a', {className: 'sa-btn sa-btn-primary', href: zipHref, download: (root.ticket_code || rootId) + '-bundle.zip'}, '下载全部 ZIP'),
          artifacts.slice(0, 3).map(function (a) {
            return h('a', {key: 'dl-' + a.id, className: 'sa-btn', href: API_BASE + '/artifacts/' + encodeURIComponent(a.id) + '/file', download: a.name || ''}, '下载 ' + (a.name || '文件'));
          })
        ),
        (root.checks && root.checks.length) ? h('div', {className: 'sa-section'},
          h('div', {className: 'sa-section-title'}, 'Checks (' + root.checks.filter(function (c) { return c.passed; }).length + '/' + root.checks.length + ')'),
          h(ChecksList, {checks: root.checks})
        ) : null
      ),
      error ? h('div', {className: 'sa-error'}, error) : null,
      h('div', {className: 'sa-card'},
        h('div', {className: 'sa-between'},
          h('div', {className: 'sa-section-title', style: {marginBottom: 0}}, '交付物预览'),
          renderer.status ? h('span', {className: 'sa-sub'}, renderer.status === 'builtin' ? '内置视图' : renderer.status === 'promoted' ? '内置动态渲染器' : renderer.status === 'experimental' ? '实验性动态渲染器' : renderer.status === 'generating' ? '正在生成渲染器…' : renderer.status === 'failed' ? '渲染器生成失败' : '暂无专用渲染器') : null
        ),
        (isDynamic && renderer.status === 'generating') ? h('div', {className: 'sa-job'},
          h('div', {className: 'sa-row'}, h('span', {className: 'sa-spinner'}), h('strong', null, '检测到新交付物类型「' + (deliverable.kind_label || type) + '」')),
          h('div', {style: {marginTop: '4px'}}, 'Agent 正在读取样例、推理展示方式并生成 extractor + 沙箱渲染器；通常需要 30–120 秒，完成后这里会自动切换为专用预览。')
        ) : null,
        (isDynamic && renderer.status === 'failed') ? h('div', {className: 'sa-error', style: {marginTop: '6px'}},
          '渲染器生成失败' + (renderer.job && renderer.job.error ? '：' + renderer.job.error : '')
        ) : null,
        (isDynamic && renderer.available && renderer.version) ? h('div', null,
          h(SandboxRenderer, {
            type: deliverable.renderer.type,
            version: deliverable.renderer.version,
            data: deliverable.data,
            title: root.title || deliverable.title,
          }),
          deliverable.extractor_error ? h('div', {className: 'sa-error', style: {marginTop: '6px'}}, deliverable.extractor_error) : null,
          h('div', {className: 'sa-sub', style: {marginTop: '4px', fontSize: '11px'}},
            '沙箱 iframe 渲染 · renderer ' + renderer.type + '@' + renderer.version + ' · sandbox=allow-scripts（无同源/无网络/无凭据）'
          )
        ) : null,
        (isDynamic && renderer.status === 'missing' && artifacts.length) ? h('div', null,
          h('div', {className: 'sa-muted', style: {fontSize: '12px', marginTop: '6px'}}, '该类型暂无专用渲染器，当前显示通用文件视图。'),
          h(BuiltinPreview, {detail: detail})
        ) : null,
        (!isDynamic) ? h(BuiltinPreview, {detail: detail}) : null
      )
    );
  }

  function DeliverablesPanel(props) {
    const channelId = props.channelId;
    const [items, setItems] = useState([]);
    const [loading, setLoading] = useState(true);
    const [error, setError] = useState('');
    const [scope, setScope] = useState('channel');
    const [kindFilter, setKindFilter] = useState('all');
    const [query, setQuery] = useState('');
    const [selectedId, setSelectedId] = useState(null);
    const [reloadTick, setReloadTick] = useState(0);

    useEffect(function () {
      let alive = true;
      async function load(showLoading) {
        try {
          const data = await api('/deliverables');
          if (!alive) return;
          setItems(data.deliverables || []);
          setError('');
        } catch (e) {
          if (alive) setError(String(e.message || e));
        } finally {
          if (alive && showLoading) setLoading(false);
        }
      }
      load(true);
      const timer = setInterval(function () { load(false); }, 3000);
      return function () { alive = false; clearInterval(timer); };
    }, [reloadTick]);

    const kinds = useMemo(function () {
      const set = {};
      items.forEach(function (it) { set[it.kind] = it.kind_label || it.kind; });
      return Object.keys(set).map(function (k) { return {kind: k, label: set[k]}; });
    }, [items]);

    const visible = useMemo(function () {
      const q = query.trim().toLowerCase();
      return items.filter(function (it) {
        if (scope === 'channel' && channelId && (it.origin || {}).channel_id !== channelId) return false;
        if (kindFilter !== 'all' && it.kind !== kindFilter) return false;
        if (q) {
          const hay = [it.title || '', it.ticket_code || '', (it.primary && it.primary.name) || '', it.kind_label || ''].join(' ').toLowerCase();
          if (hay.indexOf(q) < 0) return false;
        }
        return true;
      });
    }, [items, scope, channelId, kindFilter, query]);
    const visibleKey = visible.map(function (x) { return x.root_id; }).join(',');

    useEffect(function () {
      if (!visible.length) {
        if (selectedId) setSelectedId(null);
        return;
      }
      if (!selectedId || !visible.some(function (x) { return x.root_id === selectedId; })) {
        setSelectedId(visible[0].root_id);
      }
    }, [visibleKey, scope, kindFilter, query]);

    return h('div', null,
      error ? h('div', {className: 'sa-error'}, error) : null,
      h('div', {className: 'sa-row', style: {justifyContent: 'space-between', marginBottom: '8px'}},
        h('div', {className: 'sa-tabs'},
          h('button', {type: 'button', className: 'sa-tab' + (scope === 'channel' ? ' is-active' : ''), onClick: function () { setScope('channel'); }}, '当前频道'),
          h('button', {type: 'button', className: 'sa-tab' + (scope === 'all' ? ' is-active' : ''), onClick: function () { setScope('all'); }}, '全部')
        ),
        h('span', {className: 'sa-sub'}, visible.length + ' 个交付物')
      ),
      h('div', {className: 'sa-row', style: {marginBottom: '8px'}},
        h('input', {
          type: 'search',
          placeholder: '搜索标题 / 工单 / 文件…',
          value: query,
          onChange: function (e) { setQuery(e.target.value); },
          style: {flex: '1 1 140px', minWidth: '0', padding: '5px 7px', borderRadius: '6px', border: '1px solid rgba(128,128,128,.35)', background: 'transparent', color: 'inherit', fontSize: '12px'},
        }),
        h('button', {type: 'button', className: 'sa-btn', onClick: function () { setReloadTick(function (x) { return x + 1; }); }}, '刷新')
      ),
      h('div', {className: 'sa-row', style: {marginBottom: '8px', gap: '4px'}},
        h('button', {type: 'button', className: 'sa-tab sa-kind-badge' + (kindFilter === 'all' ? ' is-active' : ''), style: kindFilter === 'all' ? {borderColor: 'var(--button-bg, #166de0)', background: 'rgba(22,109,224,.12)'} : null, onClick: function () { setKindFilter('all'); }}, '全部'),
        kinds.map(function (k) {
          const active = kindFilter === k.kind;
          const color = KIND_COLORS[k.kind] || '#64748b';
          return h('button', {
            key: 'kind-' + k.kind,
            type: 'button',
            className: 'sa-tab sa-kind-badge',
            style: active ? statusStyle(color, '22') : statusStyle(color, '08'),
            onClick: function () { setKindFilter(k.kind); },
          }, k.label);
        })
      ),
      loading ? h('div', {className: 'sa-muted'}, '加载交付物…') : null,
      (!loading && !visible.length) ? h('div', {className: 'sa-card sa-muted'},
        scope === 'channel' ? '当前频道暂无交付物。在频道里 @planner 生成带文件的任务后可在这里查看。' : '暂无交付物。'
      ) : null,
      visible.length ? h('div', {style: {maxHeight: '210px', overflowY: 'auto', marginBottom: '10px'}}, visible.map(function (it) {
        const renderer = it.renderer || {};
        const statusText = renderer.status === 'generating' ? '生成渲染器中…' : renderer.status === 'experimental' ? '动态渲染' : renderer.status === 'promoted' || renderer.status === 'builtin' ? '内置' : renderer.status === 'failed' ? '渲染器失败' : '';
        return h('button', {
          key: it.root_id,
          type: 'button',
          className: 'sa-deliv-item' + (it.root_id === selectedId ? ' is-selected' : ''),
          onClick: function () { setSelectedId(it.root_id); },
        },
        h('div', {className: 'sa-between'},
          h('span', {className: 'sa-row', style: {minWidth: 0, gap: '5px'}},
            h(KindBadge, {kind: it.kind, label: it.kind_label}),
            h('span', {className: 'sa-ellipsis', style: {fontWeight: 600, fontSize: '12px'}}, it.title || it.root_id)
          ),
          h(RootPill, {state: it.state})
        ),
        h('div', {className: 'sa-between', style: {marginTop: '3px'}},
          h('span', {className: 'sa-sub sa-ellipsis'}, [it.ticket_code, it.origin && it.origin.channel_name, (it.primary && it.primary.name) || ''].filter(Boolean).join(' · ')),
          h('span', {className: 'sa-sub'}, (it.artifact_count || 0) + ' 个文件' + (statusText ? ' · ' + statusText : ''))
        ));
      })) : null,
      selectedId ? h(DeliverableDetail, {rootId: selectedId}) : null
    );
  }

  function SuperAgentSidebar(props) {
    const storeChannel = useCurrentChannel();
    const channel = storeChannel || props.channel || null;
    const channelId = channel && channel.id;
    const [panelTab, setPanelTab] = useState('tasks');
    const [roots, setRoots] = useState([]);
    const [loading, setLoading] = useState(true);
    const [error, setError] = useState('');
    const [scope, setScope] = useState('channel');
    const [selectedId, setSelectedId] = useState(null);
    const [detail, setDetail] = useState(null);
    const [detailLoading, setDetailLoading] = useState(false);
    const [pickedNodeKey, setPickedNodeKey] = useState(null);
    const [busyAction, setBusyAction] = useState('');
    const [actionMsg, setActionMsg] = useState(null);
    const [refreshTick, setRefreshTick] = useState(0);

    useEffect(function () {
      let alive = true;
      async function load(showLoading) {
        try {
          const data = await api('/roots');
          if (!alive) return;
          setRoots(data.roots || []);
          setError('');
        } catch (e) {
          if (alive) setError(String(e.message || e));
        } finally {
          if (alive && showLoading) setLoading(false);
        }
      }
      load(true);
      setRefreshTick(function (x) { return x + 1; });
      const timer = setInterval(function () { load(false); }, 2500);
      return function () { alive = false; clearInterval(timer); };
    }, []);

    const visibleRoots = useMemo(function () {
      if (scope === 'channel' && channelId) {
        return roots.filter(function (r) { return r.origin && r.origin.channel_id === channelId; });
      }
      return roots;
    }, [roots, scope, channelId]);
    const visibleKey = visibleRoots.map(function (r) { return r.id; }).join(',');

    useEffect(function () {
      if (!visibleRoots.length) {
        if (selectedId) {
          setSelectedId(null);
          setDetail(null);
        }
        return;
      }
      if (!selectedId || !visibleRoots.some(function (r) { return r.id === selectedId; })) {
        setSelectedId(visibleRoots[0].id);
        setPickedNodeKey(null);
        setDetail(null);
      }
    }, [visibleKey, scope, channelId]);

    useEffect(function () {
      if (!selectedId) {
        setDetail(null);
        return undefined;
      }
      let alive = true;
      let timer = null;
      async function load() {
        try {
          const data = await api('/roots/' + encodeURIComponent(selectedId));
          if (!alive) return;
          setDetail(data);
          setError('');
          setDetailLoading(false);
        } catch (e) {
          if (alive) {
            setError(String(e.message || e));
            setDetailLoading(false);
          }
        }
      }
      setDetailLoading(true);
      load();
      timer = setInterval(load, 2000);
      return function () { alive = false; if (timer) clearInterval(timer); };
    }, [selectedId, refreshTick]);

    function selectRoot(id) {
      setSelectedId(id);
      setPickedNodeKey(null);
      setDetail(null);
      setActionMsg(null);
    }

    function onSelectNode(key) {
      setPickedNodeKey(key);
    }

    async function onAction(action, text) {
      if (!selectedId) return;
      setBusyAction(action);
      setActionMsg(null);
      try {
        const res = await api('/actions', {
          method: 'POST',
          body: JSON.stringify({root_id: selectedId, action: action, text: text || ''}),
        });
        setActionMsg({ok: true, text: res.message || '已完成'});
        setRefreshTick(function (x) { return x + 1; });
      } catch (e) {
        setActionMsg({ok: false, text: String(e.message || e)});
      } finally {
        setBusyAction('');
      }
    }

    function reload() {
      setRefreshTick(function (x) { return x + 1; });
    }

    return h('div', {className: 'sa-root'},
      h('style', null, STYLE),
      h('div', {className: 'sa-top'},
        h('div', null,
          h('div', {className: 'sa-title'}, 'Super Agent'),
          h('div', {className: 'sa-sub'}, channel && scope === 'channel' && panelTab === 'tasks' ? (originKindLabel(channel) + ' · 自动刷新中') : '自动刷新中')
        ),
        h('button', {type: 'button', className: 'sa-btn', onClick: reload, title: '立即刷新'}, '刷新')
      ),
      h('div', {className: 'sa-main-tabs'},
        h('button', {type: 'button', className: 'sa-main-tab' + (panelTab === 'tasks' ? ' is-active' : ''), onClick: function () { setPanelTab('tasks'); }}, '任务'),
        h('button', {type: 'button', className: 'sa-main-tab' + (panelTab === 'deliverables' ? ' is-active' : ''), onClick: function () { setPanelTab('deliverables'); }}, '交付物')
      ),
      panelTab === 'tasks' ? h('div', null,
        error ? h('div', {className: 'sa-error'}, error) : null,
        h('div', {className: 'sa-row', style: {justifyContent: 'space-between', marginBottom: '8px'}},
          h('div', {className: 'sa-tabs'},
            h('button', {type: 'button', className: 'sa-tab' + (scope === 'channel' ? ' is-active' : ''), onClick: function () { setScope('channel'); }}, '当前频道'),
            h('button', {type: 'button', className: 'sa-tab' + (scope === 'all' ? ' is-active' : ''), onClick: function () { setScope('all'); }}, '全部任务')
          ),
          h('span', {className: 'sa-sub'}, visibleRoots.length + ' 个任务')
        ),
        loading ? h('div', {className: 'sa-muted'}, '加载中…') : null,
        (!loading && !visibleRoots.length) ? h('div', {className: 'sa-card sa-muted'},
          scope === 'channel' ? '当前频道暂无 Super Agent 任务。在频道 @planner 发一条任务消息即可，任务会自动出现在这里。' : '暂无 Super Agent 任务。'
          ) : null,
        visibleRoots.length ? h('div', {className: 'sa-list'}, visibleRoots.map(function (r) {
          return h(TaskRow, {key: r.id, root: r, selected: r.id === selectedId, onClick: function () { selectRoot(r.id); }});
        })) : null,
        (selectedId && !detail && detailLoading) ? h('div', {className: 'sa-muted'}, '加载任务详情…') : null,
        detail ? h(TaskDetail, {
          detail: detail,
          pickedNodeKey: pickedNodeKey,
          onSelectNode: onSelectNode,
          busyAction: busyAction,
          actionMsg: actionMsg,
          onAction: onAction,
        }) : null
      ) : h(DeliverablesPanel, {channel: channel, channelId: channelId})
    );
  }

  function originKindLabel(channel) {
    if (!channel) return '当前频道';
    if (channel.type === 'D') return '私聊';
    return '当前频道';
  }

  function HeaderIcon() {
    return h('svg', {
      width: 18, height: 18, viewBox: '0 0 24 24', fill: 'none',
      stroke: 'currentColor', strokeWidth: 1.8, strokeLinecap: 'round', strokeLinejoin: 'round',
      role: 'img', 'aria-label': 'Super Agent 任务',
    },
    h('title', null, 'Super Agent 任务'),
    h('circle', {cx: 5, cy: 12, r: 2.5}),
    h('circle', {cx: 18, cy: 6, r: 2.5}),
    h('circle', {cx: 18, cy: 18, r: 2.5}),
    h('path', {d: 'M7.2 11 15.8 7M7.2 13 15.8 17'})
    );
  }

  function makeHeaderButton(store, toggleAction) {
    return function SuperAgentHeaderButton() {
      return h('button', {
        type: 'button',
        className: 'sa-header-btn',
        title: 'Super Agent 任务',
        'aria-label': 'Super Agent 任务',
        onClick: function () {
          if (toggleAction) {
            store.dispatch(toggleAction);
          }
        },
        style: {
          display: 'inline-flex', alignItems: 'center', gap: '4px',
          height: '26px', padding: '0 8px', border: '1px solid rgba(128,128,128,.4)',
          borderRadius: '6px', background: 'transparent', color: 'inherit',
          fontSize: '12px', fontWeight: 600, cursor: 'pointer', whiteSpace: 'nowrap',
        },
      },
      h(HeaderIcon),
      h('span', null, 'Super Agent')
      );
    };
  }

  class PluginClass {
    initialize(registry, store) {
      try {
        const title = 'Super Agent 任务';
        let rhs = null;
        if (registry.registerRightHandSidebarComponent) {
          rhs = registry.registerRightHandSidebarComponent(SuperAgentSidebar, title);
        }
        const toggle = rhs && rhs.toggleRHSPlugin;
        const action = function () {
          if (toggle) {
            store.dispatch(toggle);
          }
        };
        if (registry.registerChannelHeaderButtonAction) {
          registry.registerChannelHeaderButtonAction(h(HeaderIcon), action, title, '查看任务的 DAG、产物与工具调用');
        }
        if (registry.registerChannelHeaderIcon) {
          registry.registerChannelHeaderIcon(makeHeaderButton(store, toggle));
        }
        if (registry.registerChannelHeaderMenuAction) {
          registry.registerChannelHeaderMenuAction(title, action);
        }
      } catch (e) {
        console.error('[super-agent] initialize failed', e);
      }
    }

    uninitialize() {}
  }

  window.registerPlugin(PLUGIN_ID, new PluginClass());
})();
