// Command table: a window (viewer, editor) declares each command once and gets
// its keyboard shortcuts, menu-event listeners and palette entries from it.
//
// Command fields; only id and action are required:
//   keys       'Mod+Shift+F' (Mod is Cmd/Ctrl) or a two-key chord 'Mod+K Mod+P'.
//   native     true when the native menu accelerator serves the binding: it is
//              the hint and is checked for duplicates, but gets no key handler.
//   menu       menu event name that runs the command.
//   menuDelay  ms to wait after the menu event before the focus check.
//   label      palette label, a string or a function returning one. A command
//              without a label is not in the palette.
//   available  predicate; while it returns false the key and the menu event do
//              nothing (the key is still swallowed) and the palette omits it.
//   listed     predicate for the palette alone, in place of available, for a
//              command whose palette entry and key follow different rules.

import { strokeId } from './shortcuts.js';

const MODIFIERS = { mod: 'ctrl', shift: 'shift', alt: 'alt' };

function parseStroke(stroke) {
    const parts = stroke.split('+');
    const def = { key: parts.pop().toLowerCase(), ctrl: false, shift: false, alt: false };
    for (const part of parts) {
        const field = MODIFIERS[part.toLowerCase()];
        if (!field) throw new Error(`Unknown modifier "${part}" in key binding "${stroke}"`);
        def[field] = true;
    }
    return def;
}

function strokeHint(s, mac) {
    const key = s.key[0].toUpperCase() + s.key.slice(1);
    return mac
        ? `${s.ctrl ? '⌘' : ''}${s.alt ? '⌥' : ''}${s.shift ? '⇧' : ''}${key}`
        : `${s.ctrl ? 'Ctrl+' : ''}${s.alt ? 'Alt+' : ''}${s.shift ? 'Shift+' : ''}${key}`;
}

/**
 * - mac: true for ⌘⇧F style hints, false for Ctrl+Shift+F.
 * - hasFocus: () => boolean, whether this window has focus.
 * Throws when two commands share a key binding or a menu event.
 */
export function createCommands(table, { mac, hasFocus }) {
    const usable = (c) => !c.available || c.available();
    const run = (c) => { if (usable(c)) return c.action(); };

    const shortcuts = [];
    const chords = new Map(); // by the first key
    const hints = new Map(); // by command id
    const boundKeys = new Map();
    const boundMenus = new Map();

    for (const c of table) {
        if (c.keys) {
            const strokes = c.keys.split(' ').map(parseStroke);
            const id = strokes.map(strokeId).join(' ');
            if (boundKeys.has(id)) {
                throw new Error(`Key binding of "${c.id}" is already bound to "${boundKeys.get(id)}": ${strokes.map(s => strokeHint(s, false)).join(' ')}`);
            }
            boundKeys.set(id, c.id);
            hints.set(c.id, strokes.map(s => strokeHint(s, mac)).join(' '));
            const [first, second] = strokes;
            const action = () => run(c);
            if (c.native) {
                // The menu accelerator serves it.
            } else if (second) {
                const chord = chords.get(strokeId(first)) ?? { first, seconds: [] };
                chord.seconds.push({ ...second, action });
                chords.set(strokeId(first), chord);
            } else {
                shortcuts.push({ ...first, action });
            }
        }

        if (c.menu) {
            if (boundMenus.has(c.menu)) {
                throw new Error(`Menu event "${c.menu}" of "${c.id}" is already bound to "${boundMenus.get(c.menu)}"`);
            }
            boundMenus.set(c.menu, c.id);
        }
    }

    function listenMenu(listen) {
        return Promise.all(table.filter(c => c.menu).map(c => {
            const fire = () => {
                if (!hasFocus()) return;
                return run(c);
            };
            return listen(c.menu, c.menuDelay ? () => { setTimeout(fire, c.menuDelay); } : fire);
        }));
    }

    function paletteActions() {
        return table.filter(c => c.label && (c.listed ? c.listed() : usable(c))).map(c => ({
            id: c.id,
            label: typeof c.label === 'function' ? c.label() : c.label,
            hint: hints.get(c.id),
            run: () => c.action(),
        }));
    }

    return { shortcuts, chords: [...chords.values()], hint: (id) => hints.get(id), listenMenu, paletteActions };
}
