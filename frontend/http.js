// This file provides HTTP request files, a plain text format for sending requests from inside the editor. It colours the request syntax, finds the request on the current line, runs one request or all of them, keeps variables per environment, and shows the response with its status and size. It also converts requests to and from `curl` commands.
//
//
// - `METHOD` and `URL_START`: patterns that recognise a request line.
// - `envs` and `saveEnvs`: stored environment variables for each file.
// - `httpLanguage`: the syntax definition used by the editor.
// - `requestLines(text)`: finds the requests in a file.
// - `runMarker` and `runGutter`: the run buttons shown in the gutter.
// - `envFor`: picks the environment for a file, asking the user when needed.
// - `run(line)` and `runAll`: send one request or all requests.
// - `copyCurl` and `fromCurl`: convert to and from `curl`.
// - `newRequestFile`: creates a new request file.
// - `renderPage`, `statusClass`, `fmtSize`: show the response.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt } from './core.js';
import * as E from './editor.js';

const { CM } = E;
const METHOD = /^(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|TRACE|CONNECT|GRAPHQL|WEBSOCKET|GRPC)\b/;
const URL_START = /^(https?:\/\/|wss?:\/\/|\{\{|localhost|\/)/;
const history = [];
let current = null;
let page = null;
const envs = new Map();

try {
  for (const [k, v] of Object.entries(JSON.parse(localStorage.getItem('cascade-ide.http.env') || '{}'))) envs.set(k, v);
} catch {}

function saveEnvs() {
  try {
    localStorage.setItem('cascade-ide.http.env', JSON.stringify(Object.fromEntries(envs)));
  } catch {}
}

const httpLanguage = CM.language.StreamLanguage.define({
  name: 'http',
  startState: () => ({ phase: 'start', script: false }),
  copyState: (s) => ({ ...s }),
  blankLine(st) {
    if (st.phase === 'headers' || st.phase === 'reqline') st.phase = 'body';
  },
  token(stream, st) {
    if (stream.sol()) {
      const t = stream.string.trim();
      if (t.startsWith('###')) {
        stream.skipToEnd();
        Object.assign(st, { phase: 'start', script: false });
        return 'heading';
      }
      if (st.script) {
        if (stream.string.includes('%}')) st.script = false;
        stream.skipToEnd();
        return 'meta';
      }
      if (st.phase === 'reqline') st.phase = /^\s+[?&/]/.test(stream.string) ? 'reqline' : 'headers';
      if (st.phase === 'start' || st.phase === 'headers') {
        if (/^(#|\/\/)/.test(t)) {
          stream.skipToEnd();
          return /^(#|\/\/)\s*@/.test(t) ? 'meta' : 'comment';
        }
      }
      if (st.phase === 'start') {
        if (stream.match(/^\s*@[\w.-]+(?=\s*=)/)) return 'variableName';
        if (stream.match(/^\s*/) && stream.match(METHOD)) {
          st.phase = 'reqline';
          return 'keyword';
        }
        if (URL_START.test(t)) st.phase = 'reqline';
      }
      if (st.phase === 'headers' && stream.match(/^[\w-]+(?=\s*:)/)) return 'propertyName';
      if (st.phase === 'body') {
        if (/^>\s*\{%/.test(t)) {
          if (!t.includes('%}')) st.script = true;
          stream.skipToEnd();
          return 'meta';
        }
        if (/^(>>!?|<>?)\s/.test(t)) {
          stream.skipToEnd();
          return 'meta';
        }
      }
    }
    if (stream.match(/^\{\{[^}]*\}\}/)) return 'variableName';
    if (stream.eatSpace()) return null;
    if (st.phase === 'reqline') {
      if (stream.match(/^HTTP\/[\d.]+/)) return 'keyword';
      stream.match(/^[^\s{]+/) || stream.next();
      return 'string';
    }
    if (st.phase === 'headers') {
      if (stream.eat(':')) return 'operator';
      stream.match(/^[^{]+/) || stream.next();
      return 'string';
    }
    if (st.phase === 'start') {
      if (stream.eat('=')) return 'operator';
      stream.match(/^[^{]+/) || stream.next();
      return 'string';
    }
    if (stream.match(/^"(?:[^"\\]|\\.)*"?/)) return stream.match(/^\s*:/, false) ? 'propertyName' : 'string';
    if (stream.match(/^-?\d+(\.\d+)?([eE][+-]?\d+)?/)) return 'number';
    if (stream.match(/^(true|false|null)\b/)) return 'atom';
    stream.next();
    return null;
  },
  languageData: { commentTokens: { line: '#' } },
});

CM.LANGS.http = async () => httpLanguage;

export function requestLines(text) {
  const out = [];
  let expecting = true;
  text.split('\n').forEach((l, i) => {
    const t = l.trim();
    if (t.startsWith('###')) return void (expecting = true);
    if (!expecting || !t || t.startsWith('#') || t.startsWith('//') || /^@[\w.-]+\s*=/.test(t)) return;
    if (METHOD.test(t) || URL_START.test(t)) {
      out.push(i);
      expecting = false;
    }
  });
  return out;
}

class RunMarker extends CM.view.GutterMarker {
  toDOM() {
    return el('span', { class: 'cx-http-run', title: 'Run request (Ctrl+Enter)' }, '▶');
  }
}
const runMarker = new RunMarker();
let markerCache = { doc: null, set: null };

const runGutter = CM.view.gutter({
  class: 'cx-http-gutter',
  markers(view) {
    if (markerCache.doc === view.state.doc) return markerCache.set;
    const b = new CM.state.RangeSetBuilder();
    for (const i of requestLines(view.state.doc.toString())) b.add(view.state.doc.line(i + 1).from, view.state.doc.line(i + 1).from, runMarker);
    markerCache = { doc: view.state.doc, set: b.finish() };
    return markerCache.set;
  },
  domEventHandlers: {
    mousedown(view, block, e) {
      if (!e.target.closest?.('.cx-http-run')) return false;
      run(view.state.doc.lineAt(block.from).number - 1);
      return true;
    },
  },
});

function isHttp(doc) {
  return doc?.info?.id === 'http' || /\.(http|rest)$/i.test(doc?.path || '');
}

function httpCtx() {
  const t = activeTab();
  if (!t?.view || !isHttp(t.doc)) {
    toast('Open an .http file first.');
    return null;
  }
  return { t, doc: t.doc, path: t.doc.path, text: t.doc.text(), line: t.view.state.doc.lineAt(t.view.state.selection.main.head).number - 1 };
}

async function envFor(path, ask = false) {
  const names = await invoke('http_envs', { path }).catch(() => []);
  if (!names.length) return null;
  if (!ask && envs.has(path) && (envs.get(path) === null || names.includes(envs.get(path)))) return envs.get(path);
  const pick = await quickPick([{ label: 'No environment', value: '\0' }, ...names.map((n) => ({ label: n, detail: envs.get(path) === n ? 'current' : '', value: n }))], 'HTTP environment (http-client.env.json)');
  if (pick == null) return ask ? envs.get(path) ?? null : null;
  envs.set(path, pick === '\0' ? null : pick);
  saveEnvs();
  updateStatus();
  return envs.get(path);
}

async function run(line) {
  const c = httpCtx();
  if (!c) return;
  if (line == null) line = c.line;
  const env = await envFor(c.path);
  const label = c.text.split('\n')[line]?.trim() || 'request';
  const done = toast(`Sending ${label.slice(0, 80)}…`, false, 60000);
  try {
    const r = await invoke('http_run', { path: c.path, text: c.text, line, env });
    r.env = env;
    r.file = c.path;
    r.line = line;
    r.at = Date.now();
    showResponse(r);
  } catch (e) {
    toast(String(e), true, 8000);
  } finally {
    done?.remove?.();
  }
}

async function runAll() {
  const c = httpCtx();
  if (!c) return;
  const env = await envFor(c.path);
  const reqs = await invoke('http_requests', { text: c.text });
  let failed = 0;
  for (const q of reqs) {
    try {
      const r = await invoke('http_run', { path: c.path, text: c.text, line: q.line, env });
      Object.assign(r, { env, file: c.path, line: q.line, at: Date.now() });
      if (r.status >= 400) failed++;
      showResponse(r);
    } catch (e) {
      failed++;
      toast(`${q.method} ${q.url}: ${e}`, true, 6000);
    }
  }
  toast(`Ran ${reqs.length} request(s)${failed ? `, ${failed} failed` : ''}.`, failed > 0);
}

async function copyCurl() {
  const c = httpCtx();
  if (!c) return;
  const env = await envFor(c.path);
  const curl = await invoke('http_curl', { path: c.path, text: c.text, line: c.line, env }).catch((e) => (toast(String(e), true), null));
  if (curl) {
    await navigator.clipboard?.writeText(curl);
    toast('Copied as cURL.');
  }
}

async function fromCurl() {
  const cmd = await prompt('Paste a cURL command', 'curl ');
  if (!cmd) return;
  let text;
  try {
    text = await invoke('http_from_curl', { command: cmd });
  } catch (e) {
    return toast(String(e), true);
  }
  const t = activeTab();
  if (t?.view && isHttp(t.doc)) {
    const v = t.view;
    const at = v.state.doc.line(v.state.doc.lineAt(v.state.selection.main.head).number).to;
    const insert = `${at ? '\n\n' : ''}###\n${text}`;
    v.dispatch({ changes: { from: at, insert }, selection: { anchor: at + insert.length }, scrollIntoView: true });
    v.focus();
    return;
  }
  await newRequestFile(text);
}

async function newRequestFile(body) {
  const root = state.root;
  if (!root) return toast('Open a folder first.');
  const name = await prompt('New HTTP request file', 'requests.http');
  if (!name) return;
  const path = name.includes('/') || name.includes('\\') ? name : `${root}/${name.endsWith('.http') || name.endsWith('.rest') ? name : name + '.http'}`;
  const text = body ? `###\n${body}` : '### Example\nGET https://httpbin.org/get\nAccept: application/json\n\n###\n';
  const exists = await invoke('read_file', { path }).then(() => true, () => false);
  if (exists) {
    const tab = await hooks.openFile(path);
    if (body && tab?.view) {
      const end = tab.view.state.doc.length;
      tab.view.dispatch({ changes: { from: end, insert: `\n\n###\n${body}` }, selection: { anchor: end + 6 + body.length }, scrollIntoView: true });
    }
    return;
  }
  try {
    await invoke('write_file', { path, text });
  } catch (e) {
    return toast(String(e), true);
  }
  hooks.renderTree?.();
  hooks.openFile(path, 2, 1, 0);
}

function fmtSize(n) {
  return n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`;
}

function statusClass(s) {
  return s >= 500 ? 'err' : s >= 400 ? 'warn' : s >= 300 ? 'redir' : 'ok';
}

function renderPage(dom, tab) {
  page = { dom, tab: tab || page?.tab, view: page?.view, mode: page?.mode || 'body' };
  page.view?.destroy();
  page.view = null;
  const r = current;
  if (!r) return dom.replaceChildren(el('div', { class: 'muted', style: 'padding:16px' }, 'No responses yet. Open an .http file and press Ctrl+Enter.'));
  const setMode = (m) => {
    page.mode = m;
    renderPage(dom);
  };
  const tabBtn = (m, label) => el('button', { class: page.mode === m ? 'active' : '', onclick: () => setMode(m) }, label);
  const content = el('div', { class: 'http-content' });
  const bar = el(
    'div',
    { class: 'http-bar' },
    el('span', { class: `http-status ${statusClass(r.status)}` }, `${r.status} ${r.reason}`),
    el('span', { class: 'muted' }, `${r.millis} ms · ${fmtSize(r.size)}`),
    el('span', { class: 'http-url', title: r.url }, `${r.request.method} ${r.url}`),
    r.env ? el('span', { class: 'muted' }, `env: ${r.env}`) : null,
    el('span', { style: 'flex:1' }),
    el('button', { title: 'Copy body', onclick: () => navigator.clipboard?.writeText(r.body).then(() => toast('Body copied.')) }, 'Copy'),
    el('button', { title: 'Go to the request', onclick: () => hooks.openFile(r.file, r.line + 1, 1, 0) }, 'Request ↗'),
    el('button', { title: 'Run again', onclick: () => rerun(r) }, '↻'),
  );
  const tabs = el('div', { class: 'http-tabs' }, tabBtn('body', 'Body'), tabBtn('headers', `Headers (${r.headers.length})`), tabBtn('request', 'Request'), r.handler_log?.length ? tabBtn('log', `Handler (${r.handler_log.length})`) : null, el('span', { style: 'flex:1' }), historyPicker());
  if (page.mode === 'headers') {
    content.append(el('table', { class: 'http-headers' }, ...r.headers.map(([k, v]) => el('tr', {}, el('td', {}, k), el('td', {}, v)))));
  } else if (page.mode === 'request') {
    const lines = [`${r.request.method} ${r.request.url}`, ...r.request.headers.map(([k, v]) => `${k}: ${v}`)];
    const body = new TextDecoder().decode(new Uint8Array(r.request.body || []));
    content.append(el('pre', { class: 'http-pre' }, lines.join('\n') + (body ? '\n\n' + body : '')));
  } else if (page.mode === 'log') {
    content.append(el('pre', { class: 'http-pre' }, r.handler_log.join('\n')));
  } else if (r.binary) {
    content.append(el('div', { class: 'muted', style: 'padding:12px' }, `Binary response (${r.content_type || 'unknown type'}, ${fmtSize(r.size)}). Add ">> file.ext" under the request to save it.`));
  } else {
    const host = el('div', { class: 'http-body' });
    content.append(host);
    page.view = E.readonlyView(host, r.body, r.language);
    if (r.truncated) content.prepend(el('div', { class: 'muted small', style: 'padding:4px 8px' }, 'Showing the first 4 MB.'));
  }
  if (r.saved_to) content.prepend(el('div', { class: 'muted small', style: 'padding:4px 8px' }, `Saved to ${rel(r.saved_to)}`));
  dom.replaceChildren(el('div', { class: 'http-page' }, bar, tabs, content));
}

function historyPicker() {
  if (history.length < 2) return null;
  const pick = async () => {
    const r = await quickPick(history.map((h) => ({ label: `${h.status} ${h.request.method} ${h.request.url}`, detail: `${new Date(h.at).toLocaleTimeString()} · ${h.millis} ms${h === current ? ' · shown' : ''}`, value: h })), 'Response history');
    if (r) {
      current = r;
      renderPage(page.dom);
    }
  };
  return el('button', { title: 'Response history', onclick: pick }, `History (${history.length})`);
}

async function rerun(r) {
  const doc = state.docs.get(r.file);
  const text = doc ? doc.text() : null;
  if (!text) return hooks.openFile(r.file, r.line + 1, 1, 0);
  try {
    const n = await invoke('http_run', { path: r.file, text, line: r.line, env: r.env });
    Object.assign(n, { env: r.env, file: r.file, line: r.line, at: Date.now() });
    showResponse(n);
  } catch (e) {
    toast(String(e), true, 8000);
  }
}

function showResponse(r) {
  history.unshift(r);
  if (history.length > 30) history.length = 30;
  current = r;
  const existing = state.groups.flatMap((g) => g.tabs).find((t) => t.kind === 'page' && t.pageId === 'http-response');
  if (existing) {
    renderPage(existing.dom, existing);
    if (existing.group.active !== existing) hooks.activate(existing, false);
    return;
  }
  const g0 = state.group;
  const t0 = g0?.active;
  const target = state.groups.find((g) => g !== g0) || hooks.createGroup(g0);
  hooks.focusGroup(target, false);
  hooks.openPage('http-response', 'Response', '⇄', (dom, tab) => renderPage(dom, tab));
  if (g0) {
    hooks.focusGroup(g0);
    if (t0) hooks.activate(t0);
  }
}

export function httpCommands() {
  return {
    'http.run': () => run(),
    'http.runAll': runAll,
    'http.selectEnv': async () => {
      const c = httpCtx();
      if (!c) return;
      const names = await invoke('http_envs', { path: c.path }).catch(() => []);
      if (!names.length) return toast('No http-client.env.json next to this file or in its parent folders.');
      await envFor(c.path, true);
    },
    'http.copyCurl': copyCurl,
    'http.fromCurl': fromCurl,
    'http.new': () => newRequestFile(null),
    'http.showResponse': () => (current ? showResponse(history.shift()) : toast('No responses yet.')),
    'http.resetSession': async () => {
      await invoke('http_reset');
      toast('Cleared cookies, saved responses and global variables.');
    },
  };
}

export function setupHttp() {
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), ...(isHttp(doc) ? [runGutter] : [])];
  const prevKey = hooks.contextKey;
  hooks.contextKey = (k, e) => {
    if (prevKey?.(k, e)) return true;
    if (k !== 'ctrl+enter' && k !== 'alt+enter') return false;
    const t = activeTab();
    if (!t?.view || !isHttp(t.doc) || !t.view.hasFocus) return false;
    const line = t.view.state.doc.lineAt(t.view.state.selection.main.head).number - 1;
    const text = t.doc.text();
    const starts = requestLines(text);
    if (k === 'alt+enter' && !starts.length) return false;
    run(line);
    return true;
  };
  const prevSel = hooks.onSelection;
  hooks.onSelection = (view) => {
    prevSel?.(view);
    updateStatus();
  };
}

function updateStatus() {
  const t = activeTab();
  let s = document.getElementById('sb-http');
  if (!s) {
    const job = document.getElementById('sb-job');
    if (!job) return;
    s = el('span', { id: 'sb-http', style: 'cursor:pointer', title: 'HTTP environment', onclick: () => hooks.runCommandBase('http.selectEnv') });
    job.after(s);
  }
  s.textContent = isHttp(t?.doc) ? `⇄ ${envs.get(t.doc.path) || 'no env'}` : '';
}
