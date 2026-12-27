import test from 'node:test';
import assert from 'node:assert/strict';

import { kindFromPath, matchForSearchHit, matchesShortcut, platformShortcuts } from '../src/shared.js';

const key = (k, mods = {}) => ({ key: k, ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, ...mods });
const modW = { key: 'w', ctrl: true };

test('the shortcut modifier is Cmd on a Mac and Ctrl elsewhere', () => {
    assert.equal(matchesShortcut(key('w', { metaKey: true }), modW, true), true);
    assert.equal(matchesShortcut(key('w', { ctrlKey: true }), modW, true), false);
    assert.equal(matchesShortcut(key('w', { ctrlKey: true }), modW, false), true);
    assert.equal(matchesShortcut(key('w', { metaKey: true }), modW, false), false);
    assert.equal(matchesShortcut(key('w', { ctrlKey: true, metaKey: true }), modW, true), false);
    assert.equal(matchesShortcut(key('W', { metaKey: true, shiftKey: true }), modW, true), false);
    assert.equal(matchesShortcut(key('Escape'), { key: 'escape' }, true), true);
});

test('shortcut labels follow the platform', () => {
    assert.equal(platformShortcuts('Export HTML (Ctrl+Shift+E)', true), 'Export HTML (⌘⇧E)');
    assert.equal(platformShortcuts('Find (Ctrl+F)', true), 'Find (⌘F)');
    assert.equal(platformShortcuts('Find (Ctrl+F)', false), 'Find (Ctrl+F)');
});

test('every Markdown extension the app claims is Markdown', () => {
    for (const ext of ['md', 'markdown', 'mdown', 'mkd', 'MKDN']) {
        assert.equal(kindFromPath(`/a/b.${ext}`), 'markdown');
    }
});

test('a search hit finds the match its line describes', () => {
    const contexts = [
        { before: 'Intro ', after: '\nUsage\nRun the ' },
        { before: 'Run the ', after: ' with --fast now\nSee ' },
        { before: 'See ', after: ' docs' },
    ];
    // Markup and link targets are in the source lines only.
    const lines = ['# Intro setup', 'Run the **setup** with `--fast` now', '- See [setup](https://x.test/setup) docs'];
    assert.deepEqual(lines.map((_, i) => matchForSearchHit(lines, i, 'Setup', contexts)), [0, 1, 2]);
    assert.equal(matchForSearchHit(lines, 1, 'setup', []), -1);
});

test('hits on lines that read the same are told apart by their order', () => {
    const contexts = [
        { before: '\n', after: '\nsee foo docs' },
        { before: 'foo\nsee ', after: ' docs\nfoo' },
        { before: 'docs\n', after: '\nrun' },
    ];
    const lines = ['# Foo', 'see [foo](foo.html) docs', 'foo', 'foo'];
    // The last hit has no match of its own left, so it takes the nearest.
    assert.deepEqual(lines.map((_, i) => matchForSearchHit(lines, i, 'foo', contexts)), [0, 1, 2, 2]);
});
