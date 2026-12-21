import { state, hooks, invoke, toast, el, rel, activeTab, quickPick, prompt, basename, dirname } from './core.js';
import * as E from './editor.js';

const { CM } = E;

function view() {
  const t = activeTab();
  if (!t?.view) {
    toast('Open a file first.');
    return null;
  }
  return t.view;
}

function langId(v) {
  return v.state.facet(E.docFacet)?.info?.id || '';
}

function family(id) {
  if (id === 'python') return 'py';
  if (id === 'rust') return 'rust';
  if (id === 'go') return 'go';
  if (/^(javascript|typescript)/.test(id)) return 'js';
  if (['java', 'kotlin', 'csharp', 'c', 'cpp', 'scala', 'dart', 'swift', 'php'].includes(id)) return 'c';
  if (id === 'ruby') return 'ruby';
  if (['html', 'xml', 'vue', 'svelte', 'markdown'].includes(id)) return 'markup';
  if (['shellscript', 'bash', 'sh'].includes(id)) return 'sh';
  return 'c';
}

export function insertSnippet(v, body, from, to, extra) {
  const tpl = E.vsSnippetToCM(body, extra);
  CM.autocomplete.snippet(tpl)(v, null, from, to);
}

E.setSnippetContext(() => {
  const t = activeTab();
  const v = t?.view;
  const path = t?.doc?.path || '';
  const out = { TM_FILENAME: basename(path), TM_FILENAME_BASE: basename(path).replace(/\.[^.]+$/, ''), TM_DIRECTORY: dirname(path), TM_FILEPATH: path, RELATIVE_FILEPATH: path ? rel(path) : '', WORKSPACE_NAME: basename(state.root || ''), USER: state.user || '' };
  if (v) {
    const sel = v.state.selection.main;
    out.TM_SELECTED_TEXT = v.state.sliceDoc(sel.from, sel.to);
    const line = v.state.doc.lineAt(sel.head);
    out.TM_LINE_NUMBER = String(line.number);
    out.TM_CURRENT_LINE = line.text;
    out.TM_CURRENT_WORD = v.state.wordAt(sel.head) ? v.state.sliceDoc(v.state.wordAt(sel.head).from, v.state.wordAt(sel.head).to) : '';
    const syms = t.doc?.symbols || [];
    const cls = syms.filter((s) => ['class', 'struct', 'interface', 'trait', 'enum'].includes(s.kind) && s.line <= line.number && (s.end_line || s.line) >= line.number).pop();
    const fn = syms.filter((s) => ['function', 'method'].includes(s.kind) && s.line <= line.number && (s.end_line || s.line) >= line.number).pop();
    out.CLASS_NAME = cls?.name || out.TM_FILENAME_BASE;
    out.METHOD_NAME = fn?.name || '';
  }
  return out;
});

const SURROUND = {
  py: [['if', 'if ${1:condition}:\n\t$TM_SELECTED_TEXT$0'], ['if / else', 'if ${1:condition}:\n\t$TM_SELECTED_TEXT\nelse:\n\t$0'], ['for', 'for ${1:item} in ${2:items}:\n\t$TM_SELECTED_TEXT$0'], ['while', 'while ${1:condition}:\n\t$TM_SELECTED_TEXT$0'], ['try / except', 'try:\n\t$TM_SELECTED_TEXT\nexcept ${1:Exception} as ${2:e}:\n\t${0:raise}'], ['try / finally', 'try:\n\t$TM_SELECTED_TEXT\nfinally:\n\t$0'], ['with', 'with ${1:resource} as ${2:r}:\n\t$TM_SELECTED_TEXT$0'], ['def', 'def ${1:name}(${2}):\n\t$TM_SELECTED_TEXT$0'], ['region', '# region ${1:name}\n$TM_SELECTED_TEXT\n# endregion$0']],
  rust: [['if', 'if ${1:condition} {\n\t$TM_SELECTED_TEXT$0\n}'], ['if / else', 'if ${1:condition} {\n\t$TM_SELECTED_TEXT\n} else {\n\t$0\n}'], ['for', 'for ${1:item} in ${2:items} {\n\t$TM_SELECTED_TEXT$0\n}'], ['while', 'while ${1:condition} {\n\t$TM_SELECTED_TEXT$0\n}'], ['loop', 'loop {\n\t$TM_SELECTED_TEXT$0\n}'], ['block { }', '{\n\t$TM_SELECTED_TEXT$0\n}'], ['unsafe', 'unsafe {\n\t$TM_SELECTED_TEXT$0\n}'], ['closure', '|${1}| {\n\t$TM_SELECTED_TEXT$0\n}'], ['Some()', 'Some($TM_SELECTED_TEXT)$0'], ['Ok()', 'Ok($TM_SELECTED_TEXT)$0'], ['region', '// region ${1:name}\n$TM_SELECTED_TEXT\n// endregion$0']],
  go: [['if', 'if ${1:condition} {\n\t$TM_SELECTED_TEXT$0\n}'], ['if / else', 'if ${1:condition} {\n\t$TM_SELECTED_TEXT\n} else {\n\t$0\n}'], ['for', 'for ${1:i} := 0; $1 < ${2:n}; $1++ {\n\t$TM_SELECTED_TEXT$0\n}'], ['for range', 'for ${1:_}, ${2:v} := range ${3:items} {\n\t$TM_SELECTED_TEXT$0\n}'], ['func', 'func() {\n\t$TM_SELECTED_TEXT$0\n}()'], ['go func', 'go func() {\n\t$TM_SELECTED_TEXT$0\n}()'], ['region', '// region ${1:name}\n$TM_SELECTED_TEXT\n// endregion$0']],
  js: [['if', 'if (${1:condition}) {\n\t$TM_SELECTED_TEXT$0\n}'], ['if / else', 'if (${1:condition}) {\n\t$TM_SELECTED_TEXT\n} else {\n\t$0\n}'], ['for...of', 'for (const ${1:item} of ${2:items}) {\n\t$TM_SELECTED_TEXT$0\n}'], ['for', 'for (let ${1:i} = 0; $1 < ${2:n}; $1++) {\n\t$TM_SELECTED_TEXT$0\n}'], ['while', 'while (${1:condition}) {\n\t$TM_SELECTED_TEXT$0\n}'], ['try / catch', 'try {\n\t$TM_SELECTED_TEXT\n} catch (${1:error}) {\n\t$0\n}'], ['try / finally', 'try {\n\t$TM_SELECTED_TEXT\n} finally {\n\t$0\n}'], ['function', 'function ${1:name}(${2}) {\n\t$TM_SELECTED_TEXT$0\n}'], ['arrow function', '(${1}) => {\n\t$TM_SELECTED_TEXT$0\n}'], ['block { }', '{\n\t$TM_SELECTED_TEXT$0\n}'], ['template literal', '`$TM_SELECTED_TEXT`$0'], ['region', '// #region ${1:name}\n$TM_SELECTED_TEXT\n// #endregion$0']],
  c: [['if', 'if (${1:condition}) {\n\t$TM_SELECTED_TEXT$0\n}'], ['if / else', 'if (${1:condition}) {\n\t$TM_SELECTED_TEXT\n} else {\n\t$0\n}'], ['for', 'for (int ${1:i} = 0; $1 < ${2:n}; $1++) {\n\t$TM_SELECTED_TEXT$0\n}'], ['while', 'while (${1:condition}) {\n\t$TM_SELECTED_TEXT$0\n}'], ['do / while', 'do {\n\t$TM_SELECTED_TEXT$0\n} while (${1:condition});'], ['try / catch', 'try {\n\t$TM_SELECTED_TEXT\n} catch (${1:Exception e}) {\n\t$0\n}'], ['try / finally', 'try {\n\t$TM_SELECTED_TEXT\n} finally {\n\t$0\n}'], ['synchronized / lock', 'synchronized (${1:this}) {\n\t$TM_SELECTED_TEXT$0\n}'], ['block { }', '{\n\t$TM_SELECTED_TEXT$0\n}'], ['#ifdef', '#ifdef ${1:NAME}\n$TM_SELECTED_TEXT\n#endif$0'], ['region', '// region ${1:name}\n$TM_SELECTED_TEXT\n// endregion$0']],
  ruby: [['if', 'if ${1:condition}\n\t$TM_SELECTED_TEXT$0\nend'], ['begin / rescue', 'begin\n\t$TM_SELECTED_TEXT\nrescue ${1:StandardError} => ${2:e}\n\t$0\nend'], ['each', '${1:items}.each do |${2:item}|\n\t$TM_SELECTED_TEXT$0\nend']],
  sh: [['if', 'if [ ${1:condition} ]; then\n\t$TM_SELECTED_TEXT$0\nfi'], ['for', 'for ${1:x} in ${2:items}; do\n\t$TM_SELECTED_TEXT$0\ndone'], ['function', '${1:name}() {\n\t$TM_SELECTED_TEXT$0\n}']],
  markup: [['tag', '<${1:div}>$TM_SELECTED_TEXT</$1>$0'], ['link', '<a href="${1}">$TM_SELECTED_TEXT</a>$0'], ['comment', '<!-- $TM_SELECTED_TEXT -->$0']],
};
const COMMON = [['( )', '($TM_SELECTED_TEXT)$0'], ['[ ]', '[$TM_SELECTED_TEXT]$0'], ['" "', '"$TM_SELECTED_TEXT"$0'], ["' '", "'$TM_SELECTED_TEXT'$0"]];

async function userSnippets(id) {
  const vscode = localStorage.getItem('cascade-exp.ide-ext') === 'true';
  return (await invoke('snippets_for', { language: id, vscode }).catch(() => [])) || [];
}

async function surround() {
  const v = view();
  if (!v) return;
  let sel = v.state.selection.main;
  if (sel.empty) {
    const line = v.state.doc.lineAt(sel.head);
    v.dispatch({ selection: { anchor: line.from, head: line.to } });
    sel = v.state.selection.main;
  }
  const id = langId(v);
  const fromLine = v.state.doc.lineAt(sel.from);
  const toLine = v.state.doc.lineAt(sel.to);
  const whole = sel.from === fromLine.from && (sel.to === toLine.to || sel.to === toLine.from);
  const own = (await userSnippets(id)).filter((s) => /TM_SELECTED_TEXT|SELECTION/.test(s.body)).map((s) => [s.name || s.prefix, s.body]);
  const list = [...(SURROUND[family(id)] || SURROUND.c), ...COMMON, ...own];
  const pick = await quickPick(list.map(([label, body], i) => ({ label, detail: i < 9 ? String(i + 1) : '', value: body })), 'Surround with');
  if (!pick) return;
  const text = v.state.sliceDoc(sel.from, sel.to);
  const indent = whole ? fromLine.text.match(/^\s*/)[0] : '';
  const inner = whole ? text.split('\n').map((l) => l.slice(Math.min(indent.length, l.match(/^\s*/)[0].length))).join('\n') : text;
  const from = whole ? fromLine.from + indent.length : sel.from;
  const body = pick.replace(/\$\{?TM_SELECTED_TEXT\}?|\$\{?SELECTION\}?/g, () => inner.replace(/\\/g, '\\\\').replace(/\$/g, '\\$').replace(/}/g, '\\}').split('\n').join('\n' + (pick.includes('\t$TM_SELECTED_TEXT') ? '\t' : '')));
  insertSnippet(v, body, from, whole && sel.to === toLine.to ? sel.to : sel.to);
}

async function liveTemplate() {
  const v = view();
  if (!v) return;
  const list = await userSnippets(langId(v));
  if (!list.length) return toast('No live templates for this language. Use Templates: Edit Live Templates to add some.');
  const pick = await quickPick(list.map((s) => ({ label: s.prefix, description: s.name, detail: s.description || '', value: s })), 'Insert live template');
  if (!pick) return;
  const sel = v.state.selection.main;
  insertSnippet(v, pick.body, sel.from, sel.to);
}

const FILE_TEMPLATES = [
  ['Java class', 'java', (n, pkg) => `${pkg ? `package ${pkg};\n\n` : ''}public class ${n} {\n    \n}\n`],
  ['Java interface', 'java', (n, pkg) => `${pkg ? `package ${pkg};\n\n` : ''}public interface ${n} {\n    \n}\n`],
  ['Java enum', 'java', (n, pkg) => `${pkg ? `package ${pkg};\n\n` : ''}public enum ${n} {\n    \n}\n`],
  ['Java record', 'java', (n, pkg) => `${pkg ? `package ${pkg};\n\n` : ''}public record ${n}() {\n}\n`],
  ['JUnit 5 test', 'java', (n, pkg) => `${pkg ? `package ${pkg};\n\n` : ''}import org.junit.jupiter.api.Test;\n\nimport static org.junit.jupiter.api.Assertions.*;\n\nclass ${n} {\n    @Test\n    void works() {\n        \n    }\n}\n`],
  ['Kotlin class', 'kt', (n, pkg) => `${pkg ? `package ${pkg}\n\n` : ''}class ${n} {\n    \n}\n`],
  ['Kotlin data class', 'kt', (n, pkg) => `${pkg ? `package ${pkg}\n\n` : ''}data class ${n}(\n    val id: Long,\n)\n`],
  ['C# class', 'cs', (n, pkg) => `namespace ${pkg || 'App'};\n\npublic class ${n}\n{\n    \n}\n`],
  ['C# interface', 'cs', (n, pkg) => `namespace ${pkg || 'App'};\n\npublic interface ${n}\n{\n    \n}\n`],
  ['Python module', 'py', (n) => `"""${n}."""\n\n\ndef main() -> None:\n    pass\n\n\nif __name__ == "__main__":\n    main()\n`],
  ['Python class', 'py', (n) => `class ${n.replace(/(^|_)(\w)/g, (_, __, c) => c.toUpperCase())}:\n    def __init__(self) -> None:\n        pass\n`],
  ['pytest test', 'py', (n) => `import pytest\n\n\ndef test_${n.replace(/^test_/, '')}():\n    assert True\n`],
  ['Rust module', 'rs', (n) => `pub fn ${n}() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn works() {\n        ${n}();\n    }\n}\n`],
  ['Rust struct', 'rs', (n) => `#[derive(Debug, Clone, Default)]\npub struct ${n.replace(/(^|_)(\w)/g, (_, __, c) => c.toUpperCase())} {}\n\nimpl ${n.replace(/(^|_)(\w)/g, (_, __, c) => c.toUpperCase())} {\n    pub fn new() -> Self {\n        Self::default()\n    }\n}\n`],
  ['Go file', 'go', (n, pkg) => `package ${pkg || 'main'}\n\n`],
  ['Go test', 'go', (n, pkg) => `package ${pkg || 'main'}\n\nimport "testing"\n\nfunc Test${n.replace(/_test$/, '').replace(/(^|_)(\w)/g, (_, __, c) => c.toUpperCase())}(t *testing.T) {\n\t\n}\n`],
  ['TypeScript module', 'ts', () => `export {};\n`],
  ['TypeScript class', 'ts', (n) => `export class ${n} {\n  constructor() {}\n}\n`],
  ['React component (TSX)', 'tsx', (n) => `type ${n}Props = {};\n\nexport function ${n}({}: ${n}Props) {\n  return <div>${n}</div>;\n}\n`],
  ['React component (JSX)', 'jsx', (n) => `export function ${n}() {\n  return <div>${n}</div>;\n}\n`],
  ['Vue component', 'vue', (n) => `<script setup lang="ts">\n</script>\n\n<template>\n  <div class="${n.toLowerCase()}"></div>\n</template>\n\n<style scoped>\n</style>\n`],
  ['Svelte component', 'svelte', () => `<script lang="ts">\n</script>\n\n<div></div>\n\n<style>\n</style>\n`],
  ['Jest/Vitest test', 'test.ts', (n) => `import { describe, it, expect } from 'vitest';\n\ndescribe('${n}', () => {\n  it('works', () => {\n    expect(true).toBe(true);\n  });\n});\n`],
  ['HTML page', 'html', (n) => `<!doctype html>\n<html lang="en">\n<head>\n  <meta charset="utf-8">\n  <meta name="viewport" content="width=device-width, initial-scale=1">\n  <title>${n}</title>\n</head>\n<body>\n\n</body>\n</html>\n`],
  ['C header', 'h', (n) => `#ifndef ${n.toUpperCase()}_H\n#define ${n.toUpperCase()}_H\n\n#endif\n`],
  ['C++ class', 'hpp', (n) => `#pragma once\n\nclass ${n} {\npublic:\n    ${n}();\n    ~${n}();\n};\n`],
  ['Dockerfile', 'Dockerfile', () => `FROM alpine:3\nWORKDIR /app\nCOPY . .\nCMD ["sh"]\n`],
  ['.http request file', 'http', () => `### Example\nGET http://localhost:8080/\nAccept: application/json\n`],
  ['Markdown', 'md', (n) => `# ${n}\n\n`],
  ['Shell script', 'sh', () => `#!/usr/bin/env bash\nset -euo pipefail\n\n`],
];

function packageFor(dir, ext) {
  const r = rel(dir).replace(/\\/g, '/');
  if (ext === 'java' || ext === 'kt') {
    const m = r.match(/(?:src\/(?:main|test)\/(?:java|kotlin)\/|src\/)(.*)$/);
    return m ? m[1].replace(/\//g, '.') : '';
  }
  if (ext === 'cs') return basename(state.root || 'App') + (r && r !== '.' ? '.' + r.replace(/\//g, '.') : '');
  if (ext === 'go') return (basename(dir) || 'main').replace(/[^\w]/g, '');
  return '';
}

async function newFromTemplate() {
  if (!state.root) return toast('Open a folder first.');
  const own = (await invoke('file_templates').catch(() => [])) || [];
  const all = [...FILE_TEMPLATES.map(([label, ext, fn]) => ({ label, detail: ext.includes('.') || ext === 'Dockerfile' ? ext : '.' + ext, value: { ext, fn } })), ...own.map((t) => ({ label: t.name, detail: 'custom', value: { ext: t.ext, text: t.text } }))];
  const pick = await quickPick(all, 'New file from template');
  if (!pick) return;
  const t = activeTab();
  const dir = t?.doc ? dirname(t.doc.path) : state.root;
  const fixed = pick.ext === 'Dockerfile';
  const name = fixed ? 'Dockerfile' : await prompt(`Name (in ${rel(dir) || '.'})`, '');
  if (!name) return;
  const base = name.replace(/\.[^.]+$/, '');
  const file = fixed ? name : name.includes('.') ? name : `${name}.${pick.ext}`;
  const path = /^([a-zA-Z]:)?[\\/]/.test(file) ? file : `${dir}/${file}`;
  const exists = await invoke('read_file', { path }).then(() => true, () => false);
  if (exists) return toast(`${rel(path)} already exists.`, true);
  const pkg = packageFor(dirname(path), pick.ext);
  const text = pick.fn ? pick.fn(base, pkg) : pick.text.replace(/\$\{?NAME\}?/g, base).replace(/\$\{?PACKAGE\}?/g, pkg).replace(/\$\{?DATE\}?/g, new Date().toISOString().slice(0, 10)).replace(/\$\{?USER\}?/g, state.user || '');
  await invoke('write_file', { path, text }).then(() => (hooks.renderTree?.(), hooks.openFile(path)), (e) => toast(String(e), true));
}

function parseEmmet(abbr) {
  let i = 0;
  const parseList = () => {
    const items = [];
    while (i < abbr.length && abbr[i] !== ')') {
      items.push(parseChain());
      if (abbr[i] === '+') i++;
      else break;
    }
    return items;
  };
  const parseChain = () => {
    const node = parseElement();
    if (abbr[i] === '>') {
      i++;
      node.children = parseList();
    }
    return node;
  };
  const parseElement = () => {
    let node;
    if (abbr[i] === '(') {
      i++;
      node = { group: parseList(), children: [] };
      if (abbr[i] === ')') i++;
    } else {
      const m = /^[\w:-]*/.exec(abbr.slice(i));
      node = { tag: m[0] || '', id: '', classes: [], attrs: [], text: '', children: [] };
      i += m[0].length;
      for (;;) {
        const c = abbr[i];
        if (c === '#') {
          const m2 = /^#([\w$-]+)/.exec(abbr.slice(i));
          if (!m2) break;
          node.id = m2[1];
          i += m2[0].length;
        } else if (c === '.') {
          const m2 = /^\.([\w$-]+)/.exec(abbr.slice(i));
          if (!m2) break;
          node.classes.push(m2[1]);
          i += m2[0].length;
        } else if (c === '[') {
          const end = abbr.indexOf(']', i);
          if (end < 0) break;
          for (const a of abbr.slice(i + 1, end).match(/[\w:-]+(?:=(?:"[^"]*"|'[^']*'|[^\s\]]*))?/g) || []) {
            const [k, ...v] = a.split('=');
            node.attrs.push([k, v.join('=').replace(/^["']|["']$/g, '')]);
          }
          i = end + 1;
        } else if (c === '{') {
          const end = abbr.indexOf('}', i);
          if (end < 0) break;
          node.text = abbr.slice(i + 1, end);
          i = end + 1;
        } else break;
      }
    }
    const m = /^\*(\d+)/.exec(abbr.slice(i));
    node.repeat = m ? Math.min(+m[1], 200) : 1;
    if (m) i += m[0].length;
    return node;
  };
  const tree = parseList();
  return i === abbr.length ? tree : null;
}

const VOID = new Set(['br', 'hr', 'img', 'input', 'meta', 'link', 'area', 'base', 'col', 'embed', 'source', 'track', 'wbr']);
const DEFAULT_ATTRS = { a: [['href', '']], img: [['src', ''], ['alt', '']], input: [['type', 'text']], link: [['rel', 'stylesheet'], ['href', '']], script: [['src', '']], form: [['action', '']], label: [['for', '']] };
const IMPLICIT = { ul: 'li', ol: 'li', table: 'tr', tr: 'td', tbody: 'tr', select: 'option', nav: 'a' };

function renderEmmet(nodes, jsx, parentTag = '', indent = '') {
  let stop = 1;
  const out = [];
  const walk = (list, parent, ind) => {
    for (const n of list) {
      for (let k = 1; k <= n.repeat; k++) {
        const num = (s) => s.replace(/\$+/g, (d) => String(k).padStart(d.length, '0'));
        if (n.group) {
          walk(n.group, parent, ind);
          continue;
        }
        const tag = n.tag || IMPLICIT[parent] || (['span', 'a', 'em', 'strong', 'b', 'i', 'label', 'button'].includes(parent) ? 'span' : 'div');
        const attrs = [];
        if (n.id) attrs.push(['id', num(n.id)]);
        if (n.classes.length) attrs.push([jsx ? 'className' : 'class', n.classes.map(num).join(' ')]);
        for (const [a, v] of n.attrs.length ? n.attrs : n.tag && DEFAULT_ATTRS[n.tag] ? DEFAULT_ATTRS[n.tag] : []) attrs.push([a, num(v)]);
        const attrText = attrs.map(([a, v]) => ` ${a}="${v || '${' + stop++ + '}'}"`).join('');
        const text = n.text ? num(n.text) : '';
        if (VOID.has(tag)) out.push(`${ind}<${tag}${attrText}${jsx ? ' />' : '>'}`);
        else if (n.children.length) {
          out.push(`${ind}<${tag}${attrText}>${text}`);
          walk(n.children, tag, ind + '\t');
          out.push(`${ind}</${tag}>`);
        } else out.push(`${ind}<${tag}${attrText}>${text || '${' + stop++ + '}'}</${tag}>`);
      }
    }
  };
  walk(nodes, parentTag, indent);
  return out.join('\n');
}

const CSS_ABBR = { m: 'margin', p: 'padding', mt: 'margin-top', mb: 'margin-bottom', ml: 'margin-left', mr: 'margin-right', pt: 'padding-top', pb: 'padding-bottom', pl: 'padding-left', pr: 'padding-right', w: 'width', h: 'height', maw: 'max-width', mah: 'max-height', miw: 'min-width', mih: 'min-height', fz: 'font-size', fw: 'font-weight', lh: 'line-height', ta: 'text-align', c: 'color', bg: 'background', bgc: 'background-color', bd: 'border', br: 'border-radius', d: 'display', pos: 'position', t: 'top', b: 'bottom', l: 'left', r: 'right', z: 'z-index', op: 'opacity', ov: 'overflow', fl: 'float', gap: 'gap', jc: 'justify-content', ai: 'align-items', fd: 'flex-direction', fx: 'flex', cur: 'cursor', ts: 'transition', tf: 'transform' };
const CSS_VALUES = { 'd:f': 'display: flex', 'd:g': 'display: grid', 'd:n': 'display: none', 'd:b': 'display: block', 'd:ib': 'display: inline-block', 'pos:a': 'position: absolute', 'pos:r': 'position: relative', 'pos:f': 'position: fixed', 'pos:s': 'position: sticky', 'ta:c': 'text-align: center', 'jc:c': 'justify-content: center', 'jc:sb': 'justify-content: space-between', 'ai:c': 'align-items: center', 'fd:c': 'flex-direction: column', 'fw:b': 'font-weight: bold', 'cur:p': 'cursor: pointer', 'ov:h': 'overflow: hidden', 'ov:a': 'overflow: auto' };

function expandCss(abbr) {
  if (CSS_VALUES[abbr]) return CSS_VALUES[abbr] + ';';
  const m = /^([a-z]+)(-?\d*\.?\d+)?(p|e|r|x|%)?$/.exec(abbr);
  if (!m || !CSS_ABBR[m[1]]) return null;
  const prop = CSS_ABBR[m[1]];
  if (!m[2]) return `${prop}: \${1};`;
  const unit = m[3] === 'p' || m[3] === '%' ? '%' : m[3] === 'e' ? 'em' : m[3] === 'r' ? 'rem' : m[3] === 'x' ? 'ex' : /^(z|op|fw|lh|fx)$/.test(m[1]) || m[2] === '0' ? '' : 'px';
  return `${prop}: ${m[2]}${unit};`;
}

export function expandEmmet(v) {
  const id = langId(v);
  const sel = v.state.selection.main;
  if (!sel.empty) return false;
  const line = v.state.doc.lineAt(sel.head);
  const before = line.text.slice(0, sel.head - line.from);
  const isCss = ['css', 'scss', 'less'].includes(id);
  const jsx = /react|jsx|tsx/.test(id) || /\.(jsx|tsx)$/.test(v.state.facet(E.docFacet)?.path || '');
  const markup = ['html', 'vue', 'svelte', 'xml', 'php', 'astro'].includes(id) || jsx;
  if (!isCss && !markup) return false;
  const m = isCss ? /([a-z]+(?::[a-z]+)?-?\d*\.?\d*[pexr%]?)$/.exec(before) : /([\w#.\[\]{}()>+*$:="'\- ]*[\w\])}*$])$/.exec(before);
  if (!m) return false;
  let abbr = m[1];
  if (!isCss) {
    const lead = abbr.match(/^\s*/)[0].length;
    abbr = abbr.slice(lead).replace(/^.*?(?=(?:[a-zA-Z#.(\[][^\s]*)$)/, '');
    if (!abbr || /\s/.test(abbr.replace(/\{[^}]*\}|\[[^\]]*\]/g, ''))) return false;
    if (/^[a-z]+$/.test(abbr) && !/^(div|span|p|a|ul|ol|li|nav|section|header|footer|main|article|aside|button|input|img|form|label|table|tr|td|th|h[1-6]|select|option|textarea|br|hr|strong|em|code|pre|small|video|audio|canvas|svg|html|head|body|link|meta|script|style|title)$/.test(abbr)) return false;
  }
  const from = sel.head - abbr.length;
  if (isCss) {
    const out = expandCss(abbr);
    if (!out) return false;
    insertSnippet(v, out, from, sel.head);
    return true;
  }
  if (abbr === '!' || abbr === 'html:5') {
    insertSnippet(v, '<!doctype html>\n<html lang="en">\n<head>\n\t<meta charset="UTF-8">\n\t<meta name="viewport" content="width=device-width, initial-scale=1.0">\n\t<title>${1:Document}</title>\n</head>\n<body>\n\t$0\n</body>\n</html>', from, sel.head);
    return true;
  }
  const tree = parseEmmet(abbr);
  if (!tree || !tree.length) return false;
  const text = renderEmmet(tree, jsx);
  if (!text) return false;
  insertSnippet(v, text.replace(/\$(?!\{)/g, '\\$'), from, sel.head);
  return true;
}

function joinLines() {
  const v = view();
  if (!v) return;
  const changes = [];
  for (const r of v.state.selection.ranges) {
    const a = v.state.doc.lineAt(r.from);
    const bLine = r.empty ? Math.min(a.number + 1, v.state.doc.lines) : v.state.doc.lineAt(r.to).number;
    for (let n = a.number; n < bLine; n++) {
      const cur = v.state.doc.line(n);
      const next = v.state.doc.line(n + 1);
      const trimmedEnd = cur.text.replace(/\s+$/, '');
      let nextText = next.text.replace(/^\s+/, '');
      const comment = /^(\/\/|#|--)\s?/.exec(nextText);
      if (comment && /(\/\/|#|--)/.test(trimmedEnd)) nextText = nextText.slice(comment[0].length);
      const sep = !nextText || /[([{]$/.test(trimmedEnd) || /^[)\]},.;]/.test(nextText) ? '' : ' ';
      changes.push({ from: cur.from + trimmedEnd.length, to: next.from + (next.text.length - next.text.replace(/^\s+/, '').length) + (comment && /(\/\/|#|--)/.test(trimmedEnd) ? comment[0].length : 0), insert: sep });
    }
  }
  v.dispatch({ changes });
}

function splitLine() {
  const v = view();
  if (!v) return;
  const pos = v.state.selection.main.head;
  const line = v.state.doc.lineAt(pos);
  const indent = line.text.match(/^\s*/)[0];
  v.dispatch({ changes: { from: pos, insert: '\n' + indent }, selection: { anchor: pos } });
}

function completeStatement() {
  const v = view();
  if (!v) return;
  const id = langId(v);
  const pos = v.state.selection.main.head;
  const line = v.state.doc.lineAt(pos);
  let text = line.text.replace(/\s+$/, '');
  const opens = (text.match(/\(/g) || []).length - (text.match(/\)/g) || []).length;
  const sq = (text.match(/\[/g) || []).length - (text.match(/\]/g) || []).length;
  let add = ')'.repeat(Math.max(0, opens)) + ']'.repeat(Math.max(0, sq));
  text += add;
  const indent = line.text.match(/^\s*/)[0];
  const unit = /\t/.test(indent) ? '\t' : '    ';
  const blockStart = /^\s*(if|else if|elif|else|for|while|switch|match|def|class|fn|func|function|try|catch|except|finally|with|loop|impl|struct|enum|trait|interface|foreach|do)\b/.test(text);
  let tail = '';
  let body = '';
  if (id === 'python') {
    if (blockStart && !text.endsWith(':')) tail = ':';
    body = blockStart ? '\n' + indent + unit : '\n' + indent;
  } else if (/^(rust|go|javascript|typescript|javascriptreact|typescriptreact|java|kotlin|csharp|c|cpp|swift|dart|php|scala)/.test(id)) {
    if (blockStart && !/[{;]$/.test(text)) {
      tail = ' {';
      body = `\n${indent}${unit}`;
      const close = `\n${indent}}`;
      v.dispatch({ changes: { from: line.from, to: line.to, insert: text + tail + body + close }, selection: { anchor: line.from + text.length + tail.length + body.length } });
      return;
    }
    const noSemi = ['go', 'kotlin', 'swift', 'scala'].includes(id) || /[{};,]$/.test(text) || /^\s*(\/\/|\*|#)/.test(text) || !text.trim();
    if (!noSemi) tail = ';';
    body = '\n' + indent + (/\{$/.test(text) ? unit : '');
  } else body = '\n' + indent;
  const out = text + tail + body;
  v.dispatch({ changes: { from: line.from, to: line.to, insert: out }, selection: { anchor: line.from + out.length } });
}

function camelWord(dir, select) {
  const v = view();
  if (!v) return;
  const ranges = v.state.selection.ranges.map((r) => {
    const doc = v.state.doc;
    let p = r.head;
    const line = doc.lineAt(p);
    const text = line.text;
    let i = p - line.from;
    const cls = (ch) => (!ch ? 0 : /[A-Z]/.test(ch) ? 1 : /[a-z]/.test(ch) ? 2 : /\d/.test(ch) ? 3 : /\s/.test(ch) ? 4 : /[_$]/.test(ch) ? 5 : 6);
    if (dir > 0) {
      if (i >= text.length) return CM.state.EditorSelection.range(select ? r.anchor : Math.min(doc.length, p + 1), Math.min(doc.length, p + 1));
      const c0 = cls(text[i]);
      i++;
      if (c0 === 1 && cls(text[i]) === 2) while (cls(text[i]) === 2) i++;
      else if (c0 === 1) {
        while (cls(text[i]) === 1 && cls(text[i + 1]) !== 2) i++;
      } else while (i < text.length && cls(text[i]) === c0 && c0 !== 6) i++;
      while (cls(text[i]) === 4 || cls(text[i]) === 5) i++;
    } else {
      if (i === 0) return CM.state.EditorSelection.range(select ? r.anchor : Math.max(0, p - 1), Math.max(0, p - 1));
      i--;
      while (i > 0 && (cls(text[i]) === 4 || cls(text[i]) === 5)) i--;
      const c0 = cls(text[i]);
      if (c0 === 2) {
        while (i > 0 && cls(text[i - 1]) === 2) i--;
        if (i > 0 && cls(text[i - 1]) === 1) i--;
      } else if (c0 === 1) while (i > 0 && cls(text[i - 1]) === 1) i--;
      else while (i > 0 && cls(text[i - 1]) === c0 && c0 !== 6) i--;
    }
    const np = line.from + i;
    return CM.state.EditorSelection.range(select ? r.anchor : np, np);
  });
  v.dispatch({ selection: CM.state.EditorSelection.create(ranges, v.state.selection.mainIndex), scrollIntoView: true });
}

const REGION_START = /^\s*(?:\/\/|#|--|\/\*|<!--)\s*(?:#?region\b|<editor-fold\b|\{\{\{)(.*)$/i;
const REGION_END = /^\s*(?:\/\/|#|--|\/\*|<!--)\s*(?:#?endregion\b|<\/editor-fold>|\}\}\})/i;
export const regionFolding = CM.language.foldService.of((st, from) => {
  const line = st.doc.lineAt(from);
  if (!REGION_START.test(line.text)) return null;
  let depth = 1;
  for (let n = line.number + 1; n <= st.doc.lines; n++) {
    const t = st.doc.line(n).text;
    if (REGION_START.test(t)) depth++;
    else if (REGION_END.test(t) && --depth === 0) return { from: line.to, to: st.doc.line(n).to };
  }
  return null;
});

async function codeCleanup() {
  const t = activeTab();
  if (!t?.view) return toast('Open a file first.');
  const doc = t.doc;
  const fixes = (doc.diag.live || []).filter((p) => p.fix && ['loose-equality', 'none-comparison', 'unsafe-yaml-load', 'len-zero', 'parseint-radix', 'debug-left'].includes(p.code));
  if (fixes.length) t.view.dispatch({ changes: fixes.map((p) => ({ from: p.fix.start, to: p.fix.end, insert: p.fix.text })) });
  await hooks.runCommandBase('code.optimizeImports');
  await hooks.runCommandBase('editor.format');
  toast(`Code cleanup: ${fixes.length} fix(es) applied, imports optimized, file reformatted.`);
}

async function rearrange() {
  const v = view();
  if (!v) return;
  const doc = v.state.facet(E.docFacet);
  const r = await invoke('code_rearrange', { path: doc.path, language: doc.info?.id || null, text: v.state.doc.toString(), line: v.state.doc.lineAt(v.state.selection.main.head).number }).catch((e) => (toast(String(e), true), null));
  if (r && r !== v.state.doc.toString()) v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: r } });
  else if (r) toast('Members are already in order.');
}

async function quickDefinition() {
  const v = view();
  if (!v) return;
  const doc = v.state.facet(E.docFacet);
  const pos = v.state.selection.main.head;
  const defs = await invoke('definition', { path: doc.path, text: v.state.doc.toString(), offset: pos }).catch(() => []);
  if (!defs.length) return toast('No definition found.');
  const d = defs[0];
  const text = await (state.docs.get(d.path) ? Promise.resolve(state.docs.get(d.path).text()) : invoke('read_file', { path: d.path }).then((x) => x.text));
  const lines = text.split('\n');
  const start = Math.max(0, d.line - 3);
  const snippet = lines.slice(start, Math.min(lines.length, d.line + 25)).join('\n');
  const coords = v.coordsAtPos(pos);
  const box = el('div', { class: 'quick-def', style: `left:${Math.round(coords?.left || 100)}px;top:${Math.round((coords?.bottom || 100) + 4)}px` });
  const head = el('div', { class: 'quick-def-head' }, el('span', {}, `${rel(d.path)}:${d.line}`), el('a', { onclick: () => (box.remove(), hooks.openFile(d.path, d.line, d.col, d.name.length)) }, 'Open ↗'));
  const host = el('div', { class: 'quick-def-body' });
  box.append(head, host);
  document.body.append(box);
  E.readonlyView(host, snippet, hooks.langInfoFor(d.path)?.id);
  const close = (e) => {
    if (e.type === 'keydown' ? e.key === 'Escape' : !box.contains(e.target)) {
      box.remove();
      window.removeEventListener('mousedown', close, true);
      window.removeEventListener('keydown', close, true);
    }
  };
  setTimeout(() => (window.addEventListener('mousedown', close, true), window.addEventListener('keydown', close, true)));
}

// Cyclic word expansion (JetBrains Alt+/, Emacs dabbrev): completes the word before the cursor with other words
// from the file, nearest first; pressing it again replaces the guess with the next one.
let expansion = null;

function cyclicExpand() {
  const v = view();
  if (!v) return;
  const st = v.state;
  const head = st.selection.main.head;
  let from = head;
  if (expansion && expansion.view === v && expansion.at === head && st.doc.eq(expansion.doc)) from = expansion.from;
  else {
    const line = st.doc.lineAt(head);
    const m = /[\w$]+$/.exec(line.text.slice(0, head - line.from));
    if (!m) return toast('No word to expand.');
    from = head - m[0].length;
    const prefix = m[0];
    // Words before the cursor come first (closest first), then the ones after it.
    const text = st.doc.toString();
    const seen = new Set([prefix]);
    const before = [], after = [];
    for (const w of text.matchAll(/[\w$]+/g)) {
      if (!w[0].startsWith(prefix) || w.index === from) continue;
      (w.index < from ? before : after).push(w[0]);
    }
    const list = [];
    for (const w of [...before.reverse(), ...after]) if (!seen.has(w)) (seen.add(w), list.push(w));
    if (!list.length) return toast('No other words start with “' + prefix + '”.');
    expansion = { view: v, from, prefix, list, i: -1 };
  }
  expansion.i = (expansion.i + 1) % (expansion.list.length + 1);
  // After the last guess, the original prefix comes back, as in JetBrains.
  const word = expansion.i === expansion.list.length ? expansion.prefix : expansion.list[expansion.i];
  v.dispatch({ changes: { from, to: head, insert: word }, selection: { anchor: from + word.length }, userEvent: 'input.complete' });
  expansion.at = from + word.length;
  expansion.doc = v.state.doc;
}

// Color swatches (VS Code color decorators): a small square before each #rgb, #rrggbb, rgb() or hsl() color in
// style sheets, markup and scripts. Clicking it opens the system color picker and writes the new color back.
const COLOR = /#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b|\b(?:rgba?|hsla?)\([^()\n]{4,40}\)/g;

function toHex(css) {
  const c = document.createElement('canvas').getContext('2d');
  c.fillStyle = '#000';
  c.fillStyle = css;
  const v = c.fillStyle;
  return v.startsWith('#') ? v : '#' + (v.match(/\d+/g) || [0, 0, 0]).slice(0, 3).map((n) => (+n).toString(16).padStart(2, '0')).join('');
}

class SwatchWidget extends CM.view.WidgetType {
  constructor(color, from, to) {
    super();
    this.color = color;
    this.from = from;
    this.to = to;
  }
  eq(o) {
    return o.color === this.color && o.from === this.from;
  }
  toDOM(v) {
    const box = el('span', { class: 'cx-swatch', title: 'Pick a color', style: `background:${this.color}` });
    box.onmousedown = (e) => {
      e.preventDefault();
      const input = el('input', { type: 'color', value: toHex(this.color), style: 'position:fixed;opacity:0;pointer-events:none' });
      document.body.append(input);
      input.oninput = () => {
        const cur = v.state.sliceDoc(this.from, this.to);
        if (!new RegExp('^(?:' + COLOR.source + ')$').test(cur)) return;
        v.dispatch({ changes: { from: this.from, to: this.to, insert: input.value } });
        this.to = this.from + input.value.length;
      };
      input.onchange = () => input.remove();
      input.click();
    };
    return box;
  }
  ignoreEvent() {
    return false;
  }
}

const colorLangs = /css|scss|sass|less|stylus|html|xml|svg|vue|svelte|javascript|typescript|json|markdown/;

const colorSwatches = CM.view.ViewPlugin.fromClass(
  class {
    constructor(v) {
      this.view = v;
      this.set = this.build(v);
    }
    update(u) {
      if (u.docChanged || u.viewportChanged) this.set = this.build(u.view);
    }
    // The file's language can arrive after the editor is made, without a transaction, so it is checked on each draw.
    get decorations() {
      if (langId(this.view) !== this.lang) this.set = this.build(this.view);
      return this.set;
    }
    build(v) {
      this.lang = langId(v);
      if (!colorLangs.test(this.lang)) return CM.view.Decoration.none;
      const b = new CM.state.RangeSetBuilder();
      const { from, to } = v.viewport;
      const text = v.state.sliceDoc(from, to);
      for (const m of text.matchAll(COLOR)) {
        const at = from + m.index;
        b.add(at, at, CM.view.Decoration.widget({ widget: new SwatchWidget(m[0], at, at + m[0].length), side: -1 }));
      }
      return b.finish();
    }
  },
  { decorations: (p) => p.decorations },
);

export function editingCommands() {
  return {
    'template.surround': surround,
    'template.insert': liveTemplate,
    'template.editLive': () => hooks.openConfig?.('snippets'),
    'template.newFile': newFromTemplate,
    'template.editFileTemplates': async () => {
      const p = await invoke('file_templates_dir').catch(() => null);
      if (p) hooks.openFile(p);
    },
    'emmet.expand': () => {
      const v = view();
      if (v && !expandEmmet(v)) toast('Nothing to expand here.');
    },
    'editor.joinLines': joinLines,
    'editor.splitLine': splitLine,
    'editor.completeStatement': completeStatement,
    'editor.camelNext': () => camelWord(1, false),
    'editor.camelPrev': () => camelWord(-1, false),
    'editor.camelSelectNext': () => camelWord(1, true),
    'editor.camelSelectPrev': () => camelWord(-1, true),
    'editor.quickDefinition': quickDefinition,
    'editor.cyclicExpandWord': cyclicExpand,
    'code.cleanup': codeCleanup,
    'code.rearrange': rearrange,
  };
}

export function setupEditing() {
  const prevExt = hooks.docExtensions;
  hooks.docExtensions = (doc) => [...(prevExt?.(doc) || []), regionFolding, colorSwatches];
  const prevKeys = hooks.editorKeys;
  hooks.editorKeys = () => [...(prevKeys?.() || []), { key: 'Tab', run: (v) => (CM.autocomplete.completionStatus(v.state) ? false : expandEmmet(v)) }];
}
