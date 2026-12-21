// Cascade editor, extras: side-by-side diffs (MergeView) and the changed-line chunks the git gutter draws, indentation
// guides, a minimap, and Vim and Emacs key modes. They are smaller than the packages they replace and cover what the
// IDE uses them for.

import { EditorState, EditorSelection, RangeSetBuilder, Facet, Text } from './state.js';
import { EditorView, Decoration, ViewPlugin, keymap } from './view.js';
import * as C from './commands.js';

// ---------------------------------------------------------------- diffs
// A line diff (Myers' algorithm on lines); returns the changed regions as chunks with offsets in both texts.
function diffLines(a, b) {
  const n = a.length, m = b.length, max = n + m, v = new Int32Array(2 * max + 2), trace = [];
  let found = false;
  for (let d = 0; d <= max && !found; d++) {
    trace.push(v.slice());
    for (let k = -d; k <= d; k += 2) {
      let x = k === -d || (k !== d && v[max + k - 1] < v[max + k + 1]) ? v[max + k + 1] : v[max + k - 1] + 1;
      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) { x++; y++; }
      v[max + k] = x;
      if (x >= n && y >= m) { found = true; break; }
    }
  }
  // Walk the trace back into a list of equal line pairs, then turn the gaps between them into chunks.
  const pairs = [];
  let x = n, y = m;
  for (let d = trace.length - 1; d > 0; d--) {
    const vv = trace[d], k = x - y;
    const prevK = k === -d || (k !== d && vv[max + k - 1] < vv[max + k + 1]) ? k + 1 : k - 1;
    const px = vv[max + prevK], py = px - prevK;
    while (x > px && y > py) { pairs.push([--x, --y]); }
    x = px; y = py;
  }
  while (x > 0 && y > 0) pairs.push([--x, --y]);
  pairs.reverse();
  const chunks = [];
  let ia = 0, ib = 0;
  for (const [pa, pb] of [...pairs, [n, m]]) {
    if (pa > ia || pb > ib) chunks.push({ fromLineA: ia, toLineA: pa, fromLineB: ib, toLineB: pb });
    ia = pa + 1; ib = pb + 1;
  }
  return chunks;
}
export class Chunk {
  constructor(fromA, toA, fromB, toB) { this.fromA = fromA; this.toA = toA; this.fromB = fromB; this.toB = toB; }
  // Changed regions between two documents, in character offsets, like CodeMirror's merge chunks.
  static build(a, b) {
    const da = a instanceof Text ? a : Text.of(String(a).split('\n')), db = b instanceof Text ? b : Text.of(String(b).split('\n'));
    const off = (doc, line) => (line >= doc.lines ? doc.length + 1 : doc.line(line + 1).from);
    return diffLines(da.text, db.text).map(c => new Chunk(off(da, c.fromLineA), Math.max(off(da, c.fromLineA), off(da, c.toLineA)), off(db, c.fromLineB), Math.max(off(db, c.fromLineB), off(db, c.toLineB))));
  }
}
const changedA = Decoration.line({ class: 'cm-changedLine cm-deletedLine' }), changedB = Decoration.line({ class: 'cm-changedLine cm-insertedLine' });
// Two read-only or editable views side by side with changed lines marked, kept in sync while either side scrolls.
export class MergeView {
  constructor(config) {
    this.dom = document.createElement('div');
    this.dom.className = 'cm-mergeView';
    Object.assign(this.dom.style, { display: 'flex', height: '100%' });
    const marks = side => ViewPlugin.fromClass(class {
      constructor(view) { this.decorations = build(view, side); }
      update(u) { if (u.docChanged || u.viewportChanged) this.decorations = build(u.view, side); }
    }, { decorations: v => v.decorations });
    const self = this;
    function build(view, side) {
      if (!self.a || !self.b) return Decoration.none;
      const chunks = Chunk.build(self.a.state.doc, self.b.state.doc), doc = view.state.doc, b = new RangeSetBuilder();
      for (const c of chunks) {
        const from = side === 'a' ? c.fromA : c.fromB, to = side === 'a' ? c.toA : c.toB;
        for (let pos = from; pos < Math.min(to, doc.length + 1);) { const line = doc.lineAt(Math.min(pos, doc.length)); b.add(line.from, line.from, side === 'a' ? changedA : changedB); pos = line.to + 1; }
      }
      return b.finish();
    }
    const host = () => { const d = document.createElement('div'); Object.assign(d.style, { flex: '1', minWidth: '0', height: '100%' }); this.dom.append(d); return d; };
    this.a = new EditorView({ state: EditorState.create({ doc: config.a.doc, extensions: [config.a.extensions || [], marks('a')] }), parent: host() });
    this.b = new EditorView({ state: EditorState.create({ doc: config.b.doc, extensions: [config.b.extensions || [], marks('b')] }), parent: host() });
    const sync = (from, to) => from.scrollDOM.addEventListener('scroll', () => { if (this.syncing) return; this.syncing = true; to.scrollDOM.scrollTop = from.scrollDOM.scrollTop; to.render(); this.syncing = false; });
    sync(this.a, this.b); sync(this.b, this.a);
    if (config.parent) config.parent.append(this.dom);
    [this.a, this.b].forEach(v => v.render());
  }
  get chunks() { return Chunk.build(this.a.state.doc, this.b.state.doc); }
  destroy() { this.a.destroy(); this.b.destroy(); this.dom.remove(); }
}

// ---------------------------------------------------------------- guides and minimap
// Indentation guides: a thin line at each indent level of every drawn line.
export function indentationMarkers(config = {}) {
  const color = config.colors ? `var(--indent-guide, ${config.colors.dark || '#ffffff1a'})` : 'var(--indent-guide, #ffffff1a)';
  return ViewPlugin.fromClass(class {
    constructor(view) { this.decorations = this.build(view); }
    update(u) { if (u.docChanged || u.viewportChanged) this.decorations = this.build(u.view); }
    build(view) {
      const doc = view.state.doc, tab = view.state.tabSize, unit = view.state.facet(C.indentUnit).length || 4, b = new RangeSetBuilder();
      for (let n = doc.lineAt(view.viewport.from).number; n <= doc.lineAt(view.viewport.to).number; n++) {
        const line = doc.line(n), lead = /^[ \t]*/.exec(line.text)[0];
        let width = 0; for (const c of lead) width = c === '\t' ? width + tab - (width % tab) : width + 1;
        const levels = Math.floor(width / unit);
        if (!levels) continue;
        const stops = Array.from({ length: levels }, (_, i) => `linear-gradient(${color},${color}) ${i * unit}ch 0 / ${config.thickness || 1}px 100% no-repeat`).join(',');
        b.add(line.from, line.from, Decoration.line({ attributes: { style: `background:${stops};background-origin:content-box` } }));
      }
      return b.finish();
    }
  }, { decorations: v => v.decorations });
}
// The minimap: a narrow canvas on the right edge that draws each line as short blocks in the text's own colours,
// with a band for the visible part. Clicking or dragging scrolls there. Lines are scaled down when the document is
// taller than the strip, so a whole file always fits.
const minimapPlugin = ViewPlugin.fromClass(class {
  constructor(view) {
    this.view = view;
    this.canvas = document.createElement('canvas'); this.canvas.className = 'cm-minimap';
    Object.assign(this.canvas.style, { position: 'absolute', top: '0', right: '0', width: '80px', height: '100%', cursor: 'pointer', zIndex: '3' });
    view.dom.style.position = 'relative';
    view.dom.append(this.canvas);
    view.scrollDOM.style.paddingRight = '80px';
    const seek = ev => {
      const r = this.canvas.getBoundingClientRect(), { scale } = this.layout();
      const line = Math.floor((ev.clientY - r.top) / scale);
      view.scrollDOM.scrollTop = Math.max(0, line * view.lineHeight - view.scrollDOM.clientHeight / 2);
    };
    this.canvas.addEventListener('mousedown', ev => {
      ev.preventDefault(); seek(ev);
      const move = e => seek(e), up = () => { removeEventListener('mousemove', move); removeEventListener('mouseup', up); };
      addEventListener('mousemove', move); addEventListener('mouseup', up);
    });
    this.onScroll = () => this.schedule();
    view.scrollDOM.addEventListener('scroll', this.onScroll);
    this.schedule();
  }
  layout() {
    const lines = this.view.state.doc.lines, height = this.canvas.clientHeight || 600;
    return { lines, height, scale: Math.min(3, height / Math.max(1, lines)) };
  }
  update(u) { if (u.docChanged || u.viewportChanged || u.geometryChanged) this.schedule(); }
  schedule() {
    if (this.pending) return;
    this.pending = true;
    const run = () => { this.pending = false; this.draw(); };
    typeof requestAnimationFrame === 'function' ? requestAnimationFrame(run) : setTimeout(run, 16);
  }
  draw() {
    const view = this.view, c = this.canvas, ratio = globalThis.devicePixelRatio || 1;
    const w = c.clientWidth || 80, { lines, height, scale } = this.layout();
    if (c.width !== Math.round(w * ratio) || c.height !== Math.round(height * ratio)) { c.width = Math.round(w * ratio); c.height = Math.round(height * ratio); }
    const g = c.getContext && c.getContext('2d');
    if (!g) return;
    g.setTransform(ratio, 0, 0, ratio, 0, 0);
    g.clearRect(0, 0, w, height);
    const style = getComputedStyle(view.contentDOM), fg = style.color || '#999';
    g.globalAlpha = 0.55;
    g.fillStyle = fg;
    const doc = view.state.doc, step = Math.max(1, Math.ceil(1 / scale)), cw = 1.2, bar = Math.max(1, scale * 0.7);
    for (let n = 1; n <= lines; n += step) {
      const text = doc.line(n).text, y = (n - 1) * scale;
      // Draw runs of non-space characters, so words show as blocks and indentation stays visible.
      const re = /\S+/g; let m;
      while ((m = re.exec(text)) && m.index * cw < w) g.fillRect(m.index * cw, y, Math.min(m[0].length * cw, w - m.index * cw), bar);
    }
    g.globalAlpha = 0.18;
    g.fillStyle = fg;
    const top = view.scrollDOM.scrollTop / view.lineHeight * scale, span = view.scrollDOM.clientHeight / view.lineHeight * scale;
    g.fillRect(0, top, w, Math.max(4, span));
    g.globalAlpha = 1;
  }
  destroy() { this.view.scrollDOM.removeEventListener('scroll', this.onScroll); this.view.scrollDOM.style.paddingRight = ''; this.canvas.remove(); }
});

// The minimap facet the IDE configures; any value turns the minimap on.
export const showMinimap = Facet.define({ combine: v => v[0] || null, enables: minimapPlugin });

// ---------------------------------------------------------------- Vim and Emacs
// A compact Vim: normal, insert and visual modes, counts, the common motions, operators d/c/y with motions, x, p,
// u, Ctrl-r, o/O, A/I, search with / and n, and ex commands registered with Vim.defineEx.
const ex = new Map(), maps = [];
export const Vim = {
  defineEx(name, short, fn) { ex.set(name, fn); if (short) ex.set(short, fn); },
  map(lhs, rhs, mode) { maps.push({ lhs, rhs, mode }); },
};
function vimExtension() {
  let mode = 'normal', pending = '', count = '', register = '', search = '';
  const status = document.createElement('div');
  status.className = 'cm-vim-panel';
  const setMode = (view, m) => { mode = m; view.dom.classList.toggle('cm-fat-cursor', m !== 'insert'); status.textContent = m === 'insert' ? '-- INSERT --' : m === 'visual' ? '-- VISUAL --' : pending; };
  const motion = (view, key, pos, n) => {
    const st = view.state, doc = st.doc, line = doc.lineAt(pos);
    const rep = (f, p) => { for (let i = 0; i < n; i++) p = f(p); return p; };
    switch (key) {
      case 'h': return Math.max(line.from, pos - n);
      case 'l': return Math.min(line.to, pos + n);
      case 'j': case 'k': { const target = Math.max(1, Math.min(doc.lines, line.number + (key === 'j' ? n : -n))); const t = doc.line(target); return Math.min(t.to, t.from + (pos - line.from)); }
      case 'w': return rep(p => { const t = doc.toString(); let i = p; while (i < t.length && /\w/.test(t[i])) i++; while (i < t.length && /\s/.test(t[i])) i++; return i; }, pos);
      case 'b': return rep(p => { const t = doc.toString(); let i = p; while (i > 0 && /\s/.test(t[i - 1])) i--; while (i > 0 && /\w/.test(t[i - 1])) i--; return i; }, pos);
      case 'e': return rep(p => { const t = doc.toString(); let i = p + 1; while (i < t.length && /\s/.test(t[i])) i++; while (i < t.length - 1 && /\w/.test(t[i + 1])) i++; return i; }, pos);
      case '0': return line.from;
      case '^': return line.from + /^\s*/.exec(line.text)[0].length;
      case '$': return line.to;
      case 'G': return count ? doc.line(Math.min(doc.lines, +count)).from : doc.line(doc.lines).from;
      case 'gg': return doc.line(Math.min(doc.lines, +count || 1)).from;
      default: return null;
    }
  };
  const runEx = (view, cmd) => { const [name] = cmd.trim().split(/\s+/); if (/^\d+$/.test(name)) { const l = view.state.doc.line(Math.min(+name, view.state.doc.lines)); view.dispatch({ selection: EditorSelection.single(l.from), scrollIntoView: true }); return; } const fn = ex.get(name); if (fn) fn(view, { argString: cmd.slice(name.length).trim() }); };
  const key = (view, e) => {
    if (mode === 'insert') { if (e.key === 'Escape') { setMode(view, 'normal'); const h = view.state.selection.main.head; view.dispatch({ selection: EditorSelection.single(Math.max(view.state.doc.lineAt(h).from, h - 1)) }); return true; } return false; }
    if (e.ctrlKey && e.key === 'r') { C.redo(view); return true; }
    if (e.ctrlKey || e.metaKey || e.altKey || e.key.length > 1 && !['Escape', 'Enter'].includes(e.key)) return false;
    const k = e.key, st = view.state, sel = st.selection.main, head = sel.head;
    if (k === 'Escape') { pending = ''; count = ''; setMode(view, 'normal'); view.dispatch({ selection: EditorSelection.single(head) }); return true; }
    if (pending === ':' || pending === '/') {
      if (k === 'Enter') { const cmd = status.textContent.slice(1); if (pending === ':') runEx(view, cmd); else { search = cmd; jumpSearch(view, search); } pending = ''; status.textContent = ''; return true; }
      status.textContent += k; return true;
    }
    if ((k === ':' || k === '/') && !pending) { pending = k; status.textContent = k; return true; }
    for (const m of maps) if (m.mode === 'normal' && (pending + k) === m.lhs) { pending = ''; const name = m.rhs.replace(/^:/, '').replace(/<CR>$/, ''); runEx(view, name); return true; }
    if (/[1-9]/.test(k) || (k === '0' && count)) { count += k; return true; }
    const n = +count || 1;
    const done = () => { count = ''; pending = ''; return true; };
    if (pending === 'g' && k === 'g') { const p = motion(view, 'gg', head, n); view.dispatch({ selection: mode === 'visual' ? EditorSelection.range(sel.anchor, p) : EditorSelection.single(p), scrollIntoView: true }); return done(); }
    if (['d', 'c', 'y'].includes(pending)) {
      let from, to;
      if (k === pending) { const a = st.doc.lineAt(head), b = st.doc.line(Math.min(st.doc.lines, a.number + n - 1)); from = a.from; to = Math.min(st.doc.length, b.to + 1); register = '\n' + st.sliceDoc(from, b.to); }
      else { const p = motion(view, k, head, n); if (p === null) return done(); from = Math.min(head, p); to = Math.max(head, p) + (k === 'e' || k === '$' ? 1 : 0); register = st.sliceDoc(from, to); }
      if (pending !== 'y') view.dispatch({ changes: { from, to }, selection: EditorSelection.single(from), userEvent: 'delete' });
      if (pending === 'c') setMode(view, 'insert');
      return done();
    }
    if (['d', 'c', 'y', 'g'].includes(k) && mode !== 'visual') { pending = k; return true; }
    if (mode === 'visual' && ['d', 'x', 'y', 'c'].includes(k)) { register = st.sliceDoc(sel.from, sel.to + 1); if (k !== 'y') view.dispatch({ changes: { from: sel.from, to: Math.min(st.doc.length, sel.to + 1) }, selection: EditorSelection.single(sel.from) }); setMode(view, k === 'c' ? 'insert' : 'normal'); return done(); }
    const p = motion(view, k, head, n);
    if (p !== null) { view.dispatch({ selection: mode === 'visual' ? EditorSelection.range(sel.anchor, p) : EditorSelection.single(p), scrollIntoView: true }); return done(); }
    const line = st.doc.lineAt(head);
    switch (k) {
      case 'i': setMode(view, 'insert'); break;
      case 'a': setMode(view, 'insert'); view.dispatch({ selection: EditorSelection.single(Math.min(line.to, head + 1)) }); break;
      case 'A': setMode(view, 'insert'); view.dispatch({ selection: EditorSelection.single(line.to) }); break;
      case 'I': setMode(view, 'insert'); view.dispatch({ selection: EditorSelection.single(line.from + /^\s*/.exec(line.text)[0].length) }); break;
      case 'o': case 'O': { const indent = /^\s*/.exec(line.text)[0]; const at = k === 'o' ? line.to : line.from; view.dispatch({ changes: { from: at, insert: k === 'o' ? '\n' + indent : indent + '\n' }, selection: EditorSelection.single(at + indent.length + (k === 'o' ? 1 : 0)) }); setMode(view, 'insert'); break; }
      case 'x': view.dispatch({ changes: { from: head, to: Math.min(line.to, head + n) }, userEvent: 'delete' }); break;
      case 'p': case 'P': { if (register.startsWith('\n')) { const at = k === 'p' ? line.to : line.from; view.dispatch({ changes: { from: at, insert: k === 'p' ? register : register.slice(1) + '\n' } }); } else { const at = k === 'p' ? Math.min(line.to, head + 1) : head; view.dispatch({ changes: { from: at, insert: register } }); } break; }
      case 'u': C.undo(view); break;
      case 'v': setMode(view, mode === 'visual' ? 'normal' : 'visual'); break;
      case 'n': case 'N': jumpSearch(view, search, k === 'N'); break;
      case 'J': if (line.number < st.doc.lines) { const next = st.doc.line(line.number + 1); view.dispatch({ changes: { from: line.to, to: next.from + /^\s*/.exec(next.text)[0].length, insert: ' ' } }); } break;
      default: return done();
    }
    return done();
  };
  const jumpSearch = (view, q, back) => { if (!q) return; const t = view.state.doc.toString(), h = view.state.selection.main.head; let i = back ? t.lastIndexOf(q, h - 1) : t.indexOf(q, h + 1); if (i < 0) i = back ? t.lastIndexOf(q) : t.indexOf(q); if (i >= 0) view.dispatch({ selection: EditorSelection.single(i), scrollIntoView: true }); };
  return [EditorView.domEventHandlers({ keydown: (e, view) => key(view, e) }), EditorView.inputHandler.of(() => mode !== 'insert'), ViewPlugin.fromClass(class { constructor(view) { view.dom.append(status); setMode(view, 'normal'); } destroy() { status.remove(); } })];
}
function emacsExtension() {
  return keymap.of([
    { key: 'Ctrl-a', run: C.cursorLineBoundaryBackward }, { key: 'Ctrl-e', run: C.cursorLineBoundaryForward },
    { key: 'Ctrl-f', run: C.cursorCharRight }, { key: 'Ctrl-b', run: C.cursorCharLeft },
    { key: 'Ctrl-n', run: C.cursorLineDown }, { key: 'Ctrl-p', run: C.cursorLineUp },
    { key: 'Alt-f', run: C.cursorGroupRight }, { key: 'Alt-b', run: C.cursorGroupLeft },
    { key: 'Ctrl-d', run: C.deleteCharForward }, { key: 'Ctrl-h', run: C.deleteCharBackward },
    { key: 'Ctrl-k', run: view => { const r = view.state.selection.main, l = view.state.doc.lineAt(r.head); view.dispatch({ changes: { from: r.head, to: r.head === l.to ? Math.min(view.state.doc.length, l.to + 1) : l.to } }); return true; } },
    { key: 'Ctrl-/', run: C.undo }, { key: 'Ctrl-g', run: C.simplifySelection },
    { key: 'Alt-<', run: C.cursorDocStart }, { key: 'Alt->', run: C.cursorDocEnd },
  ]);
}
export const MODES = { vim: async () => ({ Vim, vim: () => vimExtension() }), emacs: async () => ({ emacs: () => emacsExtension() }) };
