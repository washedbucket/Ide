// This file is the Java and JVM panel. It runs Maven or Gradle tasks, picks the profiles and the module to use, starts the main class in debug mode, and shows the results as tables and links to source lines.
//
//
// - `chosen`: the selected profiles, module and offline flag.
// - `run(task)`: runs one build task.
// - `debugMain(m, noDebug)`: starts a main class, with or without the debugger.
// - `table` and `link`: render results and make file links.
// - `openJvm` and `jvmCommands`: open the panel and register its commands.

import { state, hooks, invoke, toast, el, rel } from './core.js';
import { tr } from './i18n.js';

const chosen = { profiles: new Set(), module: '', offline: false };

async function run(task) {
  const cmd = await invoke('jvm_command', { task, profiles: [...chosen.profiles], module: chosen.module, offline: chosen.offline }).catch((e) => (toast(String(e), true), null));
  if (cmd) await invoke('run_shell', { command: cmd, label: task }).catch((e) => toast(String(e), true));
}

function debugMain(m, noDebug) {
  const adapter = m.kind === 'kotlin' ? 'kotlin' : 'java';
  hooks.startDebug?.({ adapter, program: m.file, module: m.class, args: [], extra: noDebug ? { noDebug: true } : {} });
}

function table(head, rows) {
  return el('table', { class: 'db-grid small', style: 'width:100%' }, el('tr', {}, ...head.map((h) => el('th', { style: 'text-align:left' }, tr(h)))), ...rows);
}

function link(file, line, text) {
  return el('a', { href: '#', onclick: (e) => (e.preventDefault(), hooks.openFile(file, line, 1, 0)) }, text);
}

export async function openJvm() {
  if (!state.root) return toast(tr('Open a folder first.'));
  const p = await invoke('jvm_project').catch((e) => (toast(String(e), true), null));
  if (!p) return;
  if (p.tool === 'none' && !p.mains.length) return toast(tr('No Maven or Gradle project found.'));
  hooks.openPage('jvm-project', p.tool === 'gradle' ? 'Gradle' : 'Maven', '☕', (dom) => {
    const filter = el('input', { placeholder: tr('Filter'), style: 'max-width:260px' });
    const body = el('div', { class: 'scroll', style: 'flex:1;overflow:auto;padding:8px 16px' });
    const tabs = [
      ['Lifecycle', () => [
        el('div', { class: 'row', style: 'gap:6px;flex-wrap:wrap' }, ...(p.phases || []).map((ph) => el('button', { onclick: () => run(ph) }, ph))),
        p.profiles.length ? el('div', { style: 'margin-top:10px' }, el('b', {}, tr('Profiles')), ' ', ...p.profiles.map((id) => el('label', { style: 'margin-right:10px' }, el('input', { type: 'checkbox', checked: chosen.profiles.has(id), onchange: (e) => (e.target.checked ? chosen.profiles.add(id) : chosen.profiles.delete(id)) }), ` ${id}`))) : '',
        el('div', { style: 'margin-top:10px' }, el('label', {}, el('input', { type: 'checkbox', checked: chosen.offline, onchange: (e) => (chosen.offline = e.target.checked) }), ` ${tr('Offline mode')}`)),
        el('div', { style: 'margin-top:10px' }, el('b', {}, tr('Plugins')), ' ', el('span', { class: 'muted' }, [...new Set(p.plugins)].join(', ') || '—')),
      ]],
      ['Modules', () => [table(['Module', 'Path', 'Group', 'Version', 'Packaging', ''], p.modules.map((m) => el('tr', {}, el('td', {}, m.name), el('td', { class: 'mono' }, m.path || '.'), el('td', {}, m.group || ''), el('td', {}, m.version || ''), el('td', {}, m.packaging || ''), el('td', {}, el('button', { class: 'small', onclick: () => ((chosen.module = chosen.module === m.path ? '' : m.path), render()) }, chosen.module === m.path ? tr('Selected') : tr('Use for tasks'))))))]],
      ['Dependencies', (q) => [table(['Group', 'Artifact', 'Version', 'Scope', 'Module'], p.dependencies.filter((d) => !q || `${d.group}:${d.artifact}`.toLowerCase().includes(q)).map((d) => el('tr', {}, el('td', {}, d.group || ''), el('td', {}, d.artifact || ''), el('td', {}, d.version || el('span', { class: 'muted' }, tr('managed'))), el('td', {}, d.scope), el('td', {}, d.module))))]],
      ['Run', () => [table(['Main class', 'Kind', ''], p.mains.map((m) => el('tr', {}, el('td', {}, link(m.file, m.line, m.class)), el('td', {}, m.kind), el('td', {}, el('button', { class: 'small', onclick: () => debugMain(m, true) }, tr('Run')), ' ', el('button', { class: 'small', onclick: () => debugMain(m, false) }, tr('Debug'))))))]],
      ...(p.spring || p.endpoints.length ? [
        ['Endpoints', (q) => [table(['Method', 'Path', 'Handler'], p.endpoints.filter((e) => !q || `${e.method} ${e.path} ${e.handler}`.toLowerCase().includes(q)).map((e) => el('tr', {}, el('td', { class: 'mono' }, e.method), el('td', { class: 'mono' }, e.path), el('td', {}, link(e.file, e.line, `${e.handler || '?'} · ${rel(e.file)}:${e.line}`)))))]],
        ['Beans', (q) => [table(['Bean', 'Kind', 'Location'], p.beans.filter((b) => !q || b.name.toLowerCase().includes(q)).map((b) => el('tr', {}, el('td', {}, b.name), el('td', {}, b.kind), el('td', {}, link(b.file, b.line, `${rel(b.file)}:${b.line}`)))))]],
      ] : []),
    ];
    let active = tabs[0][0];
    const bar = el('div', { class: 'row', style: 'gap:4px' });
    const render = () => {
      bar.replaceChildren(...tabs.map(([t]) => el('button', { class: t === active ? 'primary' : '', onclick: () => ((active = t), render()) }, tr(t))));
      const q = filter.value.trim().toLowerCase();
      body.replaceChildren(...tabs.find(([t]) => t === active)[1](q));
    };
    filter.oninput = render;
    const top = el('div', { class: 'row', style: 'gap:8px;padding:8px 12px;border-bottom:1px solid var(--border,#333);align-items:center;flex-wrap:wrap' }, bar, el('span', { style: 'flex:1' }), filter, el('button', { onclick: () => openJvm() }, '↻'));
    dom.replaceChildren(el('div', { style: 'display:flex;flex-direction:column;height:100%' }, top, body));
    render();
  });
}

export function jvmCommands() {
  return {
    'jvm.project': openJvm,
    'spring.endpoints': openJvm,
  };
}
