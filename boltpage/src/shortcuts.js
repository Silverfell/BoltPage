// Keyboard shortcuts: matching, the key handlers and the two-key chords.

export const IS_MAC = /mac/i.test(globalThis.navigator?.platform || '');

/** Show each command's shortcut where the page names the command: after a
 *  button's tooltip, or in a key cap. `hint` is createCommands' hint. */
export function showShortcuts(root, hint) {
    for (const el of root.querySelectorAll('[data-shortcut]')) {
        const keys = hint(el.dataset.shortcut);
        if (el.tagName === 'KBD') el.textContent = keys;
        else el.title += ` (${keys})`;
    }
}

/** One key with its modifiers, { key (lowercase), ctrl, shift, alt }, as text. */
export function strokeId(s) {
    return `${s.key}:${s.ctrl ? 'c' : ''}${s.shift ? 's' : ''}${s.alt ? 'a' : ''}`;
}

/**
 * Whether a keydown is the shortcut `def`. Its `ctrl` is Cmd on a Mac and Ctrl
 * elsewhere; the other of the two never matches, which leaves the Mac's own
 * Ctrl editing keys to the text field.
 */
export function matchesShortcut(e, def, mac = IS_MAC) {
    const [mod, other] = mac ? [e.metaKey, e.ctrlKey] : [e.ctrlKey, e.metaKey];
    return !other
        && (def.ctrl || false) === mod
        && (def.shift || false) === e.shiftKey
        && (def.alt || false) === e.altKey
        && e.key.toLowerCase() === def.key;
}

/**
 * Run `action` on a matching keydown. Each entry: { key (lowercase), ctrl,
 * shift, alt, action }; see matchesShortcut.
 */
export function setupKeyboardShortcuts(shortcuts) {
    document.addEventListener('keydown', async (e) => {
        // Already handled, for example by CodeMirror's keymap or the find bar.
        if (e.defaultPrevented) return;
        for (const s of shortcuts) {
            if (matchesShortcut(e, s)) {
                e.preventDefault();
                await s.action(e);
                return;
            }
        }
    });
}

const CHORD_TIMEOUT_MS = 400;

/**
 * Two-key chords. Each: { first, seconds: [{ ...second, action }] }, both keys
 * as in setupKeyboardShortcuts. The first key is swallowed and waits
 * CHORD_TIMEOUT_MS for the second. A second key outside the chord cancels it
 * and runs as usual.
 */
export function setupChordShortcuts(chords) {
    let pending = null; // { chord, timer }

    document.addEventListener('keydown', async (e) => {
        if (pending) {
            // Modifier-only keydowns (releasing and re-pressing Cmd between the
            // two chord keys) must not cancel the pending chord.
            if (e.key === 'Meta' || e.key === 'Control' || e.key === 'Shift' || e.key === 'Alt') {
                return;
            }
            for (const second of pending.chord.seconds) {
                if (matchesShortcut(e, second)) {
                    e.preventDefault();
                    e.stopImmediatePropagation();
                    clearTimeout(pending.timer);
                    pending = null;
                    await second.action(e);
                    return;
                }
            }
            // Not part of the chord: drop the first key and let this one run as usual.
            clearTimeout(pending.timer);
            pending = null;
            return;
        }
        for (const chord of chords) {
            if (matchesShortcut(e, chord.first)) {
                e.preventDefault();
                e.stopImmediatePropagation();
                pending = { chord, timer: setTimeout(() => { pending = null; }, CHORD_TIMEOUT_MS) };
                return;
            }
        }
    }, { capture: true });
}

