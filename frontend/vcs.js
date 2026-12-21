// This file is the version control panel for the editor. It shows blame, the file and project history, branches, stashes, conflicts and commit details, and it runs the common Git operations. Destructive actions ask for confirmation first.
//
//
// - `loadBlame` and `toggleBlame`: show who changed each line.
// - `run(op, args, confirmed)`: runs one Git operation, asking first when the operation is destructive.
// - `reloadOpenDocs`: reloads the files that changed on disk.
// - `commitItem`, `commitActions`, `commitFiles`: show a commit and what it did.
// - `fileHistory`, `log`, `lineHistory`: history views.
// - `branches`, `newBranch`, `stash`, `stashes`, `cherryPick`: branch and stash actions.
// - `conflicts`: lists and resolves conflicts.
// - `operation(op)` and `amend`: merge, rebase and amend actions.
// - `compareRevisions`: opens a diff between two revisions.
// - `vcsCommands` and `setupVcs`: register the commands and start the listeners.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, confirmDialog, settings, timeAgo, basename } from './core.js';
import * as E from './editor.js';

const ZERO = /^0+$/;

async function loadBlame(doc) {
  if (!doc?.path || !state.git?.repo || !settings().editor.inline_blame) return;
  const lines = await invoke('vcs_blame', { path: doc.path, text: null }).catch(() => null);
  doc.blame = lines && lines.map((b) => ({ ...b, uncommitted: ZERO.test(b.hash) }));
  E.refreshDocBlame(doc);
}

async function run(op, args = {}, confirmed = false) {
  try {
    const id = await invoke('vcs_run', { op, args, confirmed });
    state.jobs.set(id, { onExit: (p) => setTimeout(() => (hooks.refreshGit?.(), reloadOpenDocs(), p?.code && toast(`git ${op} failed; see Output.`, true)), 100) });
    return id;
  } catch (e) {
    toast(String(e), true, 6000);
    return null;
  }
}

async function reloadOpenDocs() {
  for (const doc of state.docs.values()) if (doc.blame) loadBlame(doc);
}

async function sure(text, action = 'Continue') {
  return (await confirmDialog(text, [action, 'Cancel'])) === action;
}

function commitItem(c) {
  return { label: `${c.short}  ${c.subject}`, detail: `${c.author} · ${timeAgo(c.time)}${c.refs.length ? ' · ' + c.refs.join(', ') : ''}`, value: c };
}

function activeFile() {
  const t = activeTab();
  if (!t?.doc) toast('Open a file first.');
  return t?.doc || null;
}

async function compareRevisions(path, a, b, left, right) {
  const [ta, tb] = await Promise.all([a ? invoke('vcs_file_at', { rev: a, path }).catch(() => '') : Promise.resolve(''), b ? invoke('vcs_file_at', { rev: b, path }).catch(() => '') : Promise.resolve(state.docs.get(path)?.text() ?? '')]);
  hooks.compareTexts(ta, tb, left, right, state.docs.get(path) || { path, info: hooks.langInfoFor(path) });
}

async function commitActions(c, path) {
  const actions = [
    { label: 'Show changed files', value: 'files' },
    path ? { label: `Compare ${basename(path)} with the current version`, value: 'compareLocal' } : null,
    path ? { label: `Compare ${basename(path)} with the previous revision`, value: 'comparePrev' } : null,
    path ? { label: `Roll back ${basename(path)} to this revision`, value: 'rollback' } : null,
    { label: 'Cherry-pick', value: 'cherryPick' },
    { label: 'Revert commit', value: 'revert' },
    { label: 'New branch here…', value: 'branch' },
    { label: 'New tag here…', value: 'tag' },
    { label: 'Check out this revision (detached)', value: 'checkoutRev' },
    { label: 'Reset current branch to here…', value: 'reset' },
    { label: 'Copy revision hash', value: 'copy' },
  ].filter(Boolean);
  const a = await quickPick(actions, `${c.short} ${c.subject}`);
  if (!a) return;
  const file = path && (c.path ? `${state.root}/${c.path}` : path);
  switch (a) {
    case 'files':
      return commitFiles(c.hash);
    case 'compareLocal':
      return compareRevisions(path, c.hash, null, c.short, 'Local');
    case 'comparePrev':
      return c.parents[0] ? compareRevisions(file, `${c.hash}^1`, c.hash, `${c.short}^`, c.short) : toast('This is the first commit.');
    case 'rollback':
      if (await sure(`Replace ${rel(path)} with its content at ${c.short}? Unsaved and uncommitted changes to it are lost.`, 'Roll Back')) run('rollbackFile', { rev: c.hash, path }, true);
      return;
    case 'cherryPick':
      return run('cherryPick', { rev: c.hash });
    case 'revert':
      return run('revert', { rev: c.hash });
    case 'branch': {
      const name = await prompt('New branch name');
      return name && run('createBranch', { branch: name, from: c.hash });
    }
    case 'tag': {
      const name = await prompt('Tag name');
      if (!name) return;
      const message = await prompt('Tag message (empty for a lightweight tag)');
      return run('tag', { name, rev: c.hash, message: message || null });
    }
    case 'checkoutRev':
      return run('checkoutRev', { rev: c.hash });
    case 'reset': {
      const mode = await quickPick([
        { label: 'Soft', detail: 'keep changes staged', value: 'soft' },
        { label: 'Mixed', detail: 'keep changes unstaged', value: 'mixed' },
        { label: 'Keep', detail: 'keep local changes, stop on conflicts', value: 'keep' },
        { label: 'Hard', detail: 'discard all changes', value: 'hard' },
      ], `Reset to ${c.short}`);
      if (!mode) return;
      if (mode === 'hard' && !(await sure(`Hard reset to ${c.short}? All uncommitted changes are lost.`, 'Reset'))) return;
      return run('reset', { rev: c.hash, mode }, mode === 'hard');
    }
    case 'copy':
      await navigator.clipboard?.writeText(c.hash);
      return toast('Copied.');
  }
}

async function commitFiles(rev) {
  const d = await invoke('vcs_show', { rev }).catch((e) => (toast(String(e), true), null));
  if (!d) return;
  const f = await quickPick(d.files.map((x) => ({ label: x.path, detail: x.old_path ? `${x.status} ← ${x.old_path}` : x.status, value: x })), `${d.commit.short} ${d.commit.subject}`);
  if (!f) return;
  const path = `${state.root}/${f.path}`;
  const before = f.status === 'A' ? '' : await invoke('vcs_file_at', { rev: `${rev}^1`, path: `${state.root}/${f.old_path || f.path}` }).catch(() => '');
  const after = f.status === 'D' ? '' : await invoke('vcs_file_at', { rev, path }).catch(() => '');
  hooks.compareTexts(before, after, `${d.commit.short}^`, d.commit.short, { path, info: hooks.langInfoFor(path) });
}

async function fileHistory() {
  const doc = activeFile();
  if (!doc) return;
  const list = await invoke('vcs_log', { path: doc.path, limit: 500 }).catch((e) => (toast(String(e), true), null));
  if (!list?.length) return list && toast('No history for this file.');
  const c = await quickPick(list.map(commitItem), `History of ${rel(doc.path)}`);
  if (c) commitActions(c, doc.path);
}

async function log() {
  const query = await prompt('Search commit messages (empty for all)', '');
  if (query === null) return;
  const list = await invoke('vcs_log', { query: query || null, limit: 1000 }).catch((e) => (toast(String(e), true), null));
  if (!list?.length) return list && toast('No commits found.');
  const c = await quickPick(list.map(commitItem), 'Commits');
  if (c) commitActions(c, null);
}

async function lineHistory() {
  const t = activeTab();
  const doc = t?.doc;
  const b = doc?.blame?.[t.view.state.doc.lineAt(t.view.state.selection.main.head).number - 1];
  if (!b) return toast('No blame information for this line.');
  if (b.uncommitted) return toast('This line is not committed yet.');
  const d = await invoke('vcs_show', { rev: b.hash }).catch(() => null);
  if (d) commitActions({ ...d.commit, path: null }, doc.path);
}

async function branches() {
  const list = await invoke('vcs_branches').catch((e) => (toast(String(e), true), null));
  if (!list) return;
  const items = [
    { label: '+ New branch…', value: { create: true } },
    ...list.map((b) => ({ label: `${b.current ? '● ' : ''}${b.remote ? '☁ ' : ''}${b.name}`, detail: `${b.ahead ? `↑${b.ahead} ` : ''}${b.behind ? `↓${b.behind} ` : ''}${b.subject} · ${timeAgo(b.time)}`, value: b })),
  ];
  const b = await quickPick(items, 'Branches');
  if (!b) return;
  if (b.create) return newBranch();
  const actions = b.current
    ? [{ label: 'Rename…', value: 'rename' }, { label: 'Push and set upstream', value: 'pushUpstream' }, { label: 'Show log', value: 'log' }]
    : [
        { label: 'Checkout', value: 'checkout' },
        { label: `Merge into current branch`, value: 'merge' },
        { label: `Rebase current branch onto ${b.name}`, value: 'rebase' },
        { label: 'Compare with current branch (log)', value: 'log' },
        b.remote ? null : { label: 'Rename…', value: 'rename' },
        { label: 'Delete', value: 'delete' },
      ].filter(Boolean);
  const a = await quickPick(actions, b.name);
  if (!a) return;
  if (a === 'checkout') return run('checkout', { branch: b.name, remote: b.remote });
  if (a === 'merge') return run('merge', { branch: b.name });
  if (a === 'rebase') return run('rebase', { branch: b.name });
  if (a === 'pushUpstream') return run('pushUpstream', { branch: b.name });
  if (a === 'rename') {
    const to = await prompt('Rename branch', b.name);
    return to && to !== b.name && run('renameBranch', { branch: b.name, to });
  }
  if (a === 'log') {
    const list = await invoke('vcs_log', { rev: b.name, limit: 300 }).catch((e) => (toast(String(e), true), null));
    if (!list?.length) return;
    const c = await quickPick(list.map(commitItem), `Log of ${b.name}`);
    return c && commitActions(c, null);
  }
  if (a === 'delete') {
    if (!(await sure(`Delete ${b.remote ? 'remote ' : ''}branch ${b.name}?`, 'Delete'))) return;
    if (b.remote) return run('deleteRemoteBranch', { branch: b.name }, true);
    const force = b.upstream && b.ahead === 0 ? false : (await confirmDialog(`Force delete ${b.name} even if it is not merged?`, ['Delete if merged', 'Force delete'])) === 'Force delete';
    return run('deleteBranch', { branch: b.name, force }, true);
  }
}

async function newBranch() {
  const name = await prompt('New branch name');
  if (name) run('createBranch', { branch: name });
}

async function stash() {
  const message = await prompt('Stash message (optional)', '');
  if (message === null) return;
  const untracked = (await confirmDialog('Include untracked files?', ['No', 'Include untracked'])) === 'Include untracked';
  run('stash', { message: message || null, untracked });
}

async function stashes() {
  const list = await invoke('vcs_stashes').catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast('No stashes.');
  const s = await quickPick(list.map((x) => ({ label: x.message, detail: `${x.name} · ${timeAgo(x.time)}`, value: x })), 'Stashes');
  if (!s) return;
  const a = await quickPick([
    { label: 'Apply', value: 'stashApply' },
    { label: 'Pop (apply and drop)', value: 'stashPop' },
    { label: 'Show files', value: 'files' },
    { label: 'Create branch from stash…', value: 'stashBranch' },
    { label: 'Drop', value: 'stashDrop' },
  ], s.message);
  if (!a) return;
  if (a === 'files') {
    const files = await invoke('vcs_stash_files', { index: s.index }).catch(() => []);
    const f = await quickPick(files.map((x) => ({ label: x.path, detail: x.status, value: x })), s.message);
    if (f && f.status !== '?') compareRevisions(`${state.root}/${f.path}`, `${s.name}^1`, s.name, 'Base', s.name);
    return;
  }
  if (a === 'stashBranch') {
    const branch = await prompt('Branch name');
    return branch && run('stashBranch', { index: s.index, branch });
  }
  if (a === 'stashDrop' && !(await sure(`Drop ${s.name} (${s.message})?`, 'Drop'))) return;
  run(a, { index: s.index }, a === 'stashDrop');
}

async function cherryPick() {
  const rev = await prompt('Cherry-pick commit (hash)');
  if (rev) run('cherryPick', { rev });
}

async function conflicts() {
  const files = await invoke('vcs_conflicts').catch((e) => (toast(String(e), true), null));
  if (!files) return;
  if (!files.length) return toast('No conflicts.');
  const path = await quickPick(files.map((p) => ({ label: rel(p), value: p })), 'Conflicted files');
  if (!path) return;
  const a = await quickPick([
    { label: 'Open and resolve in the editor', value: 'open' },
    { label: 'Three-way merge (auto-apply non-conflicting changes)', value: 'merge3' },
    { label: 'Compare yours ↔ theirs', value: 'compare' },
    { label: 'Compare base ↔ yours', value: 'base' },
    { label: 'Accept yours', value: 'acceptOurs' },
    { label: 'Accept theirs', value: 'acceptTheirs' },
    { label: 'Mark as resolved', value: 'markResolved' },
  ], rel(path));
  if (!a) return;
  if (a === 'open') return hooks.openFile(path);
  if (a === 'merge3') return hooks.runCommandBase('git.merge3');
  if (a === 'compare' || a === 'base') {
    const v = await invoke('vcs_conflict_versions', { path });
    const info = { path, info: hooks.langInfoFor(path) };
    return a === 'compare' ? hooks.compareTexts(v.ours ?? '', v.theirs ?? '', 'Yours', 'Theirs', info) : hooks.compareTexts(v.base ?? '', v.ours ?? '', 'Base', 'Yours', info);
  }
  run(a, { path });
}

async function operation(op) {
  const st = await invoke('vcs_state').catch(() => null);
  if (!st?.operation) return toast('No merge, rebase, cherry-pick or revert is in progress.');
  if (op === 'abort' && !(await sure(`Abort the ${st.operation}? Its changes are discarded.`, 'Abort'))) return;
  run(op, {}, op === 'abort');
}

async function amend() {
  const message = await prompt('Amend last commit — new message (empty keeps it)', '');
  if (message !== null) run('amend', { message: message || null });
}

async function toggleBlame() {
  const doc = activeFile();
  if (!doc) return;
  if (doc.blame) {
    doc.blame = null;
    E.refreshDocBlame(doc);
  } else {
    doc.forceBlame = true;
    const lines = await invoke('vcs_blame', { path: doc.path, text: doc.dirty ? doc.text() : null }).catch((e) => (toast(String(e), true), null));
    if (!lines) return;
    doc.blame = lines.map((b) => ({ ...b, uncommitted: ZERO.test(b.hash) }));
    E.refreshDocBlame(doc);
    const authors = new Map();
    for (const b of doc.blame) authors.set(b.author, (authors.get(b.author) || 0) + 1);
    toast(`Annotated: ${[...authors].sort((a, b) => b[1] - a[1]).slice(0, 3).map(([a, n]) => `${a} (${n})`).join(', ')}`);
  }
}

export function vcsCommands() {
  return {
    'git.fileHistory': fileHistory,
    'git.log': log,
    'git.lineHistory': lineHistory,
    'git.branches': branches,
    'git.newBranch': newBranch,
    'git.stash': stash,
    'git.stashes': stashes,
    'git.cherryPick': cherryPick,
    'git.conflicts': conflicts,
    'git.abort': () => operation('abort'),
    'git.continue': () => operation('continue'),
    'git.amend': amend,
    'git.annotate': toggleBlame,
    'git.operations': async () => {
      const ops = [['git.branches', 'Branches…'], ['git.newBranch', 'New Branch…'], ['git.fileHistory', 'Show History for Current File'], ['git.lineHistory', 'Show Commit for Current Line'], ['git.annotate', 'Annotate with Git Blame'], ['git.log', 'Log…'], ['git.stash', 'Stash Changes…'], ['git.stashes', 'Unstash / Stashes…'], ['git.cherryPick', 'Cherry-Pick…'], ['git.amend', 'Amend Last Commit…'], ['git.conflicts', 'Resolve Conflicts…'], ['git.continue', 'Continue Merge/Rebase/Cherry-Pick'], ['git.abort', 'Abort Merge/Rebase/Cherry-Pick']];
      const id = await quickPick(ops.map(([value, label]) => ({ label, value })), 'VCS Operations');
      if (id) hooks.runCommandBase(id);
    },
  };
}

export function setupVcs() {
  const prevOpen = hooks.onDocOpen;
  hooks.onDocOpen = (doc) => {
    prevOpen?.(doc);
    setTimeout(() => loadBlame(doc), 300);
  };
  const prevSaved = hooks.onSaved;
  hooks.onSaved = (doc) => {
    const r = prevSaved?.(doc);
    if (doc?.blame) loadBlame(doc);
    return r;
  };
}
