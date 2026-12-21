// Cascade editor, language half: stream languages (a tokenizer per line, carrying a state between lines), highlight
// tags and styles, a token tree the IDE can ask what kind of text is at a position, highlighting code outside an
// editor (hover cards), indentation and folding. It replaces the parser-based language layer of CodeMirror with the
// tokenizers the IDE already builds from the Rust language engine's keyword and comment lists.

import { Facet, StateField, StateEffect, RangeSetBuilder, EditorState } from './state.js';
import { EditorView, Decoration, ViewPlugin, GutterMarker, WidgetType } from './view.js';
import { gutter, bracketMatching, indentUnit as indentUnitFacet } from './commands.js';

// ---------------------------------------------------------------- tags
// Highlight tags. Modifier functions (function, definition, special, standard, constant) make derived tags that
// fall back to their base when a style has no rule for them.
class Tag { constructor(name, base = null) { this.name = name; this.base = base; this.derived = new Map(); } }
const names = ['keyword', 'controlKeyword', 'moduleKeyword', 'operatorKeyword', 'definitionKeyword', 'modifier', 'self', 'string', 'character', 'regexp', 'docString', 'escape', 'comment', 'lineComment', 'blockComment', 'docComment', 'number', 'integer', 'float', 'bool', 'null', 'atom', 'unit', 'typeName', 'className', 'namespace', 'typeOperator', 'macroName', 'labelName', 'propertyName', 'variableName', 'tagName', 'angleBracket', 'attributeName', 'operator', 'derefOperator', 'arithmeticOperator', 'logicOperator', 'bitwiseOperator', 'compareOperator', 'updateOperator', 'meta', 'annotation', 'processingInstruction', 'heading', 'emphasis', 'strong', 'strikethrough', 'link', 'url', 'invalid', 'inserted', 'deleted', 'changed', 'bracket', 'punctuation', 'content', 'name', 'literal', 'separator', 'brace', 'paren', 'squareBracket', 'quote', 'list', 'monospace'];
export const tags = {};
for (const n of names) tags[n] = new Tag(n);
const modifier = kind => tag => { if (!tag.derived.has(kind)) tag.derived.set(kind, new Tag(kind + '(' + tag.name + ')', tag)); return tag.derived.get(kind); };
Object.assign(tags, { function: modifier('function'), definition: modifier('definition'), special: modifier('special'), standard: modifier('standard'), constant: modifier('constant'), local: modifier('local') });

// Token names from stream languages ("keyword", "variableName.function", "string") to tags.
function tagOf(token) {
  if (!token) return null;
  const [base, ...mods] = token.split(/[ .]/);
  let tag = tags[base] || tags[{ def: 'definitionKeyword', variable: 'variableName', 'variable-2': 'variableName', type: 'typeName', builtin: 'standard', property: 'propertyName', attribute: 'attributeName', qualifier: 'meta', tag: 'tagName', header: 'heading', hr: 'meta', quote: 'quote', link: 'link', error: 'invalid' }[base]] || null;
  if (!tag && base === 'builtin') tag = tags.standard(tags.variableName);
  if (!tag) return null;
  for (const m of mods) if (tags[m] && typeof tags[m] === 'function') tag = tags[m](tag);
  return tag;
}

export class HighlightStyle {
  constructor(specs) {
    this.rules = new Map();
    this.css = [];
    specs.forEach((spec, i) => {
      const cls = 'ͼh' + (HighlightStyle.count++) + '-' + i;
      const props = Object.entries(spec).filter(([k]) => k !== 'tag').map(([k, v]) => `${k.replace(/[A-Z]/g, m => '-' + m.toLowerCase())}:${v}`).join(';');
      this.css.push(`.${cls}{${props}}`);
      for (const tag of [].concat(spec.tag)) this.rules.set(tag, cls);
    });
    this.module = null;
  }
  static count = 0;
  static define(specs) { return new HighlightStyle(specs); }
  // The class for a tag, walking from a derived tag to its base until a rule matches.
  style(tag) { for (let t = tag; t; t = t.base) if (this.rules.has(t)) return this.rules.get(t); return null; }
  mount() { if (this.module || typeof document === 'undefined') return; this.module = document.createElement('style'); this.module.textContent = this.css.join('\n'); document.head.append(this.module); }
}
const highlighterFacet = Facet.define({ combine: v => v });

// ---------------------------------------------------------------- stream languages
export class StringStream {
  constructor(string, tabSize = 4, indentUnit = 4) { this.string = string; this.pos = 0; this.start = 0; this.tabSize = tabSize; this.indentUnit = indentUnit; this.lineStart = 0; }
  eol() { return this.pos >= this.string.length; }
  sol() { return this.pos === this.lineStart; }
  peek() { return this.string.charAt(this.pos) || undefined; }
  next() { if (this.pos < this.string.length) return this.string.charAt(this.pos++); }
  eat(match) { const ch = this.string.charAt(this.pos); const ok = typeof match === 'string' ? ch === match : ch && (match instanceof RegExp ? match.test(ch) : match(ch)); if (ok) { this.pos++; return ch; } }
  eatWhile(match) { const start = this.pos; while (this.eat(match)); return this.pos > start; }
  eatSpace() { const start = this.pos; while (/[\s ]/.test(this.string.charAt(this.pos))) this.pos++; return this.pos > start; }
  skipToEnd() { this.pos = this.string.length; }
  skipTo(ch) { const at = this.string.indexOf(ch, this.pos); if (at > -1) { this.pos = at; return true; } }
  backUp(n) { this.pos -= n; }
  column() { return countCol(this.string, this.start, this.tabSize); }
  indentation() { return countCol(this.string, this.string.search(/\S|$/), this.tabSize); }
  match(pattern, consume = true, caseInsensitive = false) {
    if (typeof pattern === 'string') {
      const cased = s => (caseInsensitive ? s.toLowerCase() : s);
      const sub = this.string.substr(this.pos, pattern.length);
      if (cased(sub) === cased(pattern)) { if (consume !== false) this.pos += pattern.length; return true; }
      return null;
    }
    const m = this.string.slice(this.pos).match(pattern);
    if (m && m.index > 0) return null;
    if (m && consume !== false) this.pos += m[0].length;
    return m;
  }
  current() { return this.string.slice(this.start, this.pos); }
}
function countCol(s, end, tab) { let n = 0; for (let i = 0; i < end; i++) n = s[i] === '\t' ? n + tab - (n % tab) : n + 1; return n; }

export const language = Facet.define({ combine: v => v[0] || null });

// Token ranges for a document, as a small tree: resolveInner(pos) tells the kind of token around a position.
class TokenTree {
  constructor(tokens, length) { this.tokens = tokens; this.length = length; }
  static empty = new TokenTree([], 0);
  resolveInner(pos, side = 0) {
    const t = this.tokens.find(k => (side > 0 ? k.from <= pos && k.to > pos : side < 0 ? k.from < pos && k.to >= pos : k.from <= pos && k.to >= pos));
    const top = { name: 'Document', from: 0, to: this.length, parent: null, type: { name: 'Document' } };
    if (!t) return top;
    return { name: t.name, from: t.from, to: t.to, parent: top, type: { name: t.name, is: n => n === t.name } };
  }
  resolve(pos, side) { return this.resolveInner(pos, side); }
  iterate({ from = 0, to = this.length, enter }) { for (const t of this.tokens) if (t.to >= from && t.from <= to) if (enter({ name: t.name, from: t.from, to: t.to, type: { name: t.name } }) === false) continue; }
  cursor() { return { node: this.resolveInner(0) }; }
  get topNode() { return { name: 'Document', from: 0, to: this.length }; }
}
const NODE_NAMES = { comment: 'Comment', string: 'String', number: 'Number', keyword: 'Keyword', typeName: 'TypeName', variableName: 'VariableName', operator: 'Operator', bracket: 'Bracket', regexp: 'RegExp', meta: 'Meta' };

export class StreamLanguage {
  constructor(spec) {
    this.spec = spec;
    this.name = spec.name || 'stream';
    this.data = Facet.define();
    this.extension = [language.of(this), languageDataFor(spec), syntaxField(this)];
    this.parser = { parse: text => this.tokenize(text) };
  }
  static define(spec) { return new StreamLanguage(spec); }
  startState(tab = 4) { return this.spec.startState ? this.spec.startState(tab) : {}; }
  copy(state) { return this.spec.copyState ? this.spec.copyState(state) : (state && typeof state === 'object' ? (Array.isArray(state) ? state.slice() : { ...state }) : state); }
  // Tokens of one line, and the state the next line starts with.
  line(text, state, tab = 4) {
    const s = this.copy(state), stream = new StringStream(text, tab), out = [];
    if (!text.length && this.spec.blankLine) this.spec.blankLine(s, tab);
    let guard = 0;
    while (!stream.eol() && guard++ < 10000) {
      stream.start = stream.pos;
      const type = this.spec.token(stream, s);
      if (stream.pos === stream.start) stream.pos++;
      if (type) out.push({ from: stream.start, to: stream.pos, type });
    }
    return { tokens: out, state: s };
  }
  tokenize(text) {
    let state = this.startState();
    const tokens = [];
    let at = 0;
    for (const lineText of text.split('\n')) {
      const r = this.line(lineText, state);
      for (const t of r.tokens) tokens.push({ from: at + t.from, to: at + t.to, type: t.type, name: NODE_NAMES[t.type.split(/[ .]/)[0]] || t.type });
      state = r.state; at += lineText.length + 1;
    }
    return new TokenTree(tokens, text.length);
  }
  isActiveAt() { return true; }
}
function languageDataFor(spec) { return spec.languageData ? EditorState.languageData.of(() => [spec.languageData]) : []; }

// Per-line start states and tokens, extended lazily: lines before the viewport are tokenized once, then cached.
const treeEffect = StateEffect.define();
function syntaxField(lang) {
  return StateField.define({
    create: () => ({ lang, states: [], tokens: [], tree: null }),
    update(v, tr) {
      if (!tr.docChanged) return v;
      let first = Infinity;
      tr.changes.iterChanges(fromA => { first = Math.min(first, tr.startState.doc.lineAt(fromA).number); });
      return { lang, states: v.states.slice(0, first - 1), tokens: v.tokens.slice(0, first - 1), tree: null };
    },
  });
}
function syntaxInfo(state) {
  const lang = state.facet(language);
  if (!lang) return null;
  for (const v of state.values.values()) if (v && v.lang === lang && Array.isArray(v.states)) return v;
  return null;
}
function ensureLines(state, upTo) {
  const info = syntaxInfo(state);
  if (!info) return null;
  const doc = state.doc, tab = state.tabSize;
  for (let n = info.states.length + 1; n <= Math.min(upTo, doc.lines); n++) {
    const prev = n > 1 ? info.states[n - 2] : info.lang.startState(tab);
    const r = info.lang.line(doc.line(n).text, prev, tab);
    info.states[n - 1] = r.state;
    info.tokens[n - 1] = r.tokens;
  }
  return info;
}
// The token tree of the whole document (built on demand and cached until the document changes).
export function syntaxTree(state) {
  const info = syntaxInfo(state);
  if (!info) return TokenTree.empty;
  if (info.tree) return info.tree;
  ensureLines(state, state.doc.lines);
  const tokens = [];
  for (let n = 1; n <= state.doc.lines; n++) { const from = state.doc.line(n).from; for (const t of info.tokens[n - 1] || []) tokens.push({ from: from + t.from, to: from + t.to, type: t.type, name: NODE_NAMES[t.type.split(/[ .]/)[0]] || t.type }); }
  info.tree = new TokenTree(tokens, state.doc.length);
  return info.tree;
}
export const ensureSyntaxTree = (state) => syntaxTree(state);
export const syntaxTreeAvailable = () => true;

export function syntaxHighlighting(style) {
  style.mount();
  return [highlighterFacet.of(style), ViewPlugin.fromClass(class {
    // Built when the view asks for decorations, keyed by the document and the viewport, so it is always current for
    // the lines being drawn however the view got there.
    constructor(view) { this.view = view; this.key = null; this.set = Decoration.none; }
    current() {
      const view = this.view, key = [view.state.doc, view.viewport.from, view.viewport.to, view.state.facet(language)];
      if (this.key && this.key.every((k, i) => k === key[i])) return this.set;
      this.key = key;
      const doc = view.state.doc, first = doc.lineAt(view.viewport.from).number, last = doc.lineAt(view.viewport.to).number;
      const info = ensureLines(view.state, last);
      if (!info) return (this.set = Decoration.none);
      const b = new RangeSetBuilder();
      for (let n = first; n <= last; n++) {
        const from = doc.line(n).from;
        for (const t of info.tokens[n - 1] || []) { const cls = style.style(tagOf(t.type)); if (cls) b.add(from + t.from, from + t.to, markFor(cls)); }
      }
      return (this.set = b.finish());
    }
  }, { decorations: v => v.current() })];
}
const markCache = new Map();
function markFor(cls) { if (!markCache.has(cls)) markCache.set(cls, Decoration.mark({ class: cls })); return markCache.get(cls); }

// Highlights a piece of code with a tree from a language's parser, calling `put` for each piece of text.
export function highlightCode(code, tree, style, put, newline) {
  let pos = 0;
  const flush = (to, cls) => { const part = code.slice(pos, to); const lines = part.split('\n'); lines.forEach((l, i) => { if (i) newline(); if (l) put(l, cls); }); pos = to; };
  for (const t of tree.tokens || []) { if (t.from > pos) flush(t.from, ''); flush(t.to, style.style(tagOf(t.type)) || ''); }
  if (pos < code.length) flush(code.length, '');
}

// ---------------------------------------------------------------- indentation
export const indentUnit = indentUnitFacet;
export function getIndentUnit(state) { const u = state.facet(indentUnit); return u.charCodeAt(0) === 9 ? state.tabSize * u.length : u.length; }
export const indentService = Facet.define({ combine: v => v.flat() });
export function getIndentation(context, pos) {
  const state = context.state || context;
  for (const f of state.facet(indentService)) { const r = f(context, pos); if (r !== undefined && r !== null) return r; }
  return null;
}
// Re-indents a line when typing closes a block ("}" or "end" alone on the line), like an editor that knows the
// language's block structure.
export function indentOnInput() {
  return EditorView.inputHandler.of((view, from, to, text) => {
    if (!/^[}\])]$/.test(text) || view.state.selection.ranges.length > 1) return false;
    const line = view.state.doc.lineAt(from);
    if (line.text.slice(0, from - line.from).trim()) return false;
    const unit = view.state.facet(indentUnit), cur = /^\s*/.exec(line.text)[0];
    const indent = cur.endsWith(unit) ? cur.slice(0, cur.length - unit.length) : cur;
    view.dispatch({ changes: [{ from: line.from, to: from, insert: indent }, { from: to, to, insert: text }].filter(c => c.from !== c.to || c.insert), selection: { anchor: line.from + indent.length + 1 }, userEvent: 'input.type' });
    return true;
  });
}

// ---------------------------------------------------------------- folding
export const foldService = Facet.define({ combine: v => v.flat() });
const foldEffect = StateEffect.define(), unfoldEffect = StateEffect.define();
class FoldWidget extends WidgetType { toDOM(view) { const s = document.createElement('span'); s.className = 'cm-foldPlaceholder'; s.textContent = '…'; s.title = 'Unfold'; s.onmousedown = e => { e.preventDefault(); e.stopPropagation(); const pos = view.posAtDOM(s); view.dispatch({ effects: unfoldEffect.of({ from: pos, to: pos }) }); }; return s; } }
const foldWidget = Decoration.replace({ widget: new FoldWidget() });
export const foldState = StateField.define({
  create: () => Decoration.none,
  update(folds, tr) {
    folds = folds.map(tr.changes);
    for (const e of tr.effects) {
      if (e.is(foldEffect)) folds = folds.update({ add: [foldWidget.range(e.value.from, e.value.to)] });
      if (e.is(unfoldEffect)) folds = folds.update({ filter: (from, to) => to < e.value.from || from > e.value.to });
    }
    return folds;
  },
  provide: f => EditorView.decorations.from(f),
});
export function foldable(state, from, to) { for (const f of state.facet(foldService)) { const r = f(state, from, to); if (r) return r; } return null; }
export function codeFolding() { return [foldState]; }
function foldAt(view, line) { const r = foldable(view.state, line.from, line.to); if (!r) return false; view.dispatch({ effects: (view.state.field(foldState, false) ? [] : [StateEffect.appendConfig.of(codeFolding())]).concat(foldEffect.of(r)) }); return true; }
export const foldCode = view => foldAt(view, view.state.doc.lineAt(view.state.selection.main.head));
export const unfoldCode = view => { const line = view.state.doc.lineAt(view.state.selection.main.head); view.dispatch({ effects: unfoldEffect.of({ from: line.from, to: line.to }) }); return true; };
export const foldAll = view => { const effects = []; for (let n = 1; n <= view.state.doc.lines; n++) { const l = view.state.doc.line(n), r = foldable(view.state, l.from, l.to); if (r) { effects.push(foldEffect.of(r)); n = view.state.doc.lineAt(r.to).number; } } if (!view.state.field(foldState, false)) effects.unshift(StateEffect.appendConfig.of(codeFolding())); view.dispatch({ effects }); return true; };
export const unfoldAll = view => { view.dispatch({ effects: unfoldEffect.of({ from: 0, to: view.state.doc.length }) }); return true; };
export const toggleFold = view => { const line = view.state.doc.lineAt(view.state.selection.main.head); let folded = false; (view.state.field(foldState, false) || Decoration.none).between(line.from, line.to, () => { folded = true; }); return folded ? unfoldCode(view) : foldCode(view); };
export const foldKeymap = [
  { key: 'Ctrl-Shift-[', mac: 'Cmd-Alt-[', run: foldCode },
  { key: 'Ctrl-Shift-]', mac: 'Cmd-Alt-]', run: unfoldCode },
  { key: 'Ctrl-Alt-[', run: foldAll },
  { key: 'Ctrl-Alt-]', run: unfoldAll },
];
class FoldMarker extends GutterMarker { constructor(open) { super(); this.open = open; } toDOM() { const s = document.createElement('span'); s.textContent = this.open ? '⌄' : '›'; s.className = 'cm-foldMarker'; return s; } }
const openMarker = new FoldMarker(true), closedMarker = new FoldMarker(false);
export function foldGutter(_config = {}) {
  return [codeFolding(), gutter({
    class: 'cm-foldGutter',
    lineMarker(view, block) {
      let folded = false;
      (view.state.field(foldState, false) || Decoration.none).between(block.from, block.to, (from) => { if (from >= block.from && from <= block.to) folded = true; });
      if (folded) return closedMarker;
      return foldable(view.state, block.from, block.to) ? openMarker : null;
    },
    initialSpacer: () => openMarker,
    domEventHandlers: { mousedown: (view, block) => { let folded = false; (view.state.field(foldState, false) || Decoration.none).between(block.from, block.to, () => { folded = true; }); if (folded) view.dispatch({ effects: unfoldEffect.of({ from: block.from, to: block.to }) }); else foldAt(view, view.state.doc.lineAt(block.from)); return true; } },
  })];
}
export { bracketMatching };
export const LanguageSupport = class { constructor(language, support = []) { this.language = language; this.support = support; this.extension = [language, support]; } };
export const LanguageDescription = { of: spec => spec };
