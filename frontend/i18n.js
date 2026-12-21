// This file translates the user interface. It loads a language dictionary, translates strings with `tr`, and walks the page to replace text and attributes that have a translation. The original text is kept so the page can be translated again when the language changes.
//
//
// - `dict` and `current`: the loaded dictionary and the active language.
// - `tr(s)`: returns the translation of a string, or the string itself.
// - `wanted()`: reads the language the user chose.
// - `loadLanguage(lang)`: loads the dictionary for a language.
// - `translateDom(root)`: translates the text nodes and attributes under an element.
// - `applyLanguage`: loads the chosen language and translates the page.
// - `setupI18n`: starts the listeners.

import { state, hooks, settings } from './core.js';

let dict = {};
let current = 'en';

export function tr(s) {
  return dict[s] || s;
}

function wanted() {
  const v = settings()?.ui_language || 'auto';
  if (v !== 'auto') return v;
  return (navigator.language || 'en').toLowerCase().startsWith('tr') ? 'tr' : 'en';
}

export async function loadLanguage(lang) {
  if (lang === current) return;
  current = lang;
  dict = {};
  if (lang !== 'en') {
    try {
      dict = await (await fetch(`i18n/${lang}.json`)).json();
    } catch {
      dict = {};
    }
  }
}

const original = new WeakMap();
const attrs = new WeakMap();

export function translateDom(root = document.body) {
  if (!root) return;
  for (const n of root.querySelectorAll('[title],[placeholder],[aria-label]')) {
    for (const a of ['title', 'placeholder', 'aria-label']) {
      if (!n.hasAttribute(a)) continue;
      const saved = attrs.get(n) || {};
      const cur = n.getAttribute(a);
      if (saved[a] === undefined || (cur !== saved[a] && cur !== tr(saved[a]))) saved[a] = cur;
      attrs.set(n, saved);
      n.setAttribute(a, tr(saved[a]));
    }
  }
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, { acceptNode: (t) => (t.parentElement?.closest('.cm-editor, .xterm, pre, code, textarea, .page') ? NodeFilter.FILTER_REJECT : t.nodeValue.trim().length > 1 ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT) });
  const nodes = [];
  while (walker.nextNode()) nodes.push(walker.currentNode);
  for (const t of nodes) {
    const o = original.get(t) ?? t.nodeValue;
    original.set(t, o);
    const key = o.trim();
    if (dict[key] || current === 'en') t.nodeValue = o.replace(key, tr(key));
  }
}

export async function applyLanguage() {
  await loadLanguage(wanted());
  if (state.config?.commands) state.commands = state.config.commands.map(([id, title]) => ({ id, title: tr(title), english: title }));
  document.documentElement.lang = current;
  translateDom();
}

export function setupI18n() {
  const prev = hooks.onConfig;
  hooks.onConfig = () => {
    prev?.();
    applyLanguage();
  };
  applyLanguage();
}
