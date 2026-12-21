// This file is the structural search and replace page. A pattern can match code by its structure rather than by its text. The page holds a set of example patterns, reads the constraints the user writes, and runs the search on the file of the active tab.
//
//
// - `EXAMPLES`: sample patterns shown to the user.
// - `parseConstraints(text)`: reads the constraints entered next to a pattern.
// - `openPage(initial)`: opens the search page with optional starting values.
// - `activeTabPath`: returns the file to search.
// - `saved`: remembers the last search.
// - `structuralCommands`: the command that opens the page.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, confirmDialog } from './core.js';
import * as E from './editor.js';

const EXAMPLES = [
  { name: 'equals() on possibly null value', language: 'java', pattern: '$a$.equals($b$)', replace: 'Objects.equals($a$, $b$)', constraints: '' },
  { name: 'Compare with itself', language: 'javascript', pattern: '$x$ === $x$', replace: '', constraints: '' },
  { name: 'console.log with any arguments', language: 'typescript', pattern: 'console.log($args$)', replace: '', constraints: 'args: list min=0' },
  { name: 'Python print to logging', language: 'python', pattern: 'print($args$)', replace: 'logger.info($args$)', constraints: 'args: list min=0' },
  { name: 'Rust unwrap to expect', language: 'rust', pattern: '$e$.unwrap()', replace: '$e$.expect("TODO: explain")', constraints: '' },
  { name: 'Go error check', language: 'go', pattern: 'if err != nil { return $r$ }', replace: '', constraints: 'r: list min=0' },
];

function parseConstraints(text) {
  const out = {};
  for (const line of text.split('\n')) {
    const m = /^\s*\$?(\w+)\$?\s*:\s*(.*)$/.exec(line);
    if (!m) continue;
    const c = { regex: '', list: false, invert: false };
    let rest = m[2];
    const re = /regex=("([^"]*)"|\/([^/]*)\/|(\S+))/.exec(rest);
    if (re) {
      c.regex = re[2] ?? re[3] ?? re[4];
      rest = rest.replace(re[0], '');
    }
    if (/\blist\b/.test(rest)) c.list = true;
    if (/\bnot\b/.test(rest)) c.invert = true;
    const min = /min=(\d+)/.exec(rest);
    const max = /max=(\d+)/.exec(rest);
    if (min) c.min = +min[1];
    if (max) c.max = +max[1];
    out[m[1]] = c;
  }
  return out;
}

async function saved() {
  return ((await invoke('settings_get', { key: 'structural_templates' }).catch(() => [])) || []).concat(EXAMPLES.map((e) => ({ ...e, example: true })));
}

async function openPage(initial = {}) {
  const t = activeTab();
  const lang = initial.language || t?.doc?.info?.id || 'javascript';
  hooks.openPage('structural-search', 'Structural Search', '⌕', (dom) => {
    const pattern = el('textarea', { class: 'mono', rows: 3, spellcheck: 'false', placeholder: 'Pattern, e.g. $a$.equals($b$)' });
    pattern.value = initial.pattern || (t?.view && !t.view.state.selection.main.empty ? t.view.state.sliceDoc(t.view.state.selection.main.from, t.view.state.selection.main.to) : '');
    const replace = el('textarea', { class: 'mono', rows: 2, spellcheck: 'false', placeholder: 'Replacement template (optional), e.g. Objects.equals($a$, $b$)' });
    replace.value = initial.replace || '';
    const constraints = el('textarea', { class: 'mono', rows: 2, spellcheck: 'false', placeholder: 'Constraints, one per line: name: regex=/^get/ min=0 max=3 list not' });
    constraints.value = initial.constraints || '';
    const langInput = el('input', { value: lang, style: 'width:140px', title: 'Language id' });
    const scope = el('select', {}, el('option', { value: 'project' }, 'Whole project'), el('option', { value: 'file' }, 'Current file'));
    const results = el('div', { class: 'scroll ssr-results' });
    const status = el('span', { class: 'muted small' });
    let last = [];
    const args = () => ({ pattern: pattern.value, language: langInput.value.trim(), constraints: parseConstraints(constraints.value), path: scope.value === 'file' ? activeTabPath() : null, buffers: E.openBuffers() });
    const run = async () => {
      if (!pattern.value.trim()) return;
      status.textContent = 'Searching…';
      last = await invoke('structural_search', { ...args(), template: replace.value || null }).catch((e) => (toast(String(e), true), []));
      status.textContent = `${last.length} match(es) in ${new Set(last.map((h) => h.path)).size} file(s)`;
      results.replaceChildren(
        ...last.slice(0, 1000).map((h) =>
          el('div', { class: 'ssr-hit', onclick: () => hooks.openFile(h.path, h.line, h.col, h.end - h.start) },
            el('div', { class: 'muted small' }, `${rel(h.path)}:${h.line}`),
            el('pre', { class: 'mono' }, h.text),
            h.replacement != null ? el('pre', { class: 'mono ssr-repl' }, '→ ' + h.replacement) : null,
            h.vars.length ? el('div', { class: 'small muted' }, h.vars.map(([k, v]) => `$${k}$ = ${v.slice(0, 60)}`).join('   ')) : null,
          ),
        ),
      );
    };
    const replaceAll = async () => {
      if (!replace.value.trim()) return toast('Write a replacement template first.');
      if (!last.length) await run();
      if (!last.length) return;
      if ((await confirmDialog(`Replace ${last.length} match(es) in ${new Set(last.map((h) => h.path)).size} file(s)?`, ['Replace', 'Cancel'])) !== 'Replace') return;
      const changes = await invoke('structural_replace', { ...args(), template: replace.value }).catch((e) => (toast(String(e), true), null));
      if (!changes) return;
      for (const f of changes) {
        const doc = state.docs.get(f.path);
        if (doc) E.docDispatch(doc, { changes: f.edits.map((e) => ({ from: e.start, to: e.end, insert: e.text })) });
        else await invoke('write_file', { path: f.path, text: f.text }).catch((e) => toast(`${rel(f.path)}: ${e}`, true));
      }
      toast(`Replaced in ${changes.length} file(s).`);
      run();
    };
    const saveTpl = async () => {
      const name = await prompt('Template name', '');
      if (!name) return;
      const list = ((await invoke('settings_get', { key: 'structural_templates' }).catch(() => [])) || []).filter((x) => x.name !== name);
      list.push({ name, language: langInput.value.trim(), pattern: pattern.value, replace: replace.value, constraints: constraints.value });
      await invoke('settings_set', { key: 'structural_templates', value: list }).then(() => toast('Template saved.'), (e) => toast(String(e), true));
    };
    const loadTpl = async () => {
      const list = await saved();
      const p = await quickPick(list.map((x) => ({ label: x.name, detail: `${x.language}${x.example ? ' · example' : ''}`, description: x.pattern, value: x })), 'Search templates');
      if (!p) return;
      pattern.value = p.pattern;
      replace.value = p.replace || '';
      constraints.value = p.constraints || '';
      langInput.value = p.language;
      run();
    };
    pattern.addEventListener('keydown', (e) => (e.key === 'Enter' && (e.ctrlKey || e.metaKey) ? (e.preventDefault(), run()) : null));
    dom.append(
      el('div', { class: 'ssr-page' },
        el('div', { class: 'muted small' }, 'Variables are written $name$ and match one expression (or a comma list with "list"). A variable used twice must match the same code.'),
        pattern, constraints, replace,
        el('div', { class: 'row', style: 'gap:6px;align-items:center' }, el('span', { class: 'small' }, 'Language'), langInput, scope, el('button', { onclick: run }, 'Find (Ctrl+Enter)'), el('button', { onclick: replaceAll }, 'Replace All'), el('button', { onclick: saveTpl }, 'Save Template'), el('button', { onclick: loadTpl }, 'Templates…'), status),
        results,
      ),
    );
    if (pattern.value) run();
  });
}

function activeTabPath() {
  return activeTab()?.doc?.path || null;
}

export function structuralCommands() {
  return {
    'search.structural': () => openPage(),
    'search.structuralReplace': () => openPage(),
    'search.structuralTemplates': async () => {
      const list = await saved();
      const p = await quickPick(list.map((x) => ({ label: x.name, detail: x.language, description: x.pattern, value: x })), 'Search templates');
      if (p) openPage(p);
    },
  };
}
