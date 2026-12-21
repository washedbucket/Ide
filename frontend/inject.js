// This file highlights code that is written inside another language. A SQL, HTML or CSS string inside a program is found, coloured with the right rules, and offered completion. It works on the editor's syntax tree and marks the injected parts with decorations.
//
//
// - `STRING_NODE`, `SQL_START`, `MARKER`, `TAG`: patterns that decide when a string holds SQL, HTML or CSS.
// - `SQL_KW`: SQL keywords used for highlighting.
// - `tokenizeSql`, `tokenizeHtml`, `tokenizeCss`: split the injected text into coloured tokens.
// - `injections(st, from, to)`: finds the injected regions in a document.
// - `build`, `scheduleCheck`, `check`, `highlighter`: rebuild the decorations after edits, with a delay.
// - `injectedCompletion`: completion for the injected language.
// - `setupInject` and `injectCommands`: start the feature and register its commands.

import { state, hooks, invoke, toast, quickPick, activeTab } from './core.js';
import * as E from './editor.js';

const { Decoration, ViewPlugin } = E.CM.view;
const L = E.CM.language;
const RangeSetBuilder = E.CM.state.RangeSetBuilder;

const STRING_NODE = /^(String|TemplateString|StringLiteral|TextBlock|RawString|FormatString|string|string-2|StringContent|CharLiteral)$/;
const SQL_START = /^\s*(select|insert\s+into|update\s+\w|delete\s+from|with\s+\w+\s+as|create\s+(table|index|view|unique)|alter\s+table|drop\s+(table|index|view)|merge\s+into|replace\s+into)\b/i;
const MARKER = /(?:language\s*=\s*|\/\*\s*)(sql|html|css)\b/i;
const TAG = /\b(sql|html|css)\s*$/i;

const SQL_KW = new Set('select from where and or not null is in exists between like ilike insert into values update set delete join inner left right full outer cross on as group by order having limit offset union all distinct case when then else end create table index view drop alter add column primary key foreign references default unique check constraint with recursive returning asc desc count sum avg min max coalesce cast true false over partition window lateral using natural fetch first next rows only top begin commit rollback'.split(' '));

const marks = {};
for (const k of ['kw', 'str', 'num', 'com', 'param', 'tag', 'attr', 'prop']) marks[k] = Decoration.mark({ class: `inj-${k}` });

function tokenizeSql(text, base, out) {
  const re = /(--[^\n]*|\/\*[\s\S]*?\*\/)|('(?:[^']|'')*'?)|(\b\d+(?:\.\d+)?\b)|([?]|\$\d+|:[A-Za-z_]\w*|%\(?\w*\)?s|%s)|([A-Za-z_][\w$]*)/g;
  for (let m; (m = re.exec(text)); ) {
    const kind = m[1] ? 'com' : m[2] ? 'str' : m[3] ? 'num' : m[4] ? 'param' : m[5] && SQL_KW.has(m[5].toLowerCase()) ? 'kw' : null;
    if (kind) out.push([base + m.index, base + m.index + m[0].length, kind]);
  }
}

function tokenizeHtml(text, base, out) {
  const re = /(<!--[\s\S]*?-->)|(<\/?[A-Za-z][\w:-]*)|([A-Za-z_:][\w:.-]*)(?==)|("[^"]*"|'[^']*')/g;
  for (let m; (m = re.exec(text)); ) {
    const kind = m[1] ? 'com' : m[2] ? 'tag' : m[3] ? 'attr' : m[4] ? 'str' : null;
    if (kind) out.push([base + m.index, base + m.index + m[0].length, kind]);
  }
}

function tokenizeCss(text, base, out) {
  const re = /(\/\*[\s\S]*?\*\/)|([\w-]+)(?=\s*:)|("[^"]*"|'[^']*')|(#[0-9a-fA-F]{3,8}\b|\b\d+(?:\.\d+)?(?:px|em|rem|%|vh|vw|s|ms)?\b)/g;
  for (let m; (m = re.exec(text)); ) {
    const kind = m[1] ? 'com' : m[2] ? 'prop' : m[3] ? 'str' : m[4] ? 'num' : null;
    if (kind) out.push([base + m.index, base + m.index + m[0].length, kind]);
  }
}

function contentRange(text) {
  const open = /^[a-zA-Z]{0,3}(r#*"|"""|'''|"|'|`)/.exec(text);
  if (!open) return null;
  let q = open[1];
  let close = q;
  if (q.startsWith('r')) close = '"' + '#'.repeat(q.length - 2);
  const start = open[0].length;
  const end = text.endsWith(close) && text.length - close.length >= start ? text.length - close.length : text.length;
  return [start, end];
}

export function injections(st, from = 0, to = st.doc.length) {
  const out = [];
  L.syntaxTree(st).iterate({
    from,
    to,
    enter: (n) => {
      if (!STRING_NODE.test(n.name)) return;
      const raw = st.sliceDoc(n.from, n.to);
      const r = contentRange(raw);
      if (!r) return false;
      const start = n.from + r[0];
      const end = n.from + r[1];
      const body = st.sliceDoc(start, end);
      const before = st.sliceDoc(Math.max(0, n.from - 80), n.from);
      const prevLine = st.doc.lineAt(n.from).number > 1 ? st.doc.line(st.doc.lineAt(n.from).number - 1).text : '';
      let lang = TAG.exec(before)?.[1] || (MARKER.exec(before.split('\n').pop() || '') || MARKER.exec(prevLine))?.[1];
      if (!lang && SQL_START.test(body)) lang = 'sql';
      if (lang) out.push({ lang: lang.toLowerCase(), from: start, to: end, text: body });
      return false;
    },
  });
  return out;
}

function build(view) {
  const toks = [];
  for (const { from, to } of view.visibleRanges) {
    for (const inj of injections(view.state, from, to)) {
      (inj.lang === 'sql' ? tokenizeSql : inj.lang === 'html' ? tokenizeHtml : tokenizeCss)(inj.text, inj.from, toks);
    }
  }
  toks.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const b = new RangeSetBuilder();
  let last = -1;
  for (const [f, t, k] of toks) {
    if (f < last || t <= f) continue;
    b.add(f, t, marks[k]);
    last = t;
  }
  return b.finish();
}

const timers = new WeakMap();
function scheduleCheck(view) {
  const doc = view.state.facet(E.docFacet);
  if (!doc?.path) return;
  clearTimeout(timers.get(doc));
  timers.set(doc, setTimeout(() => check(doc, view.state), 700));
}

async function check(doc, st) {
  const sqls = injections(st).filter((i) => i.lang === 'sql');
  const had = (doc.diag.inj || []).length;
  if (!sqls.length && !had) return;
  const ses = await hooks.dbStringSession?.(false);
  const out = [];
  if (ses?.session != null) {
    for (const inj of sqls.slice(0, 200)) {
      if (/\$\{|\{[\w.]*\}|%\(/.test(inj.text)) continue;
      const found = await invoke('db_check_sql', { session: ses.session, sql: inj.text }).catch(() => []);
      for (const f of found) {
        const pos = inj.from + f.offset;
        const line = st.doc.lineAt(pos);
        out.push({ line: line.number, column: pos - line.from + 1, length: f.length, severity: 'warning', code: 'sql', message: `${f.message} in ${ses.name}` });
      }
    }
  }
  doc.diag.inj = out;
  if (out.length || had) {
    E.pushDiagnostics(doc);
    hooks.renderProblems?.();
  }
}

const highlighter = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.decorations = build(view);
      scheduleCheck(view);
    }
    update(u) {
      if (u.docChanged || u.viewportChanged || L.syntaxTree(u.startState) !== L.syntaxTree(u.state)) this.decorations = build(u.view);
      if (u.docChanged) scheduleCheck(u.view);
    }
  },
  { decorations: (v) => v.decorations },
);

async function injectedCompletion(ctx) {
  const inj = injections(ctx.state, Math.max(0, ctx.pos - 1), ctx.pos).find((i) => i.lang === 'sql' && ctx.pos >= i.from && ctx.pos <= i.to);
  if (!inj) return null;
  const word = ctx.matchBefore(/[\w$.]+/);
  if (!ctx.explicit && !word) return null;
  const ses = await hooks.dbStringSession?.(false);
  const r = await invoke('db_complete', { session: ses?.session ?? null, sql: inj.text, offset: ctx.pos - inj.from, dialect: ses?.dialect || null }).catch(() => null);
  if (!r || ctx.aborted || !r.items?.length) return null;
  const type = { table: 'class', view: 'class', column: 'property', keyword: 'keyword', function: 'function', schema: 'namespace' };
  return { from: inj.from + r.start, options: r.items.map((i) => ({ label: i.label, type: type[i.kind] || 'text', detail: i.detail || undefined, apply: i.insert || i.label })), validFor: /^[\w$]*$/ };
}

export function setupInject() {
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), E.CM.state.Prec.highest(highlighter)];
  hooks.injectedCompletion = injectedCompletion;
}

export function injectCommands() {
  return {
    'sql.chooseSource': async () => {
      const r = await hooks.dbStringSession?.(true);
      if (!r) return;
      toast(`SQL in strings now uses ${r.name}.`);
      for (const d of state.docs.values()) for (const t of d.tabs || []) if (t.view) scheduleCheck(t.view);
    },
    'sql.injectionsHere': () => {
      const view = activeTab()?.view;
      if (!view) return toast('Open a file first.');
      const list = injections(view.state);
      if (!list.length) return toast('No embedded SQL, HTML or CSS found in this file.');
      quickPick(list.map((i) => ({ label: `${i.lang.toUpperCase()}  line ${view.state.doc.lineAt(i.from).number}`, detail: i.text.trim().slice(0, 80), value: i })), 'Embedded languages').then((i) => i && view.dispatch({ selection: { anchor: i.from, head: i.to }, scrollIntoView: true }));
    },
  };
}
