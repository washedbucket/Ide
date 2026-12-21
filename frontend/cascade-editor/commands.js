// Cascade editor, editing half: undo history, cursor motion and selection commands, the default key bindings,
// line numbers and other gutters, the active line, bracket matching and closing, find and replace, and syntax
// highlighting from simple language rules (keywords, types, strings, comments, numbers). Everything here is built
// on the public state and view API, the same way the IDE's own extensions are.

import { EditorState, EditorSelection, StateField, StateEffect, Annotation, Transaction, RangeSetBuilder, Facet, countColumn } from './state.js';
import { EditorView, Decoration, GutterMarker, ViewPlugin, keymap, showPanel, gutterLineClass } from './view.js';

// ---------------------------------------------------------------- history
const fromHistory = Annotation.define();
const historyConfig = Facet.define({ combine: v => Object.assign({ minDepth: 200, newGroupDelay: 500 }, ...v) });

const historyField = StateField.define({
  create: () => ({ done: [], undone: [], lastTime: 0, lastEvent: '' }),
  update(h, tr) {
    const which = tr.annotation(fromHistory);
    if (which) return which.history;
    if (!tr.docChanged || tr.annotation(Transaction.addToHistory) === false) {
      // Selection-only changes are remembered on the latest entry so undo puts the cursor back where it was.
      return h;
    }
    const cfg = tr.state.facet(historyConfig);
    const now = Date.now(), event = tr.annotation(Transaction.userEvent) || '';
    const inverted = tr.changes.invert(tr.startState.doc);
    const entry = { changes: inverted, selection: tr.startState.selection, after: tr.state.selection };
    const done = h.done.slice();
    const last = done[done.length - 1];
    // Typing in a burst joins one undo step, like every editor; a pause, a different kind of edit or a jump starts a new one.
    if (last && now - h.lastTime < cfg.newGroupDelay && event && event === h.lastEvent && /^(input\.type|delete)/.test(event) && last.after && last.after.main.head === tr.startState.selection.main.head) {
      done[done.length - 1] = { changes: inverted.compose(last.changes), selection: last.selection, after: tr.state.selection };
    } else done.push(entry);
    if (done.length > cfg.minDepth * 2) done.splice(0, done.length - cfg.minDepth);
    return { done, undone: [], lastTime: now, lastEvent: event };
  },
});

export function history(config = {}) { return [historyField, historyConfig.of(config)]; }
function travel(view, from, to) {
  const h = view.state.field(historyField, false);
  if (!h || !h[from].length) return false;
  const entry = h[from][h[from].length - 1];
  const back = { changes: entry.changes.invert(view.state.doc), selection: view.state.selection, after: entry.selection };
  const next = { ...h, [from]: h[from].slice(0, -1), [to]: [...h[to], back], lastTime: 0, lastEvent: '' };
  view.dispatch(view.state.update({ changes: entry.changes, selection: entry.selection, annotations: [fromHistory.of({ history: next }), Transaction.userEvent.of(from === 'done' ? 'undo' : 'redo')], scrollIntoView: true }));
  return true;
}
export const undo = view => travel(view, 'done', 'undone');
export const redo = view => travel(view, 'undone', 'done');
export const undoDepth = state => (state.field(historyField, false) || { done: [] }).done.length;
export const redoDepth = state => (state.field(historyField, false) || { undone: [] }).undone.length;
export const isolateHistory = Annotation.define();

// ---------------------------------------------------------------- motion
const isWordChar = c => /[\p{L}\p{N}_$]/u.test(c);
function moveChar(state, pos, forward) { return Math.max(0, Math.min(state.doc.length, pos + (forward ? 1 : -1))); }
function moveWord(state, pos, forward) {
  const doc = state.doc;
  let p = pos;
  const at = i => doc.sliceString(i, i + 1);
  if (forward) { while (p < doc.length && !isWordChar(at(p)) && at(p) !== '\n') p++; if (p === pos && at(p) === '\n') return p + 1; while (p < doc.length && isWordChar(at(p))) p++; }
  else { while (p > 0 && !isWordChar(at(p - 1)) && at(p - 1) !== '\n') p--; if (p === pos && at(p - 1) === '\n') return p - 1; while (p > 0 && isWordChar(at(p - 1))) p--; }
  return p;
}
function moveLine(state, range, forward) {
  const doc = state.doc, line = doc.lineAt(range.head);
  const col = range.goalColumn ?? countColumn(line.text, state.tabSize, range.head - line.from);
  const target = forward ? line.number + 1 : line.number - 1;
  if (target < 1) return EditorSelection.cursor(0, 0, 0, col);
  if (target > doc.lines) return EditorSelection.cursor(doc.length, 0, 0, col);
  const t = doc.line(target);
  let i = 0, c = 0;
  while (i < t.text.length && c < col) { c = t.text[i] === '\t' ? c + state.tabSize - (c % state.tabSize) : c + 1; i++; }
  return EditorSelection.cursor(t.from + i, 0, 0, col);
}
function lineStart(state, pos) {
  // Home goes to the first non-space character, and to column zero when already there.
  const line = state.doc.lineAt(pos), indent = /^\s*/.exec(line.text)[0].length;
  return pos === line.from + indent ? line.from : line.from + indent;
}
function byRange(view, fn, extend) {
  const sel = view.state.selection;
  const ranges = sel.ranges.map(r => { const next = fn(r); const head = typeof next === 'number' ? next : next.head; return extend ? EditorSelection.range(r.anchor, head, next.goalColumn) : (typeof next === 'number' ? EditorSelection.cursor(head) : next); });
  view.dispatch({ selection: EditorSelection.create(ranges, sel.mainIndex), scrollIntoView: true, userEvent: 'select' });
  return true;
}
const collapseOr = (fn, start) => view => {
  if (view.state.selection.ranges.some(r => !r.empty)) return byRange(view, r => EditorSelection.cursor(start ? r.from : r.to));
  return byRange(view, fn);
};
export const cursorCharLeft = view => collapseOr(r => moveChar(view.state, r.head, false), true)(view);
export const cursorCharRight = view => collapseOr(r => moveChar(view.state, r.head, true), false)(view);
export const cursorGroupLeft = view => byRange(view, r => moveWord(view.state, r.head, false));
export const cursorGroupRight = view => byRange(view, r => moveWord(view.state, r.head, true));
export const cursorLineUp = view => byRange(view, r => moveLine(view.state, r, false));
export const cursorLineDown = view => byRange(view, r => moveLine(view.state, r, true));
export const cursorLineBoundaryBackward = view => byRange(view, r => lineStart(view.state, r.head));
export const cursorLineBoundaryForward = view => byRange(view, r => view.state.doc.lineAt(r.head).to);
export const cursorDocStart = view => byRange(view, () => 0);
export const cursorDocEnd = view => byRange(view, () => view.state.doc.length);
const pageLines = view => Math.max(1, Math.floor((view.scrollDOM.clientHeight || 400) / view.defaultLineHeight) - 1);
const pageMove = (view, down, extend) => byRange(view, r => { let x = r; for (let i = 0; i < pageLines(view); i++) x = moveLine(view.state, x, down); return x; }, extend);
export const cursorPageUp = view => pageMove(view, false, false);
export const cursorPageDown = view => pageMove(view, true, false);
export const selectCharLeft = view => byRange(view, r => moveChar(view.state, r.head, false), true);
export const selectCharRight = view => byRange(view, r => moveChar(view.state, r.head, true), true);
export const selectGroupLeft = view => byRange(view, r => moveWord(view.state, r.head, false), true);
export const selectGroupRight = view => byRange(view, r => moveWord(view.state, r.head, true), true);
export const selectLineUp = view => byRange(view, r => moveLine(view.state, r, false), true);
export const selectLineDown = view => byRange(view, r => moveLine(view.state, r, true), true);
export const selectLineBoundaryBackward = view => byRange(view, r => lineStart(view.state, r.head), true);
export const selectLineBoundaryForward = view => byRange(view, r => view.state.doc.lineAt(r.head).to, true);
export const selectDocStart = view => byRange(view, () => 0, true);
export const selectDocEnd = view => byRange(view, () => view.state.doc.length, true);
export const selectPageUp = view => pageMove(view, false, true);
export const selectPageDown = view => pageMove(view, true, true);
export const selectAll = view => { view.dispatch({ selection: EditorSelection.single(0, view.state.doc.length), userEvent: 'select' }); return true; };
export const selectLine = view => byRange(view, r => { const a = view.state.doc.lineAt(r.from), b = view.state.doc.lineAt(r.to); return EditorSelection.range(a.from, Math.min(view.state.doc.length, b.to + 1)); });
export const simplifySelection = view => { const s = view.state.selection; if (s.ranges.length > 1) { view.dispatch({ selection: s.asSingle() }); return true; } if (!s.main.empty) { view.dispatch({ selection: EditorSelection.single(s.main.head) }); return true; } return false; };

// ---------------------------------------------------------------- editing
function deleteBy(view, by, event) {
  if (view.state.readOnly) return false;
  const state = view.state;
  const changes = state.selection.ranges.map(r => { if (!r.empty) return { from: r.from, to: r.to }; const t = by(r.head); return { from: Math.min(t, r.head), to: Math.max(t, r.head) }; }).filter(c => c.from < c.to);
  if (!changes.length) return false;
  view.dispatch({ changes, userEvent: event, scrollIntoView: true });
  return true;
}
export const deleteCharBackward = view => deleteBy(view, pos => {
  // Backspace in leading whitespace removes one indent unit.
  const state = view.state, line = state.doc.lineAt(pos), before = line.text.slice(0, pos - line.from);
  if (before.length && /^[ ]+$/.test(before)) { const unit = state.facet(indentUnit).length || 4; const n = before.length % unit || unit; return pos - n; }
  const pair = state.sliceDoc(pos - 1, pos + 1);
  if (['()', '[]', '{}', '""', "''", '``'].includes(pair) && view.state.facet(closeBracketsOn)) return pos - 1;
  return pos - 1;
}, 'delete.backward');
export const deleteCharForward = view => deleteBy(view, pos => pos + 1, 'delete.forward');
export const deleteGroupBackward = view => deleteBy(view, pos => moveWord(view.state, pos, false), 'delete.group.backward');
export const deleteGroupForward = view => deleteBy(view, pos => moveWord(view.state, pos, true), 'delete.group.forward');
export const deleteToLineStart = view => deleteBy(view, pos => view.state.doc.lineAt(pos).from, 'delete.line');
export const deleteLine = view => {
  const state = view.state;
  const changes = state.selection.ranges.map(r => { const a = state.doc.lineAt(r.from), b = state.doc.lineAt(r.to); return b.number < state.doc.lines ? { from: a.from, to: b.to + 1 } : { from: Math.max(0, a.from - 1), to: b.to }; });
  view.dispatch({ changes, userEvent: 'delete.line', scrollIntoView: true });
  return true;
};

export const indentUnit = Facet.define({ combine: v => (v.length ? v[0] : '    ') });
function indentOf(text) { return /^[ \t]*/.exec(text)[0]; }
export const insertNewlineAndIndent = view => {
  if (view.state.readOnly) return false;
  const state = view.state, unit = state.facet(indentUnit);
  const tr = state.changeByRange(r => {
    const line = state.doc.lineAt(r.from), before = line.text.slice(0, r.from - line.from), after = state.doc.sliceString(r.to, line.to);
    let indent = indentOf(line.text);
    if (/[{[(:]\s*$/.test(before)) indent += unit;
    // Between a pair of brackets the closing one moves to its own line.
    if (/[{[(]\s*$/.test(before) && /^\s*[}\])]/.test(after)) {
      const insert = '\n' + indent + '\n' + indentOf(line.text);
      return { changes: { from: r.from, to: r.to, insert }, range: EditorSelection.cursor(r.from + 1 + indent.length) };
    }
    return { changes: { from: r.from, to: r.to, insert: '\n' + indent }, range: EditorSelection.cursor(r.from + 1 + indent.length) };
  });
  view.dispatch({ ...tr, userEvent: 'input', scrollIntoView: true });
  return true;
};
export const insertNewline = view => { view.dispatch({ ...view.state.replaceSelection('\n'), userEvent: 'input', scrollIntoView: true }); return true; };
function changeLines(view, fn, event) {
  const state = view.state, seen = new Set(), changes = [];
  for (const r of state.selection.ranges) {
    const a = state.doc.lineAt(r.from).number, b = state.doc.lineAt(r.to).number;
    for (let n = a; n <= b; n++) if (!seen.has(n)) { seen.add(n); const c = fn(state.doc.line(n)); if (c) changes.push(c); }
  }
  if (!changes.length) return false;
  view.dispatch({ changes, userEvent: event });
  return true;
}
export const indentMore = view => changeLines(view, line => (line.text.trim() || view.state.selection.ranges.length > 1 || !view.state.selection.main.empty ? { from: line.from, insert: view.state.facet(indentUnit) } : null), 'input.indent');
export const indentLess = view => changeLines(view, line => { const unit = view.state.facet(indentUnit), lead = indentOf(line.text); const n = lead.startsWith('\t') ? 1 : Math.min(lead.length, unit.length); return n ? { from: line.from, to: line.from + n } : null; }, 'delete.dedent');
export const insertTab = view => { if (view.state.selection.ranges.some(r => !r.empty)) return indentMore(view); view.dispatch({ ...view.state.replaceSelection(view.state.facet(indentUnit)), userEvent: 'input' }); return true; };
export const indentWithTab = { key: 'Tab', run: insertTab, shift: indentLess };

function moveLines(view, down) {
  const state = view.state, r = state.selection.main;
  const a = state.doc.lineAt(r.from), b = state.doc.lineAt(r.to);
  if (down ? b.number >= state.doc.lines : a.number <= 1) return false;
  const block = state.sliceDoc(a.from, b.to);
  if (down) {
    const next = state.doc.line(b.number + 1);
    view.dispatch({ changes: [{ from: a.from, to: next.to, insert: next.text + '\n' + block }], selection: EditorSelection.range(r.anchor + next.length + 1, r.head + next.length + 1), userEvent: 'move.line', scrollIntoView: true });
  } else {
    const prev = state.doc.line(a.number - 1);
    view.dispatch({ changes: [{ from: prev.from, to: b.to, insert: block + '\n' + prev.text }], selection: EditorSelection.range(r.anchor - prev.length - 1, r.head - prev.length - 1), userEvent: 'move.line', scrollIntoView: true });
  }
  return true;
}
export const moveLineUp = view => moveLines(view, false);
export const moveLineDown = view => moveLines(view, true);
function copyLines(view, down) {
  const state = view.state, r = state.selection.main, a = state.doc.lineAt(r.from), b = state.doc.lineAt(r.to);
  const block = state.sliceDoc(a.from, b.to);
  view.dispatch({ changes: { from: b.to, insert: '\n' + block }, selection: down ? EditorSelection.range(r.anchor + block.length + 1, r.head + block.length + 1) : r, userEvent: 'input.copyline', scrollIntoView: true });
  return true;
}
export const copyLineDown = view => copyLines(view, true);
export const copyLineUp = view => copyLines(view, false);

export const commentTokens = Facet.define({ combine: v => v[0] || { line: '//' } });
export const toggleComment = view => {
  const state = view.state, token = state.facet(commentTokens).line || '//';
  const r = state.selection.main, a = state.doc.lineAt(r.from).number, b = state.doc.lineAt(r.to).number;
  const lines = []; for (let n = a; n <= b; n++) lines.push(state.doc.line(n));
  const used = lines.filter(l => l.text.trim());
  const commented = used.length && used.every(l => l.text.trimStart().startsWith(token));
  const changes = [];
  const col = Math.min(...used.map(l => indentOf(l.text).length));
  for (const l of used) {
    if (commented) { const at = l.text.indexOf(token); changes.push({ from: l.from + at, to: l.from + at + token.length + (l.text[at + token.length] === ' ' ? 1 : 0) }); }
    else changes.push({ from: l.from + col, insert: token + ' ' });
  }
  if (!changes.length) return false;
  view.dispatch({ changes, userEvent: 'comment' });
  return true;
};
export const toggleLineComment = toggleComment;

// Adds a cursor at the next place the selected text (or the word at the cursor) occurs.
export const selectNextOccurrence = view => {
  const state = view.state, main = state.selection.main;
  if (main.empty) { const w = state.wordAt(main.head); if (!w) return false; view.dispatch({ selection: state.selection.replaceRange(w, state.selection.mainIndex) }); return true; }
  const text = state.sliceDoc(main.from, main.to), all = state.doc.toString();
  const last = Math.max(...state.selection.ranges.map(r => r.to));
  let at = all.indexOf(text, last);
  if (at < 0) at = all.indexOf(text);
  while (at >= 0 && state.selection.ranges.some(r => r.from === at)) { at = all.indexOf(text, at + 1); if (at < 0) return false; }
  if (at < 0) return false;
  view.dispatch({ selection: state.selection.addRange(EditorSelection.range(at, at + text.length)), scrollIntoView: true });
  return true;
};
export const addCursorAbove = view => { const s = view.state.selection, r = moveLine(view.state, s.main, false); view.dispatch({ selection: s.addRange(r) }); return true; };
export const addCursorBelow = view => { const s = view.state.selection, r = moveLine(view.state, s.main, true); view.dispatch({ selection: s.addRange(r) }); return true; };

// ---------------------------------------------------------------- brackets
const closeBracketsOn = Facet.define({ combine: v => v.some(Boolean) });
const PAIRS = { '(': ')', '[': ']', '{': '}', '"': '"', "'": "'", '`': '`' };
export function closeBrackets() {
  return [closeBracketsOn.of(true), EditorView.inputHandler.of((view, from, to, text) => {
    if (text.length !== 1 || view.state.readOnly) return false;
    const state = view.state, next = state.sliceDoc(to, to + 1);
    if (')]}"\'`'.includes(text) && next === text && from === to) { view.dispatch({ selection: EditorSelection.single(to + 1), userEvent: 'input.type' }); return true; }
    const close = PAIRS[text];
    if (!close) return false;
    if ('"\'`'.includes(text) && /[\w]/.test(state.sliceDoc(from - 1, from))) return false;
    if (from === to && next && /\w/.test(next)) return false;
    const tr = state.changeByRange(r => r.empty
      ? { changes: { from: r.from, insert: text + close }, range: EditorSelection.cursor(r.from + 1) }
      : { changes: [{ from: r.from, insert: text }, { from: r.to, insert: close }], range: EditorSelection.range(r.anchor + 1, r.head + 1) });
    view.dispatch({ ...tr, userEvent: 'input.type' });
    return true;
  })];
}
export const closeBracketsKeymap = [{ key: 'Backspace', run: view => {
  const state = view.state, r = state.selection.main;
  if (!r.empty || state.selection.ranges.length > 1) return false;
  const pair = state.sliceDoc(r.head - 1, r.head + 1);
  if (!['()', '[]', '{}', '""', "''", '``'].includes(pair)) return false;
  view.dispatch({ changes: { from: r.head - 1, to: r.head + 1 }, userEvent: 'delete.backward' });
  return true;
} }];

// The bracket that matches the one at `pos` (either side of the cursor), scanning at most 20000 characters.
export function matchBrackets(state, pos) {
  const OPEN = '([{', CLOSE = ')]}';
  for (const at of [pos - 1, pos]) {
    const ch = state.sliceDoc(at, at + 1);
    const o = OPEN.indexOf(ch), c = CLOSE.indexOf(ch);
    if (o < 0 && c < 0) continue;
    const forward = o >= 0, want = forward ? CLOSE[o] : OPEN[c];
    let depth = 0;
    // Only the 20000 characters the scan may visit are read, not the whole document.
    const base = forward ? at : Math.max(0, at - 19999), text = state.sliceDoc(base, forward ? at + 20000 : at + 1);
    for (let i = at - base, n = 0; i >= 0 && i < text.length && n < 20000; i += forward ? 1 : -1, n++) {
      if (text[i] === ch) depth++;
      else if (text[i] === want && --depth === 0) return { start: { from: at, to: at + 1 }, end: { from: base + i, to: base + i + 1 }, matched: true };
    }
    return { start: { from: at, to: at + 1 }, matched: false };
  }
  return null;
}
export function bracketMatching() {
  return ViewPlugin.fromClass(class {
    constructor(view) { this.decorations = this.build(view); }
    update(u) { if (u.docChanged || u.selectionSet) this.decorations = this.build(u.view); }
    build(view) {
      const m = matchBrackets(view.state, view.state.selection.main.head);
      if (!m) return Decoration.none;
      const cls = m.matched ? 'cm-matchingBracket' : 'cm-nonmatchingBracket';
      const out = [Decoration.mark({ class: cls }).range(m.start.from, m.start.to)];
      if (m.end) out.push(Decoration.mark({ class: cls }).range(m.end.from, m.end.to));
      return Decoration.set(out, true);
    }
  }, { decorations: v => v.decorations });
}

// ---------------------------------------------------------------- gutters and line decorations
class NumberMarker extends GutterMarker { constructor(n) { super(); this.n = n; } toDOM() { return document.createTextNode(String(this.n)); } }
export function lineNumbers(config = {}) {
  return gutter({
    class: 'cm-lineNumbers',
    lineMarker: (view, block) => new NumberMarker(config.formatNumber ? config.formatNumber(view.state.doc.lineAt(block.from).number, view.state) : view.state.doc.lineAt(block.from).number),
    initialSpacer: view => new NumberMarker(String(view.state.doc.lines).replace(/\d/g, '9')),
    domEventHandlers: config.domEventHandlers,
  });
}
export function gutter(config) { return EditorView._gutterFacet.of({ class: config.class, markers: config.markers, lineMarker: config.lineMarker, initialSpacer: config.initialSpacer, handlers: config.domEventHandlers }); }

const activeLine = Decoration.line({ class: 'cm-activeLine' });
export function highlightActiveLine() {
  return ViewPlugin.fromClass(class {
    constructor(view) { this.decorations = this.build(view); }
    update(u) { if (u.docChanged || u.selectionSet) this.decorations = this.build(u.view); }
    build(view) { const seen = new Set(), b = new RangeSetBuilder(); for (const r of view.state.selection.ranges) { const l = view.state.doc.lineAt(r.head); if (!seen.has(l.from)) { seen.add(l.from); b.add(l.from, l.from, activeLine); } } return b.finish(); }
  }, { decorations: v => v.decorations });
}
class ActiveGutter extends GutterMarker { get elementClass() { return 'cm-activeLineGutter'; } }
const activeGutter = new ActiveGutter();
export function highlightActiveLineGutter() {
  return gutterLineClass.of(view => { const b = new RangeSetBuilder(); for (const r of view.state.selection.ranges) { const l = view.state.doc.lineAt(r.head); b.add(l.from, l.from, activeGutter); } return b.finish(); });
}
// The drawing, special-character and whitespace helpers are part of how this view always draws.
export const drawSelection = () => [];
export const dropCursor = () => [];
export const highlightSpecialChars = () => [];
export const rectangularSelection = () => [];
export const crosshairCursor = () => [];
export const highlightWhitespace = () => [];
export const highlightTrailingWhitespace = () => [];

// ---------------------------------------------------------------- find and replace
const searchOpen = StateEffect.define();
const searchState = StateField.define({
  create: () => ({ open: false, query: '', replace: '', caseSensitive: false, regexp: false }),
  update: (v, tr) => { for (const e of tr.effects) if (e.is(searchOpen)) v = { ...v, ...e.value }; return v; },
});
function matches(state, q) {
  if (!q.query) return [];
  const text = state.doc.toString(), out = [];
  let re;
  try { re = new RegExp(q.regexp ? q.query : q.query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), q.caseSensitive ? 'g' : 'gi'); } catch { return []; }
  for (let m; (m = re.exec(text)) && out.length < 10000;) { if (!m[0].length) { re.lastIndex++; continue; } out.push({ from: m.index, to: m.index + m[0].length, m }); }
  return out;
}
export function search(_config = {}) {
  return [searchState, showPanel.of(view => {
    const q = view.state.field(searchState, false);
    if (!q || !q.open) return null;
    const dom = document.createElement('div');
    dom.className = 'cm-search';
    dom.innerHTML = `<input class="cm-textfield" name="search" placeholder="Find" value=""><button name="prev">↑</button><button name="next">↓</button><label><input type="checkbox" name="case"> Aa</label><label><input type="checkbox" name="re"> .*</label><input class="cm-textfield" name="replace" placeholder="Replace"><button name="one">Replace</button><button name="all">All</button><button name="close">×</button>`;
    const $ = n => dom.querySelector(`[name=${n}]`);
    $('search').value = q.query; $('replace').value = q.replace; $('case').checked = q.caseSensitive; $('re').checked = q.regexp;
    const set = () => view.dispatch({ effects: searchOpen.of({ query: $('search').value, replace: $('replace').value, caseSensitive: $('case').checked, regexp: $('re').checked }) });
    for (const n of ['search', 'replace']) $(n).addEventListener('input', set);
    for (const n of ['case', 're']) $(n).addEventListener('change', set);
    $('next').onclick = () => findNext(view); $('prev').onclick = () => findPrevious(view);
    $('one').onclick = () => replaceNext(view); $('all').onclick = () => replaceAll(view);
    $('close').onclick = () => closeSearchPanel(view);
    $('search').addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); (e.shiftKey ? findPrevious : findNext)(view); } if (e.key === 'Escape') closeSearchPanel(view); });
    return { dom, top: true, mount: () => { $('search').focus(); $('search').select(); } };
  }), ViewPlugin.fromClass(class {
    constructor(view) { this.decorations = this.build(view); }
    update(u) { this.decorations = this.build(u.view); }
    build(view) { const q = view.state.field(searchState, false); if (!q || !q.open) return Decoration.none; const b = new RangeSetBuilder(); const main = view.state.selection.main; for (const m of matches(view.state, q)) b.add(m.from, m.to, Decoration.mark({ class: m.from === main.from && m.to === main.to ? 'cm-searchMatch cm-searchMatch-selected' : 'cm-searchMatch' })); return b.finish(); }
  }, { decorations: v => v.decorations })];
}
export const openSearchPanel = view => {
  const sel = view.state.selection.main;
  const query = !sel.empty && sel.to - sel.from < 200 ? view.state.sliceDoc(sel.from, sel.to) : (view.state.field(searchState, false) || {}).query || '';
  view.dispatch({ effects: searchOpen.of({ open: true, query }) });
  view.syncPanels();
  return true;
};
export const closeSearchPanel = view => { view.dispatch({ effects: searchOpen.of({ open: false }) }); view.syncPanels(); view.focus(); return true; };
function step(view, forward) {
  const q = view.state.field(searchState, false); const all = q ? matches(view.state, q) : [];
  if (!all.length) return false;
  const at = view.state.selection.main;
  const m = forward ? all.find(x => x.from >= at.to) || all[0] : [...all].reverse().find(x => x.to <= at.from) || all[all.length - 1];
  view.dispatch({ selection: EditorSelection.single(m.from, m.to), scrollIntoView: true });
  return true;
}
export const findNext = view => step(view, true);
export const findPrevious = view => step(view, false);
export const replaceNext = view => {
  const q = view.state.field(searchState, false); if (!q) return false;
  const main = view.state.selection.main, hit = matches(view.state, q).find(m => m.from === main.from && m.to === main.to);
  if (!hit) return findNext(view);
  const insert = q.regexp ? hit.m[0].replace(new RegExp(q.query, q.caseSensitive ? '' : 'i'), q.replace) : q.replace;
  view.dispatch({ changes: { from: hit.from, to: hit.to, insert }, selection: EditorSelection.cursor(hit.from + insert.length), userEvent: 'input.replace' });
  return findNext(view) || true;
};
export const replaceAll = view => {
  const q = view.state.field(searchState, false); if (!q) return false;
  const changes = matches(view.state, q).map(m => ({ from: m.from, to: m.to, insert: q.regexp ? m.m[0].replace(new RegExp(q.query, q.caseSensitive ? '' : 'i'), q.replace) : q.replace }));
  if (!changes.length) return false;
  view.dispatch({ changes, userEvent: 'input.replace.all' });
  return true;
};
export const selectSelectionMatches = view => {
  const s = view.state, main = s.selection.main; if (main.empty) return false;
  const text = s.sliceDoc(main.from, main.to), all = s.doc.toString(), ranges = [];
  for (let i = all.indexOf(text); i >= 0; i = all.indexOf(text, i + text.length)) ranges.push(EditorSelection.range(i, i + text.length));
  view.dispatch({ selection: EditorSelection.create(ranges, ranges.findIndex(r => r.from === main.from)) });
  return true;
};
export const gotoLine = view => {
  const n = parseInt(prompt('Go to line') || '', 10);
  if (!(n >= 1)) return false;
  const line = view.state.doc.line(Math.min(n, view.state.doc.lines));
  view.dispatch({ selection: EditorSelection.single(line.from), effects: EditorView.scrollIntoView(line.from, { y: 'center' }) });
  return true;
};
export const searchKeymap = [
  { key: 'Mod-f', run: openSearchPanel },
  { key: 'F3', run: findNext, shift: findPrevious },
  { key: 'Mod-g', run: findNext, shift: findPrevious },
  { key: 'Escape', run: view => ((view.state.field(searchState, false) || {}).open ? closeSearchPanel(view) : false) },
  { key: 'Mod-Shift-l', run: selectSelectionMatches },
  { key: 'Mod-d', run: selectNextOccurrence },
];
export function highlightSelectionMatches() {
  return ViewPlugin.fromClass(class {
    constructor(view) { this.decorations = this.build(view); }
    update(u) { if (u.docChanged || u.selectionSet || u.viewportChanged) this.decorations = this.build(u.view); }
    build(view) {
      const s = view.state, main = s.selection.main;
      const word = main.empty ? s.wordAt(main.head) : main;
      if (!word || word.to - word.from < 2 || word.to - word.from > 200) return Decoration.none;
      const text = s.sliceDoc(word.from, word.to);
      if (!main.empty && !/^[\w$]+$/.test(text) && text.trim() !== text) return Decoration.none;
      const b = new RangeSetBuilder(), from = view.viewport.from, chunk = s.sliceDoc(from, view.viewport.to);
      for (let i = chunk.indexOf(text); i >= 0; i = chunk.indexOf(text, i + text.length)) {
        const a = from + i, z = a + text.length;
        const bounded = !/[\w$]/.test(s.sliceDoc(a - 1, a)) && !/[\w$]/.test(s.sliceDoc(z, z + 1));
        if (bounded && a !== word.from) b.add(a, z, Decoration.mark({ class: 'cm-selectionMatch' }));
      }
      return b.finish();
    }
  }, { decorations: v => v.decorations });
}

// ---------------------------------------------------------------- syntax highlighting from language rules
// A language described by rules: keywords, types, line and block comments, string quotes.
export class RuleLanguage {
  constructor(spec) {
    this.name = spec.name || 'text';
    this.keywords = new Set(spec.keywords || []);
    this.types = new Set(spec.types || []);
    this.lineComments = spec.lineComments || [];
    this.blockComment = spec.blockComment || null;
    this.strings = spec.strings || [['"', '"', true], ["'", "'", true]];
    this.caseInsensitive = !!spec.caseInsensitive;
  }
  // Tokens of one line given the state left by the line before it (inside a block comment or a multi-line string).
  tokenizeLine(text, inState) {
    const out = [];
    let i = 0, state = inState;
    const push = (from, to, cls) => { if (to > from) out.push({ from, to, cls }); };
    while (i < text.length) {
      if (state && state.comment) { const end = text.indexOf(this.blockComment[1], i); const to = end < 0 ? text.length : end + this.blockComment[1].length; push(i, to, 'tok-comment'); i = to; if (end >= 0) state = null; continue; }
      if (state && state.string) { const [, close, esc] = state.string; let j = i; while (j < text.length && !text.startsWith(close, j)) j += esc && text[j] === '\\' ? 2 : 1; const to = Math.min(text.length, j + (j < text.length ? close.length : 0)); push(i, to, 'tok-string'); i = to; if (j < text.length) state = null; continue; }
      const rest = text.slice(i);
      const lc = this.lineComments.find(c => c && rest.startsWith(c));
      if (lc) { push(i, text.length, 'tok-comment'); break; }
      if (this.blockComment && rest.startsWith(this.blockComment[0])) { state = { comment: true }; push(i, i + this.blockComment[0].length, 'tok-comment'); i += this.blockComment[0].length; continue; }
      const q = this.strings.find(s => rest.startsWith(s[0]));
      if (q) { push(i, i + q[0].length, 'tok-string'); i += q[0].length; state = { string: q }; continue; }
      const num = /^(0x[\da-f_]+|0b[01_]+|\d[\d_]*(\.\d[\d_]*)?(e[+-]?\d+)?)[a-z]*\b/i.exec(rest);
      if (num && !/[\w$]/.test(text[i - 1] || '')) { push(i, i + num[0].length, 'tok-number'); i += num[0].length; continue; }
      const word = /^[\p{L}_$][\p{L}\p{N}_$]*/u.exec(rest);
      if (word) {
        const w = this.caseInsensitive ? word[0].toLowerCase() : word[0];
        const after = text.slice(i + word[0].length);
        const cls = this.keywords.has(w) ? 'tok-keyword' : this.types.has(w) || /^[A-Z][a-z0-9]/.test(word[0]) ? 'tok-typeName' : /^\s*!?\(/.test(after) ? 'tok-function' : /^[A-Z_][A-Z0-9_]+$/.test(word[0]) && word[0].length > 1 ? 'tok-constant' : null;
        if (cls) push(i, i + word[0].length, cls);
        i += word[0].length; continue;
      }
      if (/^[+\-*/%=<>!&|^~?:]+/.test(rest)) { const op = /^[+\-*/%=<>!&|^~?:]+/.exec(rest)[0]; push(i, i + op.length, 'tok-operator'); i += op.length; continue; }
      i++;
    }
    return { tokens: out, state: state && state.string && !state.string[2] ? state : state };
  }
}

export const languageFacet = Facet.define({ combine: v => v[0] || null });
// Highlights with a rule language, keeping the state at the start of every line so edits re-tokenize from there.
export function ruleHighlighting(language) {
  return [languageFacet.of(language), commentTokens.of({ line: language.lineComments[0], block: language.blockComment ? { open: language.blockComment[0], close: language.blockComment[1] } : null }), ViewPlugin.fromClass(class {
    constructor(view) { this.states = []; this.decorations = this.build(view); }
    update(u) {
      if (u.docChanged) { const first = u.startState.doc.lineAt(Math.min(...u.transactions.flatMap(t => t.changes.changes.map(c => c.from)), u.startState.doc.length)).number; this.states.length = Math.min(this.states.length, first); }
      if (u.docChanged || u.viewportChanged) this.decorations = this.build(u.view);
    }
    build(view) {
      const doc = view.state.doc, last = doc.lineAt(view.viewport.to).number, first = doc.lineAt(view.viewport.from).number;
      // Line states are cached; lines before the viewport are tokenized once to know where the viewport starts.
      for (let n = this.states.length + 1; n <= last; n++) { const prev = n > 1 ? this.states[n - 2] : null; this.states[n - 1] = language.tokenizeLine(doc.line(n).text, prev).state; }
      const b = new RangeSetBuilder();
      for (let n = first; n <= last; n++) {
        const line = doc.line(n), { tokens } = language.tokenizeLine(line.text, n > 1 ? this.states[n - 2] : null);
        for (const t of tokens) b.add(line.from + t.from, line.from + t.to, mark(t.cls));
      }
      return b.finish();
    }
  }, { decorations: v => v.decorations })];
}
const marks = new Map();
function mark(cls) { if (!marks.has(cls)) marks.set(cls, Decoration.mark({ class: cls })); return marks.get(cls); }

// ---------------------------------------------------------------- default key bindings
export const standardKeymap = [
  { key: 'ArrowLeft', run: cursorCharLeft, shift: selectCharLeft },
  { key: 'ArrowRight', run: cursorCharRight, shift: selectCharRight },
  { key: 'Mod-ArrowLeft', run: cursorGroupLeft, shift: selectGroupLeft, mac: 'Alt-ArrowLeft' },
  { key: 'Mod-ArrowRight', run: cursorGroupRight, shift: selectGroupRight, mac: 'Alt-ArrowRight' },
  { key: 'ArrowUp', run: cursorLineUp, shift: selectLineUp },
  { key: 'ArrowDown', run: cursorLineDown, shift: selectLineDown },
  { key: 'Home', run: cursorLineBoundaryBackward, shift: selectLineBoundaryBackward },
  { key: 'End', run: cursorLineBoundaryForward, shift: selectLineBoundaryForward },
  { key: 'Mod-Home', run: cursorDocStart, shift: selectDocStart },
  { key: 'Mod-End', run: cursorDocEnd, shift: selectDocEnd },
  { key: 'PageUp', run: cursorPageUp, shift: selectPageUp },
  { key: 'PageDown', run: cursorPageDown, shift: selectPageDown },
  { key: 'Enter', run: insertNewlineAndIndent },
  { key: 'Mod-a', run: selectAll },
  { key: 'Backspace', run: deleteCharBackward, shift: deleteCharBackward },
  { key: 'Delete', run: deleteCharForward },
  { key: 'Mod-Backspace', run: deleteGroupBackward, mac: 'Alt-Backspace' },
  { key: 'Mod-Delete', run: deleteGroupForward, mac: 'Alt-Delete' },
  { key: 'Escape', run: simplifySelection },
];
export const defaultKeymap = [
  ...standardKeymap,
  { key: 'Alt-ArrowUp', run: moveLineUp },
  { key: 'Alt-ArrowDown', run: moveLineDown },
  { key: 'Shift-Alt-ArrowUp', run: copyLineUp },
  { key: 'Shift-Alt-ArrowDown', run: copyLineDown },
  { key: 'Mod-Alt-ArrowUp', run: addCursorAbove },
  { key: 'Mod-Alt-ArrowDown', run: addCursorBelow },
  { key: 'Mod-l', run: selectLine },
  { key: 'Mod-Shift-k', run: deleteLine },
  { key: 'Mod-]', run: indentMore },
  { key: 'Mod-[', run: indentLess },
  { key: 'Mod-/', run: toggleComment },
  { key: 'Mod-Alt-g', run: gotoLine },
];
export const historyKeymap = [
  { key: 'Mod-z', run: undo, preventDefault: true },
  { key: 'Mod-y', run: redo, mac: 'Mod-Shift-z', preventDefault: true },
  { key: 'Mod-Shift-z', run: redo, preventDefault: true },
];

// A ready editor setup: the pieces most editors want, in one extension.
export function basicSetup(language) {
  return [lineNumbers(), highlightActiveLineGutter(), history(), closeBrackets(), bracketMatching(), highlightActiveLine(), highlightSelectionMatches(), search(),
    keymap.of([...closeBracketsKeymap, ...searchKeymap, ...historyKeymap, indentWithTab, ...defaultKeymap]), language ? ruleHighlighting(language) : []];
}

export { EditorState, EditorSelection, EditorView, Decoration, keymap, ViewPlugin };
