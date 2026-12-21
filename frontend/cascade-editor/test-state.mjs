// Tests for the editor's state half: run with `node ide/ui/cascade-editor/test-state.mjs`.

import assert from 'node:assert/strict';
import { Text, ChangeSet, EditorState, EditorSelection, StateField, StateEffect, Compartment, Facet, Transaction } from './state.js';

const doc = Text.of(['hello', 'world', '']);
assert.equal(doc.length, 12);
assert.equal(doc.lineAt(6).number, 2);
assert.equal(doc.sliceString(3, 8), 'lo\nwo');
assert.equal(doc.replace(5, 6, ' ').toString(), 'hello world\n');

// changes, mapping, inverting and composing
const cs = ChangeSet.of([{ from: 0, insert: 'A' }, { from: 5, to: 6, insert: '--' }], 12);
assert.equal(cs.apply(doc).toString(), 'Ahello--world\n');
assert.equal(cs.mapPos(6), 8);
assert.equal(cs.mapPos(0), 0);
assert.equal(cs.mapPos(0, 1), 1);
assert.equal(cs.invert(doc).apply(cs.apply(doc)).toString(), doc.toString());
const next = ChangeSet.of([{ from: 1, to: 6, insert: 'HEY' }], cs.newLength);
const both = cs.compose(next);
assert.equal(both.apply(doc).toString(), next.apply(cs.apply(doc)).toString());
for (let trial = 0; trial < 300; trial++) {
  // Random compositions agree with applying one after the other.
  const base = Text.of([...Array(1 + (trial % 4))].map((_, i) => 'line' + i + 'x'.repeat(trial % 7)));
  const rnd = (n) => Math.floor(Math.random() * (n + 1));
  const mk = (len) => { const a = rnd(len), b = a + rnd(len - a); return ChangeSet.of([{ from: a, to: b, insert: Math.random() < .5 ? 'zz' : '' }], len); };
  const c1 = mk(base.length), mid = c1.apply(base), c2 = mk(mid.length);
  assert.equal(c1.compose(c2).apply(base).toString(), c2.apply(mid).toString(), `trial ${trial}`);
}

// transactions, fields, effects, compartments and facets
const bump = StateEffect.define();
const count = StateField.define({ create: () => 0, update: (v, tr) => v + tr.effects.filter(e => e.is(bump)).length + (tr.docChanged ? 10 : 0) });
const tabs = new Compartment();
const names = Facet.define({ combine: v => v.join(',') });
let state = EditorState.create({ doc: 'abc', extensions: [count, tabs.of(EditorState.tabSize.of(2)), names.of('x'), names.of('y')] });
assert.equal(state.tabSize, 2);
assert.equal(state.facet(names), 'x,y');
let tr = state.update({ changes: { from: 3, insert: 'd' }, effects: bump.of(null), userEvent: 'input.type' });
assert.ok(tr.isUserEvent('input'));
state = tr.state;
assert.equal(state.doc.toString(), 'abcd');
assert.equal(state.field(count), 11);
assert.equal(state.selection.main.head, 0);
state = state.update({ effects: tabs.reconfigure(EditorState.tabSize.of(8)) }).state;
assert.equal(state.tabSize, 8);
assert.equal(state.field(count), 11);

// selections merge and follow changes
const sel = EditorSelection.create([EditorSelection.range(1, 3), EditorSelection.range(2, 5), EditorSelection.cursor(9)]);
assert.equal(sel.ranges.length, 2);
state = EditorState.create({ doc: 'one two', selection: EditorSelection.create([EditorSelection.cursor(3), EditorSelection.cursor(7)]) });
state = state.update(state.replaceSelection('!')).state;
assert.equal(state.doc.toString(), 'one! two!');
assert.deepEqual(state.selection.ranges.map(r => r.head), [4, 9]);
const byRange = state.changeByRange(r => ({ changes: { from: r.from, insert: '<>' }, range: EditorSelection.cursor(r.from + 1) }));
state = state.update(byRange).state;
assert.equal(state.doc.toString(), 'one!<> two!<>');
assert.deepEqual(state.selection.ranges.map(r => r.head), [5, 12]);
assert.equal(state.wordAt(1).to, 3);
void Transaction;
console.log('state: all tests passed');
