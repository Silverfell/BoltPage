import test from 'node:test';
import assert from 'node:assert/strict';

import { matchForSearchHit } from '../src/preview-find.js';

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
