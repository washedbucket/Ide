// This file holds a set of small text and data tools that the user can run from the command menu. It encodes and decodes Base64, formats XML and YAML, decodes JWT tokens, converts timestamps, shows JSON as a tree, tests regular expressions, shows a hex view, converts text encodings, changes line endings, and shows file information.
//
//
// - `ctx` and `transform(fn)`: run a function on the selected text or the whole document.
// - `b64enc` and `b64dec`: Base64 helpers.
// - `formatXml` and `formatYaml`: formatting for XML and YAML.
// - `jwt(token)`: decodes the parts of a JWT.
// - `timestamp(s)`: converts timestamps.
// - `textPage` and `jsonTree`: show text and JSON.
// - `jsonViewer`, `regexTester`, `hexView`: the viewers and testers.
// - `ENCODINGS`, `encoding`: convert text between encodings.
// - `lineEndings`, `fileInfo`, `count`: line endings, file details and counts.
// - `utilCommands`: the commands for these tools.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, confirmDialog, basename } from './core.js';
import * as E from './editor.js';

function ctx(needSel = false) {
  const t = activeTab();
  if (!t?.view) {
    toast('Open a file first.');
    return null;
  }
  const v = t.view;
  const sel = v.state.selection.main;
  if (needSel && sel.empty) {
    toast('Select some text first.');
    return null;
  }
  const whole = sel.empty;
  const from = whole ? 0 : sel.from;
  const to = whole ? v.state.doc.length : sel.to;
  return { t, v, from, to, text: v.state.sliceDoc(from, to), whole };
}

function transform(fn, needSel = false) {
  const c = ctx(needSel);
  if (!c) return;
  let out;
  try {
    out = fn(c.text);
  } catch (e) {
    return toast(String(e.message || e), true);
  }
  if (out == null || out === c.text) return;
  c.v.dispatch({ changes: { from: c.from, to: c.to, insert: out }, selection: c.whole ? undefined : { anchor: c.from, head: c.from + out.length } });
}

function insertText(s) {
  const t = activeTab();
  if (!t?.view) return navigator.clipboard?.writeText(s).then(() => toast(`Copied ${s}`));
  t.view.dispatch(t.view.state.replaceSelection(s));
}

const b64enc = (s) => btoa(String.fromCharCode(...new TextEncoder().encode(s)));
const b64dec = (s) => new TextDecoder('utf-8', { fatal: false }).decode(Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/').replace(/\s+/g, '') + '==='.slice((s.replace(/\s+/g, '').length + 3) % 4)), (c) => c.charCodeAt(0)));

function formatXml(xml) {
  const parts = xml.replace(/>\s+</g, '><').trim().split(/(<[^>]+>)/).filter((x) => x.trim());
  const out = [];
  let depth = 0;
  for (let i = 0; i < parts.length; i++) {
    const p = parts[i];
    const pad = () => '  '.repeat(Math.max(0, depth));
    if (p.startsWith('</')) {
      depth--;
      out.push(pad() + p);
    } else if (p.startsWith('<') && !p.endsWith('/>') && !/^<[!?]/.test(p)) {
      if (parts[i + 1] && !parts[i + 1].startsWith('<') && parts[i + 2]?.startsWith('</')) {
        out.push(pad() + p + parts[i + 1].trim() + parts[i + 2]);
        i += 2;
      } else {
        out.push(pad() + p);
        depth++;
      }
    } else out.push(pad() + p.trim());
  }
  return out.join('\n');
}

function formatYaml(text) {
  const out = [];
  const stack = [];
  let block = null;
  for (const raw of text.replace(/\t/g, '  ').split(/\r?\n/)) {
    const line = raw.replace(/\s+$/, '');
    if (!line.trim()) {
      out.push('');
      continue;
    }
    const ind = line.length - line.trimStart().length;
    if (block && ind > block.ind) {
      if (block.first == null) block.first = ind;
      out.push(' '.repeat(block.to + 2 + Math.max(0, ind - block.first)) + line.trimStart());
      continue;
    }
    block = null;
    while (stack.length && ind < stack[stack.length - 1]) stack.pop();
    if (!stack.length || ind > stack[stack.length - 1]) stack.push(ind);
    const level = stack.length - 1;
    const body = line.trim().replace(/^((?:-\s+)?)([^:'"#\s{[][^:#]*?)\s*:(\s+|$)/, (m, dash, key, sp) => `${dash ? '- ' : ''}${key}:${sp ? ' ' : ''}`);
    out.push('  '.repeat(level) + body);
    if (/[|>][-+0-9]*\s*(#.*)?$/.test(body)) block = { ind, to: level * 2, first: null };
  }
  return out.join('\n');
}

function jwt(token) {
  const parts = token.trim().replace(/^Bearer\s+/i, '').split('.');
  if (parts.length < 2) throw new Error('Not a JWT (expected header.payload.signature).');
  const header = JSON.parse(b64dec(parts[0]));
  const payload = JSON.parse(b64dec(parts[1]));
  const times = ['exp', 'iat', 'nbf', 'auth_time'].filter((k) => typeof payload[k] === 'number').map((k) => `${k}: ${new Date(payload[k] * 1000).toISOString()}${k === 'exp' ? (payload[k] * 1000 < Date.now() ? '  (expired)' : '  (valid)') : ''}`);
  return `// header\n${JSON.stringify(header, null, 2)}\n\n// payload\n${JSON.stringify(payload, null, 2)}\n\n// times\n${times.join('\n') || 'none'}\n\n// signature (not verified)\n${parts[2] || ''}`;
}

function timestamp(s) {
  const v = s.trim();
  if (/^-?\d{9,13}(\.\d+)?$/.test(v)) {
    const n = Number(v);
    const ms = v.replace(/\..*/, '').replace('-', '').length >= 12 ? n : n * 1000;
    return new Date(ms).toISOString();
  }
  const d = new Date(v);
  if (isNaN(d)) throw new Error('Select a Unix timestamp or a date.');
  return String(Math.floor(d.getTime() / 1000));
}

function textPage(id, title, text, langId) {
  hooks.openPage(id + ':' + Date.now(), title, '≡', (dom) => {
    const host = el('div', { style: 'height:100%' });
    dom.append(host);
    E.readonlyView(host, text, langId);
  });
}

function jsonTree(value, key = null, depth = 0) {
  const label = key === null ? '' : `${key}: `;
  if (value === null || typeof value !== 'object') {
    const cls = typeof value === 'string' ? 'json-str' : typeof value === 'number' ? 'json-num' : 'json-lit';
    return el('div', { class: 'json-row', style: `padding-left:${depth * 14}px` }, el('span', { class: 'json-key' }, label), el('span', { class: cls }, JSON.stringify(value)));
  }
  const entries = Array.isArray(value) ? value.map((v, i) => [i, v]) : Object.entries(value);
  const kids = el('div', { hidden: depth > 1 });
  const head = el('div', { class: 'json-row json-node', style: `padding-left:${depth * 14}px`, onclick: () => ((kids.hidden = !kids.hidden), (twist.textContent = kids.hidden ? '▸ ' : '▾ ')) });
  const twist = el('span', {}, depth > 1 ? '▸ ' : '▾ ');
  head.append(twist, el('span', { class: 'json-key' }, label), el('span', { class: 'muted' }, Array.isArray(value) ? `[${entries.length}]` : `{${entries.length}}`));
  const append = () => kids.append(...entries.slice(0, 2000).map(([k, v]) => jsonTree(v, k, depth + 1)));
  append();
  return el('div', {}, head, kids);
}

function jsonViewer() {
  const c = ctx();
  if (!c) return;
  let value;
  try {
    value = JSON.parse(c.text);
  } catch (e) {
    return toast(`Invalid JSON: ${e.message}`, true);
  }
  hooks.openPage('json-viewer:' + Date.now(), 'JSON Viewer', '{}', (dom) => {
    const filter = el('input', { placeholder: 'Filter keys or values…', spellcheck: 'false', style: 'margin:6px;width:calc(100% - 12px)' });
    const tree = el('div', { class: 'json-tree mono' }, jsonTree(value));
    filter.oninput = () => {
      const q = filter.value.toLowerCase();
      tree.querySelectorAll('.json-row').forEach((r) => r.classList.toggle('json-hit', !!q && r.textContent.toLowerCase().includes(q)));
      if (q) tree.querySelectorAll('.json-hit').forEach((r) => {
        for (let p = r.parentElement; p && p !== tree; p = p.parentElement) if (p.hidden) p.hidden = false;
      });
    };
    dom.append(filter, tree);
  });
}

function regexTester() {
  const c = activeTab()?.view ? ctx() : null;
  hooks.openPage('regex-tester', 'Regex Tester', '.*', (dom) => {
    const pattern = el('input', { placeholder: 'Pattern', spellcheck: 'false', class: 'mono', value: c && !c.whole ? c.text : '' });
    const flags = el('input', { placeholder: 'flags', value: 'g', spellcheck: 'false', class: 'mono', style: 'width:60px' });
    const replace = el('input', { placeholder: 'Replacement (optional, $1 for groups)', spellcheck: 'false', class: 'mono' });
    const input = el('textarea', { spellcheck: 'false', class: 'mono', rows: 10, placeholder: 'Test text' });
    input.value = c?.whole ? c.text.slice(0, 20000) : '';
    const out = el('div', { class: 'regex-out mono' });
    const run = () => {
      out.replaceChildren();
      if (!pattern.value) return;
      let re;
      try {
        re = new RegExp(pattern.value, flags.value.includes('g') ? flags.value : flags.value + 'g');
      } catch (e) {
        return out.append(el('div', { class: 'sev-error' }, e.message));
      }
      const text = input.value;
      const matches = [...text.matchAll(re)].slice(0, 1000);
      const hl = el('pre', { class: 'regex-hl' });
      let last = 0;
      for (const m of matches) {
        hl.append(text.slice(last, m.index), el('mark', {}, m[0] || '∅'));
        last = m.index + m[0].length;
      }
      hl.append(text.slice(last));
      out.append(el('div', { class: 'muted' }, `${matches.length} match(es)`), hl);
      for (const [i, m] of matches.slice(0, 50).entries()) {
        const groups = m.slice(1).map((g, k) => `$${k + 1}=${JSON.stringify(g)}`).concat(Object.entries(m.groups || {}).map(([k, v]) => `${k}=${JSON.stringify(v)}`));
        out.append(el('div', { class: 'small' }, `#${i + 1} @${m.index}: ${JSON.stringify(m[0])}${groups.length ? '  ' + groups.join('  ') : ''}`));
      }
      if (replace.value) out.append(el('div', { class: 'muted' }, 'Replaced:'), el('pre', {}, text.replace(re, replace.value)));
    };
    for (const x of [pattern, flags, replace, input]) x.oninput = run;
    dom.append(el('div', { class: 'regex-page' }, el('div', { class: 'row' }, pattern, flags), replace, input, out));
    run();
  });
}

async function hexView() {
  let path = activeTab()?.doc?.path;
  if (!path) {
    path = await prompt('File to view as hex (absolute path)', state.root || '');
    if (!path) return;
  }
  const size = 4096;
  hooks.openPage('hex:' + path, `${basename(path)} (hex)`, '0x', async (dom) => {
    let offset = 0;
    const body = el('pre', { class: 'hex-view mono' });
    const info = el('span', { class: 'muted small' });
    const go = async (o) => {
      const page = await invoke('util_hex', { path, offset: Math.max(0, o), len: size }).catch((e) => (toast(String(e), true), null));
      if (!page) return;
      offset = page.offset;
      info.textContent = `${page.size} bytes · showing ${page.offset}–${Math.min(page.size, page.offset + size)}`;
      body.textContent = page.rows.map((r) => `${r.offset.toString(16).padStart(8, '0')}  ${r.hex.padEnd(47)}  ${r.ascii}`).join('\n');
    };
    const jump = el('input', { placeholder: 'offset (hex or decimal)', style: 'width:160px', onkeydown: (e) => e.key === 'Enter' && go(/^0x/i.test(jump.value) ? parseInt(jump.value, 16) : Number(jump.value) || 0) });
    dom.append(el('div', { class: 'row', style: 'padding:6px' }, el('button', { onclick: () => go(offset - size) }, '◀'), el('button', { onclick: () => go(offset + size) }, '▶'), jump, info), body);
    go(0);
  });
}

const ENCODINGS = ['utf-8', 'utf-8-bom', 'utf-16le', 'utf-16be', 'windows-1252', 'latin1'];

async function encoding() {
  const doc = activeTab()?.doc;
  if (!doc) return toast('Open a file first.');
  const info = await invoke('util_file_info', { path: doc.path }).catch((e) => (toast(String(e), true), null));
  if (!info) return;
  const a = await quickPick([{ label: 'Reopen with encoding…', value: 'reopen' }, { label: 'Convert file to encoding…', value: 'convert' }], `Current: ${info.encoding}`);
  if (!a) return;
  const enc = await quickPick(ENCODINGS.filter((e) => a === 'convert' || e !== 'utf-8-bom').map((e) => ({ label: e, detail: e === info.encoding ? 'current' : '', value: e })), a === 'reopen' ? 'Reopen as' : 'Convert to');
  if (!enc) return;
  if (a === 'reopen') {
    const text = await invoke('util_read_as', { path: doc.path, encoding: enc }).catch((e) => (toast(String(e), true), null));
    if (text == null) return;
    if (doc.dirty && (await confirmDialog('Discard unsaved changes and reload?', ['Reload', 'Cancel'])) !== 'Reload') return;
    E.docDispatch(doc, { changes: { from: 0, to: doc.text().length, insert: text } });
    return toast(`Reopened as ${enc}. Saving writes UTF-8 unless you convert the file.`);
  }
  if (doc.dirty) await hooks.saveDoc?.(doc);
  const from = info.encoding === 'utf-8-bom' ? 'utf-8' : info.encoding;
  await invoke('util_convert_file', { path: doc.path, from, to: enc, lineEnding: null }).then(() => toast(`Converted to ${enc}.`), (e) => toast(String(e), true));
}

async function lineEndings() {
  const doc = activeTab()?.doc;
  if (!doc) return toast('Open a file first.');
  const info = await invoke('util_file_info', { path: doc.path }).catch(() => null);
  const le = await quickPick(['LF', 'CRLF', 'CR'].map((x) => ({ label: x, detail: info?.line_ending === x ? 'current' : '', value: x })), `Line endings (current: ${info?.line_ending || '?'})`);
  if (!le) return;
  if (doc.dirty) await hooks.saveDoc?.(doc);
  const enc = info?.encoding === 'utf-8-bom' ? 'utf-8' : info?.encoding || 'utf-8';
  await invoke('util_convert_file', { path: doc.path, from: enc, to: info?.encoding || 'utf-8', lineEnding: le }).then(() => toast(`Line endings set to ${le}.`), (e) => toast(String(e), true));
}

async function fileInfo() {
  const doc = activeTab()?.doc;
  if (!doc) return toast('Open a file first.');
  const i = await invoke('util_file_info', { path: doc.path }).catch((e) => (toast(String(e), true), null));
  if (!i) return;
  const size = i.size < 1024 ? `${i.size} B` : i.size < 1048576 ? `${(i.size / 1024).toFixed(1)} KB` : `${(i.size / 1048576).toFixed(2)} MB`;
  await confirmDialog(`${rel(doc.path)}\n\nSize: ${size} (${i.size} bytes)\nLines: ${i.lines} · Words: ${i.words} · Characters: ${i.chars}\nEncoding: ${i.encoding}${i.bom ? ' (BOM)' : ''} · Line endings: ${i.line_ending}${i.binary ? ' · binary' : ''}\nModified: ${new Date(i.modified * 1000).toLocaleString()}`, ['OK']);
}

function count() {
  const c = ctx();
  if (!c) return;
  const t = c.text;
  toast(`${c.whole ? 'Document' : 'Selection'}: ${t.length} characters · ${t.split(/\s+/).filter(Boolean).length} words · ${t ? t.split('\n').length : 0} lines · ${new TextEncoder().encode(t).length} bytes`, false, 6000);
}

export function utilCommands() {
  return {
    'util.jsonFormat': () => transform((s) => JSON.stringify(JSON.parse(s), null, 2)),
    'util.jsonMinify': () => transform((s) => JSON.stringify(JSON.parse(s))),
    'util.jsonViewer': jsonViewer,
    'util.jsonEscape': () => transform((s) => JSON.stringify(s).slice(1, -1), true),
    'util.jsonUnescape': () => transform((s) => JSON.parse(`"${s.replace(/^"|"$/g, '')}"`), true),
    'util.xmlFormat': () => transform(formatXml),
    'util.yamlFormat': () => transform(formatYaml),
    'util.base64Encode': () => transform(b64enc, true),
    'util.base64Decode': () => transform(b64dec, true),
    'util.urlEncode': () => transform(encodeURIComponent, true),
    'util.urlDecode': () => transform((s) => decodeURIComponent(s.replace(/\+/g, ' ')), true),
    'util.htmlEscape': () => transform((s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;'), true),
    'util.htmlUnescape': () => transform((s) => new DOMParser().parseFromString(s, 'text/html').documentElement.textContent, true),
    'util.uuid': () => insertText(crypto.randomUUID()),
    'util.timestamp': () => {
      const c = ctx();
      if (c && !c.whole) return transform(timestamp, true);
      insertText(String(Math.floor(Date.now() / 1000)));
    },
    'util.isoDate': () => insertText(new Date().toISOString()),
    'util.jwt': () => {
      const c = ctx(true);
      if (!c) return;
      try {
        textPage('jwt', 'JWT', jwt(c.text), 'javascript');
      } catch (e) {
        toast(e.message, true);
      }
    },
    'util.regexTester': regexTester,
    'util.hexViewer': hexView,
    'util.encoding': encoding,
    'util.lineEndings': lineEndings,
    'util.fileInfo': fileInfo,
    'util.count': count,
    'util.sortLines': () => transform((s) => s.split('\n').sort((a, b) => a.localeCompare(b)).join('\n'), true),
    'util.uniqueLines': () => transform((s) => [...new Set(s.split('\n'))].join('\n'), true),
    'util.reverseLines': () => transform((s) => s.split('\n').reverse().join('\n'), true),
    'util.upperCase': () => transform((s) => s.toUpperCase(), true),
    'util.lowerCase': () => transform((s) => s.toLowerCase(), true),
    'util.camelCase': () => transform((s) => s.replace(/[-_\s]+(.)?/g, (_, ch) => (ch ? ch.toUpperCase() : '')), true),
    'util.snakeCase': () => transform((s) => s.replace(/([a-z0-9])([A-Z])/g, '$1_$2').replace(/[-\s]+/g, '_').toLowerCase(), true),
    'util.utilities': async () => {
      const ids = Object.keys(utilCommands()).filter((k) => k !== 'util.utilities');
      const id = await quickPick(ids.map((value) => ({ label: value.slice(5).replace(/([A-Z])/g, ' $1').replace(/^./, (x) => x.toUpperCase()), value })), 'Developer utilities');
      if (id) hooks.runCommandBase(id);
    },
  };
}
