// This file is the editor's client for the language server. It sends rename, format, code action and definition requests, applies the edits that come back, and shows the signature help popup while the user types a call.
//
//
// - `applyEdits(edits, label)`: applies text edits from the server and maps positions after each change.
// - `lspRename`, `lspFormat`: rename a symbol and format the document.
// - `lspCodeActions` and `lspRefactorActions`: list server actions and refactorings.
// - `lspRefactor`: runs one refactoring kind.
// - `lspGoto(kind)`: jumps to a definition, declaration or other target.
// - `signatureHelp`: shows the parameter hints for a call.
// - `servers`: lists the running language servers.
// - `setupLsp` and `lspCommands`: start the client and register its commands.

import { $, state, hooks, invoke, listen, toast, el, activeTab, quickPick, rel, prompt } from './core.js';
import * as E from './editor.js';

export async function applyEdits(edits, label = 'Edit') {
  const closed = [];
  const byPath = new Map();
  for (const e of edits || []) (byPath.get(e.path) || byPath.set(e.path, []).get(e.path)).push(e);
  let open = 0;
  for (const [p, list] of byPath) {
    const d = state.docs.get(p);
    if (d) {
      const changes = [...list].sort((a, b) => a.start16 - b.start16).map((e) => ({ from: e.start16, to: e.end16, insert: e.text }));
      E.docDispatch(d, { changes });
      open += list.length;
    } else closed.push(...list);
  }
  let n = 0;
  if (closed.length) n = await invoke('apply_text_edits', { edits: closed }).catch((e) => (toast(String(e), true), 0));
  if (n) hooks.renderTree?.();
  return { open, files: byPath.size, closedFiles: n, label };
}

export async function lspRename(doc, offset, newName) {
  const edits = await invoke('lsp_rename', { path: doc.path, text: doc.text(), offset, newName }).catch(() => null);
  if (!edits) return false;
  const r = await applyEdits(edits, 'Rename');
  toast(`Renamed to ${newName}: ${edits.length} change(s) in ${r.files} file(s) (language server).`);
  return true;
}

export async function lspFormat(doc, view) {
  const sel = view?.state.selection.main;
  const range = sel && !sel.empty ? { start: sel.from, end: sel.to } : {};
  const ec = doc.editorconfig || {};
  const edits = await invoke('lsp_format', { path: doc.path, text: doc.text(), tabSize: Number(ec.indent_size) || 4, spaces: ec.indent_style !== 'tab', ...range }).catch(() => null);
  if (!edits) return false;
  if (edits.length) await applyEdits(edits, 'Format');
  return true;
}

export async function lspCodeActions(c) {
  const sel = c.view.state.selection.main;
  const list = await invoke('lsp_code_actions', { path: c.path, text: c.text, start: sel.from, end: sel.to }).catch(() => null);
  return (list || []).map((a) => ({
    label: `${a.preferred ? '★ ' : '🔧 '}${a.title}`,
    detail: a.kind || 'language server',
    value: async () => {
      const edits = await invoke('lsp_apply_action', { path: c.path, text: c.view.state.doc.toString(), action: a.action }).catch((e) => (toast(String(e), true), null));
      if (edits?.length) applyEdits(edits, a.title);
    },
  }));
}

function mapOffset(edits, path, pos) {
  let delta = 0;
  for (const e of edits.filter((x) => x.path === path).sort((a, b) => a.start16 - b.start16)) {
    const size = e.text.length - (e.end16 - e.start16);
    if (e.start16 <= pos && pos < e.end16) return e.start16 + delta;
    if (e.end16 < pos || (e.end16 === pos && e.start16 < pos) || (e.start16 === pos && e.end16 === pos && e.text.endsWith('\n'))) delta += size;
    else break;
  }
  return pos + delta;
}

async function runAction(c, a, ask, label) {
  const edits = await invoke('lsp_apply_action', { path: c.path, text: c.text, action: a.action }).catch((e) => (toast(String(e), true), null));
  if (!edits?.length) return false;
  await applyEdits(edits, a.title);
  const doc = state.docs.get(c.path);
  if (!ask || !doc) return true;
  const after = doc.text();
  const pos = mapOffset(edits, c.path, c.from);
  const re = /[A-Za-z_$][\w$]*/y;
  re.lastIndex = pos;
  const m = re.exec(after);
  if (!m) return true;
  const name = await prompt(`${label} — name`, m[0]);
  if (name && name !== m[0]) await lspRename(doc, pos, name);
  return true;
}

export async function lspRefactor(c, { kinds, title, ask, label }) {
  const list = await invoke('lsp_code_actions', { path: c.path, text: c.text, start: c.from, end: c.to, only: kinds }).catch(() => null);
  const matches = (list || []).filter((a) => !title || title.test(a.title));
  if (!matches.length) return false;
  const pick = matches.length === 1 ? matches[0] : await quickPick(matches.map((a) => ({ label: a.title, detail: a.kind || '', value: a })), label);
  return pick ? runAction(c, pick, ask, label) : true;
}

export async function lspRefactorActions(c) {
  const list = await invoke('lsp_code_actions', { path: c.path, text: c.text, start: c.from, end: c.to, only: ['refactor', 'source'] }).catch(() => null);
  return (list || []).map((a) => ({
    label: `◆ ${a.title}`,
    detail: `${a.kind || ''} · language server`,
    value: async () => {
      if (!(await runAction(c, a, /^refactor\.extract/.test(a.kind || ''), a.title))) toast('The language server made no changes.');
    },
  }));
}

async function lspGoto(kind) {
  const t = activeTab();
  if (!t?.view) return;
  const list = await invoke('lsp_goto', { kind, path: t.doc.path, text: t.doc.text(), offset: t.view.state.selection.main.head }).catch((e) => (toast(String(e)), null));
  if (!list) return;
  if (!list.length) return toast('Nothing found.');
  const pick = list.length === 1 ? list[0] : await quickPick(list.map((l) => ({ label: `${rel(l.path)}:${l.line}`, detail: l.line_text.trim(), value: l })), kind);
  if (pick) hooks.openFile(pick.path, pick.line, pick.col, 0);
}

let sigBox = null;
async function signatureHelp(view, auto = false) {
  const doc = view.state.facet(E.docFacet);
  if (!doc?.path) return;
  const pos = view.state.selection.main.head;
  const r = await invoke('lsp_signature', { path: doc.path, text: view.state.doc.toString(), offset: pos }).catch(() => null);
  sigBox?.remove();
  sigBox = null;
  if (!r) return auto ? null : toast('No parameter info here.');
  const coords = view.coordsAtPos(pos);
  const label = el('div', { class: 'mono' });
  if (r.active && r.label.includes(r.active)) {
    const i = r.label.indexOf(r.active);
    label.append(r.label.slice(0, i), el('b', { style: 'text-decoration:underline' }, r.active), r.label.slice(i + r.active.length));
  } else label.textContent = r.label;
  sigBox = el('div', { class: 'quick-doc', style: `left:${Math.round(coords?.left || 100)}px;top:${Math.round((coords?.top || 100) - 34)}px;max-width:640px` }, label, r.doc ? el('div', { class: 'small muted', style: 'margin-top:4px;white-space:pre-wrap' }, r.doc.slice(0, 600)) : '');
  document.body.append(sigBox);
}

async function servers() {
  const list = await invoke('lsp_servers').catch(() => []);
  const pick = await quickPick([
    ...list.map((s) => ({ label: `${s.running ? '● ' : s.command ? '○ ' : '✕ '}${s.name}`, detail: `${s.languages.join(', ')} · ${s.disabled ? 'disabled' : s.status || (s.command ? s.command : 'not installed — install ' + s.install.join(' or '))}`, value: s })),
    { label: '↻ Restart all language servers', value: '__restart' },
  ], 'Language servers');
  if (pick === '__restart') return invoke('lsp_restart').then(() => toast('Language servers restarted; they start again on the next edit.'));
  if (pick && !pick.command) toast(`Install ${pick.install[0]} and make sure it is on PATH, or set "lsp.servers.${pick.name}" in settings.`, false, 9000);
}

export function lspCommands() {
  return {
    'lsp.servers': servers,
    'lsp.restart': () => invoke('lsp_restart').then(() => toast('Language servers restarted.')),
    'lsp.implementation': () => lspGoto('implementation'),
    'lsp.typeDefinition': () => lspGoto('typeDefinition'),
    'lsp.declaration': () => lspGoto('declaration'),
    'editor.parameterInfo': () => {
      const v = activeTab()?.view;
      if (v) signatureHelp(v);
    },
  };
}

export function setupLsp() {
  listen('lsp-diagnostics', ({ payload }) => {
    const d = state.docs.get(payload.path);
    if (d) hooks.scheduleAnalyze?.(d, 50);
  });
  listen('lsp-apply-edit', ({ payload }) => applyEdits(payload.edits, payload.label || 'Edit'));
  listen('lsp-message', ({ payload }) => toast(`${payload.server}: ${payload.message}`, payload.type === 1, 7000));
  listen('lsp-status', ({ payload }) => {
    if (payload.status === 'ready') for (const d of state.docs.values()) hooks.scheduleAnalyze?.(d, 100);
    const sb = $('#sb-index');
    if (sb && payload.status && payload.status !== 'ready') sb.title = `${payload.server}: ${payload.status}`;
    if (sb && /failed/.test(payload.status)) sb.title = `${payload.server}: ${payload.status}`;
  });
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), E.CM.view.EditorView.updateListener.of((u) => {
    if (!u.docChanged) return;
    let typed = '';
    u.changes.iterChanges((_a, _b, _c, _d, ins) => (typed = ins.toString()));
    if (typed === '(' || typed === ',') signatureHelp(u.view, true);
    else if (typed === ')' || typed === ';') (sigBox?.remove(), (sigBox = null));
  }), E.CM.view.EditorView.domEventHandlers({ blur: () => (sigBox?.remove(), (sigBox = null), false), keydown: (e) => (e.key === 'Escape' && sigBox ? (sigBox.remove(), (sigBox = null)) : null, false) })];
}
