// Cascade editor, view half: draws a state, takes keyboard, mouse and IME input, and runs view plugins, decorations,
// gutters, tooltips and panels. Only the lines in and near the viewport are in the DOM; the rest are counted by a height
// map, so very long files stay fast. Class names match CodeMirror's (cm-editor, cm-line, cm-gutters, ...) so the IDE's
// stylesheets keep applying, and the API follows the parts of CodeMirror's view package the IDE uses.

import { EditorState, EditorSelection, StateEffect, Facet, Transaction, RangeSet, RangeValue, ChangeSet } from './state.js';

// ---------------------------------------------------------------- decorations
export class WidgetType {
  eq(_other) { return false; }
  toDOM(_view) { return document.createElement('span'); }
  updateDOM() { return false; }
  get estimatedHeight() { return -1; }
  ignoreEvent() { return true; }
  destroy() {}
}

export class Decoration extends RangeValue {
  constructor(spec, kind) { super(); this.spec = spec; this.kind = kind; this.point = kind === 'widget' || kind === 'replace'; this.side = spec.side || 0; this.startSide = kind === 'line' ? -2 : this.side; }
  static mark(spec) { return new Decoration(spec, 'mark'); }
  static line(spec) { return new Decoration(spec, 'line'); }
  static widget(spec) { return new Decoration(spec, 'widget'); }
  static replace(spec) { return new Decoration(spec, 'replace'); }
  static set(ranges, sort = false) { return RangeSet.of(ranges, sort); }
  static none = RangeSet.empty;
  get widget() { return this.spec.widget; }
  eq(other) { return other === this; }
}

export class GutterMarker extends RangeValue {
  eq(other) { return other === this; }
  toDOM(_view) { return null; }
}
// Plain prototype fields, so subclasses can set them in their constructor or override them with a getter.
GutterMarker.prototype.point = true;
GutterMarker.prototype.elementClass = '';

// ---------------------------------------------------------------- facets the view reads
const combineList = v => v.flat();
const decorationsFacet = Facet.define({ combine: combineList });
const updateListener = Facet.define({ combine: combineList });
const domEventHandlersFacet = Facet.define({ combine: combineList });
const editableFacet = Facet.define({ combine: v => (v.length ? v[0] : true) });
const editorAttributes = Facet.define({ combine: combineList });
const contentAttributes = Facet.define({ combine: combineList });
const themeFacet = Facet.define({ combine: combineList });
const wrappingFacet = Facet.define({ combine: v => v.some(Boolean) });
const keymapFacet = Facet.define({ combine: v => v.flat() });
const gutterFacet = Facet.define({ combine: combineList });
const tooltipFacet = Facet.define({ combine: combineList });
const panelFacet = Facet.define({ combine: combineList });
const clickAddsFacet = Facet.define({ combine: v => v[0] });
const exceptionSink = Facet.define({ combine: combineList });
// Classes for gutter elements by line (the active line's gutter, for example), as functions from the view to marker sets.
export const gutterLineClass = Facet.define({ combine: combineList });

export const scrollEffect = StateEffect.define();

export class ViewPlugin {
  constructor(create, spec = {}) { this.create = create; this.spec = spec; this.extension = { viewPlugin: this }; this.provides = spec.provide ? spec.provide(this) : null; }
  static fromClass(cls, spec = {}) { return new ViewPlugin(view => new cls(view), spec); }
  static define(create, spec = {}) { return new ViewPlugin(create, spec); }
}

export class ViewUpdate {
  constructor(view, startState, transactions) {
    this.view = view; this.startState = startState; this.transactions = transactions; this.state = view.state;
    this.changes = transactions.reduce((c, tr) => (c ? c.compose(tr.changes) : tr.changes), null) || ChangeSet.empty(startState.doc.length);
    this.flags = 0;
  }
  get docChanged() { return this.transactions.some(t => t.docChanged); }
  get selectionSet() { return this.transactions.some(t => t.selectionSpec); }
  get viewportChanged() { return !!(this.flags & 1); }
  get geometryChanged() { return !!(this.flags & 2) || this.docChanged; }
  get focusChanged() { return !!(this.flags & 4); }
  get heightChanged() { return this.geometryChanged; }
}

// ---------------------------------------------------------------- keys
const isMac = typeof navigator !== 'undefined' && /Mac/.test(navigator.platform || '');
function normalizeKey(name) {
  const parts = name.split(/-(?!$)/);
  let key = parts.pop();
  const mods = { alt: false, ctrl: false, shift: false, meta: false };
  for (const p of parts) {
    if (/^a(lt)?$/i.test(p)) mods.alt = true;
    else if (/^(c|ctrl|control)$/i.test(p)) mods.ctrl = true;
    else if (/^s(hift)?$/i.test(p)) mods.shift = true;
    else if (/^(cmd|m|meta)$/i.test(p)) mods.meta = true;
    else if (/^mod$/i.test(p)) { if (isMac) mods.meta = true; else mods.ctrl = true; }
  }
  if (key === 'Space') key = ' ';
  if (key.length === 1) key = key.toLowerCase();
  return `${mods.alt ? 'Alt-' : ''}${mods.ctrl ? 'Ctrl-' : ''}${mods.meta ? 'Meta-' : ''}${mods.shift ? 'Shift-' : ''}${key}`;
}
function eventKey(e) {
  let key = e.key;
  if (key === 'Spacebar') key = ' ';
  if (key.length === 1) key = key.toLowerCase();
  const name = `${e.altKey ? 'Alt-' : ''}${e.ctrlKey ? 'Ctrl-' : ''}${e.metaKey ? 'Meta-' : ''}${e.shiftKey ? 'Shift-' : ''}${key}`;
  // A shifted symbol also matches its plain binding ("Shift-?" and "?").
  return [name, e.shiftKey && key.length === 1 ? name.replace('Shift-', '') : null].filter(Boolean);
}
export const keymap = { of: bindings => keymapFacet.of(bindings) };

// ---------------------------------------------------------------- tooltips and panels
export function hoverTooltip(source, options = {}) { return tooltipFacet.of({ hover: source, options }); }
export const showTooltip = Facet.define({ combine: combineList });
export function tooltips(_config) { return []; }
export const showPanel = Facet.define({ combine: combineList });

// ---------------------------------------------------------------- the view
let styleInjected = false;
function injectBaseStyle() {
  if (styleInjected || typeof document === 'undefined') return;
  styleInjected = true;
  const css = `
.cm-editor{position:relative;display:flex;flex-direction:column;height:100%;outline:none;font-family:var(--editor-font,monospace)}
.cm-scroller{flex:1;display:flex;align-items:flex-start;overflow:auto;position:relative;line-height:var(--cm-line-height,1.5)}
.cm-gutters{position:sticky;left:0;z-index:2;display:flex;flex:none;min-height:100%;user-select:none}
.cm-gutter{display:flex;flex-direction:column;position:relative}
.cm-gutterElement{box-sizing:border-box;white-space:nowrap;position:absolute;left:0;right:0}
.cm-lineNumbers .cm-gutterElement{padding:0 8px 0 12px;text-align:right}
.cm-content{position:relative;flex:1;min-width:0;white-space:pre;tab-size:var(--cm-tab-size,4);padding:4px 0;caret-color:transparent;outline:none;cursor:text}
.cm-lineWrapping .cm-content{white-space:pre-wrap;word-break:break-word}
.cm-line{position:absolute;left:0;right:0;padding:0 4px 0 6px;min-height:1em;z-index:1}
.cm-layer{position:absolute;left:0;top:0;pointer-events:none;z-index:0}
.cm-cursorLayer{z-index:2}
.cm-selectionBackground{position:absolute;background:var(--selection,#3e4451)}
.cm-cursor{position:absolute;width:0;border-left:2px solid var(--text,#ddd);animation:cm-blink 1.1s steps(1) infinite}
.cm-editor:not(.cm-focused) .cm-cursor{display:none}
@keyframes cm-blink{50%{visibility:hidden}}
.cm-input{position:absolute;opacity:0;width:1px;height:1em;padding:0;border:0;resize:none;outline:none;overflow:hidden;white-space:pre;z-index:-1}
.cm-tooltip{position:fixed;z-index:100;max-width:600px}
.cm-panels{flex:none}
`;
  const style = document.createElement('style');
  style.dataset.cascadeEditor = '';
  style.textContent = css;
  document.head.append(style);
}

export class EditorView {
  constructor(config = {}) {
    injectBaseStyle();
    this._state = config.state || EditorState.create({ doc: config.doc || '', extensions: config.extensions || [] });
    this.dispatchTransactions = config.dispatchTransactions || (config.dispatch ? (trs, view) => trs.forEach(tr => config.dispatch(tr, view)) : null);
    this.dom = document.createElement('div');
    this.dom.className = 'cm-editor';
    this.dom.cmView = this;
    this.panelTop = document.createElement('div'); this.panelTop.className = 'cm-panels cm-panels-top';
    this.scrollDOM = document.createElement('div'); this.scrollDOM.className = 'cm-scroller';
    this.panelBottom = document.createElement('div'); this.panelBottom.className = 'cm-panels cm-panels-bottom';
    this.gutterDOM = document.createElement('div'); this.gutterDOM.className = 'cm-gutters';
    this.contentDOM = document.createElement('div'); this.contentDOM.className = 'cm-content';
    this.contentDOM.setAttribute('role', 'textbox');
    this.contentDOM.setAttribute('aria-multiline', 'true');
    // Selections are drawn behind the text and cursors in front of it.
    this.layer = document.createElement('div'); this.layer.className = 'cm-layer cm-selectionLayer';
    this.cursorLayer = document.createElement('div'); this.cursorLayer.className = 'cm-layer cm-cursorLayer';
    this.input = document.createElement('textarea'); this.input.className = 'cm-input';
    this.input.setAttribute('autocapitalize', 'off'); this.input.setAttribute('autocomplete', 'off'); this.input.spellcheck = false;
    this.contentDOM.append(this.layer, this.cursorLayer, this.input);
    this.scrollDOM.append(this.gutterDOM, this.contentDOM);
    this.dom.append(this.panelTop, this.scrollDOM, this.panelBottom);
    this.heights = [];
    this.lineHeight = 20;
    this.charWidth = 8;
    this.viewport = { from: 0, to: 0 };
    this.plugins = [];
    this.composing = false;
    this.hasFocus = false;
    this.tooltip = null;
    this.destroyed = false;
    this.listeners = [];
    this.wire();
    this.reconfigure(true);
    if (config.parent) config.parent.append(this.dom);
    this.measure();
    this.render();
    if (config.selection) this.dispatch({ selection: config.selection });
  }

  get state() { return this._state; }
  get root() { return document; }
  get documentTop() { return this.contentDOM.getBoundingClientRect().top + 4; }
  get defaultLineHeight() { return this.lineHeight; }
  get defaultCharacterWidth() { return this.charWidth; }
  get visibleRanges() { return [this.viewport]; }
  get inView() { return true; }
  get composing_() { return this.composing; }
  get lineWrapping() { return this.state.facet(wrappingFacet); }

  // ---------------------------------------------------------- configuration
  reconfigure(first = false) {
    const wanted = this.state.config.plugins;
    const keep = [];
    for (const p of this.plugins) { if (wanted.includes(p.spec)) keep.push(p); else p.value && p.value.destroy && p.value.destroy(); }
    for (const spec of wanted) if (!keep.some(p => p.spec === spec)) { try { keep.push({ spec, value: spec.create(this) }); } catch (e) { this.log(e); } }
    this.plugins = wanted.map(spec => keep.find(p => p.spec === spec)).filter(Boolean);
    this.dom.classList.toggle('cm-lineWrapping', this.lineWrapping);
    for (const attrs of this.state.facet(editorAttributes)) { const a = typeof attrs === 'function' ? attrs(this) : attrs; for (const [k, v] of Object.entries(a || {})) { if (k === 'class') v.split(/\s+/).filter(Boolean).forEach(c => this.dom.classList.add(c)); else this.dom.setAttribute(k, v); } }
    for (const attrs of this.state.facet(contentAttributes)) { const a = typeof attrs === 'function' ? attrs(this) : attrs; for (const [k, v] of Object.entries(a || {})) { if (k === 'class') v.split(/\s+/).filter(Boolean).forEach(c => this.contentDOM.classList.add(c)); else this.contentDOM.setAttribute(k, v); } }
    for (const css of this.state.facet(themeFacet)) this.applyTheme(css);
    this.input.readOnly = !this.state.facet(editableFacet) || this.state.readOnly;
    this.contentDOM.style.setProperty('--cm-tab-size', this.state.tabSize);
    if (!first) this.syncPanels();
  }
  applyTheme(spec) {
    if (this.themed && this.themed.has(spec)) return;
    (this.themed ||= new Set()).add(spec);
    const id = 'cmt' + Math.random().toString(36).slice(2, 8);
    this.dom.classList.add(id);
    const rules = Object.entries(spec.rules || {}).map(([sel, props]) => {
      const full = sel.replace(/&/g, `.${id}`);
      const scoped = full.includes(`.${id}`) ? full : `.${id} ${sel}`;
      return `${scoped}{${Object.entries(props).map(([k, v]) => `${k.replace(/[A-Z]/g, m => '-' + m.toLowerCase())}:${v}`).join(';')}}`;
    }).join('\n');
    const style = document.createElement('style');
    style.textContent = rules;
    document.head.append(style);
  }

  // ---------------------------------------------------------- updates
  dispatch(...input) {
    const trs = input.length === 1 && input[0] instanceof Transaction ? [input[0]] : input.length && input.every(t => t instanceof Transaction) ? input : [this.state.update(...input)];
    if (this.dispatchTransactions) this.dispatchTransactions(trs, this);
    else this.update(trs);
  }
  update(trs) {
    if (this.destroyed) return;
    const start = this._state;
    let state = start, reconfigured = false, scroll = null;
    for (const tr of trs) {
      if (tr.startState !== state) throw new RangeError('a transaction was applied to a state it was not made from');
      state = tr.state;
      reconfigured ||= tr.reconfigured;
      if (tr.scrollIntoView) scroll = { pos: state.selection.main.head };
      for (const e of tr.effects) if (e.is(scrollEffect)) scroll = e.value;
    }
    this._state = state;
    if (reconfigured) this.reconfigure();
    // Lines changed by the update lose their measured height; the rest keep theirs, shifted by inserted lines.
    if (state.doc !== start.doc) this.heights = remapHeights(this.heights, start.doc, trs, state.doc.lines);
    const update = new ViewUpdate(this, start, trs);
    for (const p of this.plugins) if (p.value && p.value.update) { try { p.value.update(update); } catch (e) { this.log(e); } }
    this.render();
    if (scroll) this.scrollTo(scroll);
    for (const fn of this.state.facet(updateListener)) { try { fn(update); } catch (e) { this.log(e); } }
  }
  setState(state) {
    this._state = state;
    this.heights = [];
    this.reconfigure();
    this.render();
  }
  log(e) { const sinks = this.state.facet(exceptionSink); if (sinks.length) sinks.forEach(f => f(e)); else console.error(e); }

  // ---------------------------------------------------------- geometry
  measure() {
    this.lineCache = null;
    const probe = document.createElement('div');
    probe.className = 'cm-line';
    probe.style.position = 'absolute'; probe.style.visibility = 'hidden';
    probe.textContent = 'x'.repeat(64);
    this.contentDOM.append(probe);
    const r = probe.getBoundingClientRect();
    if (r.height > 0) { this.lineHeight = r.height; this.charWidth = r.width ? (r.width - parseFloat(getComputedStyle(probe).paddingLeft || 0) - parseFloat(getComputedStyle(probe).paddingRight || 0)) / 64 : 8; }
    probe.remove();
  }
  requestMeasure(req) {
    if (!req) return;
    requestAnimationFrame(() => { if (this.destroyed) return; const m = req.read ? req.read(this) : undefined; if (req.write) req.write(m, this); });
  }
  // Line heights: measured ones in `heights`, the rest are `lineHeight`. Their running sums are kept in `_tops`,
  // rebuilt only after a height, the line height or the document changes, so finding a line's top or the line at a
  // height costs a lookup or a binary search instead of a walk over every line.
  get heights() { return this._heights; }
  set heights(v) { this._heights = v; this._tops = null; }
  get lineHeight() { return this._lineHeight; }
  set lineHeight(v) { if (v !== this._lineHeight) { this._lineHeight = v; this._tops = null; } }
  tops() {
    const lines = this.state.doc.lines;
    if (this._tops && this._tops.length === lines + 1) return this._tops;
    const t = new Float64Array(lines + 1);
    for (let n = 1; n <= lines; n++) t[n] = t[n - 1] + this.heightOf(n);
    return (this._tops = t);
  }
  heightOf(n) { return this._heights[n - 1] || this._lineHeight; }
  topOf(n) { const t = this.tops(); return t[Math.max(0, Math.min(n, t.length) - 1)]; }
  lineAtHeight(y) {
    const t = this.tops(), lines = t.length - 1;
    if (y >= t[lines]) return { n: lines, top: t[lines - 1] };
    let lo = 1, hi = lines;
    while (lo < hi) { const mid = (lo + hi) >> 1; if (y < t[mid]) hi = mid; else lo = mid + 1; }
    return { n: lo, top: t[lo - 1] };
  }
  lineBlockAt(pos) { const line = this.state.doc.lineAt(pos); const top = this.topOf(line.number); return { from: line.from, to: line.to, top, bottom: top + this.heightOf(line.number), height: this.heightOf(line.number), length: line.length }; }
  lineBlockAtHeight(y) { const { n } = this.lineAtHeight(y); return this.lineBlockAt(this.state.doc.line(n).from); }
  get contentHeight() { const t = this.tops(); return t[t.length - 1] + 8; }

  // ---------------------------------------------------------- drawing
  decorations() {
    const sets = [];
    for (const d of this.state.facet(decorationsFacet)) { const s = typeof d === 'function' ? d(this) : d; if (s) sets.push(s); }
    for (const p of this.plugins) { if (p.spec.spec.decorations && p.value) { const s = p.spec.spec.decorations(p.value); if (s) sets.push(s); } }
    return sets;
  }
  render() {
    if (this.destroyed) return;
    const doc = this.state.doc;
    const scrollTop = this.scrollDOM.scrollTop, height = this.scrollDOM.clientHeight || 600;
    const margin = height;
    const first = this.lineAtHeight(Math.max(0, scrollTop - margin)), last = this.lineAtHeight(scrollTop + height + margin);
    const from = doc.line(first.n).from, to = doc.line(last.n).to;
    const viewportChanged = from !== this.viewport.from || to !== this.viewport.to;
    this.viewport = { from, to };
    const sets = this.decorations();
    const lines = [];
    // A drawn line is kept when its text and decorations are the same as last time, even if it moved, so typing
    // redraws one line instead of every line on screen.
    const cache = this.lineCache || new Map(), next = new Map();
    let top = first.top;
    for (let n = first.n; n <= last.n; n++) {
      const line = doc.line(n), parts = this.collect(line, sets), key = line.text + '\u0001' + parts.sig;
      let div = parts.unique ? null : cache.get(key), fresh = false;
      if (div) cache.delete(key);
      else { div = document.createElement('div'); div.className = 'cm-line'; this.fillLine(div, line, parts); fresh = true; }
      if (div.style.top !== top + 'px') div.style.top = top + 'px';
      if (!parts.unique && !next.has(key)) next.set(key, div);
      lines.push({ n, div, fresh });
      top += this.heightOf(n);
    }
    // Lines no longer drawn leave; new ones come in. New lines are measured, and a changed height re-renders once
    // more so later lines move.
    const keep = new Set(lines.map(l => l.div));
    this.contentDOM.querySelectorAll(':scope > .cm-line').forEach(el => { if (!keep.has(el)) el.remove(); });
    for (const { div, fresh } of lines) if (fresh) this.contentDOM.append(div);
    this.lineCache = next;
    let changed = false;
    for (const { n, div, fresh } of lines) { if (!fresh) continue; const h = div.getBoundingClientRect().height; if (h > 0 && Math.abs(h - this.heightOf(n)) > 0.5) { this._heights[n - 1] = h; this._tops = null; changed = true; } }
    if (changed && !this.rerendering) { this.rerendering = true; this.render(); this.rerendering = false; return; }
    this.contentDOM.style.height = this.contentHeight + 'px';
    this.drawn = { top: first.top, bottom: top };
    this.drawGutters(lines);
    this.drawSelection();
    if (viewportChanged) {
      // Plugins that decorate only the visible lines rebuild for the new viewport, then the lines are drawn again.
      for (const p of this.plugins) if (p.value && p.value.update) { const u = new ViewUpdate(this, this.state, []); u.flags = 1; try { p.value.update(u); } catch (e) { this.log(e); } }
      if (!this.redrawing) { this.redrawing = true; this.render(); this.redrawing = false; }
    }
  }
  // The decorations over one line, with a signature that tells whether a line drawn earlier still looks the same.
  // Lines with widgets are always drawn again, since a widget's DOM can depend on more than its position.
  collect(line, sets) {
    const lineDecos = [], marks = [], widgets = [];
    let sig = '', unique = false;
    const spec = d => (d.spec.class || '') + (d.spec.attributes ? JSON.stringify(d.spec.attributes) : '') + (d.spec.tagName || '');
    for (const set of sets) set.between(line.from, line.to, (from, to, deco) => {
      if (deco.kind === 'line') { if (from === line.from) { lineDecos.push(deco); sig += 'L' + spec(deco); } }
      else if (deco.kind === 'mark') { if (to > line.from && from < line.to || from === to) { const m = { from: Math.max(from, line.from) - line.from, to: Math.min(to, line.to) - line.from, deco }; marks.push(m); sig += `M${m.from},${m.to}${spec(deco)}`; } }
      else if (deco.kind === 'widget' && from >= line.from && from <= line.to) { widgets.push({ at: from - line.from, deco }); unique = true; }
      else if (deco.kind === 'replace' && to > line.from && from < line.to) { marks.push({ from: Math.max(from, line.from) - line.from, to: Math.min(to, line.to) - line.from, deco, replace: true }); unique = true; }
    });
    return { lineDecos, marks, widgets, sig, unique };
  }
  fillLine(div, line, parts) {
    if (Array.isArray(parts)) parts = this.collect(line, parts);
    const { marks, widgets } = parts;
    for (const deco of parts.lineDecos) { if (deco.spec.class) div.className += ' ' + deco.spec.class; for (const [k, v] of Object.entries(deco.spec.attributes || {})) { if (k === 'style') div.style.cssText += ';' + v; else if (k === 'class') div.className += ' ' + v; else div.setAttribute(k, v); } }
    const text = line.text;
    // Cut the line at every mark and widget boundary and give each piece the classes of the marks over it.
    const cuts = new Set([0, text.length]);
    for (const m of marks) { cuts.add(m.from); cuts.add(m.to); }
    for (const w of widgets) cuts.add(w.at);
    const points = [...cuts].filter(c => c >= 0 && c <= text.length).sort((a, b) => a - b);
    const put = (at, side) => { for (const w of widgets) if (w.at === at && (w.deco.side < 0) === (side < 0)) { const el = w.deco.widget ? w.deco.widget.toDOM(this) : null; if (el) div.append(el); } };
    for (let i = 0; i < points.length; i++) {
      const a = points[i], b = points[i + 1];
      put(a, -1);
      if (b === undefined) { put(a, 1); break; }
      const covering = marks.filter(m => m.from <= a && m.to >= b && m.from < m.to);
      const replaced = covering.find(m => m.replace);
      if (replaced) { if (replaced.from === a && replaced.deco.widget) div.append(replaced.deco.widget.toDOM(this)); put(a, 1); continue; }
      let node = document.createTextNode(text.slice(a, b));
      for (const m of covering) {
        const span = document.createElement(m.deco.spec.tagName || 'span');
        if (m.deco.spec.class) span.className = m.deco.spec.class;
        for (const [k, v] of Object.entries(m.deco.spec.attributes || {})) span.setAttribute(k, v);
        span.append(node);
        node = span;
      }
      div.append(node);
      put(a, 1);
    }
    if (!text.length && !div.childNodes.length) div.append(document.createElement('br'));
  }
  drawGutters(lines) {
    const gutters = this.state.facet(gutterFacet);
    this.gutterDOM.hidden = !gutters.length;
    this.gutterDOM.replaceChildren();
    for (const g of gutters) {
      const col = document.createElement('div');
      col.className = 'cm-gutter' + (g.class ? ' ' + g.class : '');
      col.style.height = this.contentHeight + 'px';
      const markers = g.markers ? [].concat(g.markers(this)) : [];
      let width = 0;
      for (const { n, div } of lines) {
        const line = this.state.doc.line(n);
        const here = [];
        for (const set of markers) set.between(line.from, line.from, (from, _to, m) => { if (from === line.from || (from >= line.from && from <= line.to)) here.push(m); });
        if (g.lineMarker) { const m = g.lineMarker(this, this.lineBlockAt(line.from), here); if (m) here.push(m); }
        for (const f of this.state.facet(gutterLineClass)) { const set = typeof f === 'function' ? f(this) : f; set.between(line.from, line.from, (from, _t, m) => { if (from === line.from) here.push(m); }); }
        const el = document.createElement('div');
        el.className = 'cm-gutterElement';
        el.style.top = (parseFloat(div.style.top) + 4) + 'px';
        el.style.height = this.heightOf(n) + 'px';
        el.style.lineHeight = this.lineHeight + 'px';
        for (const m of here) { if (m.elementClass) el.classList.add(...m.elementClass.split(/\s+/).filter(Boolean)); const node = m.toDOM && m.toDOM(this); if (node) el.append(node); }
        if (g.handlers) for (const [type, fn] of Object.entries(g.handlers)) el.addEventListener(type, ev => fn(this, this.lineBlockAt(line.from), ev));
        col.append(el);
        width = Math.max(width, el.scrollWidth);
      }
      // A spacer keeps the column wide enough for its widest marker, also for lines not drawn yet.
      const spacer = g.initialSpacer ? g.initialSpacer(this) : null;
      const sizer = document.createElement('div');
      sizer.className = 'cm-gutterElement';
      sizer.style.visibility = 'hidden'; sizer.style.position = 'relative';
      if (spacer && spacer.toDOM) { const node = spacer.toDOM(this); if (node) sizer.append(node); }
      col.prepend(sizer);
      this.gutterDOM.append(col);
    }
  }
  drawSelection() {
    this.layer.replaceChildren();
    this.cursorLayer.replaceChildren();
    const doc = this.state.doc;
    for (const r of this.state.selection.ranges) {
      if (!r.empty) {
        const a = doc.lineAt(r.from), b = doc.lineAt(r.to);
        for (let n = Math.max(a.number, doc.lineAt(this.viewport.from).number); n <= Math.min(b.number, doc.lineAt(this.viewport.to).number); n++) {
          const line = doc.line(n);
          const s = n === a.number ? r.from : line.from, e = n === b.number ? r.to : line.to;
          const x1 = this.xAt(s), x2 = n === b.number ? this.xAt(e) : this.xAt(line.to) + this.charWidth;
          const box = document.createElement('div');
          box.className = 'cm-selectionBackground';
          Object.assign(box.style, { left: x1 + 'px', top: (this.topOf(n) + 4) + 'px', width: Math.max(2, x2 - x1) + 'px', height: this.heightOf(n) + 'px' });
          this.layer.append(box);
        }
      }
      const head = this.coordsInContent(r.head);
      if (head) {
        const caret = document.createElement('div');
        caret.className = 'cm-cursor' + (r === this.state.selection.main ? ' cm-cursor-primary' : ' cm-cursor-secondary');
        Object.assign(caret.style, { left: head.x + 'px', top: head.y + 'px', height: this.lineHeight + 'px' });
        this.cursorLayer.append(caret);
        if (r === this.state.selection.main) Object.assign(this.input.style, { left: head.x + 'px', top: head.y + 'px' });
      }
    }
  }

  // ---------------------------------------------------------- positions and coordinates
  lineDiv(n) { return [...this.contentDOM.querySelectorAll(':scope > .cm-line')].find(d => Math.abs(parseFloat(d.style.top) - this.topOf(n)) < 0.5) || null; }
  // The x offset of `pos` inside the content element, from the drawn line when it is drawn.
  xAt(pos) { const c = this.coordsInContent(pos); return c ? c.x : 0; }
  coordsInContent(pos) {
    const doc = this.state.doc, line = doc.lineAt(pos), div = this.lineDiv(line.number);
    const base = this.contentDOM.getBoundingClientRect();
    if (div) {
      const point = textPoint(div, pos - line.from);
      if (point) {
        const range = document.createRange();
        range.setStart(point.node, point.offset); range.setEnd(point.node, point.offset);
        const rects = range.getClientRects();
        const rect = rects.length ? rects[rects.length - 1] : point.node.parentElement ? point.node.parentElement.getBoundingClientRect() : null;
        if (rect && (rect.height || rect.left)) return { x: rect.left - base.left, y: rect.top - base.top, h: rect.height };
      }
      const r = div.getBoundingClientRect();
      return { x: r.left - base.left + parseFloat(getComputedStyle(div).paddingLeft || 6), y: r.top - base.top, h: this.lineHeight };
    }
    return { x: (pos - line.from) * this.charWidth + 6, y: this.topOf(line.number) + 4, h: this.lineHeight };
  }
  coordsAtPos(pos) {
    const c = this.coordsInContent(pos), base = this.contentDOM.getBoundingClientRect();
    return c ? { left: base.left + c.x, right: base.left + c.x, top: base.top + c.y, bottom: base.top + c.y + (c.h || this.lineHeight) } : null;
  }
  posAtCoords({ x, y }, _precise = true) {
    const base = this.contentDOM.getBoundingClientRect();
    const { n } = this.lineAtHeight(y - base.top - 4);
    const line = this.state.doc.line(n), div = this.lineDiv(n);
    if (!div) return line.from;
    // Walk the line's characters and pick the nearest boundary; lines are short, so this is quick and exact.
    let best = line.from, bestDist = Infinity;
    for (let i = 0; i <= line.length; i++) {
      const c = this.coordsInContent(line.from + i);
      if (!c) continue;
      const dy = Math.abs(base.top + c.y + c.h / 2 - y), dx = Math.abs(base.left + c.x - x);
      const d = dy * 1000 + dx;
      if (d < bestDist) { bestDist = d; best = line.from + i; }
    }
    return best;
  }
  posAtDOM(node, offset = 0) {
    const div = node.nodeType === 1 && node.classList.contains('cm-line') ? node : node.parentElement && node.parentElement.closest('.cm-line');
    if (!div) return 0;
    const top = parseFloat(div.style.top);
    const { n } = this.lineAtHeight(top + 0.5);
    const line = this.state.doc.line(n);
    let count = 0;
    const walk = el => { for (const child of el.childNodes) { if (child === node) { count += child.nodeType === 3 ? offset : 0; return true; } if (child.nodeType === 3) count += child.length; else if (walk(child)) return true; } return false; };
    walk(div);
    return Math.min(line.to, line.from + count);
  }
  domAtPos(pos) { const line = this.state.doc.lineAt(pos), div = this.lineDiv(line.number); const p = div ? textPoint(div, pos - line.from) : null; return p ? { node: p.node, offset: p.offset } : { node: this.contentDOM, offset: 0 }; }
  scrollTo(target) {
    const pos = typeof target === 'number' ? target : target.pos ?? target.range?.head ?? this.state.selection.main.head;
    const line = this.state.doc.lineAt(Math.min(pos, this.state.doc.length));
    const top = this.topOf(line.number), bottom = top + this.heightOf(line.number);
    const view = this.scrollDOM, pad = this.lineHeight * 2;
    if (target.y === 'center') view.scrollTop = top - view.clientHeight / 2;
    else if (top < view.scrollTop + pad) view.scrollTop = Math.max(0, top - pad);
    else if (bottom > view.scrollTop + view.clientHeight - pad) view.scrollTop = bottom - view.clientHeight + pad;
    this.render();
  }
  static scrollIntoView(pos, options = {}) { return scrollEffect.of({ pos: typeof pos === 'number' ? pos : pos.head, y: options.y }); }

  // ---------------------------------------------------------- input
  wire() {
    const on = (el, type, fn, opts) => { el.addEventListener(type, fn, opts); this.listeners.push(() => el.removeEventListener(type, fn, opts)); };
    on(this.scrollDOM, 'scroll', () => {
      // Lines are drawn a screen beyond each edge, so scrolling inside that margin needs no redraw; the lines are
      // positioned absolutely and the browser moves them. Redraw only when the edge of the drawn part comes near.
      const top = this.scrollDOM.scrollTop, height = this.scrollDOM.clientHeight || 600;
      if (!this.drawn || top - this.drawn.top < height / 3 && this.drawn.top > 0 || this.drawn.bottom - (top + height) < height / 3 && this.drawn.bottom < this.contentHeight) this.render();
      this.hideTooltip();
    });
    on(this.input, 'focus', () => { this.hasFocus = true; this.dom.classList.add('cm-focused'); this.focusUpdate(); });
    on(this.input, 'blur', () => { this.hasFocus = false; this.dom.classList.remove('cm-focused'); this.focusUpdate(); });
    on(this.input, 'keydown', e => this.onKey(e));
    on(this.input, 'compositionstart', () => { this.composing = true; });
    on(this.input, 'compositionend', () => { this.composing = false; this.flushInput(); });
    on(this.input, 'input', () => { if (!this.composing) this.flushInput(); });
    on(this.input, 'copy', e => this.onCopy(e, false));
    on(this.input, 'cut', e => this.onCopy(e, true));
    on(this.input, 'paste', e => { const text = e.clipboardData && e.clipboardData.getData('text/plain'); if (text != null && this.editable()) { e.preventDefault(); this.insertText(text, 'input.paste'); } });
    on(this.contentDOM, 'mousedown', e => this.onMouseDown(e));
    on(this.contentDOM, 'mousemove', e => this.onHover(e));
    on(this.contentDOM, 'mouseleave', () => { clearTimeout(this.hoverTimer); });
    for (const type of ['mousedown', 'mouseup', 'click', 'dblclick', 'contextmenu', 'keydown', 'mousemove', 'drop', 'dragover', 'paste', 'focus', 'blur', 'wheel']) {
      on(type === 'keydown' || type === 'paste' || type === 'focus' || type === 'blur' ? this.input : this.contentDOM, type, e => {
        for (const handlers of this.state.facet(domEventHandlersFacet)) if (handlers[type] && handlers[type](e, this)) { e.preventDefault(); e.stopImmediatePropagation(); return; }
        for (const p of this.plugins) { const h = p.spec.spec.eventHandlers; if (h && h[type] && p.value && h[type].call(p.value, e, this)) { e.preventDefault(); e.stopImmediatePropagation(); return; } }
      }, true);
    }
    if (typeof ResizeObserver !== 'undefined') { this.resizer = new ResizeObserver(() => { this.lineCache = null; this.render(); }); this.resizer.observe(this.scrollDOM); }
  }
  editable() { return this.state.facet(editableFacet) && !this.state.readOnly; }
  focusUpdate() { const u = new ViewUpdate(this, this.state, []); u.flags = 4; for (const p of this.plugins) if (p.value && p.value.update) { try { p.value.update(u); } catch (e) { this.log(e); } } for (const fn of this.state.facet(updateListener)) { try { fn(u); } catch (e) { this.log(e); } } }
  flushInput() {
    const text = this.input.value;
    if (!text) return;
    this.input.value = '';
    if (this.editable()) this.insertText(text, 'input.type');
  }
  insertText(text, userEvent) {
    const filters = this.state.facet(EditorView.inputHandler);
    for (const r of this.state.selection.ranges) for (const f of filters) if (f(this, r.from, r.to, text, () => this.state.update(this.state.replaceSelection(text)))) return;
    this.dispatch({ ...this.state.replaceSelection(text), userEvent, scrollIntoView: true });
  }
  onCopy(e, cut) {
    const s = this.state, parts = s.selection.ranges.filter(r => !r.empty).map(r => s.sliceDoc(r.from, r.to));
    // With nothing selected, copy and cut take the whole line, like most code editors.
    const whole = !parts.length;
    const text = whole ? s.selection.ranges.map(r => s.doc.lineAt(r.head).text + '\n').join('') : parts.join('\n');
    e.preventDefault();
    e.clipboardData.setData('text/plain', text);
    if (cut && this.editable()) {
      const changes = whole ? s.selection.ranges.map(r => { const l = s.doc.lineAt(r.head); return { from: l.from, to: Math.min(s.doc.length, l.to + 1) }; }) : s.selection.ranges.filter(r => !r.empty).map(r => ({ from: r.from, to: r.to }));
      this.dispatch({ changes, userEvent: 'delete.cut', scrollIntoView: true });
    }
  }
  onKey(e) {
    if (this.composing || e.isComposing) return;
    const names = eventKey(e);
    const bindings = this.state.facet(keymapFacet);
    for (const b of bindings) {
      const keys = [b.key, isMac ? b.mac : b.win || b.linux].filter(Boolean);
      for (const k of keys) {
        const norm = normalizeKey(k);
        if (b.run && names.includes(norm)) { if (b.run(this)) { e.preventDefault(); if (b.stopPropagation !== false) e.stopPropagation(); return; } }
        if (b.shift && names.includes(normalizeKey('Shift-' + k))) { if (b.shift(this)) { e.preventDefault(); e.stopPropagation(); return; } }
        if (b.any && b.any(this, e)) { e.preventDefault(); return; }
      }
    }
  }
  onMouseDown(e) {
    if (e.button !== 0) return;
    if (e.target.closest('.cm-widgetBuffer, [contenteditable=false] input, button, a[href]')) return;
    e.preventDefault();
    this.focus();
    const pos = this.posAtCoords({ x: e.clientX, y: e.clientY });
    const sel = this.state.selection;
    const add = this.state.facet(clickAddsFacet) ? this.state.facet(clickAddsFacet)(e) : (isMac ? e.metaKey : e.altKey);
    const word = e.detail === 2, line = e.detail >= 3;
    const unit = p => {
      if (line) { const l = this.state.doc.lineAt(p); return { from: l.from, to: Math.min(this.state.doc.length, l.to + 1) }; }
      if (word) { const w = this.state.wordAt(p); return w ? { from: w.from, to: w.to } : { from: p, to: p }; }
      return { from: p, to: p };
    };
    const start = unit(pos);
    const anchorAt = e.shiftKey ? sel.main.anchor : start.from;
    let range = e.shiftKey ? EditorSelection.range(anchorAt, pos) : EditorSelection.range(start.from, start.to);
    this.dispatch({ selection: add && !e.shiftKey ? sel.addRange(range) : EditorSelection.create([range]), userEvent: 'select.pointer' });
    const move = ev => {
      const p = this.posAtCoords({ x: ev.clientX, y: ev.clientY });
      const u = unit(p);
      const head = p < start.from ? u.from : u.to;
      const anchor = e.shiftKey ? anchorAt : p < start.from ? start.to : start.from;
      range = EditorSelection.range(anchor, head);
      const base = this.state.selection;
      this.dispatch({ selection: add ? base.replaceRange(range, base.ranges.length - 1) : EditorSelection.create([range]), userEvent: 'select.pointer' });
      const r = this.scrollDOM.getBoundingClientRect();
      if (ev.clientY < r.top) this.scrollDOM.scrollTop -= this.lineHeight; else if (ev.clientY > r.bottom) this.scrollDOM.scrollTop += this.lineHeight;
    };
    const up = () => { window.removeEventListener('mousemove', move); window.removeEventListener('mouseup', up); };
    window.addEventListener('mousemove', move);
    window.addEventListener('mouseup', up);
  }
  onHover(e) {
    const sources = this.state.facet(tooltipFacet).filter(t => t.hover);
    if (!sources.length || e.buttons) return;
    clearTimeout(this.hoverTimer);
    this.hoverTimer = setTimeout(async () => {
      const pos = this.posAtCoords({ x: e.clientX, y: e.clientY });
      for (const s of sources) {
        let tip = null;
        try { tip = await s.hover(this, pos, 1); } catch (err) { this.log(err); }
        if (tip) { this.showTooltipAt(tip); return; }
      }
      this.hideTooltip();
    }, sources[0].options.hoverTime || 300);
  }
  showTooltipAt(tip) {
    this.hideTooltip();
    const { dom, mount, destroy } = tip.create(this);
    dom.classList.add('cm-tooltip', 'cm-tooltip-hover');
    document.body.append(dom);
    const c = this.coordsAtPos(tip.pos);
    if (c) { dom.style.left = c.left + 'px'; dom.style.top = (tip.above ? c.top - dom.offsetHeight - 4 : c.bottom + 4) + 'px'; }
    if (mount) mount(this);
    this.tooltip = { dom, destroy };
    const leave = ev => { if (!dom.contains(ev.relatedTarget) && !this.contentDOM.contains(ev.relatedTarget)) this.hideTooltip(); };
    dom.addEventListener('mouseleave', leave);
  }
  hideTooltip() { if (this.tooltip) { this.tooltip.dom.remove(); if (this.tooltip.destroy) this.tooltip.destroy(); this.tooltip = null; } }
  syncPanels() {
    for (const el of [this.panelTop, this.panelBottom]) el.replaceChildren();
    for (const make of this.state.facet(showPanel)) {
      if (!make) continue;
      const panel = make(this);
      if (!panel) continue;
      panel.dom.classList.add('cm-panel');
      (panel.top ? this.panelTop : this.panelBottom).append(panel.dom);
      if (panel.mount) panel.mount();
    }
  }
  focus() { this.input.focus({ preventScroll: true }); }
  destroy() {
    this.destroyed = true;
    for (const p of this.plugins) if (p.value && p.value.destroy) p.value.destroy();
    this.listeners.forEach(off => off());
    if (this.resizer) this.resizer.disconnect();
    this.hideTooltip();
    this.dom.remove();
  }

  // ---------------------------------------------------------- statics the IDE configures views with
  static decorations = decorationsFacet;
  static updateListener = updateListener;
  static domEventHandlers(handlers) { return domEventHandlersFacet.of(handlers); }
  static editable = editableFacet;
  static editorAttributes = editorAttributes;
  static contentAttributes = contentAttributes;
  static lineWrapping = wrappingFacet.of(true);
  static theme(rules, _options) { return themeFacet.of({ rules }); }
  static baseTheme(rules) { return themeFacet.of({ rules }); }
  static clickAddsSelectionRange = clickAddsFacet;
  static exceptionSink = exceptionSink;
  static _gutterFacet = gutterFacet;
  static inputHandler = Facet.define({ combine: v => v.flat() });
  static atomicRanges = Facet.define({ combine: v => v.flat() });
  static scrollMargins = Facet.define({ combine: v => v.flat() });
  static announce = StateEffect.define();
  static findFromDOM(dom) { return dom && dom.cmView ? dom.cmView : null; }
}

// The text node and offset for a character offset inside a drawn line, skipping widgets.
function textPoint(div, offset) {
  let left = offset, last = null;
  const walk = el => {
    for (const child of el.childNodes) {
      if (child.nodeType === 3) { last = child; if (left <= child.length) return { node: child, offset: left }; left -= child.length; }
      else if (child.nodeType === 1 && !child.matches('[contenteditable=false], .cm-widget, br')) { const r = walk(child); if (r) return r; }
    }
    return null;
  };
  return walk(div) || (last ? { node: last, offset: last.length } : null);
}

// Carries measured line heights across a document change: lines before a change keep theirs, changed lines forget.
function remapHeights(heights, startDoc, trs, lines) {
  if (!heights.length) return heights;
  let out = heights;
  let doc = startDoc;
  for (const tr of trs) {
    const next = [];
    let read = 1;
    tr.changes.iterChanges((fromA, toA, fromB, toB) => {
      const a = doc.lineAt(fromA).number, b = doc.lineAt(toA).number;
      for (; read < a; read++) next.push(out[read - 1]);
      const added = tr.state.doc.lineAt(toB).number - tr.state.doc.lineAt(fromB).number + 1;
      for (let i = 0; i < added; i++) next.push(undefined);
      read = b + 1;
    });
    for (; read <= doc.lines; read++) next.push(out[read - 1]);
    out = next;
    doc = tr.state.doc;
  }
  out.length = Math.min(out.length, lines);
  return out;
}

export { EditorState, EditorSelection };
