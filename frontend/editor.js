// This file wraps the CodeMirror editor for the Cascade IDE front end. It defines the `Doc` class, which holds the text and state of one file, and it lets several tabs share the same document. Edits made in one tab are pushed to the others. It also sets up the editor's theme, highlight style and the listeners that report changes to the rest of the app.
//
//
// - `CM`: the CodeMirror modules, re-exported for the other front-end files.
// - `Doc`: one document, with its tabs and state.
// - `bindView` and `tabOfView`: link a CodeMirror view to its tab.
// - `tabState`, `forEachTab`, `applyToTab`, `docDispatch`: read and change the state of the tabs that share a document.
// - `reloadDoc`: replaces the text of a document, for example after a file changed on disk.
// - `syncExt` and `selectionExt`: update listeners that keep the other tabs and the status bar in step.
// - `highlightStyle` and `baseTheme`: the syntax colours and the base look of the editor.

import * as CM from './cascade-editor/index.js';
import { state, hooks, invoke, call, el, toast, rel, settings, timeAgo, report } from './core.js';

const { EditorState, Compartment, StateField, StateEffect, RangeSet, RangeSetBuilder, Transaction, Annotation, Facet, Text, Prec } = CM.state;
const { EditorView, keymap, lineNumbers, highlightActiveLineGutter, highlightSpecialChars, drawSelection, dropCursor, rectangularSelection, crosshairCursor, highlightActiveLine, gutter, GutterMarker, Decoration, WidgetType, ViewPlugin, hoverTooltip, highlightWhitespace, highlightTrailingWhitespace, showPanel, tooltips } = CM.view;
const C = CM.commands;
const L = CM.language;
const S = CM.search;
const A = CM.autocomplete;
const { lintGutter, setDiagnostics, lintKeymap } = CM.lint;
const { tags: t } = CM;

export { CM };

const remote = Annotation.define();
export const docFacet = Facet.define({ combine: (v) => v[0] || null });

const viewTab = new WeakMap();
export function bindView(view, tab) {
  viewTab.set(view, tab);
  tab.view = view;
}
export function tabOfView(view) {
  return viewTab.get(view) || null;
}

export class Doc {
  constructor(path, info, text, langName) {
    this.path = path;
    this.info = info;
    this.langName = langName;
    this.tabs = new Set();
    this.saved = Text.of(text.split(/\r\n|\r|\n/));
    this.dirty = false;
    this.diag = { live: [], build: [], ext: [] };
    this.symbols = null;
    this.headText = null;
    this.blame = null;
    this.isMarkdown = /\.(md|markdown)$/i.test(path);
    this.crlf = /\r\n/.test(text);
  }
  anyTab() {
    for (const t of this.tabs) return t;
    return null;
  }
  get state() {
    const t = this.anyTab();
    return t ? tabState(t) : null;
  }
  text() {
    return this.state?.doc.toString() ?? this.saved.toString();
  }
  diskText() {
    const s = this.text();
    return this.crlf ? s.replace(/\n/g, '\r\n') : s;
  }
}

export function tabState(tab) {
  return tab.view ? tab.view.state : tab.state;
}

function forEachTab(doc, fn, except) {
  for (const t of doc.tabs) if (t !== except) fn(t);
}

function applyToTab(tab, spec) {
  if (tab.view) tab.view.dispatch(spec);
  else if (tab.state) tab.state = tab.state.update(spec).state;
}

export function docDispatch(doc, spec) {
  const live = [...doc.tabs].find((t) => t.view);
  if (live) return live.view.dispatch(spec);
  const first = doc.anyTab();
  if (!first) return;
  const tr = first.state.update(spec);
  first.state = tr.state;
  if (tr.docChanged) {
    forEachTab(doc, (o) => applyToTab(o, { changes: tr.changes, annotations: [remote.of(true), Transaction.addToHistory.of(false)] }), first);
    afterDocChange(doc, tr.state);
  }
}

export function reloadDoc(doc, text) {
  doc.saved = Text.of(text.split(/\r\n|\r|\n/));
  doc.crlf = /\r\n/.test(text);
  const cur = doc.text();
  if (cur !== doc.saved.toString()) docDispatch(doc, { changes: { from: 0, to: cur.length, insert: doc.saved.toString() } });
  doc.dirty = false;
  hooks.onDocChange?.(doc);
}

function afterDocChange(doc, st) {
  doc.dirty = !st.doc.eq(doc.saved);
  hooks.onDocChange?.(doc);
}

const syncExt = EditorView.updateListener.of((u) => {
  const tab = tabOfView(u.view);
  if (!tab || !u.docChanged) return;
  const doc = tab.doc;
  if (!u.transactions.some((tr) => tr.annotation(remote))) {
    forEachTab(doc, (o) => applyToTab(o, { changes: u.changes, annotations: [remote.of(true), Transaction.addToHistory.of(false)] }), tab);
  }
  syncBreakpointsFromState(doc, u.state);
  afterDocChange(doc, u.state);
});

const selectionExt = EditorView.updateListener.of((u) => {
  if (u.selectionSet || u.focusChanged) hooks.onSelection?.(u.view);
});

export function highlightStyle() {
  const c = (name) => `var(--tok-${name})`;
  return L.HighlightStyle.define([
    { tag: [t.keyword, t.controlKeyword, t.moduleKeyword, t.operatorKeyword, t.definitionKeyword, t.modifier, t.self], color: c('keyword') },
    { tag: [t.string, t.special(t.string), t.character, t.regexp, t.docString], color: c('string') },
    { tag: [t.escape], color: c('operator') },
    { tag: [t.comment, t.lineComment, t.blockComment, t.docComment], color: c('comment'), fontStyle: 'italic' },
    { tag: [t.number, t.integer, t.float, t.bool, t.null, t.atom, t.unit], color: c('number') },
    { tag: [t.typeName, t.className, t.namespace, t.standard(t.typeName), t.typeOperator], color: c('type') },
    { tag: [t.function(t.variableName), t.function(t.propertyName), t.function(t.definition(t.variableName)), t.macroName, t.labelName], color: c('function') },
    { tag: [t.propertyName, t.definition(t.propertyName)], color: c('property') },
    { tag: [t.variableName, t.definition(t.variableName)], color: c('identifier') },
    { tag: [t.tagName, t.angleBracket], color: c('tag') },
    { tag: [t.attributeName], color: c('attribute') },
    { tag: [t.operator, t.derefOperator, t.arithmeticOperator, t.logicOperator, t.bitwiseOperator, t.compareOperator, t.updateOperator], color: c('operator') },
    { tag: [t.meta, t.annotation, t.processingInstruction, t.constant(t.variableName), t.standard(t.variableName)], color: c('meta') },
    { tag: t.heading, fontWeight: 'bold', color: c('keyword') },
    { tag: t.emphasis, fontStyle: 'italic' },
    { tag: t.strong, fontWeight: 'bold' },
    { tag: t.strikethrough, textDecoration: 'line-through' },
    { tag: [t.link, t.url], color: c('function'), textDecoration: 'underline' },
    { tag: t.invalid, color: 'var(--error)' },
    { tag: [t.inserted], color: c('string') },
    { tag: [t.deleted], color: 'var(--error)' },
    { tag: [t.changed], color: c('number') },
  ]);
}

const baseTheme = EditorView.theme({
  '&.cm-editor': { height: '100%', backgroundColor: 'var(--editor)', color: 'var(--text)' },
  '.cm-scroller': { fontFamily: 'var(--editor-font)', fontSize: 'var(--editor-font-size)', lineHeight: 'var(--editor-line-height)' },
  '.cm-content': { caretColor: 'var(--accent)', paddingTop: '6px' },
  '.cm-gutters': { backgroundColor: 'var(--editor)', color: 'var(--weak)', border: 'none' },
  '.cm-activeLine': { backgroundColor: 'var(--line-highlight)' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--text)' },
  '&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection': { backgroundColor: 'var(--selection) !important' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--accent)', borderLeftWidth: '2px' },
  '.cm-selectionMatch': { backgroundColor: 'var(--match-highlight)' },
  '.cm-searchMatch': { backgroundColor: 'var(--search-match)', outline: '1px solid var(--warning)' },
  '.cm-searchMatch.cm-searchMatch-selected': { backgroundColor: 'var(--search-current)' },
  '&.cm-focused .cm-matchingBracket': { backgroundColor: 'var(--match-highlight)', outline: '1px solid var(--weak)' },
  '.cm-tooltip': { backgroundColor: 'var(--panel)', border: '1px solid var(--border)', color: 'var(--text)', borderRadius: '6px', boxShadow: '0 8px 24px rgba(0,0,0,.35)' },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': { backgroundColor: 'var(--selection)', color: 'var(--text)' },
  '.cm-tooltip-autocomplete > ul': { fontFamily: 'var(--editor-font)', maxHeight: '18em' },
  '.cm-completionDetail': { color: 'var(--weak)', marginLeft: '1em', fontStyle: 'normal' },
  '.cm-completionMatchedText': { color: 'var(--accent)', textDecoration: 'none', fontWeight: '600' },
  '.cm-panels': { backgroundColor: 'var(--panel)', color: 'var(--text)', borderColor: 'var(--border)' },
  '.cm-panel.cm-search input, .cm-panel.cm-search button': { fontSize: '12px' },
  '.cm-foldPlaceholder': { backgroundColor: 'var(--hover)', border: '1px solid var(--border)', color: 'var(--weak)', padding: '0 6px' },
  '.cm-lintRange-error': { backgroundImage: 'none', textDecoration: 'underline wavy var(--error)', textUnderlineOffset: '3px' },
  '.cm-lintRange-warning': { backgroundImage: 'none', textDecoration: 'underline wavy var(--warning)', textUnderlineOffset: '3px' },
  '.cm-lintRange-info, .cm-lintRange-hint': { backgroundImage: 'none', textDecoration: 'underline dotted var(--info)', textUnderlineOffset: '3px' },
  '.cm-diagnostic': { borderLeftWidth: '3px' },
  '.cm-diagnostic-error': { borderLeftColor: 'var(--error)' },
  '.cm-diagnostic-warning': { borderLeftColor: 'var(--warning)' },
});

const KIND = { function: 'function', method: 'method', class: 'class', struct: 'class', impl: 'class', enum: 'enum', enum_member: 'enum', interface: 'interface', trait: 'interface', module: 'namespace', type: 'type', variable: 'variable', constant: 'constant', field: 'property', macro: 'function', keyword: 'keyword', snippet: 'text', text: 'text' };

export let snippetContext = () => ({});
export function setSnippetContext(fn) {
  snippetContext = fn;
}

export function vsSnippetToCM(body, extra = null) {
  let out = '';
  let i = 0;
  const esc = (s) => s.replace(/[{}]/g, (c) => '\\' + c);
  const now = new Date();
  const p2 = (n) => String(n).padStart(2, '0');
  const vars = { TM_FILENAME: '', TM_FILENAME_BASE: '', CURRENT_YEAR: String(now.getFullYear()), CURRENT_YEAR_SHORT: String(now.getFullYear()).slice(2), CURRENT_MONTH: p2(now.getMonth() + 1), CURRENT_DATE: p2(now.getDate()), CURRENT_HOUR: p2(now.getHours()), CURRENT_MINUTE: p2(now.getMinutes()), CURRENT_SECOND: p2(now.getSeconds()), CURRENT_SECONDS_UNIX: String(Math.floor(now / 1000)), UUID: crypto.randomUUID?.() || '', RANDOM: String(Math.random()).slice(2, 8), RANDOM_HEX: Math.random().toString(16).slice(2, 8), ...snippetContext(), ...(extra || {}) };
  vars.SELECTION ??= vars.TM_SELECTED_TEXT ?? '';
  vars.DATE ??= `${vars.CURRENT_YEAR}-${vars.CURRENT_MONTH}-${vars.CURRENT_DATE}`;
  vars.TIME ??= `${vars.CURRENT_HOUR}:${vars.CURRENT_MINUTE}`;
  vars.FILE_NAME ??= vars.TM_FILENAME;
  const readPlaceholder = () => {
    let depth = 1;
    let s = '';
    while (i < body.length && depth > 0) {
      const ch = body[i];
      if (ch === '\\' && i + 1 < body.length) {
        s += body[i + 1];
        i += 2;
        continue;
      }
      if (ch === '$' && body[i + 1] === '{') depth++;
      if (ch === '}') {
        depth--;
        if (depth === 0) break;
      }
      s += ch;
      i++;
    }
    i++;
    return s.replace(/\$\{\d+:?([^}]*)\}|\$\d+/g, '$1');
  };
  while (i < body.length) {
    const ch = body[i];
    if (ch === '\\' && i + 1 < body.length) {
      out += esc(body[i + 1]);
      i += 2;
    } else if (ch === '$') {
      let m;
      const rest = body.slice(i);
      if ((m = /^\$(\d+)/.exec(rest))) {
        out += '${' + m[1] + '}';
        i += m[0].length;
      } else if ((m = /^\$\{(\d+)\|([^|]*)\|\}/.exec(rest))) {
        out += '${' + m[1] + ':' + esc(m[2].split(',')[0]) + '}';
        i += m[0].length;
      } else if ((m = /^\$\{(\d+):/.exec(rest))) {
        i += m[0].length;
        out += '${' + m[1] + ':' + esc(readPlaceholder()).replace(/\\([{}])/g, '') + '}';
      } else if ((m = /^\$\{(\d+)\}/.exec(rest))) {
        out += '${' + m[1] + '}';
        i += m[0].length;
      } else if ((m = /^\$\{([A-Z_]+)(?::([^}]*))?\}/.exec(rest))) {
        out += esc(vars[m[1]] ?? m[2] ?? '');
        i += m[0].length;
      } else if ((m = /^\$([A-Z_]+)/.exec(rest))) {
        out += esc(vars[m[1]] ?? '');
        i += m[0].length;
      } else {
        out += '$';
        i++;
      }
    } else {
      out += ch === '{' || ch === '}' ? '\\' + ch : ch === '#' && body[i + 1] === '{' ? '#' : ch;
      i++;
    }
  }
  return out;
}

async function completionSource(ctx) {
  try {
    return await completionSourceInner(ctx);
  } catch (e) {
    report('error', 'completion: ' + (e?.stack || e));
    return null;
  }
}

async function completionSourceInner(ctx) {
  const doc = ctx.state.facet(docFacet);
  if (!doc) return null;
  const injected = await hooks.injectedCompletion?.(ctx);
  if (injected) return injected;
  const word = ctx.matchBefore(/[\w$]+/);
  const trig = /[.:>]$/.test(ctx.state.sliceDoc(Math.max(0, ctx.pos - 1), ctx.pos));
  if (!ctx.explicit && !word && !trig) return null;
  const text = ctx.state.doc.toString();
  const [core, extra] = await Promise.all([invoke('complete', { path: doc.path, text, offset: ctx.pos, explicit: ctx.explicit }).catch(() => null), hooks.extraCompletions ? hooks.extraCompletions(doc, text, ctx.pos) : []]);
  if (ctx.aborted) return null;
  const res = core && core.items.length ? core : extra.length ? { start: word ? word.from : ctx.pos, items: [] } : null;
  if (!res) return null;
  const n = res.items.length;
  return {
    from: res.start,
    options: [...extra.map((it) => ({ label: it.label, type: KIND[it.kind] || 'text', detail: it.detail, apply: it.insert, boost: 50 })), ...res.items.map((it, idx) => ({
      label: it.label,
      type: KIND[it.kind] || 'text',
      detail: it.detail || undefined,
      apply: it.additionalEdit ? importApply(it) : it.replaceStart != null ? postfixApply(it.insert, it.replaceStart) : it.snippet ? snippetApply(it.insert) : it.insert,
      boost: Math.round(99 - (idx * 198) / Math.max(1, n)),
    }))],
    validFor: /^[\w$]*$/,
  };
}

function importApply(it) {
  return (view, completion, from, to) => {
    const at = it.additionalEdit.at;
    const text = it.additionalEdit.text;
    const shift = at <= from ? text.length : 0;
    view.dispatch({ changes: [{ from: at, insert: text }, { from, to, insert: it.insert }], selection: { anchor: from + shift + it.insert.length } });
  };
}

function postfixApply(body, start) {
  const inner = snippetApply(body);
  return (view, completion, from, to) => (typeof inner === 'function' ? inner(view, completion, start, to) : view.dispatch({ changes: { from: start, to, insert: inner } }));
}

function snippetApply(body) {
  try {
    return A.snippet(vsSnippetToCM(body));
  } catch {
    return body.replace(/\$\{\d+:?([^}]*)\}|\$\d+/g, '$1');
  }
}

let hoverStyle = null;
export function highlightSnippet(code, st) {
  const box = el('div', { class: 'cx-code' });
  const lang = st?.facet(L.language);
  if (!lang || !L.highlightCode) return (box.textContent = code), box;
  try {
    const tree = lang.parser.parse(code);
    hoverStyle ||= highlightStyle();
    L.highlightCode(code, tree, hoverStyle, (text, classes) => box.append(classes ? el('span', { class: classes }, text) : text), () => box.append('\n'));
  } catch {
    box.textContent = code;
  }
  return box;
}

function hoverContent(s, st) {
  const where = s.path ? `${rel(s.path)}:${s.line}` : `line ${s.line}`;
  const dom = el('div', { class: 'cx-hover' });
  if (s.signature || s.name) dom.append(el('div', { class: 'cx-hover-sig' }, highlightSnippet(s.signature || s.name, st)));
  if (s.doc) dom.append(el('div', { class: 'cx-hover-doc' }, s.doc.replace(/^\s*(\/\/\/?|#|--|\*)\s?/gm, '')));
  if (s.kind) dom.append(el('div', { class: 'cx-hover-where' }, `${s.kind.replace('_', ' ')} · ${where} · F12 to open`));
  else if (s.source) dom.append(el('div', { class: 'cx-hover-where' }, s.source));
  return dom;
}

const hoverExt = hoverTooltip(
  async (view, pos) => {
    if (!settings().editor.hover) return null;
    const doc = view.state.facet(docFacet);
    if (!doc) return null;
    const word = view.state.wordAt(pos);
    if (!word) return null;
    const dbg = await hooks.debugHover?.(view, word);
    if (dbg) return { pos: word.from, end: word.to, above: true, create: () => ({ dom: dbg }) };
    const text = view.state.doc.toString();
    let s = await invoke('hover', { path: doc.path, text, offset: pos }).catch(() => null);
    if (!s && hooks.extraHover) {
      const md = await hooks.extraHover(doc, text, pos);
      if (md) s = { name: '', signature: '', doc: md, source: 'extension' };
    }
    if (!s) return null;
    return { pos: word.from, end: word.to, above: true, create: () => ({ dom: hoverContent(s, view.state) }) };
  },
  { hoverTime: 350, hideOnChange: true },
);

export async function goToDefinition(view, pos = view.state.selection.main.head) {
  const doc = view.state.facet(docFacet);
  if (!doc) return;
  const defs = await invoke('definition', { path: doc.path, text: view.state.doc.toString(), offset: pos }).catch(() => []);
  if (!defs.length) return toast('No definition found.');
  if (defs.length === 1) return hooks.openFile(defs[0].path, defs[0].line, defs[0].col, defs[0].name.length);
  const pick = await hooks.quickPick(defs.map((d) => ({ label: `${d.name}`, detail: `${rel(d.path)}:${d.line}`, value: d })), 'Pick a definition');
  if (pick) hooks.openFile(pick.path, pick.line, pick.col, pick.name.length);
}

export function openBuffers() {
  const b = {};
  for (const d of state.docs.values()) if (d.dirty) b[d.path] = d.text();
  return b;
}

export async function renameAt(view) {
  const doc = view.state.facet(docFacet);
  if (!doc) return;
  const pos = view.state.selection.main.head;
  const word = view.state.wordAt(pos);
  const name = word && (await invoke('word_at_offset', { path: doc.path, text: view.state.doc.toString(), offset: pos }).catch(() => null));
  if (!name) return toast('Put the cursor on a name to rename it.');
  const coords = view.coordsAtPos(word.from);
  const input = el('input', { class: 'cx-inline-input', value: name, spellcheck: 'false' });
  const box = el('div', { class: 'cx-inline-box', style: { left: coords.left + 'px', top: coords.bottom + 4 + 'px' } }, input, el('div', { class: 'muted small' }, 'Enter to rename · Shift+Enter to preview'));
  document.body.append(box);
  input.focus();
  input.select();
  const done = () => box.remove();
  input.addEventListener('blur', () => setTimeout(done, 100));
  input.addEventListener('keydown', async (e) => {
    if (e.key === 'Escape') return (done(), view.focus());
    if (e.key !== 'Enter') return;
    e.preventDefault();
    const newName = input.value.trim();
    done();
    view.focus();
    if (!newName || newName === name) return;
    await renameSymbol(doc, name, newName, e.shiftKey, view.state.selection.main.head);
  });
}

async function renameSymbol(doc, name, newName, preview, offset) {
  if (!preview && offset != null && hooks.lspRename && (await hooks.lspRename(doc, offset, newName))) return;
  const refs = await call('references', { name, path: doc.path, offset, buffers: { ...openBuffers(), [doc.path]: doc.text() } }).catch(() => null);
  if (!refs) return;
  const byPath = new Map();
  for (const r of refs) (byPath.get(r.path) || byPath.set(r.path, []).get(r.path)).push(r);
  if (preview) {
    const list = el('div', { class: 'scroll', style: { maxHeight: '50vh' } }, ...[...byPath].flatMap(([p, rs]) => [el('div', { class: 'ref-file' }, `${rel(p)} (${rs.length})`), ...rs.map((r) => el('div', { class: 'mono small' }, `${r.line}: ${r.line_text.trim()}`))]));
    const ok = await hooks.dialog(`Rename ${name} → ${newName} in ${refs.length} place(s)?`, list, ['Rename', 'Cancel']);
    if (ok !== 'Rename') return;
  }
  const closed = [];
  let open = 0;
  for (const [p, rs] of byPath) {
    const d = state.docs.get(p);
    if (d) {
      docDispatch(d, { changes: rs.map((r) => ({ from: r.start16, to: r.end16, insert: newName })) });
      open += rs.length;
    } else closed.push(...rs.map((r) => ({ path: r.path, start: r.start, end: r.end })));
  }
  let n = 0;
  if (closed.length) n = await call('rename_in_files', { edits: closed, newName }).catch(() => 0);
  toast(`Renamed ${name} → ${newName}: ${open} place(s) in open files${closed.length ? `, ${n} closed file(s)` : ''}.`);
}

const ctrlLinkMark = Decoration.mark({ class: 'cx-link' });
const ctrlLinkPlugin = ViewPlugin.fromClass(
  class {
    constructor() {
      this.decorations = Decoration.none;
    }
    update(u) {
      if (u.docChanged) this.decorations = Decoration.none;
    }
  },
  {
    decorations: (v) => v.decorations,
    eventHandlers: {
      mousemove(e, view) {
        const next = (() => {
          if (!(e.ctrlKey || e.metaKey)) return Decoration.none;
          const pos = view.posAtCoords({ x: e.clientX, y: e.clientY });
          const w = pos != null && view.state.wordAt(pos);
          return w ? Decoration.set([ctrlLinkMark.range(w.from, w.to)]) : Decoration.none;
        })();
        if (next.size !== this.decorations.size || (next.size && next.iter().from !== this.decorations.iter().from)) {
          this.decorations = next;
          view.dispatch({});
        }
      },
      keyup(e, view) {
        if (!e.ctrlKey && !e.metaKey && this.decorations.size) {
          this.decorations = Decoration.none;
          view.dispatch({});
        }
      },
      mousedown(e, view) {
        if ((e.ctrlKey || e.metaKey) && e.button === 0) {
          const pos = view.posAtCoords({ x: e.clientX, y: e.clientY });
          if (pos != null) {
            e.preventDefault();
            view.dispatch({ selection: { anchor: pos } });
            goToDefinition(view, pos);
            return true;
          }
        }
        return false;
      },
    },
  },
);

class BpMarker extends GutterMarker {
  constructor(bp) {
    super();
    this.bp = bp;
  }
  eq(o) {
    return o.bp === this.bp && o.bp.enabled === this.bp.enabled && o.bp.condition === this.bp.condition && o.bp.logMessage === this.bp.logMessage && o.bp.verified === this.bp.verified;
  }
  toDOM() {
    const b = this.bp;
    const cls = ['cx-bp', b.logMessage ? 'log' : b.condition || b.hitCondition ? 'cond' : '', b.enabled === false ? 'disabled' : '', b.verified === false ? 'unverified' : ''].join(' ');
    return el('div', { class: cls, title: b.logMessage ? `Logpoint: ${b.logMessage}` : b.condition ? `Condition: ${b.condition}` : b.hitCondition ? `Hit count: ${b.hitCondition}` : 'Breakpoint' });
  }
}
class ExecMarker extends GutterMarker {
  toDOM() {
    return el('div', { class: 'cx-exec-arrow' }, '➜');
  }
}
const execMarker = new ExecMarker();

export const setBreakpointsEffect = StateEffect.define();
const bpField = StateField.define({
  create: () => RangeSet.empty,
  update(set, tr) {
    set = set.map(tr.changes);
    for (const e of tr.effects) if (e.is(setBreakpointsEffect)) set = e.value(tr.state);
    return set;
  },
});

function bpRangeSet(st, path) {
  const map = state.breakpoints.get(path);
  const b = new RangeSetBuilder();
  if (map) for (const [line, bp] of [...map].sort((x, y) => x[0] - y[0])) if (line >= 1 && line <= st.doc.lines) b.add(st.doc.line(line).from, st.doc.line(line).from, new BpMarker(bp));
  return b.finish();
}

export function refreshBreakpoints(doc) {
  forEachTab(doc, (tb) => applyToTab(tb, { effects: setBreakpointsEffect.of((st) => bpRangeSet(st, doc.path)) }));
}

function syncBreakpointsFromState(doc, st) {
  const set = st.field(bpField, false);
  if (!set) return;
  const map = new Map();
  set.between(0, st.doc.length, (from, _to, m) => {
    map.set(st.doc.lineAt(from).number, m.bp);
  });
  if (map.size || state.breakpoints.has(doc.path)) {
    const old = state.breakpoints.get(doc.path);
    const changed = !old || old.size !== map.size || [...map].some(([l, bp]) => old.get(l) !== bp);
    if (changed) {
      if (map.size) state.breakpoints.set(doc.path, map);
      else state.breakpoints.delete(doc.path);
      hooks.onBreakpointsMoved?.(doc);
    }
  }
}

export const setExecLine = StateEffect.define();
const execField = StateField.define({
  create: () => ({ line: 0, deco: Decoration.none, marks: RangeSet.empty }),
  update(v, tr) {
    for (const e of tr.effects)
      if (e.is(setExecLine)) {
        const line = e.value;
        if (!line || line > tr.state.doc.lines) return { line: 0, deco: Decoration.none, marks: RangeSet.empty };
        const l = tr.state.doc.line(line);
        return { line, deco: Decoration.set([Decoration.line({ class: 'cx-exec-line' }).range(l.from)]), marks: RangeSet.of([execMarker.range(l.from)]) };
      }
    if (tr.docChanged && v.line) return { ...v, deco: v.deco.map(tr.changes), marks: v.marks.map(tr.changes) };
    return v;
  },
  provide: (f) => EditorView.decorations.from(f, (v) => v.deco),
});

const bpGutter = gutter({
  class: 'cx-bp-gutter',
  markers: (view) => RangeSet.join([view.state.field(bpField), view.state.field(execField).marks]),
  initialSpacer: () => new BpMarker({ enabled: true }),
  domEventHandlers: {
    mousedown(view, line, e) {
      const n = view.state.doc.lineAt(line.from).number;
      if (e.button === 2) {
        hooks.breakpointMenu?.(view, n, e);
        return true;
      }
      hooks.toggleBreakpoint?.(view.state.facet(docFacet), n);
      return true;
    },
    contextmenu(view, line, e) {
      e.preventDefault();
      return true;
    },
  },
});

export const setInlineValues = StateEffect.define();
class InlineValueWidget extends WidgetType {
  constructor(text) {
    super();
    this.text = text;
  }
  eq(o) {
    return o.text === this.text;
  }
  toDOM() {
    return el('span', { class: 'cx-inline-value' }, this.text);
  }
}
const inlineValuesField = StateField.define({
  create: () => Decoration.none,
  update(v, tr) {
    for (const e of tr.effects)
      if (e.is(setInlineValues)) {
        const items = e.value.filter((x) => x.line >= 1 && x.line <= tr.state.doc.lines).sort((a, b) => a.line - b.line);
        return Decoration.set(items.map((x) => Decoration.widget({ widget: new InlineValueWidget(x.text), side: 1 }).range(tr.state.doc.line(x.line).to)));
      }
    return tr.docChanged ? Decoration.none : v;
  },
  provide: (f) => EditorView.decorations.from(f),
});

export const setGitBase = StateEffect.define();
const setGitMarks = StateEffect.define();
const gitField = StateField.define({
  create: () => ({ base: null, chunks: [], marks: RangeSet.empty }),
  update(v, tr) {
    let out = v;
    for (const e of tr.effects) {
      if (e.is(setGitBase)) out = { ...out, base: e.value ? Text.of(e.value.split(/\r\n|\r|\n/)) : null };
      if (e.is(setGitMarks)) out = { ...out, chunks: e.value.chunks, marks: e.value.marks };
    }
    if (tr.docChanged && out === v) out = { ...out, marks: out.marks.map(tr.changes) };
    return out;
  },
});
class GitMarker extends GutterMarker {
  constructor(kind) {
    super();
    this.kind = kind;
  }
  eq(o) {
    return o.kind === this.kind;
  }
  toDOM() {
    return el('div', { class: 'cx-git cx-git-' + this.kind });
  }
}
const gitMarkers = { added: new GitMarker('added'), modified: new GitMarker('modified'), deleted: new GitMarker('deleted') };

function computeGitMarks(st) {
  const g = st.field(gitField, false);
  if (!g?.base) return { chunks: [], marks: RangeSet.empty };
  let chunks;
  try {
    chunks = CM.Chunk.build(g.base, st.doc);
  } catch {
    return { chunks: [], marks: RangeSet.empty };
  }
  const b = new RangeSetBuilder();
  for (const c of chunks) {
    const fromB = Math.min(c.fromB, st.doc.length);
    const toB = Math.min(c.toB, st.doc.length);
    const start = st.doc.lineAt(fromB).number;
    if (c.fromB >= c.toB) {
      b.add(st.doc.line(start).from, st.doc.line(start).from, gitMarkers.deleted);
      continue;
    }
    const end = st.doc.lineAt(Math.max(fromB, toB - 1)).number;
    const kind = c.fromA >= c.toA ? 'added' : 'modified';
    for (let n = start; n <= end; n++) b.add(st.doc.line(n).from, st.doc.line(n).from, gitMarkers[kind]);
  }
  return { chunks, marks: b.finish() };
}

const gitPlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.view = view;
      this.timer = null;
      this.schedule(0);
    }
    schedule(ms) {
      clearTimeout(this.timer);
      this.timer = setTimeout(() => {
        if (!this.view.dom.isConnected && !tabOfView(this.view)) return;
        this.view.dispatch({ effects: setGitMarks.of(computeGitMarks(this.view.state)) });
      }, ms);
    }
    update(u) {
      if (u.docChanged || u.transactions.some((tr) => tr.effects.some((e) => e.is(setGitBase)))) this.schedule(250);
    }
    destroy() {
      clearTimeout(this.timer);
    }
  },
);

function gitChunkAt(st, line) {
  const g = st.field(gitField);
  const pos = st.doc.line(line).from;
  return g.chunks.find((c) => {
    const from = st.doc.lineAt(Math.min(c.fromB, st.doc.length)).from;
    const to = c.toB > c.fromB ? st.doc.lineAt(Math.max(c.fromB, Math.min(c.toB, st.doc.length) - 1)).to : from;
    return pos >= from && pos <= to;
  });
}

const gitGutter = gutter({
  class: 'cx-git-gutter',
  markers: (view) => view.state.field(gitField).marks,
  domEventHandlers: {
    mousedown(view, line, e) {
      const n = view.state.doc.lineAt(line.from).number;
      const chunk = gitChunkAt(view.state, n);
      if (!chunk) return false;
      showGitPeek(view, chunk, e);
      return true;
    },
  },
});

function showGitPeek(view, chunk, e) {
  const g = view.state.field(gitField);
  const old = g.base.sliceString(chunk.fromA, Math.min(chunk.toA, g.base.length));
  const box = el(
    'div',
    { class: 'cx-git-peek', style: { left: e.clientX + 12 + 'px', top: e.clientY + 'px' } },
    el('div', { class: 'row' }, el('b', {}, chunk.fromA >= chunk.toA ? 'Added lines' : chunk.fromB >= chunk.toB ? 'Deleted lines' : 'Changed lines'), el('span', { class: 'grow' }),
      el('button', { onclick: () => {
        const to = Math.min(chunk.toB, view.state.doc.length);
        let insert = old;
        if (chunk.toB > view.state.doc.length && insert.endsWith('\n')) insert = insert.slice(0, -1);
        view.dispatch({ changes: { from: Math.min(chunk.fromB, view.state.doc.length), to, insert } });
        box.remove();
      } }, '↶ Revert'),
      el('button', { onclick: () => box.remove() }, '×')),
    old ? el('pre', { class: 'cx-git-old' }, old.replace(/\n$/, '')) : el('div', { class: 'muted small' }, 'These lines are new since the last commit.'),
  );
  document.body.append(box);
  const r = box.getBoundingClientRect();
  if (r.bottom > innerHeight) box.style.top = Math.max(4, innerHeight - r.height - 8) + 'px';
  const off = (ev) => {
    if (!box.contains(ev.target)) {
      box.remove();
      removeEventListener('mousedown', off, true);
    }
  };
  setTimeout(() => addEventListener('mousedown', off, true));
}

class BlameWidget extends WidgetType {
  constructor(text) {
    super();
    this.text = text;
  }
  eq(o) {
    return o.text === this.text;
  }
  toDOM() {
    return el('span', { class: 'cx-blame' }, this.text);
  }
}
export const refreshBlame = StateEffect.define();
const blamePlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.decorations = this.build(view);
    }
    update(u) {
      if (u.selectionSet || u.docChanged || u.focusChanged || u.transactions.some((tr) => tr.effects.some((e) => e.is(refreshBlame)))) this.decorations = this.build(u.view);
    }
    build(view) {
      const doc = view.state.facet(docFacet);
      if (!doc?.blame || doc.dirty || !settings().editor.inline_blame) return Decoration.none;
      const line = view.state.doc.lineAt(view.state.selection.main.head);
      const b = doc.blame[line.number - 1];
      if (!b) return Decoration.none;
      const text = b.uncommitted ? 'You · uncommitted change' : `${b.author}, ${timeAgo(b.time)} · ${b.summary}`;
      return Decoration.set([Decoration.widget({ widget: new BlameWidget(text), side: 1 }).range(line.to)]);
    }
  },
  { decorations: (v) => v.decorations },
);

class ConflictActions extends WidgetType {
  constructor(start) {
    super();
    this.start = start;
  }
  eq(o) {
    return o.start === this.start;
  }
  toDOM(view) {
    const act = (mode) => (e) => {
      e.preventDefault();
      resolveConflict(view, this.start, mode);
    };
    return el('div', { class: 'cx-conflict-actions' },
      el('a', { onmousedown: act('current') }, 'Accept Current Change'), ' | ',
      el('a', { onmousedown: act('incoming') }, 'Accept Incoming Change'), ' | ',
      el('a', { onmousedown: act('both') }, 'Accept Both Changes'), ' | ',
      el('a', { onmousedown: act('compare') }, 'Compare Changes'));
  }
  ignoreEvent() {
    return false;
  }
}

export function findConflicts(doc) {
  const out = [];
  let cur = null;
  for (let n = 1; n <= doc.lines; n++) {
    const text = doc.line(n).text;
    if (text.startsWith('<<<<<<<')) cur = { start: n, base: 0, mid: 0, end: 0 };
    else if (cur && text.startsWith('|||||||')) cur.base = n;
    else if (cur && text.startsWith('=======') && !cur.mid) cur.mid = n;
    else if (cur && text.startsWith('>>>>>>>') && cur.mid) {
      cur.end = n;
      out.push(cur);
      cur = null;
    }
  }
  return out;
}

function conflictDecorations(st) {
  const list = findConflicts(st.doc);
  if (!list.length) return Decoration.none;
  const b = [];
  for (const c of list) {
    const line = (n) => st.doc.line(n);
    b.push(Decoration.widget({ widget: new ConflictActions(c.start), block: true, side: -1 }).range(line(c.start).from));
    for (let n = c.start; n <= c.end; n++) {
      let cls = 'cx-conflict-marker';
      if (n > c.start && n < (c.base || c.mid)) cls = 'cx-conflict-current';
      else if (c.base && n > c.base && n < c.mid) cls = 'cx-conflict-base';
      else if (n > c.mid && n < c.end) cls = 'cx-conflict-incoming';
      b.push(Decoration.line({ class: cls }).range(line(n).from));
    }
  }
  return Decoration.set(b, true);
}

const conflictField = StateField.define({
  create: (st) => conflictDecorations(st),
  update: (v, tr) => (tr.docChanged ? conflictDecorations(tr.state) : v),
  provide: (f) => EditorView.decorations.from(f),
});

function resolveConflict(view, start, mode) {
  const st = view.state;
  const c = findConflicts(st.doc).find((x) => x.start === start);
  if (!c) return;
  const text = (a, b) => (b > a ? st.doc.sliceString(st.doc.line(a).from, st.doc.line(b).to) : '');
  const current = text(c.start + 1, (c.base || c.mid) - 1);
  const incoming = text(c.mid + 1, c.end - 1);
  if (mode === 'compare') return hooks.compareTexts?.(current, incoming, 'Current', 'Incoming', st.facet(docFacet));
  const insert = mode === 'current' ? current : mode === 'incoming' ? incoming : [current, incoming].filter(Boolean).join('\n');
  const from = st.doc.line(c.start).from;
  let to = st.doc.line(c.end).to;
  if (!insert && to < st.doc.length) to++;
  view.dispatch({ changes: { from, to, insert } });
}

const stickyPlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.view = view;
      this.dom = el('div', { class: 'cx-sticky', hidden: true });
      view.dom.append(this.dom);
      this.onScroll = () => this.render();
      view.scrollDOM.addEventListener('scroll', this.onScroll, { passive: true });
      this.last = '';
      queueMicrotask(() => this.render());
    }
    update(u) {
      if (u.docChanged || u.geometryChanged || u.viewportChanged) this.view.requestMeasure({ key: this, read: () => this.render() });
    }
    render() {
      const v = this.view;
      if (!settings().editor.sticky_scroll) return (this.dom.hidden = true);
      const top = v.scrollDOM.scrollTop;
      if (top < 2) {
        this.dom.hidden = true;
        this.last = '';
        return;
      }
      const block = v.lineBlockAtHeight(top + 2);
      const doc = v.state.doc;
      let line = doc.lineAt(block.from).number;
      const indent = (s) => {
        const m = /^[\t ]*/.exec(s)[0];
        let w = 0;
        for (const ch of m) w += ch === '\t' ? 4 : 1;
        return w;
      };
      const firstText = doc.line(line).text;
      let level = firstText.trim() ? indent(firstText) : 1e9;
      const headers = [];
      for (let n = line - 1; n >= 1 && headers.length < 5 && level > 0; n--) {
        const tx = doc.line(n).text;
        if (!tx.trim()) continue;
        const ind = indent(tx);
        if (ind < level) {
          if (!/^\s*[}\])]/.test(tx) && !/^\s*(\/\/|#|\*|\/\*)/.test(tx)) headers.unshift(n);
          level = ind;
        }
      }
      const key = headers.join(',');
      if (!headers.length) {
        this.dom.hidden = true;
        this.last = '';
        return;
      }
      this.dom.hidden = false;
      this.dom.style.left = v.contentDOM.getBoundingClientRect().left - v.dom.getBoundingClientRect().left + 'px';
      if (key === this.last) return;
      this.last = key;
      this.dom.replaceChildren(...headers.map((n) => el('div', { class: 'cx-sticky-line', onmousedown: (e) => {
        e.preventDefault();
        const pos = doc.line(n).from;
        v.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: 'start', yMargin: headers.length * v.defaultLineHeight + 4 }) });
        v.focus();
      } }, doc.line(n).text.replace(/\t/g, '    '))));
    }
    destroy() {
      this.view.scrollDOM.removeEventListener('scroll', this.onScroll);
      this.dom.remove();
    }
  },
);

const RAINBOW = 3;
const rainbowMarks = Array.from({ length: RAINBOW }, (_, i) => Decoration.mark({ class: 'cx-bracket-' + i }));
const rainbowPlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.decorations = this.build(view);
    }
    update(u) {
      if (u.docChanged || u.viewportChanged || u.transactions.some((tr) => L.syntaxTree(tr.startState) !== L.syntaxTree(tr.state))) this.decorations = this.build(u.view);
    }
    build(view) {
      if (!settings().editor.bracket_pair_colorization) return Decoration.none;
      const st = view.state;
      const tree = L.syntaxTree(st);
      const skip = (pos) => {
        const n = tree.resolveInner(pos, 1).name;
        return /String|Comment|Char|Regex|Template/i.test(n);
      };
      const b = new RangeSetBuilder();
      const { from: vf, to: vt } = view.viewport;
      let depth = 0;
      const before = st.doc.sliceString(Math.max(0, vf - 200000), vf);
      for (const ch of before) {
        if (ch === '(' || ch === '[' || ch === '{') depth++;
        else if (ch === ')' || ch === ']' || ch === '}') depth = Math.max(0, depth - 1);
      }
      const text = st.doc.sliceString(vf, vt);
      for (let i = 0; i < text.length; i++) {
        const ch = text[i];
        const open = ch === '(' || ch === '[' || ch === '{';
        const close = ch === ')' || ch === ']' || ch === '}';
        if (!open && !close) continue;
        const pos = vf + i;
        if (skip(pos)) continue;
        if (close) depth = Math.max(0, depth - 1);
        b.add(pos, pos + 1, rainbowMarks[depth % RAINBOW]);
        if (open) depth++;
      }
      return b.finish();
    }
  },
  { decorations: (v) => v.decorations },
);

function indentWidth(s, tab) {
  let w = 0;
  for (const ch of s) {
    if (ch === ' ') w++;
    else if (ch === '\t') w += tab;
    else break;
  }
  return w;
}

const indentFold = L.foldService.of((st, from) => {
  const line = st.doc.lineAt(from);
  if (!line.text.trim()) return null;
  const tab = st.tabSize;
  const base = indentWidth(line.text, tab);
  let last = line.number;
  for (let n = line.number + 1; n <= st.doc.lines; n++) {
    const tx = st.doc.line(n).text;
    if (!tx.trim()) continue;
    if (indentWidth(tx, tab) <= base) break;
    last = n;
  }
  if (last === line.number) return null;
  return { from: line.to, to: st.doc.line(last).to };
});

function toRegExp(src) {
  if (!src) return null;
  let flags = '';
  let s = src;
  if (s.startsWith('(?i)')) {
    flags = 'i';
    s = s.slice(4);
  }
  try {
    return new RegExp(s, flags);
  } catch {
    return null;
  }
}

function vscodeIndent(info) {
  const inc = toRegExp(info.config?.increase_indent);
  const dec = toRegExp(info.config?.decrease_indent);
  return L.indentService.of((cx, pos) => {
    const line = cx.lineAt(pos, -1);
    let prev = line.from > 0 ? cx.lineAt(line.from - 1, -1) : null;
    while (prev && !prev.text.trim() && prev.from > 0) prev = cx.lineAt(prev.from - 1, -1);
    if (!prev) return 0;
    let ind = indentWidth(prev.text, cx.state.tabSize);
    const unit = L.getIndentUnit(cx.state);
    if (inc ? inc.test(prev.text) : /[{[(:]\s*$/.test(prev.text)) ind += unit;
    const cur = cx.textAfterPos(pos);
    if (dec ? dec.test(cur) : /^\s*[}\])]/.test(cur)) ind -= unit;
    return Math.max(0, ind);
  });
}

function genericLanguage(info) {
  const bc = info.block_comment;
  const lcs = [...(info.line_comments || [])].sort((a, b) => b.length - a.length);
  const strs = info.strings || [];
  const ci = info.case_insensitive;
  const kw = new Set((info.keywords || []).map((k) => (ci ? k.toLowerCase() : k)));
  const ty = new Set((info.types || []).map((k) => (ci ? k.toLowerCase() : k)));
  return L.StreamLanguage.define({
    name: info.id,
    startState: () => ({ block: false, str: null }),
    copyState: (s) => ({ ...s }),
    token(stream, st) {
      if (st.block) {
        const i = stream.string.indexOf(bc[1], stream.pos);
        if (i < 0) stream.skipToEnd();
        else {
          stream.pos = i + bc[1].length;
          st.block = false;
        }
        return 'comment';
      }
      if (st.str) {
        const [, close, esc, multi] = st.str;
        while (!stream.eol()) {
          if (esc && stream.peek() === '\\') {
            stream.next();
            stream.next();
            continue;
          }
          if (stream.match(close)) {
            st.str = null;
            return 'string';
          }
          stream.next();
        }
        if (!multi && close.length < 2) st.str = null;
        return 'string';
      }
      if (stream.eatSpace()) return null;
      if (bc && stream.match(bc[0])) {
        st.block = true;
        return 'comment';
      }
      for (const c of lcs)
        if (stream.match(c)) {
          stream.skipToEnd();
          return 'comment';
        }
      for (const s of strs)
        if (stream.match(s[0])) {
          st.str = s;
          return 'string';
        }
      if (stream.match(/^(0x[\da-f_]+|\d[\d_]*(\.\d+)?([eE][+-]?\d+)?)\w*/i)) return 'number';
      const m = stream.match(/^[A-Za-z_$@][\w$]*[!?]?/);
      if (m) {
        const w = ci ? m[0].toLowerCase() : m[0];
        if (kw.has(w)) return 'keyword';
        if (ty.has(w)) return 'typeName';
        if (stream.match(/^\s*\(/, false)) return 'variableName.function';
        if (/^[A-Z][a-z]/.test(m[0])) return 'typeName';
        return 'variableName';
      }
      if (stream.match(/^[{}()[\]]/)) return 'bracket';
      if (stream.match(/^[-+*/%=<>!&|^~?:]+/)) return 'operator';
      stream.next();
      return null;
    },
    languageData: {},
  });
}

function languageData(info) {
  const c = info.config || {};
  const data = {};
  const commentTokens = {};
  if (c.line_comment) commentTokens.line = c.line_comment;
  if (c.block_comment) commentTokens.block = { open: c.block_comment[0], close: c.block_comment[1] };
  if (Object.keys(commentTokens).length) data.commentTokens = commentTokens;
  const brackets = (c.auto_closing || []).map((p) => p.open).filter((o) => o.length === 1);
  if (brackets.length) data.closeBrackets = { brackets };
  return EditorState.languageData.of(() => [data]);
}

const langCache = new Map();
export function languageFor(info) {
  if (!info) return Promise.resolve([]);
  if (langCache.has(info.id)) return langCache.get(info.id);
  const p = (async () => {
    const loader = CM.LANGS[info.id];
    let lang = null;
    if (loader) {
      try {
        lang = await loader();
      } catch (e) {
        lang = null;
      }
    }
    if (!lang) return [genericLanguage(info), languageData(info), indentFold, vscodeIndent(info)];
    if (lang instanceof L.StreamLanguage) return [lang, languageData(info), indentFold];
    return [lang, languageData(info)];
  })();
  langCache.set(info.id, p);
  return p;
}

let layer = null;
function tooltipLayer() {
  if (!layer) {
    layer = el('div', { id: 'cm-tooltips' });
    document.body.append(layer);
  }
  return layer;
}

const langComp = new Compartment();
const optionsComp = new Compartment();
const readOnlyComp = new Compartment();

function minimapExt() {
  return CM.showMinimap.compute(['doc'], () => ({ create: () => ({ dom: el('div') }), displayText: 'blocks', showOverlay: 'mouse-over' }));
}

function tabSizeFor(info) {
  const s = settings();
  const l = s.languages?.[info?.id] || {};
  return l.tab_size || s.editor.tab_size || 4;
}

function insertSpacesFor(info) {
  const s = settings();
  const l = s.languages?.[info?.id] || {};
  return l.insert_spaces ?? s.editor.insert_spaces ?? true;
}

function optionExtensions(doc) {
  const e = settings().editor;
  const ec = doc?.editorconfig || {};
  const tab = Number(ec.indent_size) > 0 ? Number(ec.indent_size) : Number(ec.tab_width) > 0 ? Number(ec.tab_width) : tabSizeFor(doc?.info);
  const spaces = ec.indent_style ? ec.indent_style === 'space' : insertSpacesFor(doc?.info);
  const ext = [
    EditorState.tabSize.of(Number(ec.tab_width) > 0 ? Number(ec.tab_width) : tab),
    L.indentUnit.of(spaces ? ' '.repeat(tab) : '\t'),
    A.autocompletion({ override: [completionSource], activateOnTyping: e.suggest_on_type, maxRenderedOptions: 80, icons: true, closeOnBlur: true }),
  ];
  if (e.line_numbers) ext.push(lineNumbers());
  if (e.word_wrap) ext.push(EditorView.lineWrapping);
  if (e.auto_close_pairs) ext.push(A.closeBrackets());
  if (e.auto_indent) ext.push(L.indentOnInput());
  if (e.render_whitespace === 'all') ext.push(highlightWhitespace());
  if (e.render_whitespace === 'trailing' || e.render_whitespace === 'all') ext.push(highlightTrailingWhitespace());
  if (e.minimap) ext.push(minimapExt());
  if (e.indent_guides !== false) ext.push(CM.indentationMarkers({ thickness: 1, colors: { light: '#0000001f', dark: '#ffffff1a', activeLight: '#00000055', activeDark: '#ffffff44' } }));
  if (e.git_gutter !== false) ext.push(gitGutter);
  ext.push(EditorView.editorAttributes.of({ class: 'cursor-' + (e.cursor_style || 'line') }));
  return ext;
}

const keys = [
  ...A.closeBracketsKeymap,
  { key: 'Mod-h', run: S.openSearchPanel },
  { key: 'Alt-ArrowUp', run: C.moveLineUp },
  { key: 'Alt-ArrowDown', run: C.moveLineDown },
  { key: 'Shift-Alt-ArrowUp', run: C.copyLineUp },
  { key: 'Shift-Alt-ArrowDown', run: C.copyLineDown },
  { key: 'Mod-Shift-k', run: C.deleteLine },
  { key: 'Mod-Enter', run: C.insertBlankLine },
  { key: 'Mod-Shift-l', run: S.selectSelectionMatches },
  { key: 'Mod-Shift-\\', run: C.cursorMatchingBracket },
  ...C.defaultKeymap,
  ...S.searchKeymap,
  ...C.historyKeymap,
  ...L.foldKeymap,
  ...A.completionKeymap,
  ...lintKeymap,
  C.indentWithTab,
];

export function createState(doc, text, extra = []) {
  return EditorState.create({ doc: text, extensions: fileExtensions(doc, extra) });
}

function fileExtensions(doc, extra = []) {
  return [
      docFacet.of(doc),
      highlightActiveLineGutter(),
      highlightSpecialChars(),
      C.history(),
      bpGutter,
      L.foldGutter({ markerDOM: (open) => el('span', { class: 'cx-fold ' + (open ? 'open' : 'closed') }, open ? '⌄' : '›') }),
      drawSelection(),
      dropCursor(),
      EditorState.allowMultipleSelections.of(true),
      EditorView.clickAddsSelectionRange.of((e) => e.altKey),
      L.syntaxHighlighting(highlightStyle()),
      L.bracketMatching(),
      rectangularSelection({ eventFilter: (e) => e.altKey && e.shiftKey }),
      crosshairCursor({ key: 'Alt' }),
      highlightActiveLine(),
      S.highlightSelectionMatches(),
      S.search({ top: true }),
      lintGutter(),
      hoverExt,
      ctrlLinkPlugin,
      bpField,
      execField,
      inlineValuesField,
      gitField,
      gitPlugin,
      blamePlugin,
      conflictField,
      stickyPlugin,
      rainbowPlugin,
      Prec.highest(keymap.of(hooks.editorKeys ? hooks.editorKeys() : [])),
      keymap.of(keys),
      langComp.of(doc?.langExt || []),
      optionsComp.of(optionExtensions(doc)),
      readOnlyComp.of([]),
      modeComp.of(modeExt),
      baseTheme,
      syncExt,
      selectionExt,
      tooltips({ parent: tooltipLayer() }),
      ...(hooks.docExtensions?.(doc) || []),
      ...extra,
  ];
}

function initialEffects(doc, st) {
  return [setBreakpointsEffect.of((s) => bpRangeSet(s, doc.path)), ...(doc.headText != null ? [setGitBase.of(doc.headText)] : [])];
}

export async function loadLanguage(doc) {
  const ext = await languageFor(doc.info);
  doc.langExt = ext;
  forEachTab(doc, (tb) => applyToTab(tb, { effects: langComp.reconfigure(ext) }));
}

export function stateForTab(doc, extra = []) {
  const src = doc.state;
  const text = src ? src.doc : doc.saved;
  let st = createState(doc, text, extra);
  st = st.update({ effects: initialEffects(doc, st) }).state;
  const diags = collectDiagnostics(doc, st);
  st = st.update(setDiagnostics(st, diags)).state;
  return st;
}

const modeComp = new Compartment();
let modeExt = [];
let modeName = 'default';

async function keyModeExtension(mode) {
  if (mode === 'vim') {
    const m = await CM.MODES.vim();
    const Vim = m.Vim;
    if (!Vim.__cascadeIde) {
      Vim.__cascadeIde = true;
      Vim.defineEx('write', 'w', () => hooks.runCommandBase?.('file.save'));
      Vim.defineEx('wall', 'wa', () => hooks.runCommandBase?.('file.saveAll'));
      Vim.defineEx('quit', 'q', () => hooks.runCommandBase?.('file.close'));
      Vim.defineEx('wq', 'wq', async () => (await hooks.runCommandBase?.('file.save'), hooks.runCommandBase?.('file.close')));
      Vim.defineEx('xit', 'x', async () => (await hooks.runCommandBase?.('file.save'), hooks.runCommandBase?.('file.close')));
      Vim.defineEx('edit', 'e', () => hooks.runCommandBase?.('workspace.goToFile'));
      Vim.defineEx('vsplit', 'vs', () => hooks.runCommandBase?.('editor.splitRight'));
      Vim.defineEx('nohlsearch', 'noh', () => {});
      Vim.defineEx('format', 'fmt', () => hooks.runCommandBase?.('editor.format'));
      Vim.map('gd', ':cascade-idedef<CR>', 'normal');
      Vim.defineEx('cascade-idedef', 'cascade-idedef', () => hooks.runCommandBase?.('editor.goToDefinition'));
      Vim.map('gr', ':cascade-iderefs<CR>', 'normal');
      Vim.defineEx('cascade-iderefs', 'cascade-iderefs', () => hooks.runCommandBase?.('editor.findUsages'));
    }
    return Prec.highest(m.vim({ status: true }));
  }
  if (mode === 'emacs') return Prec.highest((await CM.MODES.emacs()).emacs());
  return [];
}

export async function applyKeyMode(mode) {
  mode = mode || 'default';
  if (mode === modeName) return;
  try {
    modeExt = await keyModeExtension(mode);
  } catch (e) {
    toast(`Could not load ${mode} mode: ${e}`, true);
    modeExt = [];
    mode = 'default';
  }
  modeName = mode;
  state.keyMode = mode;
  for (const doc of state.docs.values()) forEachTab(doc, (tb) => applyToTab(tb, { effects: modeComp.reconfigure(modeExt) }));
}

export function reconfigureDoc(doc) {
  forEachTab(doc, (tb) => applyToTab(tb, { effects: optionsComp.reconfigure(optionExtensions(doc)) }));
}

export function reconfigureAll() {
  for (const doc of state.docs.values()) forEachTab(doc, (tb) => applyToTab(tb, { effects: optionsComp.reconfigure(optionExtensions(doc)) }));
  applyKeyMode(settings().editor.key_mode);
}

export function setReadOnly(tab, ro) {
  applyToTab(tab, { effects: readOnlyComp.reconfigure(ro ? [EditorState.readOnly.of(true)] : []) });
}

function collectDiagnostics(doc, st) {
  const out = [];
  const add = (list, source) => {
    for (const p of list) {
      const line = Math.min(Math.max(1, p.line || 1), st.doc.lines);
      const l = st.doc.line(line);
      const from = Math.min(l.to, l.from + Math.max(0, (p.column || p.col || 1) - 1));
      let to = from;
      const word = st.wordAt(from);
      if (word && word.from === from) to = word.to;
      else to = Math.min(l.to, from + 1);
      if (to === from && l.to > l.from) {
        to = l.to;
      }
      if (p.length) to = Math.min(p.severity === 'hint' ? l.to : st.doc.length, from + p.length);
      const sev = p.severity === 'error' ? 'error' : p.severity === 'warning' ? 'warning' : p.severity === 'hint' ? 'hint' : 'info';
      const actions = p.fix ? [{ name: p.fix.title, apply: (view) => view.dispatch({ changes: { from: p.fix.start, to: p.fix.end, insert: p.fix.text } }) }] : undefined;
      out.push({ from, to, severity: sev, message: p.message, source: p.code || source, actions, ...(sev === 'hint' ? { markClass: 'cm-unused' } : {}) });
    }
  };
  add(doc.diag.live, 'Cascade IDE');
  add(doc.diag.build, 'build');
  add(doc.diag.ext, 'extension');
  add(doc.diag.inj || [], 'sql');
  return out;
}

export function pushDiagnostics(doc) {
  forEachTab(doc, (tb) => {
    const st = tabState(tb);
    if (st) applyToTab(tb, setDiagnostics(st, collectDiagnostics(doc, st)));
  });
}

export function setDocExec(doc, line) {
  forEachTab(doc, (tb) => applyToTab(tb, { effects: setExecLine.of(line) }));
}

export function setDocInlineValues(doc, items) {
  forEachTab(doc, (tb) => applyToTab(tb, { effects: setInlineValues.of(items) }));
}

export function setDocGitBase(doc, text) {
  doc.headText = text;
  forEachTab(doc, (tb) => applyToTab(tb, { effects: setGitBase.of(text) }));
}

export function refreshDocBlame(doc) {
  forEachTab(doc, (tb) => tb.view && tb.view.dispatch({ effects: refreshBlame.of(null) }));
}

export function newView(parent) {
  return new EditorView({ parent, state: EditorState.create({ doc: '' }) });
}

export function mergeView(parent, original, doc, tab) {
  const aExt = [EditorState.readOnly.of(true), EditorView.editable.of(false), L.syntaxHighlighting(highlightStyle()), lineNumbers(), baseTheme, doc?.langExt || []];
  const mv = new CM.MergeView({
    a: { doc: original, extensions: aExt },
    b: { doc: doc.text(), extensions: fileExtensions(doc) },
    parent,
    highlightChanges: true,
    gutter: true,
    collapseUnchanged: { margin: 3, minSize: 6 },
  });
  mv.b.dispatch({ effects: initialEffects(doc, mv.b.state) });
  mv.b.dispatch(setDiagnostics(mv.b.state, collectDiagnostics(doc, mv.b.state)));
  bindView(mv.b, tab);
  return mv;
}

export function readonlyView(parent, text, langId) {
  const view = new EditorView({ parent, state: EditorState.create({ doc: text, extensions: [EditorState.readOnly.of(true), EditorView.editable.of(false), L.syntaxHighlighting(highlightStyle()), lineNumbers(), L.foldGutter(), L.codeFolding(), highlightSpecialChars(), S.search({ top: true }), keymap.of([...S.searchKeymap, ...L.foldKeymap]), EditorView.lineWrapping, baseTheme] }) });
  const info = langId && state.languages.find((l) => l.id === langId);
  if (info) languageFor(info).then((l) => view.dispatch({ effects: StateEffect.appendConfig.of(l) }));
  return view;
}

export function simpleMergeView(parent, a, b, info) {
  const ext = [EditorState.readOnly.of(true), EditorView.editable.of(false), L.syntaxHighlighting(highlightStyle()), lineNumbers(), baseTheme];
  const mv = new CM.MergeView({ a: { doc: a, extensions: ext }, b: { doc: b, extensions: ext }, parent, highlightChanges: true, gutter: true });
  if (info) languageFor(info).then((l) => {
    for (const v of [mv.a, mv.b]) v.dispatch({ effects: StateEffect.appendConfig.of(l) });
  });
  return mv;
}

export const EDITOR_COMMANDS = [
  ['cm:undo', 'Undo', C.undo],
  ['cm:redo', 'Redo', C.redo],
  ['cm:selectAll', 'Select All', C.selectAll],
  ['cm:copyLineDown', 'Copy Line Down', C.copyLineDown],
  ['cm:copyLineUp', 'Copy Line Up', C.copyLineUp],
  ['cm:moveLineDown', 'Move Line Down', C.moveLineDown],
  ['cm:moveLineUp', 'Move Line Up', C.moveLineUp],
  ['cm:deleteLine', 'Delete Line', C.deleteLine],
  ['cm:insertBlankLine', 'Insert Line Below', C.insertBlankLine],
  ['cm:selectLine', 'Expand Selection to Line', C.selectLine],
  ['cm:selectParentSyntax', 'Expand Selection to Parent Syntax', C.selectParentSyntax],
  ['cm:selectNextOccurrence', 'Add Selection to Next Find Match', S.selectNextOccurrence],
  ['cm:selectSelectionMatches', 'Select All Occurrences of Find Match', S.selectSelectionMatches],
  ['cm:cursorMatchingBracket', 'Go to Bracket', C.cursorMatchingBracket],
  ['cm:indentMore', 'Indent Line', C.indentMore],
  ['cm:indentLess', 'Outdent Line', C.indentLess],
  ['cm:indentSelection', 'Reindent Lines', C.indentSelection],
  ['cm:toggleComment', 'Toggle Line Comment', C.toggleComment],
  ['cm:toggleBlockComment', 'Toggle Block Comment', C.toggleBlockComment],
  ['cm:foldCode', 'Fold', L.foldCode],
  ['cm:unfoldCode', 'Unfold', L.unfoldCode],
  ['cm:foldAll', 'Fold All', L.foldAll],
  ['cm:unfoldAll', 'Unfold All', L.unfoldAll],
  ['cm:openSearchPanel', 'Find / Replace', S.openSearchPanel],
  ['cm:gotoLine', 'Go to Line (inline)', S.gotoLine],
  ['cm:transposeChars', 'Transpose Letters', C.transposeChars],
  ['cm:simplifySelection', 'Remove Secondary Cursors', C.simplifySelection],
  ['cm:startCompletion', 'Trigger Suggest', A.startCompletion],
  ['cm:nextDiagnostic', 'Go to Next Problem', CM.lint.nextDiagnostic],
  ['cm:openLintPanel', 'Show Problems in File', CM.lint.openLintPanel],
];

export function runEditorCommand(view, id) {
  const c = EDITOR_COMMANDS.find((x) => x[0] === id);
  if (!c || !view) return false;
  view.focus();
  return c[2](view);
}

export function lineCol(view) {
  const pos = view.state.selection.main.head;
  const line = view.state.doc.lineAt(pos);
  const col = pos - line.from + 1;
  const sel = view.state.selection;
  return { line: line.number, col, cursors: sel.ranges.length, selected: sel.ranges.reduce((n, r) => n + r.to - r.from, 0) };
}

export function sqlEditor(parent, text, { complete, onRun, onRunAll, onChange } = {}) {
  const source = async (ctx) => {
    if (!complete) return null;
    const word = ctx.matchBefore(/[\w$."`]*/);
    if (!ctx.explicit && (!word || word.from === word.to) && !/[.\s]$/.test(ctx.state.sliceDoc(Math.max(0, ctx.pos - 1), ctx.pos))) return null;
    const r = await complete(ctx.state.doc.toString(), ctx.pos).catch(() => null);
    if (!r?.items?.length) return null;
    return { from: r.start, options: r.items.map((i) => ({ label: i.label, type: { table: 'class', view: 'class', column: 'property', keyword: 'keyword', function: 'function', schema: 'namespace' }[i.kind] || 'text', detail: i.detail || undefined, apply: i.insert || i.label })), validFor: /^[\w$]*$/ };
  };
  const runKeys = keymap.of([
    { key: 'Mod-Enter', run: (v) => (onRun?.(v), true) },
    { key: 'Shift-Mod-Enter', run: (v) => (onRunAll?.(v), true) },
  ]);
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: text,
      extensions: [Prec.highest(runKeys), lineNumbers(), highlightActiveLineGutter(), highlightSpecialChars(), C.history(), drawSelection(), EditorState.allowMultipleSelections.of(true), L.indentOnInput(), L.syntaxHighlighting(highlightStyle()), L.bracketMatching(), A.closeBrackets(), A.autocompletion({ override: [source], icons: true }), rectangularSelection(), highlightActiveLine(), S.highlightSelectionMatches(), keymap.of([...A.closeBracketsKeymap, ...C.defaultKeymap, ...S.searchKeymap, ...C.historyKeymap, ...A.completionKeymap, C.indentWithTab]), baseTheme, EditorView.updateListener.of((u) => u.docChanged && onChange?.(u.view))],
    }),
  });
  const info = state.languages.find((l) => l.id === 'sql');
  if (info) languageFor(info).then((l) => view.dispatch({ effects: StateEffect.appendConfig.of(l) }));
  return view;
}
