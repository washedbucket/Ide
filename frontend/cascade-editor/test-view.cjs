// Browser tests for the Cascade editor: `node ide/ui/cascade-editor/test-view.cjs` (Playwright and Chromium).
const { chromium } = require('playwright');
const http = require('http'), fs = require('fs'), path = require('path');
const assert = require('assert/strict');
const root = __dirname;
const server = http.createServer((req, res) => { const f = path.join(root, decodeURIComponent(req.url.split('?')[0])); if (!f.startsWith(root) || !fs.existsSync(f)) { res.writeHead(404); return res.end(); } res.writeHead(200, { 'content-type': f.endsWith('.js') ? 'text/javascript' : 'text/html' }); fs.createReadStream(f).pipe(res); });
(async () => {
  await new Promise(r => server.listen(0, r));
  const b = await chromium.launch();
  const p = await b.newPage({ viewport: { width: 900, height: 600 } });
  const errors = []; p.on('pageerror', e => errors.push(e.stack));
  await p.goto(`http://127.0.0.1:${server.address().port}/demo.html`);
  await p.waitForFunction(() => window.view);
  const doc = () => p.evaluate(() => view.state.doc.toString());
  const sel = () => p.evaluate(() => view.state.selection.ranges.map(r => [r.anchor, r.head]));
  const set = (text, at) => p.evaluate(([t, a]) => { view.setState(EditorState.create({ doc: t, selection: { anchor: a }, extensions: basicSetup(rust) })); view.focus(); }, [text, at]);

  // typing, enter with indent, closing brackets
  await set('fn main() {}', 11);
  await p.keyboard.press('Enter');
  assert.equal(await doc(), 'fn main() {\n    \n}');
  await p.keyboard.type('let v = (1');
  assert.equal(await doc(), 'fn main() {\n    let v = (1)\n}');
  await p.keyboard.type(');');
  assert.equal(await doc(), 'fn main() {\n    let v = (1);\n}');
  // undo goes back in steps, redo returns
  await p.keyboard.press('Control+z');
  await p.keyboard.press('Control+z');
  await p.keyboard.press('Control+z');
  assert.equal(await doc(), 'fn main() {}');
  await p.keyboard.press('Control+y');
  assert.equal(await doc(), 'fn main() {\n    \n}');

  // selection and deletion
  await set('one two three', 0);
  await p.keyboard.press('Control+Shift+ArrowRight');
  assert.deepEqual(await sel(), [[0, 3]]);
  await p.keyboard.press('Backspace');
  assert.equal(await doc(), ' two three');
  await p.keyboard.press('End');
  await p.keyboard.press('Control+Backspace');
  assert.equal(await doc(), ' two ');

  // several cursors: next occurrence, then typing everywhere
  await set('a.x\nb.x\nc.x', 2);
  await p.keyboard.press('Control+d');
  await p.keyboard.press('Control+d');
  await p.keyboard.press('Control+d');
  assert.equal((await sel()).length, 3);
  await p.keyboard.type('y');
  assert.equal(await doc(), 'a.y\nb.y\nc.y');

  // lines: move, copy, comment, indent
  await set('first\nsecond', 0);
  await p.keyboard.press('Alt+ArrowDown');
  assert.equal(await doc(), 'second\nfirst');
  await p.keyboard.press('Control+/');
  assert.equal(await doc(), 'second\n// first');
  await p.keyboard.press('Control+/');
  assert.equal(await doc(), 'second\nfirst');
  await p.keyboard.press('Tab');
  assert.equal(await doc(), 'second\n    first');

  // find and replace
  await set('cat bat cat', 0);
  await p.keyboard.press('Control+f');
  await p.keyboard.type('cat');
  await p.fill('.cm-search [name=replace]', 'dog');
  await p.click('.cm-search [name=all]');
  assert.equal(await doc(), 'dog bat dog');

  // highlighting and the click position
  await set('let s = "x"; // note\n', 0);
  assert.ok(await p.$('.tok-keyword'), 'keywords are highlighted');
  assert.ok(await p.$('.tok-string') && await p.$('.tok-comment'));
  const box = await p.evaluate(() => { const c = view.coordsAtPos(4); return { x: c.left + 1, y: (c.top + c.bottom) / 2 }; });
  await p.mouse.click(box.x, box.y);
  assert.equal((await sel())[0][1], 4);

  // a long file stays quick: only the viewport is in the DOM
  const big = Array.from({ length: 20000 }, (_, i) => `let line${i} = ${i}; // filler`).join('\n');
  await set(big, 0);
  const lines = await p.evaluate(() => document.querySelectorAll('.cm-content > .cm-line').length);
  assert.ok(lines < 400, `${lines} lines drawn`);
  const ms = await p.evaluate(() => { const t = performance.now(); view.scrollDOM.scrollTop = 200000; view.render(); return performance.now() - t; });
  assert.ok(ms < 200, `scrolling took ${ms} ms`);
  await p.keyboard.press('Control+End');
  assert.equal((await sel())[0][1], big.length);

  assert.deepEqual(errors, []);
  console.log('view: all tests passed');
  await b.close(); server.close();
})().catch(e => { console.error(e); process.exit(1); });
