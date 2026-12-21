// This is the main shell of the editor front end. It builds the window layout, the editor groups and tabs, the welcome page, the theme, and the file open and close logic. Most other front-end files hook into the functions here. The entry point `main()` is called by `main.js`.
//
//
// - `applyTheme` and `applyEditorVars`: write the theme colours and editor settings into CSS variables.
// - `loadConfig`: reads the configuration and the language list from the backend.
// - `createGroup`, `ensureView`, `layoutGroups`, `focusGroup`: manage the split editor groups.
// - `renderTabs`, `tabMenu`, `groupMenu`, `tabTitle`, `tabIcon`: draw tab strips and their menus.
// - `getDoc` and `openFile`: load a file once (the load is shared between callers) and open it in a tab at a given line and column.
// - `activate`, `afterActivate`, `removeTab`, `hideTabDom`, `revealLine`: switch between tabs, remove them, and scroll to a position.
// - `langInfoFor`: finds the language of a file by its extension, file name or language id.

import { startModes } from './modes.js';
import { state, hooks, invoke, listen, $, $$, el, toast, call, basename, dirname, rel, resolvePath, fuzzy, highlightText, ICON, report, settings, activeTab, showMenu, dialog, confirmDialog, prompt } from './core.js';
import * as E from './editor.js';
import { sendToRepl, fitTerminal, newTerminal, killTerminal, setupTerminals, restoreTerminals, terminalTools } from './terminal.js';

addEventListener('error', (e) => report('error', `${e.message} at ${e.filename}:${e.lineno}`));
addEventListener('unhandledrejection', (e) => report('error', e.reason?.stack || e.reason));

const closedStack = [];

function langInfoFor(path, langId) {
  if (langId) {
    const byId = state.languages.find((l) => l.id === langId);
    if (byId) return byId;
  }
  const lower = basename(path).toLowerCase();
  const byName = state.languages.find((l) => (l.filenames || []).some((f) => f.toLowerCase() === lower));
  if (byName) return byName;
  let best = null;
  for (const [ext, info] of state.langByExt) if (lower.endsWith(ext) && (!best || ext.length > best[0].length)) best = [ext, info];
  return best ? best[1] : null;
}

const DEFAULT_TOKENS = {
  dark: { keyword: '#c678dd', string: '#98c379', comment: '#7f848e', number: '#d19a66', type: '#e5c07b', function: '#61afef', identifier: 'var(--text)', property: '#e06c75', tag: '#e06c75', attribute: '#d19a66', operator: '#56b6c2', meta: '#56b6c2' },
  light: { keyword: '#a626a4', string: '#50a14f', comment: '#a0a1a7', number: '#986801', type: '#c18401', function: '#4078f2', identifier: 'var(--text)', property: '#e45649', tag: '#e45649', attribute: '#986801', operator: '#0184bc', meta: '#0184bc' },
};

function applyTheme() {
  const th = state.config.config.theme;
  const c = th.colors;
  const r = document.documentElement.style;
  const map = { bg: c.background, panel: c.panel, editor: c.editor, text: c.text, weak: c.weak_text, accent: c.accent, selection: c.selection, error: c.error, warning: c.warning, info: c.info, 'error-line': c.error_line };
  for (const [k, v] of Object.entries(map)) if (v) r.setProperty('--' + k, v);
  const tokens = { ...(th.dark ? DEFAULT_TOKENS.dark : DEFAULT_TOKENS.light), ...(th.tokens || {}) };
  for (const [k, v] of Object.entries(tokens)) r.setProperty('--tok-' + k, v);
  document.documentElement.dataset.theme = th.dark ? 'dark' : 'light';
  let style = $('#user-css');
  if (!style) {
    style = el('style', { id: 'user-css' });
    document.head.append(style);
  }
  style.textContent = state.config.user_css || '';
}

function applyEditorVars() {
  const s = settings();
  const r = document.documentElement.style;
  r.setProperty('--editor-font', s.editor.font_family);
  r.setProperty('--editor-font-size', s.font_size + 'px');
  r.setProperty('--editor-line-height', String(s.editor.line_height || 1.5));
  r.setProperty('--editor-ligatures', s.editor.font_ligatures === false ? 'none' : 'normal');
}

async function loadConfig() {
  const experimental = localStorage.getItem('cascade-exp.ide-ext') === 'true';
  if (experimental !== state.experimentalSent) {
    state.experimentalSent = experimental;
    await invoke('experimental_vscode', { enabled: experimental }).catch(() => {});
  }
  state.config = await invoke('get_config');
  state.commands = state.config.commands.map(([id, title]) => ({ id, title }));
  applyTheme();
  applyEditorVars();
  E.reconfigureAll();
  const s = settings();
  document.documentElement.style.setProperty('--side-width', s.layout.files_width + 'px');
  document.documentElement.style.setProperty('--panel-height', s.layout.bottom_height + 'px');
  document.body.style.zoom = s.ui_scale || 1;
  $('#sb-sandbox').textContent = s.security.strict_sandbox ? '🔒 Strict' : '🛡 Standard';
  if (state.config.config.errors.length) toast('Settings: ' + state.config.config.errors.join('; '), true, 9000);
  hooks.onConfig?.();
}

let groupSeq = 0;
function createGroup(after = null) {
  const g = { id: ++groupSeq, tabs: [], active: null, view: null };
  g.dom = el('div', { class: 'group', 'data-group': g.id, onmousedown: () => focusGroup(g, false) });
  g.tabsEl = el('div', { class: 'tabs' });
  g.crumbsEl = el('div', { class: 'crumbs' });
  g.hostEl = el('div', { class: 'group-host' });
  g.cmHost = el('div', { class: 'cm-host' });
  g.hostEl.append(g.cmHost);
  g.dom.append(g.tabsEl, g.crumbsEl, g.hostEl);
  g.tabsEl.addEventListener('dragover', (e) => (e.preventDefault(), g.tabsEl.classList.add('drop')));
  g.tabsEl.addEventListener('dragleave', () => g.tabsEl.classList.remove('drop'));
  g.tabsEl.addEventListener('drop', (e) => {
    e.preventDefault();
    g.tabsEl.classList.remove('drop');
    const tab = state.dragTab;
    state.dragTab = null;
    if (tab && tab.group !== g) moveTab(tab, g);
  });
  g.hostEl.addEventListener('dragover', (e) => state.dragTab && (e.preventDefault(), g.hostEl.classList.add('drop')));
  g.hostEl.addEventListener('dragleave', () => g.hostEl.classList.remove('drop'));
  g.hostEl.addEventListener('drop', (e) => {
    g.hostEl.classList.remove('drop');
    const tab = state.dragTab;
    state.dragTab = null;
    if (!tab) return;
    e.preventDefault();
    const r = g.hostEl.getBoundingClientRect();
    if (e.clientX > r.left + r.width * 0.66 && state.groups.length < 4) {
      const ng = createGroup(g);
      moveTab(tab, ng);
    } else if (tab.group !== g) moveTab(tab, g);
  });
  const i = after ? state.groups.indexOf(after) + 1 : state.groups.length;
  state.groups.splice(i, 0, g);
  layoutGroups();
  return g;
}

function ensureView(g) {
  if (!g.view) g.view = E.newView(g.cmHost);
  return g.view;
}

function layoutGroups() {
  const box = $('#groups');
  const parts = [];
  state.groups.forEach((g, i) => {
    if (i > 0) {
      const sash = el('div', { class: 'sash-v group-sash' });
      dragSash(sash, (e) => {
        const prev = state.groups[i - 1];
        const a = prev.dom.getBoundingClientRect();
        const b = g.dom.getBoundingClientRect();
        const total = a.width + b.width;
        const left = Math.max(120, Math.min(total - 120, e.clientX - a.left));
        const sum = (prev.flex || 1) + (g.flex || 1);
        prev.flex = (sum * left) / total;
        g.flex = sum - prev.flex;
        prev.dom.style.flexGrow = prev.flex;
        g.dom.style.flexGrow = g.flex;
      });
      parts.push(sash);
    }
    g.dom.style.flexGrow = g.flex || 1;
    g.dom.classList.toggle('single', state.groups.length === 1);
    parts.push(g.dom);
  });
  box.replaceChildren(...parts);
  updateWelcome();
}

function focusGroup(g, focus = true) {
  if (state.group === g) return;
  state.group = g;
  for (const x of state.groups) x.dom.classList.toggle('focused', x === g);
  if (g.active) afterActivate(g.active, focus);
}

function tabTitle(tab) {
  if (tab.kind === 'file') return basename(tab.doc.path);
  if (tab.kind === 'diff') return `${basename(tab.doc.path)} (Working Tree)`;
  return tab.title;
}

function tabIcon(tab) {
  if (tab.kind === 'diff' || tab.kind === 'compare') return '⇄';
  if (tab.kind === 'page') return tab.icon || '⚙';
  return null;
}

function renderTabs(g) {
  for (const grp of g ? [g] : state.groups) {
    grp.tabsEl.replaceChildren(
      ...grp.tabs.map((t) => {
        const dirty = t.doc?.dirty && t.kind !== 'compare';
        const node = el(
          'div',
          {
            class: 'tab' + (t === grp.active ? ' active' : '') + (dirty ? ' dirty' : '') + (t.preview ? ' preview' : '') + (t.pinned ? ' pinned' : ''),
            title: t.doc?.path || t.title,
            draggable: 'true',
            onclick: () => activate(t),
            ondblclick: () => ((t.preview = false), renderTabs(grp)),
            onauxclick: (e) => e.button === 1 && closeTab(t),
            oncontextmenu: (e) => (e.preventDefault(), tabMenu(e, t)),
            ondragstart: (e) => {
              state.dragTab = t;
              e.dataTransfer.effectAllowed = 'move';
              e.dataTransfer.setData('text/plain', t.doc?.path || t.title);
            },
          },
          tabIcon(t) ? el('span', { class: 'tab-icon' }, tabIcon(t)) : null,
          el('span', { class: 'tab-label' }, tabTitle(t)),
          el('button', { class: 'close', title: 'Close (Ctrl+W)', onclick: (e) => (e.stopPropagation(), closeTab(t)) }, el('span', {}, '×')),
        );
        return node;
      }),
      el('div', { class: 'grow tab-fill', ondblclick: () => runCommand('file.new') }),
      el('div', { class: 'tab-actions' },
        el('button', { title: 'Split Editor Right (Ctrl+\\)', onclick: () => splitRight(grp) }, '◫'),
        grp.active?.kind === 'file' && /\.(html?|md|markdown|svg)$/i.test(grp.active.doc.path) ? el('button', { title: 'Open Preview (Ctrl+Shift+V)', onclick: () => previewFile(grp.active.doc.path) }, '👁') : null,
        el('button', { title: 'More', onclick: (e) => groupMenu(e, grp) }, '⋯')),
    );
    grp.tabsEl.querySelector('.tab.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }
  updateWelcome();
}

function tabMenu(e, t) {
  showMenu(e.clientX, e.clientY, [
    ['Close', () => closeTab(t)],
    ['Close Others', () => t.group.tabs.filter((x) => x !== t && !x.pinned).forEach((x) => closeTab(x))],
    [t.pinned ? 'Unpin Tab' : 'Pin Tab', () => (activate(t), hooks.runCommandBase('tabs.togglePin'))],
    ['Close to the Right', () => t.group.tabs.slice(t.group.tabs.indexOf(t) + 1).filter((x) => !x.pinned).forEach((x) => closeTab(x))],
    ['Close Saved', () => t.group.tabs.filter((x) => !x.doc?.dirty).forEach((x) => closeTab(x))],
    '-',
    ['Split Right', () => splitRight(t.group, t)],
    state.groups.length > 1 ? ['Move into Next Group', () => moveTab(t, state.groups[(state.groups.indexOf(t.group) + 1) % state.groups.length])] : null,
    '-',
    t.doc ? ['Copy Path', () => navigator.clipboard?.writeText(t.doc.path)] : null,
    t.doc ? ['Copy Relative Path', () => navigator.clipboard?.writeText(rel(t.doc.path))] : null,
    t.doc ? ['Reveal in Explorer', () => (showView('explorer'), revealInTree(t.doc.path, true))] : null,
    t.doc && state.git?.repo ? ['Open Changes', () => openDiff(t.doc.path)] : null,
  ]);
}

function groupMenu(e, g) {
  showMenu(e.clientX, e.clientY, [
    ['Close All', () => [...g.tabs].forEach((x) => closeTab(x))],
    ['Close Saved', () => g.tabs.filter((x) => !x.doc?.dirty).forEach((x) => closeTab(x))],
    ['Split Right', () => splitRight(g)],
    state.groups.length > 1 ? ['Close Group', () => closeGroup(g)] : null,
  ]);
}

function updateWelcome() {
  const empty = state.groups.every((g) => !g.tabs.length);
  $('#welcome').hidden = !empty;
  if (empty) hooks.renderWelcome?.();
}

const docLoads = new Map();
async function getDoc(path) {
  const existing = state.docs.get(path);
  if (existing) return existing;
  if (docLoads.has(path)) return docLoads.get(path);
  const p = (async () => {
    const data = await invoke('read_file', { path });
    const doc = new E.Doc(path, langInfoFor(path, data.language), data.text, data.language_name);
    state.docs.set(path, doc);
    E.loadLanguage(doc).then(() => updateStatus());
    invoke('notify_open', { path, text: data.text }).catch(() => {});
    scheduleAnalyze(doc, 0);
    hooks.onDocOpen?.(doc);
    return doc;
  })();
  docLoads.set(path, p);
  try {
    return await p;
  } finally {
    docLoads.delete(path);
  }
}

async function openFile(path, line, col, len, opts = {}) {
  if (!opts.asText && hooks.openSpecial?.(path)) return null;
  let doc;
  try {
    doc = await getDoc(path);
  } catch (err) {
    toast(err, true);
    return null;
  }
  const g = opts.group || state.group || state.groups[0];
  let tab = g.tabs.find((t) => t.kind === 'file' && t.doc === doc);
  if (!tab) {
    tab = { kind: 'file', doc, group: g, state: E.stateForTab(doc), view: null, scroll: 0 };
    doc.tabs.add(tab);
    const at = g.active ? g.tabs.indexOf(g.active) + 1 : g.tabs.length;
    g.tabs.splice(at, 0, tab);
  }
  activate(tab, opts.focus !== false);
  if (line) revealLine(tab, line, col, len);
  return tab;
}

function revealLine(tab, line, col = 1, len = 0) {
  const v = tab.view;
  if (!v) return;
  const n = Math.max(1, Math.min(line, v.state.doc.lines));
  const l = v.state.doc.line(n);
  const from = Math.min(l.to, l.from + Math.max(0, (col || 1) - 1));
  const to = Math.min(l.to, from + (len || 0));
  v.dispatch({ selection: { anchor: from, head: to }, effects: E.CM.view.EditorView.scrollIntoView(from, { y: 'center' }) });
  v.focus();
}

function hideTabDom(tab) {
  if (tab.kind === 'file') {
    if (tab.view) {
      tab.scroll = tab.view.scrollDOM.scrollTop;
      tab.state = tab.view.state;
      tab.view = null;
    }
  } else if (tab.dom) tab.dom.hidden = true;
}

function activate(tab, focus = true) {
  const g = tab.group;
  if (state.group !== g) {
    state.group = g;
    for (const x of state.groups) x.dom.classList.toggle('focused', x === g);
  }
  if (g.active && g.active !== tab) hideTabDom(g.active);
  g.active = tab;
  g.cmHost.hidden = tab.kind !== 'file';
  if (tab.kind === 'file') {
    const view = ensureView(g);
    if (tab.view !== view) {
      view.setState(tab.state);
      E.bindView(view, tab);
      tab.state = null;
      const top = tab.scroll || 0;
      requestAnimationFrame(() => (view.scrollDOM.scrollTop = top));
    }
    if (focus) view.focus();
  } else {
    if (!tab.dom.isConnected) g.hostEl.append(tab.dom);
    tab.dom.hidden = false;
    tab.onShow?.();
  }
  renderTabs(g);
  afterActivate(tab, focus);
}

function afterActivate(tab) {
  renderCrumbs(tab.group);
  renderOutline();
  updateStatus();
  if (tab.doc) {
    revealInTree(tab.doc.path);
    if (tab.doc.isMarkdown && !$('#preview').hidden && state.previewDoc !== tab.doc) previewFile(tab.doc.path);
  }
  hooks.onActivate?.(tab);
}

function removeTab(tab) {
  const g = tab.group;
  const i = g.tabs.indexOf(tab);
  if (i < 0) return;
  g.tabs.splice(i, 1);
  if (tab.kind === 'file') {
    if (tab.view) {
      tab.state = tab.view.state;
      tab.view = null;
    }
  }
  if (tab.merge) tab.merge.destroy();
  tab.dom?.remove();
  tab.dispose?.();
  if (tab.doc) {
    tab.doc.tabs.delete(tab);
    if (!tab.doc.tabs.size) {
      state.docs.delete(tab.doc.path);
      renderProblems();
    }
  }
  if (g.active === tab) {
    g.active = null;
    const next = g.tabs[Math.min(i, g.tabs.length - 1)];
    if (next) activate(next, false);
    else {
      if (g.view) g.view.setState(E.CM.state.EditorState.create({ doc: '' }));
      g.cmHost.hidden = true;
      if (state.groups.length > 1) return closeGroup(g);
    }
  }
  renderTabs(g);
  renderCrumbs(g);
  updateStatus();
}

async function closeTab(tab) {
  if (tab.kind === 'file' && tab.doc.dirty && tab.doc.tabs.size === 1) {
    const ok = await confirmDialog(`Do you want to save the changes you made to ${basename(tab.doc.path)}?`, ['Save', 'Don’t Save', 'Cancel']);
    if (ok === 'Cancel' || ok === null) return false;
    if (ok === 'Save') await saveDoc(tab.doc);
    else tab.doc.discarded = true;
  }
  if (tab.kind === 'file') {
    closedStack.push({ path: tab.doc.path, line: E.lineCol(tab.view || { state: tab.state }).line });
    if (closedStack.length > 30) closedStack.shift();
  }
  removeTab(tab);
  hooks.onTabsChanged?.();
  return true;
}

function closeGroup(g) {
  if (state.groups.length === 1) return;
  const target = state.groups[Math.max(0, state.groups.indexOf(g) - 1)] === g ? state.groups[1] : state.groups[Math.max(0, state.groups.indexOf(g) - 1)];
  for (const t of [...g.tabs]) moveTab(t, target, false);
  g.view?.destroy();
  state.groups.splice(state.groups.indexOf(g), 1);
  g.dom.remove();
  layoutGroups();
  if (state.group === g) focusGroup(target);
  if (target.active) activate(target.active);
  hooks.onTabsChanged?.();
}

function moveTab(tab, target, activateIt = true) {
  const src = tab.group;
  if (src === target) return;
  if (tab.kind === 'file') {
    const dupe = target.tabs.find((t) => t.kind === 'file' && t.doc === tab.doc);
    const line = tab.view ? E.lineCol(tab.view).line : null;
    removeTab(tab);
    if (dupe) return activateIt && activate(dupe);
    const nt = { kind: 'file', doc: tab.doc, group: target, state: E.stateForTab(tab.doc), view: null, scroll: tab.scroll };
    tab.doc.tabs.add(nt);
    if (!state.docs.has(tab.doc.path)) state.docs.set(tab.doc.path, tab.doc);
    target.tabs.push(nt);
    if (activateIt) {
      activate(nt);
      if (line) revealLine(nt, line);
    }
  } else {
    const i = src.tabs.indexOf(tab);
    src.tabs.splice(i, 1);
    if (src.active === tab) {
      src.active = null;
      const next = src.tabs[Math.min(i, src.tabs.length - 1)];
      if (next) activate(next, false);
      else if (state.groups.length > 1 && src !== target) closeGroup(src);
    }
    tab.group = target;
    tab.dom.hidden = true;
    target.hostEl.append(tab.dom);
    target.tabs.push(tab);
    if (activateIt) activate(tab);
    renderTabs(src);
  }
  hooks.onTabsChanged?.();
}

function splitRight(g = state.group, tab = g?.active) {
  if (!g) return;
  if (state.groups.length >= 4) return toast('Cascade IDE supports up to four editor groups.');
  const ng = createGroup(g);
  if (tab?.kind === 'file') {
    openFile(tab.doc.path, E.lineCol(tab.view || { state: tab.state }).line, 1, 0, { group: ng });
  } else focusGroup(ng);
  hooks.onTabsChanged?.();
}

function renderCrumbs(g) {
  const t = g.active;
  const box = g.crumbsEl;
  if (!t || t.kind !== 'file') return box.replaceChildren();
  const parts = rel(t.doc.path).split(/[\\/]/);
  const items = [];
  let acc = state.root || '';
  parts.forEach((p, i) => {
    acc = acc ? acc + '/' + p : p;
    const dirPath = acc;
    const isFile = i === parts.length - 1;
    items.push(el('span', { class: 'crumb', onclick: () => (isFile ? openPalette('@') : openPalette(rel(dirPath) + '/')) }, isFile && t.doc.info ? p : p));
    if (!isFile) items.push(el('span', { class: 'crumb-sep' }, '›'));
  });
  const chain = symbolChain(t);
  for (const s of chain) items.push(el('span', { class: 'crumb-sep' }, '›'), el('span', { class: 'crumb sym', onclick: () => revealLine(t, s.line, s.col, s.name.length) }, `${ICON[s.kind] || '·'} ${s.name}`));
  box.replaceChildren(...items);
}

function symbolChain(tab) {
  const syms = tab.doc.symbols;
  if (!syms || !tab.view) return [];
  const line = E.lineCol(tab.view).line;
  const chain = [];
  for (let i = 0; i < syms.length; i++) {
    const s = syms[i];
    if (s.line > line) break;
    if (s.kind === 'variable' || s.kind === 'field' || s.kind === 'enum_member' || s.kind === 'constant') continue;
    while (chain.length && chain[chain.length - 1].depth >= s.depth) chain.pop();
    if (s.end_line && s.end_line < line) continue;
    chain.push(s);
  }
  return chain;
}

function updateStatus() {
  const t = activeTab();
  if (t?.kind === 'file' && t.view) {
    const p = E.lineCol(t.view);
    $('#sb-pos').textContent = `Ln ${p.line}, Col ${p.col}` + (p.cursors > 1 ? ` (${p.cursors} cursors)` : p.selected ? ` (${p.selected} selected)` : '');
    const st = t.view.state;
    const unit = E.CM.language.getIndentUnit(st);
    $('#sb-indent').textContent = st.facet(E.CM.language.indentUnit).startsWith('\t') ? `Tab Size: ${st.tabSize}` : `Spaces: ${unit}`;
    $('#sb-eol').textContent = t.doc.crlf ? 'CRLF' : 'LF';
    $('#sb-lang').textContent = t.doc.langName || t.doc.info?.name || 'Plain Text';
  } else {
    $('#sb-pos').textContent = $('#sb-indent').textContent = $('#sb-lang').textContent = $('#sb-eol').textContent = '';
  }
  let e = 0;
  let w = 0;
  for (const p of allProblems()) p.severity === 'error' ? e++ : p.severity === 'warning' ? w++ : 0;
  $('#sb-problems').textContent = `⊗ ${e}  ⚠ ${w}`;
  $('#problem-count').textContent = e + w || '';
}

hooks.onDocChange = (doc) => {
  const wasDirty = doc.lastDirty;
  doc.lastDirty = doc.dirty;
  if (wasDirty !== doc.dirty) renderTabs();
  scheduleAnalyze(doc);
  if (doc.isMarkdown && state.previewDoc === doc && !$('#preview').hidden) scheduleMarkdown(doc);
  hooks.onDocEdited?.(doc);
};

let statusTimer;
hooks.onSelection = (view) => {
  const tab = E.tabOfView(view);
  if (!tab) return;
  if (tab.group !== state.group && view.hasFocus) focusGroup(tab.group, false);
  clearTimeout(statusTimer);
  statusTimer = setTimeout(() => {
    updateStatus();
    renderCrumbs(tab.group);
    renderOutline();
  }, 60);
};

hooks.openFile = (path, line, col, len, opts) => openFile(path, line, col, len, opts);
hooks.dialog = dialog;

async function saveDoc(doc) {
  if (!doc) return;
  const s = settings();
  if (s.editor.format_on_save && /^(json|jsonc)$/.test(doc.info?.id || '')) await formatJson(doc, false);
  const ec = doc.editorconfig || {};
  if (ec.end_of_line === 'crlf' || ec.end_of_line === 'lf') doc.crlf = ec.end_of_line === 'crlf';
  if (ec.insert_final_newline === 'true' && doc.state && doc.state.doc.length && doc.state.doc.sliceString(doc.state.doc.length - 1) !== '\n') E.docDispatch(doc, { changes: { from: doc.state.doc.length, insert: '\n' } });
  if (s.editor.trim_trailing_whitespace_on_save || ec.trim_trailing_whitespace === 'true') {
    const st = doc.state;
    const changes = [];
    for (let n = 1; n <= st.doc.lines; n++) {
      const l = st.doc.line(n);
      const m = /[ \t]+$/.exec(l.text);
      if (m) changes.push({ from: l.to - m[0].length, to: l.to });
    }
    if (changes.length) E.docDispatch(doc, { changes });
  }
  try {
    await invoke('write_file', { path: doc.path, text: doc.diskText() });
  } catch (e) {
    toast(e, true);
    return false;
  }
  doc.saved = doc.state.doc;
  doc.dirty = false;
  doc.lastDirty = false;
  renderTabs();
  const fmt = s.languages?.[doc.info?.id]?.format;
  if (s.editor.format_on_save && fmt) runFormatter(doc, fmt);
  const cfgDir = state.config.config.config_dir;
  if (doc.path.startsWith(cfgDir) || (state.root && doc.path.startsWith(state.root + '/.cascade-ide'))) {
    await loadConfig();
    toast('Settings reloaded. New languages and snippets apply after restart.');
  }
  const text = doc.text();
  for (const h of state.saveHooks) {
    try {
      h(doc.path, text);
    } catch (e) {
      console.error(e);
    }
  }
  hooks.onSaved?.(doc);
  refreshGit();
  return true;
}

async function saveActive() {
  const t = activeTab();
  if (t?.doc) return saveDoc(t.doc);
}

async function saveAll() {
  for (const d of state.docs.values()) if (d.dirty) await saveDoc(d);
}

async function formatJson(doc, notify = true) {
  const text = await invoke('json_format', { text: doc.text(), minify: false }).catch((e) => {
    if (notify) toast(e, true);
    return null;
  });
  if (text !== null && text !== doc.text()) E.docDispatch(doc, { changes: { from: 0, to: doc.state.doc.length, insert: text.replace(/\r\n/g, '\n') } });
}

async function formatDocument() {
  const t = activeTab();
  if (!t?.doc) return;
  if (/^(json|jsonc)$/.test(t.doc.info?.id || '')) return formatJson(t.doc);
  const fmt = settings().languages?.[t.doc.info?.id]?.format;
  if (!fmt && hooks.lspFormat && (await hooks.lspFormat(t.doc, t.view))) return;
  if (!fmt) return toast(`No formatter set for ${t.doc.info?.name || 'this file'}. Add "format" for it under "languages" in settings.`);
  if (t.doc.dirty) await saveDoc(t.doc);
  runFormatter(t.doc, fmt);
}

async function runFormatter(doc, template) {
  const q = "'" + doc.path.replace(/'/g, "'\\''") + "'";
  const cmd = template.replaceAll('{file}', q);
  const id = await invoke('run_shell', { command: cmd, label: 'Format' }).catch(() => null);
  if (id === null) return;
  state.jobs.set(id, {
    label: 'Format',
    onExit: async () => {
      const data = await invoke('read_file', { path: doc.path }).catch(() => null);
      if (data && data.text !== doc.diskText()) {
        const text = data.text.replace(/\r\n/g, '\n');
        E.docDispatch(doc, { changes: { from: 0, to: doc.state.doc.length, insert: text } });
        doc.saved = doc.state.doc;
        doc.dirty = false;
        renderTabs();
      }
    },
  });
}

const analyzeTimers = new WeakMap();
function scheduleAnalyze(doc, delay = 280) {
  clearTimeout(analyzeTimers.get(doc));
  analyzeTimers.set(
    doc,
    setTimeout(async () => {
      if (!state.docs.has(doc.path)) return;
      const res = await invoke('analyze_file', { path: doc.path, text: doc.text() }).catch(() => null);
      if (!res || !state.docs.has(doc.path)) return;
      doc.symbols = res.symbols;
      doc.diag.live = settings().editor.live_problems ? res.problems.map((p) => ({ file: doc.path, line: p.line, column: p.col, severity: p.severity, message: p.message, code: p.code || 'cascade-ide', length: p.length, fix: p.fix || null, category: p.category || null })) : [];
      E.pushDiagnostics(doc);
      if (activeTab()?.doc === doc) {
        renderOutline();
        renderCrumbs(state.group);
      }
      renderProblems();
      updateStatus();
    }, delay),
  );
}

function renderOutline() {
  const box = $('#outline');
  const t = activeTab();
  if (!t?.doc?.symbols) return box.replaceChildren(el('div', { class: 'muted small' }, 'No symbols'));
  const line = t.view ? E.lineCol(t.view).line : 0;
  const syms = t.doc.symbols.filter((s) => !(s.kind === 'variable' && s.depth > 0));
  let current = null;
  for (const s of syms) if (s.line <= line) current = s;
  box.replaceChildren(...syms.map((s) => el('div', { class: 'node' + (s === current ? ' selected' : ''), style: `padding-left:${4 + s.depth * 12}px`, title: s.signature, onclick: () => revealLine(t, s.line, s.col, s.name.length) }, el('span', { class: 'twist sym-' + s.kind }, ICON[s.kind] || '·'), s.name)));
  box.querySelector('.selected')?.scrollIntoView({ block: 'nearest' });
}

const treeState = new Map();
async function renderTree() {
  const box = $('#tree');
  if (!state.root) return box.replaceChildren(el('div', { class: 'muted small' }, 'No folder open.'), el('button', { onclick: () => runCommand('file.openFolder') }, 'Open Folder'));
  const gitMap = new Map((state.git?.files || []).map((f) => [f.path, f.code]));
  const dirty = new Set([...state.docs.values()].filter((d) => d.dirty).map((d) => d.path));
  async function build(dir, depth) {
    let entries;
    try {
      entries = await invoke('list_dir', { path: dir });
    } catch {
      return [];
    }
    const out = [];
    for (const e of entries) {
      const open = treeState.get(e.path);
      const code = gitMap.get(e.path) || (e.is_dir ? [...gitMap].find(([p]) => p.startsWith(e.path + '/'))?.[1] : null);
      const letter = code ? (code.includes('?') ? 'U' : code.includes('U') || code === 'AA' || code === 'DD' ? '!' : code.trim()[0]) : '';
      const node = el(
        'div',
        {
          class: 'node' + (activeTab()?.doc?.path === e.path ? ' selected' : '') + (letter ? ' git-' + (letter === '!' ? 'C' : letter) : ''),
          style: `padding-left:${4 + depth * 12}px`,
          'data-path': e.path,
          title: e.path,
          draggable: e.is_dir ? 'false' : 'true',
          ondragstart: (ev) => ev.dataTransfer.setData('text/plain', e.path),
          onclick: async () => {
            if (e.is_dir) {
              treeState.set(e.path, !open);
              renderTree();
            } else openFile(e.path);
          },
          oncontextmenu: (ev) => (ev.preventDefault(), treeMenu(ev, e)),
        },
        el('span', { class: 'twist' }, e.is_dir ? (open ? '▾' : '▸') : ''),
        el('span', { class: 'name' }, e.name),
        dirty.has(e.path) ? el('span', { class: 'dot' }, '●') : null,
        letter && !e.is_dir ? el('span', { class: 'git' }, letter) : letter ? el('span', { class: 'git' }, '•') : null,
      );
      out.push(node);
      if (e.is_dir && open) out.push(...(await build(e.path, depth + 1)));
    }
    return out;
  }
  box.replaceChildren(...(await build(state.root, 0)));
}

function revealInTree(path, expand = false) {
  if (expand && state.root && path.startsWith(state.root)) {
    let d = dirname(path);
    let changed = false;
    while (d.length > state.root.length) {
      if (!treeState.get(d)) {
        treeState.set(d, true);
        changed = true;
      }
      d = dirname(d);
    }
    if (changed) return renderTree().then(() => revealInTree(path));
  }
  $$('#tree .node').forEach((n) => n.classList.toggle('selected', n.dataset.path === path));
  $('#tree .node.selected')?.scrollIntoView({ block: 'nearest' });
}

function treeMenu(ev, entry) {
  const dir = entry.is_dir ? entry.path : dirname(entry.path);
  showMenu(ev.clientX, ev.clientY, [
    ['New File…', () => newPath(dir, false)],
    ['New Folder…', () => newPath(dir, true)],
    '-',
    entry.is_dir ? null : ['Open to the Side', () => (state.groups.length < 4 ? openFile(entry.path, 0, 0, 0, { group: createGroup(state.group) }) : openFile(entry.path))],
    entry.is_dir ? null : ['Preview in Cascade IDE', () => previewFile(entry.path)],
    entry.is_dir || !state.git?.repo ? null : ['Open Changes', () => openDiff(entry.path)],
    '-',
    ['Rename…', () => renamePath(entry)],
    ['Delete', () => deletePath(entry)],
    '-',
    ['Open in Terminal', () => hooks.openTerminalAt?.(dir)],
    ['Copy Path', () => navigator.clipboard?.writeText(entry.path)],
    ['Copy Relative Path', () => navigator.clipboard?.writeText(rel(entry.path))],
  ]);
}

document.addEventListener('mousedown', (e) => {
  if (!$('#menu').contains(e.target)) $('#menu').hidden = true;
});

async function newPath(dir, isDir) {
  const name = await prompt(isDir ? 'New folder name' : 'New file name (folders allowed, e.g. src/main.rs)');
  if (!name) return;
  if (name.split(/[\\/]/).includes('..')) return toast('Names cannot contain ..', true);
  const path = dir + '/' + name;
  await call('create_path', { path, dir: isDir });
  treeState.set(dir, true);
  await renderTree();
  if (!isDir) openFile(path);
}

async function renamePath(entry) {
  const name = await prompt('Rename to', basename(entry.path));
  if (!name || name === basename(entry.path)) return;
  const to = entry.path.replace(/[^\\/]*$/, name);
  if (hooks.moveWithRefactor) return hooks.moveWithRefactor(entry.path, to);
  await call('rename_path', { from: entry.path, to });
  const doc = state.docs.get(entry.path);
  if (doc) for (const t of [...doc.tabs]) removeTab(t);
  if (doc) openFile(to);
  renderTree();
}

async function deletePath(entry) {
  const ok = await confirmDialog(`Delete ${basename(entry.path)}${entry.is_dir ? ' and everything inside it' : ''}? This cannot be undone.`, ['Delete', 'Cancel']);
  if (ok !== 'Delete') return;
  await call('delete_path', { path: entry.path });
  for (const d of [...state.docs.values()]) if (d.path === entry.path || d.path.startsWith(entry.path + '/')) for (const t of [...d.tabs]) removeTab(t);
  renderTree();
}

async function openFolder(path, restore = true) {
  if (!path) path = await invoke('pick_folder');
  if (!path) return;
  if (state.root && state.root !== path) {
    if (!(await closeAll())) return;
  }
  const ws = await call('open_workspace', { path });
  state.root = ws.root;
  state.workspace = ws;
  state.files = null;
  document.title = `${ws.name} — Cascade IDE`;
  $('#explorer-title').textContent = ws.name.toUpperCase();
  $('#sb-index').textContent = 'indexing…';
  const recent = JSON.parse(localStorage.getItem('cascade-ide.recent') || '[]').filter((p) => p !== ws.root);
  recent.unshift(ws.root);
  localStorage.setItem('cascade-ide.recent', JSON.stringify(recent.slice(0, 10)));
  await loadConfig();
  treeState.clear();
  await refreshGit();
  renderTree();
  loadExtensions();
  hooks.onWorkspace?.(restore);
}

async function closeAll() {
  for (const g of [...state.groups]) for (const t of [...g.tabs]) if (!(await closeTab(t))) return false;
  return true;
}

function allProblems() {
  const out = [];
  for (const p of state.buildProblems) out.push({ ...p.diagnostic, explanation: p.explanation, source: 'build' });
  for (const d of state.docs.values()) out.push(...d.diag.live.map((p) => ({ ...p, source: 'live' })), ...(d.diag.inj || []).map((p) => ({ ...p, file: d.path, source: 'live' })));
  for (const [name, list] of state.extProblems) out.push(...list.map((p) => ({ ...p, source: name })));
  return out;
}

function renderProblems() {
  const list = allProblems();
  const box = $('#problems');
  if (!list.length) return box.replaceChildren(el('div', { class: 'muted' }, 'No problems. Build or run to check your code.'));
  const byFile = new Map();
  list.forEach((p, i) => {
    const f = p.file ? resolvePath(p.file) : '';
    (byFile.get(f) || byFile.set(f, []).get(f)).push([p, i]);
  });
  box.replaceChildren(
    ...[...byFile].flatMap(([f, items]) => [
      el('div', { class: 'problem-file' }, f ? basename(f) : 'General', el('span', { class: 'muted small' }, f ? '  ' + rel(dirname(f)) : ''), el('span', { class: 'badge' }, items.length)),
      ...items.map(([p, i]) =>
        el(
          'div',
          {
            class: 'problem' + (state.selectedProblem === i ? ' selected' : ''),
            onclick: async () => {
              state.selectedProblem = i;
              renderProblems();
              showProblemDetail(p);
              if (f) openFile(f, p.line, p.column);
            },
          },
          el('span', { class: 'sev-' + p.severity }, p.severity === 'error' ? '⊗' : p.severity === 'warning' ? '⚠' : 'ℹ'),
          el('span', { class: 'grow' }, p.message),
          el('span', { class: 'muted small' }, `${p.code ? p.code + ' · ' : ''}${p.source} ${p.line ? `[Ln ${p.line}${p.column ? `, Col ${p.column}` : ''}]` : ''}`),
        ),
      ),
    ]),
  );
}

async function showProblemDetail(p) {
  const text = p.explanation || (await invoke('explain_problem', { file: p.file || null, line: p.line || 0, message: p.message, code: p.code || null }));
  $('#problem-detail').replaceChildren(el('div', { style: 'font-weight:600;margin-bottom:6px' }, 'What this means'), el('div', {}, text), el('div', { class: 'mono muted', style: 'margin-top:8px' }, p.message));
}

function showPanel(name) {
  $('#panel').classList.remove('collapsed');
  $$('#panel-tabs > button[data-panel]').forEach((b) => b.classList.toggle('active', b.dataset.panel === name));
  $$('.panel-body').forEach((b) => (b.hidden = b.dataset.panel !== name));
  state.panel = name;
  $('#panel-tools').replaceChildren();
  if (name === 'terminal') {
    if (!state.terminals.length) restoreTerminals().then((r) => r || state.terminals.length || newTerminal());
    else fitTerminal();
    $('#panel-tools').append(...terminalTools());
  }
  if (name === 'output') $('#panel-tools').append(el('button', { onclick: () => $('#output').replaceChildren() }, 'Clear'), el('button', { onclick: () => state.lastJob && invoke('kill_job', { id: state.lastJob }) }, '■ Stop'));
  hooks.onPanel?.(name);
}

const URL_RE = /\bhttps?:\/\/(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])(?::\d+)?(?:\/[^\s'"<>]*)?/g;
function appendOutput(box, text, isErr, head = false) {
  const line = el('div', { class: head ? 'line-head' : isErr ? 'line-err' : '' });
  let last = 0;
  for (const m of text.matchAll(URL_RE)) {
    line.append(text.slice(last, m.index));
    const url = m[0].replace('0.0.0.0', 'localhost');
    line.append(el('span', { class: 'url-chip', title: 'Open in Cascade IDE preview', onclick: () => openPreview(url) }, '▶ ' + url));
    last = m.index + m[0].length;
    if (!state.announced?.has(url)) {
      (state.announced ||= new Set()).add(url);
      toast(`Server detected: ${url} · click it in Output to preview inside Cascade IDE`);
    }
  }
  line.append(text.slice(last));
  const stick = box.scrollTop + box.clientHeight >= box.scrollHeight - 30;
  box.append(line);
  while (box.childElementCount > 5000) box.firstChild.remove();
  if (stick) box.scrollTop = box.scrollHeight;
}

function setupJobs() {
  listen('job-start', ({ payload: p }) => {
    const job = state.jobs.get(p.id) || {};
    job.label = p.label;
    state.jobs.set(p.id, job);
    if (p.label === 'Debug' || p.label === 'Format' || job.quiet) return;
    state.lastJob = p.id;
    state.buildProblems = [];
    const out = $('#output');
    out.replaceChildren();
    appendOutput(out, `▶ ${p.label}: ${p.command}`, false, true);
    appendOutput(out, `  sandbox: ${p.sandbox} · ${p.speed}`, false, true);
    $('#sb-job').textContent = '⟳ ' + p.label;
    showPanel('output');
    setBuildMarkers();
    renderProblems();
  });
  listen('toast', ({ payload }) => toast(payload));
  listen('job-output', ({ payload }) => {
    const job = state.jobs.get(payload.id);
    if (job?.onLine) for (const [err, line] of payload.lines) job.onLine(line, err);
    if (payload.id !== state.lastJob) return;
    const box = $('#output');
    for (const [err, line] of payload.lines) appendOutput(box, line, err);
  });
  listen('job-exit', ({ payload }) => {
    const job = state.jobs.get(payload.id);
    if (job?.onExit) job.onExit(payload);
    state.jobs.delete(payload.id);
    if (payload.id !== state.lastJob) return;
    $('#sb-job').textContent = '';
    state.buildProblems = payload.problems;
    const errors = payload.problems.filter((p) => p.diagnostic.severity === 'error').length;
    const ok = payload.code === 0;
    appendOutput($('#output'), `■ ${payload.label} finished with exit code ${payload.code ?? 'killed'} — ${errors} error(s), ${payload.problems.length - errors} other`, !ok, ok);
    setBuildMarkers();
    renderProblems();
    updateStatus();
    if (!ok && payload.problems.length) {
      showPanel('problems');
      state.selectedProblem = 0;
      showProblemDetail({ ...payload.problems[0].diagnostic, explanation: payload.problems[0].explanation });
      renderProblems();
    }
    hooks.onJobExit?.(payload);
  });
}

function setBuildMarkers() {
  const byFile = new Map();
  for (const p of state.buildProblems) {
    const f = resolvePath(p.diagnostic.file);
    if (!f) continue;
    (byFile.get(f) || byFile.set(f, []).get(f)).push(p.diagnostic);
  }
  for (const d of state.docs.values()) {
    const next = byFile.get(d.path) || [];
    if (!next.length && !d.diag.build.length) continue;
    d.diag.build = next;
    E.pushDiagnostics(d);
  }
}

async function runAction(action) {
  if (!state.root) return toast('Open a folder first.', true);
  const target = settings().cross_target || null;
  await saveAll();
  const t = activeTab();
  const file = t?.doc ? t.doc.path : null;
  await call('run_action', { action, target, file }).catch(() => {});
}

function openPreview(url) {
  $('#preview').hidden = false;
  $('#sash-preview').hidden = false;
  if (url) {
    state.previewDoc = null;
    $('#pv-url').value = url;
    state.previewHistory.push(url);
    $('#pv-frame').removeAttribute('srcdoc');
    $('#pv-frame').removeAttribute('sandbox');
    $('#pv-frame').src = url;
  }
}

async function previewFile(path = activeTab()?.doc?.path) {
  if (!path) return;
  if (/\.(md|markdown)$/i.test(path)) {
    const doc = state.docs.get(path);
    openPreview(null);
    state.previewDoc = doc || null;
    return renderMarkdown(doc ? doc.text() : (await invoke('read_file', { path })).text);
  }
  const url = await call('preview_url', { path });
  openPreview(url);
}

const mdTimers = new WeakMap();
function scheduleMarkdown(doc, delay = 200) {
  clearTimeout(mdTimers.get(doc));
  mdTimers.set(doc, setTimeout(() => renderMarkdown(doc.text()), delay));
}

async function renderMarkdown(text) {
  const html = await invoke('markdown_html', { text });
  const cs = getComputedStyle(document.documentElement);
  const css = `body{font:14px/1.6 system-ui,sans-serif;max-width:860px;margin:24px auto;padding:0 20px;color:${cs.getPropertyValue('--text')};background:${cs.getPropertyValue('--editor')}}pre,code{font-family:${cs.getPropertyValue('--mono')};background:rgba(127,127,127,.15);border-radius:4px}pre{padding:10px;overflow:auto}code{padding:1px 4px}a{color:${cs.getPropertyValue('--accent')}}table{border-collapse:collapse}td,th{border:1px solid rgba(127,127,127,.3);padding:4px 8px}img{max-width:100%}blockquote{border-left:3px solid rgba(127,127,127,.4);margin:0;padding-left:12px;color:${cs.getPropertyValue('--weak')}}`;
  const frame = $('#pv-frame');
  frame.setAttribute('sandbox', '');
  frame.removeAttribute('src');
  frame.srcdoc = `<!doctype html><meta charset="utf-8"><style>${css}</style>${html}`;
  $('#pv-url').value = 'markdown preview';
}

function setupPreview() {
  $('#pv-url').addEventListener('keydown', (e) => {
    if (e.key !== 'Enter') return;
    let u = e.target.value.trim();
    if (!/^https?:\/\//.test(u)) u = (/^(localhost|127\.|\[::1\])/.test(u) ? 'http://' : 'https://') + u;
    openPreview(u);
  });
  $('#pv-reload').onclick = () => {
    const f = $('#pv-frame');
    if (f.hasAttribute('srcdoc') && state.previewDoc) scheduleMarkdown(state.previewDoc, 0);
    else f.src = f.src;
  };
  $('#pv-back').onclick = () => {
    state.previewHistory.pop();
    const prev = state.previewHistory.pop();
    if (prev) openPreview(prev);
  };
  $('#pv-file').onclick = () => previewFile();
  $('#pv-window').onclick = () => {
    const u = $('#pv-url').value;
    if (/^https?:/.test(u)) call('open_window', { url: u });
  };
  $('#pv-close').onclick = () => {
    $('#preview').hidden = true;
    $('#sash-preview').hidden = true;
    $('#pv-frame').src = 'about:blank';
    state.previewDoc = null;
  };
}

async function refreshGit() {
  if (!state.root) return;
  const g = await invoke('git_status').catch(() => null);
  state.git = g;
  $('#sb-branch').textContent = g?.repo ? '⎇ ' + g.branch.replace(/\.\.\..*/, '') : '';
  hooks.renderGit?.(g);
  renderTree();
}

async function gitOp(op, path, message) {
  const id = await call('git', { op, path: path || null, message: message || null }).catch(() => null);
  if (id !== null) state.jobs.set(id, { onExit: () => setTimeout(refreshGit, 100) });
  return id;
}

async function openDiff(path) {
  const original = await call('git_head_text', { path }).catch(() => null);
  if (original === null) return;
  const doc = await getDoc(path);
  const g = state.group;
  let tab = g.tabs.find((t) => t.kind === 'diff' && t.doc === doc);
  if (!tab) {
    tab = { kind: 'diff', doc, group: g, dom: el('div', { class: 'page-host merge-host' }), view: null };
    doc.tabs.add(tab);
    tab.merge = E.mergeView(tab.dom, original, doc, tab);
    g.tabs.push(tab);
  }
  activate(tab);
}

function compareTexts(a, b, left, right, doc) {
  const g = state.group;
  const tab = { kind: 'compare', group: g, title: `${left} ↔ ${right}${doc ? ' · ' + basename(doc.path) : ''}`, dom: el('div', { class: 'page-host merge-host' }) };
  tab.merge = E.simpleMergeView(tab.dom, a, b, doc?.info);
  g.tabs.push(tab);
  activate(tab);
}
hooks.compareTexts = compareTexts;

function openPage(id, title, icon, render) {
  const g = state.group || state.groups[0];
  for (const grp of state.groups) {
    const t = grp.tabs.find((x) => x.kind === 'page' && x.pageId === id);
    if (t) return activate(t), t;
  }
  const tab = { kind: 'page', pageId: id, title, icon, group: g, dom: el('div', { class: 'page-host' }) };
  render(tab.dom, tab);
  g.tabs.push(tab);
  activate(tab);
  return tab;
}

async function loadExtensions() {
  const list = await invoke('extensions_list').catch(() => []);
  state.extensionList = list;
  hooks.onExtensions?.(list);
  $('#ext-list').replaceChildren(
    ...(list.length ? [] : [el('div', { class: 'muted small' }, 'No extensions found. Copy examples/extensions/todo-finder into .cascade-ide/extensions to try one.')]),
    ...list.map((x) =>
      el(
        'div',
        { class: 'ext' },
        el('div', { class: 'title' }, `${x.name} ${x.version}`, x.running ? el('span', { class: 'git-A small' }, '  ● running') : null),
        x.description ? el('div', { class: 'small' }, x.description) : null,
        el('div', { class: 'muted small' }, 'permissions: ' + (x.permissions.join(', ') || 'none')),
        x.error ? el('div', { class: 'sev-error small' }, x.error) : null,
        el(
          'div',
          { class: 'row' },
          el('button', { class: x.running ? '' : 'primary', onclick: async () => {
            await call('extension_toggle', { name: x.name, enable: !x.running });
            if (x.running) state.extProblems.delete(x.name);
            loadExtensions();
            renderProblems();
          } }, x.running ? 'Disable' : 'Enable'),
          ...(x.running ? x.commands.map(([id, title]) => el('button', { onclick: () => extensionCommand(x.name, id) }, title)) : []),
        ),
      ),
    ),
  );
  if (localStorage.getItem('cascade-exp.ide-ext') === 'true') await listVsCodeExtensions();
}

async function listVsCodeExtensions() {
  const list = await invoke('vscode_extensions').catch(() => []);
  const install = el('button', { class: 'primary', onclick: async () => {
    const path = await prompt('Path of a .vsix file', '', 'C:\Downloads\extension.vsix');
    if (!path) return;
    try {
      await invoke('vscode_install', { path });
      toast('Installed. Snippets, themes and keys of the extension apply after reload.');
      loadExtensions();
    } catch (e) { toast(e, true); }
  } }, 'Install .vsix');
  $('#ext-list').append(
    el('div', { class: 'title' }, 'VS Code extensions (experimental)'),
    el('div', { class: 'muted small' }, 'Snippets, themes, keys, languages and grammars are read. Extension code does not run.'),
    install,
    ...list.map((x) => el('div', { class: 'ext' },
      el('div', { class: 'title' }, `${x.name} ${x.version}`),
      x.description ? el('div', { class: 'small' }, x.description) : null,
      el('div', { class: 'muted small' }, `${x.snippets} snippets, ${x.themes} themes, ${x.keybindings} keys, ${x.languages} languages, ${x.commands} commands` + (x.needs_host.length ? ` · not supported: ${x.needs_host.join(', ')}` : '')),
    )),
  );
}

function extensionCommand(name, command) {
  const t = activeTab();
  invoke('extension_command', { name, command, path: t?.doc?.path || null, text: t?.doc ? t.doc.text() : null, line: t?.view ? E.lineCol(t.view).line : 1 }).catch((e) => toast(e, true));
}

function setupExtensions() {
  hooks.extensionCommand = extensionCommand;
  hooks.renderProblems = renderProblems;
  listen('extension-request', async ({ payload: r }) => {
    if (r.type === 'log') appendOutput($('#output'), `[${r.extension}] ${r.line}`, false);
    else if (r.type === 'message') toast(r.text);
    else if (r.type === 'problems') {
      state.extProblems.set(r.extension, r.items);
      const byFile = new Map();
      for (const [, items] of state.extProblems) for (const p of items) {
        const f = resolvePath(p.file);
        if (f) (byFile.get(f) || byFile.set(f, []).get(f)).push(p);
      }
      for (const d of state.docs.values()) {
        d.diag.ext = byFile.get(d.path) || [];
        E.pushDiagnostics(d);
      }
      renderProblems();
      updateStatus();
    } else if (r.type === 'open_file') openFile(r.path, r.line);
    else if (r.type === 'replace_text') {
      const tab = await openFile(r.path);
      if (tab) E.docDispatch(tab.doc, { changes: { from: 0, to: tab.doc.state.doc.length, insert: r.text } });
    }
  });
  listen('extension-stopped', () => loadExtensions());
}

async function symbolSearch(q) {
  const box = $('#symbol-results');
  const res = await invoke('workspace_symbols', { query: q }).catch(() => []);
  box.replaceChildren(...res.map((s) => el('div', { class: 'item', title: s.signature, onclick: () => openFile(s.path, s.line, s.col, s.name.length) }, `${ICON[s.kind] || '·'} ${s.name}`, el('span', { class: 'detail' }, `${rel(s.path)}:${s.line}`))));
}

async function findUsages() {
  const t = activeTab();
  if (!t?.view) return;
  const pos = t.view.state.selection.main.head;
  const name = await invoke('word_at_offset', { path: t.doc.path, text: t.doc.text(), offset: pos });
  if (!name) return toast('Put the cursor on a name first.');
  showPanel('references');
  $('#references').replaceChildren(el('div', { class: 'muted' }, `Searching usages of ${name}…`));
  const refs = await call('references', { name, path: t.doc.path, offset: pos, buffers: { ...E.openBuffers(), [t.doc.path]: t.doc.text() } }).catch(() => []);
  const byFile = new Map();
  for (const r of refs) (byFile.get(r.path) || byFile.set(r.path, []).get(r.path)).push(r);
  $('#references').replaceChildren(
    el('div', { style: 'font-weight:600' }, `${refs.length} usage(s) of ${name} in ${byFile.size} file(s)`),
    ...[...byFile].flatMap(([p, list]) => [el('div', { class: 'ref-file' }, rel(p)), ...list.map((r) => el('div', { class: 'item mono', onclick: () => openFile(p, r.line, r.col, name.length) }, `${r.line}:${r.col}  ${r.line_text.trim()}`))]),
  );
}

function commandList() {
  const cmds = [...state.commands];
  for (const [id, title] of E.EDITOR_COMMANDS) cmds.push({ id, title: 'Editor: ' + title });
  for (const t of settings().tasks) cmds.push({ id: 'task:' + t.name, title: 'Task: ' + t.name });
  for (const x of state.extensionList || []) if (x.running) for (const [id, title] of x.commands) cmds.push({ id: `ext:${x.name}:${id}`, title: `${x.name}: ${title}` });
  for (const th of state.config.config.themes) cmds.push({ id: 'theme:' + th.name, title: 'Color Theme: ' + th.name });
  for (const [id, c] of state.userCommands) cmds.push({ id, title: c.title });
  const keys = new Map();
  for (const b of state.config.config.bindings) if (!keys.has(b.command)) keys.set(b.command, b.key);
  return cmds.map((c) => ({ ...c, key: keys.get(c.id) || '' }));
}

async function openPalette(prefix = '', everywhere = false) {
  const p = $('#palette');
  const input = $('#palette-input');
  p.hidden = false;
  input.value = prefix;
  input.placeholder = 'Search files by name (> commands · # symbols · @ symbols in file · : line)';
  input.focus();
  state.palette = { selected: 0, items: [], everywhere };
  if (everywhere) input.placeholder = 'Search everywhere: files, symbols, commands and settings';
  if (!state.files && state.root) state.files = await invoke('project_files').catch(() => []);
  refreshPalette();
}

function quickPick(items, placeholder = '') {
  return new Promise((resolve) => {
    const p = $('#palette');
    const input = $('#palette-input');
    p.hidden = false;
    input.value = '';
    input.placeholder = placeholder;
    input.focus();
    state.palette = { selected: 0, items: [], custom: { items, resolve } };
    refreshPalette();
  });
}
hooks.quickPick = quickPick;

function closePalette(result) {
  $('#palette').hidden = true;
  const custom = state.palette?.custom;
  state.palette = null;
  if (custom) custom.resolve(result ?? null);
  const t = activeTab();
  if (t?.view && !custom) t.view.focus();
}

let paletteSeq = 0;
async function refreshPalette() {
  const q = $('#palette-input').value;
  const seq = ++paletteSeq;
  let items = [];
  const custom = state.palette?.custom;
  if (custom) {
    items = custom.items
      .map((it) => ({ it, m: fuzzy(q, it.label) }))
      .filter((x) => x.m)
      .sort((a, b) => (q ? b.m.score - a.m.score : 0))
      .map(({ it, m }) => ({ label: it.label, positions: m.positions, detail: it.detail, description: it.description, pick: it.value ?? it }));
  } else if (q.startsWith('>')) {
    const query = q.slice(1).trim();
    const recent = JSON.parse(localStorage.getItem('cascade-ide.recentCommands') || '[]');
    items = commandList()
      .map((c) => ({ c, m: fuzzy(query, c.title) || (c.english && fuzzy(query, c.english) ? { score: fuzzy(query, c.english).score - 1, positions: [] } : null) }))
      .filter((x) => x.m)
      .sort((a, b) => (query ? b.m.score - a.m.score : (recent.indexOf(a.c.id) + 1 || 999) - (recent.indexOf(b.c.id) + 1 || 999)))
      .slice(0, 120)
      .map(({ c, m }) => ({ label: c.title, positions: m.positions, detail: c.key, description: !query && recent.includes(c.id) ? 'recently used' : '', run: () => runCommand(c.id, true) }));
  } else if (q.startsWith('#')) {
    const res = await invoke('workspace_symbols', { query: q.slice(1).trim() }).catch(() => []);
    items = res.map((s) => ({ label: `${ICON[s.kind] || '·'} ${s.name}`, detail: `${rel(s.path)}:${s.line}`, run: () => openFile(s.path, s.line, s.col, s.name.length) }));
  } else if (q.startsWith('@')) {
    const t = activeTab();
    const query = q.slice(1).trim();
    items = (t?.doc?.symbols || [])
      .filter((s) => !(s.kind === 'variable' && s.depth > 0))
      .map((s) => ({ s, m: fuzzy(query, s.name) }))
      .filter((x) => x.m)
      .sort((a, b) => (query ? b.m.score - a.m.score : a.s.line - b.s.line))
      .map(({ s, m }) => ({ label: `${'  '.repeat(s.depth)}${ICON[s.kind] || '·'} ${s.name}`, positions: m.positions.map((i) => i + s.depth * 2 + 2), detail: `line ${s.line}`, run: () => revealLine(t, s.line, s.col, s.name.length) }));
  } else if (q.startsWith(':')) {
    const [ln, col] = q.slice(1).split(/[:,]/).map((x) => parseInt(x, 10));
    const t = activeTab();
    items = ln && t?.view ? [{ label: `Go to line ${ln}${col ? `, column ${col}` : ''}`, detail: `of ${t.view.state.doc.lines}`, run: () => revealLine(t, ln, col || 1) }] : [{ label: t?.view ? `Type a line number between 1 and ${t.view.state.doc.lines}` : 'Open a file first', run: () => {} }];
  } else {
    const files = state.files || [];
    const openDocs = new Set(state.docs.keys());
    const scored = [];
    const query = q.replace(/\s+/g, '');
    for (const f of files) {
      const name = basename(f);
      const m = fuzzy(query, name);
      const r = m ? null : fuzzy(query, rel(f));
      const best = m ? { score: m.score + 10 + (openDocs.has(f) ? 3 : 0), positions: m.positions } : r;
      if (best) scored.push({ f, name, best });
      if (scored.length > 4000) break;
    }
    items = scored
      .sort((a, b) => b.best.score - a.best.score)
      .slice(0, 80)
      .map(({ f, name, best }) => ({ label: name, positions: best.positions.length && best.positions.every((i) => i < name.length) ? best.positions : [], detail: rel(dirname(f)), run: () => openFile(f) }));
    if (!files.length) items = [{ label: state.root ? 'No files' : 'Open a folder to search files', run: () => (state.root ? null : runCommand('file.openFolder')) }];
    if (state.palette?.everywhere && query.length >= 2) {
      items = items.filter((x) => x.label !== 'No files').slice(0, 30).map((x) => ({ ...x, description: 'file' }));
      const cmds = commandList()
        .map((c) => ({ c, m: fuzzy(query, c.title) || (c.english && fuzzy(query, c.english) ? { score: fuzzy(query, c.english).score - 1, positions: [] } : null) }))
        .filter((x) => x.m)
        .sort((a, b) => b.m.score - a.m.score)
        .slice(0, 10)
        .map(({ c, m }) => ({ label: c.title, positions: m.positions, detail: c.key, description: c.id.startsWith('settings') ? 'setting' : 'action', run: () => runCommand(c.id, true) }));
      const syms = await invoke('workspace_symbols', { query }).catch(() => []);
      const symItems = syms.slice(0, 20).map((s) => ({ label: `${ICON[s.kind] || '·'} ${s.name}`, detail: `${rel(s.path)}:${s.line}`, description: 'symbol', run: () => openFile(s.path, s.line, s.col, s.name.length) }));
      items = [...symItems.slice(0, 8), ...items.slice(0, 12), ...cmds, ...symItems.slice(8), ...items.slice(12)];
    }
  }
  if (seq !== paletteSeq || !state.palette) return;
  state.palette.items = items;
  state.palette.selected = 0;
  renderPalette();
}

function renderPalette() {
  const { items, selected } = state.palette;
  const box = $('#palette-list');
  box.replaceChildren(
    ...items.map((it, i) =>
      el('div', { class: 'item' + (i === selected ? ' selected' : ''), onmousedown: (e) => (e.preventDefault(), choosePalette(it)) }, el('span', { class: 'label' }, highlightText(it.label, it.positions)), it.description ? el('span', { class: 'desc' }, it.description) : null, it.detail ? el('span', { class: 'key' }, it.detail) : null),
    ),
  );
  box.children[selected]?.scrollIntoView({ block: 'nearest' });
}

function choosePalette(it) {
  if (!it) return closePalette(null);
  if (state.palette?.custom) return closePalette(it.pick);
  closePalette(null);
  it.run?.();
}

function setupPalette() {
  const input = $('#palette-input');
  input.addEventListener('input', refreshPalette);
  input.addEventListener('keydown', (e) => {
    const p = state.palette;
    if (!p) return;
    if (e.key === 'ArrowDown') p.selected = Math.min(p.items.length - 1, p.selected + 1);
    else if (e.key === 'ArrowUp') p.selected = Math.max(0, p.selected - 1);
    else if (e.key === 'PageDown') p.selected = Math.min(p.items.length - 1, p.selected + 10);
    else if (e.key === 'PageUp') p.selected = Math.max(0, p.selected - 10);
    else if (e.key === 'Enter') {
      e.preventDefault();
      return choosePalette(p.items[p.selected]);
    } else if (e.key === 'Escape') return closePalette(null);
    else return;
    e.preventDefault();
    renderPalette();
  });
  input.addEventListener('blur', () => {
    const open = state.palette;
    setTimeout(() => open && state.palette === open && document.activeElement !== input && closePalette(null), 150);
  });
}

function showView(name) {
  const side = $('#sidebar');
  const current = $$('#activity .act[data-view]').find((b) => b.classList.contains('active'))?.dataset.view;
  if (current === name && !side.classList.contains('collapsed')) {
    side.classList.add('collapsed');
    $('#sash-side').hidden = true;
    return;
  }
  side.classList.remove('collapsed');
  $('#sash-side').hidden = false;
  $$('#activity .act[data-view]').forEach((b) => b.classList.toggle('active', b.dataset.view === name));
  $$('#sidebar .view').forEach((v) => (v.hidden = v.dataset.view !== name));
  if (name === 'git') refreshGit();
  if (name === 'extensions') loadExtensions();
  if (name === 'search') $('#symbol-query').focus();
  hooks.onView?.(name);
}

async function openConfig(kind) {
  const language = activeTab()?.doc?.info?.id || null;
  const path = await call('config_file', { kind, language });
  openFile(path);
}

async function runCommand(id, fromPalette = false) {
  if (fromPalette) {
    const recent = JSON.parse(localStorage.getItem('cascade-ide.recentCommands') || '[]').filter((x) => x !== id);
    recent.unshift(id);
    localStorage.setItem('cascade-ide.recentCommands', JSON.stringify(recent.slice(0, 12)));
  }
  const t = activeTab();
  const view = t?.view;
  switch (id) {
    case 'file.save': return saveActive();
    case 'file.saveAll': return saveAll();
    case 'file.close': return t && closeTab(t);
    case 'file.closeAll': return closeAll();
    case 'file.new': return state.root ? newPath(t?.doc ? dirname(t.doc.path) : state.root, false) : toast('Open a folder first.');
    case 'file.openFolder': return openFolder();
    case 'file.reopenClosed': {
      const last = closedStack.pop();
      return last && openFile(last.path, last.line);
    }
    case 'view.commandPalette': return openPalette('>');
    case 'nav.searchEverywhere': return openPalette('', true);
    case 'workspace.goToFile': return openPalette('');
    case 'workspace.goToSymbol': return openPalette('#');
    case 'editor.outline': return openPalette('@');
    case 'editor.goToLine': return openPalette(':');
    case 'editor.triggerSuggest': return view && E.runEditorCommand(view, 'cm:startCompletion');
    case 'editor.goToDefinition': return view && E.goToDefinition(view);
    case 'editor.findUsages': return findUsages();
    case 'editor.rename': return view && E.renameAt(view);
    case 'editor.toggleComment': return view && E.runEditorCommand(view, 'cm:toggleComment');
    case 'editor.format': return formatDocument();
    case 'editor.splitRight': return splitRight();
    case 'editor.focusGroup1':
    case 'editor.focusGroup2':
    case 'editor.focusGroup3': {
      const n = +id.slice(-1) - 1;
      const g = state.groups[n] || (n === state.groups.length && state.groups.length < 4 ? createGroup(state.groups.at(-1)) : null);
      if (!g) return;
      focusGroup(g);
      return g.active ? activate(g.active) : null;
    }
    case 'editor.moveToNextGroup':
      if (!t) return;
      return moveTab(t, state.groups[state.groups.indexOf(t.group) + 1] || (state.groups.length < 4 ? createGroup(t.group) : state.groups[0]));
    case 'editor.closeGroup': return state.group && closeGroup(state.group);
    case 'build.build': return runAction('build');
    case 'build.run': return runAction('run');
    case 'build.test': return runAction('test');
    case 'build.release': return runAction('release');
    case 'device.list': return sendToRepl('Devices', null, `${/Mac/.test(navigator.platform) ? 'xcrun simctl list devices available; ' : ''}adb devices -l\r`);
    case 'build.exportExecutable': return runAction('exportExecutable');
    case 'build.exportLibrary': return runAction('exportLibrary');
    case 'build.clean': return runAction('clean');
    case 'build.rebuild': return runAction('rebuild');
    case 'build.runFile': return runAction('run');
    case 'build.stop': return state.lastJob && invoke('kill_job', { id: state.lastJob });
    case 'view.explorer': return showView('explorer');
    case 'view.search': return showView('search');
    case 'view.git': return showView('git');
    case 'view.extensions': return showView('extensions');
    case 'view.toggleSide':
    case 'view.toggleFiles':
      $('#sidebar').classList.toggle('collapsed');
      return ($('#sash-side').hidden = $('#sidebar').classList.contains('collapsed'));
    case 'view.toggleBottom':
      $('#panel').classList.toggle('collapsed');
      return fitTerminal();
    case 'view.terminal': return showPanel('terminal');
    case 'view.problems': return showPanel('problems');
    case 'view.preview':
      if (!$('#preview').hidden) return $('#pv-close').click();
      return t?.doc && /\.(html?|md|markdown|svg)$/i.test(t.doc.path) ? previewFile() : openPreview(null);
    case 'view.zoomIn': return zoom(1);
    case 'view.zoomOut': return zoom(-1);
    case 'view.welcome': return hooks.showWelcomePage ? hooks.showWelcomePage() : null;
    case 'settings.open': return hooks.openSettingsUi ? hooks.openSettingsUi() : openConfig('settings');
    case 'settings.openJson': return openConfig('settings');
    case 'settings.projectSettings': return openConfig('project');
    case 'settings.keybindings': return openConfig('keybindings');
    case 'settings.newTheme': return openConfig('theme');
    case 'settings.newLanguage': return openConfig('language');
    case 'settings.snippets': return openConfig('snippets');
    case 'settings.userCss': return openConfig('css');
    case 'settings.userJs': return openConfig('js');
    case 'settings.reload': return loadConfig().then(() => toast('Settings reloaded.'));
    case 'workspace.reindex': return state.root && openFolder(state.root, false);
  }
  if (hooks.runCommand && (await hooks.runCommand(id)) !== undefined) return;
  if (id.startsWith('cm:')) return view && E.runEditorCommand(view, id);
  if (id.startsWith('task:')) return call('run_task', { name: id.slice(5) });
  if (id.startsWith('ext:')) {
    const [, name, ...rest] = id.split(':');
    return extensionCommand(name, rest.join(':'));
  }
  if (id.startsWith('theme:')) {
    const th = state.config.config.themes.find((x) => x.name === id.slice(6));
    if (th) {
      state.config.config.theme = th;
      applyTheme();
      toast(`Theme “${th.name}”. Set "theme" in settings to keep it.`);
    }
    return;
  }
  const user = state.userCommands.get(id);
  if (user) return user.run();
  toast('Unknown command: ' + id, true);
}

function zoom(d) {
  const s = settings();
  s.font_size = Math.min(40, Math.max(8, s.font_size + d));
  applyEditorVars();
  for (const g of state.groups) g.view?.requestMeasure();
}

function keyString(e) {
  const parts = [];
  if (e.ctrlKey || e.metaKey) parts.push('ctrl');
  if (e.shiftKey) parts.push('shift');
  if (e.altKey) parts.push('alt');
  let k = e.key;
  if (k === ' ') k = 'space';
  else if (e.code?.startsWith('Key')) k = e.code.slice(3);
  else if (e.code?.startsWith('Digit')) k = e.code.slice(5);
  else if (e.code === 'Backquote') k = '`';
  else if (e.code === 'Slash') k = '/';
  else if (e.code === 'Backslash') k = '\\';
  else if (e.code === 'Equal') k = '=';
  else if (e.code === 'Minus') k = '-';
  else if (e.code === 'Comma') k = ',';
  else if (e.code === 'Period') k = '.';
  else if (e.code === 'BracketLeft') k = '[';
  else if (e.code === 'BracketRight') k = ']';
  if (['Control', 'Shift', 'Alt', 'Meta'].includes(k)) return null;
  parts.push(k.toLowerCase());
  return parts.join('+');
}

const KEY_ALIASES = { cmd: 'ctrl', command: 'ctrl', mod: 'ctrl', meta: 'ctrl', control: 'ctrl', option: 'alt', plus: '=', slash: '/', backslash: '\\', comma: ',', minus: '-', period: '.', backquote: '`', space: 'space', escape: 'escape', esc: 'escape', up: 'arrowup', down: 'arrowdown', left: 'arrowleft', right: 'arrowright', del: 'delete', ins: 'insert', pgup: 'pageup', pgdn: 'pagedown', return: 'enter', bracketleft: '[', bracketright: ']' };

function normalizeKey(s) {
  return s
    .trim()
    .split(/\s+/)
    .map((chord) => {
      const p = chord.toLowerCase().split('+').map((x) => x.trim()).map((x) => KEY_ALIASES[x] || x);
      if (chord.endsWith('++')) p.splice(p.length - 2, 2, '=');
      const key = p.pop();
      const mods = ['ctrl', 'shift', 'alt'].filter((m) => p.includes(m));
      return [...mods, key].join('+');
    })
    .join(' ');
}

function setupKeys() {
  window.addEventListener(
    'keydown',
    (e) => {
      if (!$('#dialog').hidden || state.palette || state.recordingKey) return;
      const lone = e.key === 'Shift' ? 'shift' : e.key === 'Control' || e.key === 'Meta' ? 'ctrl' : null;
      const onlyThis = lone === 'shift' ? !e.ctrlKey && !e.altKey && !e.metaKey : lone === 'ctrl' ? !e.shiftKey && !e.altKey : false;
      if (lone && !e.repeat && onlyThis) {
        const now = performance.now();
        const dbl = state.lastMod?.key === lone && now - state.lastMod.at < 350;
        state.lastMod = dbl ? null : { key: lone, at: now };
        const b = dbl && state.config.config.bindings.find((x) => normalizeKey(x.key) === `${lone} ${lone}`);
        if (b) {
          e.preventDefault();
          return runCommand(b.command);
        }
        return;
      }
      const single = keyString(e);
      if (!single) return;
      state.lastMod = null;
      const pending = state.chord && performance.now() - state.chord.at < 1500 ? state.chord.key : null;
      state.chord = null;
      const k = pending ? pending + ' ' + single : single;
      if (state.keyMode && state.keyMode !== 'default' && document.activeElement?.closest('.cm-editor') && (state.keyMode === 'vim' ? /^(ctrl\+[a-z\[\]]|escape)$/ : /^(ctrl\+[a-z/ ]|alt\+[a-z<>%;])$/).test(k)) return;
      if (hooks.contextKey?.(k, e)) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      if (hooks.terminalKey?.(k)) return;
      if (state.panel === 'terminal' && document.activeElement?.closest('.term') && !k.startsWith('ctrl+shift') && k !== 'ctrl+`') return;
      const inInput = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName) && !document.activeElement.closest('.cm-editor');
      if (inInput && !/^(f\d+|ctrl\+shift\+p|ctrl\+p|escape)$/.test(k) && !k.startsWith('ctrl+')) return;
      const all = state.config.config.bindings.map((x) => ({ ...x, n: normalizeKey(x.key) }));
      let b = [...all].reverse().find((x) => x.n === k);
      if (!b && pending) b = [...all].reverse().find((x) => x.n === single);
      if (!b && !pending && all.some((x) => x.n.startsWith(single + ' '))) {
        e.preventDefault();
        e.stopPropagation();
        state.chord = { key: single, at: performance.now() };
        return toast(`(${single}) was pressed. Waiting for second key of chord…`, false, 1500);
      }
      if (!b) return;
      e.preventDefault();
      e.stopPropagation();
      runCommand(b.command);
    },
    true,
  );
}

function dragSash(sash, onMove) {
  sash.addEventListener('mousedown', (e) => {
    e.preventDefault();
    sash.classList.add('drag');
    document.body.classList.add('dragging');
    const move = (ev) => onMove(ev);
    const up = () => {
      sash.classList.remove('drag');
      document.body.classList.remove('dragging');
      removeEventListener('mousemove', move);
      removeEventListener('mouseup', up);
      fitTerminal();
      hooks.onLayoutChanged?.();
    };
    addEventListener('mousemove', move);
    addEventListener('mouseup', up);
  });
}

function setupSashes() {
  const root = document.documentElement.style;
  dragSash($('#sash-side'), (e) => root.setProperty('--side-width', Math.max(140, Math.min(700, e.clientX - 46)) + 'px'));
  dragSash($('#sash-bottom'), (e) => root.setProperty('--panel-height', Math.max(80, Math.min(innerHeight - 160, innerHeight - e.clientY - 24)) + 'px'));
  dragSash($('#sash-preview'), (e) => {
    const r = $('#work').getBoundingClientRect();
    root.setProperty('--preview-width', Math.max(200, Math.min(r.width - 200, r.right - e.clientX)) + 'px');
  });
}

function exposeApi() {
  window.cascade = {
    cm: E.CM,
    get editor() {
      return activeTab()?.view || null;
    },
    get state() {
      return state;
    },
    registerCommand(id, title, run) {
      state.userCommands.set(id, { title, run });
    },
    runCommand,
    openFile,
    notify: (m) => toast(m),
    log: (m) => appendOutput($('#output'), String(m), false),
    onSave: (fn) => state.saveHooks.push(fn),
    invoke,
    addStyle(css) {
      document.head.append(el('style', {}, css));
    },
  };
}

function wireStaticUi() {
  $$('#activity .act[data-view]').forEach((b) => (b.onclick = () => showView(b.dataset.view)));
  $$('[data-cmd]').forEach((b) => (b.onclick = () => runCommand(b.dataset.cmd)));
  startModes(runCommand);
  $('#settings-button').onclick = (e) => {
    const r = e.currentTarget.getBoundingClientRect();
    showMenu(r.right + 4, r.top - 200, [
      ['Command Palette…', () => openPalette('>')],
      ['Settings', () => runCommand('settings.open')],
      ['Settings (JSON)', () => openConfig('settings')],
      ['Project Settings (JSON)', () => openConfig('project')],
      ['Keyboard Shortcuts', () => runCommand('settings.keybindings')],
      ['Color Theme…', () => (hooks.pickTheme ? hooks.pickTheme() : openPalette('>Color Theme: '))],
      '-',
      ['Create Color Theme', () => openConfig('theme')],
      ['Define a Language', () => openConfig('language')],
      ['Snippets for Current Language', () => openConfig('snippets')],
      ['User Stylesheet (user.css)', () => openConfig('css')],
      ['User Script (user.js)', () => openConfig('js')],
      '-',
      ['Reload Settings', () => runCommand('settings.reload')],
    ]);
  };
  $('#refresh-tree').onclick = () => renderTree();
  $('#new-folder').onclick = () => state.root && newPath(state.root, true);
  $('#collapse-tree').onclick = () => (treeState.clear(), renderTree());
  $$('#panel-tabs > button[data-panel]').forEach((b) => (b.onclick = () => showPanel(b.dataset.panel)));
  $('#panel-close').onclick = () => $('#panel').classList.add('collapsed');
  $('#panel-max').onclick = () => $('#app').classList.toggle('panel-max');
  $('#ext-refresh').onclick = loadExtensions;
  let symTimer;
  $('#symbol-query').addEventListener('input', (e) => {
    clearTimeout(symTimer);
    symTimer = setTimeout(() => symbolSearch(e.target.value), 120);
  });
  $('#sb-problems').onclick = () => showPanel('problems');
  $('#sb-lang').onclick = () => pickLanguage();
  $('#sb-indent').onclick = () => pickIndent();
  $('#sb-pos').onclick = () => openPalette(':');
  addEventListener('beforeunload', (e) => {
    hooks.beforeUnload?.();
    if (!settings().hot_exit && [...state.docs.values()].some((d) => d.dirty)) e.preventDefault();
  });
  $('#tree').addEventListener('contextmenu', (e) => {
    if (e.target === $('#tree') && state.root) (e.preventDefault(), treeMenu(e, { path: state.root, is_dir: true }));
  });
}

async function pickLanguage() {
  const t = activeTab();
  if (!t?.doc) return;
  const pick = await quickPick(state.languages.map((l) => ({ label: l.name, detail: l.id, value: l })), 'Select language mode');
  if (!pick) return;
  t.doc.info = pick;
  t.doc.langName = pick.name;
  await E.loadLanguage(t.doc);
  updateStatus();
}

async function pickIndent() {
  toast('Set tab size and spaces per language under "languages" in Settings.');
  hooks.openSettingsUi?.('tab_size');
}

async function main() {
  const [config, languages] = await Promise.all([invoke('get_config'), invoke('get_languages')]);
  state.config = config;
  state.commands = config.commands.map(([id, title]) => ({ id, title }));
  state.languages = languages;
  for (const info of languages) for (const e of info.extensions) state.langByExt.set(e.toLowerCase(), info);
  applyTheme();
  applyEditorVars();
  const g = createGroup();
  state.group = g;
  g.dom.classList.add('focused');
  g.cmHost.hidden = true;
  wireStaticUi();
  setupPalette();
  setupKeys();
  setupSashes();
  setupJobs();
  setupTerminals();
  setupPreview();
  setupExtensions();
  exposeApi();
  await loadConfig();
  for (const m of hooks.modules || []) await m();
  listen('index-ready', ({ payload }) => {
    $('#sb-index').textContent = `${payload.files} files · ${payload.symbols} symbols`;
    toast(`Indexed ${payload.files} files (${payload.symbols} symbols) in ${payload.ms} ms`, false, 2500);
  });
  if (state.config.user_js) {
    try {
      const url = URL.createObjectURL(new Blob([state.config.user_js], { type: 'text/javascript' }));
      await import(url);
    } catch (e) {
      toast('user.js failed: ' + e, true, 8000);
    }
  }
  renderTree();
  renderProblems();
  updateStatus();
  const initial = await invoke('initial_folder').catch(() => null);
  const params = new URLSearchParams(location.search);
  const detached = params.get('open');
  if (params.get('root')) await openFolder(params.get('root'));
  else if (initial) await openFolder(initial);
  else if (hooks.restoreLastWorkspace) await hooks.restoreLastWorkspace();
  if (detached) await openFile(detached);
  updateWelcome();
  const ms = await invoke('startup_ms');
  $('#sb-startup').textContent = `ready in ${ms} ms`;
  report('info', `ready in ${ms} ms (ui ${Math.round(performance.now())} ms)`);
}

Object.assign(hooks, {
  runCommandBase: runCommand,
  openPreview,
  openFileApi: openFile,
  activate,
  closeTab,
  removeTab,
  openPage,
  openDiff,
  createGroup,
  focusGroup,
  getDoc,
  saveDoc,
  saveAll,
  closeAll,
  openFolder,
  showPanel,
  showView,
  appendOutput,
  refreshGit,
  gitOp,
  renderTabs,
  renderTree,
  renderProblems,
  updateStatus,
  revealLine,
  openPalette,
  openConfig,
  loadConfig,
  applyTheme,
  langInfoFor,
  treeState,
  dragSash,
  commandList,
  keyString,
  normalizeKey,
  scheduleAnalyze,
  splitRight,
  layoutGroups,
});

export { main };
