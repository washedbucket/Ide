// This file adds inline information to the editor. Code lenses show reference counts above declarations, inline hints show extra information, semantic highlighting colours symbols by what they are, and quick documentation shows the docs for the symbol under the cursor. It also reads `.editorconfig` files so that indentation and line endings follow the project rules.
//
//
// - `lensField` and `build`: keep the code lenses for a document up to date.
// - `findUsages`: the action behind a lens that counts references.
// - `schedule`, `scheduleHints` and `scheduleSem`: delay updates so that they run after typing stops.
// - `hintField` and `hintPlugin`: inline hints.
// - `semField` and `semPlugin`: semantic highlighting.
// - `quickDoc`: shows the documentation of the symbol under the cursor.
// - `synchronize` and `loadEditorconfig`: apply `.editorconfig` settings.
// - `lensCommands`: the commands that turn these features on and off.

import { state, hooks, invoke, el, settings, activeTab, toast } from './core.js';
import * as E from './editor.js';

const { CM } = E;
const { StateField, StateEffect } = CM.state;
const { Decoration, EditorView, WidgetType, ViewPlugin } = CM.view;
const setLenses = StateEffect.define();

class LensWidget extends WidgetType {
  constructor(lens, indent) {
    super();
    this.lens = lens;
    this.indent = indent;
  }
  eq(o) {
    return o.lens.usages === this.lens.usages && o.lens.implementations === this.lens.implementations && o.lens.name === this.lens.name && o.indent === this.indent;
  }
  toDOM(view) {
    const l = this.lens;
    const parts = [el('a', { onmousedown: (e) => (e.preventDefault(), findUsages(view, l)) }, l.usages === 0 ? 'no usages' : `${l.usages} usage${l.usages === 1 ? '' : 's'}`)];
    if (l.implementations != null) parts.push(' · ', el('a', { onmousedown: (e) => (e.preventDefault(), hooks.runCommandBase('hierarchy.types')) }, `${l.implementations} implementation${l.implementations === 1 ? '' : 's'}`));
    return el('div', { class: 'cx-lens', style: `padding-left:${this.indent}ch` }, ...parts);
  }
  ignoreEvent() {
    return false;
  }
}

function findUsages(view, l) {
  const line = view.state.doc.line(Math.min(l.line, view.state.doc.lines));
  const i = line.text.indexOf(l.name);
  view.dispatch({ selection: { anchor: line.from + Math.max(0, i) } });
  hooks.runCommandBase('editor.findUsages');
}

function build(st, lenses) {
  const ranges = [];
  for (const l of lenses) {
    if (l.line < 1 || l.line > st.doc.lines) continue;
    const line = st.doc.line(l.line);
    const indent = line.text.match(/^\s*/)[0].replace(/\t/g, '    ').length;
    ranges.push(Decoration.widget({ widget: new LensWidget(l, indent), block: true, side: -1 }).range(line.from));
  }
  return Decoration.set(ranges, true);
}

const lensField = StateField.define({
  create: () => Decoration.none,
  update(deco, tr) {
    for (const e of tr.effects) if (e.is(setLenses)) return build(tr.state, e.value);
    return tr.docChanged ? deco.map(tr.changes) : deco;
  },
  provide: (f) => EditorView.decorations.from(f),
});

const timers = new Map();
function schedule(doc, delay = 600) {
  if (!doc?.path || !state.root || !settings().editor.usage_counts) return;
  clearTimeout(timers.get(doc));
  timers.set(
    doc,
    setTimeout(async () => {
      timers.delete(doc);
      const buffers = {};
      for (const d of state.docs.values()) if (d !== doc && d.dirty) buffers[d.path] = d.text();
      const lenses = await invoke('code_lenses', { path: doc.path, text: doc.text(), buffers }).catch(() => null);
      if (!lenses) return;
      doc.lenses = lenses;
      for (const t of doc.tabs || []) t.view?.dispatch({ effects: setLenses.of(lenses) });
    }, delay),
  );
}

const setHints = StateEffect.define();

class HintWidget extends WidgetType {
  constructor(label, kind) {
    super();
    this.label = label;
    this.kind = kind;
  }
  eq(o) {
    return o.label === this.label && o.kind === this.kind;
  }
  toDOM() {
    return el('span', { class: `cx-inlay cx-inlay-${this.kind}` }, this.label);
  }
}

const hintField = StateField.define({
  create: () => Decoration.none,
  update(deco, tr) {
    for (const e of tr.effects) if (e.is(setHints)) return Decoration.set(e.value.filter((h) => h.pos <= tr.state.doc.length).map((h) => Decoration.widget({ widget: new HintWidget(h.label, h.kind), side: h.kind === 'type' ? 1 : -1 }).range(h.pos)), true);
    return tr.docChanged ? deco.map(tr.changes) : deco;
  },
  provide: (f) => EditorView.decorations.from(f),
});

const hintTimers = new WeakMap();
function scheduleHints(view, delay = 400) {
  if (!settings().editor.inlay_hints) return;
  clearTimeout(hintTimers.get(view));
  hintTimers.set(
    view,
    setTimeout(async () => {
      const doc = view.state.facet(E.docFacet);
      if (!doc?.path) return;
      const { from, to } = view.viewport;
      const text = view.state.doc.toString();
      const hints = await invoke('inlay_hints', { path: doc.path, text, from: Math.max(0, from - 2000), to: Math.min(text.length, to + 2000) }).catch(() => null);
      if (!hints || view.state.doc.toString() !== text) return;
      view.dispatch({ effects: setHints.of(hints) });
    }, delay),
  );
}

const hintPlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      scheduleHints(view, 300);
    }
    update(u) {
      if (u.docChanged || u.viewportChanged) scheduleHints(u.view, u.docChanged ? 700 : 250);
    }
  },
);

const setSem = StateEffect.define();
const semField = StateField.define({
  create: () => Decoration.none,
  update(deco, tr) {
    for (const e of tr.effects) if (e.is(setSem)) return Decoration.set(e.value.filter((t) => t.end <= tr.state.doc.length && t.start < t.end).map((t) => Decoration.mark({ class: `cx-sem-${t.kind}` }).range(t.start, t.end)), true);
    return tr.docChanged ? deco.map(tr.changes) : deco;
  },
  provide: (f) => EditorView.decorations.from(f),
});
const semTimers = new WeakMap();
function scheduleSem(view, delay) {
  if (settings().editor.semantic_highlighting === false) return;
  clearTimeout(semTimers.get(view));
  semTimers.set(view, setTimeout(async () => {
    const doc = view.state.facet(E.docFacet);
    if (!doc?.path) return;
    const text = view.state.doc.toString();
    const { from, to } = view.viewport;
    const toks = await invoke('semantic_tokens', { path: doc.path, text, from: Math.max(0, from - 3000), to: Math.min(text.length, to + 3000) }).catch(() => null);
    if (toks && view.state.doc.toString() === text) view.dispatch({ effects: setSem.of(toks) });
  }, delay));
}
const semPlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      scheduleSem(view, 200);
    }
    update(u) {
      if (u.docChanged || u.viewportChanged) scheduleSem(u.view, u.docChanged ? 500 : 200);
    }
  },
);

async function quickDoc() {
  const t = activeTab();
  const v = t?.view;
  if (!v) return;
  const pos = v.state.selection.main.head;
  const info = await invoke('hover', { path: t.doc.path, text: v.state.doc.toString(), offset: pos }).catch(() => null);
  if (!info) return toast('No documentation found.');
  const coords = v.coordsAtPos(pos);
  document.querySelector('.quick-doc')?.remove();
  const body = el('div', { class: 'quick-doc-body' });
  if (info.signature) body.append(el('pre', { class: 'mono quick-doc-sig' }, info.signature));
  const docText = info.doc || '';
  if (docText) {
    const html = await invoke('markdown_html', { text: docText }).catch(() => null);
    const d = el('div', { class: 'quick-doc-text' });
    if (html) {
      d.innerHTML = html;
      for (const a of d.querySelectorAll('a')) if (!/^https?:/i.test(a.getAttribute('href') || '')) a.removeAttribute('href');
    } else d.textContent = docText;
    body.append(d);
  }
  if (info.path) body.append(el('a', { class: 'small', style: 'cursor:pointer', onclick: () => hooks.openFile(info.path, info.line, info.col || 1, 0) }, `${String(info.path).split(/[\\/]/).pop()}:${info.line ?? ''} ↗`));
  if (!body.childElementCount) body.append(el('div', { class: 'muted' }, JSON.stringify(info).slice(0, 400)));
  const box = el('div', { class: 'quick-doc', style: `left:${Math.round(coords?.left || 100)}px;top:${Math.round((coords?.bottom || 100) + 4)}px` }, body);
  document.body.append(box);
  const close = (e) => {
    if (e.type === 'keydown' ? e.key === 'Escape' : !box.contains(e.target)) {
      box.remove();
      window.removeEventListener('mousedown', close, true);
      window.removeEventListener('keydown', close, true);
    }
  };
  setTimeout(() => (window.addEventListener('mousedown', close, true), window.addEventListener('keydown', close, true)));
}

async function synchronize() {
  let reloaded = 0;
  for (const doc of state.docs.values()) {
    if (doc.dirty) continue;
    const r = await invoke('read_file', { path: doc.path }).catch(() => null);
    if (r && r.text !== doc.text()) {
      E.reloadDoc(doc, r.text);
      reloaded++;
    }
  }
  state.files = null;
  hooks.renderTree?.();
  hooks.refreshGit?.();
  toast(`Synchronized: ${reloaded} file(s) reloaded from disk.`);
}

async function loadEditorconfig(doc) {
  if (!doc?.path) return;
  const p = await invoke('editorconfig_props', { path: doc.path }).catch(() => null);
  if (p && Object.keys(p).length) {
    doc.editorconfig = p;
    E.reconfigureDoc(doc);
  }
}

export function lensCommands() {
  return {
    'editor.quickDoc': quickDoc,
    'file.synchronize': synchronize,
  };
}

export function setupLenses() {
  let lastSync = 0;
  window.addEventListener('focus', () => {
    if (Date.now() - lastSync < 3000) return;
    lastSync = Date.now();
    (async () => {
      for (const doc of state.docs.values()) {
        if (doc.dirty) continue;
        const r = await invoke('read_file', { path: doc.path }).catch(() => null);
        if (r && r.text !== doc.text() && r.text !== doc.saved?.toString()) E.reloadDoc(doc, r.text);
      }
    })();
  });
  const prevOpenEc = hooks.onDocOpen;
  hooks.onDocOpen = (doc) => {
    prevOpenEc?.(doc);
    loadEditorconfig(doc);
  };
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), lensField, hintField, hintPlugin, semField, semPlugin];
  const prevOpen = hooks.onDocOpen;
  hooks.onDocOpen = (doc) => {
    prevOpen?.(doc);
    schedule(doc, 800);
  };
  const prevSaved = hooks.onSaved;
  hooks.onSaved = (doc) => {
    const r = prevSaved?.(doc);
    for (const d of state.docs.values()) if (d.lenses) schedule(d, d === doc ? 200 : 1200);
    return r;
  };
  const prevSel = hooks.onSelection;
  hooks.onSelection = (view) => {
    prevSel?.(view);
    const doc = view.state.facet(E.docFacet);
    if (doc?.lenses && !view.state.field(lensField).size && !doc.lensApplied?.has(view)) {
      (doc.lensApplied ||= new WeakSet()).add(view);
      view.dispatch({ effects: setLenses.of(doc.lenses) });
    }
  };
}
