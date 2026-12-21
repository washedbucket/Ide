// This file manages scratch files, which are temporary buffers that are not saved in the project. It creates one with a chosen extension, optionally filled with text, and lists the scratch files that exist.
//
//
// - `pickExt`: asks which extension the new file should use.
// - `create(text)`: creates a scratch file.
// - `list`: shows the scratch files.
// - `scratchCommands`: the commands for these actions.

import { state, hooks, invoke, toast, activeTab, quickPick, prompt, confirmDialog, timeAgo } from './core.js';

async function pickExt() {
  const recent = (() => {
    try {
      return JSON.parse(localStorage.getItem('cascade-ide.scratch.recent') || '[]');
    } catch {
      return [];
    }
  })();
  const langs = state.languages.filter((l) => l.extensions?.length).sort((a, b) => (recent.indexOf(b.extensions[0]) + 1 || -1) - (recent.indexOf(a.extensions[0]) + 1 || -1) || a.name.localeCompare(b.name));
  const ext = await quickPick([...langs.map((l) => ({ label: l.name, detail: l.extensions[0], value: l.extensions[0] })), { label: 'Plain text', detail: '.txt', value: '.txt' }], 'New scratch file — language');
  if (ext) {
    try {
      localStorage.setItem('cascade-ide.scratch.recent', JSON.stringify([ext, ...recent.filter((e) => e !== ext)].slice(0, 5)));
    } catch {}
  }
  return ext;
}

async function create(text = '') {
  const t = activeTab();
  const ext = text && t?.doc?.info?.extensions?.[0] ? t.doc.info.extensions[0] : await pickExt();
  if (!ext) return;
  try {
    const path = await invoke('scratch_new', { ext, text });
    hooks.openFile(path, 1, 1, 0);
  } catch (e) {
    toast(String(e), true);
  }
}

async function list() {
  const items = await invoke('scratch_list').catch(() => []);
  if (!items.length) return toast('No scratch files yet.');
  const s = await quickPick(items.map((x) => ({ label: x.name, detail: timeAgo(x.modified), value: x })), 'Scratch files');
  if (!s) return;
  const a = await quickPick([{ label: 'Open', value: 'open' }, { label: 'Rename…', value: 'rename' }, { label: 'Delete', value: 'delete' }], s.name);
  if (a === 'open') return hooks.openFile(s.path, 1, 1, 0);
  if (a === 'rename') {
    const name = await prompt('Rename scratch file', s.name);
    if (name && name !== s.name) await invoke('scratch_rename', { path: s.path, name }).then((p) => hooks.openFile(p, 1, 1, 0), (e) => toast(String(e), true));
  }
  if (a === 'delete' && (await confirmDialog(`Delete ${s.name}?`, ['Delete', 'Cancel'])) === 'Delete') {
    const open = state.groups.flatMap((g) => g.tabs).filter((t) => t.doc?.path === s.path);
    open.forEach((t) => hooks.closeTab(t));
    await invoke('scratch_delete', { path: s.path }).catch((e) => toast(String(e), true));
  }
}

export function scratchCommands() {
  return {
    'scratch.new': () => create(''),
    'scratch.list': list,
    'scratch.fromSelection': () => {
      const t = activeTab();
      const sel = t?.view?.state.selection.main;
      const text = sel && !sel.empty ? t.view.state.sliceDoc(sel.from, sel.to) : '';
      if (!text) return toast('Select some code first.');
      create(text);
    },
  };
}
