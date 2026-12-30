import test from 'node:test';
import assert from 'node:assert/strict';
import { createWorkspace } from '../src/workspace.js';

// Lets every already-resolved promise continuation run.
const settle = () => new Promise((resolve) => setImmediate(resolve));

// The few DOM members the sidebar touches.
function makeElement() {
    const listeners = {};
    const classes = new Set();
    const node = {
        childNodes: [],
        style: {},
        dataset: {},
        value: '',
        textContent: '',
        hidden: false,
        classList: {
            add: (c) => classes.add(c),
            remove: (c) => classes.delete(c),
            contains: (c) => classes.has(c),
            toggle: (c, on) => { if (on) classes.add(c); else classes.delete(c); },
        },
        setAttribute() {},
        appendChild(child) { node.childNodes.push(child); return child; },
        append(...children) { node.childNodes.push(...children); },
        replaceChildren(...children) { node.childNodes = children; },
        set innerHTML(html) { assert.equal(html, ''); node.childNodes = []; },
        addEventListener(type, fn) { (listeners[type] ||= []).push(fn); },
        fire(type, event = {}) {
            for (const fn of listeners[type] || []) fn({ preventDefault() {}, ...event });
        },
    };
    return node;
}

/** A sidebar whose calls to Rust wait in `h.calls` until a test answers them. */
async function sidebar(t, folder) {
    const elements = {};
    const el = (id) => (elements[id] ||= makeElement());
    globalThis.document = {
        createElement: makeElement,
        getElementById: el,
        querySelector: el,
        querySelectorAll: () => [],
    };
    t.after(() => { delete globalThis.document; });

    const h = { calls: [], el };
    h.answer = async (command, result) => {
        const at = h.calls.findIndex((call) => call.command === command);
        assert.notEqual(at, -1, `${command} was not called`);
        h.calls.splice(at, 1)[0].resolve(result);
        await settle();
    };
    h.workspace = createWorkspace({
        invoke: (command) => new Promise((resolve) => h.calls.push({ command, resolve })),
        currentFile: () => null,
        openFile() {},
        openHit() {},
        showSidebar() {},
        folderOrTabChanged() {},
    });
    h.workspace.start();
    await h.answer('get_workspace_folder', folder);
    return h;
}

test('quick clicks on a folder list its files once, and only while it is open', async (t) => {
    const h = await sidebar(t, '/ws');
    await h.answer('list_dir', [{ name: 'sub', path: '/ws/sub', is_dir: true }]);
    const [row, children] = h.el('file-tree').childNodes;
    const files = [{ name: 'x.md', path: '/ws/sub/x.md', is_dir: false }];
    const listed = () => children.childNodes.map((n) => n.textContent);

    row.fire('click');
    row.fire('click');
    await h.answer('list_dir', files);
    assert.equal(row.classList.contains('expanded'), false);
    assert.deepEqual(listed(), []);

    row.fire('click');
    row.fire('click');
    row.fire('click');
    await h.answer('list_dir', files);
    await h.answer('list_dir', files);
    assert.equal(row.classList.contains('expanded'), true);
    assert.deepEqual(listed(), ['x.md']);

    row.fire('click');
    assert.deepEqual(listed(), []);
});

test('a search still running when the folder changes shows nothing', async (t) => {
    const h = await sidebar(t, '/old');
    const search = () => {
        h.el('search-input').value = 'needle';
        h.el('search-input').fire('keydown', { key: 'Enter' });
    };
    const found = (name) => ({ hits: [{ path: `/${name}`, name, line: 1, preview: 'needle' }] });
    const shown = () => h.el('search-results').childNodes.map((n) => n.childNodes[0].textContent);

    search();
    h.workspace.showFolder('/new');
    await h.answer('search_workspace', found('old.md'));
    assert.deepEqual(shown(), []);

    // The same words again: only the newest search counts.
    search();
    search();
    const [, newest] = h.calls.filter((call) => call.command === 'search_workspace');
    newest.resolve(found('new.md'));
    await settle();
    await h.answer('search_workspace', found('late.md'));
    assert.deepEqual(shown(), ['new.md:1']);
});
