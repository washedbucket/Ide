// This file contains the refactoring tools of the editor. It extracts variables and methods, inlines variables and methods, changes signatures and visibility, introduces parameters and constants, replaces inheritance, and runs safe delete. When the language server supports a refactoring, the file asks the server to do it (`viaLsp`); otherwise it works on the text itself. The results are shown in a panel, and changes are applied to all the affected files.
//
//
// - `tools`: state for the tool sets, suggestions and output.
// - `TEST_RE`: recognises test files so they can be handled separately.
// - `LSP_REFACTORS`: maps refactoring names to language server refactoring kinds.
// - `viaLsp` and `applyRefactoring`: use the server or apply a result.
// - `resultsPanel` and `fileRows`: show what a refactoring will change.
// - `applyFileChanges`: writes a set of changes to several files.
// - `extractVariable`, `extractMethod`, `inlineVariable`, `inlineMethod`, `safeDelete`, `changeSignature`, `introduceParameter`, `introduceConstant`, `changeVisibility`, `changeReturnType`, `extractDelegate`, `replaceInheritance`: the refactorings.
// - `splitTop` and `paramName`: split a parameter list and read a parameter name, using the rules of each language family in `COLON_FAMILIES`.

import { $, state, hooks, invoke, listen, call, toast, el, rel, activeTab, settings, prompt, quickPick, confirmDialog, timeAgo } from './core.js';
import * as E from './editor.js';
import { terminalCommands } from './terminal.js';
import { httpCommands, setupHttp } from './http.js';
import { testCommands, setupTests } from './tests.js';
import { vcsCommands, setupVcs } from './vcs.js';
import { scratchCommands } from './scratch.js';
import { setupLenses, lensCommands } from './lens.js';
import { setupExtras, extrasCommands } from './extras.js';
import { forgeCommands } from './forge.js';
import { lspCommands, setupLsp, lspRename, lspFormat, lspCodeActions, lspRefactor, lspRefactorActions } from './lsp.js';
import { webCommands } from './web.js';
import { dbToolCommands } from './dbtools.js';
import { databaseCommands, setupDatabase } from './database.js';
import { setupI18n } from './i18n.js';
import { setupA11y } from './a11y.js';
import { openSettings, settingsCommands } from './settings.js';
import { jvmCommands } from './jvm.js';
import { pluginCommands, setupPlugins } from './plugins.js';
import { injectCommands, setupInject } from './inject.js';
import { endpointCommands } from './endpoints.js';
import { utilCommands } from './utils.js';
import { diffCommands, setupDiffs } from './diffs.js';
import { diagramCommands } from './diagram.js';
import { editingCommands, setupEditing } from './editing.js';
import { navCommands, setupNav } from './nav.js';
import { debugCommands, setupDebugger } from './debugger.js';
import { profilerCommands } from './profiler.js';
import { structuralCommands } from './structural.js';
import { projectCommands } from './project.js';

const tools = { sets: [], suggestions: [], output: new Map() };
const TEST_RE = /(^|[/\\])(tests?|spec|__tests__)[/\\]|[._-](test|spec)s?\.[a-z]+$|(^|[/\\])test_[^/\\]+\.py$|_test\.(go|py|exs|dart)$|Tests?\.(java|kt|cs|php|swift)$|_spec\.rb$/i;

function editorCtx() {
  const t = activeTab();
  if (!t?.view || !t.doc) {
    toast('Open a file in the editor first.');
    return null;
  }
  const sel = t.view.state.selection.main;
  return { t, view: t.view, doc: t.doc, path: t.doc.path, language: t.doc.info?.id || null, text: t.doc.text(), from: sel.from, to: sel.to, head: sel.head };
}

const LSP_REFACTORS = {
  extractVariable: { kinds: ['refactor.extract'], title: /variable|local|constant in enclosing/i, ask: true, label: 'Extract variable', sel: true },
  extractMethod: { kinds: ['refactor.extract'], title: /function|method/i, ask: true, label: 'Extract method', sel: true },
  introduceConstant: { kinds: ['refactor.extract'], title: /constant/i, ask: true, label: 'Introduce constant', sel: true },
  extractField: { kinds: ['refactor.extract'], title: /field/i, ask: true, label: 'Extract field', sel: true },
  inlineVariable: { kinds: ['refactor.inline'], title: /variable|local|temp/i, label: 'Inline variable' },
  inlineMethod: { kinds: ['refactor.inline'], title: /function|method|call/i, label: 'Inline method' },
  convertLambda: { kinds: ['refactor.rewrite'], title: /arrow|lambda|anonymous|closure|function/i, label: 'Convert lambda' },
};

async function viaLsp(c, id) {
  const spec = LSP_REFACTORS[id];
  if (!spec || settings().lsp?.enabled === false || (spec.sel && c.from === c.to)) return false;
  return lspRefactor(c, spec);
}

function applyRefactoring(c, r) {
  if (!r) return;
  const changes = r.edits.map((e) => ({ from: e.start, to: e.end, insert: e.text }));
  const spec = { changes, scrollIntoView: true };
  if (r.cursor != null) spec.selection = { anchor: Math.min(r.cursor, r.text.length) };
  c.view.dispatch(spec);
  c.view.focus();
  for (const w of r.warnings || []) toast(w, false, 6000);
}

function resultsPanel(title, rows) {
  hooks.showPanel('references');
  $('#references').replaceChildren(el('div', { style: 'font-weight:600' }, title), ...rows);
}

function fileRows(files, render) {
  return files.flatMap(([path, items]) => [el('div', { class: 'ref-file' }, rel(path)), ...items.map((it) => render(path, it))]);
}

async function extractVariable() {
  const c = editorCtx();
  if (!c) return;
  if (await viaLsp(c, 'extractVariable')) return;
  if (c.from === c.to) return toast('Select an expression first.');
  const name = await prompt('Extract variable — name', 'value');
  if (!name) return;
  const count = (c.text.split(c.text.slice(c.from, c.to)).length - 1);
  let all = false;
  if (count > 1) all = (await confirmDialog(`Replace all ${count} occurrences?`, ['All occurrences', 'Only this one'])) === 'All occurrences';
  applyRefactoring(c, await call('refactor_extract_variable', { path: c.path, language: c.language, text: c.text, start: c.from, end: c.to, name, all }).catch(() => null));
}

async function extractMethod() {
  const c = editorCtx();
  if (!c) return;
  if (await viaLsp(c, 'extractMethod')) return;
  if (c.from === c.to) return toast('Select the statements to extract first.');
  const name = await prompt('Extract method — name', 'extracted');
  if (!name) return;
  applyRefactoring(c, await call('refactor_extract_method', { path: c.path, language: c.language, text: c.text, start: c.from, end: c.to, name }).catch(() => null));
}

async function inlineVariable() {
  const c = editorCtx();
  if (!c) return;
  if (await viaLsp(c, 'inlineVariable')) return;
  applyRefactoring(c, await call('refactor_inline_variable', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null));
}

async function safeDelete() {
  const c = editorCtx();
  if (!c) return;
  const r = await call('refactor_safe_delete', { path: c.path, language: c.language, text: c.text, offset: c.head, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  if (r.usages.length) {
    const byFile = new Map();
    for (const u of r.usages) (byFile.get(u.path) || byFile.set(u.path, []).get(u.path)).push(u);
    resultsPanel(`${r.name} is still used in ${r.usages.length} place(s)`, fileRows([...byFile], (p, u) => el('div', { class: 'item mono', onclick: () => hooks.openFile(p, u.line, u.col, r.name.length) }, `${u.line}:${u.col}  ${u.line_text.trim()}`)));
    if ((await confirmDialog(`${r.name} is still used in ${r.usages.length} place(s). Delete anyway?`, ['Cancel', 'Delete anyway'])) !== 'Delete anyway') return;
  } else if ((await confirmDialog(`Delete ${r.name}?`, ['Delete', 'Cancel'])) !== 'Delete') return;
  applyRefactoring(c, { ...r.refactoring, warnings: [] });
}

async function applyFileChanges(changes) {
  for (const f of changes || []) {
    const doc = state.docs.get(f.path);
    if (doc) {
      const tab = [...doc.tabs].find((t) => t.view);
      if (tab) {
        tab.view.dispatch({ changes: f.edits.map((e) => ({ from: e.start, to: e.end, insert: e.text })) });
        continue;
      }
      E.docDispatch(doc, { changes: f.edits.map((e) => ({ from: e.start, to: e.end, insert: e.text })) });
      continue;
    }
    await invoke('write_file', { path: f.path, text: f.text }).catch((e) => toast(`${rel(f.path)}: ${e}`, true));
  }
  if (changes?.length) toast(`Updated ${changes.length} other file(s).`);
}

function splitTop(s) {
  const out = [];
  let depth = 0;
  let cur = '';
  let quote = null;
  for (const ch of s) {
    if (quote) {
      cur += ch;
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') quote = ch;
    if ('([{<'.includes(ch)) depth++;
    if (')]}>'.includes(ch)) depth--;
    if (ch === ',' && depth === 0) {
      if (cur.trim()) out.push(cur.trim());
      cur = '';
      continue;
    }
    cur += ch;
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}

const COLON_FAMILIES = ['Rust', 'Ts', 'Kotlin', 'Swift', 'Scala', 'Python'];
function paramName(family, text) {
  const skip = /^(mut|ref|final|const|readonly|public|private|protected|val|var|in|out|params|this)$/;
  const words = (s) => (s.match(/[A-Za-z_$][\w$]*/g) || []).filter((w) => !skip.test(w));
  if (family === 'Go') return words(text)[0] || '';
  const head = COLON_FAMILIES.includes(family) ? text.split(':')[0].split('=')[0] : text.split('=')[0];
  const w = words(head);
  return (w[w.length - 1] || '').replace(/^\$/, '');
}

async function changeSignature() {
  const c = editorCtx();
  if (!c) return;
  const info = await call('refactor_signature_info', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null);
  if (!info) return;
  const own = info.params.filter((p) => !p.receiver);
  const name = await prompt(`Change signature — name`, info.name);
  if (!name) return;
  const list = await prompt(`Change signature — parameters of ${name} (reorder, rename, add or remove; comma separated)`, own.map((p) => p.text).join(', '));
  if (list === null) return;
  const params = [];
  for (const text of splitTop(list)) {
    const pn = paramName(info.family, text);
    let from = own.findIndex((p) => p.text === text);
    if (from < 0) from = own.findIndex((p) => p.name === pn);
    if (from < 0 && own.length === splitTop(list).length) {
      const idx = splitTop(list).indexOf(text);
      if (!params.some((p) => p.from === idx) && own[idx] && !splitTop(list).some((t) => paramName(info.family, t) === own[idx].name)) from = idx;
    }
    let def = '';
    if (from < 0) {
      def = await prompt(`Default value passed by existing callers for the new parameter "${pn}" (empty to leave callers unchanged)`, '');
      if (def === null) return;
    }
    params.push({ from: from < 0 ? null : from, name: pn, text, default: def });
  }
  const r = await call('refactor_change_signature', { path: c.path, language: c.language, text: c.text, offset: c.head, params, newName: name, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  applyRefactoring(c, r.current);
  await applyFileChanges(r.others);
}

async function introduceParameter() {
  const c = editorCtx();
  if (!c) return;
  if (c.from === c.to) return toast('Select an expression first.');
  const name = await prompt('Introduce parameter — name', 'value');
  if (!name) return;
  const r = await call('refactor_introduce_parameter', { path: c.path, language: c.language, text: c.text, start: c.from, end: c.to, name, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  applyRefactoring(c, r.current);
  await applyFileChanges(r.others);
}

async function introduceConstant() {
  const c = editorCtx();
  if (!c) return;
  if (await viaLsp(c, 'introduceConstant')) return;
  if (c.from === c.to) return toast('Select an expression first.');
  const sel = c.text.slice(c.from, c.to);
  const guess = (sel.replace(/[^A-Za-z0-9]+/g, '_').replace(/^_+|_+$/g, '').toUpperCase() || 'VALUE').replace(/^(\d)/, 'N$1').slice(0, 30);
  const name = await prompt('Introduce constant — name', guess);
  if (!name) return;
  const count = c.text.split(sel).length - 1;
  const all = count > 1 && (await confirmDialog(`Replace all ${count} occurrences?`, ['All occurrences', 'Only this one'])) === 'All occurrences';
  applyRefactoring(c, await call('refactor_introduce_constant', { path: c.path, language: c.language, text: c.text, start: c.from, end: c.to, name, all }).catch(() => null));
}

async function inlineMethod() {
  const c = editorCtx();
  if (!c) return;
  if (await viaLsp(c, 'inlineMethod')) return;
  applyRefactoring(c, await call('refactor_inline_method', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null));
}

async function changeVisibility() {
  const c = editorCtx();
  if (!c) return;
  const rust = c.language === 'rust';
  const go = c.language === 'go';
  const py = c.language === 'python';
  const opts = rust ? ['pub', 'crate', 'super', 'private'] : go ? ['public', 'private'] : py ? ['public', 'protected', 'private'] : ['public', 'protected', 'private', 'internal', 'package'];
  const to = await quickPick(opts.map((o) => ({ label: o === 'crate' ? 'pub(crate)' : o === 'super' ? 'pub(super)' : o, value: o })), 'Change visibility to');
  if (!to) return;
  applyRefactoring(c, await call('refactor_visibility', { path: c.path, language: c.language, text: c.text, offset: c.head, to }).catch(() => null));
}

async function changeReturnType() {
  const c = editorCtx();
  if (!c) return;
  const ty = await prompt('New return type', '');
  if (ty === null) return;
  applyRefactoring(c, await call('refactor_return_type', { path: c.path, language: c.language, text: c.text, offset: c.head, ty }).catch(() => null));
}

async function pickMembers(c, title) {
  const r = await call('refactor_class_members', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null);
  if (!r) return null;
  const [cls, methods] = r;
  if (!methods.length) return toast(`${cls} has no methods.`), null;
  const list = await prompt(`${title} — methods of ${cls} (comma separated)`, methods.join(', '));
  if (!list) return null;
  return { cls, methods: list.split(',').map((x) => x.trim()).filter((x) => methods.includes(x)) };
}

async function extractDelegate() {
  const c = editorCtx();
  if (!c) return;
  const pick = await pickMembers(c, 'Extract delegate');
  if (!pick?.methods.length) return;
  const delegate = await prompt('Delegate class name', `${pick.cls}Helper`);
  if (!delegate) return;
  const field = await prompt('Field name', delegate[0].toLowerCase() + delegate.slice(1));
  if (!field) return;
  const r = await call('refactor_extract_delegate', { path: c.path, language: c.language, text: c.text, offset: c.head, delegate, field, methods: pick.methods }).catch(() => null);
  if (!r) return;
  applyRefactoring(c, r.current);
  if (r.new_file) {
    await invoke('write_file', { path: r.new_file[0], text: r.new_file[1] }).catch((e) => toast(String(e), true));
    hooks.renderTree?.();
    hooks.openFile(r.new_file[0]);
  }
}

async function replaceInheritance() {
  const c = editorCtx();
  if (!c) return;
  const sup = await call('refactor_superclass', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null);
  if (!sup) return;
  const short = sup.split(/[.\\]/).pop();
  const types = await call('hierarchy_types', { path: c.path, language: c.language, text: c.text, offset: c.head, buffers: E.openBuffers() }).catch(() => null);
  const def = (types?.supertypes || []).find((s) => s.name === short || s.name === sup)?.defs?.[0];
  const superPath = def?.path || c.path;
  const field = await prompt(`Replace "extends ${sup}" with a field named`, short[0].toLowerCase() + short.slice(1));
  if (!field) return;
  const open = state.docs.get(superPath);
  applyRefactoring(c, await call('refactor_replace_inheritance', { path: c.path, language: c.language, text: c.text, offset: c.head, superPath, superText: superPath === c.path ? c.text : open ? open.text() : null, field }).catch(() => null));
}

async function typeMigration() {
  const c = editorCtx();
  if (!c) return;
  const newType = await prompt('Migrate the type of the symbol at the cursor to', '');
  if (!newType) return;
  applyRefactoring(c, await call('refactor_type_migration', { path: c.path, language: c.language, text: c.text, offset: c.head, newType }).catch(() => null));
}

async function methodHierarchy() {
  const c = editorCtx();
  if (!c) return;
  const r = await call('hierarchy_methods', { path: c.path, language: c.language, text: c.text, offset: c.head, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  if (!r.rows.length) return toast(`${r.class}.${r.method} has no super or sub types in this project.`);
  const rows = [...r.rows.filter((x) => x.relation === 'super').reverse(), { class: r.class, relation: 'self', depth: 0, defines: true, path: c.path, line: 0 }, ...r.rows.filter((x) => x.relation === 'sub')];
  const v = await quickPick(rows.map((x) => ({ label: `${'  '.repeat(x.depth)}${x.relation === 'super' ? '↑' : x.relation === 'sub' ? '↓' : '●'} ${x.class}`, detail: `${x.defines ? `defines ${r.method}` : `inherits ${r.method}`}${x.path ? ` · ${rel(x.path)}${x.line ? `:${x.line}` : ''}` : ''}`, value: x })), `Method hierarchy of ${r.method}`);
  if (v?.path && v.line) hooks.openFile(v.path, v.line, v.col || 1, 0);
}

async function extractType(superclass) {
  const c = editorCtx();
  if (!c) return;
  const pick = await pickMembers(c, superclass ? 'Extract superclass' : 'Extract interface');
  if (!pick?.methods.length) return;
  const name = await prompt(superclass ? 'Superclass name' : 'Interface name', superclass ? `Abstract${pick.cls}` : `I${pick.cls}`);
  if (!name) return;
  const r = await call('refactor_extract_type', { path: c.path, language: c.language, text: c.text, offset: c.head, name, methods: pick.methods, superclass }).catch(() => null);
  if (!r) return;
  applyRefactoring(c, r.current);
  if (r.new_file) {
    await invoke('write_file', { path: r.new_file[0], text: r.new_file[1] }).catch((e) => toast(String(e), true));
    hooks.renderTree?.();
    hooks.openFile(r.new_file[0]);
  }
}

async function moveMembers(direction) {
  const c = editorCtx();
  if (!c) return;
  const pick = await pickMembers(c, direction === 'up' ? 'Pull members up' : 'Push members down');
  if (!pick?.methods.length) return;
  const types = await call('hierarchy_types', { path: c.path, language: c.language, text: c.text, offset: c.head, name: pick.cls, buffers: E.openBuffers() }).catch(() => null);
  if (!types) return;
  const targets = direction === 'up' ? (types.supertypes || []).flatMap((s) => (s.defs || []).map((d) => ({ label: s.name, detail: `${rel(d.path)}:${d.line}`, value: d }))) : (types.subtypes || []).map((s) => ({ label: s.name, detail: `${rel(s.path)}:${s.line}`, value: s }));
  if (!targets.length) return toast(direction === 'up' ? `${pick.cls} has no superclass in this project.` : `${pick.cls} has no subclasses in this project.`);
  const t = targets.length === 1 ? targets[0].value : await quickPick(targets, direction === 'up' ? 'Pull up into' : 'Push down into');
  if (!t) return;
  const openDoc = state.docs.get(t.path);
  const r = await call('refactor_move_members', { path: c.path, language: c.language, text: c.text, offset: c.head, methods: pick.methods, targetPath: t.path, targetText: openDoc ? openDoc.text() : null, targetLine: t.line }).catch(() => null);
  if (!r) return;
  applyRefactoring(c, r.source);
  if (r.target) await applyFileChanges([r.target]);
}

async function parameterObject() {
  const c = editorCtx();
  if (!c) return;
  const info = await call('refactor_signature_info', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null);
  if (!info) return;
  const own = info.params.filter((p) => !p.receiver).map((p) => p.name);
  const list = await prompt(`Parameters to group (comma separated): ${own.join(', ')}`, own.join(', '));
  if (!list) return;
  const params = list.split(',').map((x) => x.trim()).filter((x) => own.includes(x));
  const cls = await prompt('Parameter object class name', info.name.replace(/^\w/, (x) => x.toUpperCase()) + 'Params');
  if (!cls) return;
  const r = await call('refactor_parameter_object', { path: c.path, language: c.language, text: c.text, offset: c.head, className: cls, params, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  applyRefactoring(c, r.current);
  await applyFileChanges(r.others);
}

async function convertLambda() {
  const c = editorCtx();
  if (!c) return;
  if (await viaLsp(c, 'convertLambda')) return;
  applyRefactoring(c, await call('refactor_convert_lambda', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null));
}

async function extractField() {
  const c = editorCtx();
  if (!c) return;
  if (await viaLsp(c, 'extractField')) return;
  if (c.from === c.to) return toast('Select an expression first.');
  const name = await prompt('Extract field — name', 'value');
  if (!name) return;
  applyRefactoring(c, await call('refactor_extract_field', { path: c.path, language: c.language, text: c.text, start: c.from, end: c.to, name }).catch(() => null));
}

const GENERATORS = [
  ['constructor', 'Constructor'],
  ['getters', 'Getter'],
  ['setters', 'Setter'],
  ['getters_and_setters', 'Getter and Setter'],
  ['to_string', 'toString()'],
  ['equals_hash_code', 'equals() and hashCode()'],
];

async function generate() {
  const c = editorCtx();
  if (!c) return;
  const cls = await call('codegen_fields', { path: c.path, language: c.language, text: c.text, offset: c.head }).catch(() => null);
  if (!cls) return;
  const kind = await quickPick(GENERATORS.map(([value, label]) => ({ label, value })), `Generate in ${cls.name}`);
  if (!kind) return;
  let fields = null;
  if (cls.fields.length > 1) {
    const all = { label: `All fields (${cls.fields.map((f) => f.name).join(', ')})`, value: '*' };
    const pick = await quickPick([all, ...cls.fields.map((f) => ({ label: f.name, detail: f.ty, value: f.name }))], 'Fields to use');
    if (!pick) return;
    if (pick !== '*') fields = [pick];
  }
  applyRefactoring(c, await call('codegen_generate', { path: c.path, language: c.language, text: c.text, offset: c.head, kind, fields }).catch(() => null));
}

async function optimizeImports() {
  const c = editorCtx();
  if (!c) return;
  applyRefactoring(c, await call('code_optimize_imports', { path: c.path, language: c.language, text: c.text }).catch(() => null));
}

async function inspectProject() {
  if (!state.root) return toast('Open a folder first.');
  resultsPanel('Inspecting project…', []);
  const list = await call('code_inspect_project', { buffers: E.openBuffers() }).catch(() => null);
  if (!list) return;
  const byFile = new Map();
  for (const f of list) (byFile.get(f.path) || byFile.set(f.path, []).get(f.path)).push(f);
  const counts = {};
  for (const f of list) counts[f.kind] = (counts[f.kind] || 0) + 1;
  const summary = Object.entries(counts).map(([k, n]) => `${n} ${k.replace('_', ' ')}`).join(' · ');
  resultsPanel(`${list.length} finding(s) in ${byFile.size} file(s)${summary ? ' — ' + summary : ''}`, fileRows([...byFile], (p, f) => el('div', { class: 'item mono', title: f.line_text, onclick: () => hooks.openFile(p, f.line, f.col, 0) }, `${f.line}:${f.col}  ${f.message}`)));
}

function commentFor(doc) {
  const id = doc?.info?.id || '';
  if (/python|ruby|shell|bash|yaml|toml|perl|r$|elixir|powershell|dockerfile|makefile|coffee/.test(id)) return '#';
  if (/sql|lua|haskell/.test(id)) return '--';
  if (/html|xml|markdown|vue|svelte/.test(id)) return null;
  return '//';
}

async function quickFix() {
  const c = editorCtx();
  if (!c) return;
  const line = c.view.state.doc.lineAt(c.head);
  const here = (c.doc.diag.live || []).concat(c.doc.diag.build || []).filter((p) => p.line === line.number);
  const items = [];
  for (const p of here) {
    if (p.fix) items.push({ label: `💡 ${p.fix.title}`, detail: p.message, value: () => c.view.dispatch({ changes: { from: p.fix.start, to: p.fix.end, insert: p.fix.text } }) });
    const same = (c.doc.diag.live || []).filter((x) => x.code === p.code && x.fix);
    if (p.fix && same.length > 1) items.push({ label: `💡 Fix all "${p.code}" problems in file (${same.length})`, value: () => c.view.dispatch({ changes: same.map((x) => ({ from: x.fix.start, to: x.fix.end, insert: x.fix.text })) }) });
  }
  for (const p of here.filter((x) => x.code && x.code !== 'cascade-ide' && x.code !== 'build')) {
    const mark = commentFor(c.doc);
    if (mark) items.push({ label: `Suppress "${p.code}" for this line`, value: () => c.view.dispatch({ changes: { from: line.to, insert: `  ${mark} cascade-ide-ignore: ${p.code}` } }) });
    items.push({ label: `Disable inspection "${p.code}"${p.category ? '' : ''}`, value: () => toggleInspection(p.code, true) });
    if (p.category) items.push({ label: `Disable all ${p.category} inspections`, value: () => toggleInspection(p.category, true) });
    items.push({ label: `Explain "${p.message.slice(0, 50)}"`, value: () => hooks.runCommandBase('view.problems') });
  }
  items.unshift(...(await lspCodeActions(c)));
  if (here.some((p) => /unused import|never used|imported but unused/i.test(p.message))) items.push({ label: '💡 Optimize imports', value: optimizeImports });
  items.push({ label: 'Refactor…', value: refactorMenu }, { label: 'Generate…', value: generate }, { label: 'Surround with…', value: () => hooks.runCommandBase('template.surround') });
  const pick = await quickPick(items, here.length ? here.map((p) => p.message).join(' · ').slice(0, 120) : 'Actions');
  if (pick) pick();
}

async function toggleInspection(code, off) {
  const list = new Set((await invoke('settings_get', { key: 'disabled_inspections' }).catch(() => [])) || []);
  off ? list.add(code) : list.delete(code);
  await invoke('settings_set', { key: 'disabled_inspections', value: [...list] }).then(() => (toast(`${off ? 'Disabled' : 'Enabled'} ${code}.`), hooks.loadConfig?.(), E.openBuffers && hooks.scheduleAnalyze && [...state.docs.values()].forEach((d) => hooks.scheduleAnalyze(d, 0))), (e) => toast(String(e), true));
}

async function configureInspections() {
  const disabled = (await invoke('settings_get', { key: 'disabled_inspections' }).catch(() => [])) || [];
  const all = ['security', 'bug', 'style', 'performance', 'concurrency', 'naming', 'complexity', 'secret-password', 'loose-equality', 'bool-comparison', 'http-url', 'weak-hash', 'debug-left', 'sleep-in-loop', 'thread-unsafe-global', 'insecure-random', 'empty-catch', 'assign-in-condition'];
  const code = await quickPick([...new Set([...all, ...disabled])].map((c) => ({ label: `${disabled.includes(c) ? '○' : '●'} ${c}`, detail: disabled.includes(c) ? 'disabled' : 'enabled', value: c })), 'Toggle inspection');
  if (code) toggleInspection(code, !disabled.includes(code));
}

async function moveWithRefactor(from, to) {
  await hooks.saveAll?.();
  const r = await call('refactor_move', { from, to, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  const norm = (p) => p.replace(/\\/g, '/');
  const reopen = [];
  for (const [o, n] of r.moved) {
    const doc = [...state.docs.values()].find((d) => norm(d.path) === norm(o));
    if (doc) {
      const active = activeTab()?.doc === doc;
      for (const t of [...doc.tabs]) hooks.removeTab(t);
      state.docs.delete(doc.path);
      reopen.push([n, active]);
    }
  }
  for (const p of r.changed) {
    const doc = [...state.docs.values()].find((d) => norm(d.path) === norm(p));
    if (doc) E.reloadDoc(doc, (await invoke('read_file', { path: doc.path })).text);
  }
  state.files = null;
  hooks.renderTree?.();
  for (const [n, active] of reopen) await hooks.openFile(n, undefined, undefined, undefined);
  toast(`Moved ${r.moved.length} file(s); updated references in ${r.changed.filter((p) => !r.moved.some(([, n]) => norm(n) === norm(p))).length} file(s).`);
}

async function moveRefactor() {
  const t = activeTab();
  const from = t?.doc?.path || (await prompt('File or folder to move', state.root ? state.root + '/' : ''));
  if (!from) return;
  const to = await prompt(`Move ${rel(from)} to`, from);
  if (!to || to === from) return;
  moveWithRefactor(from, to);
}

async function qualityScan(category) {
  if (!state.root) return toast('Open a folder first.');
  resultsPanel(`Scanning project${category ? ' (' + category + ')' : ''}…`, []);
  const r = await call('code_quality_scan', { category: category || null, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  const [issues, env] = r;
  const byFile = new Map();
  for (const f of issues) (byFile.get(f.path) || byFile.set(f.path, []).get(f.path)).push(f);
  const icon = { error: '⛔', warning: '⚠', info: 'ℹ' };
  resultsPanel(
    `${issues.length} issue(s) in ${byFile.size} file(s)${env.length ? ` · ${env.length} sensitive file warning(s)` : ''}`,
    [...env.map((m) => el('div', { class: 'item sev-error' }, `⛔ ${m}`)), ...fileRows([...byFile], (p, f) => el('div', { class: 'item mono', onclick: () => hooks.openFile(p, f.line, f.col, 0) }, `${icon[f.severity] || ''} ${f.line}:${f.col}  [${f.code}] ${f.message}`))],
  );
}

async function findDuplicates(fileOnly) {
  if (!state.root) return toast('Open a folder first.');
  const t = activeTab();
  if (fileOnly && !t?.doc) return toast('Open a file first.');
  resultsPanel('Looking for duplicated code…', []);
  const groups = await call('code_duplicates', { path: fileOnly ? t.doc.path : null, buffers: E.openBuffers(), minTokens: null }).catch(() => null);
  if (!groups) return;
  const rows = groups.flatMap((g, i) => {
    const [a, b] = g.locations;
    return [
      el('div', { class: 'ref-file' }, `#${i + 1} · ${g.lines} lines · ${g.locations.length} copies`, el('a', { class: 'small', style: 'margin-left:12px;cursor:pointer', onclick: async () => {
        const read = async (l) => (await hooks.getDoc(l.path)).text().split('\n').slice(l.start_line - 1, l.end_line).join('\n');
        hooks.compareTexts(await read(a), await read(b), `${rel(a.path)}:${a.start_line}`, `${rel(b.path)}:${b.start_line}`, await hooks.getDoc(a.path));
      } }, 'Compare first two')),
      ...g.locations.map((l) => el('div', { class: 'item mono', title: g.preview, onclick: () => hooks.openFile(l.path, l.start_line, 1, 0) }, `${rel(l.path)}:${l.start_line}-${l.end_line}`)),
    ];
  });
  resultsPanel(groups.length ? `${groups.length} duplicated fragment(s)` : 'No duplicated code found.', rows);
}

function locRow(label, loc) {
  return el('div', { class: 'item mono', onclick: () => loc && hooks.openFile(loc.path, loc.line, loc.col, 0) }, label, loc ? el('span', { class: 'detail' }, `  ${rel(loc.path)}:${loc.line}`) : el('span', { class: 'detail' }, '  (not in project)'));
}

async function callHierarchy(name = null) {
  const c = name ? { path: '', language: null, text: '', head: 0 } : editorCtx();
  if (!c) return;
  const dir = await quickPick([{ label: 'Callers (incoming calls)', value: 'in' }, { label: 'Callees (outgoing calls)', value: 'out' }], 'Call hierarchy');
  if (!dir) return;
  const args = { path: c.path, language: c.language, text: c.text, offset: c.head, name };
  if (dir === 'in') {
    resultsPanel('Searching callers…', []);
    const r = await call('hierarchy_callers', { ...args, buffers: E.openBuffers() }).catch(() => null);
    if (!r) return;
    const total = r.callers.reduce((n, x) => n + x.calls.length, 0);
    resultsPanel(
      `${r.name} ← ${r.callers.length} caller(s), ${total} call site(s)`,
      r.callers.flatMap((x) => [
        el('div', { class: 'ref-file', style: 'cursor:pointer', title: 'Show callers of ' + x.name, onclick: () => x.name !== '(top level)' && callHierarchyFor(x.name) }, `ƒ ${x.name}  `, el('span', { class: 'detail' }, `${rel(x.path)}:${x.line}`)),
        ...x.calls.map((s) => el('div', { class: 'item mono', onclick: () => hooks.openFile(x.path, s.line, s.col, r.name.length) }, `${s.line}:${s.col}  ${s.line_text}`)),
      ]),
    );
  } else {
    const r = await call('hierarchy_callees', args).catch(() => null);
    if (!r) return;
    resultsPanel(`${r.name} → ${r.callees.length} callee(s)`, r.callees.map((x) => locRow(`${x.member ? '.' : ''}${x.name}${x.count > 1 ? ` ×${x.count}` : ''}`, x.defs[0])));
  }
}

async function callHierarchyFor(name) {
  const r = await call('hierarchy_callers', { path: '', language: null, text: '', offset: 0, name, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  resultsPanel(
    `${r.name} ← ${r.callers.length} caller(s)`,
    r.callers.flatMap((x) => [
      el('div', { class: 'ref-file', style: 'cursor:pointer', onclick: () => x.name !== '(top level)' && callHierarchyFor(x.name) }, `ƒ ${x.name}  `, el('span', { class: 'detail' }, `${rel(x.path)}:${x.line}`)),
      ...x.calls.map((s) => el('div', { class: 'item mono', onclick: () => hooks.openFile(x.path, s.line, s.col, r.name.length) }, `${s.line}:${s.col}  ${s.line_text}`)),
    ]),
  );
}

async function typeHierarchy(name = null) {
  const c = name ? { path: '', language: null, text: '', head: 0 } : editorCtx();
  if (!c) return;
  resultsPanel('Building type hierarchy…', []);
  const r = await call('hierarchy_types', { path: c.path, language: c.language, text: c.text, offset: c.head, name, buffers: E.openBuffers() }).catch(() => null);
  if (!r) return;
  resultsPanel(`Type hierarchy of ${r.name}`, [
    el('div', { class: 'ref-file' }, `Supertypes (${r.supertypes.length})`),
    ...r.supertypes.map((s) => el('div', {}, locRow(`▲ ${s.name}`, s.defs[0]), el('span', { class: 'detail', style: 'cursor:pointer', onclick: () => typeHierarchy(s.name) }, '  ⤷ expand'))),
    el('div', { class: 'ref-file' }, `Subtypes (${r.subtypes.length})`),
    ...r.subtypes.map((s) => el('div', {}, locRow(`▼ ${s.name} (${s.kind})`, s), el('span', { class: 'detail', style: 'cursor:pointer', onclick: () => typeHierarchy(s.name) }, '  ⤷ expand'))),
  ]);
}

async function refactorMenu() {
  const c = editorCtx();
  if (!c) return;
  const items = [
    ['editor.rename', 'Rename…'],
    ['refactor.extractVariable', 'Extract Variable…'],
    ['refactor.extractMethod', 'Extract Method…'],
    ['refactor.introduceConstant', 'Introduce Constant…'],
    ['refactor.introduceParameter', 'Introduce Parameter…'],
    ['refactor.changeSignature', 'Change Signature…'],
    ['refactor.extractField', 'Extract Field…'],
    ['refactor.inlineMethod', 'Inline Method'],
    ['refactor.changeVisibility', 'Change Visibility…'],
    ['refactor.changeReturnType', 'Change Return Type…'],
    ['refactor.extractInterface', 'Extract Interface / Trait…'],
    ['refactor.extractSuperclass', 'Extract Superclass…'],
    ['refactor.extractDelegate', 'Extract Delegate…'],
    ['refactor.typeMigration', 'Type Migration…'],
    ['refactor.replaceInheritance', 'Replace Inheritance with Delegation…'],
    ['refactor.pullUp', 'Pull Members Up…'],
    ['refactor.pushDown', 'Push Members Down…'],
    ['refactor.parameterObject', 'Introduce Parameter Object…'],
    ['refactor.convertLambda', 'Convert Lambda / Function…'],
    ['refactor.move', 'Move File / Folder…'],
    ['refactor.renameFile', 'Rename File…'],
    ['refactor.inlineVariable', 'Inline Variable'],
    ['refactor.safeDelete', 'Safe Delete…'],
    ['code.generate', 'Generate…'],
    ['code.optimizeImports', 'Optimize Imports'],
    ['editor.format', 'Reformat Code'],
  ];
  const server = await lspRefactorActions(c);
  const id = await quickPick([...server, ...items.map(([value, label]) => ({ label, value }))], 'Refactor this');
  if (typeof id === 'function') id();
  else if (id) hooks.runCommandBase(id);
}

async function findInFiles(replace) {
  const t = activeTab();
  const sel = t?.view ? t.view.state.sliceDoc(t.view.state.selection.main.from, t.view.state.selection.main.to) : '';
  const raw = await prompt(replace ? 'Replace in files — search (prefix re: for regex, add  in:*.ts  to filter)' : 'Find in files (prefix re: for regex, add  in:*.ts  to filter)', sel.includes('\n') ? '' : sel);
  if (!raw) return;
  const include = [...raw.matchAll(/\s+in:(\S+)/g)].map((m) => m[1]);
  let pattern = raw.replace(/\s+in:\S+/g, '');
  const regex = pattern.startsWith('re:');
  if (regex) pattern = pattern.slice(3);
  const query = { pattern, regex, case_sensitive: /[A-Z]/.test(pattern), whole_word: false, include, exclude: [], max_results: 5000 };
  const buffers = E.openBuffers();
  if (replace) {
    const replacement = await prompt(`Replace “${pattern}” with`, '');
    if (replacement === null) return;
    const res = await call('replace_text', { query, replacement, only: null, buffers }).catch(() => null);
    if (!res?.length) return toast('Nothing to replace.');
    const total = res.reduce((n, r) => n + r.count, 0);
    if ((await confirmDialog(`Replace ${total} occurrence(s) in ${res.length} file(s)?`, ['Replace', 'Cancel'])) !== 'Replace') return;
    for (const r of res) {
      const doc = state.docs.get(r.path);
      if (doc) E.docDispatch(doc, { changes: { from: 0, to: doc.state.doc.length, insert: r.text } });
      else await call('write_file', { path: r.path, text: r.text }).catch(() => null);
    }
    return toast(`Replaced ${total} occurrence(s) in ${res.length} file(s). Open files are modified but not saved.`);
  }
  const res = await call('search_text', { query, buffers }).catch(() => null);
  if (!res) return;
  resultsPanel(
    `${res.total}${res.truncated ? '+' : ''} match(es) in ${res.files.length} file(s) · ${res.searched_files} searched`,
    fileRows(res.files.map((f) => [f.path, f.hits]), (p, h) =>
      el('div', { class: 'item mono', onclick: () => hooks.openFile(p, h.line, h.col, h.end16 - h.start16) }, `${h.line}:${h.col}  `, h.line_text.slice(0, h.match_start), el('mark', {}, h.line_text.slice(h.match_start, h.match_end)), h.line_text.slice(h.match_end)),
    ),
  );
}

async function showTodos() {
  const items = await call('todos', { words: [] }).catch(() => null);
  if (!items) return;
  const byFile = new Map();
  for (const it of items) (byFile.get(it.path) || byFile.set(it.path, []).get(it.path)).push(it);
  resultsPanel(`${items.length} TODO item(s)`, fileRows([...byFile], (p, it) => el('div', { class: 'item mono', onclick: () => hooks.openFile(p, it.line, it.col, it.kind.length) }, `${it.line}  ${it.kind}  ${it.text}`)));
}

async function localHistory(project) {
  const t = activeTab();
  const path = project ? null : t?.doc?.path;
  if (!project && !path) return toast('Open a file first.');
  const revs = await call('local_history_list', { path }).catch(() => null);
  if (!revs) return;
  if (!revs.length) return toast('No local history yet. Every save is recorded.');
  const pick = await quickPick(
    revs.map((r) => ({ label: r.action === 'label' ? `🏷 ${r.label}` : `${timeAgo(r.time / 1000)} · ${r.action}${project ? ' · ' + r.path : ''}`, detail: r.action === 'label' ? '' : `${r.size} bytes`, value: r })),
    project ? 'Project local history' : 'Local history — pick a revision to compare',
  );
  if (!pick || pick.action === 'label') return;
  const old = await call('local_history_content', { hash: pick.hash }).catch(() => null);
  if (old === null) return;
  const abs = project ? `${state.root}/${pick.path}` : path;
  const doc = state.docs.get(abs) || (await hooks.getDoc(abs).catch(() => null));
  const current = doc ? doc.text() : '';
  const act = await confirmDialog(`Revision from ${new Date(pick.time).toLocaleString()}`, ['Compare', 'Revert to this', 'Cancel']);
  if (act === 'Compare') hooks.compareTexts(old, current, 'Local history', 'Current', doc);
  if (act === 'Revert to this' && doc) E.docDispatch(doc, { changes: { from: 0, to: doc.state.doc.length, insert: old } });
}

async function putLabel() {
  const name = await prompt('Local history label');
  if (name) await call('local_history_label', { name }).then(() => toast('Label added.')).catch(() => {});
}

function statusItem() {
  let s = $('#sb-tools');
  if (!s) {
    s = el('span', { id: 'sb-tools', style: 'cursor:pointer', title: 'Tool suggestions', onclick: showSuggestions });
    $('#sb-job').after(s);
  }
  s.textContent = tools.suggestions.length ? `💡 ${tools.suggestions.length}` : '';
}

async function runTool(tool, file) {
  let confirmed = false;
  if (tool.confirm) {
    if ((await confirmDialog(`Run “${tool.command}”?`, ['Run', 'Cancel'])) !== 'Run') return;
    confirmed = true;
  }
  if (!tool.available) toast(`${tool.label}: the tool was not found on PATH; trying anyway.`, true);
  tools.suggestions = tools.suggestions.filter((s) => s.tool.id !== tool.id);
  statusItem();
  return call('toolset_run', { id: tool.id, file: file || null, confirmed }).catch(() => null);
}

async function showSuggestions() {
  if (!tools.suggestions.length) return toast('No suggestions right now.');
  const s = await quickPick(tools.suggestions.map((x) => ({ label: x.tool.label, description: x.reason, detail: x.tool.confirm ? 'asks first' : '', value: x })), 'Suggested tools');
  if (s) runTool(s.tool, activeTab()?.doc?.path);
}

async function suggest(event, extra = {}) {
  if (!state.root) return;
  const list = await invoke('toolsets_suggest', { event, file: extra.file || null, output: extra.output || null }).catch(() => []);
  const auto = settings().auto_tools !== false;
  for (const s of list) {
    if (auto && s.auto && (event === 'open' || event === 'output')) {
      toast(`Running ${s.tool.label} — ${s.reason}`);
      runTool(s.tool, extra.file);
      continue;
    }
    if (!tools.suggestions.some((x) => x.tool.id === s.tool.id)) tools.suggestions.push(s);
  }
  if (event === 'save' || event === 'file_open') tools.suggestions = tools.suggestions.filter((x) => !x.tool.file_scoped || list.some((l) => l.tool.id === x.tool.id));
  statusItem();
  if (list.length && event !== 'save' && event !== 'file_open') toast(`💡 ${list[0].reason}: ${list[0].tool.label}`, false, 6000);
}

async function pickTool() {
  if (!state.root) return toast('Open a folder first.');
  if (!tools.sets.length) tools.sets = await call('toolsets_detect', {}).catch(() => []);
  const file = activeTab()?.doc?.path;
  const ext = (file?.match(/\.([^./\\]+)$/)?.[1] || '').toLowerCase();
  const items = [];
  for (const s of tools.sets)
    for (const t of s.tools) {
      if (t.file_scoped && (!file || !t.exts.includes(ext) || (t.tests_only && !TEST_RE.test(file)))) continue;
      items.push({ label: t.label, description: `${s.ide}${s.cwd ? ' · ' + s.cwd : ''}`, detail: t.available ? t.category : 'not installed', value: t });
    }
  if (!items.length) return toast('No project toolsets were detected.');
  const t = await quickPick(items, `Run a tool (${tools.sets.map((s) => s.ide).join(', ')})`);
  if (t) runTool(t, file);
}

async function selectKeymap() {
  const names = [['cascade-ide', 'Cascade IDE (default)'], ['vscode', 'VS Code'], ['jetbrains', 'JetBrains (IntelliJ, PyCharm, WebStorm…)']];
  const cur = settings().keymap || 'cascade-ide';
  const name = await quickPick(names.map(([value, label]) => ({ label: (value === cur ? '● ' : '') + label, value })), 'Keymap');
  if (!name) return;
  await call('set_keymap', { name }).catch(() => null);
  await hooks.runCommandBase('settings.reload');
}

const COMMANDS = {
  'refactor.menu': refactorMenu,
  'refactor.extractVariable': extractVariable,
  'refactor.extractMethod': extractMethod,
  'refactor.inlineVariable': inlineVariable,
  'refactor.safeDelete': safeDelete,
  'code.generate': generate,
  'code.optimizeImports': optimizeImports,
  'code.inspect': inspectProject,
  'hierarchy.calls': () => callHierarchy(),
  'hierarchy.types': () => typeHierarchy(),
  'search.findInFiles': () => findInFiles(false),
  'search.replaceInFiles': () => findInFiles(true),
  'todo.show': showTodos,
  'localHistory.show': () => localHistory(false),
  'localHistory.showProject': () => localHistory(true),
  'localHistory.label': putLabel,
  'tools.run': pickTool,
  'tools.suggestions': showSuggestions,
  'tools.refresh': async () => {
    tools.sets = await call('toolsets_detect', { refresh: true }).catch(() => []);
    toast(`Detected: ${tools.sets.map((s) => `${s.ide}${s.cwd ? ' (' + s.cwd + ')' : ''}`).join(', ') || 'nothing'}`);
    suggest('open');
  },
  'keymap.select': selectKeymap,
  'editor.keyMode': async () => {
    const m = await quickPick([{ label: 'Default', value: 'default' }, { label: 'Vim (normal/insert/visual modes, :w, registers, macros)', value: 'vim' }, { label: 'Emacs', value: 'emacs' }], 'Editor key mode');
    if (!m) return;
    await invoke('settings_set', { key: 'editor', value: { ...(await invoke('settings_get', { key: 'editor' })), key_mode: m } }).catch((e) => toast(String(e), true));
    await hooks.loadConfig?.();
    E.applyKeyMode(m);
    toast(`Key mode: ${m}`);
  },
  'editor.toggleVim': async () => {
    const next = state.keyMode === 'vim' ? 'default' : 'vim';
    await invoke('settings_set', { key: 'editor', value: { ...(await invoke('settings_get', { key: 'editor' })), key_mode: next } }).catch(() => {});
    await hooks.loadConfig?.();
    E.applyKeyMode(next);
    toast(next === 'vim' ? 'Vim mode on.' : 'Vim mode off.');
  },
  'refactor.changeSignature': changeSignature,
  'refactor.move': moveRefactor,
  'refactor.inlineMethod': inlineMethod,
  'refactor.changeVisibility': changeVisibility,
  'refactor.changeReturnType': changeReturnType,
  'refactor.extractInterface': () => extractType(false),
  'refactor.extractDelegate': extractDelegate,
  'refactor.typeMigration': typeMigration,
  'refactor.replaceInheritance': replaceInheritance,
  'hierarchy.methods': methodHierarchy,
  'refactor.extractSuperclass': () => extractType(true),
  'refactor.pullUp': () => moveMembers('up'),
  'refactor.pushDown': () => moveMembers('down'),
  'refactor.parameterObject': parameterObject,
  'refactor.convertLambda': convertLambda,
  'refactor.extractField': extractField,
  'refactor.renameFile': async () => {
    const t = activeTab();
    if (!t?.doc) return toast('Open a file first.');
    const name = await prompt('Rename file to', t.doc.path.split(/[\\/]/).pop());
    if (name) moveWithRefactor(t.doc.path, t.doc.path.replace(/[^\\/]*$/, name));
  },
  'refactor.introduceParameter': introduceParameter,
  'refactor.introduceConstant': introduceConstant,
  'code.quickFix': quickFix,
  'code.analyzeProject': () => qualityScan(null),
  'security.scanProject': () => qualityScan('security'),
  'security.auditDependencies': () => call('security_audit').catch(() => {}),
  'code.configureInspections': configureInspections,
  'code.findDuplicates': () => findDuplicates(false),
  'code.findDuplicatesInFile': () => findDuplicates(true),
  ...terminalCommands(),
  ...httpCommands(),
  ...testCommands(),
  ...vcsCommands(),
  ...scratchCommands(),
  ...utilCommands(),
  ...diffCommands(),
  ...diagramCommands(),
  ...editingCommands(),
  ...navCommands(),
  ...lensCommands(),
  ...extrasCommands(),
  ...forgeCommands(),
  ...lspCommands(),
  ...webCommands(),
  ...dbToolCommands(),
  ...settingsCommands(),
  ...jvmCommands(),
  ...pluginCommands(),
  ...injectCommands(),
  ...endpointCommands(),
  ...databaseCommands(),
  ...debugCommands(),
  ...profilerCommands(),
  ...structuralCommands(),
  ...projectCommands(),
};

function chain(name, fn) {
  const prev = hooks[name];
  hooks[name] = (...a) => {
    const r = prev?.(...a);
    fn(...a);
    return r;
  };
}

(hooks.modules ||= []).push(async () => {
  hooks.moveWithRefactor = moveWithRefactor;
  setupHttp();
  setupTests();
  setupVcs();
  setupLenses();
  setupExtras();
  setupLsp();
  setupDatabase();
  setupPlugins();
  setupInject();
  setupI18n();
  setupA11y();
  hooks.openSettingsUi = () => openSettings();
  hooks.lspRename = lspRename;
  hooks.lspFormat = lspFormat;
  setupDiffs();
  setupEditing();
  setupNav();
  setupDebugger();
  const prevRun = hooks.runCommand;
  hooks.runCommand = async (id) => {
    if (COMMANDS[id]) {
      await COMMANDS[id]();
      return true;
    }
    return prevRun ? prevRun(id) : undefined;
  };
  chain('onWorkspace', async () => {
    tools.suggestions = [];
    tools.sets = await invoke('toolsets_detect', {}).catch(() => []);
    suggest('open');
  });
  chain('onSaved', (doc) => doc?.path && suggest('save', { file: doc.path }));
  listen('job-output', ({ payload }) => {
    const buf = (tools.output.get(payload.id) || '') + payload.lines.map(([, l]) => l).join('\n') + '\n';
    tools.output.set(payload.id, buf.length > 65536 ? buf.slice(-65536) : buf);
  });
  listen('job-exit', ({ payload }) => {
    const out = tools.output.get(payload.id);
    tools.output.delete(payload.id);
    if (payload.code !== 0 && out) suggest('output', { output: out });
  });
});
