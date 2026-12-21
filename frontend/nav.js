import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, basename, dirname } from './core.js';
import * as E from './editor.js';

const { CM } = E;
const back = [];
const forward = [];
let last = null;
let navigating = false;
let recentFiles = [];
let bookmarks = [];
// Where the text was last changed, newest last, for "Last Edit Location" (JetBrains Ctrl+Shift+Backspace).
const edits = [];
let editCursor = -1;

function key(name) {
  return `cascade-ide.${name}:${state.root || ''}`;
}

function load() {
  try {
    recentFiles = JSON.parse(localStorage.getItem(key('recentFiles')) || '[]');
    bookmarks = JSON.parse(localStorage.getItem(key('bookmarks')) || '[]');
  } catch {
    recentFiles = [];
    bookmarks = [];
  }
}

function save(name, value) {
  try {
    localStorage.setItem(key(name), JSON.stringify(value));
  } catch {}
}

function here() {
  const t = activeTab();
  if (!t?.view || !t.doc) return null;
  const pos = t.view.state.selection.main.head;
  const line = t.view.state.doc.lineAt(pos);
  return { path: t.doc.path, line: line.number, col: pos - line.from + 1, text: line.text.trim().slice(0, 120), at: Date.now() };
}

function track() {
  if (navigating) return;
  const h = here();
  if (!h) return;
  if (!recentFiles.length || recentFiles[0] !== h.path) {
    recentFiles = [h.path, ...recentFiles.filter((p) => p !== h.path)].slice(0, 50);
    save('recentFiles', recentFiles);
  }
  if (last && (last.path !== h.path || Math.abs(last.line - h.line) > 10)) {
    back.push(last);
    if (back.length > 100) back.shift();
    forward.length = 0;
  }
  last = h;
}

async function go(loc) {
  navigating = true;
  try {
    await hooks.openFile(loc.path, loc.line, loc.col, 0);
  } finally {
    last = here();
    navigating = false;
  }
}

async function navBack() {
  const cur = here();
  const loc = back.pop();
  if (!loc) return toast('No earlier location.');
  if (cur) forward.push(cur);
  await go(loc);
}

async function navForward() {
  const cur = here();
  const loc = forward.pop();
  if (!loc) return toast('No later location.');
  if (cur) back.push(cur);
  await go(loc);
}

async function recent() {
  const items = recentFiles.filter((p) => p !== activeTab()?.doc?.path).map((p) => ({ label: basename(p), detail: rel(dirname(p)), value: p }));
  if (!items.length) return toast('No recent files.');
  const p = await quickPick(items, 'Recent files');
  if (p) hooks.openFile(p);
}

async function recentLocations() {
  const all = [...back].reverse();
  const items = all.map((l) => ({ label: `${basename(l.path)}:${l.line}`, description: l.text, detail: rel(dirname(l.path)), value: l }));
  if (!items.length) return toast('No recent locations.');
  const l = await quickPick(items, 'Recent locations');
  if (l) go(l);
}

const editTracker = CM.view.EditorView.updateListener.of((u) => {
  if (!u.docChanged || navigating) return;
  const doc = u.state.facet(E.docFacet);
  if (!doc?.path) return;
  const pos = u.state.selection.main.head;
  const line = u.state.doc.lineAt(pos);
  const loc = { path: doc.path, line: line.number, col: pos - line.from + 1 };
  // Typing on the same line updates the newest entry instead of adding one per keystroke.
  const top = edits.at(-1);
  if (top && top.path === loc.path && top.line === loc.line) edits[edits.length - 1] = loc;
  else edits.push(loc);
  if (edits.length > 50) edits.shift();
  editCursor = -1;
});

async function lastEdit() {
  if (!edits.length) return toast('No edits yet.');
  // Repeated presses walk further back; an edit in between starts again from the newest.
  editCursor = editCursor < 0 ? edits.length - 1 : Math.max(0, editCursor - 1);
  const keep = editCursor;
  await go(edits[keep]);
  editCursor = keep;
}

async function switcher() {
  const open = new Set(state.groups.flatMap((g) => g.tabs).map((t) => t.doc?.path).filter(Boolean));
  const cur = activeTab()?.doc?.path;
  const order = [...recentFiles.filter((p) => open.has(p)), ...[...open].filter((p) => !recentFiles.includes(p))].filter((p) => p !== cur);
  if (!order.length) return toast('No other open files.');
  const items = order.map((p) => ({ label: basename(p), detail: rel(dirname(p)), value: p }));
  const p = await quickPick(items, 'Switch to an open file');
  if (p) hooks.openFile(p);
}

const bookmarkMarker = new (class extends CM.view.GutterMarker {
  toDOM() {
    return el('span', { class: 'cx-bookmark' }, '🔖');
  }
})();

const bookmarkGutter = CM.view.gutter({
  class: 'cx-bookmark-gutter',
  markers(v) {
    const doc = v.state.facet(E.docFacet);
    const b = new CM.state.RangeSetBuilder();
    const lines = bookmarks.filter((x) => x.path === doc?.path).map((x) => x.line).sort((a, c) => a - c);
    for (const n of [...new Set(lines)]) if (n >= 1 && n <= v.state.doc.lines) b.add(v.state.doc.line(n).from, v.state.doc.line(n).from, bookmarkMarker);
    return b.finish();
  },
});

function refreshBookmarks() {
  save('bookmarks', bookmarks);
  for (const d of state.docs.values()) for (const t of d.tabs || []) t.view?.dispatch({});
}

async function toggleBookmark(mnemonic = false) {
  const h = here();
  if (!h) return toast('Open a file first.');
  const i = bookmarks.findIndex((b) => b.path === h.path && b.line === h.line);
  if (i >= 0) {
    bookmarks.splice(i, 1);
    toast('Bookmark removed.');
  } else {
    let mark = '';
    if (mnemonic) {
      mark = (await prompt('Bookmark mnemonic (0-9 or A-Z)', '')) || '';
      mark = mark.slice(0, 1).toUpperCase();
      bookmarks = bookmarks.filter((b) => !mark || b.mark !== mark);
    }
    bookmarks.push({ ...h, mark });
    toast(mark ? `Bookmark ${mark} added.` : 'Bookmark added.');
  }
  refreshBookmarks();
}

async function showBookmarks() {
  if (!bookmarks.length) return toast('No bookmarks. Toggle one with F11.');
  const pick = await quickPick(bookmarks.map((b) => ({ label: `${b.mark ? `[${b.mark}] ` : ''}${basename(b.path)}:${b.line}`, description: b.text, detail: rel(dirname(b.path)), value: b })), 'Bookmarks');
  if (pick) go(pick);
}

function jumpToMnemonic(mark) {
  const b = bookmarks.find((x) => x.mark === mark);
  if (b) go(b);
}

async function favorites() {
  const favs = bookmarks.filter((b) => b.line === 0);
  const t = activeTab();
  const items = [...(t?.doc && !favs.some((f) => f.path === t.doc.path) ? [{ label: `★ Add ${basename(t.doc.path)} to favorites`, value: 'add' }] : []), ...favs.map((f) => ({ label: `★ ${basename(f.path)}`, detail: rel(dirname(f.path)), value: f }))];
  if (!items.length) return toast('Open a file to add it to favorites.');
  const pick = await quickPick(items, 'Favorites');
  if (pick === 'add') {
    bookmarks.push({ path: t.doc.path, line: 0, col: 1, text: '', mark: '' });
    refreshBookmarks();
    return toast('Added to favorites.');
  }
  if (pick) {
    const a = await quickPick([{ label: 'Open', value: 'open' }, { label: 'Remove from favorites', value: 'remove' }], basename(pick.path));
    if (a === 'open') hooks.openFile(pick.path);
    if (a === 'remove') {
      bookmarks = bookmarks.filter((b) => b !== pick);
      refreshBookmarks();
    }
  }
}

const TEST_PATTERNS = [
  [/^(.*)\/([^/]+)\.py$/, (d, n) => [`${d}/test_${n}.py`, `${d}/tests/test_${n}.py`, `${d}/../tests/test_${n}.py`, `${d}/${n}_test.py`]],
  [/^(.*)\/test_([^/]+)\.py$/, (d, n) => [`${d}/${n}.py`, `${d}/../${n}.py`, `${d}/../src/${n}.py`]],
  [/^(.*)\/([^/]+)_test\.go$/, (d, n) => [`${d}/${n}.go`]],
  [/^(.*)\/([^/]+)\.go$/, (d, n) => [`${d}/${n}_test.go`]],
  [/^(.*)\/([^/]+)\.(test|spec)\.([jt]sx?)$/, (d, n, _k, e) => [`${d}/${n}.${e}`, `${d}/../${n}.${e}`, `${d}/${n}.${e.replace('ts', 'tsx')}`]],
  [/^(.*)\/([^/]+)\.([jt]sx?)$/, (d, n, e) => [`${d}/${n}.test.${e}`, `${d}/${n}.spec.${e}`, `${d}/__tests__/${n}.test.${e}`, `${d}/__tests__/${n}.${e}`, `${d}/${n}.test.${e.replace('x', '')}`]],
  [/^(.*)\/([^/]+)Tests?\.(java|kt|cs|swift)$/, (d, n, e) => [`${d.replace('/test/', '/main/')}/${n}.${e}`, `${d}/${n}.${e}`]],
  [/^(.*)\/([^/]+)\.(java|kt|cs|swift)$/, (d, n, e) => [`${d.replace('/main/', '/test/')}/${n}Test.${e}`, `${d.replace('/main/', '/test/')}/${n}Tests.${e}`, `${d}/${n}Test.${e}`]],
  [/^(.*)\/([^/]+)_spec\.rb$/, (d, n) => [`${d.replace('/spec', '/lib')}/${n}.rb`, `${d}/${n}.rb`]],
  [/^(.*)\/([^/]+)\.rb$/, (d, n) => [`${d.replace('/lib', '/spec')}/${n}_spec.rb`, `${d}/${n}_spec.rb`]],
];

async function goToTest() {
  const t = activeTab();
  if (!t?.doc) return toast('Open a file first.');
  const p = t.doc.path.replace(/\\/g, '/');
  if (/\.rs$/.test(p)) {
    const line = t.view.state.doc.toString().split('\n').findIndex((l) => /^\s*mod tests\b/.test(l));
    if (line >= 0) return hooks.openFile(t.doc.path, line + 1, 1, 0);
  }
  const files = new Set((state.files || (await invoke('project_files').catch(() => []))).map((f) => f.replace(/\\/g, '/')));
  const norm = (x) => x.split('/').reduce((a, s) => (s === '..' ? a.slice(0, -1) : [...a, s]), []).join('/');
  for (const [re, fn] of TEST_PATTERNS) {
    const m = re.exec(p);
    if (!m) continue;
    const hit = fn(...m.slice(1)).map(norm).find((c) => files.has(c));
    if (hit) return hooks.openFile(hit);
  }
  const stem = basename(p).replace(/\.[^.]+$/, '').replace(/^test_|_test$|\.test$|\.spec$|Tests?$/g, '');
  const cands = [...files].filter((f) => f !== p && basename(f).toLowerCase().includes(stem.toLowerCase()) && /test|spec/i.test(f) !== /test|spec/i.test(p));
  if (!cands.length) return toast('No matching test or subject found. Use New File from Template to create one.');
  const pick = cands.length === 1 ? cands[0] : await quickPick(cands.map((f) => ({ label: basename(f), detail: rel(dirname(f)), value: f })), 'Go to test');
  if (pick) hooks.openFile(pick);
}

async function goToRelated() {
  const t = activeTab();
  if (!t?.doc) return toast('Open a file first.');
  const p = t.doc.path.replace(/\\/g, '/');
  const stem = p.replace(/\.[^./]+$/, '');
  const base = basename(stem);
  const files = (state.files || (await invoke('project_files').catch(() => []))).map((f) => f.replace(/\\/g, '/'));
  const exts = /\.(h|hpp|hh|hxx)$/.test(p) ? ['.c', '.cc', '.cpp', '.cxx', '.m', '.mm'] : /\.(c|cc|cpp|cxx|m|mm)$/.test(p) ? ['.h', '.hpp', '.hh', '.hxx'] : null;
  let cands = exts ? files.filter((f) => exts.some((e) => f.endsWith('/' + base + e) || f === stem + e)) : files.filter((f) => f !== p && basename(f).replace(/\.(test|spec|module|stories|styles?)?\.[^.]+$/, '') === base.replace(/\.(test|spec|module|stories|styles?)$/, ''));
  cands = cands.sort((a, b) => (dirname(a) === dirname(p) ? -1 : 0) - (dirname(b) === dirname(p) ? -1 : 0));
  if (!cands.length) return toast('No related file found.');
  const pick = cands.length === 1 ? cands[0] : await quickPick(cands.map((f) => ({ label: basename(f), detail: rel(dirname(f)), value: f })), 'Related files');
  if (pick) hooks.openFile(pick);
}

async function goToImplementation() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  const viaLsp = await invoke('lsp_goto', { kind: 'implementation', path: t.doc.path, text: t.doc.text(), offset: t.view.state.selection.main.head }).catch(() => null);
  if (viaLsp?.length) {
    const pick = viaLsp.length === 1 ? viaLsp[0] : await quickPick(viaLsp.map((l) => ({ label: `${rel(l.path)}:${l.line}`, detail: l.line_text.trim(), value: l })), 'Implementations');
    if (pick) hooks.openFile(pick.path, pick.line, pick.col, 0);
    return;
  }
  const v = t.view;
  const w = v.state.wordAt(v.state.selection.main.head);
  if (!w) return toast('Put the cursor on a name.');
  const name = v.state.sliceDoc(w.from, w.to);
  const types = await invoke('hierarchy_types', { path: t.doc.path, language: t.doc.info?.id || null, text: t.doc.text(), offset: v.state.selection.main.head, name, buffers: E.openBuffers() }).catch(() => null);
  let targets = (types?.subtypes || []).map((s) => ({ label: s.name, detail: `${rel(s.path)}:${s.line}`, value: s }));
  if (!targets.length) {
    const syms = await invoke('workspace_symbols', { query: name }).catch(() => []);
    const line = v.state.doc.lineAt(w.from).number;
    targets = syms.filter((s) => s.name === name && ['method', 'function'].includes(s.kind) && !(s.path === t.doc.path && s.line === line)).map((s) => ({ label: `${s.name}`, description: s.container || '', detail: `${rel(s.path)}:${s.line}`, value: s }));
  }
  if (!targets.length) return toast(`No implementations of ${name} found.`);
  const pick = targets.length === 1 ? targets[0].value : await quickPick(targets, `Implementations of ${name}`);
  if (pick) hooks.openFile(pick.path, pick.line, pick.col || 1, name.length);
}

async function goToSuper() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  const v = t.view;
  const types = await invoke('hierarchy_types', { path: t.doc.path, language: t.doc.info?.id || null, text: t.doc.text(), offset: v.state.selection.main.head, name: null, buffers: E.openBuffers() }).catch((e) => (toast(String(e), true), null));
  if (!types) return;
  const supers = (types.supertypes || []).flatMap((s) => (s.defs || []).map((d) => ({ label: s.name, detail: `${rel(d.path)}:${d.line}`, value: d })));
  if (!supers.length) return toast(`${types.name} has no supertypes in this project.`);
  const pick = supers.length === 1 ? supers[0].value : await quickPick(supers, `Supertypes of ${types.name}`);
  if (pick) hooks.openFile(pick.path, pick.line, pick.col || 1, 0);
}

async function goToSubclass() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  const types = await invoke('hierarchy_types', { path: t.doc.path, language: t.doc.info?.id || null, text: t.doc.text(), offset: t.view.state.selection.main.head, name: null, buffers: E.openBuffers() }).catch((e) => (toast(String(e), true), null));
  if (!types) return;
  const subs = (types.subtypes || []).map((s) => ({ label: s.name, detail: `${rel(s.path)}:${s.line}`, value: s }));
  if (!subs.length) return toast(`${types.name} has no subtypes in this project.`);
  const pick = subs.length === 1 ? subs[0].value : await quickPick(subs, `Subtypes of ${types.name}`);
  if (pick) hooks.openFile(pick.path, pick.line, pick.col || 1, 0);
}

async function fileStructure() {
  const t = activeTab();
  if (!t?.doc) return toast('Open a file first.');
  hooks.openPalette?.('@');
}

function togglePin() {
  const t = activeTab();
  if (!t) return;
  t.pinned = !t.pinned;
  if (t.pinned) {
    const g = t.group;
    const i = g.tabs.indexOf(t);
    g.tabs.splice(i, 1);
    const firstUnpinned = g.tabs.findIndex((x) => !x.pinned);
    g.tabs.splice(firstUnpinned < 0 ? g.tabs.length : firstUnpinned, 0, t);
  }
  hooks.renderTabs?.(t.group);
  toast(t.pinned ? 'Tab pinned.' : 'Tab unpinned.');
}

export function navCommands() {
  const out = {
    'nav.back': navBack,
    'nav.forward': navForward,
    'nav.recentFiles': recent,
    'nav.recentLocations': recentLocations,
    'nav.lastEdit': lastEdit,
    'nav.switcher': switcher,
    'nav.toggleBookmark': () => toggleBookmark(false),
    'nav.toggleBookmarkMnemonic': () => toggleBookmark(true),
    'nav.bookmarks': showBookmarks,
    'nav.favorites': favorites,
    'nav.goToTest': goToTest,
    'nav.goToRelated': goToRelated,
    'nav.goToImplementation': goToImplementation,
    'nav.goToSuper': goToSuper,
    'nav.goToSubclass': goToSubclass,
    'nav.fileStructure': fileStructure,
    'nav.goToTypeDeclaration': () => hooks.runCommandBase('lsp.typeDefinition'),
    'tabs.togglePin': togglePin,
  };
  for (let d = 0; d <= 9; d++) out[`nav.bookmark${d}`] = () => jumpToMnemonic(String(d));
  return out;
}

export function setupNav() {
  load();
  const prevSel = hooks.onSelection;
  hooks.onSelection = (v) => {
    prevSel?.(v);
    track();
  };
  const prevWs = hooks.onWorkspace;
  hooks.onWorkspace = (...a) => {
    const r = prevWs?.(...a);
    load();
    back.length = 0;
    forward.length = 0;
    edits.length = 0;
    last = null;
    return r;
  };
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), bookmarkGutter, editTracker];
  window.addEventListener('mouseup', (e) => {
    if (e.button === 3) navBack();
    if (e.button === 4) navForward();
  });
}
