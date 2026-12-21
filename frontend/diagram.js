// This file draws diagrams as SVG. It lays nodes out in layers and draws the edges between them, and it provides commands that build a diagram from the project: dependency graph, class diagram, call diagram, type diagram, and a check of architecture rules.
//
//
// - `svg`: creates SVG elements.
// - `layers(nodes, edges)`: assigns nodes to layers and positions them.
// - `renderGraph`: draws a laid-out graph into a host element, with click and class hooks.
// - `dependencyGraph`, `classDiagram`, `callDiagram`, `typeDiagram`: build each kind of diagram from the project data.
// - `architectureRules`: shows the results of the architecture rule checks.
// - `diagramCommands`: the commands that open these diagrams.

import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, basename } from './core.js';
import * as E from './editor.js';

const SVGNS = 'http://www.w3.org/2000/svg';
function svg(tag, attrs = {}, ...kids) {
  const n = document.createElementNS(SVGNS, tag);
  for (const [k, v] of Object.entries(attrs)) if (v != null) n.setAttribute(k, v);
  for (const k of kids) if (k != null) n.append(typeof k === 'string' ? document.createTextNode(k) : k);
  return n;
}

function layers(nodes, edges) {
  const ids = nodes.map((n) => n.id);
  const out = new Map(ids.map((i) => [i, []]));
  for (const e of edges) if (out.has(e.from) && out.has(e.to) && e.from !== e.to) out.get(e.from).push(e.to);
  const state = new Map();
  const back = new Set();
  const visit = (v) => {
    const stack = [[v, 0]];
    state.set(v, 1);
    while (stack.length) {
      const top = stack[stack.length - 1];
      const kids = out.get(top[0]);
      if (top[1] < kids.length) {
        const w = kids[top[1]++];
        if (state.get(w) === 1) back.add(top[0] + '\u0000' + w);
        else if (!state.get(w)) {
          state.set(w, 1);
          stack.push([w, 0]);
        }
      } else {
        state.set(top[0], 2);
        stack.pop();
      }
    }
  };
  for (const v of ids) if (!state.get(v)) visit(v);
  const indeg = new Map(ids.map((i) => [i, 0]));
  const dag = new Map(ids.map((i) => [i, []]));
  for (const [f, ts] of out) for (const t of ts) if (!back.has(f + '\u0000' + t)) dag.get(f).push(t), indeg.set(t, indeg.get(t) + 1);
  const layer = new Map();
  const queue = ids.filter((i) => indeg.get(i) === 0);
  for (const i of queue) layer.set(i, 0);
  while (queue.length) {
    const v = queue.shift();
    for (const w of dag.get(v)) {
      layer.set(w, Math.max(layer.get(w) || 0, layer.get(v) + 1));
      indeg.set(w, indeg.get(w) - 1);
      if (indeg.get(w) === 0) queue.push(w);
    }
  }
  for (const i of ids) if (!layer.has(i)) layer.set(i, 0);
  const rows = [];
  for (const i of ids) (rows[layer.get(i)] ||= []).push(i);
  const pos = new Map();
  rows.forEach((r) => r.forEach((id, k) => pos.set(id, k)));
  const preds = new Map(ids.map((i) => [i, []]));
  const succs = new Map(ids.map((i) => [i, []]));
  for (const [f, ts] of dag) for (const t of ts) preds.get(t).push(f), succs.get(f).push(t);
  for (let iter = 0; iter < 8; iter++) {
    const sweep = iter % 2 === 0 ? rows : [...rows].reverse();
    for (const r of sweep) {
      const nb = iter % 2 === 0 ? preds : succs;
      const bary = new Map(r.map((id) => {
        const ns = nb.get(id);
        return [id, ns.length ? ns.reduce((a, n) => a + pos.get(n), 0) / ns.length : pos.get(id)];
      }));
      r.sort((a, b) => bary.get(a) - bary.get(b));
      r.forEach((id, k) => pos.set(id, k));
    }
  }
  return rows;
}

export function renderGraph(host, { nodes, edges, onClick, boxLines, nodeClass, edgeClass, title }) {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const rows = layers(nodes, edges);
  const size = new Map();
  for (const n of nodes) {
    const lines = boxLines ? boxLines(n) : [n.label];
    const w = Math.min(360, Math.max(80, ...lines.map((l) => l.length * 7 + 20)));
    size.set(n.id, { w, h: 22 + (lines.length - 1) * 15 + (lines.length > 1 ? 6 : 0), lines });
  }
  const gapX = 30;
  const gapY = 70;
  const place = new Map();
  let y = 20;
  let maxW = 0;
  const rowWidths = rows.map((r) => r.reduce((a, id) => a + size.get(id).w + gapX, -gapX));
  const widest = Math.max(0, ...rowWidths);
  rows.forEach((r, ri) => {
    let x = 20 + (widest - rowWidths[ri]) / 2;
    const h = Math.max(...r.map((id) => size.get(id).h));
    for (const id of r) {
      place.set(id, { x, y, ...size.get(id) });
      x += size.get(id).w + gapX;
    }
    maxW = Math.max(maxW, x);
    y += h + gapY;
  });
  const W = Math.max(maxW + 20, 400);
  const H = y;
  const root = svg('svg', { class: 'diagram', viewBox: `0 0 ${W} ${H}`, width: W, height: H });
  root.append(svg('defs', {}, svg('marker', { id: 'arrow', viewBox: '0 0 10 10', refX: 10, refY: 5, markerWidth: 7, markerHeight: 7, orient: 'auto-start-reverse' }, svg('path', { d: 'M 0 0 L 10 5 L 0 10 z', class: 'diagram-arrow' })), svg('marker', { id: 'tri', viewBox: '0 0 10 10', refX: 10, refY: 5, markerWidth: 11, markerHeight: 11, orient: 'auto-start-reverse' }, svg('path', { d: 'M 0 0 L 10 5 L 0 10 z', class: 'diagram-tri' }))));
  const g = svg('g');
  root.append(g);
  for (const e of edges) {
    const a = place.get(e.from);
    const b = place.get(e.to);
    if (!a || !b) continue;
    const x1 = a.x + a.w / 2;
    const y1 = a.y + a.h;
    const x2 = b.x + b.w / 2;
    const y2 = b.y;
    const up = y2 <= y1;
    const d = up ? `M ${x1} ${a.y} C ${x1} ${a.y - 40}, ${x2} ${y2 + b.h + 40}, ${x2} ${b.y + b.h}` : `M ${x1} ${y1} C ${x1} ${y1 + 30}, ${x2} ${y2 - 30}, ${x2} ${y2}`;
    g.append(svg('path', { d, class: `diagram-edge ${edgeClass ? edgeClass(e) : ''}`, 'marker-end': e.kind === 'extends' ? 'url(#tri)' : 'url(#arrow)' }, svg('title', {}, `${e.from} → ${e.to}${e.weight > 1 ? ` (${e.weight})` : ''}`)));
  }
  for (const n of nodes) {
    const p = place.get(n.id);
    const box = svg('g', { class: `diagram-node ${nodeClass ? nodeClass(n) : ''}`, transform: `translate(${p.x},${p.y})` });
    box.append(svg('rect', { width: p.w, height: p.h, rx: 4 }));
    p.lines.forEach((l, i) => {
      if (i === 1) box.append(svg('line', { x1: 0, x2: p.w, y1: 21, y2: 21, class: 'diagram-sep' }));
      box.append(svg('text', { x: i === 0 ? p.w / 2 : 8, y: i === 0 ? 15 : 21 + i * 15, 'text-anchor': i === 0 ? 'middle' : 'start', class: i === 0 ? 'diagram-title' : 'diagram-member' }, l));
    });
    box.append(svg('title', {}, n.title || n.id));
    if (onClick) box.addEventListener('click', () => onClick(n));
    g.append(box);
  }
  let scale = 1;
  let tx = 0;
  let ty = 0;
  const apply = () => g.setAttribute('transform', `translate(${tx},${ty}) scale(${scale})`);
  const wrap = el('div', { class: 'diagram-wrap' });
  wrap.append(root);
  wrap.addEventListener('wheel', (e) => {
    if (!e.ctrlKey && !e.metaKey) return;
    e.preventDefault();
    scale = Math.min(4, Math.max(0.15, scale * (e.deltaY < 0 ? 1.1 : 0.9)));
    apply();
  }, { passive: false });
  let drag = null;
  wrap.addEventListener('mousedown', (e) => {
    if (e.target.closest('.diagram-node')) return;
    drag = { x: e.clientX - tx, y: e.clientY - ty };
  });
  window.addEventListener('mousemove', (e) => drag && ((tx = e.clientX - drag.x), (ty = e.clientY - drag.y), apply()));
  window.addEventListener('mouseup', () => (drag = null));
  const exportSvg = async () => {
    const out = await prompt('Save diagram as SVG', `${state.root || ''}/${(title || 'diagram').replace(/[^\w.-]+/g, '_')}.svg`);
    if (!out) return;
    const style = `<style>.diagram-node rect{fill:#fff;stroke:#555}.diagram-title{font:600 12px sans-serif}.diagram-member{font:11px monospace}.diagram-edge{fill:none;stroke:#777}.cyclic,.violation{stroke:#d33}.diagram-arrow,.diagram-tri{fill:#777}.diagram-sep{stroke:#999}</style>`;
    const text = new XMLSerializer().serializeToString(root).replace(/(<svg[^>]*>)/, `$1${style}`);
    await invoke('write_file', { path: out, text }).then(() => toast(`Saved ${rel(out)}.`), (e) => toast(String(e), true));
  };
  const zoom = (f) => ((scale = Math.min(4, Math.max(0.15, scale * f))), apply());
  host.append(el('div', { class: 'row diagram-tools' }, el('button', { onclick: () => zoom(1.2) }, '＋'), el('button', { onclick: () => zoom(1 / 1.2) }, '－'), el('button', { onclick: () => ((scale = 1), (tx = ty = 0), apply()) }, 'Reset'), el('button', { onclick: exportSvg }, 'Export SVG'), el('span', { class: 'muted small' }, 'Ctrl+wheel to zoom · drag to pan · click a box to open it')), wrap);
}

async function dependencyGraph() {
  if (!state.root) return toast('Open a folder first.');
  const level = await quickPick([{ label: 'Top-level folders', value: 'top' }, { label: 'Folders (packages/modules)', value: 'folder' }, { label: 'Files', value: 'file' }], 'Dependency graph level');
  if (!level) return;
  const g = await invoke('arch_graph', { level, buffers: E.openBuffers() }).catch((e) => (toast(String(e), true), null));
  if (!g) return;
  if (g.nodes.length > 400) {
    const keep = new Set(g.edges.flatMap((e) => [e.from, e.to]));
    g.nodes = g.nodes.filter((n) => keep.has(n.id)).slice(0, 400);
  }
  hooks.openPage(`deps:${level}:${Date.now()}`, `Dependencies (${level})`, '⇶', (dom) => {
    const side = el('div', { class: 'diagram-side scroll' });
    const cyc = g.cycles.length ? g.cycles.map((c, i) => el('div', { class: 'small sev-error' }, `Cycle ${i + 1}: ${c.join(' → ')}`)) : [el('div', { class: 'small git-A' }, 'No circular dependencies.')];
    const vio = g.violations.map((v) => el('div', { class: 'small sev-error' }, `⛔ ${v}`));
    const metrics = [...g.nodes].sort((a, b) => b.fan_in + b.fan_out - (a.fan_in + a.fan_out)).slice(0, 60).map((n) => el('div', { class: 'small mono', style: 'cursor:pointer', onclick: () => hooks.openFile(n.path) }, `${n.label.padEnd(28).slice(0, 28)} in ${String(n.fan_in).padStart(3)} out ${String(n.fan_out).padStart(3)} I=${n.instability.toFixed(2)}`));
    side.append(el('b', {}, 'Cycles'), ...cyc, vio.length ? el('b', {}, 'Rule violations') : null, ...vio, el('b', {}, 'Coupling (fan-in / fan-out / instability)'), ...metrics);
    const main = el('div', { class: 'diagram-main' });
    dom.append(el('div', { class: 'diagram-page' }, main, side));
    const cyclicNodes = new Set(g.cycles.flat());
    renderGraph(main, { nodes: g.nodes.map((n) => ({ ...n, title: `${n.id}\n${n.size} lines · in ${n.fan_in} · out ${n.fan_out}` })), edges: g.edges, title: `dependencies-${level}`, onClick: (n) => (level === 'file' ? hooks.openFile(n.path) : null), nodeClass: (n) => (cyclicNodes.has(n.id) ? 'cyclic' : ''), edgeClass: (e) => (e.cyclic ? 'cyclic' : '') });
  });
}

async function classDiagram() {
  if (!state.root) return toast('Open a folder first.');
  const t = activeTab();
  const scope = await quickPick([t?.doc ? { label: `Current file (${basename(t.doc.path)})`, value: 'file' } : null, t?.doc ? { label: 'Current folder', value: 'folder' } : null, { label: 'Whole project', value: 'project' }].filter(Boolean), 'Class diagram scope');
  if (!scope) return;
  const folder = scope === 'project' ? null : scope === 'folder' ? t.doc.path.replace(/[\\/][^\\/]*$/, '') : t.doc.path;
  const list = await invoke('arch_classes', { folder, buffers: E.openBuffers() }).catch((e) => (toast(String(e), true), null));
  if (!list) return;
  if (!list.length) return toast('No classes, structs, interfaces or traits found.');
  const names = new Set(list.map((c) => c.name));
  const edges = list.flatMap((c) => c.supers.filter((s) => names.has(s)).map((s) => ({ from: c.name, to: s, kind: 'extends' })));
  hooks.openPage(`classes:${folder}:${Date.now()}`, 'Class Diagram', '◆', (dom) => {
    const main = el('div', { class: 'diagram-main' });
    dom.append(main);
    renderGraph(main, {
      nodes: list.map((c) => ({ id: c.name, label: c.name, kind: c.kind, path: c.path, line: c.line, title: `${c.kind} ${c.name}\n${rel(c.path)}:${c.line}${c.supers.length ? '\nextends ' + c.supers.join(', ') : ''}` })),
      edges,
      title: 'class-diagram',
      boxLines: (n) => {
        const c = list.find((x) => x.name === n.id);
        return [`${c.kind === 'interface' || c.kind === 'trait' ? '«' + c.kind + '» ' : ''}${c.name}`, ...c.members.slice(0, 14), ...(c.members.length > 14 ? [`… ${c.members.length - 14} more`] : [])];
      },
      nodeClass: (n) => `kind-${n.kind}`,
      onClick: (n) => hooks.openFile(n.path, n.line, 1, 0),
    });
  });
}

async function callDiagram() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  const head = t.view.state.selection.main.head;
  const first = await invoke('hierarchy_callers', { path: t.doc.path, language: t.doc.info?.id || null, text: t.doc.text(), offset: head, name: null, buffers: E.openBuffers() }).catch((e) => (toast(String(e), true), null));
  if (!first) return;
  const nodes = new Map([[first.name, { id: first.name, label: first.name }]]);
  const edges = [];
  const seen = new Set([first.name]);
  let frontier = [[first.name, first]];
  for (let depth = 0; depth < 3 && frontier.length && nodes.size < 80; depth++) {
    const next = [];
    for (const [name, r0] of frontier) {
      const r = r0 || (await invoke('hierarchy_callers', { path: '', language: null, text: '', offset: 0, name, buffers: E.openBuffers() }).catch(() => null));
      if (!r) continue;
      for (const c of r.callers) {
        if (c.name === '(top level)') continue;
        if (!nodes.has(c.name)) nodes.set(c.name, { id: c.name, label: c.name, path: c.path, line: c.line });
        edges.push({ from: c.name, to: name, weight: c.calls.length });
        if (!seen.has(c.name)) {
          seen.add(c.name);
          next.push([c.name, null]);
        }
      }
    }
    frontier = next;
  }
  hooks.openPage(`calls:${first.name}:${Date.now()}`, `Callers of ${first.name}`, 'ƒ', (dom) => {
    const main = el('div', { class: 'diagram-main' });
    dom.append(main);
    renderGraph(main, { nodes: [...nodes.values()], edges, title: `callers-${first.name}`, nodeClass: (n) => (n.id === first.name ? 'focus' : ''), onClick: (n) => n.path && hooks.openFile(n.path, n.line, 1, 0) });
  });
}

async function typeDiagram() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  const r = await invoke('hierarchy_types', { path: t.doc.path, language: t.doc.info?.id || null, text: t.doc.text(), offset: t.view.state.selection.main.head, name: null, buffers: E.openBuffers() }).catch((e) => (toast(String(e), true), null));
  if (!r) return;
  const nodes = new Map([[r.name, { id: r.name, label: r.name }]]);
  const edges = [];
  for (const s of r.supertypes || []) {
    const n = s.name || s;
    nodes.set(n, { id: n, label: n, path: s.defs?.[0]?.path, line: s.defs?.[0]?.line });
    edges.push({ from: r.name, to: n, kind: 'extends' });
  }
  for (const s of r.subtypes || []) {
    nodes.set(s.name, { id: s.name, label: s.name, path: s.path, line: s.line });
    edges.push({ from: s.name, to: r.name, kind: 'extends' });
  }
  hooks.openPage(`types:${r.name}:${Date.now()}`, `Hierarchy of ${r.name}`, '◇', (dom) => {
    const main = el('div', { class: 'diagram-main' });
    dom.append(main);
    renderGraph(main, { nodes: [...nodes.values()], edges, title: `hierarchy-${r.name}`, nodeClass: (n) => (n.id === r.name ? 'focus' : ''), onClick: (n) => n.path && hooks.openFile(n.path, n.line, 1, 0) });
  });
}

async function architectureRules() {
  const rules = (await invoke('settings_get', { key: 'architecture_rules' }).catch(() => [])) || [];
  const a = await quickPick([{ label: '+ Add rule…', value: 'add' }, ...rules.map((r, i) => ({ label: `${r.from}  must not depend on  ${r.deny}`, detail: 'remove', value: i }))], 'Architecture rules (checked by the dependency graph)');
  if (a == null) return;
  if (a === 'add') {
    const from = await prompt('Code in (glob over graph node names, e.g. src/domain/*)', 'src/domain/*');
    if (!from) return;
    const deny = await prompt(`must not depend on (glob)`, 'src/ui/*');
    if (!deny) return;
    rules.push({ from, deny });
  } else rules.splice(a, 1);
  await invoke('settings_set', { key: 'architecture_rules', value: rules }).then(() => toast('Saved architecture rules.'), (e) => toast(String(e), true));
}

export function diagramCommands() {
  return {
    'diagram.dependencies': dependencyGraph,
    'diagram.classes': classDiagram,
    'diagram.callers': callDiagram,
    'diagram.typeHierarchy': typeDiagram,
    'arch.rules': architectureRules,
  };
}
