// This file lists the HTTP endpoints that the project defines, so the user can see them in one place and open the handler for one. It knows the default development ports for common frameworks, which lets it build a URL for an endpoint.
//
//
// - `PORTS`: default ports for frameworks such as Spring, FastAPI, Flask, Django and Express.
// - `openRequest(e)`: opens the handler for the endpoint that was clicked.
// - `openEndpoints()`: builds and shows the endpoint list.
// - `endpointCommands()`: the commands that open the list.

import { state, hooks, invoke, toast, el, rel } from './core.js';
import { tr } from './i18n.js';

const PORTS = { Spring: 8080, FastAPI: 8000, Flask: 5000, Django: 8000, Express: 3000, NestJS: 3000, 'Next.js': 3000, Gin: 8080, Echo: 1323, chi: 8080, Fiber: 3000, 'net/http': 8080, Go: 8080, Laravel: 8000 };

async function openRequest(e) {
  const method = ['ANY', 'WS'].includes(e.method) ? 'GET' : e.method;
  const path = e.path.replace(/\{(\w+)[^}]*\}|<(?:\w+:)?(\w+)>|:(\w+)/g, (_, a, b, c) => `{{${a || b || c}}}`);
  const body = ['POST', 'PUT', 'PATCH'].includes(method) ? '\nContent-Type: application/json\n\n{\n}\n' : '\n';
  const text = `### ${e.framework} · ${e.handler || e.path}\n${method} http://localhost:${PORTS[e.framework] || 8080}${path}${body}`;
  const p = await invoke('scratch_new', { ext: 'http', text }).catch((err) => (toast(String(err), true), null));
  if (p) hooks.openFile(p, 2, 1, 0);
}

export async function openEndpoints() {
  if (!state.root) return toast(tr('Open a folder first.'));
  const list = await invoke('endpoints_list').catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast(tr('No HTTP endpoints found (Spring, FastAPI, Flask, Django, Express, NestJS, Next.js, Go, Laravel).'));
  hooks.openPage('endpoints', tr('Endpoints'), '⇄', (dom) => {
    const filter = el('input', { placeholder: tr('Filter by path, method, handler or framework'), style: 'max-width:420px' });
    const frameworks = [...new Set(list.map((e) => e.framework))];
    const pick = el('select', {}, el('option', { value: '' }, tr('All frameworks')), ...frameworks.map((f) => el('option', { value: f }, f)));
    const body = el('div', { class: 'scroll', style: 'flex:1;overflow:auto;padding:8px 16px' });
    const render = () => {
      const q = filter.value.trim().toLowerCase();
      const rows = list.filter((e) => (!pick.value || e.framework === pick.value) && (!q || `${e.method} ${e.path} ${e.handler} ${e.framework}`.toLowerCase().includes(q)));
      body.replaceChildren(
        el('div', { class: 'small muted', style: 'margin-bottom:6px' }, `${rows.length} / ${list.length}`),
        el('table', { class: 'db-grid small', style: 'width:100%' },
          el('tr', {}, ...['Method', 'Path', 'Framework', 'Handler', ''].map((h) => el('th', { style: 'text-align:left' }, h ? tr(h) : ''))),
          ...rows.slice(0, 3000).map((e) => el('tr', {},
            el('td', { class: 'mono' }, e.method),
            el('td', { class: 'mono' }, e.path),
            el('td', {}, e.framework),
            el('td', {}, el('a', { href: '#', onclick: (ev) => (ev.preventDefault(), hooks.openFile(e.file, e.line, 1, 0)) }, `${e.handler || '?'} · ${rel(e.file)}:${e.line}`)),
            el('td', {}, el('button', { class: 'small', title: tr('Open as an HTTP request'), onclick: () => openRequest(e) }, '▶ HTTP'))))),
      );
    };
    filter.oninput = render;
    pick.onchange = render;
    dom.replaceChildren(el('div', { style: 'display:flex;flex-direction:column;height:100%' },
      el('div', { class: 'row', style: 'gap:8px;padding:8px 12px;border-bottom:1px solid var(--border,#333);align-items:center' }, filter, pick, el('span', { style: 'flex:1' }), el('button', { onclick: () => openEndpoints() }, '↻')),
      body));
    render();
  });
}

export function endpointCommands() {
  return { 'endpoints.show': openEndpoints };
}
