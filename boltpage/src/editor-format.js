// The editor's format commands and key bindings that need no window.

/** CodeMirror's bindings less those the command table uses (Italic,
 *  Strikethrough and Insert Link): CodeMirror sees a key first, so its own
 *  would win. */
export function withoutAppKeys(bindings) {
    return bindings.filter(b => !['Mod-i', 'Shift-Mod-k'].includes(b.key) && b.mac !== 'Mod-Shift-u');
}

/**
 * The transaction that wraps the main selection in `before`/`after`, or
 * unwraps it when the selection (or its immediate surroundings) already
 * carries the markers.
 */
export function toggleWrap(state, before, after) {
    const range = state.selection.main;
    const selected = state.sliceDoc(range.from, range.to);
    // One `*` of a pair is half of a bold marker; of three, one is italic.
    const isMarker = (stars) => before !== '*' || stars.length % 2 === 1;

    const alreadyWrapped = isMarker(/^\**/.exec(selected)[0])
        && selected.startsWith(before) && selected.endsWith(after)
        && selected.length >= before.length + after.length;
    if (alreadyWrapped) {
        const inner = selected.slice(before.length, selected.length - after.length);
        return {
            changes: { from: range.from, to: range.to, insert: inner },
            selection: { anchor: range.from, head: range.from + inner.length },
        };
    }

    const beforeStart = Math.max(0, range.from - before.length);
    const outsideBefore = state.sliceDoc(beforeStart, range.from);
    const outsideAfter = state.sliceDoc(range.to, Math.min(state.doc.length, range.to + after.length));
    const starsBefore = /\**$/.exec(state.sliceDoc(Math.max(0, range.from - 3), range.from))[0];
    if (isMarker(starsBefore) && outsideBefore === before && outsideAfter === after && selected.length > 0) {
        return {
            changes: { from: beforeStart, to: range.to + after.length, insert: selected },
            selection: { anchor: beforeStart, head: beforeStart + selected.length },
        };
    }

    const start = range.from + before.length;
    return {
        changes: { from: range.from, to: range.to, insert: `${before}${selected}${after}` },
        selection: { anchor: start, head: start + selected.length },
    };
}
