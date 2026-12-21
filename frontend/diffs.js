// This file holds the diff and patch tools. It creates a patch from two files or folders, applies a patch (normally or in reverse), and can recover files that were deleted and saved for recovery.
//
//
// - `readText`, `info`: read a file's text and describe it.
// - `askPath`: asks for a file path.
// - `withClipboard` and `withSaved`: use the clipboard or a saved file as one side of a comparison.
// - `files` and `folders`: compare two files or two folders.
// - `createPatch`: writes a patch for the chosen change.
// - `applyPatch(reverse)`: applies a patch, or undoes it when `reverse` is true.
// - `recoverDeleted` and `offerRecovery`: list and restore deleted files.
// - `diffCommands` and `setupDiffs`: register the commands and start the listeners.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, confirmDialog, basename, timeAgo } from './core.js';

async function readText(path) {
  const doc = state.docs.get(path);
  if (doc) return doc.text();
  const d = await invoke('read_file', { path });
  return d.text;
}

function info(path) {
  return { path, info: hooks.langInfoFor(path) };
}

async function askPath(title, value = '') {
  const p = await prompt(title, value || (state.root ? state.root + '/' : ''));
  return p || null;
}

async function withClipboard() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  let clip = '';
  try {
    clip = await navigator.clipboard.readText();
  } catch {
    return toast('Could not read the clipboard.', true);
  }
  const sel = t.view.state.selection.main;
  const text = sel.empty ? t.view.state.doc.toString() : t.view.state.sliceDoc(sel.from, sel.to);
  hooks.compareTexts(text, clip, sel.empty ? basename(t.doc.path) : 'Selection', 'Clipboard', t.doc);
}

async function withSaved() {
  const t = activeTab();
  if (!t?.doc) return toast('Open a file first.');
  const disk = await invoke('read_file', { path: t.doc.path }).then((d) => d.text, () => '');
  hooks.compareTexts(disk, t.doc.text(), 'On disk', 'Editor', t.doc);
}

async function files() {
  const t = activeTab();
  const a = t?.doc?.path || (await askPath('First file'));
  if (!a) return;
  const b = await askPath(`Compare ${basename(a)} with`, a.replace(/[^/\\]*$/, ''));
  if (!b) return;
  try {
    hooks.compareTexts(await readText(a), await readText(b), rel(a), rel(b), info(a));
  } catch (e) {
    toast(String(e), true);
  }
}

async function folders() {
  const a = await askPath('Left folder', state.root || '');
  if (!a) return;
  const b = await askPath('Right folder');
  if (!b) return;
  const list = await invoke('diff_folders', { a, b }).catch((e) => (toast(String(e), true), null));
  if (!list) return;
  let showSame = false;
  hooks.openPage('folder-diff:' + a + '|' + b, `${basename(a)} ↔ ${basename(b)}`, '⇆', (dom) => {
    const render = () => {
      const counts = { different: 0, 'left-only': 0, 'right-only': 0, same: 0 };
      for (const e of list) counts[e.status]++;
      const rows = list.filter((e) => showSame || e.status !== 'same').map((e) =>
        el('div', { class: `fd-row fd-${e.status}`, onclick: async () => {
          if (e.status === 'same' || e.status === 'different') hooks.compareTexts(await readText(`${a}/${e.path}`), await readText(`${b}/${e.path}`), `left/${e.path}`, `right/${e.path}`, info(`${a}/${e.path}`));
          else hooks.openFile(`${e.status === 'left-only' ? a : b}/${e.path}`);
        } }, el('span', { class: 'fd-mark' }, { different: '≠', 'left-only': '◀', 'right-only': '▶', same: '=' }[e.status]), el('span', {}, e.path), el('span', { class: 'muted small' }, `${e.left_size ?? '—'} / ${e.right_size ?? '—'}`)),
      );
      dom.replaceChildren(
        el('div', { class: 'row', style: 'padding:6px;gap:12px' }, el('span', {}, `≠ ${counts.different}  ◀ ${counts['left-only']}  ▶ ${counts['right-only']}  = ${counts.same}`), el('button', { onclick: () => ((showSame = !showSame), render()) }, showSame ? 'Hide identical' : 'Show identical')),
        el('div', { class: 'scroll mono', style: 'padding:0 8px' }, ...rows),
      );
    };
    render();
  });
}

async function createPatch() {
  const t = activeTab();
  const choice = await quickPick([
    state.git?.repo ? { label: 'All uncommitted changes (git diff HEAD)', value: 'git' } : null,
    t?.doc ? { label: `Unsaved changes of ${basename(t.doc.path)}`, value: 'buffer' } : null,
    t?.doc && state.git?.repo ? { label: `Changes of ${basename(t.doc.path)} since HEAD`, value: 'head' } : null,
  ].filter(Boolean), 'Create patch from');
  if (!choice) return;
  let patch = '';
  if (choice === 'git') patch = await invoke('vcs_diff_working').catch((e) => (toast(String(e), true), ''));
  else {
    const r = rel(t.doc.path);
    const before = choice === 'buffer' ? await invoke('read_file', { path: t.doc.path }).then((d) => d.text, () => '') : await invoke('git_head_text', { path: t.doc.path }).catch(() => '');
    patch = await invoke('diff_patch', { a: before, b: t.doc.text(), aName: `a/${r}`, bName: `b/${r}` });
  }
  if (!patch) return toast('No changes.');
  const out = await askPath('Save patch as', `${state.root || ''}/changes.patch`);
  if (!out) return;
  await invoke('write_file', { path: out, text: patch }).then(() => (toast(`Patch saved to ${rel(out)}.`), hooks.renderTree?.()), (e) => toast(String(e), true));
}

async function applyPatch(reverse = false) {
  const t = activeTab();
  const p = t?.doc?.path?.match(/\.(patch|diff)$/) ? t.doc.path : await askPath(reverse ? 'Patch to revert' : 'Patch file to apply');
  if (!p) return;
  const id = await invoke('diff_apply_patch', { patchPath: p, reverse }).catch((e) => (toast(String(e), true), null));
  if (id != null) state.jobs.set(id, { onExit: (x) => (x?.code ? toast('The patch does not apply; see Output.', true) : toast('Patch applied.'), hooks.refreshGit?.()) });
}

async function recoverDeleted() {
  const list = await invoke('local_history_deleted').catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast('No deleted files in local history.');
  const r = await quickPick(list.map((x) => ({ label: x.path, detail: `${x.action === 'delete' ? 'deleted' : 'missing'} · ${timeAgo(x.time / 1000)}`, value: x })), 'Recover deleted file');
  if (!r) return;
  const path = await invoke('local_history_restore', { path: r.path, hash: r.hash }).catch((e) => (toast(String(e), true), null));
  if (path) {
    hooks.renderTree?.();
    hooks.openFile(path);
  }
}

async function offerRecovery() {
  const list = await invoke('recovery_list').catch(() => []);
  const mine = list.filter((r) => !state.root || r.path.startsWith(state.root));
  if (!mine.length) return;
  const ok = await confirmDialog(`Cascade IDE found unsaved changes from a previous session in ${mine.length} file(s):\n${mine.slice(0, 8).map((r) => rel(r.path)).join('\n')}`, ['Restore', 'Discard']);
  for (const r of mine) {
    if (ok === 'Restore') {
      const doc = await hooks.getDoc(r.path).catch(() => null);
      if (doc) {
        const tab = await hooks.openFileApi(r.path);
        tab?.view?.dispatch({ changes: { from: 0, to: tab.view.state.doc.length, insert: r.text } });
      }
    }
    invoke('recovery_clear', { path: r.path });
  }
}

export function diffCommands() {
  return {
    'diff.clipboard': withClipboard,
    'diff.withSaved': withSaved,
    'diff.files': files,
    'diff.folders': folders,
    'diff.createPatch': createPatch,
    'diff.applyPatch': () => applyPatch(false),
    'diff.revertPatch': () => applyPatch(true),
    'localHistory.recoverDeleted': recoverDeleted,
  };
}

export function setupDiffs() {
  setInterval(() => {
    for (const doc of state.docs.values()) {
      if (doc.dirty && doc.recoveredText !== doc.text()) {
        doc.recoveredText = doc.text();
        invoke('recovery_save', { path: doc.path, text: doc.recoveredText }).catch(() => {});
      } else if (!doc.dirty && doc.recoveredText != null) {
        doc.recoveredText = null;
        invoke('recovery_clear', { path: doc.path }).catch(() => {});
      }
    }
  }, 15000);
  const prevWs = hooks.onWorkspace;
  hooks.onWorkspace = (...a) => {
    const r = prevWs?.(...a);
    setTimeout(offerRecovery, 1500);
    return r;
  };
  const prevSaved = hooks.onSaved;
  hooks.onSaved = (doc) => {
    const r = prevSaved?.(doc);
    if (doc?.path) {
      doc.recoveredText = null;
      invoke('recovery_clear', { path: doc.path }).catch(() => {});
    }
    return r;
  };
}
