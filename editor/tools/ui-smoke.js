// This is a smoke test for the editor user interface. It serves the `ui` folder from a small local HTTP server, opens it in Chromium through Playwright, loads fixture files, and runs the editor commands listed in the configuration. It records errors raised by the page and fails when they look like real bugs. Expected mock failures are filtered out.
//
//
// - Module lookup: Playwright is loaded from `PLAYWRIGHT_MODULE` when it is set. The browser path comes from `CHROMIUM` when it is set.
// - Fixtures: the fixture folder is the second command line argument, or `CASCADE_IDE_FIXTURES`. It must contain `config.json` (commands) and `languages.json`.
// - Static server: maps request paths to files under `ui`, sets content types, and serves `index.html` for `/`.
// - Mock replies: a table of canned responses for backend calls, so the page can start without the real backend.
// - Command run: opens a file, then runs each command from the config except a list of commands that would quit, close, commit or push.
// - Error filter: keeps page errors that are TypeError, ReferenceError or "is not a function" and drops the expected mock messages.

const fs = require('fs');
const http = require('http');
const path = require('path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const root = path.join(__dirname, '..', 'ui');
const fx = process.argv[2] || process.env.CASCADE_IDE_FIXTURES;
if (!fx) {
  console.error('usage: CASCADE_IDE_FIXTURES=dir cargo test dump_ui_fixtures -- --ignored && node tools/ui-smoke.js dir');
  process.exit(2);
}
const types = { '.js': 'text/javascript', '.html': 'text/html', '.css': 'text/css', '.json': 'application/json', '.svg': 'image/svg+xml', '.wasm': 'application/wasm' };
const server = http.createServer((req, res) => {
  const p = path.join(root, decodeURIComponent(req.url.split('?')[0]) === '/' ? 'index.html' : decodeURIComponent(req.url.split('?')[0]));
  fs.readFile(p, (e, b) => { if (e) { res.writeHead(404); return res.end(); } res.writeHead(200, { 'Content-Type': types[path.extname(p)] || 'application/octet-stream' }); res.end(b); });
}).listen(0, async () => {
  const port = server.address().port;
  const browser = await chromium.launch(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : {});
  const page = await browser.newPage();
  const errors = [];
  let current = 'startup';
  page.on('framenavigated', (f) => f === page.mainFrame() && current !== 'startup' && errors.push(`[${current}] MAIN NAV ${f.url()}`));
  page.on('pageerror', (e) => errors.push(`[${current}] ${e.message}\n${(e.stack || '').split('\n').slice(1, 3).join('\n')}`));
  page.on('console', (m) => m.type() === 'error' && errors.push(`[${current}] console: ${m.text()}`));
  page.on('requestfailed', (r) => errors.push(`[${current}] request failed ${r.url()}`));
  page.on('response', (r) => r.status() === 404 && errors.push(`[${current}] 404 ${r.url()}`));
  const config = fs.readFileSync(path.join(fx, 'config.json'), 'utf8');
  const languages = fs.readFileSync(path.join(fx, 'languages.json'), 'utf8');
  await page.addInitScript(({ config, languages }) => {
    const cfg = JSON.parse(config);
    const langs = JSON.parse(languages);
    const replies = {
      get_config: cfg, get_languages: langs, startup_ms: 5, initial_folder: '/proj', project_files: ['/proj/main.rs', '/proj/src/lib.rs'], git_status: null,
      open_workspace: { root: '/proj', name: 'proj', build_system: 'Cargo', branch: 'main' },
      read_file: { text: ["use std::collections::HashMap;", "", "struct Point { x: i32, y: i32 }", "", "impl Point {", "    fn len(&self) -> i32 {", "        self.x + self.y", "    }", "}", "", "fn main() {", "    let p = Point { x: 1, y: 2 };", "    println!(\"{}\", p.len());", "}", ""].join(String.fromCharCode(10)), language: 'rust', language_name: 'Rust' },
      analyze_file: { problems: [], symbols: [] }, word_at_offset: 'main', hover: null, definition: [], references: [], inlay_hints: [], semantic_tokens: [], code_lenses: [], editorconfig_props: {},
      git_head_text: null, vcs_blame: [], complete: null, lsp_signature: null, tests_results: [], local_history_list: [],
      symbol_kinds: [], extensions_list: [], db_sources: { sources: [], errors: [] }, db_drivers: [], app_logs: [], terminal_shells: [], recovery_list: [],
      settings_get: null, lsp_servers: [], mw_services: [], credential_list: [], scratch_list: [], run_configs: [], tests_discover: [], dev_status: null,
    };
    window.__calls = [];
    window.__TAURI__ = {
      core: { invoke: async (cmd, args) => { window.__calls.push(cmd); if (cmd in replies) return replies[cmd]; throw `mock: ${cmd} unavailable`; }, convertFileSrc: (p) => p },
      event: { listen: async () => () => {}, emit: async () => {} },
      window: { getCurrentWindow: () => ({ setTitle: async () => {}, onCloseRequested: async () => () => {} }) },
    };
  }, { config, languages });
  await page.goto(`http://127.0.0.1:${port}/index.html`);
  await page.waitForTimeout(2500);
  const openFile = async () => { try { await page.evaluate(async () => { const { hooks } = await import('/core.js'); await hooks.openFile('/proj/main.rs', 12, 9, 0); }); } catch (e) { errors.push('[open] ' + e.message); } };
  await openFile();
  await page.waitForTimeout(500);
  const ids = JSON.parse(config).commands.map((c) => c[0]);
  const skip = new Set(['git.push', 'git.commit', 'app.quit', 'window.close', 'file.newWindow', 'file.openInNewWindow', 'window.detachEditor', 'view.reload', 'app.reload']);
  for (const id of ids) {
    if (skip.has(id)) continue;
    current = id;
    await openFile();
    try { await page.evaluate(async (id) => { const { hooks } = await import('/core.js'); try { const r = hooks.runCommandBase(id); if (r && r.catch) r.catch((e) => console.error(`rejected ${id}: ${(e && e.stack) || e}`)); } catch (e) { console.error(`threw ${id}: ${e.stack || e}`); } }, id); } catch (e) { errors.push(`[${id}] navigated/closed: ${e.message.split('\n')[0]}`); await page.waitForTimeout(2500); }
    await page.waitForTimeout(60);
    if (process.env.DEEP) for (let i = 0; i < 4; i++) { try { await page.keyboard.press('Enter'); await page.waitForTimeout(80); } catch {} }
    try { for (let i = 0; i < 3; i++) await page.keyboard.press('Escape');
    await page.evaluate(() => { const d = document.getElementById('dialog'); if (d) d.hidden = true; const m = document.getElementById('menu'); if (m) m.hidden = true; document.querySelectorAll('.quick-doc').forEach((x) => x.remove()); }); } catch {}
  }
  current = 'end';
  try { console.log('invoke calls:', await page.evaluate(() => window.__calls.length), 'distinct:', await page.evaluate(() => new Set(window.__calls).size)); } catch (e) { console.log('calls unknown', e.message); }
  console.log('rejections seen:', errors.filter((e) => /rejected/.test(e)).length);
  for (const e of errors.filter((x) => /404|request failed/.test(x))) console.log('NET', e);
  const filtered = errors.filter((e) => !/mock: .* unavailable/.test(e) || /TypeError|ReferenceError|is not a function|undefined/.test(e));
  console.log(`errors: ${filtered.length}`);
  for (const e of [...new Set(filtered)].slice(0, 80)) console.log('---\n' + e);
  await browser.close();
  server.close();
  process.exitCode = filtered.filter((e) => !/favicon|404 \(Not Found\)|navigated\/closed/.test(e)).length ? 1 : 0;
});
