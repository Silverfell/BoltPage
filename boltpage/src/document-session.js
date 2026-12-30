// Document session: the one owner of an editor window's file state - load,
// dirty flag, serialized saves, the autosave timer, save-echo suppression,
// EOL round-trip and JSON normalization. No CodeMirror, DOM or Tauri in here;
// the window passes those in.

import { KIND_JSON } from './constants.js';

const AUTOSAVE_DELAY_MS = 700;

const BYTE_ORDER_MARK = '\uFEFF';

/** File content as the buffer holds it: no byte order mark, LF line ends. */
function bufferText(raw) {
    return (raw.startsWith(BYTE_ORDER_MARK) ? raw.slice(1) : raw).replace(/\r\n/g, '\n');
}

/**
 * The one edit that turns `from` into `to`, and where a position in `from` lands
 * in it. The texts differ only in white space, so a caret stays at its token.
 */
export function reformat(from, to) {
    const shorter = Math.min(from.length, to.length);
    let head = 0;
    while (head < shorter && from[head] === to[head]) head++;
    let tail = 0;
    while (tail < shorter - head && from.at(-1 - tail) === to.at(-1 - tail)) tail++;

    const space = /[ \t\r\n]*/y;
    const runEnd = (text, at) => { space.lastIndex = at; space.exec(text); return space.lastIndex; };
    function position(pos) {
        let a = Math.min(head, pos);
        let b = a;
        while (a < pos) {
            if (from[a] === to[b]) { a++; b++; continue; }
            const [aEnd, bEnd] = [runEnd(from, a), runEnd(to, b)];
            if (aEnd > pos || (aEnd === a && bEnd === b)) break;
            a = aEnd;
            b = bEnd;
        }
        return b;
    }
    return { change: { from: head, to: from.length - tail, insert: to.slice(head, to.length - tail) }, position };
}

/**
 * @param {object} deps
 * @param {string} deps.kind - document kind (KIND_* from constants.js)
 * @param {() => Promise<string>} deps.read - raw file text
 * @param {(content: string, expected: string|null) => Promise<boolean>} deps.write
 *     - false, with nothing written, when the file no longer holds `expected`;
 *     null writes whatever it holds. Rejects on failure
 * @param {(content: string) => Promise<string>} deps.formatJson - rejects on invalid JSON
 * @param {{getText: () => string, setText: (text: string, why: 'format'|'reload') => void}} deps.buffer
 * @param {{setTimeout: Function, clearTimeout: Function}} deps.clock
 * @param {(label: string, tone: 'success'|'warning') => void} deps.onStatus - status badge
 */
export function createDocumentSession({ kind, read, write, formatJson, buffer, clock, onStatus }) {
    // Called unbound so the browser's own timer functions can be passed as-is.
    const { setTimeout: startTimer, clearTimeout: stopTimer } = clock;

    let dirty = false;
    // How the file differs from diskText: its line ends ('LF', 'CRLF', or
    // 'Mixed' with the ending of each line in lineEnds) and byte order mark.
    let eol = 'LF';
    let lineEnds = [];
    let hasMark = false;
    // Last known on-disk content, LF-normalized. Used to tell our own save echo
    // (and no-op rewrites) apart from genuine external modifications.
    let diskText = '';
    // The same content exactly as the file holds it.
    let diskRaw = '';
    // True while the session itself replaces the buffer, so edited() doesn't
    // mark it dirty or schedule a save for it.
    let replacing = false;
    let autosaveTimer = null;
    // Serialize saves: one flush at a time, so two writes never overlap (which
    // could land out of order). `flushing` is the promise of the one in flight.
    let flushing = null;
    // A save() caller is waiting on the flush in flight.
    let awaited = false;
    let autosaveDue = false;
    // Saves that reached the disk, and change events seen so far: reads and
    // saves run side by side, so a read can come back out of date.
    let writes = 0;
    let changeEvents = 0;
    // Another program changed the file under unsaved edits. Nothing is written
    // until a save says to overwrite it.
    let conflict = false;

    function replaceBuffer(text, why) {
        replacing = true;
        try {
            buffer.setText(text, why);
        } finally {
            replacing = false;
        }
    }

    function stopAutosave() {
        if (autosaveTimer) stopTimer(autosaveTimer);
        autosaveTimer = null;
    }

    function scheduleAutosave() {
        stopAutosave();
        if (conflict) return;
        autosaveTimer = startTimer(() => {
            autosaveTimer = null;
            if (flushing) autosaveDue = true;
            else if (dirty) flushing = flush();
        }, AUTOSAVE_DELAY_MS);
    }

    /** Take note of what is on disk now. Returns it as the buffer holds it. */
    function remember(raw) {
        hasMark = raw.startsWith(BYTE_ORDER_MARK);
        const ends = raw.match(/\r?\n/g) || [];
        const crlf = ends.filter((end) => end === '\r\n').length;
        eol = crlf === 0 ? 'LF' : crlf === ends.length ? 'CRLF' : 'Mixed';
        lineEnds = eol === 'Mixed' ? ends : [];
        diskText = bufferText(raw);
        diskRaw = raw;
        return diskText;
    }

    /**
     * `text` with the file's line ends and byte order mark put back. In a file
     * that mixes line ends, lines before and after the edited part keep their
     * own; the edited part gets the more common one.
     */
    function encode(text) {
        const mark = hasMark ? BYTE_ORDER_MARK : '';
        if (eol === 'LF') return mark + text;
        if (eol === 'CRLF') return mark + text.replace(/\n/g, '\r\n');

        const lines = text.split('\n');
        const old = diskText.split('\n');
        const shorter = Math.min(lines.length, old.length);
        let head = 0;
        while (head < shorter && lines[head] === old[head]) head++;
        let tail = 0;
        while (tail < shorter - head && lines.at(-1 - tail) === old.at(-1 - tail)) tail++;
        const crlf = lineEnds.filter((end) => end === '\r\n').length;
        const common = crlf * 2 > lineEnds.length ? '\r\n' : '\n';
        const shift = old.length - lines.length;
        const last = lines.length - 1;
        return mark + lines.map((line, i) => {
            if (i === last) return line;
            if (i < head) return line + (lineEnds[i] ?? common);
            if (i > last - tail) return line + (lineEnds[i + shift] ?? common);
            return line + common;
        }).join('');
    }

    /** Note `raw` as the disk state and return the buffer text: JSON
     *  pretty-printed, or as it is when it does not parse. */
    async function ingest(raw) {
        const normalized = remember(raw);
        if (kind !== KIND_JSON) return normalized;
        try {
            return await formatJson(normalized);
        } catch (e) {
            console.warn('JSON pretty formatting failed; showing raw:', e);
            return normalized;
        }
    }

    async function load() {
        return ingest(await read());
    }

    /** The editor reports a buffer change. False when it was the session's own. */
    function edited() {
        if (replacing) return false;
        if (!dirty) {
            dirty = true;
            onStatus('Modified', 'warning');
        }
        scheduleAutosave();
        return true;
    }

    // One write of the current buffer: 'written', 'failed', or 'conflict' when
    // the file changed and `overwrite` is not set.
    async function writeOnce(overwrite) {
        let content = buffer.getText();

        // JSON files are laid out the way the preview shows them; only the
        // whitespace between tokens changes.
        if (kind === KIND_JSON) {
            try {
                const formatted = await formatJson(content);
                // Rewrite the buffer only when formatting changed it, and only
                // if nothing was typed meanwhile: then the formatted text is
                // written and the newer buffer stays dirty for the next write.
                if (formatted !== content) {
                    if (buffer.getText() === content) replaceBuffer(formatted, 'format');
                    content = formatted;
                }
            } catch (e) {
                console.warn('JSON pretty formatting failed on save; saving raw content:', e);
            }
        }

        try {
            const encoded = encode(content);
            if (!(await write(encoded, overwrite ? null : diskRaw))) {
                reportConflict();
                return 'conflict';
            }
            writes++;
            conflict = false;
            remember(encoded);
        } catch (err) {
            // REASON: any write failure means the same thing here - not on disk.
            console.error('Failed to save file:', err);
            onStatus('Error saving', 'warning');
            return 'failed';
        }
        // Edits that landed during the write keep the buffer dirty.
        dirty = buffer.getText() !== content;
        if (dirty) onStatus('Modified', 'warning');
        else onStatus('Saved', 'success');
        return 'written';
    }

    // Writes until the buffer is on disk or a write fails. An autosave pass
    // stops after one write when nobody is waiting: edits that landed during
    // it are left to the debounce ('unflushed', which save() callers never
    // see because waiting on a flush makes it keep writing).
    async function flush(overwrite = false) {
        try {
            for (;;) {
                const result = await writeOnce(overwrite);
                if (result !== 'written') return result;
                overwrite = false;
                if (!dirty) return 'persisted';
                if (!awaited) return 'unflushed';
            }
        } finally {
            flushing = null;
            awaited = false;
            // An autosave came due while this flush was in flight.
            if (autosaveDue) {
                autosaveDue = false;
                if (dirty) scheduleAutosave();
            }
        }
    }

    /**
     * Resolves to 'persisted' once the buffer text is on disk (or was already),
     * to 'failed' when a write failed, or to 'conflict' when another program
     * changed the file, which only `overwrite` replaces. A call made while a
     * flush is in flight resolves only after the buffer as it is now has been
     * written too.
     */
    function save({ overwrite = false } = {}) {
        stopAutosave();
        if (!flushing && !dirty) return Promise.resolve('persisted');
        if (conflict && !overwrite) return Promise.resolve('conflict');
        awaited = true;
        // Only a conflict the user has been told about is overwritten.
        if (!flushing) flushing = flush(conflict);
        return flushing;
    }

    function reportConflict() {
        conflict = true;
        stopAutosave();
        onStatus('File changed on disk', 'warning');
    }

    /**
     * The watched file changed on disk. Our own save echo changes nothing; a
     * clean buffer reloads; a dirty one keeps the user's edits, and autosave
     * stops until a save overwrites the file.
     */
    async function externalChange() {
        const event = ++changeEvents;
        let raw;
        for (;;) {
            if (flushing) await flushing;
            const writesBefore = writes;
            try {
                raw = await read();
            } catch (err) {
                // REASON: a file that cannot be re-read leaves the buffer as it is.
                console.error('Failed to re-read externally changed file:', err);
                return;
            }
            if (event !== changeEvents) return; // a later event reads it again
            // A save during the read: what came back may be the text before it.
            if (!flushing && writes === writesBefore) break;
        }
        if (bufferText(raw) === diskText) {
            remember(raw); // the line ends may have changed
            return;
        }
        if (dirty) {
            remember(raw);
            reportConflict();
            return;
        }
        const text = await ingest(raw);
        if (diskText !== bufferText(raw)) return; // changed again meanwhile
        if (dirty) {
            reportConflict();
            return;
        }
        replaceBuffer(text, 'reload');
        onStatus('Reloaded', 'success');
    }

    return {
        load,
        edited,
        save,
        externalChange,
        get dirty() {
            return dirty;
        },
        get eol() {
            return eol;
        },
    };
}

/**
 * Save before the window closes, asking the user when that cannot be done.
 * `ask` gets the reason ('failed' or 'conflict') and resolves to 'retry' (save
 * again, over the other program's change if there is one), 'discard' or
 * 'keep'. Resolves to whether the window may go. `session` is null in an
 * editor without a file to save.
 */
export async function settleBeforeClose(session, ask) {
    let overwrite = false;
    for (;;) {
        const result = session ? await session.save({ overwrite }) : 'persisted';
        if (result === 'persisted') return true;
        const answer = await ask(result);
        if (answer !== 'retry') return answer === 'discard';
        if (result === 'conflict') overwrite = true;
    }
}
