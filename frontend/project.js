// This file has tools for Python projects and for running code from the editor. It shows the project structure, selects the interpreter, lists and manages packages, runs a file, a selection or a cell, and starts framework run targets.
//
//
// - `structure`: shows the project structure.
// - `selectInterpreter` and `packages`: choose the Python interpreter and manage its packages.
// - `cellAt(text, line)`: finds the notebook-style cell around a line.
// - `python` and `runCode`: run Python code.
// - `runCell` and `runSelection`: run the current cell or the selected text.
// - `frameworkRuns`: starts the run targets of a framework.
// - `projectCommands`: the commands for these tools.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, basename } from './core.js';
import { sendToRepl } from './terminal.js';

async function structure() {
  if (!state.root) return toast('Open a folder first.');
  const [mods, sdks] = await Promise.all([invoke('project_modules').catch(() => []), invoke('project_sdks').catch(() => [])]);
  const exclude = (await invoke('settings_get', { key: 'exclude' }).catch(() => [])) || [];
  hooks.openPage('project-structure', 'Project Structure', '▦', (dom) => {
    const section = (title, ...kids) => el('div', { class: 'ps-section' }, el('h3', {}, title), ...kids);
    const modBox = mods.length
      ? mods.map((m) => {
          const deps = el('div', { class: 'ps-deps', hidden: true }, ...m.dependencies.map((d) => el('div', { class: 'mono small' }, `${d.name}  `, el('span', { class: 'muted' }, `${d.version} · ${d.scope}`))));
          return el('div', { class: 'ps-mod' },
            el('div', { class: 'ps-head', onclick: () => (deps.hidden = !deps.hidden) }, el('b', {}, m.name || basename(m.path)), el('span', { class: 'muted small' }, `  ${m.kind} · ${rel(m.path) || '.'} · ${m.dependencies.length} dependencies`)),
            el('div', { class: 'small' },
              m.source_roots.length ? el('span', { class: 'ps-tag src' }, `Sources: ${m.source_roots.join(', ')}`) : null,
              m.test_roots.length ? el('span', { class: 'ps-tag test' }, `Tests: ${m.test_roots.join(', ')}`) : null,
              m.resource_roots.length ? el('span', { class: 'ps-tag res' }, `Resources: ${m.resource_roots.join(', ')}`) : null,
              m.generated.length ? el('span', { class: 'ps-tag gen' }, `Generated/Output: ${m.generated.join(', ')}`) : null,
            ),
            deps,
          );
        })
      : [el('div', { class: 'muted' }, 'No modules detected.')];
    const excl = el('div', {}, ...exclude.map((x, i) => el('div', { class: 'mono small' }, x, el('a', { class: 'small', style: 'margin-left:8px;cursor:pointer', onclick: async () => (exclude.splice(i, 1), await invoke('settings_set', { key: 'exclude', value: exclude }), hooks.loadConfig?.(), structure()) }, '✕'))), el('a', { class: 'small', style: 'cursor:pointer', onclick: async () => {
      const g = await prompt('Exclude folder or glob from indexing and search', 'dist/**');
      if (!g) return;
      exclude.push(g);
      await invoke('settings_set', { key: 'exclude', value: exclude });
      hooks.loadConfig?.();
      structure();
    } }, '+ Exclude folder'));
    dom.append(el('div', { class: 'ps-page scroll' },
      section('Modules', ...modBox),
      section('SDKs and Tools', el('table', { class: 'prof-table' }, ...sdks.map((s) => el('tr', {}, el('td', {}, s.name), el('td', { class: 'mono small' }, s.version), el('td', { class: 'muted small' }, s.path))))),
      section('Excluded Directories', excl),
    ));
  });
}

async function selectInterpreter() {
  const list = await invoke('python_interpreters').catch((e) => (toast(String(e), true), []));
  const cur = (await invoke('settings_get', { key: 'python_interpreter' }).catch(() => '')) || '';
  const pick = await quickPick([{ label: 'Automatic (project virtualenv, else system)', value: '', detail: cur ? '' : 'current' }, ...list.map((i) => ({ label: i.version || basename(i.path), description: i.kind, detail: `${i.path}${i.path === cur ? '  · current' : ''}`, value: i.path })), { label: 'Create virtualenv (.venv)…', value: '\0create' }], 'Python interpreter');
  if (pick == null) return;
  if (pick === '\0create') {
    const base = list.find((i) => i.kind === 'system')?.path || 'python3';
    const id = await invoke('run_shell', { command: `${base} -m venv .venv`, label: 'Create virtualenv' }).catch((e) => (toast(String(e), true), null));
    if (id != null) state.jobs.set(id, { onExit: () => toast('Created .venv. Select it with Python: Select Interpreter.') });
    return;
  }
  await invoke('settings_set', { key: 'python_interpreter', value: pick }).then(() => toast(pick ? `Python interpreter: ${pick}` : 'Python interpreter: automatic'), (e) => toast(String(e), true));
  hooks.loadConfig?.();
}

async function packages() {
  const managers = await invoke('package_managers').catch(() => []);
  if (!managers.length) return toast('No package manager detected in this project.');
  const manager = managers.length === 1 ? managers[0] : await quickPick(managers.map((m) => ({ label: m, value: m })), 'Package manager');
  if (!manager) return;
  const action = await quickPick([{ label: 'Install / add package…', value: 'install' }, { label: 'Install as dev dependency…', value: 'dev' }, { label: 'Upgrade package…', value: 'upgrade' }, { label: 'Remove package…', value: 'remove' }, { label: 'List installed packages', value: 'list' }, { label: 'Show outdated packages', value: 'outdated' }], `${manager} packages`);
  if (!action) return;
  let name = '';
  if (!['list', 'outdated'].includes(action)) {
    name = await prompt('Package name (optionally with version, e.g. requests==2.32 or lodash@4)', '');
    if (!name) return;
  }
  await invoke('package_run', { manager, action: action === 'dev' ? 'install' : action, name, dev: action === 'dev' }).catch((e) => toast(String(e), true));
}

function cellAt(text, line) {
  const lines = text.split('\n');
  const marker = /^\s*#\s*%%/;
  let start = 0;
  for (let i = line - 1; i >= 0; i--) if (marker.test(lines[i])) {
    start = i + 1;
    break;
  }
  let end = lines.length;
  for (let i = line; i < lines.length; i++) if (marker.test(lines[i])) {
    end = i;
    break;
  }
  return { code: lines.slice(start, end).join('\n'), next: end + 1 };
}

async function python() {
  const cur = (await invoke('settings_get', { key: 'python_interpreter' }).catch(() => '')) || '';
  if (cur) return cur;
  const list = await invoke('python_interpreters').catch(() => []);
  return list.find((i) => i.kind !== 'system')?.path || list[0]?.path || 'python3';
}

async function runCode(code) {
  if (!code.trim()) return;
  const b64 = btoa(String.fromCharCode(...new TextEncoder().encode(code)));
  await sendToRepl('Python Console', await python(), `exec(compile(__import__('base64').b64decode('${b64}').decode(), '<cell>', 'exec'))\r`);
}

async function runCell(advance) {
  const t = activeTab();
  if (!t?.view || t.doc?.info?.id !== 'python') return toast('Open a Python file first.');
  const v = t.view;
  const line = v.state.doc.lineAt(v.state.selection.main.head).number;
  const cell = cellAt(v.state.doc.toString(), line);
  await runCode(cell.code);
  if (advance && cell.next <= v.state.doc.lines) v.dispatch({ selection: { anchor: v.state.doc.line(cell.next).from }, scrollIntoView: true });
}

async function runSelection() {
  const t = activeTab();
  if (!t?.view) return;
  const s = t.view.state.selection.main;
  const code = s.empty ? t.view.state.doc.lineAt(s.head).text : t.view.state.sliceDoc(s.from, s.to);
  const id = t.doc?.info?.id;
  if (id === 'python') return runCode(code);
  const repl = id === 'javascript' || id === 'typescript' ? ['Node Console', 'node'] : id === 'ruby' ? ['Ruby Console', 'irb'] : null;
  if (!repl) return toast('Run in console is available for Python, JavaScript and Ruby.');
  await sendToRepl(repl[0], repl[1], code.replace(/\n/g, '\r') + '\r');
}

async function frameworkRuns() {
  const list = await invoke('framework_runs').catch(() => []);
  if (!list.length) return toast('No framework run targets detected (Django, Flask, FastAPI, Streamlit, package scripts, Docker).');
  const pick = await quickPick(list.map((r) => ({ label: r.name, detail: r.command, value: r })), 'Run');
  if (!pick) return;
  await invoke('run_shell', { command: pick.command, label: pick.name }).catch((e) => toast(String(e), true));
  if (pick.url) setTimeout(() => hooks.openPreview?.(pick.url), 3000);
}

export function projectCommands() {
  return {
    'project.structure': structure,
    'python.selectInterpreter': selectInterpreter,
    'python.runCell': () => runCell(false),
    'python.runCellAndAdvance': () => runCell(true),
    'python.console': async () => sendToRepl('Python Console', await python(), ''),
    'editor.runSelectionInConsole': runSelection,
    'packages.manage': packages,
    'run.frameworks': frameworkRuns,
  };
}
