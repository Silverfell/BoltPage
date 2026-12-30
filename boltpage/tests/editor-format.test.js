import test from 'node:test';
import assert from 'node:assert/strict';
import { toggleWrap, withoutAppKeys } from '../src/editor-format.js';
import { EditorState, defaultKeymap, historyKeymap } from '../src/assets/vendor/codemirror/codemirror.min.js';

test('CodeMirror gives up the keys of the format commands, and no others', () => {
    const all = [...defaultKeymap, ...historyKeymap];
    const kept = withoutAppKeys(all);
    const keys = (bindings) => bindings.flatMap(b => [b.key, b.mac]).filter(Boolean)
        .map(key => key.toLowerCase().split('-').sort().join('-'));
    // Bold, Italic, Insert Link, Strikethrough.
    for (const key of ['b-mod', 'i-mod', 'mod-shift-u', 'k-mod-shift']) {
        assert.equal(keys(kept).includes(key), false, key);
    }
    assert.equal(all.length - kept.length, 3);
});

/** `text` with the selection in [brackets], after toggling `marker`. */
function toggled(text, marker) {
    const anchor = text.indexOf('[');
    const head = text.indexOf(']') - 1;
    const state = EditorState.create({ doc: text.replace(/[[\]]/g, ''), selection: { anchor, head } });
    const after = state.update(toggleWrap(state, marker, marker)).state;
    const { from, to } = after.selection.main;
    return `${after.sliceDoc(0, from)}[${after.sliceDoc(from, to)}]${after.sliceDoc(to)}`;
}

test('a format command wraps the selection and unwraps it again', () => {
    for (const marker of ['**', '*', '~~']) {
        assert.equal(toggled('a [one] b', marker), `a ${marker}[one]${marker} b`);
        assert.equal(toggled(`a ${marker}[one]${marker} b`, marker), 'a [one] b');
        assert.equal(toggled(`a [${marker}one${marker}] b`, marker), 'a [one] b');
        assert.equal(toggled('a [] b', marker), `a ${marker}[]${marker} b`);
    }
});

test('italic and bold go together', () => {
    assert.equal(toggled('**[one]**', '*'), '***[one]***');
    assert.equal(toggled('[**one**]', '*'), '*[**one**]*');
    assert.equal(toggled('***[one]***', '*'), '**[one]**');
    assert.equal(toggled('*[one]*', '**'), '***[one]***');
    assert.equal(toggled('***[one]***', '**'), '*[one]*');
});
