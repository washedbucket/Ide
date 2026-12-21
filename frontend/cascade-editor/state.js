// Cascade editor, state half: the document, selections, changes and transactions, and the extension system (state
// fields, effects, facets, compartments, annotations). It follows the shape of CodeMirror 6's state package closely
// enough that the IDE's code written against it keeps working, but it is our own, smaller implementation: the
// document is an array of lines, changes are sorted, non-overlapping replacements, and configuration is a flat list.

// ---------------------------------------------------------------- the document
export class Line {
  constructor(number, from, text) { this.number = number; this.from = from; this.text = text; this.to = from + text.length; }
  get length() { return this.text.length; }
}

export class Text {
  constructor(lines, starts) {
    this.text = lines.length ? lines : [''];
    // Start offset of every line, built once; documents are immutable, so it never goes stale. `replace` passes
    // them in, shifting the lines after the change instead of measuring every line again.
    if (starts) { this.starts = starts; const last = this.text.length - 1; this.length = starts[last] + this.text[last].length; return; }
    this.starts = new Array(this.text.length);
    let at = 0;
    for (let i = 0; i < this.text.length; i++) { this.starts[i] = at; at += this.text[i].length + 1; }
    this.length = at - 1;
  }
  static of(lines) { return new Text(lines.slice()); }
  static empty = new Text(['']);
  get lines() { return this.text.length; }
  line(n) {
    if (n < 1 || n > this.text.length) throw new RangeError(`no line ${n} in a document of ${this.text.length}`);
    return new Line(n, this.starts[n - 1], this.text[n - 1]);
  }
  lineAt(pos) {
    pos = Math.max(0, Math.min(this.length, pos));
    let lo = 0, hi = this.starts.length - 1;
    while (lo < hi) { const mid = (lo + hi + 1) >> 1; if (this.starts[mid] <= pos) lo = mid; else hi = mid - 1; }
    return this.line(lo + 1);
  }
  sliceString(from, to = this.length, sep = '\n') {
    from = Math.max(0, from); to = Math.min(this.length, to);
    if (from >= to) return '';
    const a = this.lineAt(from), b = this.lineAt(to);
    if (a.number === b.number) return a.text.slice(from - a.from, to - a.from);
    const parts = [a.text.slice(from - a.from)];
    for (let n = a.number + 1; n < b.number; n++) parts.push(this.text[n - 1]);
    parts.push(b.text.slice(0, to - b.from));
    return parts.join(sep);
  }
  // The joined string is kept, since several callers ask for it after the same change.
  toString() { return this._string ??= this.text.join('\n'); }
  toJSON() { return this.text.slice(); }
  eq(other) {
    if (other === this) return true;
    if (other.length !== this.length || other.text.length !== this.text.length) return false;
    for (let i = 0; i < this.text.length; i++) if (other.text[i] !== this.text[i]) return false;
    return true;
  }
  replace(from, to, text) {
    const insert = typeof text === 'string' ? text.split(/\r\n|\r|\n/) : text.text;
    const a = this.lineAt(from), b = this.lineAt(to);
    const head = a.text.slice(0, from - a.from), tail = b.text.slice(to - b.from);
    const middle = insert.slice();
    middle[0] = head + middle[0];
    middle[middle.length - 1] = middle[middle.length - 1] + tail;
    const lines = this.text.slice(0, a.number - 1).concat(middle, this.text.slice(b.number));
    const starts = this.starts.slice(0, a.number - 1);
    let at = a.from;
    for (const m of middle) { starts.push(at); at += m.length + 1; }
    const shift = at - (b.number < this.text.length ? this.starts[b.number] : this.length + 1);
    for (let i = b.number; i < this.text.length; i++) starts.push(this.starts[i] + shift);
    return new Text(lines, starts);
  }
  *iterLines(from = 1, to = this.lines + 1) { for (let n = from; n < to; n++) yield this.text[n - 1]; }
}

// ---------------------------------------------------------------- changes
// A set of replacements on a document of a known length, sorted and not overlapping.
export class ChangeSet {
  constructor(changes, length) { this.changes = changes; this.length = length; }
  static of(spec, length) {
    const list = [];
    const add = s => {
      if (!s) return;
      if (Array.isArray(s)) return s.forEach(add);
      if (s instanceof ChangeSet) return s.changes.forEach(c => list.push({ ...c }));
      const from = s.from, to = s.to ?? s.from, insert = s.insert == null ? '' : String(s.insert);
      if (from < 0 || to > length || from > to) throw new RangeError(`invalid change ${from}-${to} in ${length}`);
      list.push({ from, to, insert });
    };
    add(spec);
    list.sort((a, b) => a.from - b.from || a.to - b.to);
    // Touching or overlapping changes merge, so the set stays a clean sequence.
    const merged = [];
    for (const c of list) {
      const last = merged[merged.length - 1];
      if (last && c.from < last.to) throw new RangeError('changes overlap');
      if (last && c.from === last.to && c.from === c.to && last.from === last.to) { last.insert += c.insert; continue; }
      merged.push(c);
    }
    return new ChangeSet(merged, length);
  }
  static empty(length) { return new ChangeSet([], length); }
  get empty() { return this.changes.every(c => c.from === c.to && !c.insert); }
  get newLength() { return this.changes.reduce((n, c) => n - (c.to - c.from) + c.insert.length, this.length); }
  apply(doc) {
    let out = doc;
    for (let i = this.changes.length - 1; i >= 0; i--) { const c = this.changes[i]; out = out.replace(c.from, c.to, c.insert); }
    return out;
  }
  // Where `pos` ends up after the changes. `assoc` < 0 keeps a position at an insertion before it.
  mapPos(pos, assoc = -1) {
    let delta = 0;
    for (const c of this.changes) {
      if (c.to < pos || (c.to === pos && c.from < pos)) { delta += c.insert.length - (c.to - c.from); continue; }
      if (c.from > pos) break;
      if (c.from === pos && c.to === pos) { if (assoc > 0) delta += c.insert.length; break; }
      // The position was inside a replaced range: it goes to the start or the end of the replacement.
      return c.from + delta + (assoc < 0 ? 0 : c.insert.length);
    }
    return pos + delta;
  }
  iterChanges(fn) {
    let delta = 0;
    for (const c of this.changes) {
      const fromB = c.from + delta, toB = fromB + c.insert.length;
      fn(c.from, c.to, fromB, toB, Text.of(c.insert.split('\n')));
      delta += c.insert.length - (c.to - c.from);
    }
  }
  // The changes that undo this one, given the document it applied to.
  invert(doc) {
    const out = [];
    let delta = 0;
    for (const c of this.changes) {
      const from = c.from + delta;
      out.push({ from, to: from + c.insert.length, insert: doc.sliceString(c.from, c.to) });
      delta += c.insert.length - (c.to - c.from);
    }
    return new ChangeSet(out, this.newLength);
  }
  // These changes followed by `next` (which applies to the result), as one set. The output is described as pieces,
  // kept slices of the original document and literal text; `next` edits that piece list, and the kept slices that
  // survive give back the changes against the original.
  compose(next) {
    let pieces = [], pos = 0;
    for (const c of this.changes) {
      if (c.from > pos) pieces.push({ f: pos, t: c.from });
      if (c.insert) pieces.push({ lit: c.insert });
      pos = c.to;
    }
    if (pos < this.length) pieces.push({ f: pos, t: this.length });
    for (let i = next.changes.length - 1; i >= 0; i--) {
      const c = next.changes[i];
      const out = [];
      let at = 0;
      for (const p of pieces) {
        const len = p.lit !== undefined ? p.lit.length : p.t - p.f;
        const start = at, end = at + len;
        at = end;
        // Keep the parts of this piece before c.from and after c.to.
        if (end <= c.from || start >= c.to) { if (start === c.to && c.insert && !out.inserted) { out.push({ lit: c.insert }); out.inserted = true; } out.push(p); continue; }
        if (start < c.from) out.push(cut(p, 0, c.from - start));
        if (!out.inserted) { if (c.insert) out.push({ lit: c.insert }); out.inserted = true; }
        if (end > c.to) out.push(cut(p, c.to - start, len));
      }
      if (!out.inserted && c.insert) out.push({ lit: c.insert });
      pieces = out;
    }
    const changes = [];
    let kept = 0, pending = '';
    for (const p of pieces) {
      if (p.lit !== undefined) { pending += p.lit; continue; }
      if (p.f > kept || pending) changes.push({ from: kept, to: p.f, insert: pending });
      pending = ''; kept = p.t;
    }
    if (kept < this.length || pending) changes.push({ from: kept, to: this.length, insert: pending });
    return new ChangeSet(changes, this.length);
  }
  touchesRange(from, to = from) { return this.changes.some(c => c.from <= to && c.to >= from); }
}
function cut(p, a, b) { return p.lit !== undefined ? { lit: p.lit.slice(a, b) } : { f: p.f + a, t: p.f + b }; }

// ---------------------------------------------------------------- selection
export class SelectionRange {
  constructor(anchor, head, goalColumn) { this.anchor = anchor; this.head = head; this.goalColumn = goalColumn; }
  get from() { return Math.min(this.anchor, this.head); }
  get to() { return Math.max(this.anchor, this.head); }
  get empty() { return this.anchor === this.head; }
  map(changes) { const a = changes.mapPos(this.anchor, 1), h = changes.mapPos(this.head, 1); return new SelectionRange(a, h); }
  eq(o) { return o.anchor === this.anchor && o.head === this.head; }
}

export class EditorSelection {
  constructor(ranges, mainIndex = 0) { this.ranges = ranges; this.mainIndex = mainIndex; }
  static range(anchor, head = anchor, goalColumn) { return new SelectionRange(anchor, head, goalColumn); }
  static cursor(pos, _assoc, _bidi, goalColumn) { return new SelectionRange(pos, pos, goalColumn); }
  static single(anchor, head = anchor) { return new EditorSelection([new SelectionRange(anchor, head)], 0); }
  static create(ranges, mainIndex = 0) { return EditorSelection.normalize(ranges, mainIndex); }
  static normalize(ranges, mainIndex) {
    const main = ranges[mainIndex];
    const sorted = ranges.slice().sort((a, b) => a.from - b.from);
    const out = [];
    for (const r of sorted) {
      const last = out[out.length - 1];
      if (last && (r.from < last.to || (r.from === last.to && (r.empty || last.empty) && r.from === r.to && last.from === last.to))) {
        // Overlapping ranges join into one that keeps the direction of the later one.
        const from = Math.min(last.from, r.from), to = Math.max(last.to, r.to);
        out[out.length - 1] = r.head < r.anchor ? new SelectionRange(to, from) : new SelectionRange(from, to);
      } else out.push(r);
    }
    let idx = out.findIndex(r => r.from <= main.from && r.to >= main.to);
    return new EditorSelection(out, Math.max(0, idx));
  }
  get main() { return this.ranges[this.mainIndex]; }
  map(changes) { return EditorSelection.normalize(this.ranges.map(r => r.map(changes)), this.mainIndex); }
  asSingle() { return new EditorSelection([this.main], 0); }
  addRange(range, main = true) { const ranges = [...this.ranges, range]; return EditorSelection.normalize(ranges, main ? ranges.length - 1 : this.mainIndex); }
  replaceRange(range, which = this.mainIndex) { const ranges = this.ranges.slice(); ranges[which] = range; return EditorSelection.normalize(ranges, this.mainIndex); }
  eq(o) { return o && o.ranges.length === this.ranges.length && o.mainIndex === this.mainIndex && o.ranges.every((r, i) => r.eq(this.ranges[i])); }
  toJSON() { return { ranges: this.ranges.map(r => ({ anchor: r.anchor, head: r.head })), main: this.mainIndex }; }
}

// ---------------------------------------------------------------- extension system
let nextId = 0;

export class Facet {
  constructor(config) { this.id = nextId++; this.combine = config.combine || (v => v); this.default = this.combine([]); this.enables = config.enables; }
  static define(config = {}) { return new Facet(config); }
  of(value) { return { facet: this, value }; }
  compute(_deps, get) { return { facet: this, get }; }
  from(field, get = v => v) { return { facet: this, field, get }; }
}

export class StateEffectType {
  constructor(map) { this.id = nextId++; this.mapFn = map; }
  of(value) { return new StateEffect(this, value); }
}
export class StateEffect {
  constructor(type, value) { this.type = type; this.value = value; }
  static define(spec = {}) { return new StateEffectType(spec.map); }
  is(type) { return this.type === type; }
  map(changes) { if (!this.type.mapFn) return this; const v = this.type.mapFn(this.value, changes); return v === undefined ? null : new StateEffect(this.type, v); }
  static reconfigure = StateEffect.define();
  static appendConfig = StateEffect.define();
}

export class StateField {
  constructor(spec) { this.id = nextId++; this.createFn = spec.create; this.updateFn = spec.update; this.compareFn = spec.compare || ((a, b) => a === b); this.provides = spec.provide ? [].concat(spec.provide(this)) : []; this.toJSON = spec.toJSON; this.fromJSON = spec.fromJSON; }
  static define(spec) { return new StateField(spec); }
  init(create) { return { field: this, init: create }; }
}

export class Annotation {
  constructor(type, value) { this.type = type; this.value = value; }
  static define() { return new AnnotationType(); }
}
export class AnnotationType { of(value) { return new Annotation(this, value); } }

export class Compartment {
  of(ext) { return { compartment: this, inner: ext }; }
  reconfigure(ext) { return StateEffect.reconfigure.of({ compartment: this, extension: ext }); }
  get(state) { return state.compartments.get(this); }
}

// Precedence wrappers: higher precedence extensions come first when facets combine and keymaps run.
const PREC = { highest: 0, high: 1, default: 2, low: 3, lowest: 4 };
export const Prec = Object.fromEntries(Object.entries(PREC).map(([k, v]) => [k, ext => ({ prec: v, inner: ext })]));

// Flattens an extension tree into ordered entries, resolving compartments and precedence.
function flatten(ext, compartments, out = [], prec = PREC.default) {
  if (ext == null || ext === false) return out;
  if (Array.isArray(ext)) { for (const e of ext) flatten(e, compartments, out, prec); return out; }
  if (ext.extension !== undefined && !(ext instanceof StateField) && !ext.facet && !ext.compartment && !ext.field) return flatten(ext.extension, compartments, out, prec);
  if (ext.prec !== undefined && 'inner' in ext) return flatten(ext.inner, compartments, out, ext.prec);
  if (ext.compartment) {
    const inner = compartments.has(ext.compartment) ? compartments.get(ext.compartment) : ext.inner;
    compartments.set(ext.compartment, inner);
    return flatten(inner, compartments, out, prec);
  }
  if (ext instanceof StateField) { out.push({ prec, field: ext }); for (const p of ext.provides) flatten(p, compartments, out, prec); return out; }
  if (ext.field && ext.init) { out.push({ prec, field: ext.field, init: ext.init }); for (const p of ext.field.provides) flatten(p, compartments, out, prec); return out; }
  if (ext.facet) { out.push({ prec, facet: ext }); if (ext.facet.enables) flatten(ext.facet.enables, compartments, out, prec); return out; }
  if (ext.viewPlugin) { out.push({ prec, plugin: ext.viewPlugin }); if (ext.viewPlugin.provides) flatten(ext.viewPlugin.provides, compartments, out, prec); return out; }
  out.push({ prec, other: ext });
  return out;
}

class Configuration {
  constructor(base, compartments) {
    this.base = base;
    this.compartments = compartments;
    const entries = flatten(base, compartments);
    entries.sort((a, b) => a.prec - b.prec);
    this.entries = entries;
    this.fields = [];
    this.facets = new Map();
    this.plugins = [];
    for (const e of entries) {
      if (e.field) { if (!this.fields.some(f => f.field === e.field)) this.fields.push(e); }
      else if (e.facet) { const list = this.facets.get(e.facet.facet) || []; list.push(e.facet); this.facets.set(e.facet.facet, list); }
      else if (e.plugin) { if (!this.plugins.includes(e.plugin)) this.plugins.push(e.plugin); }
    }
  }
}

// ---------------------------------------------------------------- transactions and state
export class Transaction {
  constructor(startState, spec) {
    this.startState = startState;
    this.changes = spec.changes;
    this.selectionSpec = spec.selection;
    this.effects = spec.effects;
    this.annotations = spec.annotations;
    this.scrollIntoView = !!spec.scrollIntoView;
    this.reconfigured = false;
    this._state = null;
  }
  get docChanged() { return !this.changes.empty; }
  get newDoc() { return this.state.doc; }
  get newSelection() { return this.state.selection; }
  get selection() { return this.selectionSpec; }
  get state() { if (!this._state) this._state = this.startState.applyTransaction(this); return this._state; }
  annotation(type) { const a = this.annotations.find(x => x.type === type); return a ? a.value : undefined; }
  isUserEvent(event) { const e = this.annotation(Transaction.userEvent); return !!e && (e === event || e.startsWith(event + '.')); }
  static time = Annotation.define();
  static userEvent = Annotation.define();
  static addToHistory = Annotation.define();
  static remote = Annotation.define();
}

export const changeFilter = Facet.define();
export const transactionFilter = Facet.define();
export const transactionExtender = Facet.define();

export class EditorState {
  constructor(config, doc, selection, values, compartments) {
    this.config = config; this.doc = doc; this.selection = selection; this.values = values; this.compartments = compartments;
  }
  static create(spec = {}) {
    const doc = spec.doc instanceof Text ? spec.doc : Text.of(String(spec.doc ?? '').split(/\r\n|\r|\n/));
    const compartments = new Map();
    const config = new Configuration(spec.extensions || [], compartments);
    let selection = spec.selection instanceof EditorSelection ? spec.selection : spec.selection ? EditorSelection.single(spec.selection.anchor, spec.selection.head ?? spec.selection.anchor) : EditorSelection.single(0);
    const state = new EditorState(config, doc, selection, new Map(), compartments);
    for (const f of config.fields) state.values.set(f.field, f.init ? f.init(state) : f.field.createFn(state));
    return state;
  }
  field(field, require = true) {
    if (!this.values.has(field)) { if (require) throw new RangeError('field is not part of this state'); return undefined; }
    return this.values.get(field);
  }
  facet(facet) {
    const list = this.config.facets.get(facet) || [];
    const values = [];
    for (const e of list) {
      if (e.get && e.field) { if (this.values.has(e.field)) values.push(e.get(this.values.get(e.field))); }
      else if (e.get) values.push(e.get(this));
      else values.push(e.value);
    }
    return list.length ? facet.combine(values) : facet.default;
  }
  update(...specs) {
    let changes = ChangeSet.empty(this.doc.length), selection, effects = [], annotations = [], scroll = false;
    for (const spec of specs) {
      if (!spec) continue;
      // Like CodeMirror, changes in several specs all refer to the start document, unless a spec says it is
      // sequential, in which case it refers to the document after the specs before it.
      if (spec.changes) {
        if (spec.sequential) changes = changes.compose(spec.changes instanceof ChangeSet ? spec.changes : ChangeSet.of(spec.changes, changes.newLength));
        else changes = ChangeSet.of([changes, spec.changes], this.doc.length);
      }
      if (spec.selection !== undefined) selection = spec.selection instanceof EditorSelection ? spec.selection : spec.selection.ranges ? spec.selection : EditorSelection.single(spec.selection.anchor, spec.selection.head ?? spec.selection.anchor);
      if (spec.effects) effects = effects.concat(spec.effects);
      if (spec.annotations) annotations = annotations.concat(spec.annotations);
      if (spec.userEvent) annotations.push(Transaction.userEvent.of(spec.userEvent));
      if (spec.scrollIntoView) scroll = true;
    }
    let tr = new Transaction(this, { changes, selection, effects, annotations, scrollIntoView: scroll });
    for (const filter of this.facet(transactionFilter) || []) { const r = filter(tr); if (r && r !== tr && !Array.isArray(r)) tr = r; }
    return tr;
  }
  applyTransaction(tr) {
    let compartments = this.compartments, config = this.config;
    for (const e of tr.effects) {
      if (e.is(StateEffect.reconfigure)) { compartments = new Map(compartments); compartments.set(e.value.compartment, e.value.extension); tr.reconfigured = true; }
      else if (e.is(StateEffect.appendConfig)) { config = new Configuration([config.base, e.value], new Map(compartments)); tr.reconfigured = true; }
    }
    if (tr.reconfigured) config = new Configuration(config.base, compartments);
    const doc = tr.changes.apply(this.doc);
    let selection = tr.selectionSpec || this.selection.map(tr.changes);
    // Selections never point past the end of the new document.
    selection = EditorSelection.normalize(selection.ranges.map(r => new SelectionRange(Math.min(r.anchor, doc.length), Math.min(r.head, doc.length), r.goalColumn)), selection.mainIndex);
    const state = new EditorState(config, doc, selection, new Map(), compartments);
    // Fields see the new document, selection and configuration through tr.state while they update.
    tr._state = state;
    for (const f of config.fields) {
      if (this.values.has(f.field)) state.values.set(f.field, f.field.updateFn ? f.field.updateFn(this.values.get(f.field), tr) : this.values.get(f.field));
      else state.values.set(f.field, f.init ? f.init(state) : f.field.createFn(state));
    }
    return state;
  }
  sliceDoc(from = 0, to = this.doc.length) { return this.doc.sliceString(from, to); }
  replaceSelection(text) {
    const changes = [], ranges = [];
    let delta = 0;
    for (const r of this.selection.ranges) {
      changes.push({ from: r.from, to: r.to, insert: text });
      const at = r.from + delta + text.length;
      ranges.push(new SelectionRange(at, at));
      delta += text.length - (r.to - r.from);
    }
    return { changes, selection: new EditorSelection(ranges, this.selection.mainIndex) };
  }
  changeByRange(fn) {
    const results = this.selection.ranges.map(fn);
    const all = ChangeSet.of(results.map(r => [].concat(r.changes || [])), this.doc.length);
    // Each result range sits in the document after only its own change; shift it by what earlier ranges' changes add.
    let shift = 0;
    const ranges = results.map(r => {
      const own = ChangeSet.of([].concat(r.changes || []), this.doc.length);
      const range = new SelectionRange(r.range.anchor + shift, r.range.head + shift);
      shift += own.newLength - this.doc.length;
      return range;
    });
    return { changes: all, selection: EditorSelection.create(ranges, this.selection.mainIndex) };
  }
  changes(spec) { return spec instanceof ChangeSet ? spec : ChangeSet.of(spec, this.doc.length); }
  toText(s) { return Text.of(String(s).split(/\r\n|\r|\n/)); }
  wordAt(pos) {
    const line = this.doc.lineAt(pos), at = pos - line.from;
    const isWord = c => /[\p{L}\p{N}_$]/u.test(c);
    let a = at, b = at;
    while (a > 0 && isWord(line.text[a - 1])) a--;
    while (b < line.text.length && isWord(line.text[b])) b++;
    return a === b ? null : EditorSelection.range(line.from + a, line.from + b);
  }
  languageDataAt(name) { return this.facet(EditorState.languageData).map(f => typeof f === 'function' ? f(this)[0] : f).filter(Boolean).map(d => d[name]).filter(v => v !== undefined); }
  get tabSize() { return this.facet(EditorState.tabSize); }
  get readOnly() { return this.facet(EditorState.readOnly); }
  get lineBreak() { return '\n'; }
  static tabSize = Facet.define({ combine: v => (v.length ? v[0] : 4) });
  static readOnly = Facet.define({ combine: v => v.some(Boolean) });
  static allowMultipleSelections = Facet.define({ combine: v => v.length ? v.some(Boolean) : false });
  static languageData = Facet.define();
  static changeFilter = changeFilter;
  static transactionFilter = transactionFilter;
  static transactionExtender = transactionExtender;
  static lineSeparator = Facet.define({ combine: v => v[0] });
  static phrases = Facet.define();
}

// ---------------------------------------------------------------- range sets (decorations and markers)
export class RangeSet {
  constructor(ranges) { this.ranges = ranges; }
  static empty = new RangeSet([]);
  static of(ranges, sort = false) {
    const list = [].concat(ranges).map(r => (r.value !== undefined && r.from !== undefined) ? r : r);
    if (sort) list.sort((a, b) => a.from - b.from || (a.value.startSide || 0) - (b.value.startSide || 0));
    return new RangeSet(list);
  }
  get size() { return this.ranges.length; }
  map(changes) {
    if (changes.empty) return this;
    const out = [];
    for (const r of this.ranges) {
      if (r.value.point && r.from === r.to) { const at = changes.mapPos(r.from, r.value.side > 0 ? 1 : -1); out.push({ from: at, to: at, value: r.value }); continue; }
      const from = changes.mapPos(r.from, 1), to = changes.mapPos(r.to, -1);
      if (to > from || (to === from && r.from === r.to)) out.push({ from, to, value: r.value });
    }
    return new RangeSet(out);
  }
  update({ add = [], filter, filterFrom = 0, filterTo = Infinity, sort = false } = {}) {
    let list = this.ranges;
    if (filter) list = list.filter(r => r.to < filterFrom || r.from > filterTo || filter(r.from, r.to, r.value));
    if (add.length) { list = list.concat(add); list.sort((a, b) => a.from - b.from); }
    void sort;
    return new RangeSet(list);
  }
  between(from, to, fn) { for (const r of this.ranges) if (r.to >= from && r.from <= to) if (fn(r.from, r.to, r.value) === false) return; }
  iter(from = 0) {
    const list = this.ranges.filter(r => r.to >= from);
    let i = 0;
    return { get value() { return list[i] ? list[i].value : null; }, get from() { return list[i] ? list[i].from : -1; }, get to() { return list[i] ? list[i].to : -1; }, next() { i++; } };
  }
  static join(sets) { return new RangeSet(sets.flatMap(s => s.ranges).sort((a, b) => a.from - b.from)); }
}

export class RangeValue {
  range(from, to = from) { return { from, to, value: this }; }
  eq(other) { return this === other; }
}

// Ranges with values, sorted by position; enough of CodeMirror's RangeSet for decorations and gutter markers.
export class RangeSetBuilder {
  constructor() { this.list = []; }
  add(from, to, value) { this.list.push({ from, to, value }); }
  finish() { return new RangeSet(this.list.slice().sort((a, b) => a.from - b.from)); }
}

export function countColumn(text, tabSize, to = text.length) {
  let n = 0;
  for (let i = 0; i < to; i++) n = text[i] === '\t' ? n + tabSize - (n % tabSize) : n + 1;
  return n;
}
export function findColumn(text, col, tabSize) {
  let n = 0;
  for (let i = 0; i < text.length; i++) { if (n >= col) return i; n = text[i] === '\t' ? n + tabSize - (n % tabSize) : n + 1; }
  return text.length;
}
