// This file holds a set of smaller tools that do not fit in a bigger module. It covers Cargo actions and feature selection, a sanitizer run, an unused dependency check, SSH key listing, notebook opening, a three-way merge, C++ template and include tools, a credentials prompt, and the editor's context menu.
//
//
// - `cargoAction` and `cargoFeatures`: run a Cargo command and pick the features to use.
// - `sanitizer` and `unusedDeps`: run a sanitizer build and report unused dependencies.
// - `sshKeys`: list the keys in the SSH folder.
// - `openNotebook`: opens a notebook file.
// - `merge3`: starts a three-way merge.
// - `goToGenerated`: from a file, opens the files that were generated from it after a build.
// - `newWindow` and `detachEditor`: open a file or the editor in a separate window.
// - `credentials`: lists the secrets kept in the system keychain, and adds, replaces or deletes them. A database password can be saved here as well.
// - `cppTemplates`, `cppInstantiations`, `cppIncludes`: C++ template and include helpers.
// - `editorMenu` and `mouseKey`: the editor's right-click menu and its mouse handling.
// - `extrasCommands`: the command list for these tools.

import { $, state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, confirmDialog, dialog, basename, settings, showMenu } from './core.js';
import * as E from './editor.js';
import { sendToRepl } from './terminal.js';

const rustOpts = { features: [], all: false, noDefault: false };

function currentPath() {
  return activeTab()?.doc?.path || null;
}

async function cargoAction(action) {
  const path = currentPath();
  const info = await invoke('rust_features', { path }).catch((e) => (toast(String(e), true), null));
  if (!info) return;
  let item = null;
  if (action === 'expand') {
    item = await prompt('Expand macros in item (empty for the whole crate)', info.item || '');
    if (item === null) return;
  }
  invoke('rust_run', { action, features: rustOpts.features, all: rustOpts.all, noDefault: rustOpts.noDefault, item, path })
    .then(() => hooks.showPanel?.('output'))
    .catch((e) => toast(String(e), true));
}

async function cargoFeatures() {
  const info = await invoke('rust_features', { path: currentPath() }).catch((e) => (toast(String(e), true), null));
  if (!info) return;
  for (;;) {
    const items = [
      { label: `${rustOpts.all ? '☑' : '☐'} --all-features`, value: '__all' },
      { label: `${rustOpts.noDefault ? '☑' : '☐'} --no-default-features`, value: '__nodef' },
      ...info.features.filter((f) => f !== 'default').map((f) => ({ label: `${rustOpts.features.includes(f) ? '☑' : '☐'} ${f}`, value: f })),
      { label: '✓ Done', value: '__done' },
    ];
    const v = await quickPick(items, `Cargo features for ${rel(info.dir) || basename(info.dir)}`);
    if (!v || v === '__done') break;
    if (v === '__all') rustOpts.all = !rustOpts.all;
    else if (v === '__nodef') rustOpts.noDefault = !rustOpts.noDefault;
    else rustOpts.features = rustOpts.features.includes(v) ? rustOpts.features.filter((f) => f !== v) : [...rustOpts.features, v];
  }
  toast(`Cargo: ${rustOpts.all ? 'all features' : rustOpts.features.join(', ') || 'default features'}${rustOpts.noDefault ? ', no defaults' : ''}`);
}

async function cargoMenu() {
  const a = await quickPick(['build', 'check', 'test', 'run', 'clippy', 'expand', 'doc', 'tree', 'bench', 'udeps', 'outdated', 'audit', 'fmt'].map((x) => ({ label: `cargo ${x}`, value: x })), 'Cargo (uses the selected features)');
  if (a) cargoAction(a);
}

async function sanitizer() {
  const kind = await quickPick([
    { label: 'AddressSanitizer', detail: 'out-of-bounds, use-after-free', value: 'address' },
    { label: 'ThreadSanitizer', detail: 'data races', value: 'thread' },
    { label: 'MemorySanitizer', detail: 'uninitialized reads', value: 'memory' },
    { label: 'LeakSanitizer', detail: 'memory leaks', value: 'leak' },
    { label: 'UndefinedBehaviorSanitizer', detail: 'C/C++ only', value: 'undefined' },
  ], 'Run with sanitizer');
  if (!kind) return;
  const action = await quickPick([{ label: 'Run', value: 'run' }, { label: 'Test', value: 'test' }], 'Action');
  if (!action) return;
  invoke('sanitizer_run', { kind, action }).then(() => hooks.showPanel?.('output'), (e) => toast(String(e), true));
}

async function unusedDeps() {
  toast('Scanning dependencies…');
  const list = await invoke('deps_unused').catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast('No unused dependencies found.');
  const d = await quickPick(list.map((x) => ({ label: x.name, detail: `${x.module} · ${x.kind} · ${rel(x.manifest)}`, value: x })), `${list.length} possibly unused dependencies`);
  if (!d) return;
  const a = await quickPick([{ label: 'Remove', value: 'remove' }, { label: 'Open manifest', value: 'open' }], d.name);
  if (a === 'open') return hooks.openFile(d.manifest);
  if (a !== 'remove') return;
  if ((await confirmDialog(`Remove ${d.name} from ${rel(d.manifest)}?`, ['Remove', 'Cancel'])) !== 'Remove') return;
  invoke('deps_remove', { manifest: d.manifest, name: d.name }).then(() => hooks.showPanel?.('output'), (e) => toast(String(e), true));
}

async function sshKeys() {
  const keys = await invoke('ssh_keys').catch(() => []);
  const k = await quickPick([
    ...keys.map((x) => ({ label: x.name, detail: `${x.kind} ${x.fingerprint} ${x.comment}${x.has_private ? '' : ' (no private key)'}`, value: x })),
    { label: '＋ Generate new key…', value: '__new' },
  ], 'SSH keys (~/.ssh)');
  if (!k) return;
  if (k === '__new') {
    const name = await prompt('Key file name', 'id_ed25519');
    if (!name) return;
    const kind = await quickPick([{ label: 'ed25519', value: 'ed25519' }, { label: 'RSA 4096', value: 'rsa' }, { label: 'ECDSA 521', value: 'ecdsa' }], 'Key type');
    if (!kind) return;
    const comment = (await prompt('Comment (usually your e-mail)', '')) ?? '';
    const cmd = await invoke('ssh_keygen_command', { name, kind, comment }).catch((e) => (toast(String(e), true), null));
    if (cmd) sendToRepl('ssh-keygen', undefined, cmd + '\r');
    return;
  }
  const key = await invoke('ssh_public_key', { name: k.name }).catch((e) => (toast(String(e), true), null));
  if (key) navigator.clipboard.writeText(key).then(() => toast('Public key copied.'));
}

function outputNode(o) {
  if (o.kind === 'image/png') return el('img', { src: `data:image/png;base64,${o.text}`, style: 'max-width:100%;background:#fff' });
  if (o.kind === 'text/html') {
    const f = el('iframe', { sandbox: '', style: 'width:100%;border:0;background:#fff;min-height:60px' });
    f.srcdoc = o.text;
    return f;
  }
  return el('pre', { class: `mono nb-${o.kind}`, style: `margin:0;white-space:pre-wrap;${o.kind === 'error' || o.kind === 'stderr' ? 'color:var(--error,#f48771)' : ''}` }, o.text);
}

async function openNotebook(path) {
  const nb = await invoke('notebook_open', { path }).catch((e) => (toast(String(e), true), null));
  if (!nb) return;
  let cells = nb.cells;
  let counter = Math.max(0, ...cells.map((c) => c.count || 0));
  let dirty = false;
  hooks.openPage(`notebook:${path}`, basename(path), '📓', (dom) => {
    const save = async () => {
      await invoke('notebook_save', { path, cells }).then(() => ((dirty = false), toast('Notebook saved.')), (e) => toast(String(e), true));
    };
    const run = async (upto, only) => {
      const idx = cells.map((c, i) => i).filter((i) => cells[i].kind === 'code' && (only == null ? i <= upto : i === only));
      const res = await invoke('notebook_run', { path, sources: idx.map((i) => cells[i].source) }).catch((e) => (toast(String(e), true), null));
      if (!res) return;
      res.forEach((r, k) => {
        const c = cells[idx[k]];
        c.outputs = r.outputs;
        c.count = ++counter;
      });
      dirty = true;
      render();
    };
    const render = () => {
      const bar = el('div', { class: 'row', style: 'padding:6px;gap:8px;position:sticky;top:0;background:var(--bg)' },
        el('button', { onclick: () => run(cells.length - 1) }, '▶▶ Run all'),
        el('button', { onclick: save }, '💾 Save'),
        el('button', { onclick: () => ((cells.push({ kind: 'code', source: '', outputs: [], count: null }), (dirty = true), render())) }, '＋ Code'),
        el('button', { onclick: () => ((cells.push({ kind: 'markdown', source: '', outputs: [], count: null }), (dirty = true), render())) }, '＋ Markdown'),
        el('button', { onclick: () => hooks.openFile(path, 1, 1, 0, { asText: true }) }, 'Open as JSON'),
        el('span', { class: 'muted small' }, `${nb.language} · ${cells.length} cells${dirty ? ' · modified' : ''}`),
      );
      const list = cells.map((c, i) => {
        const ta = el('textarea', { class: 'mono', spellcheck: 'false', style: 'width:100%;min-height:3em;resize:vertical;background:var(--input-bg,#1e1e1e);color:inherit;border:1px solid var(--border,#444);padding:6px', oninput: (e) => ((c.source = e.target.value), (dirty = true)) });
        ta.value = c.source;
        ta.rows = Math.min(30, c.source.split('\n').length + 1);
        ta.addEventListener('keydown', (e) => {
          if (e.key === 'Enter' && e.shiftKey && c.kind === 'code') {
            e.preventDefault();
            run(i);
          }
        });
        const tools = el('div', { class: 'row small', style: 'gap:6px' },
          el('span', { class: 'muted mono' }, c.kind === 'code' ? `[${c.count ?? ' '}]` : 'md'),
          c.kind === 'code' ? el('a', { style: 'cursor:pointer', title: 'Run cells up to here (Shift+Enter)', onclick: () => run(i) }, '▶') : '',
          c.kind === 'code' ? el('a', { style: 'cursor:pointer', title: 'Run only this cell in a fresh process', onclick: () => run(i, i) }, '▷') : '',
          el('a', { style: 'cursor:pointer', onclick: () => ((c.kind = c.kind === 'code' ? 'markdown' : 'code'), (dirty = true), render()) }, '⇄'),
          el('a', { style: 'cursor:pointer', onclick: () => i > 0 && (([cells[i - 1], cells[i]] = [cells[i], cells[i - 1]]), (dirty = true), render()) }, '↑'),
          el('a', { style: 'cursor:pointer', onclick: () => i < cells.length - 1 && (([cells[i + 1], cells[i]] = [cells[i], cells[i + 1]]), (dirty = true), render()) }, '↓'),
          el('a', { style: 'cursor:pointer', onclick: () => ((cells.splice(i + 1, 0, { kind: 'code', source: '', outputs: [], count: null }), (dirty = true), render())) }, '＋'),
          el('a', { style: 'cursor:pointer', onclick: () => ((cells.splice(i, 1), (dirty = true), render())) }, '✕'),
        );
        const md = c.kind === 'markdown' && c.source ? el('div', { class: 'nb-md' }) : null;
        if (md)
          invoke('markdown_html', { text: c.source }).then((h) => {
            md.innerHTML = h;
            for (const a of md.querySelectorAll('a')) if (!/^https?:/i.test(a.getAttribute('href') || '')) a.removeAttribute('href');
          });
        return el('div', { style: 'padding:6px 10px;border-bottom:1px solid var(--border,#333)' }, tools, md || '', ta, ...(c.outputs || []).map(outputNode));
      });
      dom.replaceChildren(el('div', { class: 'scroll' }, bar, ...list));
    };
    render();
  });
}

async function merge3() {
  const files = await invoke('vcs_conflicts').catch((e) => (toast(String(e), true), null));
  if (!files?.length) return toast('No conflicts.');
  const path = files.length === 1 ? files[0] : await quickPick(files.map((p) => ({ label: rel(p), value: p })), 'Conflicted files');
  if (!path) return;
  const v = await invoke('vcs_conflict_versions', { path });
  const m = await invoke('diff_merge3', { base: v.base ?? '', ours: v.ours ?? '', theirs: v.theirs ?? '' });
  await hooks.openFile(path);
  const view = activeTab()?.view;
  if (!view) return;
  view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: m.text } });
  toast(m.conflicts ? `Merged; ${m.conflicts} conflict(s) remain, marked with <<<<<<< / >>>>>>>.` : 'All changes merged without conflicts. Save, then mark the file as resolved.');
}

async function goToGenerated() {
  const p = currentPath();
  if (!p) return toast('Open a file first.');
  const list = await invoke('generated_files', { path: p }).catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast('No generated code found for this file. Build the project first.');
  const f = list.length === 1 ? list[0] : await quickPick(list.map((x) => ({ label: basename(x), detail: rel(x), value: x })), 'Generated from ' + basename(p));
  if (f) hooks.openFile(f);
}

async function newWindow(pick) {
  let folder = null;
  if (pick) {
    folder = await invoke('pick_folder');
    if (!folder) return;
  }
  invoke('new_window', { folder }).catch((e) => toast(String(e), true));
}

function detachEditor() {
  const p = currentPath();
  if (!p) return toast('Open a file first.');
  invoke('detach_window', { path: p }).catch((e) => toast(String(e), true));
}

async function askSecret(title) {
  const input = el('input', { type: 'password', autocomplete: 'off', spellcheck: 'false' });
  const r = await dialog(title, input, ['Save', 'Cancel']);
  return r === 'Save' && input.value ? input.value : null;
}

async function credentials() {
  const list = await invoke('credential_list').catch(() => []);
  const pick = await quickPick([
    ...list.map((c) => ({ label: c.name, detail: `${c.kind} · stored in the system keychain · ${new Date(c.created * 1000).toLocaleDateString()}`, value: c })),
    { label: '＋ Add secret…', detail: 'use it in .http files as {{$credential.NAME}}', value: '__new' },
    { label: '＋ Save database password…', detail: 'used when connecting instead of asking', value: '__db' },
  ], 'Credentials (system keychain)');
  if (!pick) return;
  let name;
  let kind = 'secret';
  if (pick === '__new') {
    name = await prompt('Credential name', '');
  } else if (pick === '__db') {
    const r = await invoke('db_sources').catch(() => null);
    const src = await quickPick((r?.sources || []).map((x) => ({ label: x.name || x.id, detail: `${x.kind} ${x.user || ''}@${x.host || x.path || ''}`, value: x })), 'Data source');
    if (!src) return;
    name = `db:${src.id}`;
    kind = 'database';
  } else {
    const a = await quickPick([{ label: 'Replace secret…', value: 'set' }, { label: 'Delete', value: 'del' }], pick.name);
    if (a === 'del') {
      if ((await confirmDialog(`Delete ${pick.name} from the keychain?`, ['Delete', 'Cancel'])) !== 'Delete') return;
      return invoke('credential_delete', { name: pick.name }).then(() => toast('Deleted.'), (e) => toast(String(e), true));
    }
    if (a !== 'set') return;
    name = pick.name;
    kind = pick.kind;
  }
  if (!name) return;
  const secret = await askSecret(`Secret for ${name}`);
  if (!secret) return;
  invoke('credential_set', { name, kind, secret }).then(() => toast('Saved to the system keychain.'), (e) => toast(String(e), true));
}

async function cppTemplates() {
  const list = await invoke('cpp_templates').catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast('No templates found in this project.');
  const t = await quickPick(list.map((x) => ({ label: `${x.name}`, detail: `${x.kind} template<${x.params}> · ${rel(x.path)}:${x.line}`, value: x })), `${list.length} template(s)`);
  if (!t) return;
  const a = await quickPick([{ label: 'Show instantiations', value: 'inst' }, { label: 'Go to declaration', value: 'go' }], t.name);
  if (a === 'go') hooks.openFile(t.path, t.line, 1, 0);
  if (a === 'inst') cppInstantiations(t.name);
}

async function cppInstantiations(name) {
  if (!name) {
    const v = activeTab()?.view;
    const w = v && v.state.wordAt(v.state.selection.main.head);
    name = w ? v.state.sliceDoc(w.from, w.to) : await prompt('Template name', '');
  }
  if (!name) return;
  const list = await invoke('cpp_instantiations', { name }).catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast(`No explicit instantiations of ${name}<…> found (deduced uses are shown by clangd hints).`);
  const pick = await quickPick(list.map((i) => ({ label: `${name}<${i.args}>`, detail: `${i.count} use(s) · ${rel(i.sites[0][0])}:${i.sites[0][1]}`, value: i })), `${list.length} distinct instantiation(s)`);
  if (!pick) return;
  const site = pick.sites.length === 1 ? pick.sites[0] : await quickPick(pick.sites.map((s) => ({ label: `${rel(s[0])}:${s[1]}`, detail: s[2], value: s })), `${name}<${pick.args}>`);
  if (site) hooks.openFile(site[0], site[1], 1, 0);
}

async function cppIncludes() {
  const p = currentPath();
  if (!p) return toast('Open a C/C++ file first.');
  const r = await invoke('cpp_includes', { path: p }).catch((e) => (toast(String(e), true), null));
  if (!r) return;
  const nodes = [];
  const walk = (list, depth) => {
    for (const n of list) {
      nodes.push(el('div', { class: 'mono small', style: `padding-left:${depth * 16}px;cursor:${n.path ? 'pointer' : 'default'};${n.path ? '' : 'color:var(--weak,#888)'}`, onclick: () => n.path && hooks.openFile(n.path, 1, 1, 0) }, `${n.repeated ? '↺ ' : ''}#include ${n.include}${n.path ? '' : '  (not found)'}`));
      walk(n.children, depth + 1);
    }
  };
  walk(r.tree, 0);
  hooks.openPage(`includes:${p}`, `Includes ${basename(p)}`, '#', (dom) => dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:10px' },
    el('h3', {}, `${basename(p)} pulls in ${r.total} header(s)`),
    ...(r.cycles.length ? [el('h4', {}, `Include cycles (${r.cycles.length})`), ...r.cycles.map((c) => el('div', { class: 'mono small', style: 'color:var(--error,#f48771)' }, c.map((x) => basename(x)).join(' → ')))] : []),
    el('h4', {}, `Included by (${r.included_by.length})`),
    ...r.included_by.map(([f, line]) => el('div', { class: 'mono small', style: 'cursor:pointer', onclick: () => hooks.openFile(f, line, 1, 0) }, `${rel(f)}:${line}`)),
    el('h4', {}, 'Include tree'),
    ...nodes,
    ...(r.unresolved.length ? [el('h4', {}, 'Not found in the project (system or missing headers)'), el('div', { class: 'mono small muted' }, r.unresolved.join(', '))] : []))));
}

export function extrasCommands() {
  return {
    'rust.cargo': cargoMenu,
    'rust.features': cargoFeatures,
    'rust.expand': () => cargoAction('expand'),
    'run.sanitizer': sanitizer,
    'deps.unused': unusedDeps,
    'tools.sshKeys': sshKeys,
    'git.merge3': merge3,
    'cpp.templates': cppTemplates,
    'cpp.instantiations': () => cppInstantiations(),
    'cpp.includes': cppIncludes,
    'tools.credentials': credentials,
    'nav.goToGenerated': goToGenerated,
    'file.newWindow': () => newWindow(false),
    'file.openInNewWindow': () => newWindow(true),
    'window.detachEditor': detachEditor,
    'notebook.open': () => {
      const p = currentPath();
      if (p?.endsWith('.ipynb')) openNotebook(p);
      else toast('Open a .ipynb file first.');
    },
  };
}

const DEFAULT_MENU = ['editor.goToDefinition', 'editor.findUsages', 'editor.quickDoc', 'editor.quickDefinition', '-', 'editor.rename', 'refactor.menu', 'code.generate', 'editor.format', 'code.optimizeImports', '-', 'editor.cut', 'editor.copy', 'editor.paste', '-', 'test.runAtCursor', 'debug.toggleBreakpoint', 'git.annotate', 'nav.goToTest', 'file.copyPath'];

function titleOf(id) {
  return state.commands?.find((c) => c.id === id)?.title;
}

function editorMenu(view, e) {
  const doc = view.state.facet(E.docFacet);
  const pos = view.posAtCoords({ x: e.clientX, y: e.clientY });
  if (pos != null && view.state.selection.main.empty) view.dispatch({ selection: { anchor: pos } });
  const extra = settings().context_menu || [];
  const ids = [...DEFAULT_MENU, ...(extra.length ? ['-', ...extra] : [])];
  const clip = { 'editor.cut': 'Cut', 'editor.copy': 'Copy', 'editor.paste': 'Paste', 'file.copyPath': 'Copy Path' };
  const run = (id) => {
    view.focus();
    if (id === 'editor.cut' || id === 'editor.copy') {
      const sel = view.state.sliceDoc(view.state.selection.main.from, view.state.selection.main.to);
      navigator.clipboard?.writeText(sel);
      if (id === 'editor.cut') view.dispatch(view.state.replaceSelection(''));
    } else if (id === 'editor.paste') navigator.clipboard?.readText().then((t) => view.dispatch(view.state.replaceSelection(t)));
    else if (id === 'file.copyPath') navigator.clipboard?.writeText(doc?.path || '');
    else hooks.runCommandBase(id);
  };
  const items = ids.map((id) => (id === '-' ? '-' : clip[id] || titleOf(id) ? [clip[id] || titleOf(id), () => run(id)] : null)).filter(Boolean);
  showMenu(e.clientX, e.clientY, items.filter((it, i) => !(it === '-' && (i === 0 || items[i - 1] === '-'))));
}

function mouseKey(e) {
  const btn = { 0: 'Click', 1: 'MiddleClick', 2: 'RightClick', 3: 'Mouse4', 4: 'Mouse5' }[e.button];
  if (!btn) return null;
  return [e.ctrlKey || e.metaKey ? 'Ctrl' : '', e.altKey ? 'Alt' : '', e.shiftKey ? 'Shift' : '', btn].filter(Boolean).join('+');
}

function renderToolbar() {
  const ids = settings().toolbar || [];
  let bar = document.getElementById('cx-toolbar');
  if (!ids.length) return bar?.remove();
  if (!bar) {
    bar = el('span', { id: 'cx-toolbar', style: 'display:inline-flex;gap:4px;margin:0 8px' });
    $('#statusbar')?.prepend(bar);
  }
  bar.replaceChildren(...ids.map((id) => el('button', { class: 'small', title: titleOf(id) || id, onclick: () => hooks.runCommandBase(id) }, (titleOf(id) || id).replace(/…$/, '').slice(0, 22))));
}

export function setupExtras() {
  window.addEventListener('contextmenu', (e) => {
    if (!e.defaultPrevented && !e.target.closest?.('input, textarea, [contenteditable="true"]')) e.preventDefault();
  });
  document.addEventListener('click', (e) => {
    const a = e.target.closest?.('a[href]');
    if (!a || e.defaultPrevented) return;
    const href = a.getAttribute('href') || '';
    if (href.startsWith('#') || href.startsWith('javascript:')) return;
    e.preventDefault();
    if (/^https?:/i.test(href)) invoke('open_window', { url: a.href }).catch(() => {});
  }, true);
  window.addEventListener('mouseup', (e) => {
    const k = mouseKey(e);
    if (!k || k === 'Click' || k === 'RightClick') return;
    const cmd = (settings().mouse_bindings || {})[k];
    if (!cmd) return;
    e.preventDefault();
    e.stopPropagation();
    hooks.runCommandBase(cmd);
  }, true);
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), E.CM.view.EditorView.domEventHandlers({ contextmenu: (e, view) => (e.preventDefault(), editorMenu(view, e), true) })];
  const prevWs = hooks.onWorkspace;
  hooks.onWorkspace = (...a) => {
    prevWs?.(...a);
    renderToolbar();
  };
  setTimeout(renderToolbar, 1500);
  const prev = hooks.openSpecial;
  hooks.openSpecial = (path) => {
    if (prev?.(path)) return true;
    if (/\.ipynb$/i.test(path)) {
      openNotebook(path);
      return true;
    }
    return false;
  };
}
