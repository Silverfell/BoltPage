import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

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

// On Windows a menu shortcut does not reach the menu while a page has the
// focus (https://github.com/tauri-apps/wry/issues/451).
test('the pages handle every menu shortcut themselves', () => {
    const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
    const stroke = (keys) => keys.toLowerCase().replace('cmdorctrl', 'mod').split('+').sort().join('+');
    const items = [...read('src-tauri/src/menu.rs')
        .matchAll(/with_id\((MENU_\w+),[^;]*?\)\s*\.accelerator\("([^"]+)"\)/g)];
    assert.equal(items.length, read('src-tauri/src/menu.rs').split('.accelerator(').length - 1);

    const unhandled = (page) => {
        const keys = new Set([...read(`src/${page}.js`).matchAll(/ keys: '([^' ]+)'/g)].map((m) => stroke(m[1])));
        return items.filter(([, , accelerator]) => !keys.has(stroke(accelerator))).map(([, id]) => id);
    };
    assert.deepEqual(unhandled('editor'), []);
    // The viewer has no text to format.
    assert.deepEqual(unhandled('main').filter((id) => !id.startsWith('MENU_FORMAT_')), []);
});
