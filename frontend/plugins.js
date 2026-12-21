// This file connects extensions to the editor interface. Extensions can add panels, status bar items, decorations and key bindings, and they can add completions and hover text. This module keeps those items and shows them in the right places.
//
//
// - `panels`, `statusItems`, `decorations`: the items registered by extensions.
// - `HintWidget` and `decoField`: inline decoration widgets and the state that holds them.
// - `applyDecorations(path)`: updates decorations for one file.
// - `renderStatus` and `itemRows`: draw the status bar items and tree rows.
// - `openPanel(ext, spec)`: opens a panel that an extension defined.
// - `registerExtensions(list)` and `applyKeys`: add extensions and their key bindings.
// - `extraCompletions` and `extraHover`: give extension results for completion and hover.
// - `setupPlugins` and `pluginCommands`: start the module and register its commands.

import { $, state, hooks, invoke, listen, toast, el, prompt, quickPick, rel } from './core.js';
import * as E from './editor.js';

const panels = new Map();
const statusItems = new Map();
const decorations = new Map();
let extKeys = [];

const { StateField, StateEffect } = E.CM.state;
const { Decoration, EditorView, WidgetType } = E.CM.view;
const setDeco = StateEffect.define();

class HintWidget extends WidgetType {
  constructor(text, kind) {
    super();
    this.text = text;
    this.kind = kind;
  }
  eq(o) {
    return o.text === this.text && o.kind === this.kind;
  }
  toDOM() {
    return el('span', { class: `ext-hint ext-hint-${this.kind || 'info'}` }, this.text);
  }
}

function decoField(doc) {
  return StateField.define({
    create: (st) => buildDeco(st.doc, [...(decorations.get(doc.path)?.values() || [])].flat()),
    update(v, tr) {
      v = v.map(tr.changes);
      for (const e of tr.effects) if (e.is(setDeco)) v = e.value;
      return v;
    },
    provide: (f) => EditorView.decorations.from(f),
  });
}

function buildDeco(doc, items) {
  const marks = [];
  for (const it of items || []) {
    const n = Math.floor(Number(it.line));
    if (!(n >= 1 && n <= doc.lines)) continue;
    marks.push(Decoration.widget({ widget: new HintWidget(String(it.text ?? '').slice(0, 200), String(it.kind || 'info').replace(/[^a-z]/g, '')), side: 1 }).range(doc.line(n).to));
  }
  return Decoration.set(marks.sort((a, b) => a.from - b.from));
}

function applyDecorations(path) {
  const d = state.docs.get(path);
  if (!d) return;
  const all = [...(decorations.get(path)?.values() || [])].flat();
  const tab = [...d.tabs].find((t) => t.view) || d.anyTab();
  if (!tab) return;
  const st = tab.view ? tab.view.state : tab.state;
  E.docDispatch(d, { effects: setDeco.of(buildDeco(st.doc, all)) });
}

function renderStatus() {
  let box = $('#sb-ext');
  if (!box) {
    box = el('span', { id: 'sb-ext' });
    $('#sb-job')?.after(box);
  }
  box.replaceChildren(...[...statusItems.values()].filter((s) => s.text).map((s) => el('span', { title: `${s.extension}${s.tooltip ? ': ' + s.tooltip : ''}`, style: s.command ? 'cursor:pointer' : '', onclick: s.command ? () => hooks.runCommandBase(s.command) : null }, s.text)));
}

function itemRows(items, depth = 0) {
  return (Array.isArray(items) ? items : []).slice(0, 5000).flatMap((it) => [
    el('div', { class: 'item', style: `padding-left:${8 + depth * 16}px`, title: it.tooltip || '', onclick: () => {
      if (it.file) invoke('extension_resolve_path', { path: String(it.file) }).then((p) => p && hooks.openFile(p, Number(it.line) || 1, 1, 0)).catch(() => {});
      if (it.command) hooks.runCommandBase(String(it.command));
    } }, String(it.label ?? ''), it.detail ? el('span', { class: 'detail' }, `  ${it.detail}`) : ''),
    ...itemRows(it.children, depth + 1),
  ]);
}

function openPanel(ext, spec) {
  const key = `${ext}:${spec.id}`;
  hooks.openPage(`ext-panel:${key}`, spec.title, '◇', (dom) => {
    const body = el('div', { class: 'scroll', style: 'height:100%;overflow:auto;padding:6px 0' });
    const render = () => body.replaceChildren(...(panels.get(key)?.items?.length ? itemRows(panels.get(key).items) : [el('div', { class: 'muted small', style: 'padding:8px 14px' }, 'Nothing to show yet.')]));
    panels.set(key, { ...(panels.get(key) || {}), render });
    dom.replaceChildren(body);
    render();
  });
}

function registerExtensions(list) {
  for (const id of [...state.userCommands.keys()]) if (id.startsWith('ext.')) state.userCommands.delete(id);
  extKeys = [];
  for (const x of list) {
    if (!x.running) continue;
    for (const [id, title] of x.commands) state.userCommands.set(`ext.${x.name}.${id}`, { title: `${x.name}: ${title}`, run: () => hooks.extensionCommand?.(x.name, id) });
    for (const p of x.panels || []) state.userCommands.set(`ext.${x.name}.panel.${p.id}`, { title: `${x.name}: Show ${p.title}`, run: () => openPanel(x.name, p) });
    for (const [id, key] of x.keys || []) extKeys.push({ key, command: `ext.${x.name}.${id}` });
  }
  applyKeys();
}

function applyKeys() {
  const b = state.config?.config?.bindings;
  if (!b) return;
  const rest = b.filter((k) => !k.command.startsWith('ext.'));
  b.splice(0, b.length, ...rest, ...extKeys);
}

export async function extraCompletions(doc, text, offset) {
  const res = await invoke('extension_query', { kind: 'completion', path: doc.path, text, offset }).catch(() => []);
  return res.flatMap((r) => (Array.isArray(r.result?.items) ? r.result.items : Array.isArray(r.result) ? r.result : []).slice(0, 200).map((it) => ({ label: String(it.label ?? ''), insert: String(it.insert ?? it.label ?? ''), detail: it.detail ? `${it.detail} · ${r.extension}` : r.extension, kind: it.kind || 'text' })));
}

export async function extraHover(doc, text, offset) {
  const res = await invoke('extension_query', { kind: 'hover', path: doc.path, text, offset }).catch(() => []);
  const parts = res.map((r) => (typeof r.result === 'string' ? r.result : r.result?.text || r.result?.markdown || '')).filter(Boolean);
  return parts.length ? parts.join('\n\n') : null;
}

export function setupPlugins() {
  hooks.onExtensions = registerExtensions;
  hooks.extraCompletions = extraCompletions;
  hooks.extraHover = extraHover;
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), decoField(doc)];
  const prevConfig = hooks.onConfig;
  hooks.onConfig = (...a) => {
    prevConfig?.(...a);
    applyKeys();
  };
  listen('extension-request', async ({ payload: r }) => {
    if (r.type === 'status') {
      statusItems.set(`${r.extension}:${r.id}`, r);
      renderStatus();
    } else if (r.type === 'panel') {
      const key = `${r.extension}:${r.id}`;
      const p = { ...(panels.get(key) || {}), items: r.items };
      panels.set(key, p);
      p.render?.();
    } else if (r.type === 'decorations') {
      const m = decorations.get(r.path) || new Map();
      m.set(r.extension, Array.isArray(r.items) ? r.items : []);
      decorations.set(r.path, m);
      applyDecorations(r.path);
    } else if (r.type === 'execute') {
      if (r.command.startsWith('ext.')) return;
      hooks.runCommandBase(r.command);
    } else if (r.type === 'prompt') {
      let value;
      if (Array.isArray(r.items)) value = (await quickPick(r.items.slice(0, 2000).map((it) => (typeof it === 'string' ? { label: it, value: it } : { label: String(it.label ?? ''), detail: it.detail || '', value: it.value ?? it.label })), `${r.extension}: ${r.title}`)) ?? null;
      else value = await prompt(`${r.extension}: ${r.title}`, r.value || '');
      invoke('extension_reply', { name: r.extension, request: r.request, value }).catch(() => {});
    }
  });
  listen('extension-stopped', ({ payload }) => {
    for (const k of [...statusItems.keys()]) if (k.startsWith(`${payload.name}:`)) statusItems.delete(k);
    renderStatus();
    for (const [path, m] of decorations) if (m.delete(payload.name)) applyDecorations(path);
  });
}

export function pluginCommands() {
  return {
    'extensions.docs': () => invoke('extension_docs_path').then((p) => p && hooks.openFile(p, 1, 1, 0)).catch((e) => toast(String(e), true)),
    'extensions.new': async () => {
      const name = await prompt('New extension name (letters, digits, dashes)', 'my-extension');
      if (!name) return;
      const p = await invoke('extension_scaffold', { name }).catch((e) => (toast(String(e), true), null));
      if (p) {
        toast(`Created ${rel(p)}. Enable it in the Extensions view.`);
        hooks.openFile(p, 1, 1, 0);
      }
    },
  };
}
