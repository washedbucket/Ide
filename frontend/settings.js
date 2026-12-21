// This file builds the settings page. It groups the settings into sections, shows a short help text for some of them, offers a fixed list of choices for enumerated values, and saves each change as it is made.
//
//
// - `ENUMS`: the allowed values for settings that have a fixed list.
// - `SECTIONS`: the groups shown on the page.
// - `HELP`: the help text for individual settings.
// - `humanize(k)`: turns a setting key into a readable label.
// - `flatten(prefix, v, out)` and `setPath`: convert nested settings to dotted keys and back.
// - `persist(key, value)`: saves one setting.
// - `control(key, value, def, save)`: builds the input for one setting.
// - `openSettings(focus)`: opens the page, optionally at one setting.
// - `settingsCommands`: the command that opens the page.

import { state, hooks, invoke, toast, el, settings } from './core.js';
import { tr } from './i18n.js';

const ENUMS = {
  keymap: ['cascade-ide', 'vscode', 'jetbrains'],
  ui_language: ['auto', 'en', 'tr'],
  'editor.key_mode': ['default', 'vim', 'emacs'],
  'editor.cursor_style': ['line', 'block', 'underline'],
  'editor.render_whitespace': ['none', 'selection', 'boundary', 'all'],
};

const SECTIONS = [
  ['General', ['theme', 'ui_language', 'keymap', 'font_size', 'ui_scale', 'index_project', 'auto_tools', 'cross_target', 'python_interpreter']],
  ['Editor', ['editor']],
  ['Layout', ['layout', 'toolbar', 'context_menu', 'mouse_bindings']],
  ['Language servers', ['lsp']],
  ['Terminal', ['terminal']],
  ['Security', ['security', 'allow_user_scripts']],
  ['Inspections', ['disabled_inspections', 'architecture_rules']],
  ['Files', ['exclude', 'languages']],
  ['Tasks & templates', ['tasks', 'structural_templates']],
];

const HELP = {
  font_size: 'Editor font size in pixels',
  ui_scale: 'Zoom factor for the whole window',
  index_project: 'Index all project files for search, navigation and completion',
  auto_tools: 'Detect project tools (npm, cargo, pytest…) automatically',
  'editor.format_on_save': 'Run the formatter whenever a file is saved',
  'editor.inlay_hints': 'Show parameter names and inferred types inline',
  'editor.usage_counts': 'Show "N usages" above declarations',
  'editor.semantic_highlighting': 'Color parameters, fields and constants by meaning',
  'editor.sticky_scroll': 'Keep the enclosing function header visible while scrolling',
  'lsp.enabled': 'Use installed language servers for completion, errors and navigation',
  'lsp.project_local': 'Also run language servers from the project (node_modules). Only enable for trusted projects',
  'security.strict_sandbox': 'Run tasks and programs with restricted file and network access',
  allow_user_scripts: 'Run user.js from the configuration folder at startup',
};

function humanize(k) {
  const s = k.replace(/_/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function flatten(prefix, v, out) {
  if (v && typeof v === 'object' && !Array.isArray(v) && Object.keys(v).length && !['languages', 'mouse_bindings', 'servers'].includes(prefix.split('.').pop())) {
    for (const [k, x] of Object.entries(v)) flatten(prefix ? `${prefix}.${k}` : k, x, out);
  } else out.push([prefix, v]);
  return out;
}

async function persist(key, value) {
  const ok = await invoke('settings_set', { key, value }).then(() => true, (e) => (toast(String(e), true), false));
  await hooks.loadConfig?.();
  return ok;
}

function setPath(obj, key, value) {
  const parts = key.split('.');
  const last = parts.pop();
  const target = parts.reduce((a, k) => (a[k] && typeof a[k] === 'object' ? a[k] : (a[k] = {})), obj);
  target[last] = value;
}

function control(key, value, def, save) {
  const themes = (state.config?.config?.themes || []).map((t) => t.name);
  const enumList = key === 'theme' ? themes : ENUMS[key];
  if (enumList) {
    const s = el('select', { onchange: () => save(key, s.value) }, ...enumList.map((o) => el('option', { value: o, selected: o === value }, o)));
    return s;
  }
  if (typeof def === 'boolean' || typeof value === 'boolean') {
    const c = el('input', { type: 'checkbox', checked: !!value, onchange: () => save(key, c.checked) });
    return c;
  }
  if (typeof def === 'number' || typeof value === 'number') {
    const n = el('input', { type: 'number', value: value ?? '', step: Number.isInteger(def) ? 1 : 0.1, style: 'width:120px', onchange: () => n.value !== '' && save(key, Number(n.value)) });
    return n;
  }
  if (typeof def === 'string' || typeof value === 'string' || (value == null && def == null)) {
    const t = el('input', { value: value ?? '', placeholder: def == null ? 'automatic' : String(def), onchange: () => save(key, t.value === '' && def == null ? null : t.value) });
    return t;
  }
  const area = el('textarea', { rows: Math.min(10, JSON.stringify(value, null, 2).split('\n').length + 1), class: 'mono small', spellcheck: 'false' }, JSON.stringify(value, null, 2));
  const status = el('span', { class: 'small muted' });
  area.onchange = () => {
    try {
      save(key, JSON.parse(area.value));
      status.textContent = '';
    } catch (e) {
      status.textContent = `Invalid JSON: ${e.message}`;
    }
  };
  return el('div', { style: 'width:100%' }, area, status);
}

export async function openSettings(focus = '') {
  const [cur, defs] = await Promise.all([invoke('settings_get', { key: '' }).catch(() => settings()), invoke('settings_defaults').catch(() => ({}))]);
  const effective = cur && Object.keys(cur).length ? cur : settings();
  hooks.openPage('settings-ui', tr('Settings'), '⚙', (dom) => {
    const search = el('input', { placeholder: tr('Search settings'), value: focus, style: 'max-width:420px' });
    const nav = el('div', { style: 'width:190px;flex:none;border-right:1px solid var(--border,#333);padding:8px 0;overflow:auto' });
    const body = el('div', { class: 'scroll', style: 'flex:1;overflow:auto;padding:10px 18px' });
    const save = async (key, value) => {
      if (await persist(key, value)) setPath(effective, key, value);
      render();
    };
    const render = () => {
      const q = search.value.trim().toLowerCase();
      const sections = [];
      const seen = new Set();
      for (const [title, keys] of SECTIONS) {
        const rows = [];
        for (const top of keys) {
          seen.add(top);
          for (const [key, value] of flatten(top, effective[top], [])) {
            const def = key.split('.').reduce((a, k) => (a == null ? undefined : a[k]), defs);
            const label = humanize(key.split('.').pop());
            const help = HELP[key] || '';
            if (q && !`${key} ${label} ${tr(label)} ${help} ${tr(help)}`.toLowerCase().includes(q)) continue;
            const changed = JSON.stringify(value) !== JSON.stringify(def) && def !== undefined;
            rows.push(el('div', { class: 'setting-row', style: 'display:grid;grid-template-columns:minmax(220px,1fr) minmax(220px,1.2fr) auto;gap:12px;align-items:center;padding:8px 0;border-bottom:1px solid var(--border,#2a2a2a)' },
              el('div', {}, el('div', { style: `font-weight:${changed ? 600 : 400}` }, `${changed ? '● ' : ''}${tr(label)}`), el('div', { class: 'small muted' }, `${key}${help ? ' — ' + tr(help) : ''}`)),
              control(key, value, def, save),
              changed ? el('button', { class: 'small', title: tr('Reset to default'), onclick: () => save(key, def) }, '↺') : el('span')));
          }
        }
        if (rows.length) sections.push([title, rows]);
      }
      const other = Object.keys(effective).filter((k) => !seen.has(k));
      if (other.length && !q) sections.push(['Other', other.flatMap((top) => flatten(top, effective[top], []).map(([key, value]) => el('div', { style: 'display:grid;grid-template-columns:minmax(220px,1fr) minmax(220px,1.2fr);gap:12px;padding:8px 0' }, el('div', {}, humanize(key)), control(key, value, undefined, save))))]);
      nav.replaceChildren(...sections.map(([t]) => el('div', { class: 'item', style: 'padding:5px 14px;cursor:pointer', onclick: () => body.querySelector(`[data-sec="${t}"]`)?.scrollIntoView({ block: 'start' }) }, tr(t))));
      body.replaceChildren(...sections.flatMap(([t, rows]) => [el('h3', { 'data-sec': t, style: 'margin:16px 0 4px' }, tr(t)), ...rows]), sections.length ? '' : el('div', { class: 'muted' }, tr('No settings match.')));
    };
    search.oninput = render;
    const top = el('div', { class: 'row', style: 'gap:8px;padding:8px 12px;border-bottom:1px solid var(--border,#333);align-items:center' }, search,
      el('span', { style: 'flex:1' }),
      el('button', { onclick: () => hooks.runCommandBase('keymap.select') }, tr('Keymap…')),
      el('button', { onclick: () => hooks.runCommandBase('settings.openJson') }, tr('Open settings.json')),
      el('button', { onclick: () => hooks.runCommandBase('settings.projectSettings') }, tr('Project settings')));
    dom.replaceChildren(el('div', { style: 'display:flex;flex-direction:column;height:100%' }, top, el('div', { style: 'display:flex;flex:1;min-height:0' }, nav, body)));
    render();
    search.focus();
  });
}

export function settingsCommands() {
  return { 'settings.ui': () => openSettings() };
}
