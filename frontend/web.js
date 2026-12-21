// This file holds the web project commands. It starts and stops the development server, opens it in a browser, shows a report of the bundle size, and creates a new web project from a template.
//
//
// - `devStart` and `devStop`: start and stop the development server.
// - `devOpen`: opens the running server.
// - `bundleReport`: shows the size of the built bundles.
// - `newWebProject`: creates a web project.
// - `webCommands`: the command list for these tools.

import { hooks, invoke, toast, el, quickPick, prompt } from './core.js';

function fail(e) {
  toast(String(e), true, 9000);
  return null;
}

async function devStart() {
  const mode = await prompt('Dev server mode (.env.[mode] is loaded)', 'development');
  if (mode === null) return;
  const r = await invoke('dev_start', { mode }).catch(fail);
  if (!r) return;
  if (!r.esbuild) toast('esbuild was not found: plain JS, CSS, JSON and assets work; install esbuild (npm i -D esbuild) for TS, JSX and npm packages.', false, 9000);
  hooks.openPreview(r.url);
  toast(`Dev server (${r.mode}) running at ${r.url} — CSS updates hot, other changes reload.`);
}

async function devStop() {
  await invoke('dev_stop');
  toast('Dev server stopped.');
}

async function devOpen() {
  const s = await invoke('dev_status');
  if (!s) return devStart();
  invoke('open_window', { url: s[0] }).catch(fail);
}

function fmt(n) {
  return n > 1048576 ? `${(n / 1048576).toFixed(2)} MB` : n > 1024 ? `${(n / 1024).toFixed(1)} kB` : `${n} B`;
}

async function bundleReport() {
  const list = await invoke('bundle_report', {}).catch(fail);
  if (!list) return;
  const total = list.reduce((a, f) => a + f.size, 0);
  const gz = list.reduce((a, f) => a + f.gzip, 0);
  const max = Math.max(1, ...list.map((f) => f.size));
  hooks.openPage(`bundle:${Date.now()}`, 'Bundle Size', '▤', (dom) => dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:10px' },
    el('h3', {}, `${list.length} files · ${fmt(total)} · gzip ${fmt(gz)}`),
    ...list.map((f) => el('div', { class: 'mono small', style: 'display:grid;grid-template-columns:1fr 90px 90px;gap:8px;align-items:center;padding:2px 0' },
      el('div', {}, el('div', {}, f.path), el('div', { style: `height:4px;background:var(--accent,#0e639c);width:${Math.max(1, (f.size / max) * 100)}%` })),
      el('span', { style: 'text-align:right' }, fmt(f.size)),
      el('span', { class: 'muted', style: 'text-align:right' }, `gz ${fmt(f.gzip)}`))))));
}

async function newWebProject() {
  const template = await quickPick([
    ['vanilla', 'Vanilla JavaScript'], ['vanilla-ts', 'Vanilla TypeScript'], ['react', 'React'], ['react-ts', 'React + TypeScript'],
    ['preact', 'Preact'], ['preact-ts', 'Preact + TypeScript'], ['vue', 'Vue'], ['vue-ts', 'Vue + TypeScript'],
    ['svelte', 'Svelte'], ['svelte-ts', 'Svelte + TypeScript'], ['lit', 'Lit'], ['lit-ts', 'Lit + TypeScript'],
  ].map(([value, label]) => ({ label, detail: 'Vite project', value })), 'New web project');
  if (!template) return;
  const name = await prompt('Project name', 'my-app');
  if (!name) return;
  const parent = await invoke('pick_folder');
  if (!parent) return;
  const r = await invoke('scaffold_project', { parent, name, template }).catch(fail);
  if (!r) return;
  toast(`Created ${r[1].length} files in ${r[0]}. Opening it; run "npm install" in the terminal.`);
  hooks.openFolder ? hooks.openFolder(r[0]) : invoke('new_window', { folder: r[0] }).catch(fail);
}

export function webCommands() {
  return {
    'dev.start': devStart,
    'dev.stop': devStop,
    'dev.open': devOpen,
    'dev.bundleReport': bundleReport,
    'project.newWeb': newWebProject,
  };
}
