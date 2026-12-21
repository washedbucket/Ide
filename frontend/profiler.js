// This file shows profiling results. It draws a flame graph and a call tree, a table of statistics and some hints. It can start a profile, open or compare saved snapshots, show a system monitor, and show logs.
//
//
// - `fmt` and `color`: format values and pick colours for the graph.
// - `flame` and `callTree`: draw the flame graph and the call tree.
// - `statsTable` and `hints`: show totals and suggestions.
// - `showProfile(profile, title)`: displays one profile.
// - `startProfiling` and `openSnapshot`: start a profile and load a saved one.
// - `compareSnapshots`: shows the difference between two saved profiles.
// - `systemMonitor` and `showLogs`: show live system figures and log output.
// - `profilerCommands`: the commands for these views.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, basename } from './core.js';
import * as E from './editor.js';

const runs = new Map();

function fmt(v, unit) {
  if (unit === 'bytes') return v >= 1048576 ? `${(v / 1048576).toFixed(1)} MB` : v >= 1024 ? `${(v / 1024).toFixed(1)} KB` : `${v} B`;
  if (unit === 'µs') return v >= 1e6 ? `${(v / 1e6).toFixed(2)} s` : v >= 1000 ? `${(v / 1000).toFixed(1)} ms` : `${v} µs`;
  return `${v} ${unit}`;
}

function color(name) {
  let h = 0;
  for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  const lib = /^(std::|core::|alloc::|__|_|\[|<|java\.|jdk\.|sun\.|node:|\(|built-in|<frozen|lib)/.test(name);
  return lib ? `hsl(${200 + (h % 40)}, 25%, ${45 + (h % 15)}%)` : `hsl(${10 + (h % 45)}, 75%, ${52 + (h % 12)}%)`;
}

function flame(host, profile, onSelect) {
  let focus = profile.root;
  const canvasWrap = el('div', { class: 'flame-wrap' });
  const crumbs = el('div', { class: 'row flame-crumbs' });
  const find = el('input', { placeholder: 'Highlight frames…', spellcheck: 'false', style: 'width:220px' });
  const path = [];
  const draw = () => {
    const W = Math.max(400, canvasWrap.clientWidth - 4);
    const rowH = 18;
    const q = find.value.toLowerCase();
    const svgNS = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(svgNS, 'svg');
    let maxDepth = 0;
    const items = [];
    const walk = (f, x, depth, w) => {
      if (w < 0.5) return;
      items.push({ f, x, depth, w });
      maxDepth = Math.max(maxDepth, depth);
      let cx = x;
      for (const c of f.children || []) {
        const cw = (c.value / Math.max(1, f.value)) * w;
        walk(c, cx, depth + 1, cw);
        cx += cw;
      }
    };
    walk(focus, 0, 0, W);
    svg.setAttribute('width', W);
    svg.setAttribute('height', (maxDepth + 1) * rowH);
    for (const it of items) {
      const g = document.createElementNS(svgNS, 'g');
      const r = document.createElementNS(svgNS, 'rect');
      r.setAttribute('x', it.x);
      r.setAttribute('y', it.depth * rowH);
      r.setAttribute('width', Math.max(0, it.w - 1));
      r.setAttribute('height', rowH - 1);
      r.setAttribute('fill', q && it.f.name.toLowerCase().includes(q) ? '#d946ef' : color(it.f.name));
      g.append(r);
      if (it.w > 40) {
        const t = document.createElementNS(svgNS, 'text');
        t.setAttribute('x', it.x + 3);
        t.setAttribute('y', it.depth * rowH + 13);
        t.setAttribute('class', 'flame-text');
        t.textContent = it.f.name.slice(0, Math.floor(it.w / 7));
        g.append(t);
      }
      const title = document.createElementNS(svgNS, 'title');
      title.textContent = `${it.f.name}\n${fmt(it.f.value, profile.unit)} (${((it.f.value / Math.max(1, profile.total)) * 100).toFixed(1)}%)`;
      g.append(title);
      g.addEventListener('click', () => {
        if (it.f === focus) return;
        path.push(focus);
        focus = it.f;
        onSelect?.(it.f);
        draw();
      });
      svg.append(g);
    }
    canvasWrap.replaceChildren(svg);
    crumbs.replaceChildren(el('button', { disabled: !path.length, onclick: () => ((focus = path.pop() || profile.root), draw()) }, '◀ Zoom out'), el('button', { disabled: focus === profile.root, onclick: () => ((path.length = 0), (focus = profile.root), draw()) }, 'Reset'), find, el('span', { class: 'muted small' }, `${focus.name} · ${fmt(focus.value, profile.unit)}`));
  };
  find.oninput = draw;
  host.append(crumbs, canvasWrap);
  requestAnimationFrame(draw);
  new ResizeObserver(() => draw()).observe(canvasWrap);
}

function callTree(host, profile) {
  const node = (f, depth) => {
    const kids = el('div', { hidden: depth > 1 });
    const pct = ((f.value / Math.max(1, profile.total)) * 100).toFixed(1);
    const tw = el('span', { class: 'twist' }, f.children?.length ? (depth > 1 ? '▸' : '▾') : ' ');
    const row = el('div', { class: 'ct-row', style: `padding-left:${depth * 14}px`, onclick: () => {
      if (!f.children?.length) return;
      if (!kids.childElementCount) kids.append(...f.children.slice(0, 200).map((c) => node(c, depth + 1)));
      kids.hidden = !kids.hidden;
      tw.textContent = kids.hidden ? '▸' : '▾';
    } }, tw, el('span', { class: 'ct-pct' }, `${pct}%`), el('span', { class: 'ct-val muted' }, fmt(f.value, profile.unit)), el('span', { class: 'ct-name', ondblclick: (e) => (e.stopPropagation(), openFrame(f.name)) }, f.name));
    if (depth <= 1 && f.children?.length) kids.append(...f.children.slice(0, 200).map((c) => node(c, depth + 1)));
    return el('div', {}, row, kids);
  };
  host.append(el('div', { class: 'ct scroll mono' }, ...profile.root.children.map((c) => node(c, 0))));
}

function statsTable(host, profile) {
  let sortKey = 'self_value';
  const table = el('div', { class: 'scroll' });
  const render = () => {
    const rows = [...profile.stats].sort((a, b) => b[sortKey] - a[sortKey]).slice(0, 1000);
    const th = (k, label) => el('th', { style: 'cursor:pointer', onclick: () => ((sortKey = k), render()) }, label + (sortKey === k ? ' ▾' : ''));
    table.replaceChildren(el('table', { class: 'prof-table mono' }, el('tr', {}, el('th', {}, 'Function'), th('self_value', 'Self'), th('total_value', 'Total'), th('calls', 'Calls')), ...rows.map((s) => el('tr', { ondblclick: () => openFrame(s.name) }, el('td', {}, s.name), el('td', {}, `${fmt(s.self_value, profile.unit)} (${((s.self_value / Math.max(1, profile.total)) * 100).toFixed(1)}%)`), el('td', {}, fmt(s.total_value, profile.unit)), el('td', {}, s.calls ? String(s.calls) : '')))));
  };
  render();
  host.append(table);
}

async function openFrame(name) {
  const m = /\(([^():]+):(\d+)\)\s*$/.exec(name) || /([\w./\\-]+\.\w+):(\d+)/.exec(name);
  if (m) {
    const files = state.files || (await invoke('project_files').catch(() => []));
    const hit = files.find((f) => f.replace(/\\/g, '/').endsWith('/' + m[1]));
    if (hit) return hooks.openFile(hit, +m[2], 1, 0);
  }
  const fn = name.replace(/\s*\(.*$/, '').split(/::|\./).pop();
  const syms = await invoke('workspace_symbols', { query: fn }).catch(() => []);
  const s = syms.find((x) => x.name === fn);
  if (s) hooks.openFile(s.path, s.line, s.col, s.name.length);
  else toast(`${fn} is not in this project.`);
}

function hints(profile) {
  const out = [];
  const top = profile.stats[0];
  if (top && top.self_value / Math.max(1, profile.total) > 0.3) out.push(`${top.name} alone takes ${((top.self_value / profile.total) * 100).toFixed(0)}% of the time; optimize or cache it first.`);
  const gc = profile.stats.filter((s) => /gc|garbage|GC_|collect/i.test(s.name)).reduce((a, s) => a + s.self_value, 0);
  if (gc / Math.max(1, profile.total) > 0.1) out.push(`Garbage collection uses ${((gc / profile.total) * 100).toFixed(0)}% of samples; reduce allocations in hot loops.`);
  const alloc = profile.stats.filter((s) => /malloc|alloc|realloc|memcpy|clone|to_string|__new__|copy/i.test(s.name)).reduce((a, s) => a + s.self_value, 0);
  if (alloc / Math.max(1, profile.total) > 0.15) out.push(`Allocation and copying take ${((alloc / profile.total) * 100).toFixed(0)}%; reuse buffers or pass references.`);
  const locks = profile.stats.filter((s) => /lock|mutex|futex|wait|park|synchronized|acquire/i.test(s.name)).reduce((a, s) => a + s.self_value, 0);
  if (locks / Math.max(1, profile.total) > 0.1) out.push(`Lock waiting shows up in ${((locks / profile.total) * 100).toFixed(0)}% of samples; check lock contention.`);
  const io = profile.stats.filter((s) => /read|write|recv|send|poll|select|epoll|socket/i.test(s.name)).reduce((a, s) => a + s.self_value, 0);
  if (io / Math.max(1, profile.total) > 0.25) out.push(`I/O dominates (${((io / profile.total) * 100).toFixed(0)}%); the program is waiting rather than computing.`);
  return out;
}

export function showProfile(profile, title) {
  hooks.openPage(`profile:${profile.created}:${Math.random()}`, title || `Profile · ${profile.label}`, '🔥', (dom) => {
    let mode = profile.text ? 'text' : 'flame';
    const body = el('div', { class: 'prof-body' });
    const tabs = el('div', { class: 'http-tabs' });
    const render = () => {
      tabs.replaceChildren(...[profile.text ? ['text', 'Report'] : null, profile.root.children.length ? ['flame', 'Flame Graph'] : null, profile.root.children.length ? ['tree', 'Call Tree'] : null, profile.stats.length ? ['stats', 'Method Statistics'] : null].filter(Boolean).map(([m, label]) => el('button', { class: mode === m ? 'active' : '', onclick: () => ((mode = m), render()) }, label)), el('span', { class: 'muted small' }, `${profile.kind} · total ${fmt(profile.total, profile.unit)}`));
      body.replaceChildren();
      if (mode === 'text') body.append(el('pre', { class: 'http-pre' }, profile.text));
      if (mode === 'flame') flame(body, profile);
      if (mode === 'tree') callTree(body, profile);
      if (mode === 'stats') statsTable(body, profile);
    };
    const h = hints(profile);
    dom.append(el('div', { class: 'http-page' }, tabs, h.length ? el('div', { class: 'prof-hints' }, ...h.map((x) => el('div', {}, `💡 ${x}`))) : null, body));
    render();
  });
}

async function startProfiling() {
  if (!state.root) return toast('Open a folder first.');
  const tools = await invoke('profile_tools').catch(() => []);
  const t = activeTab();
  const id = t?.doc?.info?.id || '';
  const preferred = id === 'python' ? ['pyspy', 'cprofile'] : /javascript|typescript/.test(id) ? ['node'] : id === 'java' ? ['jfr'] : id === 'go' ? ['gotest', 'perf'] : ['perf', 'massif'];
  const tool = await quickPick(tools.sort((a, b) => (preferred.indexOf(b.id) + 1 || -1) - (preferred.indexOf(a.id) + 1 || -1)).map((x) => ({ label: x.label, detail: x.available ? '' : 'not installed', value: x })), 'Profiler');
  if (!tool) return;
  if (!tool.available) return toast(`${tool.label} is not installed.`, true);
  let pid = null;
  if (['pyspy', 'perf'].includes(tool.id) && (await quickPick([{ label: 'Launch a program', value: 'launch' }, { label: 'Attach to a running process', value: 'attach' }], 'Target')) === 'attach') {
    const list = await invoke('dap_processes').catch(() => []);
    const p = await quickPick(list.map((x) => ({ label: `${x.pid}  ${x.name}`, detail: x.command.slice(0, 100), value: x.pid })), 'Process');
    if (!p) return;
    pid = p;
  }
  let program = '';
  if (!pid) {
    const def = tool.id === 'gotest' ? './...' : t?.doc?.path || '';
    program = await prompt(tool.id === 'gotest' ? 'Package to profile' : 'Program or script to profile', def);
    if (!program) return;
  }
  const args = pid ? '' : (await prompt('Arguments (optional)', '')) || '';
  const duration = pid ? Number(await prompt('Seconds to record', '10')) || 10 : 0;
  await hooks.saveAll?.();
  let jid;
  try {
    jid = await invoke('profile_start', { request: { tool: tool.id, program, args: args ? args.match(/"[^"]*"|'[^']*'|\S+/g).map((a) => a.replace(/^["']|["']$/g, '')) : [], duration, pid } });
  } catch (e) {
    return toast(String(e), true);
  }
  runs.set(jid, tool);
  state.jobs.set(jid, {
    onExit: async () => {
      runs.delete(jid);
      try {
        const [p, saved] = await invoke('profile_result', { id: jid });
        showProfile(p, `${tool.label} · ${basename(program || String(pid))}`);
        toast(`Snapshot saved to ${rel(saved)}.`);
      } catch (e) {
        toast(String(e), true, 8000);
      }
    },
  });
}

async function openSnapshot() {
  const list = await invoke('profile_snapshots').catch(() => []);
  if (!list.length) return toast('No profiling snapshots yet.');
  const p = await quickPick(list.map((x) => ({ label: basename(x), value: x })), 'Profiling snapshots');
  if (!p) return;
  const prof = await invoke('profile_load', { path: p }).catch((e) => (toast(String(e), true), null));
  if (prof) showProfile(prof, basename(p));
}

async function compareSnapshots() {
  const list = await invoke('profile_snapshots').catch(() => []);
  if (list.length < 2) return toast('Record at least two snapshots first.');
  const a = await quickPick(list.map((x) => ({ label: basename(x), value: x })), 'Baseline snapshot');
  if (!a) return;
  const b = await quickPick(list.filter((x) => x !== a).map((x) => ({ label: basename(x), value: x })), 'Compare with');
  if (!b) return;
  const d = await invoke('profile_compare', { a, b }).catch((e) => (toast(String(e), true), null));
  if (!d) return;
  hooks.openPage(`profile-diff:${a}:${b}`, `${basename(a)} ↔ ${basename(b)}`, '±', (dom) => {
    dom.append(el('div', { class: 'scroll', style: 'padding:8px' }, el('table', { class: 'prof-table mono' }, el('tr', {}, el('th', {}, 'Function'), el('th', {}, 'Before'), el('th', {}, 'After'), el('th', {}, 'Change')), ...d.map((x) => el('tr', { ondblclick: () => openFrame(x.name) }, el('td', {}, x.name), el('td', {}, String(x.before)), el('td', {}, String(x.after)), el('td', { class: x.change > 0 ? 'sev-error' : 'git-A' }, `${x.change > 0 ? '+' : ''}${x.change}`))))));
  });
}

async function systemMonitor() {
  hooks.openPage('system-monitor', 'System Monitor', '📈', (dom, tab) => {
    const box = el('div', { class: 'scroll', style: 'padding:10px' });
    dom.append(box);
    const history = [];
    const tick = async () => {
      if (!dom.isConnected) return clearInterval(timer);
      const s = await invoke('sys_stats').catch(() => null);
      if (!s) return;
      history.push(s);
      if (history.length > 120) history.shift();
      const spark = (key, max) => {
        const w = 240;
        const h = 40;
        const pts = history.map((x, i) => `${(i / 119) * w},${h - (Math.min(max, x[key]) / Math.max(1, max)) * h}`).join(' ');
        const span = el('span');
        span.innerHTML = `<svg width="${w}" height="${h}" class="spark"><polyline fill="none" stroke="currentColor" points="${pts}"/></svg>`;
        return span;
      };
      const mem = s.rss_bytes / 1048576;
      box.replaceChildren(
        el('div', {}, el('b', {}, 'Memory: '), `${mem.toFixed(0)} MB`), spark('rss_bytes', Math.max(...history.map((x) => x.rss_bytes)) * 1.2),
        el('div', {}, el('b', {}, 'CPU: '), `${s.cpu_percent.toFixed(1)} %`), spark('cpu_percent', 100),
        el('div', {}, el('b', {}, 'Threads: '), String(s.threads), '  ·  ', el('b', {}, 'Background jobs: '), String(s.jobs), '  ·  ', el('b', {}, 'Debug sessions: '), String(s.debug_sessions)),
        el('div', {}, el('b', {}, 'Index: '), `${s.indexed_files} files, ${s.indexed_symbols} symbols`, '  ·  ', el('b', {}, 'Analysis cache: '), `${s.analysis_cache} files`),
        el('div', { class: 'row', style: 'gap:6px;margin-top:10px' }, el('button', { onclick: () => invoke('invalidate_caches').then(() => toast('Caches invalidated and the index is rebuilding.')) }, 'Invalidate Caches and Rebuild Index'), el('button', { onclick: () => hooks.runCommandBase('perf.logs') }, 'Show Logs')),
      );
    };
    const timer = setInterval(tick, 1000);
    tick();
  });
}

async function showLogs() {
  const lines = await invoke('app_logs').catch(() => []);
  hooks.openPage('app-logs:' + Date.now(), 'Cascade IDE Logs', '🧾', (dom) => {
    const host = el('div', { style: 'height:100%' });
    dom.append(host);
    E.readonlyView(host, lines.join('\n') || 'No log entries.', null);
  });
}

export function profilerCommands() {
  return {
    'profile.start': startProfiling,
    'profile.open': openSnapshot,
    'profile.compare': compareSnapshots,
    'perf.monitor': systemMonitor,
    'perf.logs': showLogs,
    'perf.invalidateCaches': () => invoke('invalidate_caches').then(() => toast('Caches invalidated and the index is rebuilding.'), (e) => toast(String(e), true)),
  };
}
