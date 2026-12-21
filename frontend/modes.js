// IDE modes: one window that behaves like the matching JetBrains product. A mode sets the accent colour, the tool
// buttons in the title bar and the view that opens first. The mode follows the project's files until the user picks one.
//
// - `MODES`: the modes, the files that select each one and the view it starts in.
// - `detect(names)`: the mode for a folder's top level file names.
// - `applyMode(id)`: applies a mode to the window.

const BUILD = ['Build (Ctrl+F9)', 'build.build', 'Build'];
const TERMINAL = ['Terminal (Alt+F12)', 'view.terminal', 'Terminal'];
const INSPECT = ['Inspect code (Ctrl+Alt+Shift+I)', 'code.inspect', 'Inspect'];
const TYPES = ['Type hierarchy (Ctrl+H)', 'hierarchy.types', 'Hierarchy'];
const PREVIEW = ['Web preview', 'view.preview', 'Preview'];
const DATABASE = ['Database', 'db.view', 'Database'];
const NOTEBOOK = ['Open notebook', 'notebook.open', 'Notebook'];
const TESTS = ['Run all tests', 'test.runAll', 'Tests'];
const COVERAGE = ['Run all with coverage', 'test.coverageAll', 'Coverage'];
const PROFILE = ['Profile (Instruments)', 'profile.start', 'Profile'];
const SANITIZE = ['Run with a sanitizer', 'run.sanitizer', 'Sanitize'];
const ARCHIVE = ['Archive (release build)', 'build.release', 'Archive'];
const DEVICES = ['Devices and simulators', 'device.list', 'Devices'];

export const MODES = {
  java: { name: 'Java, Kotlin, Scala, Groovy', like: 'IntelliJ IDEA', accent: '#3574f0', files: ['pom.xml', 'build.gradle', 'build.gradle.kts', 'build.sbt', '*.java', '*.kt', '*.scala', '*.groovy'], tools: [BUILD, TYPES, INSPECT] },
  web: { name: 'Web', like: 'WebStorm', accent: '#07c3f2', files: ['package.json', 'index.html', 'tsconfig.json'], tools: [PREVIEW, TERMINAL] },
  python: { name: 'Python', like: 'PyCharm', accent: '#21d789', files: ['pyproject.toml', 'requirements.txt', 'setup.py', '*.py'], tools: [TERMINAL, INSPECT, DATABASE] },
  rust: { name: 'Rust', like: 'RustRover', accent: '#ff5a2c', files: ['Cargo.toml', '*.rs'], tools: [BUILD, TYPES, TERMINAL] },
  c: { name: 'C', like: 'CLion', accent: '#14c9b4', files: ['*.c'], tools: [BUILD, TERMINAL, INSPECT] },
  cpp: { name: 'C++', like: 'CLion', accent: '#0fa89a', files: ['CMakeLists.txt', 'compile_commands.json', '*.cpp', '*.cc'], tools: [BUILD, TYPES, INSPECT] },
  go: { name: 'Go', like: 'GoLand', accent: '#5b8cff', files: ['go.mod'], tools: [BUILD, TERMINAL] },
  dotnet: { name: '.NET', like: 'Rider', accent: '#c90f5e', files: ['global.json', '*.sln', '*.csproj'], tools: [BUILD, TYPES, DATABASE] },
  php: { name: 'PHP', like: 'PhpStorm', accent: '#b74af7', files: ['composer.json', '*.php'], tools: [PREVIEW, DATABASE] },
  ruby: { name: 'Ruby', like: 'RubyMine', accent: '#fc3b50', files: ['Gemfile', '*.rb'], tools: [TERMINAL, DATABASE] },
  data: { name: 'Data', like: 'DataGrip', accent: '#9775f8', files: ['*.sql'], view: 'db.view', tools: [DATABASE] },
  android: { name: 'Android', like: 'Android Studio', accent: '#3ddc84', files: ['AndroidManifest.xml', 'local.properties'], tools: [BUILD, DEVICES, PROFILE] },
  apple: { name: 'Swift and Objective-C', like: 'AppCode', accent: '#21a1ff', files: ['Package.swift', '*.swift', '*.m', '*.mm', '*.xcodeproj'], tools: [BUILD, DEVICES, PROFILE, SANITIZE, COVERAGE, ARCHIVE] },
  science: { name: 'Data science', like: 'DataSpell', accent: '#3ddbb5', files: ['environment.yml', '*.ipynb', '*.r', '*.jl'], tools: [NOTEBOOK, DATABASE, TERMINAL] },
  qa: { name: 'Test automation', like: 'Aqua', accent: '#8a5cf6', files: ['playwright.config.ts', 'playwright.config.js', 'cypress.config.ts', 'cypress.config.js', 'wdio.conf.js'], tools: [TESTS, COVERAGE, TERMINAL] },
  docs: { name: 'Documentation', like: 'Writerside', accent: '#e2498a', files: ['writerside.cfg', 'mkdocs.yml', 'book.toml', '*.md'], tools: [PREVIEW] },
};

export function detect(names) {
  const has = (f) => (f.startsWith('*') ? names.some((n) => n.endsWith(f.slice(1))) : names.includes(f));
  const order = ['android', 'rust', 'go', 'dotnet', 'php', 'ruby', 'apple', 'java', 'cpp', 'qa', 'science', 'python', 'web', 'c', 'data', 'docs'];
  return order.find((id) => MODES[id].files.some(has)) || 'java';
}

export function applyMode(id) {
  const mode = MODES[id] || MODES.java;
  document.documentElement.style.setProperty('--mode-accent', mode.accent);
  const select = document.querySelector('#mode-select');
  if (select) select.title = `${mode.name} mode, laid out like ${mode.like}`;
}

export function startModes(run) {
  const bar = document.querySelector('#titlebar');
  if (!bar) return;
  const select = document.createElement('select');
  select.id = 'mode-select';
  select.setAttribute('aria-label', 'IDE mode');
  select.append(new Option('Auto', 'auto'), ...Object.entries(MODES).map(([id, m]) => new Option(`${m.name} (${m.like})`, id)));
  const tools = document.createElement('div');
  tools.id = 'run-widget';
  const button = (label, title, command, text) => {
    const b = document.createElement('button');
    b.textContent = text;
    b.title = title;
    b.setAttribute('aria-label', label);
    b.onclick = () => run(command);
    return b;
  };
  const own = document.createElement('span');
  own.id = 'mode-tools';
  const toolsFor = (id) => own.replaceChildren(...MODES[id].tools.map(([title, command, label]) => button(label, title, command, label)));
  tools.append(
    select,
    own,
    button('Run configurations', 'Run configurations (Alt+Shift+F10)', 'run.configurations', 'Run…'),
    button('Run', 'Run (Shift+F10)', 'build.run', '▶'),
    button('Debug', 'Debug (Shift+F9)', 'debug.start', '🐞'),
    button('Search everywhere', 'Search everywhere (Shift Shift)', 'nav.searchEverywhere', '⌕'),
  );
  bar.append(tools);
  const files = () => [...document.querySelectorAll('[data-view="explorer"] [data-path]')].map((n) => n.dataset.path.split(/[\\/]/).pop());
  const saved = () => localStorage.getItem('cascade-ide.mode') || 'auto';
  const refresh = () => {
    const id = MODES[saved()] ? saved() : detect(files());
    applyMode(id);
    if (own.dataset.mode !== id) {
      own.dataset.mode = id;
      toolsFor(id);
    }
    select.value = saved();
  };
  select.onchange = () => {
    localStorage.setItem('cascade-ide.mode', select.value);
    refresh();
    const view = MODES[select.value]?.view;
    if (view) run(view);
  };
  const tree = document.querySelector('[data-view="explorer"]');
  if (tree) new MutationObserver(refresh).observe(tree, { childList: true, subtree: true });
  refresh();
}
