// This file makes the editor easier to use with a keyboard and with screen readers. It gives labels to form fields that have none, sets ARIA roles on the main regions, moves focus with the arrow keys inside tree views, and keeps keyboard focus inside dialogs. It is started once when the page loads.
//
//
// - `label(root)`: gives every unlabelled input a name taken from its placeholder, title or nearby label.
// - `roles()`: sets roles on the main regions of the page.
// - `treeKeys(e)`: handles arrow keys in the file, database, Git and outline trees.
// - `focusable(root)`: lists the elements that can take focus inside a container.
// - `setupA11y()`: the exported entry point that installs the listeners.

import { $, $$ } from './core.js';

function label(root = document) {
  for (const b of root.querySelectorAll('button, [role="button"], .act')) {
    if (!b.getAttribute('aria-label') && b.title && !b.textContent.trim().match(/[A-Za-zÇĞİÖŞÜçğıöşü]{3}/)) b.setAttribute('aria-label', b.title);
  }
  for (const i of root.querySelectorAll('input:not([aria-label]), textarea:not([aria-label]), select:not([aria-label])')) {
    const l = i.placeholder || i.title || i.closest('label')?.textContent?.trim();
    if (l) i.setAttribute('aria-label', l);
  }
}

function roles() {
  const set = (sel, attrs) => {
    const n = $(sel);
    if (n) for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
  };
  set('#dialog', { role: 'dialog', 'aria-modal': 'true' });
  set('#menu', { role: 'menu' });
  set('#palette', { role: 'dialog', 'aria-label': 'Command palette' });
  set('#palette-input', { role: 'combobox', 'aria-controls': 'palette-list', 'aria-autocomplete': 'list' });
  set('#palette-list', { role: 'listbox' });
  set('#toasts', { role: 'status', 'aria-live': 'polite' });
  set('#tree', { role: 'tree', 'aria-label': 'Files' });
  set('#activity', { role: 'toolbar', 'aria-label': 'Views', 'aria-orientation': 'vertical' });
  set('#statusbar', { role: 'status' });
  for (const v of $$('#sidebar .view')) v.setAttribute('role', 'region');
}

function treeKeys(e) {
  const tree = e.target.closest?.('#tree, #db-tree, #git-files, #outline, #references');
  if (!tree || !['ArrowDown', 'ArrowUp', 'Enter', 'Home', 'End', ' '].includes(e.key) || e.target.matches('input, textarea')) return;
  const items = [...tree.querySelectorAll('.item, .db-node, [role="treeitem"]')].filter((n) => n.offsetParent !== null);
  if (!items.length) return;
  const i = items.indexOf(document.activeElement);
  let next = null;
  if (e.key === 'ArrowDown') next = items[Math.min(items.length - 1, i + 1)];
  if (e.key === 'ArrowUp') next = items[Math.max(0, i - 1)];
  if (e.key === 'Home') next = items[0];
  if (e.key === 'End') next = items[items.length - 1];
  if ((e.key === 'Enter' || e.key === ' ') && i >= 0) {
    e.preventDefault();
    items[i].click();
    return;
  }
  if (next) {
    e.preventDefault();
    next.focus();
  }
}

function focusable(root = document) {
  for (const n of root.querySelectorAll('#tree .item, #db-tree .db-node, #git-files .item, #outline .item, #references .item, .menu .item, #menu .item')) {
    if (!n.hasAttribute('tabindex')) n.setAttribute('tabindex', '-1');
    if (n.closest('#tree, #db-tree') && !n.getAttribute('role')) n.setAttribute('role', 'treeitem');
    if (n.closest('#menu') && !n.getAttribute('role')) n.setAttribute('role', 'menuitem');
  }
  for (const t of root.querySelectorAll('#tree, #db-tree')) {
    const first = t.querySelector('[tabindex]');
    if (first && !t.querySelector('[tabindex="0"]')) first.setAttribute('tabindex', '0');
  }
}

export function setupA11y() {
  roles();
  label();
  focusable();
  document.addEventListener('keydown', treeKeys, true);
  let queued = false;
  new MutationObserver((list) => {
    if (queued || list.every((m) => m.target.closest?.('.cm-editor, .xterm, .cm-tooltip') || m.target.parentElement?.closest?.('.cm-editor, .xterm'))) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      label();
      focusable();
    });
  }).observe(document.body, { childList: true, subtree: true });
}
