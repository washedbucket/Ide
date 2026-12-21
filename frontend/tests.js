// This file is the test runner panel. It finds tests in the files of languages that can be tested, shows a marker for each test in the gutter, runs a chosen target, and shows the results. It also shows coverage markers and a coverage summary after a run.
//
//
// - `TESTABLE`: the languages that have a test runner here.
// - `view`: the panel state, including results, the current label and the selected item.
// - `remember(target, label)`: keeps a list of recent targets.
// - `itemStatus`, `outcomeKeys`, `matches`: match results to tests.
// - `TestMarker` and `testGutter`: the test markers in the gutter.
// - `scheduleDiscover` and `refreshGutters`: find tests after edits, with a delay.
// - `testAt(doc, line)`: returns the test on a line.
// - `runTarget(target)` and `finish`: run a test target and record its outcome.
// - `applyCoverage`, `CovMarker`, `coverageSummary`: show coverage for the lines.

import { $, state, hooks, invoke, listen, toast, el, rel, activeTab, quickPick, showMenu, settings } from './core.js';
import * as E from './editor.js';
import { debugTest } from './debugger.js';

const { CM } = E;
const runs = new Map();
const status = new Map();
const TESTABLE = new Set(['rust', 'python', 'go', 'javascript', 'javascriptreact', 'typescript', 'typescriptreact', 'java', 'kotlin', 'csharp']);
const view = { results: [], label: '', running: false, showPassed: true, selected: null, collapsed: new Set(), last: null, auto: false, started: 0, millis: 0 };
let recent = [];

try {
  recent = JSON.parse(localStorage.getItem('cascade-ide.test.recent') || '[]');
} catch {}

function remember(target, label) {
  const key = JSON.stringify(target);
  recent = [{ target, label, root: state.root }, ...recent.filter((r) => JSON.stringify(r.target) !== key)].slice(0, 12);
  try {
    localStorage.setItem('cascade-ide.test.recent', JSON.stringify(recent));
  } catch {}
}

function outcomeKeys(o) {
  const out = [o.name];
  if (o.suite) for (const sep of ['::', ' ', '.']) out.push(o.suite + sep + o.name);
  return out;
}

function matches(o, qualified) {
  return outcomeKeys(o).some((k) => k === qualified || ['::', ' ', '.'].some((sep) => k.endsWith(sep + qualified)));
}

function itemStatus(doc, item) {
  const s = status.get(doc.path);
  if (!s) return null;
  if (!item.suite) return s.get(item.qualified) || null;
  let any = null;
  for (const t of doc.tests || []) {
    if (t.suite || !(t.qualified.startsWith(item.qualified + '::') || t.qualified.startsWith(item.qualified + '.') || t.qualified.startsWith(item.qualified + ' '))) continue;
    const st = s.get(t.qualified);
    if (st === 'failed') return 'failed';
    if (st === 'passed') any = 'passed';
  }
  return any;
}

class TestMarker extends CM.view.GutterMarker {
  constructor(st, suite) {
    super();
    this.st = st;
    this.suite = suite;
  }
  eq(o) {
    return o.st === this.st && o.suite === this.suite;
  }
  toDOM() {
    const icon = this.st === 'passed' ? '✓' : this.st === 'failed' ? '✗' : this.suite ? '⏵⏵' : '▶';
    return el('span', { class: `cx-test-run ${this.st || ''}`, title: 'Run test' }, icon);
  }
}

const testGutter = CM.view.gutter({
  class: 'cx-test-gutter',
  markers(v) {
    const doc = v.state.facet(E.docFacet);
    const b = new CM.state.RangeSetBuilder();
    if (!doc?.tests?.length) return b.finish();
    const seen = new Set();
    for (const t of doc.tests) {
      if (t.line > v.state.doc.lines || seen.has(t.line)) continue;
      seen.add(t.line);
      const pos = v.state.doc.line(t.line).from;
      b.add(pos, pos, new TestMarker(itemStatus(doc, t), t.suite));
    }
    return b.finish();
  },
  domEventHandlers: {
    mousedown(v, block, e) {
      return !!e.target.closest?.('.cx-test-run');
    },
    click(v, block, e) {
      if (!e.target.closest?.('.cx-test-run')) return false;
      const doc = v.state.facet(E.docFacet);
      const line = v.state.doc.lineAt(block.from).number;
      const item = doc?.tests?.find((t) => t.line === line);
      if (!item) return false;
      showMenu(e.clientX, e.clientY, [
        [`Run '${item.name}'`, () => runTarget({ file: doc.path, name: item.qualified, suite: item.suite })],
        [`Debug '${item.name}'`, () => debugTest({ file: doc.path, name: item.qualified, suite: item.suite })],
        [`Run '${item.name}' with Coverage`, () => runTarget({ file: doc.path, name: item.qualified, suite: item.suite, coverage: true })],
        [`Run all tests in ${doc.path.split(/[\\/]/).pop()}`, () => runTarget({ file: doc.path })],
        view.results.some((o) => o.status === 'failed') ? ['Rerun failed tests', rerunFailed] : null,
      ]);
      return true;
    },
  },
});

const discoverTimers = new Map();
function scheduleDiscover(doc, delay = 400) {
  if (!doc?.path || !TESTABLE.has(doc.info?.id)) return;
  clearTimeout(discoverTimers.get(doc));
  discoverTimers.set(
    doc,
    setTimeout(async () => {
      discoverTimers.delete(doc);
      const tests = await invoke('tests_discover', { path: doc.path, language: doc.info?.id || null, text: doc.text() }).catch(() => []);
      const same = JSON.stringify(tests) === JSON.stringify(doc.tests || []);
      doc.tests = tests;
      if (!same) refreshGutters(doc);
    }, delay),
  );
}

function refreshGutters(doc) {
  for (const t of doc?.tabs || []) t.view?.dispatch({});
  if (!doc) for (const d of state.docs.values()) refreshGutters(d);
}

function ctx() {
  const t = activeTab();
  if (!t?.view || !t.doc) return null;
  return { doc: t.doc, line: t.view.state.doc.lineAt(t.view.state.selection.main.head).number };
}

function testAt(doc, line) {
  const tests = doc.tests || [];
  let best = null;
  for (const t of tests) if (t.line <= line && (!best || t.line >= best.line)) best = t;
  if (!best) return null;
  return best;
}

async function runTarget(target) {
  if (!state.root) return toast('Open a folder first.');
  await hooks.saveAll?.();
  let info;
  try {
    info = await invoke('tests_run', { target });
  } catch (e) {
    return toast(String(e), true, 6000);
  }
  runs.set(info.id, { target, info });
  view.last = target;
  view.running = true;
  view.label = info.label.replace(/^Test · /, '');
  view.started = performance.now();
  remember(target, view.label);
  renderResults();
}

async function finish(id, code) {
  const run = runs.get(id);
  if (!run) return;
  runs.delete(id);
  const res = await invoke('tests_results', { id }).catch((e) => (toast(String(e), true), { outcomes: [], coverage: [] }));
  const results = res.outcomes || [];
  if (res.coverage?.length) applyCoverage(res.coverage);
  else if (run.target.coverage) toast('No coverage data was produced. Is the coverage tool installed (cargo-llvm-cov, pytest-cov, coverage, c8/@vitest/coverage-v8)?', true, 8000);
  view.running = runs.size > 0;
  view.millis = performance.now() - view.started;
  view.results = results;
  view.code = code;
  view.selected = results.find((o) => o.status === 'failed') || null;
  applyStatus(results);
  const failed = results.filter((o) => o.status === 'failed').length;
  const passed = results.filter((o) => o.status === 'passed').length;
  if (!results.length) toast(code === 0 ? 'Tests finished, but no results could be read. See Output.' : `Test run failed (exit ${code}). See Output for details.`, code !== 0, 6000);
  else if (failed) toast(`✗ ${failed} failed, ${passed} passed`, true, 5000);
  else toast(`✓ ${passed} passed`);
  hooks.showPanel('tests');
  renderResults();
}

const coverage = new Map();
let coverageSummary = [];

function applyCoverage(list) {
  coverage.clear();
  for (const f of list) coverage.set(f.path.replace(/\\/g, '/'), { cov: new Set(f.covered), unc: new Set(f.uncovered), percent: f.percent });
  coverageSummary = list.slice().sort((a, b) => a.percent - b.percent);
  const total = list.reduce((a, f) => [a[0] + f.covered.length, a[1] + f.covered.length + f.uncovered.length], [0, 0]);
  view.coveragePercent = total[1] ? (total[0] * 100) / total[1] : null;
  refreshGutters();
}

class CovMarker extends CM.view.GutterMarker {
  constructor(cls) {
    super();
    this.elementClass = cls;
  }
  eq(o) {
    return o.elementClass === this.elementClass;
  }
}
const covHit = new CovMarker('cx-cov-hit');
const covMiss = new CovMarker('cx-cov-miss');

const coverageGutter = CM.view.gutter({
  class: 'cx-cov-gutter',
  markers(v) {
    const doc = v.state.facet(E.docFacet);
    const b = new CM.state.RangeSetBuilder();
    const c = doc && coverage.get(doc.path.replace(/\\/g, '/'));
    if (!c || doc.dirty) return b.finish();
    for (let n = 1; n <= v.state.doc.lines; n++) {
      const m = c.cov.has(n) ? covHit : c.unc.has(n) ? covMiss : null;
      if (m) b.add(v.state.doc.line(n).from, v.state.doc.line(n).from, m);
    }
    return b.finish();
  },
  initialSpacer: () => covHit,
});

function applyStatus(results) {
  for (const doc of state.docs.values()) {
    if (!doc.tests?.length) continue;
    let map = status.get(doc.path);
    for (const t of doc.tests) {
      if (t.suite) continue;
      const hits = results.filter((o) => matches(o, t.qualified) && (!o.file || samePath(o.file, doc.path) || !doc.path.endsWith(o.file.split(/[\\/]/).pop())));
      if (!hits.length) continue;
      map ||= new Map();
      map.set(t.qualified, hits.some((o) => o.status === 'failed') ? 'failed' : hits.every((o) => o.status === 'skipped') ? 'skipped' : 'passed');
    }
    if (map) status.set(doc.path, map);
  }
  refreshGutters();
}

function samePath(a, b) {
  const n = (p) => p.replace(/\\/g, '/').toLowerCase();
  return n(a) === n(b) || n(b).endsWith('/' + n(a).replace(/^\.\//, ''));
}

async function locate(o) {
  if (o.file && o.line) return hooks.openFile(resolve(o.file), o.line, 1, 0);
  for (const doc of state.docs.values()) {
    const t = (doc.tests || []).find((x) => !x.suite && matches(o, x.qualified));
    if (t) return hooks.openFile(doc.path, t.line, 1, 0);
  }
  if (o.file) return hooks.openFile(resolve(o.file), 1, 1, 0);
  const syms = await invoke('workspace_symbols', { query: o.name }).catch(() => []);
  const s = syms.find((x) => x.name === o.name);
  if (s) return hooks.openFile(s.path, s.line, s.col, s.name.length);
  toast(`Could not find ${o.name} in the project.`);
}

function resolve(p) {
  if (/^([a-zA-Z]:)?[\\/]/.test(p) || !state.root) return p;
  return `${state.root.replace(/[\\/]$/, '')}/${p}`;
}

async function rerunFailed() {
  const failed = view.results.filter((o) => o.status === 'failed');
  if (!failed.length) return toast('No failed tests.');
  const byFile = new Map();
  for (const o of failed) {
    const doc = [...state.docs.values()].find((d) => (d.tests || []).some((t) => !t.suite && matches(o, t.qualified)));
    const t = doc?.tests.find((x) => !x.suite && matches(o, x.qualified));
    const key = doc?.path || o.file || '';
    if (!byFile.has(key)) byFile.set(key, []);
    byFile.get(key).push(t ? t.qualified : o.suite && !o.suite.includes('/') && !o.suite.includes('::') ? `${o.suite}.${o.name}` : o.name);
  }
  for (const [file, names] of byFile) await runTarget({ file: file || null, names });
}

function fmtMs(ms) {
  if (ms == null) return '';
  return ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(2)} s`;
}

const ICONS = { passed: '✓', failed: '✗', skipped: '○' };

function renderResults() {
  const box = $('#tests');
  if (!box) return;
  const r = view.results;
  const counts = { passed: 0, failed: 0, skipped: 0 };
  for (const o of r) counts[o.status]++;
  const head = el(
    'div',
    { class: 'tests-head' },
    view.running ? el('span', { class: 'muted' }, `⟳ Running ${view.label}…`) : el('span', { class: counts.failed ? 'sev-error' : r.length ? 'git-A' : 'muted' }, r.length ? `${counts.failed ? `✗ ${counts.failed} failed · ` : ''}✓ ${counts.passed} passed${counts.skipped ? ` · ○ ${counts.skipped} skipped` : ''} · ${fmtMs(view.millis)}` : 'No test results yet. Click ▶ next to a test or run Test: Run All.'),
    view.label && !view.running ? el('span', { class: 'muted small' }, view.label) : null,
  );
  const suites = new Map();
  for (const o of r) {
    if (!view.showPassed && o.status === 'passed') continue;
    const k = o.suite || '(tests)';
    if (!suites.has(k)) suites.set(k, []);
    suites.get(k).push(o);
  }
  const rows = [];
  for (const [suite, items] of [...suites].sort((a, b) => b[1].some((o) => o.status === 'failed') - a[1].some((o) => o.status === 'failed') || a[0].localeCompare(b[0]))) {
    const failed = items.some((o) => o.status === 'failed');
    const closed = view.collapsed.has(suite);
    rows.push(el('div', { class: 'test-row suite', onclick: () => (closed ? view.collapsed.delete(suite) : view.collapsed.add(suite), renderResults()) }, el('span', { class: 'twist' }, closed ? '›' : '⌄'), el('span', { class: `test-icon ${failed ? 'failed' : 'passed'}` }, failed ? '✗' : '✓'), el('span', { class: 'test-name' }, suite), el('span', { class: 'muted small' }, `${items.length}`)));
    if (closed) continue;
    for (const o of items.sort((a, b) => (b.status === 'failed') - (a.status === 'failed'))) {
      rows.push(
        el(
          'div',
          { class: 'test-row' + (view.selected === o ? ' selected' : ''), onclick: () => ((view.selected = o), renderResults()), ondblclick: () => locate(o), oncontextmenu: (e) => (e.preventDefault(), testMenu(e, o)) },
          el('span', { class: `test-icon ${o.status}` }, ICONS[o.status]),
          el('span', { class: 'test-name' }, o.name),
          el('span', { class: 'muted small' }, fmtMs(o.millis)),
        ),
      );
    }
  }
  const cov = coverageSummary.length
    ? [el('div', { class: 'test-row suite' }, el('span', { class: 'test-name' }, `Coverage ${view.coveragePercent != null ? view.coveragePercent.toFixed(1) + '%' : ''}`)), ...coverageSummary.slice(0, 200).map((f) => el('div', { class: 'test-row', onclick: () => hooks.openFile(f.path, f.uncovered[0] || 1, 1, 0) }, el('span', { class: `test-icon ${f.percent >= 80 ? 'passed' : f.percent >= 50 ? 'skipped' : 'failed'}` }, '▮'), el('span', { class: 'test-name' }, rel(f.path)), el('span', { class: 'muted small' }, `${f.percent.toFixed(0)}%`)))]
    : [];
  box.replaceChildren(head, el('div', { class: 'tests-list scroll' }, ...rows, ...cov));
  const d = $('#test-detail');
  const o = view.selected;
  if (!o) return d.replaceChildren(el('div', { class: 'muted small' }, r.length ? 'Select a test to see its output.' : ''));
  d.replaceChildren(
    el('div', { class: 'row' }, el('b', {}, `${ICONS[o.status]} ${o.name}`), el('button', { onclick: () => locate(o) }, 'Go to test')),
    o.message ? messageView(o.message) : el('div', { class: 'muted small' }, o.status === 'passed' ? 'Passed.' : 'No output.'),
  );
}

const LOC_RE = /((?:[A-Za-z]:)?[\w./\\-]+\.(?:rs|py|go|js|jsx|ts|tsx|mjs|java|kt|cs))(?::|", line |:line )(\d+)/g;
function messageView(text) {
  const pre = el('pre', { class: 'test-msg' });
  let last = 0;
  for (const m of text.matchAll(LOC_RE)) {
    pre.append(text.slice(last, m.index));
    const [whole, file, line] = m;
    pre.append(el('a', { class: 'test-loc', onclick: () => hooks.openFile(resolve(file), +line, 1, 0) }, whole));
    last = m.index + whole.length;
  }
  pre.append(text.slice(last));
  return pre;
}

function testMenu(e, o) {
  showMenu(e.clientX, e.clientY, [
    ['Go to Test', () => locate(o)],
    ['Run This Test', () => {
      const doc = [...state.docs.values()].find((d) => (d.tests || []).some((t) => !t.suite && matches(o, t.qualified)));
      const t = doc?.tests.find((x) => !x.suite && matches(o, x.qualified));
      runTarget(t ? { file: doc.path, name: t.qualified } : { file: o.file ? resolve(o.file) : null, name: o.name });
    }],
    o.message ? ['Copy Output', () => navigator.clipboard?.writeText(o.message)] : null,
  ]);
}

function tools() {
  return [
    el('button', { title: 'Rerun', onclick: () => (view.last ? runTarget(view.last) : runAll()) }, '↻ Rerun'),
    el('button', { title: 'Rerun failed tests', onclick: rerunFailed }, '↻ Failed'),
    el('button', { class: view.showPassed ? 'active' : '', title: 'Show passed tests', onclick: () => ((view.showPassed = !view.showPassed), renderResults(), hooks.showPanel('tests')) }, '✓ Passed'),
    el('button', { class: view.auto ? 'active' : '', title: 'Rerun the last test run after every save', onclick: toggleAuto }, view.auto ? '● Auto-test' : '○ Auto-test'),
    el('button', { title: 'Stop', onclick: () => [...runs.keys()].forEach((id) => invoke('kill_job', { id })) }, '■'),
  ];
}

function toggleAuto() {
  view.auto = !view.auto;
  toast(view.auto ? 'Auto-test on: the last test run repeats after every save.' : 'Auto-test off.');
  if (state.panel === 'tests') hooks.showPanel('tests');
}

async function runAll() {
  await runTarget({});
}

async function runFile() {
  const c = ctx();
  if (!c) return toast('Open a test file first.');
  await runTarget({ file: c.doc.path });
}

async function runAtCursor() {
  const c = ctx();
  if (!c) return toast('Open a test file first.');
  if (!c.doc.tests) {
    c.doc.tests = await invoke('tests_discover', { path: c.doc.path, language: c.doc.info?.id || null, text: c.doc.text() }).catch(() => []);
  }
  const t = testAt(c.doc, c.line);
  if (!t) return c.doc.tests.length ? runTarget({ file: c.doc.path }) : toast('No test at the cursor.');
  await runTarget({ file: c.doc.path, name: t.qualified, suite: t.suite });
}

async function runContext() {
  const c = ctx();
  if (c && (c.doc.tests?.length || TESTABLE.has(c.doc.info?.id))) {
    if (!c.doc.tests) c.doc.tests = await invoke('tests_discover', { path: c.doc.path, language: c.doc.info?.id || null, text: c.doc.text() }).catch(() => []);
    if (c.doc.tests.length) return runAtCursor();
  }
  return hooks.runCommandBase('build.runFile');
}

let lastConfig = null;
let autoBuild = false;
try {
  autoBuild = localStorage.getItem('cascade-ide.autoBuild') === '1';
} catch {}

async function startConfig(name) {
  await hooks.saveAll?.();
  let r;
  try {
    r = await invoke('run_config_start', { name });
  } catch (e) {
    return toast(String(e), true, 7000);
  }
  lastConfig = name;
  if (r.open_url) setTimeout(() => hooks.openPreview?.(r.open_url), r.jobs.length ? 2500 : 0);
}

async function addConfiguration() {
  const type = await quickPick([
    { label: 'Command', detail: 'any shell command', value: 'command' },
    { label: 'Script / Application', detail: 'python, node, ruby, bash, jar… file', value: 'script' },
    { label: 'Docker container', value: 'docker' },
    { label: 'Docker Compose service', value: 'compose' },
    { label: 'Browser / local preview', value: 'browser' },
    { label: 'Tests', value: 'test' },
    { label: 'Compound (run several together)', value: 'compound' },
  ], 'New run configuration');
  if (!type) return;
  const name = await prompt('Configuration name', type);
  if (!name) return;
  const cfg = { name, type };
  const list = (await invoke('run_configs').catch(() => [])) || [];
  if (type === 'command') cfg.command = (await prompt('Command', '')) || '';
  if (type === 'script') cfg.program = (await prompt('Program (path relative to the project)', activeTab()?.doc ? activeTab().doc.path.replace((state.root || '') + '/', '') : '')) || '';
  if (type === 'docker') {
    cfg.image = (await prompt('Image', '')) || '';
    cfg.ports = ((await prompt('Ports (comma separated, e.g. 8080:80)', '')) || '').split(',').map((x) => x.trim()).filter(Boolean);
  }
  if (type === 'compose') cfg.service = (await prompt('Service (empty for all)', '')) || '';
  if (type === 'browser') {
    cfg.url = (await prompt('URL', 'http://localhost:3000')) || '';
    cfg.command = (await prompt('Command that starts the server (optional)', '')) || '';
  }
  if (type === 'test') cfg.target = (await prompt('Test file or folder (empty for all tests)', '')) || '';
  if (type === 'compound') {
    const names = list.map((c) => c.name);
    if (!names.length) return toast('Create other configurations first.');
    cfg.configs = ((await prompt(`Configurations to run together (comma separated): ${names.join(', ')}`, names.slice(0, 2).join(', '))) || '').split(',').map((x) => x.trim()).filter(Boolean);
  }
  if (!['compound', 'browser'].includes(type)) {
    const args = await prompt('Program arguments (space separated, optional)', '');
    if (args) cfg.args = args.match(/"[^"]*"|'[^']*'|\S+/g).map((a) => a.replace(/^["']|["']$/g, ''));
    const envFile = await prompt('Environment file (optional, e.g. .env)', '');
    if (envFile) cfg.env_file = envFile;
    const before = await prompt('Before launch (comma separated: build, test, rebuild, a task or another configuration; optional)', '');
    if (before) cfg.before = before.split(',').map((x) => x.trim()).filter(Boolean);
  }
  await invoke('run_configs_save', { configs: [...list.filter((c) => c.name !== name), cfg] }).then(() => toast(`Saved "${name}" in .cascade-ide/run.json.`), (e) => toast(String(e), true));
}

async function configurations() {
  const items = [];
  const saved = (await invoke('run_configs').catch((e) => (toast(String(e), true), []))) || [];
  for (const c of saved) items.push({ label: `▶ ${c.name}`, detail: c.type || 'command', value: () => startConfig(c.name) });
  items.push({ label: '+ Add configuration…', value: addConfiguration }, { label: '✎ Edit configurations (.cascade-ide/run.json)', value: editConfigurations });
  for (const r of recent.filter((x) => x.root === state.root)) items.push({ label: `Test: ${r.label}`, detail: 'recent', value: () => runTarget(r.target) });
  items.push({ label: 'Test: All Tests', value: runAll });
  const c = ctx();
  if (c?.doc.tests?.length) items.push({ label: `Test: ${c.doc.path.split(/[\\/]/).pop()}`, value: runFile });
  for (const [id, label] of [['build.run', 'Run Project'], ['build.runFile', 'Run Current File'], ['build.build', 'Build'], ['build.test', 'Test (build tool)'], ['debug.start', 'Debug']]) items.push({ label, detail: id, value: () => hooks.runCommandBase(id) });
  for (const t of settings().tasks || []) items.push({ label: `Task: ${t.name}`, detail: t.command, value: () => hooks.runCommandBase('task:' + t.name) });
  items.push({ label: 'Tools…', detail: 'IDE tools for this project', value: () => hooks.runCommandBase('tools.run') });
  const pick = await quickPick(items, 'Run configuration');
  if (pick) pick();
}

async function generateTest() {
  const t = activeTab();
  if (!t?.view || !t.doc) return toast('Open a file first.');
  const doc = t.doc;
  const line = t.view.state.doc.lineAt(t.view.state.selection.main.head).number;
  const syms = doc.symbols || [];
  const fn = syms.filter((s) => ['function', 'method'].includes(s.kind) && s.line <= line && (s.end_line || s.line) >= line).pop() || syms.find((s) => ['function', 'method'].includes(s.kind));
  const cls = syms.filter((s) => ['class', 'struct', 'interface'].includes(s.kind) && s.line <= line && (s.end_line || s.line) >= line).pop();
  if (!fn && !cls) return toast('Put the cursor inside a function or class.');
  const name = fn?.name || cls.name;
  const cap = name[0].toUpperCase() + name.slice(1);
  const path = doc.path.replace(/\\/g, '/');
  const dir = path.replace(/\/[^/]*$/, '');
  const file = path.split('/').pop();
  const stem = file.replace(/\.[^.]+$/, '');
  const ext = file.split('.').pop();
  const id = doc.info?.id || '';
  let target;
  let text;
  let append;
  if (id === 'rust') {
    const src = doc.text();
    const test = `\n    #[test]\n    fn ${name}_works() {\n        let result = ${fn ? `${name}()` : `${name}::default()`};\n        assert!(true, "{:?}", result);\n    }\n`;
    const m = /#\[cfg\(test\)\]\s*mod tests\s*\{/.exec(src);
    if (m) {
      const end = src.lastIndexOf('}');
      t.view.dispatch({ changes: { from: end, insert: test.slice(1) } });
    } else t.view.dispatch({ changes: { from: src.length, insert: `\n#[cfg(test)]\nmod tests {\n    use super::*;\n${test}}\n` } });
    return toast(`Added a test for ${name}.`);
  }
  if (id === 'python') {
    target = `${state.root}/tests/test_${stem}.py`;
    const mod = path.replace(state.root.replace(/\\/g, '/') + '/', '').replace(/\.py$/, '').replace(/\//g, '.').replace(/^src\./, '');
    text = `from ${mod} import ${cls && !fn ? cls.name : cls ? cls.name : name}\n\n`;
    append = cls && fn ? `\n\nclass Test${cls.name}:\n    def test_${name}(self):\n        obj = ${cls.name}()\n        assert obj.${name}() is not None\n` : `\n\ndef test_${name}():\n    assert ${name}() is not None\n`;
  } else if (id === 'go') {
    target = `${dir}/${stem}_test.go`;
    const pkg = (doc.text().match(/^package\s+(\w+)/m) || [])[1] || 'main';
    text = `package ${pkg}\n\nimport "testing"\n`;
    append = `\nfunc Test${cap}(t *testing.T) {\n\tgot := ${name}()\n\t_ = got\n}\n`;
  } else if (/^(javascript|typescript)/.test(id)) {
    target = `${dir}/${stem}.test.${ext}`;
    const vitest = true;
    text = `import { describe, it, expect } from '${vitest ? 'vitest' : '@jest/globals'}';\nimport { ${cls && !fn ? cls.name : name} } from './${stem}';\n`;
    append = `\ndescribe('${name}', () => {\n  it('works', () => {\n    expect(${name}()).toBeDefined();\n  });\n});\n`;
  } else if (id === 'java' || id === 'kotlin') {
    const cn = cls?.name || stem;
    target = path.replace('/src/main/', '/src/test/').replace(new RegExp(`${cn}\\.(java|kt)$`), `${cn}Test.$1`);
    if (target === path) target = `${dir}/${cn}Test.${ext}`;
    const pkg = (doc.text().match(/^package\s+([\w.]+)/m) || [])[1];
    text = id === 'java' ? `${pkg ? `package ${pkg};\n\n` : ''}import org.junit.jupiter.api.Test;\n\nimport static org.junit.jupiter.api.Assertions.*;\n\nclass ${cn}Test {\n}\n` : `${pkg ? `package ${pkg}\n\n` : ''}import org.junit.jupiter.api.Test\nimport org.junit.jupiter.api.Assertions.*\n\nclass ${cn}Test {\n}\n`;
    append = id === 'java' ? `    @Test\n    void ${name}() {\n        ${cn} subject = new ${cn}();\n        assertNotNull(subject);\n    }\n` : `    @Test\n    fun ${name}() {\n        val subject = ${cn}()\n        assertNotNull(subject)\n    }\n`;
    const existing = await invoke('read_file', { path: target }).then((d) => d.text, () => null);
    const base = existing ?? text;
    const at = base.lastIndexOf('}');
    await invoke('write_file', { path: target, text: base.slice(0, at) + append + base.slice(at) }).catch((e) => toast(String(e), true));
    hooks.renderTree?.();
    return hooks.openFile(target);
  } else if (id === 'csharp') {
    const cn = cls?.name || stem;
    target = `${dir}/${cn}Tests.cs`;
    text = `using Xunit;\n\npublic class ${cn}Tests\n{\n}\n`;
    const existing = await invoke('read_file', { path: target }).then((d) => d.text, () => null);
    const base = existing ?? text;
    const at = base.lastIndexOf('}');
    await invoke('write_file', { path: target, text: base.slice(0, at) + `    [Fact]\n    public void ${cap}Works()\n    {\n        var subject = new ${cn}();\n        Assert.NotNull(subject);\n    }\n` + base.slice(at) }).catch((e) => toast(String(e), true));
    hooks.renderTree?.();
    return hooks.openFile(target);
  } else return toast('Test generation is not available for this language.');
  const existing = await invoke('read_file', { path: target }).then((d) => d.text, () => null);
  await invoke('write_file', { path: target, text: (existing ?? text) + append }).catch((e) => toast(String(e), true));
  hooks.renderTree?.();
  hooks.openFile(target);
}

async function editConfigurations() {
  const p = await invoke('run_configs_file').catch((e) => (toast(String(e), true), null));
  if (p) hooks.openFile(p);
}

export function testCommands() {
  return {
    'test.runAtCursor': runAtCursor,
    'test.runFile': runFile,
    'test.runAll': runAll,
    'test.rerun': () => (view.last ? runTarget(view.last) : runAll()),
    'test.rerunFailed': rerunFailed,
    'test.showResults': () => hooks.showPanel('tests'),
    'test.toggleAuto': toggleAuto,
    'test.coverageFile': () => {
      const c = ctx();
      return runTarget({ file: c?.doc.path || null, coverage: true });
    },
    'test.coverageAll': () => runTarget({ coverage: true }),
    'test.hideCoverage': () => {
      coverage.clear();
      coverageSummary = [];
      refreshGutters();
      renderResults();
    },
    'test.generate': generateTest,
    'run.context': runContext,
    'run.configurations': configurations,
    'run.addConfiguration': addConfiguration,
    'run.editConfigurations': editConfigurations,
    'run.rerunLast': () => (lastConfig ? startConfig(lastConfig) : configurations()),
    'build.toggleAuto': () => {
      autoBuild = !autoBuild;
      try {
        localStorage.setItem('cascade-ide.autoBuild', autoBuild ? '1' : '0');
      } catch {}
      toast(autoBuild ? 'Build on save is on.' : 'Build on save is off.');
    },
  };
}

export function setupTests() {
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), coverageGutter, ...(TESTABLE.has(doc?.info?.id) ? [testGutter] : [])];
  const prevOpen = hooks.onDocOpen;
  hooks.onDocOpen = (doc) => {
    prevOpen?.(doc);
    scheduleDiscover(doc, 50);
  };
  const prevChange = hooks.onDocChange;
  hooks.onDocChange = (doc) => {
    prevChange?.(doc);
    scheduleDiscover(doc);
  };
  const prevSaved = hooks.onSaved;
  hooks.onSaved = (doc) => {
    const r = prevSaved?.(doc);
    if (autoBuild && !String(doc?.path || '').includes('.cascade-ide')) {
      clearTimeout(view.buildTimer);
      view.buildTimer = setTimeout(() => hooks.runCommandBase('build.build'), 500);
    }
    if (view.auto && view.last && !view.running) {
      clearTimeout(view.autoTimer);
      view.autoTimer = setTimeout(() => runTarget(view.last), 300);
    }
    return r;
  };
  const prevPanel = hooks.onPanel;
  hooks.onPanel = (name) => {
    prevPanel?.(name);
    if (name === 'tests') {
      $('#panel-tools').append(...tools());
      renderResults();
    }
  };
  for (const doc of state.docs.values()) scheduleDiscover(doc, 50);
  listen('job-exit', ({ payload }) => finish(payload.id, payload.code));
  renderResults();
}
