import test from 'node:test';
import assert from 'node:assert/strict';
import { createDocumentSession, reformat, settleBeforeClose } from '../src/document-session.js';
import { fakeClock } from './support/fake-clock.js';

const AUTOSAVE_MS = 700;

// Lets every already-resolved promise continuation run.
const settle = () => new Promise((resolve) => setImmediate(resolve));

/**
 * A session over an in-memory disk, buffer and clock. `hold.read`,
 * `hold.write` and `hold.format` make those calls wait in `held` until the test releases them.
 */
function harness({ kind = 'markdown', disk = '' } = {}) {
    const h = {
        disk,
        text: '',
        statuses: [],
        replacements: [],
        writes: 0,
        activeWrites: 0,
        maxActiveWrites: 0,
        failWrites: false,
        failReads: false,
        failFormat: false,
        hold: { read: false, write: false, format: false },
        held: [],
        clock: fakeClock(),
    };

    const maybeHold = (what) => (h.hold[what] ? new Promise((resolve) => h.held.push(resolve)) : null);

    h.release = async () => {
        h.held.shift()();
        await settle();
    };

    h.advance = async (ms) => {
        h.clock.advance(ms);
        await settle();
    };

    // The user types: the buffer changes, then the editor reports it.
    h.type = (text) => {
        h.text = text;
        return h.session.edited();
    };

    h.session = createDocumentSession({
        kind,
        read: async () => {
            if (h.failReads) throw new Error('read failed');
            const text = h.disk;
            await maybeHold('read');
            return text;
        },
        write: async (content, expected) => {
            h.writes += 1;
            h.activeWrites += 1;
            h.maxActiveWrites = Math.max(h.maxActiveWrites, h.activeWrites);
            try {
                await maybeHold('write');
                if (h.failWrites) throw new Error('disk full');
                if (expected !== null && h.disk !== expected) return false;
                h.disk = content;
                return true;
            } finally {
                h.activeWrites -= 1;
            }
        },
        formatJson: async (content) => {
            await maybeHold('format');
            if (h.failFormat) throw new Error('not json');
            return JSON.stringify(JSON.parse(content), null, 2);
        },
        buffer: {
            getText: () => h.text,
            setText: (text, why) => {
                h.text = text;
                h.replacements.push(why);
                // CodeMirror's update listener fires for a dispatched change.
                h.session.edited();
            },
        },
        clock: h.clock,
        onStatus: (label, tone) => {
            h.statuses.push(label);
            h.tone = tone;
        },
    });
    return h;
}

async function loaded(options) {
    const h = harness(options);
    h.text = await h.session.load();
    return h;
}

/** Close the window, giving `answers` to its questions one after the other.
 *  Returns what was asked and what the disk held when the window went away. */
async function closeWindow(h, ...answers) {
    const asked = [];
    const destroyed = await settleBeforeClose(h.session, async (reason) => {
        asked.push(reason);
        return answers.shift() ?? 'keep';
    });
    return { asked, destroyed, ...(destroyed && { diskAtDestroy: h.disk }) };
}

test('close during an in-flight save keeps edits typed after that save started', async () => {
    const h = await loaded({ disk: 'one' });
    h.hold.write = true;
    h.type('one two');
    await h.advance(AUTOSAVE_MS); // autosave starts writing 'one two' and stalls
    assert.equal(h.held.length, 1);

    h.type('one two three'); // typed after that save started
    const closing = closeWindow(h);
    await h.release(); // first write lands
    h.hold.write = false;
    if (h.held.length) await h.release();
    const closed = await closing;

    assert.equal(closed.destroyed, true);
    assert.equal(closed.diskAtDestroy, 'one two three');
});

test('load returns the text for the buffer and leaves the session clean', async () => {
    const h = harness({ disk: 'a\r\nb\r\n' });
    assert.equal(await h.session.load(), 'a\nb\n');
    assert.equal(h.session.eol, 'CRLF');
    assert.equal(h.session.dirty, false);

    const lf = await loaded({ disk: 'a\nb\n' });
    assert.equal(lf.session.eol, 'LF');
});

test('load rejects when the read fails', async () => {
    const h = harness();
    h.failReads = true;
    await assert.rejects(h.session.load(), /read failed/);
});

test('an edit marks the buffer dirty and a save clears it', async () => {
    const h = await loaded({ disk: 'a' });
    assert.equal(h.type('ab'), true);
    h.type('abc');
    assert.equal(h.session.dirty, true);
    assert.deepEqual(h.statuses, ['Modified']);

    assert.equal(await h.session.save(), 'persisted');
    assert.equal(h.disk, 'abc');
    assert.equal(h.session.dirty, false);
    assert.deepEqual(h.statuses, ['Modified', 'Saved']);
});

test('saving a clean buffer writes nothing', async () => {
    const h = await loaded({ disk: 'a' });
    assert.equal(await h.session.save(), 'persisted');
    assert.equal(h.writes, 0);
});

test('autosave waits for a pause in typing', async () => {
    const h = await loaded({ disk: '' });
    h.type('a');
    await h.advance(AUTOSAVE_MS - 1);
    h.type('ab');
    await h.advance(AUTOSAVE_MS - 1);
    assert.equal(h.writes, 0);

    await h.advance(1);
    assert.equal(h.writes, 1);
    assert.equal(h.disk, 'ab');
    assert.equal(h.session.dirty, false);
});

test('an explicit save cancels the pending autosave', async () => {
    const h = await loaded({ disk: '' });
    h.type('a');
    await h.session.save();
    await h.advance(AUTOSAVE_MS);
    assert.equal(h.writes, 1);
});

test('a save requested during a save resolves after its own flush, and writes never overlap', async () => {
    const h = await loaded({ disk: '' });
    h.hold.write = true;
    h.type('a');
    const first = h.session.save();
    await settle();
    h.type('ab');
    let secondResult = null;
    const second = h.session.save().then((result) => {
        secondResult = result;
    });

    await h.release(); // 'a' is on disk, 'ab' is not
    assert.equal(h.disk, 'a');
    assert.equal(secondResult, null);

    await h.release(); // the queued flush
    await second;
    assert.equal(secondResult, 'persisted');
    assert.equal(await first, 'persisted');
    assert.equal(h.disk, 'ab');
    assert.equal(h.maxActiveWrites, 1);
    assert.equal(h.session.dirty, false);
});

test('edits during an autosave write are left to the debounce', async () => {
    const h = await loaded({ disk: '' });
    h.hold.write = true;
    h.type('a');
    await h.advance(AUTOSAVE_MS);
    h.type('ab');
    await h.release();
    assert.equal(h.disk, 'a');
    assert.equal(h.session.dirty, true);
    assert.equal(h.held.length, 0); // no immediate second write
    assert.equal(h.statuses.at(-1), 'Modified');

    h.hold.write = false;
    await h.advance(AUTOSAVE_MS);
    assert.equal(h.disk, 'ab');
    assert.equal(h.session.dirty, false);
});

test('an autosave that comes due during a write is flushed afterwards', async () => {
    const h = await loaded({ disk: '' });
    h.hold.write = true;
    h.type('a');
    await h.advance(AUTOSAVE_MS);
    h.type('ab');
    await h.advance(AUTOSAVE_MS); // due while 'a' is still being written
    assert.equal(h.writes, 1);

    h.hold.write = false;
    await h.release();
    await h.advance(AUTOSAVE_MS);
    assert.equal(h.disk, 'ab');
    assert.equal(h.maxActiveWrites, 1);
});

test('a failed write resolves to failed and keeps the buffer dirty', async () => {
    const h = await loaded({ disk: 'a' });
    h.type('ab');
    h.failWrites = true;
    assert.deepEqual(await closeWindow(h, 'keep'), { asked: ['failed'], destroyed: false });
    assert.equal(h.session.dirty, true);
    assert.equal(h.disk, 'a');
    assert.deepEqual([h.statuses.at(-1), h.tone], ['Error saving', 'warning']);

    h.failWrites = false;
    assert.equal(await h.session.save(), 'persisted');
    assert.equal(h.disk, 'ab');
});

test('a queued save fails when its flush fails', async () => {
    const h = await loaded({ disk: '' });
    h.hold.write = true;
    h.type('a');
    const first = h.session.save();
    await settle();
    h.type('ab');
    const second = h.session.save();
    await h.release();
    h.failWrites = true;
    await h.release();
    assert.equal(await second, 'failed');
    assert.equal(await first, 'failed');
    assert.equal(h.disk, 'a');
    assert.equal(h.session.dirty, true);
});

test('an external change that equals our own write is ignored', async () => {
    const h = await loaded({ disk: 'a\r\nb' });
    h.type('a\nb\nc');
    await h.session.save();
    assert.equal(h.disk, 'a\r\nb\r\nc');
    h.statuses.length = 0;

    await h.session.externalChange();
    assert.deepEqual(h.statuses, []);
    assert.deepEqual(h.replacements, []);
    assert.equal(h.text, 'a\nb\nc');
});

test('an external change on a clean buffer reloads it', async () => {
    const h = await loaded({ disk: 'a' });
    h.disk = 'x\r\ny';
    await h.session.externalChange();
    assert.equal(h.text, 'x\ny');
    assert.deepEqual(h.replacements, ['reload']);
    assert.deepEqual([h.statuses, h.tone], [['Reloaded'], 'success']);
    assert.equal(h.session.eol, 'CRLF');
    assert.equal(h.session.dirty, false);
    assert.equal(h.clock.pending, 0); // the reload is not an edit to autosave
});

test('an external change on a dirty buffer keeps the edits and warns once', async () => {
    const h = await loaded({ disk: 'a' });
    h.type('mine');
    h.disk = 'theirs';
    await h.session.externalChange();
    await h.session.externalChange();
    assert.equal(h.text, 'mine');
    assert.equal(h.session.dirty, true);
    assert.deepEqual(h.statuses, ['Modified', 'File changed on disk']);

    // Only a save that says so replaces the other program's text.
    assert.equal(await h.session.save(), 'conflict');
    assert.equal(h.disk, 'theirs');
    assert.equal(await h.session.save({ overwrite: true }), 'persisted');
    assert.equal(h.disk, 'mine');
});

test('autosave leaves a file alone that changed under unsaved edits, until it is overwritten', async () => {
    const h = await loaded({ disk: 'a' });
    h.type('mine');
    h.disk = 'theirs';
    await h.session.externalChange();
    await h.advance(AUTOSAVE_MS);
    h.type('mine too');
    await h.advance(AUTOSAVE_MS);
    assert.equal(h.disk, 'theirs');
    assert.equal(h.statuses.at(-1), 'File changed on disk');

    await h.session.save({ overwrite: true });
    h.type('mine again');
    await h.advance(AUTOSAVE_MS);
    assert.equal(h.disk, 'mine again');
});

test('a change nobody reported yet is not overwritten', async () => {
    const h = await loaded({ disk: 'a\r\n' });
    h.type('mine\n');
    h.disk = 'theirs\r\n';
    await h.advance(AUTOSAVE_MS); // the watcher is late, or misses it altogether
    assert.equal(h.disk, 'theirs\r\n');
    assert.equal(h.text, 'mine\n');
    assert.equal(h.session.dirty, true);
    assert.equal(h.statuses.at(-1), 'File changed on disk');

    assert.equal(await h.session.save({ overwrite: true }), 'persisted');
    assert.equal(h.disk, 'mine\r\n');
});

test('Cmd+S overwrites only a change the user has been told about', async () => {
    const h = await loaded({ disk: 'a' });
    h.type('mine');
    h.disk = 'theirs';
    assert.equal(await h.session.save({ overwrite: true }), 'conflict');
    assert.equal(h.disk, 'theirs');
    assert.equal(h.statuses.at(-1), 'File changed on disk');
    assert.equal(await h.session.save({ overwrite: true }), 'persisted');
    assert.equal(h.disk, 'mine');
});

test('a changed file that cannot be read any more is not overwritten', async () => {
    const h = await loaded({ disk: 'a' });
    h.type('mine');
    h.disk = 'not UTF-8';
    h.failReads = true;
    await h.session.externalChange();
    await h.advance(AUTOSAVE_MS);
    assert.equal(h.disk, 'not UTF-8');
    assert.equal(h.statuses.at(-1), 'File changed on disk');
});

test('closing asks before it overwrites or drops anything', async () => {
    const conflicted = async () => {
        const h = await loaded({ disk: 'a' });
        h.type('mine');
        h.disk = 'theirs';
        await h.session.externalChange();
        return h;
    };
    assert.deepEqual(await closeWindow(await conflicted(), 'keep'),
        { asked: ['conflict'], destroyed: false });
    assert.deepEqual(await closeWindow(await conflicted(), 'discard'),
        { asked: ['conflict'], destroyed: true, diskAtDestroy: 'theirs' });
    assert.deepEqual(await closeWindow(await conflicted(), 'retry'),
        { asked: ['conflict'], destroyed: true, diskAtDestroy: 'mine' });

    const failing = await loaded({ disk: 'a' });
    failing.type('mine');
    failing.failWrites = true;
    assert.deepEqual(await closeWindow(failing, 'retry', 'discard'),
        { asked: ['failed', 'failed'], destroyed: true, diskAtDestroy: 'a' });

    // Trying a failed save again is no leave to overwrite a change that
    // arrived while the question was open.
    const both = await loaded({ disk: 'a' });
    both.type('mine');
    both.failWrites = true;
    const reasons = [];
    const gone = await settleBeforeClose(both.session, async (reason) => {
        reasons.push(reason);
        if (reason === 'conflict') return 'keep';
        both.failWrites = false;
        both.disk = 'theirs';
        await both.session.externalChange();
        return 'retry';
    });
    assert.deepEqual({ reasons, gone, disk: both.disk },
        { reasons: ['failed', 'conflict'], gone: false, disk: 'theirs' });

    assert.equal(await settleBeforeClose(null, () => assert.fail('nothing to ask')), true);
});

test('an external change that cannot be read is ignored', async () => {
    const h = await loaded({ disk: 'a' });
    h.failReads = true;
    await h.session.externalChange();
    assert.equal(h.text, 'a');
    assert.deepEqual(h.statuses, []);
});

test('CRLF line endings survive a save', async () => {
    const h = await loaded({ disk: 'a\r\nb\r\n' });
    h.type('a\nb\nc\n');
    await h.session.save();
    assert.equal(h.disk, 'a\r\nb\r\nc\r\n');

    const lf = await loaded({ disk: 'a\nb\n' });
    lf.type('a\nb\nc\n');
    await lf.session.save();
    assert.equal(lf.disk, 'a\nb\nc\n');
});

test('line endings another program changed are kept', async () => {
    const h = await loaded({ disk: 'a\r\nb\r\n' });
    h.disk = 'a\nb\n';
    await h.session.externalChange();
    assert.equal(h.session.eol, 'LF');
    assert.deepEqual(h.replacements, []); // the text is the same
    h.type('a\nb\nc\n');
    await h.session.save();
    assert.equal(h.disk, 'a\nb\nc\n');
});

test('a file mixing line ends keeps them outside the edited lines', async () => {
    const h = await loaded({ disk: 'a\r\nb\nc\r\nd\r\ne\n' });
    assert.equal(h.text, 'a\nb\nc\nd\ne\n');
    assert.equal(h.session.eol, 'Mixed');
    // One line changed, one added: both get CRLF, the more common ending.
    h.type('a\nb\nC\nnew\nd\ne\n');
    await h.session.save();
    assert.equal(h.disk, 'a\r\nb\nC\r\nnew\r\nd\r\ne\n');
    // The next save starts from what this one wrote.
    h.type('b\nC\nnew\nd\ne\n');
    await h.session.save();
    assert.equal(h.disk, 'b\nC\r\nnew\r\nd\r\ne\n');
});

test('a byte order mark is kept on disk and out of the buffer', async () => {
    const h = await loaded({ kind: 'json', disk: '\uFEFF{"a":1}' });
    assert.equal(h.text, '{\n  "a": 1\n}');
    h.type('{"a":2}');
    await h.session.save();
    assert.equal(h.disk, '\uFEFF{\n  "a": 2\n}');
    // The watcher reporting that write is not a change.
    await h.session.externalChange();
    assert.deepEqual(h.replacements, ['format']);
});

test('a JSON document is formatted on load and on save', async () => {
    const h = await loaded({ kind: 'json', disk: '{"a":1}' });
    assert.equal(h.text, '{\n  "a": 1\n}');
    assert.equal(h.session.dirty, false);

    h.type('{"a":1,"b":2}');
    assert.equal(await h.session.save(), 'persisted');
    assert.equal(h.disk, '{\n  "a": 1,\n  "b": 2\n}');
    assert.equal(h.text, h.disk);
    assert.deepEqual(h.replacements, ['format']);
    assert.equal(h.session.dirty, false);
    assert.equal(h.clock.pending, 0); // the rewrite is not an edit to autosave
});

test('JSON that does not parse is saved as typed', async () => {
    const h = await loaded({ kind: 'json', disk: '{}' });
    h.failFormat = true;
    h.type('{"a":');
    assert.equal(await h.session.save(), 'persisted');
    assert.equal(h.disk, '{"a":');
    assert.deepEqual(h.replacements, []);
});

test('other kinds are never passed through the JSON formatter', async () => {
    const h = await loaded({ kind: 'markdown', disk: '{"a":1}' });
    assert.equal(h.text, '{"a":1}');
    h.type('{"a":2}');
    await h.session.save();
    assert.equal(h.disk, '{"a":2}');
});

test('edits typed while JSON is being formatted are not overwritten', async () => {
    const h = await loaded({ kind: 'json', disk: '{}' });
    h.hold.format = true;
    h.type('{"a":1}');
    const saving = h.session.save();
    await settle();
    h.type('{"a":1,"b":2}'); // typed while the formatter runs
    h.hold.format = false;
    await h.release();
    assert.equal(await saving, 'persisted');
    assert.equal(h.disk, '{\n  "a": 1,\n  "b": 2\n}');
    assert.equal(h.text, h.disk);
});

test('a read that a save overtook is not taken for a change', async () => {
    const h = await loaded({ disk: 'a' });
    h.hold.read = true;
    const change = h.session.externalChange(); // reads 'a', answer still on its way
    h.type('ab');
    await h.session.save();
    h.hold.read = false;
    await h.release();
    await change;
    assert.equal(h.text, 'ab');
    assert.deepEqual(h.replacements, []);
    assert.equal(h.statuses.includes('File changed on disk'), false);
});

test('of two changes in a row the later one is shown', async () => {
    const h = await loaded({ disk: 'a' });
    h.hold.read = true;
    h.disk = 'b';
    const first = h.session.externalChange();
    h.disk = 'c';
    const second = h.session.externalChange();
    h.held.reverse(); // the later read comes back first
    await h.release();
    await h.release();
    await Promise.all([first, second]);
    assert.equal(h.text, 'c');
    assert.deepEqual(h.replacements, ['reload']);
});

test('typing while a changed JSON file is being formatted is kept', async () => {
    const h = await loaded({ kind: 'json', disk: '{}' });
    h.hold.format = true;
    h.disk = '{"a":1}';
    const change = h.session.externalChange();
    await settle();
    h.type('{"mine":1}');
    h.hold.format = false;
    await h.release();
    await change;
    assert.equal(h.text, '{"mine":1}');
    assert.equal(h.statuses.at(-1), 'File changed on disk');
});

// --- reformat ---

/** `text` with `|` for the caret, reformatted: the result with its caret. */
function reformatted(text, to) {
    const caret = text.indexOf('|');
    const from = text.replace('|', '');
    const { change, position } = reformat(from, to);
    assert.equal(from.slice(0, change.from) + change.insert + from.slice(change.to), to);
    const at = position(caret);
    return `${to.slice(0, at)}|${to.slice(at)}`;
}

test('reformat keeps the caret at its token', () => {
    const to = '{\n  "a": 1,\n  "b": "x y"\n}\n';
    assert.equal(reformatted('{"a":1|,"b":"x y"}', to), '{\n  "a": 1|,\n  "b": "x y"\n}\n');
    assert.equal(reformatted('{"a":1,"b":"x |y"}', to), '{\n  "a": 1,\n  "b": "x |y"\n}\n');
    assert.equal(reformatted('{"a":    1,"b":   |"x y"}', to), '{\n  "a": 1,\n  "b": |"x y"\n}\n');
    assert.equal(reformatted('|{"a":1,"b":"x y"}', to), '|{\n  "a": 1,\n  "b": "x y"\n}\n');
    assert.equal(reformatted('{"a":1,"b":"x y"}|', to), '{\n  "a": 1,\n  "b": "x y"\n}|\n');
});

test('reformat edits only the part that differs', () => {
    assert.deepEqual(reformat('[\n  1,2,\n  3\n]', '[\n  1,\n  2,\n  3\n]').change,
        { from: 6, to: 6, insert: '\n  ' });
    assert.deepEqual(reformat('[]', '[]').change, { from: 2, to: 2, insert: '' });
});
