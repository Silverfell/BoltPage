import test from 'node:test';
import assert from 'node:assert/strict';

import { matchesShortcut, showShortcuts } from '../src/shortcuts.js';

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

test('a shortcut is shown after a tooltip and in a key cap', () => {
    const button = { tagName: 'BUTTON', title: 'Find', dataset: { shortcut: 'find' } };
    const cap = { tagName: 'KBD', textContent: '', dataset: { shortcut: 'open' } };
    const keys = { find: '⌘F', open: '⌘O' };
    showShortcuts({ querySelectorAll: () => [button, cap] }, (id) => keys[id]);
    assert.deepEqual([button.title, cap.textContent], ['Find (⌘F)', '⌘O']);
});
