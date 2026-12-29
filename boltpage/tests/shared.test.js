import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

import { kindFromPath } from '../src/shared.js';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const quoted = (text, pattern) => [...text.matchAll(pattern)].map((m) => m[1]);

// The render core's list (Kind::extensions), and PDF, which it does not render.
const kinds = { pdf: ['pdf'] };
for (const [, kind, list] of read('markrust-core/src/lib.rs').matchAll(/Kind::(\w+) => &\[([^\]]*)\]/g)) {
    kinds[kind.toLowerCase()] = quoted(list, /"(\w+)"/g);
}
const all = Object.values(kinds).flat().sort();

test('the viewer knows the kind of every extension the core renders', () => {
    assert.deepEqual(Object.keys(kinds).sort(), ['json', 'markdown', 'pdf', 'txt', 'yaml']);
    for (const [kind, extensions] of Object.entries(kinds)) {
        for (const ext of extensions) {
            assert.equal(kindFromPath(`/a/b.${ext}`), kind);
            assert.equal(kindFromPath(`/a/b.${ext.toUpperCase()}`), kind);
        }
    }
    assert.equal(kindFromPath('/a.md/b'), null);
    assert.equal(kindFromPath('/a/b.exe'), null);
});

test('the installers claim the same extensions', () => {
    const associations = JSON.parse(read('src-tauri/tauri.conf.json')).bundle.fileAssociations;
    assert.deepEqual(associations.flatMap((a) => a.ext).sort(), all);

    const documentTypes = read('src-tauri/Info.plist')
        .matchAll(/<key>CFBundleTypeExtensions<\/key>\s*<array>([\s\S]*?)<\/array>/g);
    assert.deepEqual([...documentTypes].flatMap((m) => quoted(m[1], /<string>(\w+)<\/string>/g)).sort(), all);
});
