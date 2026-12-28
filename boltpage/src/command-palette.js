// The command palette and the quick switcher.

/**
 * Cheap fuzzy-subsequence scorer (case-insensitive). Higher is better.
 * Returns -1 if any query char is missing.
 */
function fuzzyScore(haystack, needle) {
    if (!needle) return 0;
    const hay = haystack.toLowerCase();
    const ndl = needle.toLowerCase();
    let hi = 0;
    let score = 0;
    let streak = 0;
    for (let ni = 0; ni < ndl.length; ni++) {
        const ch = ndl[ni];
        const idx = hay.indexOf(ch, hi);
        if (idx < 0) return -1;
        // Bonus for consecutive matches, for matches at word boundaries, for early matches
        if (idx === hi) { streak++; score += 2 + streak; }
        else { streak = 0; score += 1; }
        if (idx === 0 || ' -_/.:'.includes(hay[idx - 1])) score += 2;
        score -= Math.max(0, idx - hi) * 0.05;
        hi = idx + 1;
    }
    return score;
}

/**
 * A list to pick an action from by typing part of its label.
 * `getActions()` is called each time it opens, so actions can reflect current
 * state. Each action: { id, label, hint?, run }.
 */
export function createCommandPalette(getActions) {
    let palette = null; // built on first use
    return {
        open() {
            palette ??= buildPalette(getActions);
            palette.open();
        },
    };
}

function buildPalette(getActions) {
    const backdrop = document.createElement('div');
    backdrop.className = 'cmd-palette-backdrop';
    backdrop.innerHTML = `
      <div class="cmd-palette" role="dialog" aria-label="Command palette">
        <input class="cmd-palette-input" type="text" placeholder="Type a command…" aria-label="Filter commands" />
        <div class="cmd-palette-list" role="listbox"></div>
      </div>`;
    document.body.appendChild(backdrop);

    const input = backdrop.querySelector('.cmd-palette-input');
    const list = backdrop.querySelector('.cmd-palette-list');

    let actions = [];
    let filtered = [];
    let activeIdx = 0;
    let returnFocusEl = null;

    function render() {
        list.innerHTML = '';
        filtered.forEach((a, i) => {
            const row = document.createElement('div');
            row.className = 'cmd-palette-item' + (i === activeIdx ? ' active' : '');
            row.setAttribute('role', 'option');
            row.dataset.idx = String(i);
            row.innerHTML = `<span class="label"></span>${a.hint ? `<span class="hint"></span>` : ''}`;
            row.querySelector('.label').textContent = a.label;
            if (a.hint) row.querySelector('.hint').textContent = a.hint;
            row.addEventListener('mouseenter', () => setActive(i));
            row.addEventListener('click', () => runActive());
            list.appendChild(row);
        });
        const active = list.children[activeIdx];
        if (active) active.scrollIntoView({ block: 'nearest' });
    }

    function refilter() {
        const q = input.value.trim();
        if (!q) {
            filtered = actions.slice();
        } else {
            const scored = actions
                .map(a => ({ a, s: fuzzyScore(a.label, q) }))
                .filter(x => x.s >= 0)
                .sort((x, y) => y.s - x.s);
            filtered = scored.map(x => x.a);
        }
        activeIdx = filtered.length ? 0 : -1;
        render();
    }

    function setActive(i) {
        if (i < 0 || i >= filtered.length) return;
        activeIdx = i;
        [...list.children].forEach((el, j) => el.classList.toggle('active', j === activeIdx));
        const el = list.children[activeIdx];
        if (el) el.scrollIntoView({ block: 'nearest' });
    }

    async function runActive() {
        if (activeIdx < 0 || activeIdx >= filtered.length) return;
        const action = filtered[activeIdx];
        close();
        try { await action.run(); }
        catch (err) { console.error('Command failed:', err); }
    }

    function open() {
        actions = getActions();
        input.value = '';
        returnFocusEl = (document.activeElement && document.activeElement !== document.body)
            ? document.activeElement : null;
        refilter();
        backdrop.classList.add('show');
        // Defer focus so the keydown that opened the palette doesn't leak into the input.
        setTimeout(() => { input.focus(); input.select(); }, 0);
    }

    function close() {
        backdrop.classList.remove('show');
        const rt = returnFocusEl;
        returnFocusEl = null;
        if (rt && document.contains(rt) && typeof rt.focus === 'function') rt.focus();
    }

    input.addEventListener('input', refilter);
    input.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') { e.preventDefault(); close(); }
        else if (e.key === 'Enter') { e.preventDefault(); runActive(); }
        else if (e.key === 'ArrowDown') { e.preventDefault(); setActive(Math.min(filtered.length - 1, activeIdx + 1)); }
        else if (e.key === 'ArrowUp') { e.preventDefault(); setActive(Math.max(0, activeIdx - 1)); }
    });
    backdrop.addEventListener('click', (e) => {
        if (e.target === backdrop) close();
    });

    return { open };
}
