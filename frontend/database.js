// This file is the database explorer panel. It lists database sources, connects to them, and shows their schemas, tables and views in a tree. From the tree the user can view table data in a grid, edit rows, export or import tables, rename tables, show DDL, open a SQL console, and draw an entity relationship diagram.
//
//
// - `db`: the panel state with sources, drivers, open connections and catalogs.
// - `loadSources`, `connect`, `disconnect`, `catalog`: load the source list and manage connections and their catalogs.
// - `render` and `node`: draw the tree.
// - `sourceMenu`, `schemaMenu`, `tableMenu`: context menus for sources, schemas and tables.
// - `showDdl`, `template`: show the create statement and build query templates.
// - `renameTable`, `exportTable`, `importTable`: table management actions.
// - `grid`: the result grid, with optional editing that uses key columns.
// - `console_`: the SQL console tab.
// - `tableData`: opens a paged view of table rows.
// - `erDiagram`: draws the entity relationship diagram of a schema.

import { $, state, hooks, invoke, toast, el, rel, quickPick, prompt, confirmDialog, dialog, showMenu, settings } from './core.js';
import * as E from './editor.js';
import { renderGraph } from './diagram.js';

const db = { sources: [], drivers: [], conns: new Map(), open: new Set(), catalogs: new Map(), filter: '' };

function fail(e) {
  toast(String(e), true, 9000);
  return null;
}

function cellText(v) {
  if (v === null || v === undefined) return null;
  if (typeof v === 'object') return v.$bytes != null ? `0x${v.$bytes}${v.len > v.$bytes.length / 2 ? '…' : ''}` : JSON.stringify(v);
  return String(v);
}

function kindLabel(s) {
  const d = db.drivers.find((x) => x.kind === s.kind && (x.flavor || '') === (s.options?.flavor || ''));
  return d?.name || s.kind;
}

async function loadSources() {
  const [r, drivers] = await Promise.all([invoke('db_sources').catch(() => ({ sources: [] })), invoke('db_drivers').catch(() => [])]);
  db.sources = r.sources || [];
  db.drivers = drivers || [];
  for (const e of r.errors || []) toast(e, true);
  render();
}

async function connect(src) {
  if (db.conns.has(src.id)) return db.conns.get(src.id);
  let info = await invoke('db_connect', { id: src.id }).catch((e) => e);
  if (typeof info === 'string') {
    if (!/password|auth|denied|login|credential|SCRAM|28P01|1045/i.test(info) && src.kind !== 'mongo') return fail(info);
    const input = el('input', { type: 'password', autocomplete: 'off' });
    const keep = el('label', { class: 'small' }, el('input', { type: 'checkbox' }), ' Save in the system keychain');
    if ((await dialog(`Password for ${src.name || src.id}`, el('div', {}, el('div', { class: 'small muted' }, info.slice(0, 200)), input, keep), ['Connect', 'Cancel'])) !== 'Connect') return null;
    info = await invoke('db_connect', { id: src.id, password: input.value }).catch(fail);
    if (!info) return null;
    if (keep.querySelector('input').checked) invoke('credential_set', { name: `db:${src.id}`, kind: 'database', secret: input.value }).catch(() => {});
  }
  const conn = { ...info, id: info.session, src };
  db.conns.set(src.id, conn);
  render();
  return conn;
}

async function disconnect(src) {
  const c = db.conns.get(src.id);
  if (c) await invoke('db_disconnect', { session: c.id }).catch(() => {});
  db.conns.delete(src.id);
  for (const k of [...db.catalogs.keys()]) if (k.startsWith(src.id + '|')) db.catalogs.delete(k);
  render();
}

async function catalog(conn, schema, refresh = false) {
  const key = `${conn.src.id}|${schema}`;
  if (!refresh && db.catalogs.has(key)) return db.catalogs.get(key);
  const c = await invoke('db_catalog', { session: conn.id, schema, refresh }).catch(fail);
  const s = c?.schemas?.[0] || { tables: [], routines: [] };
  db.catalogs.set(key, s);
  return s;
}

function node(label, { depth = 0, icon = '', key, onClick, onMenu, detail, color, onDbl } = {}) {
  const open = key && db.open.has(key);
  return el('div', {
    class: 'db-node item',
    style: `padding-left:${6 + depth * 14}px;display:flex;gap:6px;align-items:center;cursor:pointer;white-space:nowrap`,
    onclick: async () => {
      if (key) open ? db.open.delete(key) : db.open.add(key);
      await onClick?.();
      render();
    },
    ondblclick: onDbl,
    oncontextmenu: (e) => (e.preventDefault(), onMenu?.(e)),
  }, el('span', { class: 'muted', style: 'width:10px' }, key ? (open ? '▾' : '▸') : ''), color ? el('span', { style: `width:8px;height:8px;border-radius:50%;background:${color}` }) : '', el('span', {}, `${icon} ${label}`), detail ? el('span', { class: 'muted small' }, detail) : '');
}

let renderQueued = false;
function render() {
  if (renderQueued) return;
  renderQueued = true;
  queueMicrotask(async () => {
    renderQueued = false;
    const host = $('#db-tree');
    if (!host) return;
    const rows = [];
    const f = db.filter.toLowerCase();
    for (const s of db.sources) {
      const conn = db.conns.get(s.id);
      const sk = `src:${s.id}`;
      rows.push(node(s.name || s.id, { key: sk, icon: conn ? '●' : '○', color: s.color || (s.production ? '#e06c75' : ''), detail: `${kindLabel(s)}${s.read_only ? ' · read-only' : ''}`, onClick: async () => db.open.has(sk) && !conn && (await connect(s)), onMenu: (e) => sourceMenu(e, s), onDbl: () => console_(s) }));
      if (!db.open.has(sk) || !conn) continue;
      if (s.kind === 'redis') {
        rows.push(node('Browse keys…', { depth: 1, icon: '🔑', onClick: () => redisBrowser(conn) }));
        continue;
      }
      for (const schema of conn.schemas || []) {
        const kk = `sch:${s.id}|${schema}`;
        rows.push(node(schema, { depth: 1, key: kk, icon: '▣', detail: schema === conn.current_schema ? 'default' : '', onMenu: (e) => schemaMenu(e, conn, schema) }));
        if (!db.open.has(kk)) continue;
        const cat = await catalog(conn, schema);
        const groups = [['table', 'Tables', '▦'], ['view', 'Views', '◫'], ['other', 'Other', '▤']];
        for (const [g, label, icon] of groups) {
          const list = cat.tables.filter((t) => (g === 'other' ? !['table', 'view'].includes(t.kind) : t.kind === g || (g === 'view' && /view/.test(t.kind)))).filter((t) => !f || t.name.toLowerCase().includes(f));
          if (!list.length) continue;
          const gk = `grp:${s.id}|${schema}|${g}`;
          rows.push(node(`${label} (${list.length})`, { depth: 2, key: gk, icon: '' }));
          if (!db.open.has(gk) && !f) continue;
          for (const t of list) {
            const tk = `tbl:${s.id}|${schema}|${t.name}`;
            rows.push(node(t.name, { depth: 3, key: tk, icon, detail: t.row_estimate != null ? `~${t.row_estimate}` : '', onMenu: (e) => tableMenu(e, conn, schema, t), onDbl: () => tableData(conn, schema, t.name) }));
            if (!db.open.has(tk)) continue;
            for (const c of t.columns) rows.push(node(c.name, { depth: 4, icon: c.primary_key ? '🔑' : '·', detail: `${c.data_type}${c.nullable ? '' : ' not null'}` }));
            for (const i of t.indexes || []) rows.push(node(i.name, { depth: 4, icon: '⚡', detail: `${i.unique ? 'unique ' : ''}(${i.columns.join(', ')})` }));
            for (const fk of t.foreign_keys || []) rows.push(node(fk.name || fk.columns.join(','), { depth: 4, icon: '↗', detail: `→ ${fk.ref_table}(${fk.ref_columns.join(', ')})` }));
          }
        }
        if (cat.routines?.length) {
          const rk = `rt:${s.id}|${schema}`;
          rows.push(node(`Routines (${cat.routines.length})`, { depth: 2, key: rk }));
          if (db.open.has(rk)) for (const r of cat.routines) rows.push(node(r.name, { depth: 3, icon: 'ƒ', detail: r.kind, onDbl: () => showDdl(conn, schema, r.name, r.kind) }));
        }
      }
    }
    host.replaceChildren(...rows, db.sources.length ? '' : el('div', { class: 'muted small', style: 'padding:10px' }, 'No data sources. Use + to add one, or detect them from the project.'));
  });
}

function sourceMenu(e, s) {
  const conn = db.conns.get(s.id);
  showMenu(e.clientX, e.clientY, [
    ['New Query Console', () => console_(s)],
    conn ? ['Disconnect', () => disconnect(s)] : ['Connect', () => connect(s)],
    conn ? ['Refresh', async () => ((conn.schemas = await invoke('db_schemas', { session: conn.id }).catch(() => conn.schemas)), [...db.catalogs.keys()].filter((k) => k.startsWith(s.id + '|')).forEach((k) => db.catalogs.delete(k)), render())] : null,
    conn ? ['Sessions / Processes', () => processes(conn)] : null,
    '-',
    ['Edit Data Source…', () => sourceForm(s)],
    ['Duplicate', () => sourceForm({ ...s, id: '', name: `${s.name || s.id} copy` })],
    ['Dump / Restore…', () => dump(s)],
    '-',
    ['Delete', async () => (await confirmDialog(`Delete data source ${s.name || s.id}?`, ['Delete', 'Cancel'])) === 'Delete' && invoke('db_source_delete', { id: s.id }).then(loadSources, fail)],
  ]);
}

function schemaMenu(e, conn, schema) {
  showMenu(e.clientX, e.clientY, [
    ['New Query Console', () => console_(conn.src, `-- ${schema}\n`)],
    ['Refresh', async () => (await catalog(conn, schema, true), render())],
    ['ER Diagram', () => erDiagram(conn, schema)],
    ['Search Data…', () => searchData(conn, schema)],
    ['Compare Schema With…', () => compareSchema(conn, schema)],
  ]);
}

function tableMenu(e, conn, schema, t) {
  showMenu(e.clientX, e.clientY, [
    ['Open Data', () => tableData(conn, schema, t.name)],
    ['Show DDL', () => showDdl(conn, schema, t.name, t.kind)],
    ['Select Statement', () => template(conn, schema, t.name, 'select')],
    ['Insert Statement', () => template(conn, schema, t.name, 'insert')],
    ['Update Statement', () => template(conn, schema, t.name, 'update')],
    '-',
    ['Export Data…', () => exportTable(conn, schema, t.name)],
    ['Import Data (CSV / XLSX)…', () => importTable(conn, schema, t.name)],
    ['Rename…', () => renameTable(conn, schema, t.name)],
    '-',
    ['Copy Name', () => navigator.clipboard?.writeText(t.name)],
  ]);
}

async function template(conn, schema, table, kind) {
  const sql = await invoke('db_template', { session: conn.id, schema, table, kind }).catch(fail);
  if (sql) console_(conn.src, sql);
}

async function showDdl(conn, schema, name, kind) {
  const ddl = await invoke('db_ddl', { session: conn.id, schema, name, kind }).catch(fail);
  if (ddl == null) return;
  hooks.openPage(`ddl:${conn.src.id}:${schema}.${name}`, `${name} DDL`, '📜', (dom) => {
    const host = el('div', { style: 'height:100%' });
    dom.replaceChildren(host);
    E.readonlyView(host, ddl, 'sql');
  });
}

async function renameTable(conn, schema, table) {
  const name = await prompt(`Rename ${table} to`, table);
  if (!name || name === table) return;
  const sql = await invoke('db_rename', { session: conn.id, schema, table, newName: name }).catch(fail);
  if (sql) console_(conn.src, `${sql};\n`);
}

async function exportTable(conn, schema, table) {
  const formats = await invoke('db_export_formats').catch(() => []);
  const fmt = await quickPick(formats.map((f) => ({ label: f.name, detail: f.ext, value: f })), 'Export format');
  if (!fmt) return;
  const { id, ext } = fmt;
  const path = await prompt('Save to', `${state.root || '.'}/${table}.${ext}`);
  if (!path) return;
  const r = await invoke('db_export', { session: conn.id, schema, table, format: id, path }).catch(fail);
  if (r) toast(`Exported ${r.rows} rows to ${rel(path)}${r.truncated ? ' (truncated)' : ''}.`);
}

async function importTable(conn, schema, table) {
  const path = await prompt('CSV, TSV or XLSX file', state.root ? state.root + '/' : '');
  if (!path) return;
  const r = await invoke('db_import', { session: conn.id, schema, table, path, header: true, create: false }).catch(fail);
  if (r) toast(`Imported ${r.rows} rows into ${table}.`), catalog(conn, schema, true).then(render);
}

function grid(result, { editable = false, keyColumns = [], onEdit } = {}) {
  const cols = result.columns || [];
  const rows = result.rows || [];
  let sortCol = -1;
  let asc = true;
  let shown = 500;
  const wrap = el('div', { class: 'db-grid', style: 'overflow:auto;flex:1;min-height:0' });
  const draw = () => {
    const order = rows.map((_, i) => i);
    if (sortCol >= 0) order.sort((a, b) => {
      const x = rows[a][sortCol];
      const y = rows[b][sortCol];
      if (x === y) return 0;
      if (x === null) return 1;
      if (y === null) return -1;
      return (typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y))) * (asc ? 1 : -1);
    });
    const head = el('tr', {}, el('th', { class: 'muted', style: 'position:sticky;top:0;background:var(--panel,#252526)' }, '#'), ...cols.map((c, i) => el('th', { title: c.type_name, style: 'position:sticky;top:0;background:var(--panel,#252526);text-align:left;padding:3px 8px;cursor:pointer;white-space:nowrap', onclick: () => ((asc = sortCol === i ? !asc : true), (sortCol = i), draw()) }, `${keyColumns.includes(c.name) ? '🔑 ' : ''}${c.name}${sortCol === i ? (asc ? ' ▲' : ' ▼') : ''}`, el('div', { class: 'muted small' }, c.type_name || ''))));
    const body = order.slice(0, shown).map((ri, n) => el('tr', { 'data-row': ri }, el('td', { class: 'muted small', style: 'padding:2px 6px' }, String(n + 1)), ...rows[ri].map((v, ci) => {
      const t = cellText(v);
      const td = el('td', { class: t === null ? 'muted' : '', style: `padding:2px 8px;white-space:nowrap;max-width:420px;overflow:hidden;text-overflow:ellipsis;${typeof v === 'number' ? 'text-align:right' : ''}`, title: t ?? 'NULL' }, t === null ? 'NULL' : t.length > 300 ? t.slice(0, 300) + '…' : t);
      if (editable) td.ondblclick = () => onEdit?.(ri, ci, td);
      else td.ondblclick = () => dialog(cols[ci].name, el('pre', { class: 'mono small', style: 'white-space:pre-wrap;max-height:60vh;overflow:auto' }, t ?? 'NULL'), ['Close', 'Copy']).then((b) => b === 'Copy' && navigator.clipboard?.writeText(t ?? ''));
      return td;
    })));
    const more = rows.length > shown ? el('tr', {}, el('td', { colspan: cols.length + 1, style: 'padding:6px' }, el('a', { style: 'cursor:pointer', onclick: () => ((shown += 1000), draw()) }, `Show more (${rows.length - shown} hidden)`))) : '';
    wrap.replaceChildren(el('table', { class: 'mono small', style: 'border-collapse:collapse;min-width:100%' }, el('thead', {}, head), el('tbody', {}, ...body, more)));
  };
  draw();
  return wrap;
}

async function copyAs(result) {
  const fmt = await quickPick(['csv', 'tsv', 'json', 'markdown', 'sql', 'html', 'text'].map((f) => ({ label: f, value: f })), 'Copy result as');
  if (!fmt) return;
  const text = await invoke('db_render', { result, format: fmt, table: 'result' }).catch(fail);
  if (text != null) navigator.clipboard?.writeText(text).then(() => toast('Copied.'));
}

function console_(src, initial = '') {
  const id = `dbconsole:${src.id}:${Date.now()}`;
  hooks.openPage(id, `${src.name || src.id} console`, '⌨', (dom) => {
    let conn = db.conns.get(src.id);
    const status = el('span', { class: 'muted small' }, conn ? `${conn.version || ''}` : 'not connected');
    const results = el('div', { style: 'flex:1;display:flex;flex-direction:column;min-height:0;border-top:1px solid var(--border,#333)' });
    const edHost = el('div', { style: 'height:40%;min-height:120px;overflow:auto' });
    const txBtn = el('button', { title: 'Auto-commit on/off' }, 'Auto-commit');
    const ensure = async () => (conn = db.conns.get(src.id) || (await connect(src)));
    const showResults = (r) => {
      const tabs = el('div', { class: 'row', style: 'gap:4px;padding:4px;flex-wrap:wrap' });
      const pane = el('div', { style: 'flex:1;display:flex;flex-direction:column;min-height:0' });
      const items = [...r.results.map((x, i) => ({ label: x.columns?.length ? `Result ${i + 1} (${x.rows.length}${x.truncated ? '+' : ''})` : `#${i + 1} ${x.affected ?? 0} row(s)`, show: () => pane.replaceChildren(x.columns?.length ? el('div', { style: 'display:flex;flex-direction:column;flex:1;min-height:0' }, el('div', { class: 'row small', style: 'gap:8px;padding:2px 6px' }, el('span', { class: 'muted' }, `${x.rows.length} row(s)${x.truncated ? ' (limit reached)' : ''} · ${x.elapsed_ms} ms`), el('a', { style: 'cursor:pointer', onclick: () => copyAs(x) }, 'Copy as…'), el('a', { style: 'cursor:pointer', onclick: () => exportResult(conn, x) }, 'Export…')), grid(x)) : el('div', { class: 'mono small', style: 'padding:8px' }, `${x.statement}\n→ ${x.affected ?? 0} row(s) affected · ${x.elapsed_ms} ms${(x.notices || []).map((n) => '\n' + n).join('')}`)) })), ...r.errors.map((e) => ({ label: `⚠ line ${e.line}`, show: () => pane.replaceChildren(el('pre', { class: 'mono small', style: 'color:var(--error,#f48771);padding:8px;white-space:pre-wrap' }, `${e.message}\n\n${e.statement}`)) }))];
      tabs.replaceChildren(...items.map((it) => el('button', { class: 'small', onclick: it.show }, it.label)), el('span', { class: 'muted small' }, `${r.elapsed_ms} ms${r.in_transaction ? ' · in transaction' : ''}`));
      results.replaceChildren(tabs, pane);
      (items.find((x) => x.label.startsWith('⚠')) || items[items.length - 1])?.show();
      txBtn.textContent = r.in_transaction ? 'In transaction' : conn?.auto_commit === false ? 'Manual commit' : 'Auto-commit';
    };
    const run = async (sql, confirmed = false) => {
      if (!sql.trim() || !(await ensure())) return;
      const params = await invoke('db_parameters', { sql, dialect: conn.dialect }).catch(() => []);
      const values = {};
      for (const p of params) {
        const v = await prompt(`Value for parameter ${p}`, '');
        if (v === null) return;
        values[p] = /^-?\d+(\.\d+)?$/.test(v) ? Number(v) : v;
      }
      status.textContent = 'running…';
      const r = await invoke('db_run', { session: conn.id, sql, options: { max_rows: settings().database?.max_rows || 500, params: values, confirmed, continue_on_error: false, no_auto_limit: false } }).catch(fail);
      status.textContent = conn.version || '';
      if (!r) return;
      if (r.needs_confirmation) {
        if ((await confirmDialog(r.needs_confirmation, ['Run', 'Cancel'])) === 'Run') return run(sql, true);
        return;
      }
      showResults(r);
    };
    const runCurrent = async (v) => {
      const sel = v.state.selection.main;
      const text = v.state.doc.toString();
      if (!sel.empty) return run(v.state.sliceDoc(sel.from, sel.to));
      const st = await invoke('db_statement_at', { sql: text, offset: sel.head, dialect: conn?.dialect || '' }).catch(() => null);
      run(st?.text || text);
    };
    const view = E.sqlEditor(edHost, initial, { complete: (sql, offset) => invoke('db_complete', { session: db.conns.get(src.id)?.id ?? null, sql, offset }), onRun: runCurrent, onRunAll: (v) => run(v.state.doc.toString()) });
    txBtn.onclick = async () => {
      if (!(await ensure())) return;
      const a = await quickPick([{ label: 'Auto-commit', value: 'auto' }, { label: 'Manual commit', value: 'manual' }, { label: 'Commit', value: 'commit' }, { label: 'Rollback', value: 'rollback' }], 'Transaction');
      if (!a) return;
      const info = await invoke('db_transaction', { session: conn.id, action: a === 'auto' || a === 'manual' ? 'mode' : a, autoCommit: a === 'auto' ? true : a === 'manual' ? false : null }).catch(fail);
      if (info) Object.assign(conn, info), (txBtn.textContent = info.in_transaction ? 'In transaction' : info.auto_commit ? 'Auto-commit' : 'Manual commit');
    };
    const bar = el('div', { class: 'row', style: 'gap:6px;padding:4px 6px;align-items:center;flex-wrap:wrap' },
      el('button', { title: 'Run statement (Ctrl+Enter)', onclick: () => runCurrent(view) }, '▶ Run'),
      el('button', { title: 'Run all (Ctrl+Shift+Enter)', onclick: () => run(view.state.doc.toString()) }, '▶▶ All'),
      el('button', { onclick: async () => conn && invoke('db_cancel', { session: conn.id }).then(() => toast('Cancel requested.'), fail) }, '■ Cancel'),
      el('button', { onclick: async () => {
        if (!(await ensure())) return;
        const sel = view.state.selection.main;
        const st = sel.empty ? (await invoke('db_statement_at', { sql: view.state.doc.toString(), offset: sel.head, dialect: conn.dialect }))?.text : view.state.sliceDoc(sel.from, sel.to);
        const analyze = (await quickPick([{ label: 'Explain', value: false }, { label: 'Explain Analyze (runs the query)', value: true }], 'Plan')) ;
        if (analyze === null || analyze === undefined || !st) return;
        const r = await invoke('db_explain', { session: conn.id, sql: st, analyze }).catch(fail);
        if (r) showResults({ results: [r], errors: [], elapsed_ms: r.elapsed_ms });
      } }, 'Explain'),
      el('button', { onclick: async () => {
        const t = view.state.doc.toString();
        const f = await invoke('db_format', { sql: t, dialect: conn?.dialect || '' });
        view.dispatch({ changes: { from: 0, to: t.length, insert: f } });
      } }, 'Format'),
      el('button', { onclick: async () => {
        const h = await invoke('db_history', { sourceId: src.id, limit: 300 }).catch(() => []);
        const pick = await quickPick(h.map((x) => ({ label: x.sql.replace(/\s+/g, ' ').slice(0, 120), detail: `${x.ok ? '✓' : '✗'} ${new Date(x.time * 1000).toLocaleString()} · ${x.ms} ms${x.error ? ' · ' + x.error.slice(0, 80) : ''}`, value: x.sql })), 'Query history');
        if (pick) view.dispatch({ changes: { from: view.state.doc.length, insert: `\n${pick}\n` } });
      } }, 'History'),
      el('button', { onclick: async () => {
        const favs = await invoke('db_favorites').catch(() => []);
        const pick = await quickPick([{ label: '＋ Save current as snippet…', value: '__save' }, ...favs.map((f) => ({ label: f.name, detail: f.sql.replace(/\s+/g, ' ').slice(0, 100), value: f }))], 'Saved snippets');
        if (pick === '__save') {
          const name = await prompt('Snippet name', '');
          if (name) invoke('db_favorite_save', { favorite: { name, sql: view.state.doc.toString(), source_id: src.id } }).then(() => toast('Saved.'), fail);
        } else if (pick) view.dispatch({ changes: { from: view.state.doc.length, insert: `\n${pick.sql}\n` } });
      } }, 'Snippets'),
      txBtn,
      el('span', { style: 'flex:1' }),
      el('span', { style: `width:10px;height:10px;border-radius:50%;background:${src.color || (src.production ? '#e06c75' : 'transparent')}` }),
      status);
    dom.replaceChildren(el('div', { style: 'display:flex;flex-direction:column;height:100%' }, bar, edHost, results));
    view.focus();
    requestAnimationFrame(() => view.focus());
    setTimeout(() => view.focus(), 150);
  });
}

async function exportResult(conn, result) {
  const fmt = await quickPick(['csv', 'tsv', 'json', 'jsonl', 'sql', 'markdown', 'html', 'xml', 'xlsx'].map((f) => ({ label: f, value: f })), 'Export format');
  if (!fmt) return;
  const path = await prompt('Save to', `${state.root || '.'}/result.${fmt === 'jsonl' ? 'jsonl' : fmt === 'sql' ? 'sql' : fmt}`);
  if (!path) return;
  const r = await invoke('db_export', { session: conn.id, sql: result.statement, format: fmt, path }).catch(fail);
  if (r) toast(`Exported ${r.rows} rows.`);
}

function tableData(conn, schema, table) {
  hooks.openPage(`dbdata:${conn.src.id}:${schema}.${table}`, table, '▦', (dom) => {
    let offset = 0;
    const limit = 200;
    let data = null;
    let edits = [];
    const filter = el('input', { placeholder: 'WHERE …', style: 'flex:1;min-width:120px' });
    const order = el('input', { placeholder: 'ORDER BY …', style: 'width:180px' });
    const info = el('span', { class: 'muted small' });
    const pending = el('span', { class: 'small' });
    const gridHost = el('div', { style: 'flex:1;display:flex;min-height:0' });
    const keyOf = (row) => {
      const key = {};
      const cols = data.result.columns.map((c) => c.name);
      const keyCols = data.key_columns.length ? data.key_columns : cols;
      for (const k of keyCols) key[k] = row[cols.indexOf(k)];
      return key;
    };
    const load = async () => {
      data = await invoke('db_table_data', { session: conn.id, schema, table, offset, limit, filter: filter.value, order: order.value, count: true }).catch(fail);
      if (!data) return;
      const truncated = data.result.rows.length > limit;
      if (truncated) data.result.rows = data.result.rows.slice(0, limit);
      edits = [];
      pending.textContent = '';
      info.textContent = `rows ${offset + 1}–${offset + data.result.rows.length}${data.total != null ? ` of ${data.total}` : ''}${data.read_only ? ' · read-only' : ''}${data.key_columns.length ? '' : ' · no primary key'}`;
      gridHost.replaceChildren(grid(data.result, { editable: !data.read_only, keyColumns: data.key_columns, onEdit: (ri, ci, td) => {
        const col = data.result.columns[ci].name;
        const old = data.result.rows[ri][ci];
        const input = el('input', { value: cellText(old) ?? '', style: 'width:100%' });
        td.replaceChildren(input);
        input.focus();
        input.select();
        const done = (save) => {
          if (save && input.value !== (cellText(old) ?? '')) {
            const v = input.value === '' && old === null ? null : input.value;
            edits.push({ op: 'update', key: keyOf(data.result.rows[ri]), set: { [col]: v } });
            td.style.background = 'rgba(229,192,123,.25)';
          }
          td.textContent = save ? input.value : cellText(old) ?? 'NULL';
          pending.textContent = edits.length ? `${edits.length} pending change(s)` : '';
        };
        input.onkeydown = (e) => (e.key === 'Enter' ? done(true) : e.key === 'Escape' ? done(false) : null);
        input.onblur = () => done(true);
      } }));
      next.disabled = !truncated;
      prev.disabled = offset === 0;
    };
    const submit = async (preview) => {
      if (!edits.length) return toast('No changes.');
      const r = await invoke('db_edit', { session: conn.id, schema, table, edits, preview }).catch(fail);
      if (!r) return;
      if (preview) return dialog('SQL to run', el('pre', { class: 'mono small', style: 'white-space:pre-wrap;max-height:60vh;overflow:auto' }, `${r.warning ? '-- ' + r.warning + '\n' : ''}${r.statements.join(';\n')};`), ['Close']);
      toast(`Saved ${r.statements.length} change(s).`);
      load();
    };
    const prev = el('button', { onclick: () => ((offset = Math.max(0, offset - limit)), load()) }, '◀');
    const next = el('button', { onclick: () => ((offset += limit), load()) }, '▶');
    filter.onkeydown = order.onkeydown = (e) => e.key === 'Enter' && ((offset = 0), load());
    const bar = el('div', { class: 'row', style: 'gap:6px;padding:4px 6px;align-items:center;flex-wrap:wrap' }, prev, next, el('button', { onclick: load }, '↻'), filter, order,
      el('button', { onclick: async () => {
        const cols = data?.result.columns || [];
        const values = {};
        for (const c of cols) {
          const v = await prompt(`New row — ${c.name} (${c.type_name || 'value'}), empty for default`, '');
          if (v === null) return;
          if (v !== '') values[c.name] = v;
        }
        edits.push({ op: 'insert', values });
        pending.textContent = `${edits.length} pending change(s)`;
      } }, '＋ Row'),
      el('button', { onclick: async () => {
        const n = await prompt('Delete row number (as shown in the # column)', '');
        const i = Number(n) - 1;
        if (!data || !(i >= 0 && i < data.result.rows.length)) return;
        edits.push({ op: 'delete', key: keyOf(data.result.rows[i]) });
        pending.textContent = `${edits.length} pending change(s)`;
      } }, '－ Row'),
      el('button', { onclick: () => submit(true) }, 'Preview SQL'),
      el('button', { class: 'primary', onclick: () => submit(false) }, 'Submit'),
      el('button', { onclick: () => ((edits = []), load()) }, 'Revert'),
      pending, el('span', { style: 'flex:1' }), info);
    dom.replaceChildren(el('div', { style: 'display:flex;flex-direction:column;height:100%' }, bar, gridHost));
    load();
  });
}

async function erDiagram(conn, schema) {
  const cat = await catalog(conn, schema, true);
  const tables = cat.tables.filter((t) => t.kind === 'table' || /table/.test(t.kind));
  if (!tables.length) return toast('No tables.');
  const names = new Set(tables.map((t) => t.name));
  const edges = tables.flatMap((t) => (t.foreign_keys || []).filter((f) => names.has(f.ref_table)).map((f) => ({ from: t.name, to: f.ref_table, label: f.columns.join(',') })));
  hooks.openPage(`erd:${conn.src.id}:${schema}`, `ER ${schema}`, '⛁', (dom) => {
    const main = el('div', { class: 'diagram-main' });
    dom.replaceChildren(main);
    renderGraph(main, {
      nodes: tables.map((t) => ({ id: t.name, label: t.name, title: t.comment || t.name })),
      edges,
      title: `er-${schema}`,
      boxLines: (n) => {
        const t = tables.find((x) => x.name === n.id);
        return [t.name, ...t.columns.slice(0, 16).map((c) => `${c.primary_key ? '🔑' : (t.foreign_keys || []).some((f) => f.columns.includes(c.name)) ? '↗' : '  '} ${c.name}: ${c.data_type}`), ...(t.columns.length > 16 ? [`… ${t.columns.length - 16} more`] : [])];
      },
      onClick: (n) => tableData(conn, schema, n.id),
    });
  });
}

async function searchData(conn, schema) {
  const text = await prompt(`Search all tables in ${schema} for`, '');
  if (!text) return;
  const r = await invoke('db_search', { session: conn.id, schema, text, perTable: 20 }).catch(fail);
  if (!r) return;
  const list = r;
  hooks.openPage(`dbsearch:${Date.now()}`, `Search "${text}"`, '🔎', (dom) => dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:8px' }, ...(list.length ? list.map((m) => el('div', { style: 'margin-bottom:10px' }, el('div', { style: 'font-weight:600;cursor:pointer', onclick: () => tableData(conn, schema, m.table) }, `${m.table} (${m.result?.rows?.length ?? 0})`), m.result ? grid(m.result) : '')) : [el('div', { class: 'muted' }, 'No matches.')]))));
}

async function compareSchema(conn, schema) {
  const other = await quickPick([...db.conns.values()].flatMap((c) => (c.schemas || []).map((s) => ({ label: `${c.src.name || c.src.id} · ${s}`, value: [c, s] }))), 'Compare with (connected sources)');
  if (!other) return;
  const r = await invoke('db_diff', { sessionA: conn.id, schemaA: schema, sessionB: other[0].id, schemaB: other[1] }).catch(fail);
  if (!r) return;
  const script = `${r.note ? '-- ' + r.note + '\n\n' : ''}${r.script || '-- The schemas are identical.'}`;
  hooks.openPage(`dbdiff:${Date.now()}`, `Diff ${schema}`, '⇆', (dom) => {
    const host = el('div', { style: 'height:100%' });
    dom.replaceChildren(host);
    E.readonlyView(host, script, 'sql');
  });
}

async function processes(conn) {
  const r = await invoke('db_processes', { session: conn.id }).catch(fail);
  if (!r) return;
  hooks.openPage(`dbproc:${conn.src.id}`, `${conn.src.name || conn.src.id} sessions`, '⚙', (dom) => dom.replaceChildren(el('div', { style: 'display:flex;flex-direction:column;height:100%' }, el('div', { class: 'row', style: 'padding:4px;gap:6px' }, el('button', { onclick: () => processes(conn) }, '↻'), el('button', { onclick: async () => {
    const id = await prompt('Session / query id to cancel', '');
    if (id && (await confirmDialog(`Cancel ${id}?`, ['Cancel query', 'Terminate session', 'Close'])) !== 'Close') invoke('db_kill', { session: conn.id, id, terminate: false }).then(() => processes(conn), fail);
  } }, 'Kill…')), grid(r))));
}

async function redisBrowser(conn) {
  const pattern = (await prompt('Key pattern', '*')) || '*';
  const r = await invoke('db_redis_keys', { session: conn.id, pattern, count: 500 }).catch(fail);
  if (!r) return;
  const keys = r.keys || [];
  const pick = await quickPick(keys.map((k) => ({ label: k.key, detail: `${k.kind}${k.ttl >= 0 ? ' · ttl ' + k.ttl + 's' : ''}`, value: k })), `${keys.length} key(s)${r.cursor && r.cursor !== '0' ? ' (more available)' : ''}`);
  if (!pick) return;
  const v = await invoke('db_redis_value', { session: conn.id, key: pick.key, limit: 1000 }).catch(fail);
  if (!v) return;
  hooks.openPage(`redis:${pick.key}`, pick.key, '🔑', (dom) => dom.replaceChildren(el('div', { style: 'display:flex;flex-direction:column;height:100%' },
    el('div', { class: 'row small', style: 'gap:8px;padding:4px 6px' }, el('span', { class: 'muted' }, `${pick.kind}${pick.ttl >= 0 ? ' · ttl ' + pick.ttl + 's' : ' · no expiry'}`),
      el('button', { onclick: () => console_(conn.src, `EXPIRE ${pick.key} 3600\n`) }, 'Set TTL…'),
      el('button', { onclick: async () => (await confirmDialog(`Delete key ${pick.key}?`, ['Delete', 'Cancel'])) === 'Delete' && invoke('db_run', { session: conn.id, sql: `DEL ${JSON.stringify(pick.key)}`, options: { confirmed: true } }).then(() => toast('Deleted.'), fail) }, 'Delete')),
    grid(v))));
}

async function dump(s) {
  const restore = (await quickPick([{ label: 'Dump to file', value: false }, { label: 'Restore from file', value: true }], 'Dump / restore')) ;
  if (restore === null || restore === undefined) return;
  const path = await prompt(restore ? 'Dump file to restore' : 'Save dump to', `${state.root || '.'}/${s.id}.sql`);
  if (!path) return;
  if (restore && (await confirmDialog(`Restore ${rel(path)} into ${s.name || s.id}? This changes the database.`, ['Restore', 'Cancel'])) !== 'Restore') return;
  invoke('db_dump', { id: s.id, path, restore }).then(() => (hooks.showPanel?.('output'), toast(restore ? 'Restore started.' : 'Dump started.')), fail);
}

async function sourceForm(src = null) {
  if (!db.drivers.length) db.drivers = await invoke('db_drivers').catch(() => []);
  if (!db.drivers.length) return toast('No database drivers are available in this build.', true);
  const s = { kind: 'postgres', host: 'localhost', port: 0, user: '', database: '', file: '', ssl: 'prefer', read_only: false, production: false, auto_commit: true, color: '', scope: 'global', options: {}, ...(src || {}) };
  const f = {};
  const field = (label, input) => el('label', { style: 'display:grid;grid-template-columns:130px 1fr;gap:8px;align-items:center;margin:3px 0' }, el('span', { class: 'small' }, label), input);
  f.driver = el('select', {}, ...db.drivers.map((d, i) => el('option', { value: i, selected: d.kind === s.kind && (d.flavor || '') === (s.options?.flavor || '') }, `${d.name}${d.available ? '' : ' (not available)'}`)));
  f.name = el('input', { value: s.name || '' });
  f.host = el('input', { value: s.host || '' });
  f.port = el('input', { value: s.port || '', placeholder: 'default', style: 'width:90px' });
  f.user = el('input', { value: s.user || '' });
  f.password = el('input', { type: 'password', autocomplete: 'off', placeholder: 'stored in the system keychain' });
  f.database = el('input', { value: s.database || '' });
  f.file = el('input', { value: s.file || '', placeholder: 'path to database file' });
  f.password_env = el('input', { value: s.password_env || '', placeholder: 'or read the password from this env var' });
  f.ssl = el('select', {}, ...['prefer', 'disable', 'require', 'verify-ca', 'verify-full'].map((v) => el('option', { value: v, selected: v === s.ssl }, v)));
  f.read_only = el('input', { type: 'checkbox', checked: s.read_only });
  f.production = el('input', { type: 'checkbox', checked: s.production });
  f.color = el('input', { type: 'color', value: s.color || '#4c8bf5' });
  f.scope = el('select', {}, el('option', { value: 'global', selected: s.scope !== 'project' }, 'All projects'), el('option', { value: 'project', selected: s.scope === 'project' }, 'This project (.cascade-ide)'));
  f.ssh_host = el('input', { value: s.ssh?.host || '', placeholder: 'optional bastion host' });
  f.ssh_user = el('input', { value: s.ssh?.user || '' });
  f.ssh_key = el('input', { value: s.ssh?.key_file || '', placeholder: '~/.ssh/id_ed25519' });
  f.init_sql = el('textarea', { rows: 2, style: 'width:100%' }, s.init_sql || '');
  const result = el('div', { class: 'small' });
  const collect = () => {
    const d = db.drivers[Number(f.driver.value)];
    const out = { ...s, kind: d.kind, name: f.name.value, host: f.host.value, port: Number(f.port.value) || 0, user: f.user.value, database: f.database.value, file: f.file.value, password_env: f.password_env.value, ssl: f.ssl.value, read_only: f.read_only.checked, production: f.production.checked, color: f.color.value, scope: f.scope.value, init_sql: f.init_sql.value, options: { ...(s.options || {}), ...(d.flavor ? { flavor: d.flavor } : {}) } };
    out.ssh = f.ssh_host.value ? { host: f.ssh_host.value, port: 22, user: f.ssh_user.value, key_file: f.ssh_key.value } : null;
    if (!d.flavor) delete out.options.flavor;
    return out;
  };
  const sync = () => {
    const d = db.drivers[Number(f.driver.value)];
    const fileBased = !!d?.file || d?.kind === 'sqlite';
    for (const k of ['host', 'port', 'user', 'password', 'ssl', 'ssh_host', 'ssh_user', 'ssh_key', 'password_env']) f[k].closest('label').hidden = fileBased;
    f.file.closest('label').hidden = !fileBased;
    if (!f.port.value && d?.port) f.port.placeholder = String(d.port);
  };
  const test = el('button', { onclick: async () => {
    result.textContent = 'Testing…';
    const r = await invoke('db_test', { source: collect(), password: f.password.value || null }).catch((e) => ({ error: String(e) }));
    result.textContent = r.error ? `✗ ${r.error}` : `✓ ${r.version} (${r.ms} ms)`;
    result.style.color = r.error ? 'var(--error,#f48771)' : 'var(--ok,#89d185)';
  } }, 'Test connection');
  const body = el('div', { style: 'min-width:480px' }, field('Type', f.driver), field('Name', f.name), field('Host', f.host), field('Port', f.port), field('User', f.user), field('Password', f.password), field('Database', f.database), field('File', f.file), field('Password env', f.password_env), field('SSL', f.ssl), field('SSH host', f.ssh_host), field('SSH user', f.ssh_user), field('SSH key file', f.ssh_key), field('Startup SQL', f.init_sql), field('Color', f.color), field('Visible in', f.scope), field('Read-only', f.read_only), field('Production', f.production), el('div', { class: 'row', style: 'gap:8px;margin-top:6px' }, test, result));
  f.driver.onchange = sync;
  sync();
  if ((await dialog(src?.id ? 'Edit data source' : 'New data source', body, ['Save', 'Cancel'])) !== 'Save') return;
  const saved = await invoke('db_source_save', { source: collect() }).catch(fail);
  if (!saved) return;
  if (f.password.value) await invoke('credential_set', { name: `db:${saved.id}`, kind: 'database', secret: f.password.value }).catch(fail);
  if (src?.id && db.conns.has(src.id)) await disconnect(src);
  await loadSources();
}

async function detect() {
  const list = await invoke('db_detect').catch(fail);
  if (!list?.length) return toast('No databases found in this project (.env, docker-compose, config files).');
  const pick = await quickPick(list.map((d) => ({ label: d.source.name || d.source.database || d.source.kind, detail: `${d.source.kind} · ${d.reason}`, value: d })), 'Detected data sources');
  if (pick) sourceForm({ ...pick.source, scope: 'project' });
}

function ensureView() {
  if ($('#db-tree')) return;
  const act = $('#activity');
  const side = $('#sidebar');
  if (!act || !side) return;
  const btn = el('button', { class: 'act', title: 'Database', 'data-view': 'database', onclick: () => hooks.showView('database') });
  btn.innerHTML = '<svg viewBox="0 0 24 24"><ellipse cx="12" cy="6" rx="7" ry="3" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M5 6v12c0 1.7 3.1 3 7 3s7-1.3 7-3V6M5 12c0 1.7 3.1 3 7 3s7-1.3 7-3" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>';
  const ext = act.querySelector('[data-view="extensions"]');
  ext ? act.insertBefore(btn, ext) : act.append(btn);
  const filter = el('input', { placeholder: 'Filter tables', style: 'width:100%;margin:4px 0', oninput: (e) => ((db.filter = e.target.value), render()) });
  const section = el('section', { class: 'view', 'data-view': 'database', hidden: true },
    el('div', { class: 'view-title row', style: 'gap:4px;align-items:center' }, el('span', { style: 'flex:1' }, 'DATABASE'),
      el('button', { class: 'icon', title: 'New data source', onclick: () => sourceForm() }, '＋'),
      el('button', { class: 'icon', title: 'Detect from project', onclick: detect }, '⌕'),
      el('button', { class: 'icon', title: 'Refresh', onclick: loadSources }, '↻'),
      el('button', { class: 'icon', title: 'More', onclick: (e) => showMenu(e.clientX, e.clientY, [['Import from DBeaver / Navicat…', () => hooks.runCommandBase('db.importConnections')], ['Export connections (encrypted)…', () => hooks.runCommandBase('db.exportSources')], ['Import connections (encrypted)…', () => hooks.runCommandBase('db.importSources')], ['Copy table between sources…', () => hooks.runCommandBase('db.transfer')], ['Compare table data…', () => hooks.runCommandBase('db.compareData')], ['Preview data file…', () => hooks.runCommandBase('db.previewFile')], ['Message queues & services…', () => hooks.runCommandBase('db.services')]]) }, '⋯')),
    filter,
    el('div', { id: 'db-tree', class: 'scroll', style: 'flex:1;overflow:auto' }));
  side.append(section);
}

export function databaseCommands() {
  return {
    'db.view': () => hooks.showView('database'),
    'db.newSource': () => sourceForm(),
    'db.console': async () => {
      if (!db.sources.length) await loadSources();
      const s = await quickPick(db.sources.map((x) => ({ label: x.name || x.id, detail: kindLabel(x), value: x })), 'Open query console for');
      if (s) console_(s);
    },
    'db.detect': detect,
  };
}

async function stringSession(choose) {
  const key = `cascade-ide.sqlSource:${state.root}`;
  let id = null;
  try {
    id = localStorage.getItem(key);
  } catch {}
  if (choose) {
    if (!db.sources.length) await loadSources();
    if (!db.sources.length) return toast('Add a data source in the Database view first.'), null;
    const src = await quickPick(db.sources.map((s) => ({ label: s.name || s.id, detail: s.kind || '', value: s })), 'Data source for SQL in strings');
    if (!src) return null;
    const conn = db.conns.get(src.id) || (await connect(src));
    if (!conn) return null;
    try {
      localStorage.setItem(key, src.id);
    } catch {}
    return { session: conn.id, dialect: conn.dialect, name: src.name || src.id };
  }
  const conn = (id && db.conns.get(id)) || db.conns.values().next().value;
  return conn ? { session: conn.id, dialect: conn.dialect, name: conn.src?.name || conn.src?.id || 'database' } : null;
}

export function setupDatabase() {
  hooks.dbStringSession = stringSession;
  ensureView();
  const prev = hooks.onView;
  hooks.onView = (name) => {
    prev?.(name);
    if (name === 'database' && !db.sources.length) loadSources();
  };
  const prevWs = hooks.onWorkspace;
  hooks.onWorkspace = (...a) => {
    prevWs?.(...a);
    db.catalogs.clear();
    if ($('#sidebar .view[data-view="database"]')?.hidden === false) loadSources();
  };
}
