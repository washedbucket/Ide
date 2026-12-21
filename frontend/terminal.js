// This file is the integrated terminal. It uses xterm.js to draw the terminal, keeps several terminal tabs, and saves the open sessions so they can be restored. Shell integration marks (OSC 133) tell the editor where each command starts and ends, which lets it show command blocks, copy the output of the last command, jump between commands, and run a command in a terminal.
//
//
// - `loadXterm` and `fitTerminal`: load xterm.js and fit it to its panel.
// - `renderTabs`, `tabMenu`, `renameTerminal`, `layout`: manage the terminal tabs.
// - `persist`, `restoreTerminals`, `snapshot`: save and restore sessions.
// - `onOsc133(t, data)`: reads the shell integration marks.
// - `decorate`, `blockText`, `blockMenu`: draw and use command blocks.
// - `copyLastOutput` and `jump`: copy the last output and move between blocks.
// - `runIn(t, command)`: sends a command to a terminal.
// - `fmtDuration`: shows how long a command took.

import { $, state, hooks, invoke, listen, el, toast, settings, basename, quickPick, prompt, showMenu } from './core.js';

let xterm = null;
const recent = [];
const SESSIONS_KEY = () => 'cascade-ide.terminals.' + (state.root || '');

function tset() {
  return settings().terminal || {};
}

export function loadXterm() {
  return (xterm ||= import('./cascade-term/term.js'));
}

export function fitTerminal() {
  requestAnimationFrame(() => {
    for (const t of visible()) {
      try {
        t.fit.fit();
        invoke('pty_resize', { id: t.id, cols: t.term.cols, rows: t.term.rows }).catch(() => {});
      } catch {}
    }
  });
}

function visible() {
  const a = state.activeTerminal;
  if (!a) return [];
  const pair = state.termSplit;
  return pair && pair.includes(a) && pair.every((x) => state.terminals.includes(x)) ? pair : [a];
}

function layout() {
  const shown = visible();
  for (const x of state.terminals) {
    const i = shown.indexOf(x);
    x.host.hidden = i < 0;
    x.host.style.left = shown.length > 1 && i === 1 ? 'calc(50% + 2px)' : '0';
    x.host.style.right = shown.length > 1 && i === 0 ? 'calc(50% + 2px)' : '0';
    x.host.classList.toggle('focused', x === state.activeTerminal && shown.length > 1);
  }
  renderTabs();
  fitTerminal();
}

function statusDot(t) {
  if (t.exited) return el('span', { class: 'tdot exited', title: 'process exited' });
  if (t.current) return el('span', { class: 'tdot running', title: 'running: ' + t.current.command });
  const last = t.blocks.at(-1);
  if (last && last.exit !== null && last.exit !== 0) return el('span', { class: 'tdot failed', title: `last command failed (exit ${last.exit})` });
  return el('span', { class: 'tdot' });
}

function tabTitle(t) {
  return t.customTitle || `${t.name}${t.cwd ? ' · ' + basename(t.cwd) : ''}`;
}

function renderTabs() {
  $('#term-tabs').replaceChildren(
    ...state.terminals.map((x) =>
      el(
        'div',
        {
          class: 'item' + (x === state.activeTerminal ? ' active' : ''),
          title: `${x.shell}\n${x.cwd || ''}${x.integration ? '\nshell integration on' : ''}`,
          onclick: () => selectTerminal(x),
          ondblclick: () => renameTerminal(x),
          oncontextmenu: (e) => (e.preventDefault(), tabMenu(e, x)),
        },
        statusDot(x),
        el('span', { class: 'tlabel' }, tabTitle(x)),
        el('span', { class: 'tclose', title: 'Close', onclick: (e) => (e.stopPropagation(), killTerminal(x)) }, '×'),
      ),
    ),
  );
  persist();
}

function tabMenu(e, t) {
  showMenu(e.clientX, e.clientY, [
    ['Rename…', () => renameTerminal(t)],
    ['Split Right', () => splitTerminal(t)],
    state.termSplit ? ['Unsplit', () => ((state.termSplit = null), layout())] : null,
    '-',
    ['Clear Buffer', () => t.term.clear()],
    ['Copy Last Command Output', () => copyLastOutput(t), !t.blocks.length],
    ['Find…', () => findInTerminal(t)],
    '-',
    ['Close', () => killTerminal(t)],
    ['Close Other Tabs', () => state.terminals.filter((x) => x !== t).forEach(killTerminal), state.terminals.length < 2],
  ]);
}

async function renameTerminal(t) {
  const name = await prompt('Rename terminal', tabTitle(t));
  if (name === null) return;
  t.customTitle = name || null;
  renderTabs();
}

function persist() {
  if (!state.root || state.terminalsRestoring) return;
  try {
    const list = state.terminals.map((t) => ({ shell: t.shellPref || '', cwd: t.cwd, title: t.customTitle || null, text: tset().restore_sessions === false ? '' : snapshot(t, 300) }));
    localStorage.setItem(SESSIONS_KEY(), JSON.stringify(list));
  } catch {}
}

function snapshot(t, lines) {
  const b = t.term.buffer.active;
  const out = [];
  const end = b.length;
  for (let y = Math.max(0, end - lines); y < end; y++) {
    const line = b.getLine(y);
    if (!line) continue;
    if (line.isWrapped && out.length) out[out.length - 1] += line.translateToString(true);
    else out.push(line.translateToString(true));
  }
  while (out.length && /restored session/.test(out[0])) out.shift();
  while (out.length && !out.at(-1).trim()) out.pop();
  return out.join('\n');
}

export async function restoreTerminals() {
  if (tset().restore_sessions === false || state.terminals.length) return false;
  let list = [];
  try {
    list = JSON.parse(localStorage.getItem(SESSIONS_KEY()) || '[]');
  } catch {}
  if (!list.length) return false;
  state.terminalsRestoring = true;
  for (const s of list.slice(0, 8)) await newTerminal({ shell: s.shell || null, cwd: s.cwd || null, title: s.title, restored: s.text });
  state.terminalsRestoring = false;
  persist();
  return true;
}

function readCommand(t) {
  const b = t.term.buffer.active;
  const start = t.inputStart;
  if (!start?.marker || start.marker.line < 0) return '';
  const endY = b.baseY + b.cursorY;
  let text = '';
  for (let y = start.marker.line; y <= endY; y++) {
    const line = b.getLine(y);
    if (!line) break;
    const s = line.translateToString(true, y === start.marker.line ? start.x : 0);
    text += (line.isWrapped || y === start.marker.line ? '' : '\n') + s;
  }
  return text.trim();
}

function onOsc133(t, data) {
  const [kind, arg] = data.split(';');
  const term = t.term;
  if (kind === 'A') {
    t.promptMarker = term.registerMarker(0);
  } else if (kind === 'B') {
    t.inputStart = { marker: term.registerMarker(0), x: term.buffer.active.cursorX };
  } else if (kind === 'C') {
    const command = readCommand(t);
    t.current = { command, start: Date.now(), promptMarker: t.promptMarker, outputStart: term.registerMarker(0) };
    if (command) {
      const i = recent.indexOf(command);
      if (i >= 0) recent.splice(i, 1);
      recent.unshift(command);
      if (recent.length > 500) recent.pop();
    }
    renderTabs();
  } else if (kind === 'D') {
    const cur = t.current;
    if (!cur) return true;
    t.current = null;
    const exit = arg === undefined || arg === '' ? null : parseInt(arg, 10);
    const block = { ...cur, exit, duration: Date.now() - cur.start, outputEnd: term.registerMarker(0) };
    t.blocks.push(block);
    if (t.blocks.length > 2000) t.blocks.shift();
    decorate(t, block);
    renderTabs();
    const secs = block.duration / 1000;
    const limit = tset().notify_after_seconds ?? 10;
    const unseen = state.panel !== 'terminal' || state.activeTerminal !== t || !document.hasFocus();
    if (limit > 0 && secs >= limit && unseen && cur.command) {
      const ok = exit === 0 || exit === null;
      toast(`${ok ? '✓' : '✗'} ${cur.command.slice(0, 60)} — ${ok ? 'finished' : 'failed (exit ' + exit + ')'} in ${fmtDuration(block.duration)}`, !ok, 8000);
    }
  }
  return true;
}

function fmtDuration(ms) {
  if (ms < 1000) return ms + ' ms';
  const s = ms / 1000;
  if (s < 60) return s.toFixed(1) + ' s';
  return `${Math.floor(s / 60)} min ${Math.round(s % 60)} s`;
}

function decorate(t, block) {
  if (!block.promptMarker || block.promptMarker.line < 0) return;
  const failed = block.exit !== null && block.exit !== 0;
  try {
    const d = t.term.registerDecoration({ marker: block.promptMarker, x: 0, width: 1, layer: 'top', overviewRulerOptions: { color: failed ? '#e5534b' : '#3fb950', position: 'left' } });
    d?.onRender((node) => {
      node.classList.add('tblock', failed ? 'failed' : 'ok');
      node.title = `${block.command}\n${failed ? 'exit ' + block.exit : 'ok'} · ${fmtDuration(block.duration)}\nclick for actions`;
      node.onclick = (e) => blockMenu(e, t, block);
    });
  } catch {}
}

function blockText(t, block) {
  const b = t.term.buffer.active;
  const from = block.outputStart?.line ?? -1;
  const to = block.outputEnd?.line ?? -1;
  if (from < 0 || to < 0) return '';
  const out = [];
  for (let y = from; y < to; y++) {
    const line = b.getLine(y);
    if (!line) break;
    const s = line.translateToString(true);
    if (line.isWrapped && out.length) out[out.length - 1] += s;
    else out.push(s);
  }
  return out.join('\n').replace(/\s+$/, '');
}

function blockMenu(e, t, block) {
  showMenu(e.clientX, e.clientY, [
    ['Copy Command', () => navigator.clipboard?.writeText(block.command)],
    ['Copy Output', () => navigator.clipboard?.writeText(blockText(t, block))],
    ['Rerun', () => runIn(t, block.command)],
    ['Scroll to Command', () => t.term.scrollToLine(block.promptMarker.line)],
  ]);
}

function copyLastOutput(t = state.activeTerminal) {
  const b = t?.blocks.at(-1);
  if (!b) return toast('No finished command yet. Commands are tracked when shell integration is on.');
  navigator.clipboard?.writeText(blockText(t, b));
  toast('Copied the output of: ' + b.command.slice(0, 60));
}

function jump(t, dir) {
  const markers = t.blocks.map((b) => b.promptMarker?.line).filter((l) => l >= 0);
  if (t.promptMarker?.line >= 0) markers.push(t.promptMarker.line);
  const top = t.term.buffer.active.viewportY;
  const target = dir < 0 ? markers.filter((l) => l < top).at(-1) : markers.find((l) => l > top);
  if (target !== undefined) t.term.scrollToLine(target);
}

function runIn(t, command) {
  if (!t || t.exited) return;
  invoke('pty_write', { id: t.id, data: command + '\r' }).catch(() => {});
  selectTerminal(t);
}

const LINK_RE = /(https?:\/\/[^\s"'<>`)\]]+)|File "([^"]+)", line (\d+)|((?:[A-Za-z]:)?(?:[\w.@~-]*[\\/])*[\w.@-]+\.[A-Za-z0-9]{1,10})(?:[:(](\d+)(?:[:,](\d+))?\)?)?/g;

function resolvePath(t, p) {
  if (/^[A-Za-z]:[\\/]/.test(p) || p.startsWith('/')) return p;
  if (p.startsWith('~')) return p;
  const base = t.cwd || state.root || '';
  return (base.replace(/[\\/]$/, '') + '/' + p.replace(/^\.\//, '')).replace(/\\/g, '/');
}

function linkProvider(t) {
  return {
    provideLinks(y, cb) {
      const b = t.term.buffer.active;
      const cols = t.term.cols;
      if (!b.getLine(y - 1)) return cb(undefined);
      let y0 = y - 1;
      while (y0 > 0 && b.getLine(y0)?.isWrapped) y0--;
      let y1 = y - 1;
      while (b.getLine(y1 + 1)?.isWrapped) y1++;
      let text = '';
      for (let yy = y0; yy <= y1; yy++) text += b.getLine(yy).translateToString(yy === y1);
      const pos = (off) => ({ x: (off % cols) + 1, y: y0 + Math.floor(off / cols) + 1 });
      const links = [];
      LINK_RE.lastIndex = 0;
      let m;
      while ((m = LINK_RE.exec(text))) {
        const start = m.index;
        const len = m[0].length;
        let activate;
        if (m[1]) {
          const url = m[1].replace(/[.,;:]+$/, '');
          activate = () => (/^https?:\/\/(localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])/.test(url) && hooks.openPreview ? hooks.openPreview(url) : (navigator.clipboard?.writeText(url), toast('Link copied: ' + url)));
        } else if (m[2]) {
          const p = m[2];
          const ln = +m[3];
          activate = () => hooks.openFile(resolvePath(t, p), ln, 1, 0);
        } else if (m[4]) {
          const p = m[4];
          const ext = (p.match(/\.([^.\\/]+)$/)?.[1] || '').toLowerCase();
          const known = state.langByExt.has(ext) || state.langByExt.has('.' + ext) || ['txt', 'log', 'json', 'toml', 'yaml', 'yml', 'lock', 'md', 'html', 'css'].includes(ext);
          if (!known || /^\d+(\.\d+)+$/.test(p) || (!/[\\/]/.test(p) && !m[5] && !known)) continue;
          const ln = m[5] ? +m[5] : 0;
          const col = m[6] ? +m[6] : 1;
          activate = () => hooks.openFile(resolvePath(t, p), ln, col, 0);
        } else continue;
        const range = { start: pos(start), end: pos(start + len - 1) };
        if (range.start.y > y || range.end.y < y) continue;
        links.push({ range, text: m[0], activate: (e) => activate(e), decorations: { underline: true, pointerCursor: true } });
      }
      cb(links.length ? links : undefined);
    },
  };
}

function currentLine(t) {
  const b = t.term.buffer.active;
  const y = b.baseY + b.cursorY;
  const st = t.inputStart;
  if (t.integration && st?.marker && st.marker.line >= 0 && st.marker.line <= y && !t.current) {
    let s = '';
    for (let yy = st.marker.line; yy <= y; yy++) {
      const line = b.getLine(yy);
      if (!line) break;
      s += line.translateToString(false, yy === st.marker.line ? st.x : 0, yy === y ? b.cursorX : undefined);
    }
    return s;
  }
  const raw = b.getLine(y)?.translateToString(false, 0, b.cursorX) ?? '';
  const m = raw.match(/^.*?[$#%>❯»]\s(.*)$/);
  return m ? m[1] : raw;
}

async function completeInTerminal(t = state.activeTerminal) {
  if (!t || t.exited) return;
  const line = currentLine(t);
  const res = await invoke('terminal_complete', { line, cwd: t.cwd || null }).catch(() => null);
  if (!res || !res.items.length) return toast('No completions.', false, 1500);
  const pick = res.items.length === 1 ? res.items[0].label : await quickPick(res.items.map((i) => ({ label: i.label, description: i.detail, detail: i.kind, value: i.label })), `Complete “${res.token}”`);
  t.term.focus();
  if (!pick) return;
  const data = pick.startsWith(res.token) ? pick.slice(res.token.length) : '\x7f'.repeat([...res.token].length) + pick;
  const tail = /[\\/]$/.test(pick) ? '' : ' ';
  invoke('pty_write', { id: t.id, data: data + tail }).catch(() => {});
}

async function historyPopup(t = state.activeTerminal) {
  if (!t || t.exited) return;
  const shellHistory = await invoke('terminal_history', { limit: 3000 }).catch(() => []);
  const seen = new Set();
  const items = [...recent, ...shellHistory].filter((c) => !seen.has(c) && seen.add(c)).map((c) => ({ label: c, value: c }));
  if (!items.length) return toast('No history yet.');
  const cmd = await quickPick(items, 'Command history — Enter pastes, edit before running');
  t.term.focus();
  if (!cmd) return;
  const line = currentLine(t);
  invoke('pty_write', { id: t.id, data: '\x7f'.repeat([...line].length) + cmd }).catch(() => {});
}

export async function runAnything() {
  const shellHistory = await invoke('terminal_history', { limit: 500 }).catch(() => []);
  const seen = new Set();
  const items = [...recent, ...shellHistory].filter((c) => !seen.has(c) && seen.add(c)).slice(0, 400).map((c) => ({ label: c, value: c }));
  const typed = { label: '▶ Run a new command…', value: '\u0000new' };
  let cmd = await quickPick([typed, ...items], 'Run Anything');
  if (!cmd) return;
  if (cmd === '\u0000new') cmd = await prompt('Run command', '');
  if (!cmd) return;
  hooks.showPanel('terminal');
  let t = state.activeTerminal;
  if (!t || t.exited || t.current) t = await newTerminal();
  if (t) setTimeout(() => runIn(t, cmd), t.blocks.length || t.promptMarker ? 0 : 400);
}

function findInTerminal(t = state.activeTerminal) {
  if (!t) return;
  let bar = t.host.querySelector('.tfind');
  if (!bar) {
    const input = el('input', { placeholder: 'Find in terminal', spellcheck: 'false' });
    const count = el('span', { class: 'tcount' });
    const opts = { caseSensitive: false, regex: false, decorations: { matchOverviewRuler: '#d29922', activeMatchColorOverviewRuler: '#f0883e', matchBackground: '#d2992266', activeMatchBackground: '#f0883e' } };
    const go = (back) => (back ? t.search.findPrevious(input.value, opts) : t.search.findNext(input.value, opts));
    t.search.onDidChangeResults?.((r) => (count.textContent = r ? (r.resultCount ? `${r.resultIndex + 1}/${r.resultCount}` : '0') : ''));
    input.addEventListener('input', () => go(false));
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') (e.preventDefault(), go(e.shiftKey));
      if (e.key === 'Escape') (e.preventDefault(), close());
    });
    const close = () => {
      t.search.clearDecorations();
      bar.remove();
      t.term.focus();
    };
    bar = el(
      'div',
      { class: 'tfind' },
      input,
      count,
      el('button', { title: 'Previous (Shift+Enter)', onclick: () => go(true) }, '↑'),
      el('button', { title: 'Next (Enter)', onclick: () => go(false) }, '↓'),
      el('button', { title: 'Regex', class: 'toggle', onclick: (e) => ((opts.regex = !opts.regex), e.target.classList.toggle('on'), go(false)) }, '.*'),
      el('button', { title: 'Match case', class: 'toggle', onclick: (e) => ((opts.caseSensitive = !opts.caseSensitive), e.target.classList.toggle('on'), go(false)) }, 'Aa'),
      el('button', { title: 'Close', onclick: () => close() }, '×'),
    );
    t.host.append(bar);
    const sel = t.term.getSelection();
    if (sel && !sel.includes('\n')) input.value = sel;
  }
  const input = bar.querySelector('input');
  input.focus();
  input.select();
}

async function pickShell() {
  const shells = await invoke('terminal_shells').catch(() => []);
  if (!shells.length) return toast('No shells were found.');
  const s = await quickPick(shells.map((x) => ({ label: x.name, description: x.path, detail: x.integration ? 'integration' : '', value: x })), 'New terminal with shell');
  if (s) newTerminal({ shell: s.id });
}

export async function newTerminal(opts = {}) {
  const { Terminal, FitAddon, SearchAddon } = await loadXterm();
  const host = el('div', { class: 'term' });
  $('#terminals').append(host);
  const s = settings();
  const ts = tset();
  const cs = getComputedStyle(document.documentElement);
  const term = new Terminal({
    fontFamily: s.editor.font_family,
    fontSize: ts.font_size > 0 ? ts.font_size : Math.max(11, s.font_size - 1),
    cursorBlink: true,
    allowProposedApi: true,
    scrollback: Math.min(200000, Math.max(1000, ts.scrollback || 10000)),
    rightClickSelectsWord: true,
    theme: { background: cs.getPropertyValue('--panel').trim(), foreground: cs.getPropertyValue('--text').trim(), cursor: cs.getPropertyValue('--accent').trim(), selectionBackground: cs.getPropertyValue('--selection').trim() },
  });
  const fit = new FitAddon();
  const search = new SearchAddon();
  term.loadAddon(fit);
  term.loadAddon(search);
  term.open(host);
  fit.fit();
  if (opts.restored) term.write('\x1b[2m' + opts.restored.replace(/\n/g, '\r\n') + '\x1b[0m\r\n\x1b[2m── restored session ──\x1b[0m\r\n');
  let info;
  try {
    info = await invoke('pty_open', { cols: term.cols, rows: term.rows, shell: opts.shell || null, cwd: opts.cwd || null });
  } catch (e) {
    term.write('Could not start a shell: ' + e);
    return null;
  }
  const t = { id: info.id, term, fit, search, host, name: info.name, shell: info.shell, shellPref: opts.shell || '', cwd: info.cwd, integration: info.integration, customTitle: opts.title || null, blocks: [], current: null, exited: false };
  term.parser.registerOscHandler(133, (data) => onOsc133(t, data));
  term.parser.registerOscHandler(7, (data) => {
    const m = data.match(/^file:\/\/[^/]*(\/.*)$/);
    if (m) {
      let p = decodeURIComponent(m[1]);
      if (/^\/[A-Za-z]:/.test(p)) p = p.slice(1);
      if (p !== t.cwd) {
        t.cwd = p;
        renderTabs();
      }
    }
    return true;
  });
  term.registerLinkProvider(linkProvider(t));
  term.onData((data) => invoke('pty_write', { id: t.id, data }).catch(() => {}));
  term.onTitleChange((title) => title && !t.customTitle && ((t.name = title.slice(0, 40)), renderTabs()));
  term.onSelectionChange(() => {
    if (tset().copy_on_select && term.hasSelection()) navigator.clipboard?.writeText(term.getSelection()).catch(() => {});
  });
  term.attachCustomKeyEventHandler((e) => terminalKey(t, e));
  host.addEventListener('focusin', () => state.activeTerminal !== t && selectTerminal(t, false));
  term.textarea?.addEventListener(
    'paste',
    async (e) => {
      const text = e.clipboardData?.getData('text/plain') || '';
      if (!text.includes('\n') || tset().confirm_multiline_paste === false || t.pasteConfirmed) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      const lines = text.replace(/\n$/, '').split('\n');
      const body = el('pre', { class: 'mono', style: 'max-height:240px;overflow:auto;white-space:pre-wrap' }, lines.slice(0, 40).join('\n') + (lines.length > 40 ? `\n… ${lines.length - 40} more lines` : ''));
      const r = await hooks.dialog(`Paste ${lines.length} lines into the terminal? Each line may run as a command.`, body, ['Paste', 'Paste as one line', 'Cancel']);
      if (r === 'Paste') term.paste(text);
      if (r === 'Paste as one line') term.paste(lines.map((l) => l.trim()).join(' '));
      term.focus();
    },
    true,
  );
  state.terminals.push(t);
  selectTerminal(t);
  return t;
}

function terminalKey(t, e) {
  if (e.type !== 'keydown') return true;
  const k = hooks.keyString(e);
  const actions = {
    'ctrl+shift+f': () => findInTerminal(t),
    'ctrl+shift+c': () => t.term.hasSelection() && navigator.clipboard?.writeText(t.term.getSelection()),
    'ctrl+shift+v': () => navigator.clipboard?.readText().then((x) => x && t.term.paste(x)),
    'ctrl+shift+arrowup': () => jump(t, -1),
    'ctrl+shift+arrowdown': () => jump(t, 1),
    'ctrl+space': () => completeInTerminal(t),
    'ctrl+shift+r': () => historyPopup(t),
    'ctrl+shift+t': () => newTerminal(),
    'ctrl+shift+w': () => killTerminal(t),
    'ctrl+shift+d': () => splitTerminal(t),
    'ctrl+shift+k': () => t.term.clear(),
    'ctrl+shift+o': () => copyLastOutput(t),
    'ctrl+pagedown': () => cycle(1),
    'ctrl+pageup': () => cycle(-1),
  };
  const f = k && actions[k];
  if (!f) return true;
  e.preventDefault();
  f();
  return false;
}

hooks.terminalKey = (k) => {
  const t = state.activeTerminal;
  if (!t || !document.activeElement?.closest('.term')) return false;
  return ['ctrl+shift+f', 'ctrl+shift+c', 'ctrl+shift+v', 'ctrl+shift+arrowup', 'ctrl+shift+arrowdown', 'ctrl+shift+r', 'ctrl+shift+t', 'ctrl+shift+w', 'ctrl+shift+d', 'ctrl+shift+k', 'ctrl+shift+o'].includes(k);
};

function cycle(d) {
  const i = state.terminals.indexOf(state.activeTerminal);
  const n = state.terminals.length;
  if (n > 1) selectTerminal(state.terminals[(i + d + n) % n]);
}

async function splitTerminal(t = state.activeTerminal) {
  if (!t) return;
  const other = await newTerminal({ cwd: t.cwd, shell: t.shellPref || null });
  if (!other) return;
  state.termSplit = [t, other];
  selectTerminal(other);
}

export function selectTerminal(t, focus = true) {
  state.activeTerminal = t;
  if (state.termSplit && !state.termSplit.includes(t)) state.termSplit = null;
  layout();
  if (focus) t.term.focus();
}

export function killTerminal(t = state.activeTerminal) {
  if (!t) return;
  invoke('pty_kill', { id: t.id });
  t.term.dispose();
  t.host.remove();
  state.terminals = state.terminals.filter((x) => x !== t);
  if (state.termSplit?.includes(t)) state.termSplit = null;
  if (state.activeTerminal === t) state.activeTerminal = null;
  if (state.terminals.length) selectTerminal(state.activeTerminal || state.terminals.at(-1));
  else {
    $('#term-tabs').replaceChildren();
    persist();
  }
}

export async function openTerminalAt(dir) {
  hooks.showPanel('terminal');
  await newTerminal({ cwd: dir });
}

export function terminalTools() {
  return [
    el('button', { title: 'New terminal (Ctrl+Shift+T)', onclick: () => newTerminal() }, '+'),
    el('button', { title: 'New terminal with shell…', onclick: pickShell }, '▾'),
    el('button', { title: 'Split right (Ctrl+Shift+D)', onclick: () => splitTerminal() }, '◫'),
    el('button', { title: 'Find (Ctrl+Shift+F)', onclick: () => findInTerminal() }, '⌕'),
    el('button', { title: 'Command history (Ctrl+Shift+R)', onclick: () => historyPopup() }, '⟲'),
    el('button', { title: 'Close terminal', onclick: () => killTerminal() }, '🗑'),
  ];
}

export function terminalCommands() {
  return {
    'terminal.new': () => (hooks.showPanel('terminal'), newTerminal()),
    'terminal.newWithShell': () => (hooks.showPanel('terminal'), pickShell()),
    'terminal.split': () => (hooks.showPanel('terminal'), splitTerminal()),
    'terminal.find': () => findInTerminal(),
    'terminal.history': () => historyPopup(),
    'terminal.complete': () => completeInTerminal(),
    'terminal.copyLastOutput': () => copyLastOutput(),
    'terminal.clear': () => state.activeTerminal?.term.clear(),
    'terminal.rename': () => state.activeTerminal && renameTerminal(state.activeTerminal),
    'terminal.runAnything': runAnything,
    'terminal.openAtFile': () => {
      const p = state.group?.active?.doc?.path;
      return openTerminalAt(p ? p.replace(/[\\/][^\\/]*$/, '') : state.root);
    },
  };
}

export function setupTerminals() {
  listen('pty-data', ({ payload }) => state.terminals.find((t) => t.id === payload.id)?.term.write(payload.data));
  listen('pty-exit', ({ payload }) => {
    const t = state.terminals.find((x) => x.id === payload.id);
    if (!t) return;
    t.exited = true;
    t.term.write('\r\n\x1b[2m[process exited — press Ctrl+Shift+T for a new terminal]\x1b[0m\r\n');
    renderTabs();
  });
  new ResizeObserver(() => state.panel === 'terminal' && fitTerminal()).observe($('#terminals'));
  window.addEventListener('beforeunload', persist);
  setInterval(() => state.terminals.length && persist(), 30000);
  hooks.openTerminalAt = openTerminalAt;
}

export async function sendToRepl(title, shell, data) {
  let t = state.terminals.find((x) => x.customTitle === title && !x.exited);
  let fresh = false;
  if (!t) {
    hooks.showPanel('terminal');
    t = await newTerminal({ shell, title });
    fresh = true;
  }
  if (!t) return false;
  hooks.showPanel('terminal');
  selectTerminal(t);
  if (fresh) await new Promise((r) => setTimeout(r, 800));
  await invoke('pty_write', { id: t.id, data }).catch(() => {});
  return true;
}
