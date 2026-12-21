// This file is the front end for the code hosting integration. It talks to the backend through the `forge_call` command and shows pull requests, issues, checks and workflow runs in the editor. It can sign in, create a pull request, copy links, and clone a repository.
//
//
// - `call(action, args)`: sends one forge action to the backend.
// - `info` and `signIn`: show the account state and start sign-in.
// - `md`: renders the Markdown text of a comment.
// - `commentsView`: shows the comments of a pull request or issue.
// - `showPull`, `pulls`, `createPull`: list, show and create pull requests.
// - `showIssue` and `issues`: list and show issues.
// - `checks` and `runs`: show status checks and workflow runs.
// - `copyLink`, `snippet`, `clone`: copy a link or a code snippet, and clone a repository.
// - `forgeCommands`: the command list for these views.

import { state, hooks, invoke, toast, el, activeTab, quickPick, prompt, confirmDialog, dialog } from './core.js';

const call = (action, args = {}) => invoke('forge_call', { action, args });
const ICONS = { open: '○', merged: '⇄', closed: '●' };
const CHECK = { success: '✓', passed: '✓', failure: '✗', failed: '✗', error: '✗', pending: '…', running: '…', in_progress: '…', queued: '…', skipped: '–', cancelled: '–', canceled: '–', neutral: '–', successful: '✓' };

function fail(e) {
  toast(String(e), true, 9000);
  return null;
}

function openUrl(url) {
  if (url) invoke('open_window', { url }).catch(fail);
}

async function info() {
  return invoke('forge_info').catch(fail);
}

async function signIn() {
  const i = await invoke('forge_info').catch(() => null);
  const host = (await prompt('Hosting service host', i?.remote.host || 'github.com')) || '';
  if (!host) return;
  const kind = await quickPick([{ label: 'GitHub / GitHub Enterprise', value: 'github' }, { label: 'GitLab', value: 'gitlab' }, { label: 'Gitea / Forgejo / Codeberg', value: 'gitea' }, { label: 'Bitbucket (user:app-password or access token)', value: 'bitbucket' }], 'Hosting type');
  if (!kind) return;
  const input = el('input', { type: 'password', autocomplete: 'off', spellcheck: 'false', placeholder: 'personal access token (empty signs out)' });
  if ((await dialog(`Token for ${host} — stored in the system keychain`, input, ['Save', 'Cancel'])) !== 'Save') return;
  invoke('forge_sign_in', { host, kind, token: input.value }).then(() => toast(input.value ? `Signed in to ${host}.` : `Signed out of ${host}.`), fail);
}

function md(text) {
  const d = el('div', { class: 'forge-md' });
  invoke('markdown_html', { text: text || '' }).then((h) => {
    d.innerHTML = h;
    for (const a of d.querySelectorAll('a')) if (!/^https?:/i.test(a.getAttribute('href') || '')) a.removeAttribute('href');
  });
  return d;
}

function commentsView(list) {
  return list.map((c) => el('div', { style: 'border-top:1px solid var(--border,#333);padding:6px 0' }, el('div', { class: 'small muted' }, `${c.author} · ${new Date(c.created).toLocaleString()}`), md(c.body)));
}

async function showPull(n) {
  const r = await call('pull', { number: n }).catch(fail);
  if (!r) return;
  const p = r.pull;
  hooks.openPage(`pr:${n}`, `#${n} ${p.title}`.slice(0, 40), '⇄', (dom) => {
    const comment = el('textarea', { rows: 3, style: 'width:100%', placeholder: 'Leave a comment' });
    const act = async (fn, ok) => {
      const res = await fn().catch(fail);
      if (res) (toast(ok), showPull(n));
    };
    dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:10px' },
      el('h3', {}, `${ICONS[p.state] || ''} ${p.title} #${p.number}`),
      el('div', { class: 'small muted' }, `${p.author} wants to merge ${p.source} → ${p.target} · ${p.state}${p.draft ? ' · draft' : ''}`),
      el('div', { class: 'row', style: 'gap:6px;margin:8px 0' },
        el('button', { onclick: () => act(() => call('checkout', { number: n }), 'Checked out.') }, 'Check out'),
        p.state === 'open' ? el('button', { onclick: () => act(() => call('approve', { number: n }), 'Approved.') }, 'Approve') : null,
        p.state === 'open' ? el('button', { onclick: async () => {
          const method = await quickPick([{ label: 'Merge commit', value: 'merge' }, { label: 'Squash and merge', value: 'squash' }, { label: 'Rebase and merge', value: 'rebase' }], 'Merge');
          if (method && (await confirmDialog(`Merge #${n} into ${p.target}?`, ['Merge', 'Cancel'])) === 'Merge') act(() => call('merge', { number: n, method }), 'Merged.');
        } }, 'Merge…') : null,
        el('button', { onclick: () => openUrl(p.url) }, 'Open on the web')),
      md(p.body),
      el('h4', {}, `Files (${r.files.length})`),
      ...r.files.map((f) => el('div', { class: 'mono small', style: 'cursor:pointer', onclick: () => hooks.openFile(`${state.root}/${f.path}`) }, `+${f.additions} −${f.deletions}  ${f.path}`)),
      el('h4', {}, `Conversation (${r.comments.length})`),
      ...commentsView(r.comments),
      comment,
      el('button', { onclick: () => comment.value.trim() && act(() => call('comment', { number: n, pull: true, body: comment.value }), 'Comment posted.') }, 'Comment')));
  });
}

async function pulls(state = 'open') {
  const list = await call('pulls', { state }).catch(fail);
  if (!list) return;
  const pick = await quickPick([
    ...list.map((p) => ({ label: `${ICONS[p.state] || ''} #${p.number} ${p.title}`, detail: `${p.author} · ${p.source} → ${p.target}${p.draft ? ' · draft' : ''}`, value: p.number })),
    { label: state === 'open' ? 'Show closed / merged…' : 'Show open…', value: '__toggle' },
    { label: '＋ Create pull request…', value: '__new' },
  ], `Pull requests (${list.length})`);
  if (pick === '__toggle') return pulls(state === 'open' ? 'all' : 'open');
  if (pick === '__new') return createPull();
  if (pick) showPull(pick);
}

async function createPull() {
  const i = await info();
  if (!i) return;
  const title = await prompt(`Pull request title (${i.branch} → default branch)`, i.branch.replace(/[-_/]/g, ' '));
  if (!title) return;
  const body = el('textarea', { rows: 8, style: 'width:100%' });
  const draft = el('input', { type: 'checkbox' });
  const r = await dialog('Description', el('div', {}, body, el('label', { class: 'small' }, draft, ' Draft')), ['Create', 'Cancel']);
  if (r !== 'Create') return;
  toast('Pushing the branch and creating the pull request…');
  const p = await call('create_pull', { title, body: body.value, draft: draft.checked }).catch(fail);
  if (p) (toast(`Created #${p.number}.`), showPull(p.number));
}

async function showIssue(n) {
  const r = await call('issue', { number: n }).catch(fail);
  if (!r) return;
  const i = r.issue;
  hooks.openPage(`issue:${n}`, `#${n} ${i.title}`.slice(0, 40), '◎', (dom) => {
    const comment = el('textarea', { rows: 3, style: 'width:100%', placeholder: 'Leave a comment' });
    dom.replaceChildren(el('div', { class: 'scroll', style: 'padding:10px' },
      el('h3', {}, `${ICONS[i.state] || ''} ${i.title} #${i.number}`),
      el('div', { class: 'small muted' }, `${i.author} · ${i.state}${i.labels.length ? ' · ' + i.labels.join(', ') : ''}`),
      el('div', { class: 'row', style: 'gap:6px;margin:8px 0' },
        el('button', { onclick: () => call('issue_state', { number: n, open: i.state !== 'open' }).then(() => showIssue(n), fail) }, i.state === 'open' ? 'Close' : 'Reopen'),
        el('button', { onclick: () => openUrl(i.url) }, 'Open on the web')),
      md(i.body),
      ...commentsView(r.comments),
      comment,
      el('button', { onclick: () => comment.value.trim() && call('comment', { number: n, body: comment.value }).then(() => showIssue(n), fail) }, 'Comment')));
  });
}

async function issues() {
  const list = await call('issues', { state: 'open' }).catch(fail);
  if (!list) return;
  const pick = await quickPick([
    ...list.map((i) => ({ label: `#${i.number} ${i.title}`, detail: `${i.author}${i.labels.length ? ' · ' + i.labels.join(', ') : ''} · ${i.comments} comments`, value: i.number })),
    { label: '＋ New issue…', value: '__new' },
  ], `Issues (${list.length})`);
  if (pick === '__new') {
    const title = await prompt('Issue title', '');
    if (!title) return;
    const body = el('textarea', { rows: 8, style: 'width:100%' });
    if ((await dialog('Description', body, ['Create', 'Cancel'])) !== 'Create') return;
    const created = await call('create_issue', { title, body: body.value }).catch(fail);
    if (created) showIssue(created.number);
  } else if (pick) showIssue(pick);
}

async function checks() {
  const list = await call('checks').catch(fail);
  if (!list) return;
  if (!list.length) return toast('No CI checks reported for the current commit.');
  const pick = await quickPick(list.map((c) => ({ label: `${CHECK[c.status] || '?'} ${c.name}`, detail: c.status, value: c })), 'CI checks for HEAD');
  if (pick?.url) openUrl(pick.url);
}

async function runs() {
  const list = await call('runs').catch(fail);
  if (!list) return;
  if (!list.length) return toast('No pipeline runs for this branch.');
  const pick = await quickPick(list.map((r) => ({ label: `${CHECK[r.status] || '?'} ${r.name}`, detail: `${r.branch} · ${r.status}`, value: r })), 'Pipelines / workflow runs');
  if (!pick) return;
  const a = await quickPick([{ label: 'Open on the web', value: 'open' }, { label: 'Re-run failed jobs', value: 'rerun' }], pick.name);
  if (a === 'open') openUrl(pick.url);
  if (a === 'rerun') call('rerun', { id: pick.id }).then(() => toast('Re-run requested.'), fail);
}

async function copyLink(open) {
  const t = activeTab();
  if (!t?.doc?.path || !t.view) return toast('Open a file first.');
  const sel = t.view.state.selection.main;
  const line = t.view.state.doc.lineAt(sel.from).number;
  const end = t.view.state.doc.lineAt(sel.to).number;
  const url = await call('link', { path: t.doc.path, line, end }).catch(fail);
  if (!url) return;
  if (open) openUrl(url);
  else navigator.clipboard?.writeText(url).then(() => toast('Link copied.'));
}

async function snippet() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  const sel = t.view.state.selection.main;
  const content = sel.empty ? t.view.state.doc.toString() : t.view.state.sliceDoc(sel.from, sel.to);
  const vis = await quickPick([{ label: 'Secret / private', value: false }, { label: 'Public', value: true }], 'Create gist / snippet');
  if (vis === null || vis === undefined) return;
  const url = await call('snippet', { filename: (t.doc.path || 'snippet.txt').split(/[\\/]/).pop(), content, description: '', public: vis }).catch(fail);
  if (url) navigator.clipboard?.writeText(url).then(() => toast(`Snippet created; link copied: ${url}`));
}

async function clone() {
  const url = await prompt('Repository URL (https://… or git@host:owner/repo.git)', '');
  if (!url) return;
  const parent = await invoke('pick_folder');
  if (!parent) return;
  const r = await invoke('git_clone', { url, parent }).catch(fail);
  if (!r) return;
  hooks.showPanel?.('output');
  toast(`Cloning into ${r[1]}…`);
}

export function forgeCommands() {
  return {
    'forge.signIn': signIn,
    'forge.pulls': () => pulls('open'),
    'forge.createPull': createPull,
    'forge.issues': issues,
    'forge.checks': checks,
    'forge.runs': runs,
    'forge.copyLink': () => copyLink(false),
    'forge.openOnWeb': () => copyLink(true),
    'forge.snippet': snippet,
    'git.clone': clone,
  };
}

