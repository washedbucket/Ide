// Cascade editor: one namespace in the shape the IDE imports (state, view, commands, language, search, autocomplete,
// lint, tags and the extras), so `import * as CM from './cascade-editor/index.js'` replaces the outside bundle.

import * as stateMod from './state.js';
import * as viewMod from './view.js';
import * as C from './commands.js';
import * as L from './language.js';
import * as K from './complete.js';
import * as X from './extras.js';

const { EditorSelection } = stateMod;

// Commands the IDE binds that need the pieces above together.
const more = {
  insertBlankLine: view => { const s = view.state; view.dispatch(s.changeByRange(r => { const line = s.doc.lineAt(r.head), indent = /^\s*/.exec(line.text)[0]; return { changes: { from: line.to, insert: '\n' + indent }, range: EditorSelection.cursor(line.to + 1 + indent.length) }; })); return true; },
  transposeChars: view => { const s = view.state, r = s.selection.main; if (!r.empty || r.head === 0) return false; const at = r.head === s.doc.lineAt(r.head).to ? r.head - 1 : r.head; if (at < 1) return false; view.dispatch({ changes: { from: at - 1, to: at + 1, insert: s.sliceDoc(at, at + 1) + s.sliceDoc(at - 1, at) }, selection: EditorSelection.cursor(at + 1) }); return true; },
  toggleBlockComment: view => {
    const s = view.state, tokens = s.facet(C.commentTokens), block = tokens.block; if (!block) return C.toggleComment(view);
    const r = s.selection.main, text = s.sliceDoc(r.from, r.to);
    if (text.startsWith(block.open) && text.endsWith(block.close)) view.dispatch({ changes: [{ from: r.from, to: r.from + block.open.length }, { from: r.to - block.close.length, to: r.to }] });
    else view.dispatch({ changes: [{ from: r.from, insert: block.open + ' ' }, { from: r.to, insert: ' ' + block.close }] });
    return true;
  },
  selectParentSyntax: view => {
    // Grows the selection to the next enclosing bracket pair, then to the whole line, then to the document.
    const s = view.state, r = s.selection.main, t = s.doc.toString();
    let depth = 0;
    for (let i = r.from - 1; i >= 0; i--) {
      if (')]}'.includes(t[i])) depth++;
      else if ('([{'.includes(t[i])) { if (depth) depth--; else { const m = C.matchBrackets(s, i + 1); if (m && m.end && m.end.from >= r.to) { const from = i + 1, to = m.end.from; const pick = from === r.from && to === r.to ? EditorSelection.range(i, to + 1) : EditorSelection.range(from, to); view.dispatch({ selection: EditorSelection.create([pick]) }); return true; } } }
    }
    const line = s.doc.lineAt(r.from);
    view.dispatch({ selection: r.from === line.from && r.to === line.to ? EditorSelection.single(0, s.doc.length) : EditorSelection.single(line.from, line.to) });
    return true;
  },
  indentSelection: view => {
    const s = view.state, changes = [];
    for (const r of s.selection.ranges) for (let n = s.doc.lineAt(r.from).number; n <= s.doc.lineAt(r.to).number; n++) {
      const line = s.doc.line(n), want = L.getIndentation({ state: s, unit: L.getIndentUnit(s) }, line.from);
      if (want === null || want === undefined) continue;
      const cur = /^\s*/.exec(line.text)[0], ind = ' '.repeat(want);
      if (cur !== ind) changes.push({ from: line.from, to: line.from + cur.length, insert: ind });
    }
    if (changes.length) view.dispatch({ changes, userEvent: 'indent' });
    return true;
  },
  cursorMatchingBracket: view => { const m = C.matchBrackets(view.state, view.state.selection.main.head); if (!m || !m.end) return false; view.dispatch({ selection: EditorSelection.single(m.end.to), scrollIntoView: true }); return true; },
};

export const state = stateMod;
export const view = { ...viewMod, lineNumbers: C.lineNumbers, highlightActiveLineGutter: C.highlightActiveLineGutter, highlightSpecialChars: C.highlightSpecialChars, drawSelection: C.drawSelection, dropCursor: C.dropCursor, rectangularSelection: C.rectangularSelection, crosshairCursor: C.crosshairCursor, highlightActiveLine: C.highlightActiveLine, gutter: C.gutter, highlightWhitespace: C.highlightWhitespace, highlightTrailingWhitespace: C.highlightTrailingWhitespace };
export const commands = { ...C, ...more };
export const language = { ...L, bracketMatching: C.bracketMatching };
export const search = { search: C.search, searchKeymap: C.searchKeymap, openSearchPanel: C.openSearchPanel, closeSearchPanel: C.closeSearchPanel, highlightSelectionMatches: C.highlightSelectionMatches, selectSelectionMatches: C.selectSelectionMatches, selectNextOccurrence: C.selectNextOccurrence, gotoLine: C.gotoLine, findNext: C.findNext, findPrevious: C.findPrevious, replaceNext: C.replaceNext, replaceAll: C.replaceAll };
export const autocomplete = { autocompletion: K.autocompletion, completionKeymap: K.completionKeymap, closeBrackets: K.closeBrackets, closeBracketsKeymap: K.closeBracketsKeymap, startCompletion: K.startCompletion, closeCompletion: K.closeCompletion, acceptCompletion: K.acceptCompletion, snippet: K.snippet, completionStatus: K.completionStatus, currentCompletions: K.currentCompletions, selectedCompletion: K.selectedCompletion, CompletionContext: K.CompletionContext, completeFromList: K.completeFromList };
export const lint = { setDiagnostics: K.setDiagnostics, lintGutter: K.lintGutter, lintKeymap: K.lintKeymap, openLintPanel: K.openLintPanel, closeLintPanel: K.closeLintPanel, nextDiagnostic: K.nextDiagnostic, diagnosticCount: K.diagnosticCount, forEachDiagnostic: K.forEachDiagnostic, linter: K.linter };
export const tags = L.tags;
export const MergeView = X.MergeView;
export const Chunk = X.Chunk;
export const showMinimap = X.showMinimap;
export const indentationMarkers = X.indentationMarkers;
export const MODES = X.MODES;
// Language loaders by id; the IDE adds its own (http) and falls back to the rule tokenizer for the rest.
export const LANGS = {};
