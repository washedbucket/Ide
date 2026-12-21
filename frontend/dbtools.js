// This file adds database and messaging tools on top of the explorer. It handles connection prompts, moves data between two sources, compares data, imports and exports saved connections, previews files, and opens pages for messaging services such as RabbitMQ and Kafka.
//
//
// - `pickSource`, `pickTable`, `connect`, `askPassword`: choose a saved source or table and open a connection, asking for a password when needed.
// - `grid`: a simple result table.
// - `previewFile`: shows the start of a data file.
// - `transfer`: copies a table from one source to another.
// - `compareData`: compares the data of two tables.
// - `importConnections`, `exportSources`, `importSources`: move saved connection lists in and out.
// - `KINDS` and `addService`: the list of service types and the dialog that adds one.
// - `messagesPage` and `services`: list the services and their messages.
// - `dbToolCommands`: the command list that registers these tools.

import { hooks, invoke, toast, el, quickPick, prompt, confirmDialog, dialog, activeTab } from './core.js';

function fail(e) {
  toast(String(e), true, 9000);
  return null;
}

function grid(r) {
  return el('table', { class: 'mono small', style: 'border-collapse:collapse' },
    el('tr', {}, ...r.columns.map((c) => el('th', { style: 'text-align:left;padding:2px 8px;border-bottom:1px solid var(--border,#444)' }, c.name))),
    ...r.rows.slice(0, 2000).map((row) => el('tr', {}, ...row.map((v) => el('td', { style: 'padding:2px 8px;white-space:nowrap' }, v === null ? 'NULL' : typeof v === 'object' ? JSON.stringify(v) : String(v))))));
}

async function pickSource(title) {
  const r = await invoke('db_sources').catch(fail);
  if (!r) return null;
  if (!r.sources.length) return toast('No data sources yet.'), null;
  return quickPick(r.sources.map((s) => ({ label: s.name || s.id, detail: `${s.kind} ${s.user ? s.user + '@' : ''}${s.host || s.file || ''}${s.database ? '/' + s.database : ''}`, value: s })), title);
}

async function askPassword(title) {
  const input = el('input', { type: 'password', autocomplete: 'off', placeholder: 'empty uses the saved password, env var or .pgpass' });
  return (await dialog(title, input, ['Connect', 'Cancel'])) === 'Connect' ? input.value || null : undefined;
}

async function connect(title) {
  const s = await pickSource(title);
  if (!s) return null;
  let r = await invoke('db_connect', { id: s.id }).catch(() => null);
  if (!r) {
    const password = await askPassword(`Password for ${s.name || s.id}`);
    if (password === undefined) return null;
    r = await invoke('db_connect', { id: s.id, password }).catch(fail);
  }
  return r ? { ...r, source: s } : null;
}

async function pickTable(conn, title) {
  const schema = conn.schemas?.length > 1 ? await quickPick(conn.schemas.map((x) => ({ label: x, value: x })), `${title}: schema`) : conn.current_schema || conn.schemas?.[0] || '';
  if (schema === null || schema === undefined) return null;
  const cat = await invoke('db_catalog', { session: conn.session ?? conn.id, schema }).catch(fail);
  const tables = (cat?.schemas || []).flatMap((s) => s.tables || []);
  const t = await quickPick(tables.map((x) => ({ label: x.name, detail: `${x.kind} · ${x.columns.length} columns${x.row_estimate != null ? ' · ~' + x.row_estimate + ' rows' : ''}`, value: x.name })), `${title}: table`);
  return t ? { schema, table: t } : null;
}

const sid = (c) => c.session ?? c.id;

async function previewFile() {
  const path = await prompt('Data file (Parquet, CSV, JSON, XLSX) — previewed with DuckDB', activeTab()?.doc?.path || '');
  if (!path) return;
  const r = await invoke('db_preview_file', { path, limit: 1000 }).catch(fail);
  if (r) hooks.openPage(`preview:${path}`, path.split(/[\\/]/).pop(), '▦', (dom) => dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:8px' }, el('div', { class: 'small muted' }, `${r.rows.length} rows${r.truncated ? ' (first 1000)' : ''} · ${r.elapsed_ms} ms`), grid(r))));
}

async function transfer() {
  const a = await connect('Copy data from');
  if (!a) return;
  const t = await pickTable(a, 'Source');
  if (!t) return;
  const b = await connect('Copy data into');
  if (!b) return;
  const name = await prompt('Target table', t.table);
  if (!name) return;
  const create = await quickPick([{ label: 'Create the table first', value: true }, { label: 'Append to an existing table', value: false }], 'Target');
  if (create === null || create === undefined) return;
  toast('Copying…');
  const r = await invoke('db_transfer', { source: sid(a), schema: t.schema, table: t.table, target: sid(b), targetSchema: b.current_schema || null, targetTable: name, create }).catch(fail);
  if (r) toast(`Copied ${r.rows} rows into ${name}.`);
}

async function compareData() {
  const a = await connect('Compare data — source');
  if (!a) return;
  const t = await pickTable(a, 'Source');
  if (!t) return;
  const b = await connect('Compare data — target');
  if (!b) return;
  const name = await prompt('Target table', t.table);
  if (!name) return;
  const keys = (await prompt('Key columns (empty uses the primary key)', '')) ?? '';
  const del = (await confirmDialog('Delete target rows that are missing from the source in the sync script?', ['Yes', 'No'])) === 'Yes';
  toast('Comparing…');
  const r = await invoke('db_compare_data', { source: sid(a), schema: t.schema, table: t.table, target: sid(b), targetSchema: b.current_schema || null, targetTable: name, keys: keys.split(',').map((k) => k.trim()).filter(Boolean), deleteExtra: del }).catch(fail);
  if (!r) return;
  hooks.openPage(`datacmp:${Date.now()}`, `Data diff ${t.table}`, '⇆', (dom) => dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:10px' },
    el('h3', {}, `${r.same} same · ${r.changed} changed · ${r.only_source} missing in target · ${r.only_target} extra in target${r.truncated ? ' (truncated)' : ''}`),
    ...r.samples.map((s) => el('div', { class: 'mono small' }, `${s.kind === 'missing' ? '+' : s.kind === 'extra' ? '−' : '~'} ${s.key}${s.columns ? '  ' + s.columns.map((c) => `${c.column}: ${c.target} → ${c.source}`).join(', ') : ''}`)),
    el('h4', {}, 'Sync script (review, then run it on the target)'),
    el('button', { onclick: () => navigator.clipboard?.writeText(r.script).then(() => toast('Script copied.')) }, 'Copy script'),
    el('pre', { class: 'mono small', style: 'white-space:pre-wrap' }, r.script.slice(0, 200000)))));
}

async function importConnections() {
  const path = (await prompt('DBeaver data-sources.json or Navicat .ncx (empty finds DBeaver)', '')) ?? null;
  if (path === null) return;
  const list = await invoke('db_import_connections', { path }).catch(fail);
  if (!list) return;
  if ((await confirmDialog(`Import ${list.length} connection(s)? Passwords are not imported.`, ['Import', 'Cancel'])) !== 'Import') return;
  let n = 0;
  for (const s of list) if (await invoke('db_source_save', { source: s }).catch(fail)) n++;
  toast(`Imported ${n} connection(s).`);
}

async function exportSources() {
  const path = await prompt('Save encrypted connections to', 'connections.cascade-ide');
  if (!path) return;
  const input = el('input', { type: 'password', autocomplete: 'new-password', placeholder: 'at least 8 characters' });
  const box = el('label', { class: 'small' }, el('input', { type: 'checkbox' }), ' Include saved passwords');
  if ((await dialog('Passphrase', el('div', {}, input, box), ['Export', 'Cancel'])) !== 'Export') return;
  invoke('db_export_sources', { path, passphrase: input.value, ids: [], includePasswords: box.querySelector('input').checked }).then((n) => toast(`Exported ${n} connection(s), encrypted.`), fail);
}

async function importSources() {
  const path = await prompt('Encrypted connections file', 'connections.cascade-ide');
  if (!path) return;
  const input = el('input', { type: 'password', autocomplete: 'off' });
  if ((await dialog('Passphrase', input, ['Import', 'Cancel'])) !== 'Import') return;
  const list = await invoke('db_import_sources', { path, passphrase: input.value }).catch(fail);
  if (!list) return;
  let n = 0;
  for (const s of list) if (await invoke('db_source_save', { source: s }).catch(fail)) n++;
  toast(`Imported ${n} connection(s).`);
}

const KINDS = [['rabbitmq', 'RabbitMQ (management API)', 'localhost:15672'], ['kafka', 'Kafka (via kcat)', 'localhost:9092'], ['mqtt', 'MQTT broker', 'localhost:1883'], ['consul', 'Consul', 'localhost:8500'], ['etcd', 'etcd', 'localhost:2379'], ['nacos', 'Nacos', 'localhost:8848'], ['zookeeper', 'ZooKeeper', 'localhost:2181']];

async function addService() {
  const kind = await quickPick(KINDS.map(([v, l]) => ({ label: l, value: v })), 'Service type');
  if (!kind) return null;
  const name = await prompt('Name', kind);
  if (!name) return null;
  const url = await prompt('Address', KINDS.find((k) => k[0] === kind)[2]);
  if (!url) return null;
  const user = (await prompt('User (empty for none)', '')) ?? '';
  const pw = el('input', { type: 'password', autocomplete: 'off', placeholder: kind === 'consul' ? 'ACL token' : 'password (stored in the keychain)' });
  if ((await dialog('Password / token', pw, ['Save', 'Cancel'])) !== 'Save') return null;
  const vhost = kind === 'rabbitmq' ? (await prompt('Virtual host', '/')) ?? '/' : null;
  const namespace = kind === 'nacos' ? (await prompt('Namespace (empty for public)', '')) ?? '' : null;
  await invoke('mw_save_service', { name, kind, url, user, password: pw.value, vhost, namespace }).catch(fail);
  return name;
}

function messagesPage(title, list) {
  hooks.openPage(`svc:${title}:${Date.now()}`, title, '✉', (dom) => dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:10px' },
    el('div', { class: 'small muted' }, `${list.length} item(s)`),
    ...list.map((m) => el('div', { style: 'border-top:1px solid var(--border,#333);padding:6px 0' },
      el('div', { class: 'small muted mono' }, `${m.key ?? ''}  ${m.meta ? JSON.stringify(m.meta) : ''}`),
      el('pre', { class: 'mono small', style: 'white-space:pre-wrap;margin:2px 0' }, typeof m.value === 'string' ? m.value : JSON.stringify(m.value, null, 2)))))));
}

async function services() {
  const list = await invoke('mw_services').catch(() => []);
  let name = await quickPick([...list.map((x) => ({ label: x.name, detail: `${x.kind} · ${x.url}`, value: x.name })), { label: '＋ Add service…', value: '__add' }], 'Message queues & config services');
  if (name === '__add') name = await addService();
  if (!name) return;
  const svc = (await invoke('mw_services')).find((x) => x.name === name);
  const call = (action, args = {}) => invoke('mw_call', { name, action, args });
  const kv = ['consul', 'etcd', 'nacos', 'zookeeper'].includes(svc.kind);
  const action = await quickPick([
    { label: kv ? 'Browse keys / configs' : svc.kind === 'mqtt' ? 'Discover topics (listen 3 s)' : 'Browse queues / topics', value: 'list' },
    { label: kv ? 'Put value…' : 'Publish message…', value: 'write' },
    ...(['consul', 'nacos', 'etcd'].includes(svc.kind) ? [{ label: svc.kind === 'etcd' ? 'Cluster status' : 'Services & health', value: 'services' }] : []),
    ...(['rabbitmq', 'kafka', 'zookeeper'].includes(svc.kind) ? [{ label: 'Overview', value: 'overview' }] : []),
    ...(svc.kind === 'mqtt' ? [{ label: 'Subscribe to topic…', value: 'subscribe' }] : []),
    { label: 'Delete this connection', value: 'remove' },
  ], name);
  if (!action) return;
  if (action === 'remove') return invoke('mw_delete_service', { name }).then(() => toast('Removed.'), fail);
  if (action === 'overview' || action === 'services') {
    const r = await call(action).catch(fail);
    if (r) messagesPage(`${name} ${action}`, Array.isArray(r) ? r.map((x) => ({ key: x.name, value: x.detail })) : [{ key: action, value: r }]);
    return;
  }
  if (action === 'subscribe') {
    const topic = await prompt('Topic filter', '#');
    const r = topic && (await call('read', { name: topic, seconds: 5, count: 200 }).catch(fail));
    if (r) messagesPage(`${name} ${topic}`, r);
    return;
  }
  if (action === 'write') {
    const target = await prompt(kv ? 'Key (Nacos: dataId@group)' : svc.kind === 'rabbitmq' ? 'Routing key / queue name' : 'Topic', '');
    if (!target) return;
    const value = el('textarea', { rows: 8, style: 'width:100%' });
    if ((await dialog(kv ? 'Value' : 'Message', value, ['Send', 'Cancel'])) !== 'Send') return;
    return call('write', { name: target, value: value.value }).then(() => toast('Done.'), fail);
  }
  const items = await call('list').catch(fail);
  if (!items) return;
  const item = await quickPick(items.map((x) => ({ label: String(x.name), detail: String(x.detail ?? ''), value: String(x.name) })), `${name}: ${items.length} item(s)`);
  if (!item) return;
  const op = await quickPick([
    { label: kv ? 'Show value' : 'Peek messages', value: 'read' },
    ...(kv ? [{ label: 'Delete key', value: 'delete' }] : []),
    ...(svc.kind === 'rabbitmq' ? [{ label: 'Purge queue', value: 'purge' }] : []),
  ], item);
  if (!op) return;
  if ((op === 'delete' || op === 'purge') && (await confirmDialog(`${op === 'purge' ? 'Purge all messages from' : 'Delete'} ${item}?`, ['Yes', 'Cancel'])) !== 'Yes') return;
  const r = await call(op, { name: item, count: 50 }).catch(fail);
  if (r && op === 'read') messagesPage(`${name} ${item}`, r);
  else if (r) toast('Done.');
}

export function dbToolCommands() {
  return {
    'db.previewFile': previewFile,
    'db.transfer': transfer,
    'db.compareData': compareData,
    'db.importConnections': importConnections,
    'db.exportSources': exportSources,
    'db.importSources': importSources,
    'db.services': services,
  };
}
