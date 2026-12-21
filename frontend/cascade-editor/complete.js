// Cascade editor, completion and diagnostics: the completion popup fed by completion sources (the IDE's own engine),
// snippets with tab stops, and lint diagnostics shown as underlines, gutter marks and a panel.

import { StateField, StateEffect, EditorSelection, RangeSetBuilder, Facet } from './state.js';
import { EditorView, Decoration, ViewPlugin, GutterMarker, showPanel } from './view.js';
import { gutter, closeBrackets, closeBracketsKeymap } from './commands.js';

// ---------------------------------------------------------------- completion
const completionConfig = Facet.define({ combine: v => Object.assign({ activateOnTyping: true, maxRenderedOptions: 100, override: null }, ...v) });
const setCompletion = StateEffect.define();
const completionField = StateField.define({
  create: () => null,
  update(v, tr) { for (const e of tr.effects) if (e.is(setCompletion)) return e.value; if (v && tr.docChanged) return { ...v, stale: true }; if (v && tr.selectionSpec && !tr.docChanged) return null; return v; },
});
export class CompletionContext {
  constructor(state, pos, explicit) { this.state = state; this.pos = pos; this.explicit = explicit; this.aborted = false; }
  tokenBefore(types) { const w = this.matchBefore(/[\w$]+/); return w ? { ...w, type: { name: 'Identifier' } } : null; }
  matchBefore(re) {
    const line = this.state.doc.lineAt(this.pos), start = Math.max(line.from, this.pos - 250), text = this.state.sliceDoc(start, this.pos);
    const found = text.search(new RegExp('(?:' + re.source + ')$', re.flags.replace('g', '')));
    return found < 0 ? null : { from: start + found, to: this.pos, text: text.slice(found) };
  }
  get aborted_() { return this.aborted; }
  addEventListener() {}
}
async function runSources(view, explicit) {
  const cfg = view.state.facet(completionConfig), sources = cfg.override || [];
  const ctx = new CompletionContext(view.state, view.state.selection.main.head, explicit);
  for (const src of sources) {
    let result = null;
    try { result = await src(ctx); } catch (e) { view.log(e); }
    if (view.state.selection.main.head !== ctx.pos) return;
    if (result && result.options && result.options.length) {
      const typed = view.state.sliceDoc(result.from, ctx.pos).toLowerCase();
      const options = (result.filter === false ? result.options : result.options.filter(o => !typed || fuzzy(o.label.toLowerCase(), typed))).slice(0, cfg.maxRenderedOptions);
      if (options.length) { view.dispatch({ effects: setCompletion.of({ from: result.from, to: ctx.pos, options, selected: 0 }) }); return; }
    }
  }
  if (view.state.field(completionField, false)) view.dispatch({ effects: setCompletion.of(null) });
}
function fuzzy(label, typed) { let i = 0; for (const c of label) if (c === typed[i]) i++; return i === typed.length; }
export const startCompletion = view => { runSources(view, true); return true; };
export const closeCompletion = view => { if (!view.state.field(completionField, false)) return false; view.dispatch({ effects: setCompletion.of(null) }); return true; };
export const completionStatus = state => (state.field(completionField, false) ? 'active' : null);
export const currentCompletions = state => { const c = state.field(completionField, false); return c ? c.options : []; };
export const selectedCompletion = state => { const c = state.field(completionField, false); return c ? c.options[c.selected] : null; };
function moveSelection(by) { return view => { const c = view.state.field(completionField, false); if (!c) return false; const n = c.options.length; view.dispatch({ effects: setCompletion.of({ ...c, selected: (c.selected + by + n) % n }) }); return true; }; }
export const acceptCompletion = view => {
  const c = view.state.field(completionField, false); if (!c) return false;
  const opt = c.options[c.selected], from = c.from, to = view.state.selection.main.head;
  view.dispatch({ effects: setCompletion.of(null) });
  if (typeof opt.apply === 'function') opt.apply(view, opt, from, to);
  else view.dispatch({ changes: { from, to, insert: opt.apply ?? opt.label }, selection: EditorSelection.cursor(from + (opt.apply ?? opt.label).length), userEvent: 'input.complete' });
  return true;
};
export const completionKeymap = [
  { key: 'Ctrl-Space', run: startCompletion },
  { key: 'Escape', run: closeCompletion },
  { key: 'ArrowDown', run: moveSelection(1) },
  { key: 'ArrowUp', run: moveSelection(-1) },
  { key: 'PageDown', run: moveSelection(8) },
  { key: 'PageUp', run: moveSelection(-8) },
  { key: 'Enter', run: acceptCompletion },
  { key: 'Tab', run: acceptCompletion },
];
export function autocompletion(config = {}) {
  return [completionField, completionConfig.of(config), ViewPlugin.fromClass(class {
    constructor(view) { this.view = view; this.dom = null; this.timer = 0; }
    update(u) {
      const c = u.state.field(completionField, false);
      const typed = u.transactions.some(t => t.isUserEvent('input.type') || t.isUserEvent('delete.backward'));
      if (typed && u.state.facet(completionConfig).activateOnTyping) { clearTimeout(this.timer); this.timer = setTimeout(() => runSources(this.view, false), 60); }
      this.draw(c && !c.stale ? c : c && c.stale ? c : null);
    }
    draw(c) {
      if (!c) { if (this.dom) { this.dom.remove(); this.dom = null; } return; }
      if (!this.dom) { this.dom = document.createElement('div'); this.dom.className = 'cm-tooltip cm-tooltip-autocomplete'; document.body.append(this.dom); }
      const list = document.createElement('ul');
      c.options.forEach((o, i) => {
        const li = document.createElement('li');
        if (i === c.selected) li.setAttribute('aria-selected', 'true');
        li.innerHTML = `<span class="cm-completionIcon cm-completionIcon-${o.type || 'text'}"></span><span class="cm-completionLabel"></span><span class="cm-completionDetail"></span>`;
        li.children[1].textContent = o.displayLabel || o.label; li.children[2].textContent = o.detail || '';
        li.onmousedown = e => { e.preventDefault(); this.view.dispatch({ effects: setCompletion.of({ ...c, selected: i }) }); acceptCompletion(this.view); };
        list.append(li);
      });
      this.dom.replaceChildren(list);
      const at = this.view.coordsAtPos(c.from);
      if (at) { this.dom.style.left = at.left + 'px'; this.dom.style.top = at.bottom + 2 + 'px'; }
      const sel = list.children[c.selected]; if (sel && sel.scrollIntoView) sel.scrollIntoView({ block: 'nearest' });
    }
    destroy() { clearTimeout(this.timer); if (this.dom) this.dom.remove(); }
  })];
}
// A snippet ("for (${1:i} = 0; ...)") as a completion apply function: the text goes in and the cursor lands on the first field.
export function snippet(template) {
  return (view, _completion, from, to) => {
    const fields = [];
    let text = '';
    const re = /\$\{(\d+)(?::([^}]*))?\}|\$(\d+)/g;
    let last = 0, m;
    while ((m = re.exec(template))) { text += template.slice(last, m.index); const n = +(m[1] || m[3]), def = m[2] || ''; fields.push({ n, from: text.length, to: text.length + def.length }); text += def; last = re.lastIndex; }
    text += template.slice(last);
    const first = fields.filter(f => f.n > 0).sort((a, b) => a.n - b.n)[0] || fields.find(f => f.n === 0);
    view.dispatch({ changes: { from, to, insert: text }, selection: first ? EditorSelection.range(from + first.from, from + first.to) : EditorSelection.cursor(from + text.length), userEvent: 'input.complete' });
  };
}
export { closeBrackets, closeBracketsKeymap };
export const completeFromList = list => ctx => { const w = ctx.matchBefore(/[\w$]*/); return w && (w.from < w.to || ctx.explicit) ? { from: w.from, options: list.map(o => (typeof o === 'string' ? { label: o } : o)) } : null; };

// ---------------------------------------------------------------- diagnostics
const setDiagnosticsEffect = StateEffect.define();
const lintField = StateField.define({
  create: () => ({ list: [], marks: Decoration.none }),
  update(v, tr) {
    for (const e of tr.effects) if (e.is(setDiagnosticsEffect)) return e.value;
    return tr.docChanged ? { list: v.list.map(d => ({ ...d, from: tr.changes.mapPos(d.from, 1), to: tr.changes.mapPos(d.to, -1) })), marks: v.marks.map(tr.changes) } : v;
  },
  provide: f => EditorView.decorations.from(f, v => v.marks),
});
export function setDiagnostics(state, diagnostics) {
  const b = new RangeSetBuilder();
  const list = diagnostics.slice().sort((a, b) => a.from - b.from).map(d => ({ ...d, from: Math.min(d.from, state.doc.length), to: Math.min(Math.max(d.to, d.from), state.doc.length) }));
  for (const d of list) b.add(d.from, d.to === d.from ? Math.min(state.doc.length, d.to + 1) : d.to, Decoration.mark({ class: 'cm-lintRange cm-lintRange-' + d.severity, attributes: { title: d.message } }));
  const effects = [setDiagnosticsEffect.of({ list, marks: b.finish() })];
  if (!state.field(lintField, false)) effects.unshift(StateEffect.appendConfig.of([lintField]));
  return { effects };
}
export const diagnosticCount = state => (state.field(lintField, false) || { list: [] }).list.length;
export function forEachDiagnostic(state, fn) { for (const d of (state.field(lintField, false) || { list: [] }).list) fn(d, d.from, d.to); }
class LintMarker extends GutterMarker { constructor(sev, msg) { super(); this.sev = sev; this.msg = msg; } toDOM() { const s = document.createElement('div'); s.className = 'cm-lint-marker cm-lint-marker-' + this.sev; s.title = this.msg; return s; } }
export function lintGutter() {
  return [lintField, gutter({ class: 'cm-gutter-lint', markers: view => { const b = new RangeSetBuilder(); const seen = new Set(); for (const d of (view.state.field(lintField, false) || { list: [] }).list) { const line = view.state.doc.lineAt(d.from); if (seen.has(line.from)) continue; seen.add(line.from); b.add(line.from, line.from, new LintMarker(d.severity, d.message)); } return b.finish(); } })];
}
export const nextDiagnostic = view => {
  const list = (view.state.field(lintField, false) || { list: [] }).list; if (!list.length) return false;
  const at = view.state.selection.main.to, d = list.find(x => x.from > at) || list[0];
  view.dispatch({ selection: EditorSelection.single(d.from, d.to), scrollIntoView: true });
  return true;
};
const panelOpen = StateEffect.define();
const panelField = StateField.define({ create: () => false, update: (v, tr) => { for (const e of tr.effects) if (e.is(panelOpen)) return e.value; return v; } });
export const openLintPanel = view => {
  view.dispatch({ effects: view.state.field(panelField, false) === undefined ? [StateEffect.appendConfig.of([panelField, showPanel.of(lintPanel)]), panelOpen.of(true)] : panelOpen.of(true) });
  view.syncPanels();
  return true;
};
export const closeLintPanel = view => { view.dispatch({ effects: panelOpen.of(false) }); view.syncPanels(); return true; };
function lintPanel(view) {
  if (!view.state.field(panelField, false)) return null;
  const dom = document.createElement('div'); dom.className = 'cm-panel-lint';
  for (const d of (view.state.field(lintField, false) || { list: [] }).list) {
    const row = document.createElement('div'); row.className = 'cm-diagnostic cm-diagnostic-' + d.severity;
    row.textContent = `${view.state.doc.lineAt(d.from).number}: ${d.message}`;
    row.onclick = () => { view.dispatch({ selection: EditorSelection.single(d.from, d.to), scrollIntoView: true }); view.focus(); };
    dom.append(row);
  }
  return { dom, top: false };
}
export const lintKeymap = [{ key: 'Mod-Shift-m', run: openLintPanel }, { key: 'F8', run: nextDiagnostic }];
export function linter(source, config = {}) {
  return ViewPlugin.fromClass(class {
    constructor(view) { this.view = view; this.timer = 0; this.run(); }
    update(u) { if (u.docChanged) { clearTimeout(this.timer); this.timer = setTimeout(() => this.run(), config.delay || 750); } }
    async run() { const list = await source(this.view); if (list) this.view.dispatch(setDiagnostics(this.view.state, list)); }
    destroy() { clearTimeout(this.timer); }
  });
}
