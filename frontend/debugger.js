// This file is the debugger panel. It keeps breakpoints per file, sends them to the debug adapter, starts or attaches a debug session, and offers the usual step, continue and stop controls. It also shows watch expressions, exception filters, function breakpoints, and a log of the adapter's output.
//
//
// - `sessions`, `current`, `watches`, `functionBreakpoints`: the debugger state.
// - `bpKey`, `persist`, `restore`: keep breakpoints between runs.
// - `dapBreakpoints` and `sendBreakpoints`: convert breakpoints to the adapter's format and send them for one file.
// - `toggle`, `editBreakpoint`, `breakpointMenu`: set and edit breakpoints from the gutter.
// - `adapterFor`: picks the debug adapter for a document's language.
// - `start` and `attach`: launch or attach a session.
// - `req` and `control`: send a request to the adapter and run a control command such as step or continue.
// - `smartStepInto`: steps into the single call on the current line when there is one.
// - `log`: writes to the debug console.

import { $, state, hooks, invoke, listen, toast, el, rel, activeTab, quickPick, prompt, confirmDialog, showMenu, basename } from './core.js';
import * as E from './editor.js';

const sessions = new Map();
let current = null;
const watches = [];
const renderers = [];
const labels = new Map();
let exceptionFilters = null;
const functionBreakpoints = [];
let execDoc = null;
let consoleBox = null;
let ui = null;

function bpKey() {
  return `cascade.breakpoints:${state.root || ''}`;
}

function persist() {
  try {
    const data = [...state.breakpoints].map(([path, m]) => [path, [...m].map(([line, bp]) => [line, { enabled: bp.enabled !== false, condition: bp.condition || '', hitCondition: bp.hitCondition || '', logMessage: bp.logMessage || '', temporary: !!bp.temporary }])]);
    localStorage.setItem(bpKey(), JSON.stringify({ data, watches, functionBreakpoints, exceptionFilters, renderers }));
  } catch {}
}

function restore() {
  try {
    const raw = JSON.parse(localStorage.getItem(bpKey()) || 'null');
    if (!raw) return;
    state.breakpoints = new Map(raw.data.map(([p, lines]) => [p, new Map(lines)]));
    watches.splice(0, watches.length, ...(raw.watches || []));
    functionBreakpoints.splice(0, functionBreakpoints.length, ...(raw.functionBreakpoints || []));
    exceptionFilters = raw.exceptionFilters || null;
    renderers.splice(0, renderers.length, ...(raw.renderers || []));
    for (const d of state.docs.values()) E.refreshBreakpoints(d);
  } catch {}
}

function dapBreakpoints(path) {
  return [...(state.breakpoints.get(path) || new Map())].filter(([, b]) => b.enabled !== false).map(([line, b]) => ({ line, ...(b.condition ? { condition: b.condition } : {}), ...(b.hitCondition ? { hitCondition: b.hitCondition } : {}), ...(b.logMessage ? { logMessage: b.logMessage } : {}) }));
}

async function sendBreakpoints(path) {
  for (const s of sessions.values()) {
    const r = await invoke('dap_request', { session: s.id, command: 'setBreakpoints', arguments: { source: { path, name: basename(path) }, breakpoints: dapBreakpoints(path) } }).catch(() => null);
    const map = state.breakpoints.get(path);
    if (r?.breakpoints && map) {
      const lines = [...map.keys()].filter((l) => map.get(l).enabled !== false);
      r.breakpoints.forEach((b, i) => {
        const bp = map.get(lines[i]);
        if (bp) bp.verified = b.verified !== false;
      });
      const d = state.docs.get(path);
      if (d) E.refreshBreakpoints(d);
    }
  }
  renderBreakpoints();
}

function toggle(doc, line) {
  if (!doc?.path) return;
  let map = state.breakpoints.get(doc.path);
  if (!map) state.breakpoints.set(doc.path, (map = new Map()));
  if (map.has(line)) map.delete(line);
  else map.set(line, { enabled: true });
  if (!map.size) state.breakpoints.delete(doc.path);
  E.refreshBreakpoints(doc);
  persist();
  sendBreakpoints(doc.path);
}

async function editBreakpoint(doc, line) {
  const map = state.breakpoints.get(doc.path) || new Map();
  const bp = map.get(line) || { enabled: true };
  const condition = await prompt(`Condition for line ${line} (empty for none)`, bp.condition || '');
  if (condition === null) return;
  const hitCondition = await prompt('Hit count condition, e.g. 5 or >= 3 (empty for none)', bp.hitCondition || '');
  if (hitCondition === null) return;
  const logMessage = await prompt('Log message instead of stopping; {expr} is evaluated (empty to stop)', bp.logMessage || '');
  if (logMessage === null) return;
  map.set(line, { ...bp, condition, hitCondition, logMessage });
  state.breakpoints.set(doc.path, map);
  E.refreshBreakpoints(doc);
  persist();
  sendBreakpoints(doc.path);
}

function breakpointMenu(view, line, e) {
  const doc = view.state.facet(E.docFacet);
  const map = state.breakpoints.get(doc.path);
  const bp = map?.get(line);
  showMenu(e.clientX, e.clientY, [
    bp ? ['Remove Breakpoint', () => toggle(doc, line)] : ['Add Breakpoint', () => toggle(doc, line)],
    ['Edit Condition / Hit Count / Log Message…', () => editBreakpoint(doc, line)],
    bp ? [bp.enabled === false ? 'Enable Breakpoint' : 'Disable Breakpoint', () => ((bp.enabled = bp.enabled === false), E.refreshBreakpoints(doc), persist(), sendBreakpoints(doc.path))] : null,
    ['Add Temporary Breakpoint (removed when hit)', () => {
      const m = state.breakpoints.get(doc.path) || new Map();
      m.set(line, { enabled: true, temporary: true });
      state.breakpoints.set(doc.path, m);
      E.refreshBreakpoints(doc);
      persist();
      sendBreakpoints(doc.path);
    }],
    ['Add Logpoint…', async () => {
      const msg = await prompt('Log message ({expr} is evaluated)', '');
      if (!msg) return;
      const m = state.breakpoints.get(doc.path) || new Map();
      m.set(line, { enabled: true, logMessage: msg });
      state.breakpoints.set(doc.path, m);
      E.refreshBreakpoints(doc);
      persist();
      sendBreakpoints(doc.path);
    }],
    current?.paused ? ['Run to Here', () => runToLine(doc.path, line)] : null,
  ]);
}

function log(text, cls = '') {
  if (!consoleBox) return;
  const stick = consoleBox.scrollTop + consoleBox.clientHeight >= consoleBox.scrollHeight - 20;
  consoleBox.append(el('div', { class: `dbg-line ${cls}` }, text));
  while (consoleBox.childElementCount > 3000) consoleBox.firstChild.remove();
  if (stick) consoleBox.scrollTop = consoleBox.scrollHeight;
}

function adapterFor(doc) {
  const id = doc?.info?.id || '';
  if (id === 'python') return 'python';
  if (id === 'go') return 'go';
  if (id === 'csharp') return 'csharp';
  if (id === 'java') return 'java';
  if (id === 'kotlin') return 'kotlin';
  if (['javascript', 'typescript', 'javascriptreact', 'typescriptreact'].includes(id)) return 'node';
  return 'lldb';
}

async function start(opts = {}) {
  if (!state.root) return toast('Open a folder first.');
  await hooks.saveAll?.();
  const t = activeTab();
  const doc = t?.doc;
  let config = opts.config;
  if (!config) {
    const id = doc?.info?.id || '';
    const project = (await invoke('project_files').catch(() => [])) || [];
    const hasCargo = project.some((f) => /[\\/]Cargo\.toml$/.test(f));
    const hasGo = project.some((f) => /[\\/]go\.mod$/.test(f));
    const hasJvm = project.some((f) => /[\\/](pom\.xml|build\.gradle(\.kts)?)$/.test(f));
    const choices = [];
    if (doc && ['python', 'go', 'c', 'cpp', 'rust', 'csharp', 'javascript', 'typescript', 'java', 'kotlin'].includes(id)) choices.push({ label: `Debug ${basename(doc.path)}`, value: { adapter: adapterFor(doc), program: doc.path } });
    if (hasCargo) choices.push({ label: 'Debug Cargo binary (builds first)', value: { adapter: 'lldb', program: '' } });
    if (hasGo) choices.push({ label: 'Debug Go module', value: { adapter: 'go', program: '' } });
    if (id === 'python') choices.push({ label: 'Debug Python module…', value: { adapter: 'python', module: '?' } });
    if (hasJvm) choices.push({ label: 'Debug Java main class…', value: { adapter: 'java', program: '', module: '?' } }, { label: 'Attach to JVM (JDWP port)…', value: { adapter: 'java', request: 'attach', pid: '?' } });
    choices.push({ label: 'Debug executable…', value: { adapter: 'lldb', program: '?' } }, { label: 'Attach to process…', value: 'attach' });
    const pick = choices.length === 1 ? choices[0].value : await quickPick(choices, 'Start debugging');
    if (!pick) return;
    if (pick === 'attach') return attach();
    config = { ...pick };
    if (config.program === '?') config.program = (await prompt('Executable to debug', state.root + '/')) || '';
    if (config.module === '?') config.module = (await prompt(config.adapter === 'java' ? 'Main class (empty: first one found)' : 'Python module (python -m …)', '')) || '';
    if (config.pid === '?') {
      const port = await prompt('JDWP port (start the JVM with -agentlib:jdwp=transport=dt_socket,server=y,suspend=n,address=5005)', '5005');
      if (!port) return;
      config.pid = Number(port);
    }
    if (config.program === '' && config.module === '' && config.adapter !== 'java') return;
    const args = opts.args ?? (await prompt('Program arguments (optional)', ''));
    if (args === null) return;
    config.args = args ? args.match(/"[^"]*"|'[^']*'|\S+/g).map((a) => a.replace(/^["']|["']$/g, '')) : [];
  }
  const breakpoints = [...state.breakpoints.keys()].map((path) => ({ path, breakpoints: dapBreakpoints(path) })).filter((b) => b.breakpoints.length);
  hooks.showPanel('debug');
  log(`▶ Starting ${config.adapter || 'debugger'}${config.program ? ' · ' + rel(config.program) : ''}${config.module ? ' · -m ' + config.module : ''}…`, 'dbg-head');
  let r;
  try {
    r = await invoke('dap_start', { config, breakpoints, functionBreakpoints: functionBreakpoints.map((name) => ({ name })), exceptionFilters: exceptionFilters || [] });
  } catch (e) {
    log(String(e), 'dbg-err');
    return toast(String(e), true, 9000);
  }
  const s = { id: r.session, adapter: r.adapter, caps: r.capabilities || {}, paused: false, threads: [], thread: null, frames: [], frame: null, label: `${r.adapter} · ${basename(r.program || config.module || '')}` };
  sessions.set(s.id, s);
  current = s;
  if (exceptionFilters === null) {
    exceptionFilters = (s.caps.exceptionBreakpointFilters || []).filter((f) => f.default).map((f) => f.filter);
    persist();
  }
  log(`Session ${s.id} started (${s.adapter}).`, 'dbg-head');
  render();
}

async function attach() {
  const list = await invoke('dap_processes').catch(() => []);
  const p = await quickPick(list.map((x) => ({ label: `${x.pid}  ${x.name}`, detail: x.command.slice(0, 120), value: x })), 'Attach to process');
  if (!p) return;
  const adapter = await quickPick([{ label: 'Native (lldb-dap / GDB)', value: 'lldb' }, { label: 'Python (debugpy)', value: 'python' }, { label: 'Go (Delve)', value: 'go' }, { label: '.NET (netcoredbg)', value: 'csharp' }, { label: 'Node.js (js-debug)', value: 'node' }], 'Debugger');
  if (!adapter) return;
  start({ config: { adapter, request: 'attach', pid: p.pid } });
}

function req(command, args = {}, s = current) {
  if (!s) return Promise.reject('No debug session.');
  return invoke('dap_request', { session: s.id, command, arguments: args });
}

async function control(command, extra = {}) {
  if (!current) return toast('No debug session. Start one with Debug (Shift+F9 / F5).');
  const threadId = current.thread ?? current.threads[0]?.id ?? 1;
  if (['next', 'stepIn', 'stepOut', 'continue', 'stepBack', 'reverseContinue'].includes(command) && !current.paused && command !== 'continue') return;
  await req(command, { threadId, ...extra }).catch((e) => log(String(e), 'dbg-err'));
  if (command !== 'pause') {
    current.paused = false;
    clearExec();
    render();
  }
}

async function smartStepInto() {
  if (!current?.paused || !current.frame) return;
  if (!current.caps.supportsStepInTargetsRequest) return control('stepIn');
  const r = await req('stepInTargets', { frameId: current.frame.id }).catch(() => null);
  const targets = r?.targets || [];
  if (!targets.length) return control('stepIn');
  const pick = targets.length === 1 ? targets[0] : await quickPick(targets.map((x) => ({ label: x.label, value: x })), 'Step into');
  if (pick) control('stepIn', { targetId: pick.id });
}

async function runToLine(path, line) {
  if (!current) return;
  const had = state.breakpoints.get(path)?.has(line);
  if (!had) {
    const m = state.breakpoints.get(path) || new Map();
    m.set(line, { enabled: true, temporary: true });
    state.breakpoints.set(path, m);
    await sendBreakpoints(path);
  }
  control('continue');
}

async function runToCursor() {
  const t = activeTab();
  if (!t?.view || !current) return;
  runToLine(t.doc.path, t.view.state.doc.lineAt(t.view.state.selection.main.head).number);
}

async function dropFrame() {
  if (!current?.frame) return;
  if (!current.caps.supportsRestartFrame) return toast('This debugger cannot drop frames.');
  await req('restartFrame', { frameId: current.frame.id }).catch((e) => toast(String(e), true));
}

const changedSinceStart = new Set();

async function hotSwap() {
  if (!current) return toast('No debug session.');
  const files = [...changedSinceStart];
  if (current.adapter === 'java') {
    const r = await req('redefineClasses', {}).catch((e) => (toast(String(e), true), null));
    if (r) toast(`HotSwap: ${(r.changedClasses || []).length} class(es) reloaded.`);
    return;
  }
  if (['python', 'debugpy'].includes(current.adapter)) {
    if (!current.paused || !current.frame) return toast('Pause the program first; modules are reloaded in the paused frame.');
    const py = files.filter((f) => f.endsWith('.py'));
    if (!py.length) return toast('No Python files were saved since the session started.');
    const expr = `(lambda os, il, sys, fs: [il.reload(m).__name__ for m in list(sys.modules.values()) if getattr(m, '__file__', None) and any(os.path.exists(f) and os.path.samefile(m.__file__, f) for f in fs)])(__import__('os'), __import__('importlib'), __import__('sys'), ${JSON.stringify(py)})`;
    const r = await req('evaluate', { expression: expr, frameId: current.frame.id, context: 'repl' }).catch((e) => (toast(String(e), true), null));
    if (r) {
      log(`HotSwap reloaded: ${r.result}`, 'dbg-head');
      toast('Modules reloaded. Functions already on the stack keep their old code.');
      changedSinceStart.clear();
    }
    return;
  }
  toast(`${current.adapter} does not support reloading code while debugging; restart the session instead.`);
}

async function stop(s = current, terminate = true) {
  if (!s) return;
  await invoke('dap_stop', { session: s.id, terminate }).catch(() => {});
  ended(s.id);
}

function ended(id) {
  const s = sessions.get(id);
  if (!s) return;
  sessions.delete(id);
  if (current === s) {
    current = [...sessions.values()].pop() || null;
    clearExec();
  }
  log(`Session ${id} ended.`, 'dbg-head');
  render();
}

function clearExec() {
  if (execDoc) {
    E.setDocExec(execDoc, 0);
    E.setDocInlineValues(execDoc, []);
    execDoc = null;
  }
}

async function onStopped(s, body) {
  s.paused = true;
  s.stopReason = body.reason;
  const tr = await req('threads', {}, s).catch(() => ({ threads: [] }));
  s.threads = tr.threads || [];
  s.thread = body.threadId ?? s.thread ?? s.threads[0]?.id;
  current = s;
  await loadFrames(s);
  if (body.reason === 'exception') {
    const info = s.caps.supportsExceptionInfoRequest ? await req('exceptionInfo', { threadId: s.thread }, s).catch(() => null) : null;
    log(`⚠ Exception: ${info ? `${info.exceptionId}: ${info.description || ''}` : body.text || body.description || ''}`, 'dbg-err');
  }
  hooks.showPanel('debug');
  render();
}

async function loadFrames(s) {
  const st = await req('stackTrace', { threadId: s.thread, startFrame: 0, levels: 200 }, s).catch(() => ({ stackFrames: [] }));
  s.frames = st.stackFrames || [];
  await selectFrame(s, s.frames.find((f) => f.source?.path) || s.frames[0]);
}

async function selectFrame(s, f) {
  s.frame = f || null;
  s.scopes = [];
  if (!f) return render();
  const sc = await req('scopes', { frameId: f.id }, s).catch(() => ({ scopes: [] }));
  s.scopes = sc.scopes || [];
  for (const scope of s.scopes.slice(0, 2)) if (!scope.expensive) scope.vars = (await req('variables', { variablesReference: scope.variablesReference }, s).catch(() => ({ variables: [] }))).variables;
  if (f.source?.path) {
    const bps = state.breakpoints.get(f.source.path);
    const bp = bps?.get(f.line);
    if (bp?.temporary) {
      bps.delete(f.line);
      sendBreakpoints(f.source.path);
    }
    clearExec();
    const tab = await hooks.openFile(f.source.path, f.line, f.column || 1, 0);
    const doc = tab?.doc || state.docs.get(f.source.path);
    if (doc) {
      execDoc = doc;
      E.setDocExec(doc, f.line);
      const vars = (s.scopes[0]?.vars || []).filter((v) => v.value != null && v.value.length < 80).slice(0, 40);
      const text = doc.text().split('\n');
      const items = [];
      for (let ln = Math.max(1, f.line - 40); ln <= f.line; ln++) {
        const shown = vars.filter((v) => new RegExp(`\\b${v.name.replace(/[^\w$]/g, '')}\\b`).test(text[ln - 1] || ''));
        if (shown.length) items.push({ line: ln, text: shown.map((v) => `${v.name} = ${v.value}`).join('   ') });
      }
      E.setDocInlineValues(doc, items);
    }
  }
  await evalWatches(s);
  render();
}

async function evalWatches(s = current) {
  if (!s?.paused) return;
  s.watchValues = [];
  for (const w of watches) s.watchValues.push(await req('evaluate', { expression: w, frameId: s.frame?.id, context: 'watch' }, s).catch((e) => ({ result: `⚠ ${e}` })));
}

async function evaluate(expr, context = 'repl') {
  if (!current) return toast('No debug session.');
  log(`› ${expr}`, 'dbg-in');
  const r = await req('evaluate', { expression: expr, frameId: current.frame?.id, context }).catch((e) => ({ result: String(e), error: true }));
  log(r.result ?? '', r.error ? 'dbg-err' : 'dbg-out');
  if (r.variablesReference) {
    const kids = await req('variables', { variablesReference: r.variablesReference }).catch(() => ({ variables: [] }));
    for (const v of kids.variables.slice(0, 50)) log(`  ${v.name} = ${v.value}`, 'dbg-out');
  }
  return r;
}

function identity(v) {
  return `${v.type || ''}|${v.value || ''}`;
}

function rendererFor(v) {
  return v.type && renderers.find((r) => r.type === v.type || (r.type.endsWith('*') && v.type.startsWith(r.type.slice(0, -1))));
}

async function applyRenderer(v, row) {
  const r = rendererFor(v);
  if (!r || !v.evaluateName || !current?.frame) return;
  const expression = r.expression.replaceAll('{this}', `(${v.evaluateName})`);
  const res = await req('evaluate', { expression, frameId: current.frame.id, context: 'hover' }).catch(() => null);
  if (res) {
    const val = row.querySelector('.dbg-val');
    val.title = v.value || '';
    val.textContent = res.result;
    val.classList.add('dbg-rendered');
  }
}

async function customizeView(v) {
  if (!v.type) return toast('The debugger does not report a type for this value.');
  const cur = rendererFor(v);
  const expression = await prompt(`Render ${v.type} as (use {this}; empty removes)`, cur?.expression || '');
  if (expression === null) return;
  const i = renderers.findIndex((r) => r.type === v.type);
  if (i >= 0) renderers.splice(i, 1);
  if (expression) renderers.push({ type: v.type, expression });
  persist();
  render();
}

async function markObject(v) {
  const label = await prompt('Label for this object (empty removes)', labels.get(identity(v)) || '');
  if (label === null) return;
  if (label) labels.set(identity(v), label);
  else labels.delete(identity(v));
  render();
}

function varNode(v, depth = 0, parentRef = null) {
  const kids = el('div', { hidden: true });
  const mark = labels.get(identity(v));
  const twist = el('span', { class: 'twist' }, v.variablesReference ? '▸' : ' ');
  const row = el('div', { class: 'dbg-var', style: `padding-left:${depth * 12 + 4}px`, title: v.type || '' }, twist, el('span', { class: 'dbg-name' }, v.name), el('span', { class: 'muted' }, ' = '), el('span', { class: 'dbg-val' }, v.value ?? ''), mark ? el('span', { class: 'dbg-label', style: 'margin-left:6px;padding:0 4px;border-radius:3px;background:var(--accent,#0e639c);color:#fff' }, mark) : null, v.type ? el('span', { class: 'muted small' }, `  ${v.type}`) : null);
  applyRenderer(v, row);
  row.onclick = async () => {
    if (!v.variablesReference) return;
    if (kids.hidden && !kids.childElementCount) {
      const r = await req('variables', { variablesReference: v.variablesReference }).catch(() => ({ variables: [] }));
      kids.append(...(r.variables || []).slice(0, 500).map((c) => varNode(c, depth + 1, v.variablesReference)));
    }
    kids.hidden = !kids.hidden;
    twist.textContent = kids.hidden ? '▸' : '▾';
  };
  row.ondblclick = async (e) => {
    e.stopPropagation();
    if (!current?.caps.supportsSetVariable || !parentRef) return toast('This debugger cannot set values.');
    const value = await prompt(`Set value of ${v.name}`, v.value);
    if (value == null) return;
    const r = await req('setVariable', { variablesReference: parentRef, name: v.name, value }).catch((err) => (toast(String(err), true), null));
    if (r) {
      v.value = r.value;
      row.querySelector('.dbg-val').textContent = r.value;
    }
  };
  row.oncontextmenu = (e) => {
    e.preventDefault();
    showMenu(e.clientX, e.clientY, [
      ['Copy Value', () => navigator.clipboard?.writeText(v.value || '')],
      ['Add to Watches', () => (watches.push(v.evaluateName || v.name), persist(), evalWatches().then(render))],
      ['Mark Object…', () => markObject(v)],
      v.type ? ['Customize Data View…', () => customizeView(v)] : null,
      parentRef ? ['Set Value…', () => row.ondblclick(e)] : null,
      current?.caps.supportsDataBreakpoints && parentRef ? ['Break When Value Changes', () => dataBreakpoint(v, parentRef)] : null,
      v.memoryReference && current?.caps.supportsReadMemoryRequest ? ['View Memory', () => viewMemory(v)] : null,
    ]);
  };
  return el('div', {}, row, kids);
}

async function dataBreakpoint(v, ref) {
  const info = await req('dataBreakpointInfo', { variablesReference: ref, name: v.name }).catch((e) => (toast(String(e), true), null));
  if (!info?.dataId) return toast(info?.description || 'This variable cannot be watched.');
  current.dataBreakpoints = [...(current.dataBreakpoints || []), { dataId: info.dataId, accessType: 'write' }];
  await req('setDataBreakpoints', { breakpoints: current.dataBreakpoints }).then(() => toast(`Watching ${v.name} for changes.`), (e) => toast(String(e), true));
}

async function viewMemory(v) {
  const r = await req('readMemory', { memoryReference: v.memoryReference, count: 256 }).catch((e) => (toast(String(e), true), null));
  if (!r?.data) return;
  const bytes = Uint8Array.from(atob(r.data), (c) => c.charCodeAt(0));
  const rows = [];
  for (let i = 0; i < bytes.length; i += 16) {
    const chunk = [...bytes.slice(i, i + 16)];
    rows.push(`${(i).toString(16).padStart(4, '0')}  ${chunk.map((b) => b.toString(16).padStart(2, '0')).join(' ').padEnd(47)}  ${chunk.map((b) => (b >= 32 && b < 127 ? String.fromCharCode(b) : '.')).join('')}`);
  }
  log(`Memory at ${r.address} (${v.name}):\n${rows.join('\n')}`, 'dbg-out');
}

function renderBreakpoints() {
  if (!ui) return;
  const rows = [];
  for (const [path, m] of state.breakpoints) {
    for (const [line, bp] of [...m].sort((a, b) => a[0] - b[0])) {
      const cb = el('input', { type: 'checkbox', checked: bp.enabled !== false, onclick: (e) => e.stopPropagation(), onchange: () => ((bp.enabled = cb.checked), persist(), state.docs.get(path) && E.refreshBreakpoints(state.docs.get(path)), sendBreakpoints(path)) });
      rows.push(el('div', { class: 'dbg-bp', onclick: () => hooks.openFile(path, line, 1, 0) }, cb, el('span', {}, `${basename(path)}:${line}`), el('span', { class: 'muted small' }, bp.logMessage ? ` log: ${bp.logMessage}` : bp.condition ? ` if ${bp.condition}` : bp.hitCondition ? ` hits ${bp.hitCondition}` : bp.temporary ? ' temporary' : '')));
    }
  }
  for (const [i, name] of functionBreakpoints.entries()) rows.push(el('div', { class: 'dbg-bp' }, el('span', {}, `ƒ ${name}`), el('a', { class: 'small', onclick: () => (functionBreakpoints.splice(i, 1), persist(), syncFunctionBreakpoints()) }, ' ✕')));
  const filters = (current?.caps.exceptionBreakpointFilters || []).map((f) => {
    const cb = el('input', { type: 'checkbox', checked: (exceptionFilters || []).includes(f.filter), onchange: () => {
      exceptionFilters = cb.checked ? [...new Set([...(exceptionFilters || []), f.filter])] : (exceptionFilters || []).filter((x) => x !== f.filter);
      persist();
      for (const s of sessions.values()) req('setExceptionBreakpoints', { filters: exceptionFilters }, s).catch(() => {});
    } });
    return el('label', { class: 'dbg-bp' }, cb, ` ⚡ ${f.label}`);
  });
  ui.bps.replaceChildren(...rows, ...filters, el('a', { class: 'small', onclick: addFunctionBreakpoint }, '+ Method/function breakpoint'));
}

async function addFunctionBreakpoint() {
  const name = await prompt('Break when entering function / method', '');
  if (!name) return;
  functionBreakpoints.push(name);
  persist();
  syncFunctionBreakpoints();
}

function syncFunctionBreakpoints() {
  for (const s of sessions.values()) if (s.caps.supportsFunctionBreakpoints) req('setFunctionBreakpoints', { breakpoints: functionBreakpoints.map((name) => ({ name })) }, s).catch(() => {});
  renderBreakpoints();
}

function render() {
  if (!ui) return;
  const s = current;
  const btn = (label, title, fn, enabled = true) => el('button', { title, disabled: !enabled, onclick: fn }, label);
  const paused = !!s?.paused;
  ui.toolbar.replaceChildren(
    btn('▶', 'Start / Resume (F9)', () => (s ? control('continue') : start()), !s || paused),
    btn('⏸', 'Pause', () => control('pause'), !!s && !paused),
    btn('↷', 'Step Over (F8)', () => control('next'), paused),
    btn('↓', 'Step Into (F7)', () => control('stepIn'), paused),
    btn('⇣', 'Smart Step Into (Shift+F7)', smartStepInto, paused),
    btn('↑', 'Step Out (Shift+F8)', () => control('stepOut'), paused),
    btn('⇥', 'Run to Cursor (Alt+F9)', runToCursor, paused),
    btn('⤺', 'Drop Frame', dropFrame, paused && !!s?.caps.supportsRestartFrame),
    btn('■', 'Stop', () => stop(), !!s),
    btn('⟲', 'Restart', async () => (s ? (await stop(), start()) : start()), true),
    btn('＝', 'Evaluate Expression (Alt+F8)', evaluateDialog, paused),
    sessions.size > 1 ? el('select', { onchange: (e) => ((current = sessions.get(+e.target.value)), render()) }, ...[...sessions.values()].map((x) => el('option', { value: x.id, selected: x === s }, x.label))) : '',
    el('span', { class: 'muted small' }, s ? `${s.label} · ${paused ? `paused${s.stopReason ? ` (${s.stopReason})` : ''}` : 'running'}` : 'No debug session'),
  );
  ui.threads.replaceChildren(...(s?.threads || []).map((t) => el('div', { class: 'dbg-frame' + (t.id === s.thread ? ' selected' : ''), onclick: async () => ((s.thread = t.id), await loadFrames(s)) }, `🧵 ${t.name}`)));
  ui.frames.replaceChildren(...(s?.frames || []).map((f) => el('div', { class: 'dbg-frame' + (f === s.frame ? ' selected' : '') + (f.presentationHint === 'subtle' || !f.source?.path ? ' muted' : ''), onclick: () => selectFrame(s, f) }, `${f.name}`, el('span', { class: 'muted small' }, f.source?.path ? `  ${basename(f.source.path)}:${f.line}` : ''))));
  ui.vars.replaceChildren(...(s?.scopes || []).flatMap((sc) => [el('div', { class: 'dbg-scope' }, sc.name), ...(sc.vars || []).map((v) => varNode(v, 0, sc.variablesReference)), ...(sc.vars ? [] : [el('a', { class: 'small', onclick: async () => ((sc.vars = (await req('variables', { variablesReference: sc.variablesReference }).catch(() => ({ variables: [] }))).variables), render()) }, '  load…')])]));
  ui.watches.replaceChildren(
    ...watches.map((w, i) => {
      const r = s?.watchValues?.[i];
      return el('div', { class: 'dbg-var' }, el('span', { class: 'dbg-name' }, w), el('span', { class: 'muted' }, ' = '), el('span', { class: 'dbg-val' }, r ? r.result : '—'), el('a', { class: 'small', onclick: () => (watches.splice(i, 1), persist(), render()) }, '  ✕'));
    }),
    el('a', { class: 'small', onclick: async () => {
      const w = await prompt('Watch expression', '');
      if (!w) return;
      watches.push(w);
      persist();
      await evalWatches();
      render();
    } }, '+ Add watch'),
  );
  renderBreakpoints();
}

async function evaluateDialog() {
  const t = activeTab();
  const sel = t?.view?.state.selection.main;
  const pre = sel && !sel.empty ? t.view.state.sliceDoc(sel.from, sel.to) : '';
  const expr = await prompt('Evaluate expression', pre);
  if (!expr) return;
  const r = await evaluate(expr);
  if (r) toast(`${expr} = ${r.result}`, !!r.error, 8000);
}

async function debugHover(view, word) {
  if (!current?.paused) return null;
  const expr = view.state.sliceDoc(word.from, word.to);
  const line = view.state.doc.lineAt(word.from);
  const before = line.text.slice(0, word.from - line.from).match(/([\w$]+(?:\.|->))+$/);
  const full = (before ? before[0] : '') + expr;
  const r = await req('evaluate', { expression: full, frameId: current.frame?.id, context: 'hover' }).catch(() => null);
  if (!r || r.result == null) return null;
  const box = el('div', { class: 'dbg-hover' }, varNode({ name: full, value: r.result, type: r.type, variablesReference: r.variablesReference }));
  return box;
}

function buildPanel() {
  const body = document.querySelector('.panel-body[data-panel="debug"]');
  if (!body) return;
  const toolbar = el('div', { class: 'dbg-toolbar' });
  const threads = el('div', { class: 'dbg-list' });
  const frames = el('div', { class: 'dbg-list' });
  const vars = el('div', { class: 'dbg-list' });
  const watchesBox = el('div', { class: 'dbg-list' });
  const bps = el('div', { class: 'dbg-list' });
  consoleBox = el('div', { class: 'dbg-console scroll mono' });
  const input = el('input', { class: 'mono', placeholder: 'Evaluate expression in the current frame (Enter)', spellcheck: 'false' });
  const hist = [];
  let hi = 0;
  input.onkeydown = (e) => {
    if (e.key === 'Enter' && input.value.trim()) {
      hist.push(input.value);
      hi = hist.length;
      evaluate(input.value.trim());
      input.value = '';
    } else if (e.key === 'ArrowUp' && hist.length) input.value = hist[(hi = Math.max(0, hi - 1))];
    else if (e.key === 'ArrowDown' && hist.length) input.value = hist[(hi = Math.min(hist.length - 1, hi + 1))] || '';
  };
  const section = (title, node) => el('div', { class: 'dbg-section' }, el('div', { class: 'muted small dbg-title' }, title), node);
  body.replaceChildren(
    el('div', { class: 'dbg-layout' }, toolbar, el('div', { class: 'dbg-cols' }, el('div', { class: 'dbg-col' }, section('THREADS', threads), section('FRAMES', frames)), el('div', { class: 'dbg-col' }, section('VARIABLES', vars), section('WATCHES', watchesBox)), el('div', { class: 'dbg-col' }, section('BREAKPOINTS', bps)), el('div', { class: 'dbg-col dbg-console-col' }, consoleBox, input))),
  );
  ui = { toolbar, threads, frames, vars, watches: watchesBox, bps };
  render();
}

export async function debugTest(target) {
  let config;
  try {
    config = await invoke('tests_debug_config', { target });
  } catch (e) {
    return toast(String(e), true, 8000);
  }
  await start({ config });
}

export function debugCommands() {
  return {
    'debug.start': () => (current && current.paused ? control('continue') : start()),
    'debug.attach': attach,
    'debug.stop': () => (current ? stop() : hooks.runCommandBase('build.stop')),
    'debug.restart': async () => (current ? (await stop(), start()) : start()),
    'debug.continue': () => (current ? control('continue') : start()),
    'debug.pause': () => control('pause'),
    'debug.stepOver': () => control('next'),
    'debug.stepInto': () => control('stepIn'),
    'debug.smartStepInto': smartStepInto,
    'debug.stepOut': () => control('stepOut'),
    'debug.runToCursor': runToCursor,
    'debug.dropFrame': dropFrame,
    'debug.hotSwap': hotSwap,
    'debug.evaluate': evaluateDialog,
    'debug.toggleBreakpoint': () => {
      const t = activeTab();
      if (t?.view) toggle(t.doc, t.view.state.doc.lineAt(t.view.state.selection.main.head).number);
    },
    'debug.editBreakpoint': () => {
      const t = activeTab();
      if (t?.view) editBreakpoint(t.doc, t.view.state.doc.lineAt(t.view.state.selection.main.head).number);
    },
    'debug.functionBreakpoint': addFunctionBreakpoint,
    'debug.muteBreakpoints': () => {
      const all = [...state.breakpoints.values()].flatMap((m) => [...m.values()]);
      const mute = all.some((b) => b.enabled !== false);
      for (const b of all) b.enabled = !mute;
      for (const p of state.breakpoints.keys()) {
        const d = state.docs.get(p);
        if (d) E.refreshBreakpoints(d);
        sendBreakpoints(p);
      }
      persist();
      toast(mute ? 'Breakpoints muted.' : 'Breakpoints enabled.');
    },
    'debug.removeAllBreakpoints': async () => {
      if ((await confirmDialog('Remove all breakpoints?', ['Remove', 'Cancel'])) !== 'Remove') return;
      const paths = [...state.breakpoints.keys()];
      state.breakpoints.clear();
      for (const p of paths) {
        const d = state.docs.get(p);
        if (d) E.refreshBreakpoints(d);
        sendBreakpoints(p);
      }
      persist();
    },
    'debug.addWatch': async () => {
      const t = activeTab();
      const sel = t?.view?.state.selection.main;
      const w = await prompt('Watch expression', sel && !sel.empty ? t.view.state.sliceDoc(sel.from, sel.to) : '');
      if (!w) return;
      watches.push(w);
      persist();
      await evalWatches();
      render();
    },
  };
}

export function setupDebugger() {
  if (!(state.breakpoints instanceof Map)) state.breakpoints = new Map();
  const prevSaved = hooks.onSaved;
  hooks.onSaved = (doc) => {
    const r = prevSaved?.(doc);
    if (sessions.size) changedSinceStart.add(doc.path);
    return r;
  };
  hooks.toggleBreakpoint = (doc, line) => toggle(doc, line);
  hooks.startDebug = (config, args = []) => start({ config, args });
  hooks.breakpointMenu = breakpointMenu;
  hooks.onBreakpointsMoved = (doc) => {
    persist();
    sendBreakpoints(doc.path);
  };
  hooks.debugHover = debugHover;
  const prevWs = hooks.onWorkspace;
  hooks.onWorkspace = (...a) => {
    const r = prevWs?.(...a);
    restore();
    return r;
  };
  restore();
  buildPanel();
  listen('dap-child', ({ payload }) => {
    const s = { id: payload.session, parent: payload.parent, adapter: payload.adapter, caps: payload.capabilities || {}, paused: false, threads: [], thread: null, frames: [], frame: null, label: `${payload.adapter} · ${payload.name}` };
    sessions.set(s.id, s);
    current = s;
    log(`Child session ${s.id} started (${payload.name}).`, 'dbg-head');
    render();
  });
  listen('dap-event', ({ payload }) => {
    const s = sessions.get(payload.session);
    const b = payload.body || {};
    switch (payload.event) {
      case 'stopped':
        if (s) onStopped(s, b);
        break;
      case 'continued':
        if (s) {
          s.paused = false;
          if (s === current) clearExec();
          render();
        }
        break;
      case 'output':
        if (b.category !== 'telemetry') log((b.output || '').replace(/\n$/, ''), b.category === 'stderr' ? 'dbg-err' : b.category === 'console' ? 'dbg-muted' : 'dbg-out');
        break;
      case 'breakpoint':
        break;
      case 'thread':
        if (s && b.reason === 'started') s.threads.push({ id: b.threadId, name: `Thread ${b.threadId}` });
        break;
      case 'terminated':
      case 'adapterExited':
        ended(payload.session);
        break;
      case 'exited':
        log(`Process exited with code ${b.exitCode}.`, 'dbg-head');
        break;
    }
  });
}
