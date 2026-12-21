// This is the shared foundation for the front-end modules. It wraps the Tauri bridge (`invoke` and `listen`), defines the global `state` object and the `hooks` registry that feature modules use to extend the app, and provides small helpers for the DOM, paths, text and menus. Other front-end files import from here rather than from each other.
//
//
// - `invoke`, `listen`: wrappers around the Tauri core and event APIs.
// - `$` and `$$`: query helpers for one and all matching elements.
// - `report(level, msg)`: sends a log line to the backend.
// - `state`: the shared application state (root folder, tabs, groups, languages and configuration).
// - `hooks`: named extension points that feature files register into.
// - `activeTab`, `settings`, `call`: current tab, current settings and a backend command call.
// - `el`: creates a DOM element with attributes and children.
// - `toast`, `showMenu`, `dialog`, `confirmDialog`, `prompt`: notifications, context menus and dialogs.
// - `basename`, `dirname`, `rel`, `resolvePath`: path helpers relative to the project root.
// - `fuzzy` and `highlightText`: fuzzy matching for search lists and highlighting of matched characters.
// - `timeAgo`: formats a timestamp as a relative time.
// - `ICON`: symbol icons for code outline kinds.

const T = window.__TAURI__;
export const invoke = T.core.invoke;
export const listen = T.event.listen;
export const $ = (s, r = document) => r.querySelector(s);
export const $$ = (s, r = document) => [...r.querySelectorAll(s)];

export const report = (level, msg) => invoke('ui_log', { level, message: String(msg) }).catch(() => {});

export const state = {
  root: null,
  workspace: null,
  groups: [],
  group: null,
  docs: new Map(),
  languages: [],
  langByExt: new Map(),
  config: null,
  commands: [],
  userCommands: new Map(),
  saveHooks: [],
  breakpoints: new Map(),
  buildProblems: [],
  extProblems: new Map(),
  selectedProblem: null,
  jobs: new Map(),
  lastJob: null,
  debug: null,
  terminals: [],
  activeTerminal: null,
  files: null,
  git: null,
  previewHistory: [],
  panel: null,
};

export const hooks = {};

export function activeTab() {
  return state.group?.active || null;
}

export function settings() {
  return state.config.config.settings;
}

export function el(tag, attrs = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') e.className = v;
    else if (k === 'style' && typeof v === 'object') Object.assign(e.style, v);
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (k === 'value') e.value = v;
    else if (k === 'checked') e.checked = !!v;
    else if (v !== undefined && v !== null && v !== false) e.setAttribute(k, v === true ? '' : v);
  }
  for (const c of children.flat()) {
    if (c === null || c === undefined || c === false) continue;
    e.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return e;
}

export function toast(msg, isError = false, ms = 4500) {
  const t = el('div', { class: 'toast' + (isError ? ' error' : '') }, String(msg));
  $('#toasts').append(t);
  setTimeout(() => t.remove(), ms);
  return t;
}

export async function call(cmd, args = {}) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toast(e, true);
    throw e;
  }
}

export function basename(p) {
  return String(p).split(/[\\/]/).pop();
}

export function dirname(p) {
  return String(p).replace(/[\\/][^\\/]*$/, '');
}

export function rel(p) {
  if (!state.root) return p;
  const r = state.root.replace(/[\\/]$/, '');
  return String(p).startsWith(r) ? String(p).slice(r.length + 1) : p;
}

export function resolvePath(f) {
  if (!f) return null;
  if (/^([A-Za-z]:)?[\\/]/.test(f)) return f;
  return state.root ? state.root + '/' + f : f;
}

export function fuzzy(pattern, word) {
  if (!pattern) return { score: 0, positions: [] };
  const p = pattern.toLowerCase();
  const w = word.toLowerCase();
  const sep = (ch) => ch === undefined || /[\s_\-./\\:()[\]]/.test(ch);
  const boundary = (i) => i === 0 || sep(word[i - 1]) || (word[i] !== w[i] && word[i - 1] === w[i - 1]);
  let best = null;
  for (let start = 0; start < w.length; start++) {
    if (w[start] !== p[0] || !boundary(start)) continue;
    let score = start === 0 ? 12 : 8;
    let pi = 1;
    let last = start;
    const positions = [start];
    for (let i = start + 1; i < w.length && pi < p.length; i++) {
      if (w[i] !== p[pi]) continue;
      if (last === i - 1) score += 6;
      else if (boundary(i)) score += 4;
      else score -= 2;
      if (word[i] === pattern[pi]) score += 1;
      positions.push(i);
      last = i;
      pi++;
    }
    if (pi < p.length) continue;
    score -= Math.floor((last - start + 1 - p.length) / 2) + Math.floor(w.length / 20);
    if (!best || score > best.score) best = { score, positions };
  }
  return best;
}

export function highlightText(text, positions) {
  const frag = document.createDocumentFragment();
  const set = new Set(positions || []);
  let buf = '';
  for (let i = 0; i < text.length; i++) {
    if (set.has(i)) {
      if (buf) frag.append(buf);
      buf = '';
      frag.append(el('mark', {}, text[i]));
    } else buf += text[i];
  }
  if (buf) frag.append(buf);
  return frag;
}

export function timeAgo(seconds) {
  const s = Math.max(0, Date.now() / 1000 - seconds);
  const units = [[31536000, 'year'], [2592000, 'month'], [604800, 'week'], [86400, 'day'], [3600, 'hour'], [60, 'minute']];
  for (const [n, name] of units) if (s >= n) {
    const v = Math.floor(s / n);
    return `${v} ${name}${v > 1 ? 's' : ''} ago`;
  }
  return 'just now';
}

export const ICON = { function: 'ƒ', method: 'ƒ', class: '◆', struct: '◆', impl: '◆', enum: '∈', enum_member: '∈', interface: '◇', trait: '◇', module: '▣', type: 'τ', variable: '𝑥', constant: 'π', field: '▫', macro: '!' };

export function showMenu(x, y, items) {
  const m = $('#menu');
  m.replaceChildren(...items.filter(Boolean).map((it) => (it === '-' ? el('div', { class: 'sep' }) : el('div', { class: 'item' + (it[2] ? ' disabled' : ''), onclick: () => ((m.hidden = true), it[2] || it[1]()) }, it[0]))));
  m.style.left = x + 'px';
  m.style.top = y + 'px';
  m.hidden = false;
  const r = m.getBoundingClientRect();
  if (r.bottom > innerHeight) m.style.top = Math.max(4, y - r.height) + 'px';
  if (r.right > innerWidth) m.style.left = Math.max(4, x - r.width) + 'px';
}

export function dialog(title, body, buttons) {
  return new Promise((resolve) => {
    const close = (v) => {
      $('#dialog').hidden = true;
      resolve(v);
    };
    $('#dialog-title').textContent = title;
    $('#dialog-body').replaceChildren(body || '');
    $('#dialog-buttons').replaceChildren(...buttons.map((b, i) => el('button', { class: i === 0 ? 'primary' : '', onclick: () => close(b) }, b)));
    $('#dialog').hidden = false;
    const input = $('#dialog-body input, #dialog-body textarea');
    (input || $('#dialog-buttons button'))?.focus();
    input?.select?.();
    $('#dialog').onkeydown = (e) => {
      if (e.key === 'Enter' && !(e.target.tagName === 'TEXTAREA' && !e.ctrlKey)) (e.preventDefault(), close(buttons[0]));
      if (e.key === 'Escape') close(null);
    };
  });
}

export const confirmDialog = (title, buttons = ['OK', 'Cancel']) => dialog(title, null, buttons);

export async function prompt(title, value = '', placeholder = '') {
  const input = el('input', { value, spellcheck: 'false', placeholder });
  const r = await dialog(title, input, ['OK', 'Cancel']);
  return r === 'OK' ? input.value.trim() : null;
}

export function quickPick(items, placeholder = '') {
  return hooks.quickPick(items, placeholder);
}
