// Cascade's terminal: a VT100/xterm-compatible emulator drawn with the DOM. It keeps the parts of xterm.js's API the
// IDE uses (buffer, markers, decorations, link providers, OSC handlers, fit and search addons), so the terminal
// code above it reads the same.

const STYLE = `
.xterm { position: relative; width: 100%; height: 100%; overflow: hidden; outline: none; cursor: text; }
.xterm .xt-viewport { position: absolute; inset: 0; overflow-y: auto; overflow-x: hidden; }
.xterm .xt-screen { position: absolute; left: 0; top: 0; right: 0; pointer-events: none; }
.xterm .xt-row { white-space: pre; overflow: hidden; }
.xterm .xt-row span { display: inline-block; }
.xterm .xt-deco { position: absolute; pointer-events: auto; }
.xterm textarea { position: absolute; left: -9999px; top: 0; width: 1px; height: 1px; opacity: 0; resize: none; }
.xterm .xt-cursor-blink { animation: xt-blink 1s step-end infinite; }
@keyframes xt-blink { 50% { background: transparent !important; color: inherit !important; } }
.xterm .xt-link { text-decoration: underline; cursor: pointer; }
`;

let styled = false;

const ANSI = ['#000000', '#cd3131', '#0dbc79', '#e5e510', '#2472c8', '#bc3fbc', '#11a8cd', '#e5e5e5', '#666666', '#f14c4c', '#23d18b', '#f5f543', '#3b8eea', '#d670d6', '#29b8db', '#ffffff'];
const PALETTE = (() => {
  const p = ANSI.slice();
  const v = [0, 95, 135, 175, 215, 255];
  for (let r = 0; r < 6; r++) for (let g = 0; g < 6; g++) for (let b = 0; b < 6; b++) p.push(`rgb(${v[r]},${v[g]},${v[b]})`);
  for (let i = 0; i < 24; i++) p.push(`rgb(${8 + i * 10},${8 + i * 10},${8 + i * 10})`);
  return p;
})();

// DEC special graphics, for box drawing in full-screen programs.
const DEC = { '`': '◆', a: '▒', f: '°', g: '±', j: '┘', k: '┐', l: '┌', m: '└', n: '┼', o: '⎺', p: '⎻', q: '─', r: '⎼', s: '⎽', t: '├', u: '┤', v: '┴', w: '┬', x: '│', y: '≤', z: '≥', '{': 'π', '|': '≠', '}': '£', '~': '·' };

function width(cp) {
  if (cp < 0x300) return 1;
  if ((cp >= 0x300 && cp <= 0x36f) || (cp >= 0x1ab0 && cp <= 0x1aff) || (cp >= 0x1dc0 && cp <= 0x1dff) || (cp >= 0x20d0 && cp <= 0x20ff) || (cp >= 0xfe00 && cp <= 0xfe0f) || (cp >= 0xfe20 && cp <= 0xfe2f) || cp === 0x200b || cp === 0x200c || cp === 0x200d) return 0;
  if ((cp >= 0x1100 && cp <= 0x115f) || (cp >= 0x2e80 && cp <= 0xa4cf && cp !== 0x303f) || (cp >= 0xac00 && cp <= 0xd7a3) || (cp >= 0xf900 && cp <= 0xfaff) || (cp >= 0xfe30 && cp <= 0xfe4f) || (cp >= 0xff00 && cp <= 0xff60) || (cp >= 0xffe0 && cp <= 0xffe6) || (cp >= 0x1f300 && cp <= 0x1f64f) || (cp >= 0x1f900 && cp <= 0x1f9ff) || (cp >= 0x20000 && cp <= 0x3fffd)) return 2;
  return 1;
}

// Cell attributes are interned: each line holds small ids into this table.
const ATTRS = [{ fg: -1, bg: -1, flags: 0 }];
const ATTR_IDS = new Map([['-1|-1|0', 0]]);
const F = { bold: 1, dim: 2, italic: 4, underline: 8, blink: 16, inverse: 32, hidden: 64, strike: 128 };

function attrId(fg, bg, flags) {
  const key = `${fg}|${bg}|${flags}`;
  let id = ATTR_IDS.get(key);
  if (id === undefined) {
    id = ATTRS.length;
    ATTRS.push({ fg, bg, flags });
    ATTR_IDS.set(key, id);
  }
  return id;
}

class Line {
  constructor(cols, attr = 0) {
    this.chars = new Array(cols).fill(' ');
    this.attrs = new Uint32Array(cols).fill(attr);
    this.isWrapped = false;
  }

  get length() {
    return this.chars.length;
  }

  resize(cols, attr) {
    const n = this.chars.length;
    if (cols < n) {
      this.chars.length = cols;
      this.attrs = this.attrs.slice(0, cols);
    } else if (cols > n) {
      for (let i = n; i < cols; i++) this.chars.push(' ');
      const a = new Uint32Array(cols).fill(attr);
      a.set(this.attrs);
      this.attrs = a;
    }
  }

  translateToString(trimRight = false, start = 0, end = this.chars.length) {
    let s = '';
    for (let i = Math.max(0, start); i < Math.min(end, this.chars.length); i++) s += this.chars[i];
    return trimRight ? s.replace(/\s+$/, '') : s;
  }
}

class Buffer {
  constructor(cols, rows, scrollback) {
    this.cols = cols;
    this.rows = rows;
    this.scrollback = scrollback;
    this.lines = [];
    for (let i = 0; i < rows; i++) this.lines.push(new Line(cols));
    this.ybase = 0;
    this.ydisp = 0;
    this.x = 0;
    this.y = 0;
    this.top = 0;
    this.bottom = rows - 1;
    this.saved = null;
  }
}

function facade(b) {
  return {
    get length() {
      return b.lines.length;
    },
    get baseY() {
      return b.ybase;
    },
    get viewportY() {
      return b.ydisp;
    },
    get cursorX() {
      return Math.min(b.x, b.cols - 1);
    },
    get cursorY() {
      return b.y;
    },
    getLine: (y) => b.lines[y],
  };
}

const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

export class Terminal {
  constructor(options = {}) {
    this.options = options;
    this.cols = 80;
    this.rows = 24;
    this.theme = { background: '#1e1e1e', foreground: '#cccccc', cursor: '#ffffff', selectionBackground: 'rgba(80,140,255,0.35)', ...(options.theme || {}) };
    this.normal = new Buffer(this.cols, this.rows, options.scrollback ?? 1000);
    this.alt = null;
    this.buf = this.normal;
    this.buffer = { active: facade(this.normal) };
    this.attr = 0;
    this.cur = { fg: -1, bg: -1, flags: 0 };
    this.modes = { appCursor: false, wrap: true, cursor: true, bracketed: false, mouse: 0, sgrMouse: false, insert: false, origin: false, appKeypad: false };
    this.charset = null;
    this.wrapPending = false;
    this.last = ' ';
    this.state = 0;
    this.params = '';
    this.osc = '';
    this.listeners = { data: [], title: [], selection: [] };
    this.oscHandlers = new Map();
    this.markers = [];
    this.decorations = [];
    this.linkProviders = [];
    this.keyHandler = null;
    this.selection = null;
    this.dirty = false;
    this.parser = { registerOscHandler: (id, fn) => (this.oscHandlers.set(id, fn), { dispose: () => this.oscHandlers.delete(id) }) };
  }

  // --- events and API -------------------------------------------------------------------------------------------
  onData(fn) {
    this.listeners.data.push(fn);
    return { dispose: () => (this.listeners.data = this.listeners.data.filter((f) => f !== fn)) };
  }

  onTitleChange(fn) {
    this.listeners.title.push(fn);
    return { dispose: () => (this.listeners.title = this.listeners.title.filter((f) => f !== fn)) };
  }

  onSelectionChange(fn) {
    this.listeners.selection.push(fn);
    return { dispose: () => (this.listeners.selection = this.listeners.selection.filter((f) => f !== fn)) };
  }

  emit(data) {
    for (const f of this.listeners.data) f(data);
  }

  loadAddon(addon) {
    addon.activate(this);
  }

  attachCustomKeyEventHandler(fn) {
    this.keyHandler = fn;
  }

  registerLinkProvider(p) {
    this.linkProviders.push(p);
    return { dispose: () => (this.linkProviders = this.linkProviders.filter((x) => x !== p)) };
  }

  registerMarker(offset = 0) {
    const b = this.normal;
    const marker = { line: b.ybase + b.y + offset, isDisposed: false, dispose: () => ((marker.isDisposed = true), (marker.line = -1)) };
    if (this.buf === this.normal) this.markers.push(marker);
    else marker.line = -1;
    return marker;
  }

  registerDecoration(opts) {
    if (!opts.marker || opts.marker.line < 0) return undefined;
    const d = { marker: opts.marker, x: opts.x || 0, width: opts.width || 1, node: null, renders: [], onRender: (cb) => d.renders.push(cb), dispose: () => (d.node?.remove(), (this.decorations = this.decorations.filter((x) => x !== d))) };
    this.decorations.push(d);
    this.schedule();
    return d;
  }

  focus() {
    this.textarea?.focus();
  }

  clear() {
    const b = this.buf;
    const line = b.lines[b.ybase + b.y];
    b.lines = [line];
    for (let i = 1; i < b.rows; i++) b.lines.push(new Line(b.cols));
    b.ybase = b.ydisp = 0;
    b.y = 0;
    for (const m of this.markers) m.dispose();
    this.markers = [];
    for (const d of this.decorations) d.node?.remove();
    this.decorations = [];
    this.selection = null;
    this.schedule();
  }

  scrollToLine(line) {
    const b = this.buf;
    b.ydisp = Math.max(0, Math.min(b.ybase, line));
    this.syncScroll();
    this.schedule();
  }

  scrollToBottom() {
    this.scrollToLine(this.buf.ybase);
  }

  paste(text) {
    let t = text.replace(/\r?\n/g, '\r');
    if (this.modes.bracketed) t = '\x1b[200~' + t.replace(/\x1b\[20[01]~/g, '') + '\x1b[201~';
    this.emit(t);
  }

  hasSelection() {
    const s = this.selection;
    return !!s && (s.a.y !== s.b.y || s.a.x !== s.b.x);
  }

  getSelection() {
    if (!this.hasSelection()) return '';
    let [a, b] = this.ordered();
    const lines = this.buf.lines;
    let out = '';
    for (let y = a.y; y <= b.y; y++) {
      const line = lines[y];
      if (!line) break;
      const s = line.translateToString(true, y === a.y ? a.x : 0, y === b.y ? b.x : line.length);
      out += (y > a.y && !line.isWrapped ? '\n' : '') + s;
    }
    return out;
  }

  ordered() {
    const { a, b } = this.selection;
    return a.y < b.y || (a.y === b.y && a.x <= b.x) ? [a, b] : [b, a];
  }

  dispose() {
    this.disposed = true;
    this.resizeObserver?.disconnect();
    this.element?.remove();
  }

  // --- DOM ------------------------------------------------------------------------------------------------------
  open(host) {
    if (!styled) {
      const s = document.createElement('style');
      s.textContent = STYLE;
      document.head.append(s);
      styled = true;
    }
    const root = (this.element = document.createElement('div'));
    root.className = 'xterm';
    root.style.background = this.theme.background;
    root.style.color = this.theme.foreground;
    root.style.fontFamily = this.options.fontFamily || 'monospace';
    root.style.fontSize = (this.options.fontSize || 13) + 'px';
    this.viewport = document.createElement('div');
    this.viewport.className = 'xt-viewport';
    this.spacer = document.createElement('div');
    this.viewport.append(this.spacer);
    this.screen = document.createElement('div');
    this.screen.className = 'xt-screen';
    this.textarea = document.createElement('textarea');
    this.textarea.setAttribute('aria-label', 'Terminal input');
    this.textarea.autocapitalize = 'off';
    this.textarea.spellcheck = false;
    root.append(this.viewport, this.screen, this.textarea);
    host.append(root);
    this.measure();
    this.viewport.addEventListener('scroll', () => {
      const y = Math.round(this.viewport.scrollTop / this.rowH);
      if (y !== this.buf.ydisp) {
        this.buf.ydisp = Math.max(0, Math.min(this.buf.ybase, y));
        this.schedule();
      }
    });
    root.addEventListener('wheel', (e) => this.wheel(e), { passive: false });
    root.addEventListener('mousedown', (e) => this.mouseDown(e));
    root.addEventListener('contextmenu', (e) => {
      if (this.options.rightClickSelectsWord) this.selectWord(this.cellAt(e));
    });
    this.textarea.addEventListener('keydown', (e) => this.keyDown(e));
    this.textarea.addEventListener('input', (e) => {
      if (e.isComposing) return;
      const v = this.textarea.value;
      this.textarea.value = '';
      if (v) this.typed(v);
    });
    this.textarea.addEventListener('compositionend', () => {
      const v = this.textarea.value;
      this.textarea.value = '';
      if (v) this.typed(v);
    });
    this.textarea.addEventListener('paste', (e) => {
      if (e.defaultPrevented) return;
      e.preventDefault();
      const text = e.clipboardData?.getData('text/plain');
      if (text) this.paste(text);
    });
    this.textarea.addEventListener('focus', () => ((this.focused = true), this.schedule()));
    this.textarea.addEventListener('blur', () => ((this.focused = false), this.schedule()));
    this.schedule();
  }

  measure() {
    const probe = document.createElement('span');
    probe.textContent = 'W'.repeat(50);
    probe.style.visibility = 'hidden';
    probe.style.position = 'absolute';
    this.element.append(probe);
    const r = probe.getBoundingClientRect();
    probe.remove();
    this.cellW = r.width / 50 || 8;
    this.rowH = Math.ceil((this.options.fontSize || 13) * 1.2);
  }

  cellAt(e) {
    const r = this.screen.getBoundingClientRect();
    const x = Math.max(0, Math.min(this.cols - 1, Math.floor((e.clientX - r.left) / this.cellW)));
    const row = Math.max(0, Math.min(this.rows - 1, Math.floor((e.clientY - r.top) / this.rowH)));
    return { x, y: this.buf.ydisp + row, row };
  }

  schedule() {
    if (this.dirty || !this.screen || this.disposed) return;
    this.dirty = true;
    requestAnimationFrame(() => {
      this.dirty = false;
      if (!this.disposed) this.render();
    });
  }

  syncScroll() {
    if (!this.viewport) return;
    const b = this.buf;
    this.spacer.style.height = b.lines.length * this.rowH + 'px';
    const want = b.ydisp * this.rowH;
    if (Math.abs(this.viewport.scrollTop - want) >= this.rowH / 2) this.viewport.scrollTop = want;
  }

  color(c, fallback) {
    if (c < 0) return fallback;
    if (c >= 0x1000000) return '#' + (c & 0xffffff).toString(16).padStart(6, '0');
    return PALETTE[c] || fallback;
  }

  style(id, selected, cursor) {
    const a = ATTRS[id];
    let fg = this.color(a.fg, this.theme.foreground);
    let bg = this.color(a.bg, '');
    if (a.flags & F.bold && a.fg >= 0 && a.fg < 8) fg = PALETTE[a.fg + 8];
    if (a.flags & F.inverse) [fg, bg] = [bg || this.theme.background, fg];
    if (selected) bg = this.theme.selectionBackground;
    if (cursor) [fg, bg] = [this.theme.background, this.theme.cursor];
    let s = '';
    if (fg !== this.theme.foreground) s += `color:${fg};`;
    if (bg) s += `background:${bg};`;
    if (a.flags & F.bold) s += 'font-weight:bold;';
    if (a.flags & F.italic) s += 'font-style:italic;';
    if (a.flags & F.dim) s += 'opacity:.6;';
    if (a.flags & F.hidden) s += 'color:transparent;';
    const deco = [a.flags & F.underline ? 'underline' : '', a.flags & F.strike ? 'line-through' : ''].filter(Boolean).join(' ');
    if (deco) s += `text-decoration:${deco};`;
    return s;
  }

  render() {
    const b = this.buf;
    const rows = this.screen;
    while (rows.childElementCount < this.rows) {
      const r = document.createElement('div');
      r.className = 'xt-row';
      r.style.height = r.style.lineHeight = this.rowH + 'px';
      rows.append(r);
    }
    while (rows.childElementCount > this.rows) rows.lastElementChild.remove();
    const sel = this.hasSelection() ? this.ordered() : null;
    const showCursor = this.modes.cursor && b.ydisp === b.ybase;
    for (let row = 0; row < this.rows; row++) {
      const y = b.ydisp + row;
      const line = b.lines[y];
      const el = rows.children[row];
      if (!line) {
        el.textContent = '';
        continue;
      }
      let html = '';
      let run = '';
      let runStyle = null;
      const flush = () => {
        if (run) html += runStyle ? `<span style="${runStyle}">${esc(run)}</span>` : esc(run);
        run = '';
      };
      for (let x = 0; x < line.length; x++) {
        const ch = line.chars[x];
        if (ch === '') continue;
        const selected = sel && (y > sel[0].y || (y === sel[0].y && x >= sel[0].x)) && (y < sel[1].y || (y === sel[1].y && x < sel[1].x));
        const isCursor = showCursor && y === b.ybase + b.y && x === Math.min(b.x, this.cols - 1);
        const st = this.style(line.attrs[x], selected, isCursor && this.focused);
        if (isCursor) {
          flush();
          const cls = this.focused ? (this.options.cursorBlink ? ' class="xt-cursor-blink"' : '') : '';
          const outline = this.focused ? '' : `outline:1px solid ${this.theme.cursor};outline-offset:-1px;`;
          html += `<span${cls} style="${st}${outline}">${esc(ch)}</span>`;
          runStyle = null;
          continue;
        }
        if (st !== (runStyle || '')) {
          flush();
          runStyle = st || null;
        }
        run += ch;
      }
      flush();
      el.innerHTML = html;
    }
    this.syncScroll();
    for (const d of this.decorations) {
      if (d.marker.line < 0) {
        d.node?.remove();
        continue;
      }
      if (!d.node) {
        d.node = document.createElement('div');
        d.node.className = 'xt-deco';
        this.element.append(d.node);
        for (const cb of d.renders) cb(d.node);
      }
      const row = d.marker.line - b.ydisp;
      d.node.style.display = row >= 0 && row < this.rows ? '' : 'none';
      d.node.style.top = row * this.rowH + 'px';
      d.node.style.left = d.x * this.cellW + 'px';
      d.node.style.width = d.width * this.cellW + 'px';
      d.node.style.height = this.rowH + 'px';
    }
    if (this.textarea && showCursor) {
      this.textarea.style.top = b.y * this.rowH + 'px';
    }
  }

  // --- input ----------------------------------------------------------------------------------------------------
  typed(text) {
    this.scrollToBottom();
    this.emit(text);
  }

  keyDown(e) {
    if (this.keyHandler) {
      const r = this.keyHandler(e);
      if (r === false || e.defaultPrevented) return;
    }
    if (e.isComposing || e.keyCode === 229) return;
    const mod = 1 + (e.shiftKey ? 1 : 0) + (e.altKey ? 2 : 0) + (e.ctrlKey ? 4 : 0);
    const csi = (final, n) => (mod > 1 ? `\x1b[${n || 1};${mod}${final}` : n ? `\x1b[${n}${final}` : `\x1b[${final}`);
    const cursor = (c) => (mod > 1 ? `\x1b[1;${mod}${c}` : this.modes.appCursor ? `\x1bO${c}` : `\x1b[${c}`);
    const tilde = (n) => (mod > 1 ? `\x1b[${n};${mod}~` : `\x1b[${n}~`);
    const keys = {
      Enter: e.altKey ? '\x1b\r' : '\r',
      Backspace: e.ctrlKey ? '\x08' : e.altKey ? '\x1b\x7f' : '\x7f',
      Tab: e.shiftKey ? '\x1b[Z' : '\t',
      Escape: '\x1b',
      ArrowUp: cursor('A'),
      ArrowDown: cursor('B'),
      ArrowRight: cursor('C'),
      ArrowLeft: cursor('D'),
      Home: cursor('H'),
      End: cursor('F'),
      Insert: tilde(2),
      Delete: tilde(3),
      PageUp: tilde(5),
      PageDown: tilde(6),
      F1: mod > 1 ? csi('P') : '\x1bOP',
      F2: mod > 1 ? csi('Q') : '\x1bOQ',
      F3: mod > 1 ? csi('R') : '\x1bOR',
      F4: mod > 1 ? csi('S') : '\x1bOS',
      F5: tilde(15),
      F6: tilde(17),
      F7: tilde(18),
      F8: tilde(19),
      F9: tilde(20),
      F10: tilde(21),
      F11: tilde(23),
      F12: tilde(24),
    };
    if (e.shiftKey && !e.ctrlKey && (e.key === 'PageUp' || e.key === 'PageDown')) {
      e.preventDefault();
      this.scrollToLine(this.buf.ydisp + (e.key === 'PageUp' ? -this.rows : this.rows));
      return;
    }
    let out = keys[e.key];
    if (out === undefined && e.key.length === 1) {
      if (e.ctrlKey && !e.altKey && !e.metaKey) {
        const c = e.key.toUpperCase().charCodeAt(0);
        if (c >= 64 && c <= 95) out = String.fromCharCode(c - 64);
        else if (e.key === ' ' || e.key === '2') out = '\x00';
        else if (e.key === '/' || e.key === '7') out = '\x1f';
      } else if (e.altKey && !e.ctrlKey && !e.metaKey) out = '\x1b' + e.key;
    }
    if (out === undefined) return;
    e.preventDefault();
    this.typed(out);
  }

  wheel(e) {
    const lines = Math.round(e.deltaY / this.rowH) || Math.sign(e.deltaY);
    if (this.modes.mouse && !e.shiftKey) {
      e.preventDefault();
      const c = this.cellAt(e);
      for (let i = 0; i < Math.min(5, Math.abs(lines)); i++) this.mouseReport(lines < 0 ? 64 : 65, c.x, c.row, true);
      return;
    }
    if (this.buf === this.alt) {
      e.preventDefault();
      const k = lines < 0 ? 'A' : 'B';
      this.emit((this.modes.appCursor ? `\x1bO${k}` : `\x1b[${k}`).repeat(Math.min(5, Math.abs(lines))));
    }
  }

  mouseReport(button, x, y, press) {
    if (this.modes.sgrMouse) this.emit(`\x1b[<${button};${x + 1};${y + 1}${press ? 'M' : 'm'}`);
    else if (x < 223 && y < 223) this.emit('\x1b[M' + String.fromCharCode(32 + (press ? button : 3), 33 + x, 33 + y));
  }

  mouseDown(e) {
    if (e.target.closest('.xt-deco')) return;
    if (e.target === this.viewport && e.offsetX > this.viewport.clientWidth) return;
    setTimeout(() => this.focus());
    const start = this.cellAt(e);
    if (this.modes.mouse && !e.shiftKey) {
      e.preventDefault();
      this.mouseReport(e.button, start.x, start.row, true);
      const move = (m) => this.modes.mouse >= 1002 && m.buttons && this.mouseReport(32 + e.button, this.cellAt(m).x, this.cellAt(m).row, true);
      const up = (u) => {
        const c = this.cellAt(u);
        this.mouseReport(e.button, c.x, c.row, false);
        removeEventListener('mousemove', move);
        removeEventListener('mouseup', up);
      };
      addEventListener('mousemove', move);
      addEventListener('mouseup', up);
      return;
    }
    if (e.button !== 0) return;
    e.preventDefault();
    if (e.detail === 2) return this.selectWord(start);
    if (e.detail >= 3) return this.select({ x: 0, y: start.y }, { x: this.cols, y: start.y });
    this.selection = { a: { x: start.x, y: start.y }, b: { x: start.x, y: start.y } };
    this.schedule();
    const move = (m) => {
      const c = this.cellAt(m);
      const r = this.screen.getBoundingClientRect();
      if (m.clientY < r.top) this.scrollToLine(this.buf.ydisp - 1);
      if (m.clientY > r.bottom) this.scrollToLine(this.buf.ydisp + 1);
      this.selection.b = { x: c.x + (m.clientX > r.left + (c.x + 0.5) * this.cellW ? 1 : 0), y: c.y };
      this.schedule();
    };
    const up = (u) => {
      removeEventListener('mousemove', move);
      removeEventListener('mouseup', up);
      if (this.hasSelection()) return this.selectionChanged();
      this.selection = null;
      this.schedule();
      this.clickLink(this.cellAt(u), u);
    };
    addEventListener('mousemove', move);
    addEventListener('mouseup', up);
  }

  select(a, b) {
    this.selection = { a, b };
    this.schedule();
    this.selectionChanged();
  }

  selectWord(c) {
    const line = this.buf.lines[c.y];
    if (!line) return;
    const word = (ch) => /[\w.\-/~:@%+]/.test(ch);
    let a = c.x;
    let b = c.x;
    while (a > 0 && word(line.chars[a - 1])) a--;
    while (b < line.length && word(line.chars[b])) b++;
    if (a === b) b++;
    this.select({ x: a, y: c.y }, { x: b, y: c.y });
  }

  selectionChanged() {
    for (const f of this.listeners.selection) f();
  }

  clickLink(c, e) {
    for (const p of this.linkProviders) {
      p.provideLinks(c.y + 1, (links) => {
        for (const l of links || []) {
          const s = l.range.start;
          const en = l.range.end;
          const pos = (y, x) => (y - 1) * 100000 + x - 1;
          const at = c.y * 100000 + c.x;
          if (at >= pos(s.y, s.x) && at <= pos(en.y, en.x)) return l.activate(e, l.text);
        }
      });
    }
  }

  // --- output ---------------------------------------------------------------------------------------------------
  write(data) {
    if (typeof data !== 'string') data = new TextDecoder().decode(data);
    for (const ch of data) this.feed(ch);
    this.schedule();
  }

  feed(ch) {
    const c = ch.codePointAt(0);
    switch (this.state) {
      case 0:
        if (c === 0x1b) this.state = 1;
        else if (c < 0x20 || c === 0x7f) this.control(c);
        else this.print(ch, c);
        return;
      case 1:
        this.escape(ch);
        return;
      case 2:
        if (c >= 0x40 && c <= 0x7e) {
          this.state = 0;
          this.csi(this.params, ch);
        } else if (c === 0x1b) this.state = 1;
        else if (c < 0x20) this.control(c);
        else this.params += ch;
        return;
      case 3:
        if (c === 7) this.endOsc();
        else if (c === 0x1b) this.state = 4;
        else if (this.osc.length < 1 << 20) this.osc += ch;
        return;
      case 4:
        if (ch === '\\') this.endOsc();
        else {
          this.state = 1;
          this.escape(ch);
        }
        return;
      case 5:
        if (c === 0x1b) this.state = 6;
        else if (c === 7) this.state = 0;
        return;
      case 6:
        this.state = ch === '\\' ? 0 : 5;
        return;
      case 7:
        this.state = 0;
        if (this.params === '(') this.charset = ch === '0' ? DEC : null;
        return;
    }
  }

  control(c) {
    const b = this.buf;
    switch (c) {
      case 7:
        return;
      case 8:
        if (b.x > 0) b.x = Math.min(b.x, this.cols) - 1;
        this.wrapPending = false;
        return;
      case 9:
        b.x = Math.min(this.cols - 1, (Math.floor(b.x / 8) + 1) * 8);
        return;
      case 10:
      case 11:
      case 12:
        this.lineFeed();
        return;
      case 13:
        b.x = 0;
        this.wrapPending = false;
        return;
    }
  }

  escape(ch) {
    this.state = 0;
    const b = this.buf;
    switch (ch) {
      case '[':
        this.state = 2;
        this.params = '';
        return;
      case ']':
        this.state = 3;
        this.osc = '';
        return;
      case 'P':
      case 'X':
      case '^':
      case '_':
        this.state = 5;
        return;
      case '(':
      case ')':
      case '*':
      case '+':
        this.state = 7;
        this.params = ch;
        return;
      case '7':
        b.saved = { x: b.x, y: b.y, attr: this.attr, cur: { ...this.cur } };
        return;
      case '8':
        if (b.saved) {
          ({ x: b.x, y: b.y, attr: this.attr } = b.saved);
          this.cur = { ...b.saved.cur };
        }
        return;
      case 'D':
        this.lineFeed();
        return;
      case 'E':
        b.x = 0;
        this.lineFeed();
        return;
      case 'M':
        if (b.y === b.top) this.scrollDown(1);
        else if (b.y > 0) b.y--;
        return;
      case 'c':
        this.reset();
        return;
      case '=':
        this.modes.appKeypad = true;
        return;
      case '>':
        this.modes.appKeypad = false;
        return;
    }
  }

  reset() {
    this.normal = new Buffer(this.cols, this.rows, this.options.scrollback ?? 1000);
    this.buf = this.normal;
    this.alt = null;
    this.buffer.active = facade(this.normal);
    this.attr = 0;
    this.cur = { fg: -1, bg: -1, flags: 0 };
    this.modes = { appCursor: false, wrap: true, cursor: true, bracketed: false, mouse: 0, sgrMouse: false, insert: false, origin: false, appKeypad: false };
    for (const m of this.markers) m.dispose();
    this.markers = [];
  }

  endOsc() {
    this.state = 0;
    const i = this.osc.indexOf(';');
    const id = parseInt(i < 0 ? this.osc : this.osc.slice(0, i), 10);
    const data = i < 0 ? '' : this.osc.slice(i + 1);
    if (id === 0 || id === 2) for (const f of this.listeners.title) f(data);
    const h = this.oscHandlers.get(id);
    if (h) h(data);
  }

  print(ch, c) {
    const b = this.buf;
    if (this.charset && DEC[ch]) ch = DEC[ch];
    const w = width(c);
    if (w === 0) {
      const line = b.lines[b.ybase + b.y];
      const x = Math.max(0, Math.min(b.x, this.cols) - 1);
      if (line && line.chars[x] !== '') line.chars[x] += ch;
      return;
    }
    if (this.wrapPending || b.x + w > this.cols) {
      if (this.modes.wrap) {
        b.x = 0;
        this.lineFeed();
        b.lines[b.ybase + b.y].isWrapped = true;
      } else b.x = this.cols - w;
      this.wrapPending = false;
    }
    const line = b.lines[b.ybase + b.y];
    if (this.modes.insert) {
      line.chars.splice(b.x, 0, ...Array(w).fill(' '));
      line.chars.length = this.cols;
      line.attrs.copyWithin(b.x + w, b.x, this.cols - w);
    }
    line.chars[b.x] = ch;
    line.attrs[b.x] = this.attr;
    if (w === 2 && b.x + 1 < this.cols) {
      line.chars[b.x + 1] = '';
      line.attrs[b.x + 1] = this.attr;
    }
    b.x += w;
    this.last = ch;
    if (b.x >= this.cols) {
      b.x = this.cols;
      this.wrapPending = true;
    }
  }

  lineFeed() {
    const b = this.buf;
    this.wrapPending = false;
    if (b.y === b.bottom) this.scrollUp(1);
    else if (b.y < this.rows - 1) b.y++;
  }

  blank() {
    return new Line(this.cols, attrId(-1, this.cur.bg, 0));
  }

  scrollUp(n) {
    const b = this.buf;
    for (let i = 0; i < n; i++) {
      if (b.top === 0 && b.bottom === this.rows - 1 && b === this.normal) {
        const follow = b.ydisp === b.ybase;
        b.lines.push(this.blank());
        b.ybase++;
        if (follow) b.ydisp = b.ybase;
        const extra = b.lines.length - this.rows - b.scrollback;
        if (extra > 0) {
          b.lines.splice(0, extra);
          b.ybase -= extra;
          b.ydisp = Math.max(0, b.ydisp - extra);
          for (const m of this.markers) {
            m.line -= extra;
            if (m.line < 0) m.dispose();
          }
          this.markers = this.markers.filter((m) => m.line >= 0);
          if (this.selection) {
            this.selection.a.y -= extra;
            this.selection.b.y -= extra;
          }
        }
      } else {
        b.lines.splice(b.ybase + b.top, 1);
        b.lines.splice(b.ybase + b.bottom, 0, this.blank());
      }
    }
  }

  scrollDown(n) {
    const b = this.buf;
    for (let i = 0; i < n; i++) {
      b.lines.splice(b.ybase + b.bottom, 1);
      b.lines.splice(b.ybase + b.top, 0, this.blank());
    }
  }

  eraseLine(line, from, to) {
    const a = attrId(-1, this.cur.bg, 0);
    for (let x = Math.max(0, from); x < Math.min(to, line.length); x++) {
      line.chars[x] = ' ';
      line.attrs[x] = a;
    }
  }

  setMode(params, on) {
    const priv = params.startsWith('?');
    for (const p of (priv ? params.slice(1) : params).split(';').map(Number)) {
      if (!priv) {
        if (p === 4) this.modes.insert = on;
        continue;
      }
      switch (p) {
        case 1:
          this.modes.appCursor = on;
          break;
        case 6:
          this.modes.origin = on;
          break;
        case 7:
          this.modes.wrap = on;
          break;
        case 25:
          this.modes.cursor = on;
          break;
        case 47:
        case 1047:
        case 1049:
          this.altScreen(on, p === 1049);
          break;
        case 1000:
        case 1002:
        case 1003:
          this.modes.mouse = on ? p : 0;
          break;
        case 1006:
          this.modes.sgrMouse = on;
          break;
        case 2004:
          this.modes.bracketed = on;
          break;
      }
    }
  }

  altScreen(on, saveCursor) {
    if (on === (this.buf === this.alt)) return;
    if (on) {
      if (saveCursor) this.normal.saved = { x: this.normal.x, y: this.normal.y, attr: this.attr, cur: { ...this.cur } };
      this.alt = new Buffer(this.cols, this.rows, 0);
      this.alt.x = this.normal.x;
      this.alt.y = this.normal.y;
      this.buf = this.alt;
    } else {
      this.buf = this.normal;
      this.alt = null;
      if (saveCursor && this.normal.saved) ({ x: this.normal.x, y: this.normal.y } = this.normal.saved);
    }
    this.buffer.active = facade(this.buf);
    this.selection = null;
  }

  sgr(params) {
    const p = params === '' ? [0] : params.split(/[;:]/).map((v) => (v === '' ? 0 : Number(v)));
    const cur = this.cur;
    for (let i = 0; i < p.length; i++) {
      const v = p[i];
      if (v === 0) {
        cur.fg = cur.bg = -1;
        cur.flags = 0;
      } else if (v === 1) cur.flags |= F.bold;
      else if (v === 2) cur.flags |= F.dim;
      else if (v === 3) cur.flags |= F.italic;
      else if (v === 4) cur.flags |= F.underline;
      else if (v === 5 || v === 6) cur.flags |= F.blink;
      else if (v === 7) cur.flags |= F.inverse;
      else if (v === 8) cur.flags |= F.hidden;
      else if (v === 9) cur.flags |= F.strike;
      else if (v === 22) cur.flags &= ~(F.bold | F.dim);
      else if (v === 23) cur.flags &= ~F.italic;
      else if (v === 24) cur.flags &= ~F.underline;
      else if (v === 25) cur.flags &= ~F.blink;
      else if (v === 27) cur.flags &= ~F.inverse;
      else if (v === 28) cur.flags &= ~F.hidden;
      else if (v === 29) cur.flags &= ~F.strike;
      else if (v >= 30 && v <= 37) cur.fg = v - 30;
      else if (v === 39) cur.fg = -1;
      else if (v >= 40 && v <= 47) cur.bg = v - 40;
      else if (v === 49) cur.bg = -1;
      else if (v >= 90 && v <= 97) cur.fg = v - 90 + 8;
      else if (v >= 100 && v <= 107) cur.bg = v - 100 + 8;
      else if (v === 38 || v === 48) {
        let color = -1;
        if (p[i + 1] === 5) {
          color = p[i + 2] & 255;
          i += 2;
        } else if (p[i + 1] === 2) {
          // 38;2;r;g;b, or 38:2::r:g:b with an empty color space id
          const rest = p.length - i - 2 >= 4 && params.includes(':') ? 1 : 0;
          const [r, g, bl] = [p[i + 2 + rest], p[i + 3 + rest], p[i + 4 + rest]];
          color = 0x1000000 | ((r & 255) << 16) | ((g & 255) << 8) | (bl & 255);
          i += 4 + rest;
        }
        if (v === 38) cur.fg = color;
        else cur.bg = color;
      }
    }
    this.attr = attrId(cur.fg, cur.bg, cur.flags);
  }

  csi(raw, final) {
    const b = this.buf;
    const priv = raw.startsWith('?') || raw.startsWith('>') || raw.startsWith('=') ? raw[0] : '';
    const body = priv ? raw.slice(1) : raw;
    if (/[^\d;:]/.test(body) && final !== 'q' && final !== 'p') return;
    const n = body.split(';').map((v) => parseInt(v, 10));
    const p0 = (d = 1) => (Number.isFinite(n[0]) && n[0] > 0 ? n[0] : d);
    const p1 = (d = 1) => (Number.isFinite(n[1]) && n[1] > 0 ? n[1] : d);
    const line = () => b.lines[b.ybase + b.y];
    const clampX = () => (b.x = Math.max(0, Math.min(this.cols - 1, b.x)));
    this.wrapPending = false;
    switch (final) {
      case 'A':
        b.y = Math.max(b.y >= b.top ? b.top : 0, b.y - p0());
        clampX();
        return;
      case 'B':
        b.y = Math.min(b.y <= b.bottom ? b.bottom : this.rows - 1, b.y + p0());
        clampX();
        return;
      case 'C':
      case 'a':
        b.x = Math.min(this.cols - 1, b.x + p0());
        return;
      case 'D':
        b.x = Math.max(0, Math.min(b.x, this.cols - 1) - p0());
        return;
      case 'E':
        b.x = 0;
        b.y = Math.min(this.rows - 1, b.y + p0());
        return;
      case 'F':
        b.x = 0;
        b.y = Math.max(0, b.y - p0());
        return;
      case 'G':
      case '`':
        b.x = Math.min(this.cols - 1, p0() - 1);
        return;
      case 'd':
        b.y = Math.min(this.rows - 1, p0() - 1);
        return;
      case 'H':
      case 'f': {
        const off = this.modes.origin ? b.top : 0;
        b.y = Math.min(this.modes.origin ? b.bottom : this.rows - 1, off + p0() - 1);
        b.x = Math.min(this.cols - 1, p1() - 1);
        return;
      }
      case 'J': {
        const mode = n[0] || 0;
        const y0 = b.ybase + b.y;
        if (mode === 0) {
          this.eraseLine(line(), b.x, this.cols);
          for (let y = y0 + 1; y < b.ybase + this.rows; y++) this.eraseLine(b.lines[y], 0, this.cols);
        } else if (mode === 1) {
          this.eraseLine(line(), 0, b.x + 1);
          for (let y = b.ybase; y < y0; y++) this.eraseLine(b.lines[y], 0, this.cols);
        } else if (mode === 2) {
          for (let y = b.ybase; y < b.ybase + this.rows; y++) {
            this.eraseLine(b.lines[y], 0, this.cols);
            b.lines[y].isWrapped = false;
          }
        } else if (mode === 3 && b === this.normal) {
          b.lines.splice(0, b.ybase);
          for (const m of this.markers) m.line = m.line - b.ybase;
          this.markers = this.markers.filter((m) => (m.line < 0 && m.dispose(), m.line >= 0));
          b.ybase = b.ydisp = 0;
        }
        return;
      }
      case 'K': {
        const mode = n[0] || 0;
        if (mode === 0) this.eraseLine(line(), b.x, this.cols);
        else if (mode === 1) this.eraseLine(line(), 0, b.x + 1);
        else this.eraseLine(line(), 0, this.cols);
        return;
      }
      case 'L':
        if (b.y < b.top || b.y > b.bottom) return;
        for (let i = 0; i < p0(); i++) {
          b.lines.splice(b.ybase + b.bottom, 1);
          b.lines.splice(b.ybase + b.y, 0, this.blank());
        }
        return;
      case 'M':
        if (b.y < b.top || b.y > b.bottom) return;
        for (let i = 0; i < p0(); i++) {
          b.lines.splice(b.ybase + b.y, 1);
          b.lines.splice(b.ybase + b.bottom, 0, this.blank());
        }
        return;
      case 'P': {
        const l = line();
        const k = Math.min(p0(), this.cols - b.x);
        l.chars.splice(b.x, k);
        for (let i = 0; i < k; i++) l.chars.push(' ');
        l.attrs.copyWithin(b.x, b.x + k);
        l.attrs.fill(attrId(-1, this.cur.bg, 0), this.cols - k);
        return;
      }
      case '@': {
        const l = line();
        const k = Math.min(p0(), this.cols - b.x);
        l.chars.splice(b.x, 0, ...Array(k).fill(' '));
        l.chars.length = this.cols;
        l.attrs.copyWithin(b.x + k, b.x, this.cols - k);
        l.attrs.fill(this.attr, b.x, b.x + k);
        return;
      }
      case 'X':
        this.eraseLine(line(), b.x, b.x + p0());
        return;
      case 'S':
        this.scrollUp(p0());
        return;
      case 'T':
        if (!priv) this.scrollDown(p0());
        return;
      case 'b':
        for (let i = 0; i < Math.min(p0(), 65535); i++) this.print(this.last, this.last.codePointAt(0));
        return;
      case 'r':
        if (priv) return;
        b.top = Math.max(0, p0() - 1);
        b.bottom = Math.min(this.rows - 1, p1(this.rows) - 1);
        if (b.top >= b.bottom) {
          b.top = 0;
          b.bottom = this.rows - 1;
        }
        b.x = 0;
        b.y = this.modes.origin ? b.top : 0;
        return;
      case 'm':
        if (!priv) this.sgr(body);
        return;
      case 'h':
        this.setMode(raw, true);
        return;
      case 'l':
        this.setMode(raw, false);
        return;
      case 'n':
        if (n[0] === 6) this.emit(`\x1b[${b.y + 1};${Math.min(b.x, this.cols - 1) + 1}R`);
        else if (n[0] === 5) this.emit('\x1b[0n');
        return;
      case 'c':
        if (priv === '>') this.emit('\x1b[>0;276;0c');
        else if (!priv) this.emit('\x1b[?1;2c');
        return;
      case 's':
        if (!priv) b.saved = { x: b.x, y: b.y, attr: this.attr, cur: { ...this.cur } };
        return;
      case 'u':
        if (!priv && b.saved) {
          ({ x: b.x, y: b.y, attr: this.attr } = b.saved);
          this.cur = { ...b.saved.cur };
        }
        return;
    }
  }

  resize(cols, rows) {
    cols = Math.max(2, cols | 0);
    rows = Math.max(1, rows | 0);
    if (cols === this.cols && rows === this.rows) return;
    for (const b of [this.normal, this.alt]) {
      if (!b) continue;
      for (const l of b.lines) l.resize(cols, 0);
      if (rows > b.rows) {
        // Bring back scrollback lines first, then add blank ones at the bottom.
        const back = b === this.normal ? Math.min(b.ybase, rows - b.rows) : 0;
        b.ybase -= back;
        b.y += back;
        while (b.lines.length < b.ybase + rows) b.lines.push(new Line(cols));
      } else if (rows < b.rows) {
        const cut = Math.max(0, b.y - rows + 1);
        if (b === this.normal) b.ybase += cut;
        else b.lines.splice(0, cut);
        b.y -= cut;
        b.lines.length = Math.min(b.lines.length, b.ybase + rows);
      }
      b.cols = cols;
      b.rows = rows;
      b.top = 0;
      b.bottom = rows - 1;
      b.ydisp = b.ybase;
      b.x = Math.min(b.x, cols - 1);
      b.y = Math.min(b.y, rows - 1);
    }
    this.cols = cols;
    this.rows = rows;
    this.schedule();
  }
}

export class FitAddon {
  activate(term) {
    this.term = term;
  }

  fit() {
    const t = this.term;
    const host = t.element?.parentElement;
    if (!host || !host.clientWidth || !host.clientHeight) return;
    t.measure();
    const scrollbar = 14;
    t.resize(Math.floor((host.clientWidth - scrollbar) / t.cellW), Math.floor(host.clientHeight / t.rowH));
  }
}

export class SearchAddon {
  activate(term) {
    this.term = term;
    this.listeners = [];
  }

  onDidChangeResults(fn) {
    this.listeners.push(fn);
  }

  clearDecorations() {
    this.term.selection = null;
    this.term.schedule();
    for (const f of this.listeners) f(undefined);
  }

  matches(text, opts) {
    const b = this.term.buf;
    const out = [];
    if (!text) return out;
    let re;
    try {
      re = new RegExp(opts.regex ? text : text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), opts.caseSensitive ? 'g' : 'gi');
    } catch {
      return out;
    }
    for (let y = 0; y < b.lines.length; y++) {
      if (b.lines[y].isWrapped) continue;
      let end = y;
      let s = b.lines[y].translateToString();
      while (b.lines[end + 1]?.isWrapped) s += b.lines[++end].translateToString();
      re.lastIndex = 0;
      let m;
      while ((m = re.exec(s)) && out.length < 10000) {
        if (!m[0].length) {
          re.lastIndex++;
          continue;
        }
        const cols = this.term.cols;
        const at = (o) => ({ x: o % cols, y: y + Math.floor(o / cols) });
        out.push({ a: at(m.index), b: at(m.index + m[0].length) });
      }
      y = end;
    }
    return out;
  }

  find(text, opts, back) {
    const t = this.term;
    const all = this.matches(text, opts);
    if (!all.length) {
      t.selection = null;
      t.schedule();
      for (const f of this.listeners) f({ resultIndex: -1, resultCount: 0 });
      return false;
    }
    const cur = t.hasSelection() ? t.ordered()[0] : { x: back ? t.cols : -1, y: back ? t.buf.ydisp + t.rows : t.buf.ydisp - 1 };
    const after = (m) => m.a.y > cur.y || (m.a.y === cur.y && m.a.x > cur.x);
    const before = (m) => m.a.y < cur.y || (m.a.y === cur.y && m.a.x < cur.x);
    let i = back ? all.findLastIndex(before) : all.findIndex(after);
    if (i < 0) i = back ? all.length - 1 : 0;
    const m = all[i];
    t.selection = { a: { ...m.a }, b: { ...m.b } };
    if (m.a.y < t.buf.ydisp || m.a.y >= t.buf.ydisp + t.rows) t.scrollToLine(m.a.y - Math.floor(t.rows / 2));
    t.schedule();
    for (const f of this.listeners) f({ resultIndex: i, resultCount: all.length });
    return true;
  }

  findNext(text, opts = {}) {
    return this.find(text, opts, false);
  }

  findPrevious(text, opts = {}) {
    return this.find(text, opts, true);
  }
}
