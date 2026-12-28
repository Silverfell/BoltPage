// Find in the preview: matches are looked for in the text as it reads, so one
// may run through several elements (`hello **world**`), and are wrapped in
// highlight spans.

function escapeRegex(str) {
    return str.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * Build a RegExp for find queries honoring the match-case and whole-word toggles.
 * Returns null for an empty/whitespace-only query.
 */
function buildFindRegex(query, { matchCase = false, wholeWord = false } = {}) {
    if (!query || !query.trim()) return null;
    let pattern = escapeRegex(query);
    if (wholeWord) {
        pattern = `(?:^|\\W)(${pattern})(?=$|\\W)`;
    }
    const flags = matchCase ? 'gd' : 'gid';
    try {
        return new RegExp(pattern, flags);
    } catch (_) {
        return null;
    }
}

/**
 * Run a regex produced by buildFindRegex across a string and return
 * [{start, end}, ...]. Correctly locates the captured word even when
 * whole-word mode adds a non-word-character lookbehind surrogate.
 */
function collectFindMatches(text, regex) {
    if (!text || !regex) return [];
    const results = [];
    let m;
    regex.lastIndex = 0;
    while ((m = regex.exec(text)) !== null) {
        let start;
        let end;
        if (m.length > 1 && m.indices && m.indices[1]) {
            start = m.indices[1][0];
            end = m.indices[1][1];
        } else if (m.indices && m.indices[0]) {
            start = m.indices[0][0];
            end = m.indices[0][1];
        } else {
            start = m.index;
            end = m.index + m[0].length;
        }
        results.push({ start, end });
        if (regex.lastIndex <= start) regex.lastIndex = start + 1;
        if (end === start) regex.lastIndex = start + 1;
    }
    return results;
}

/** Letters and digits only, so rendered text compares to its source. */
function bareText(text) {
    return text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '');
}

function commonPrefixLength(a, b) {
    let n = 0;
    while (n < a.length && n < b.length && a[n] === b[n]) n++;
    return n;
}

/** The source line around a search hit, in both directions from the match. */
function hitContext(line, query) {
    const at = Math.max(0, line.toLowerCase().indexOf(query.toLowerCase()));
    return { before: bareText(line.slice(0, at)), after: bareText(line.slice(at + query.length)) };
}

/**
 * Which match in the preview a workspace search hit stands for. A hit is a
 * line of source and the preview shows rendered text, so the match whose
 * surroundings read most like that line wins.
 * - lines: the file's hits, as source lines in order; index: the one to find.
 * - query: the text searched for.
 * - contexts: [{ before, after }], the text around each match in document
 *   order, with a line break wherever the source or the layout has one.
 * Returns an index into contexts, or -1 when there are none.
 */
export function matchForSearchHit(lines, index, query, contexts) {
    if (!contexts.length) return -1;
    const reversed = (text) => [...text].reverse();
    const hits = lines.map((line) => hitContext(line, query));
    const hit = hits[index];
    const fits = contexts.map(({ before, after }) => ({
        shared: commonPrefixLength(reversed(hit.before), reversed(bareText(before)))
            + commonPrefixLength([...hit.after], [...bareText(after)]),
        // How much its own line holds: decides between a line that is the
        // whole hit and one that merely contains it.
        length: bareText(before.split('\n').at(-1)).length + bareText(after.split('\n')[0]).length,
    }));
    const shared = Math.max(...fits.map((fit) => fit.shared));
    const closest = fits.filter((fit) => fit.shared === shared);
    const length = Math.min(...closest.map((fit) => fit.length));
    const candidates = fits.flatMap((fit, i) => (fit.shared === shared && fit.length === length ? [i] : []));
    // Lines that read the same can only be told apart by their order.
    const nth = hits.slice(0, index)
        .filter((h) => h.before === hit.before && h.after === hit.after).length;
    return candidates[Math.min(nth, candidates.length - 1)];
}

/**
 * Calculate the next find result index.
 * direction: 1 for next, -1 for previous
 */
function nextFindIndex(currentIndex, totalResults, direction) {
    if (totalResults === 0) return -1;
    if (direction === 1) {
        return (currentIndex + 1) % totalResults;
    }
    return currentIndex <= 0 ? totalResults - 1 : currentIndex - 1;
}

// Elements that do not interrupt the text around them. Anything else (a
// paragraph, a table cell, a list item) starts a new stretch of text.
const INLINE_TAGS = new Set(['A', 'ABBR', 'B', 'BDI', 'BDO', 'CITE', 'CODE', 'DEL', 'DFN', 'EM', 'I', 'INS',
    'KBD', 'MARK', 'Q', 'S', 'SAMP', 'SMALL', 'SPAN', 'STRIKE', 'STRONG', 'SUB', 'SUP', 'TIME', 'TT', 'U', 'VAR']);

/** The document's visible text, and the text nodes it came from. */
function collectFindText(container) {
    const segments = []; // { node, start }: node's text begins at text[start]
    let text = '';
    let source = ''; // the same characters, with the source's line breaks
    let lastBlock = null;
    const walker = document.createTreeWalker(container, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
        acceptNode(node) {
            if (node.nodeType === Node.TEXT_NODE) return NodeFilter.FILTER_ACCEPT;
            // Diagrams, and the hidden MathML copy of rendered math.
            if (node.matches('script, style, svg, .katex-mathml')) return NodeFilter.FILTER_REJECT;
            return node.tagName === 'BR' ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        },
    });
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        if (node.nodeType !== Node.TEXT_NODE) {
            text += '\n';
            source += '\n';
            continue;
        }
        let block = node.parentElement;
        while (block !== container && INLINE_TAGS.has(block.tagName)) block = block.parentElement;
        if (block !== lastBlock) {
            text += '\n';
            source += '\n';
        }
        lastBlock = block;
        segments.push({ node, start: text.length });
        // Outside <pre>, a line break in the source reads as a space.
        text += block.closest('pre') ? node.nodeValue : node.nodeValue.replace(/\s/g, ' ');
        source += node.nodeValue;
    }
    return { text, source, segments };
}

/**
 * - container: the rendered document.
 * - programmatic(scroll): runs a scroll that is not the user's own.
 * - onTextNodesReplaced(): highlights were put in or taken out.
 * search, step and clear are the find bar's (see find-bar.js).
 */
export function createPreviewFind({ container, programmatic, onTextNodesReplaced }) {
    let spans = []; // per match, the spans that cover it
    let current = -1;
    // What the last search ran on, its line breaks intact, for the text around
    // each match.
    let source = '';
    let matches = [];

    function search(query, { matchCase, wholeWord, keepPosition }) {
        const kept = current;
        clear();

        const regex = buildFindRegex(query, { matchCase, wholeWord });
        if (!regex) return 0;

        const { text, source: withBreaks, segments } = collectFindText(container);
        matches = collectFindMatches(text, regex);
        source = withBreaks;
        spans = matches.map(() => []);

        let first = 0; // the first match that may reach into this segment
        for (const { node, start } of segments) {
            const value = node.nodeValue;
            const end = start + value.length;
            while (first < matches.length && matches[first].end <= start) first++;
            if (first === matches.length) break;
            if (matches[first].start >= end) continue;
            const frag = document.createDocumentFragment();
            let cursor = 0;
            for (let i = first; i < matches.length && matches[i].start < end; i++) {
                const from = Math.max(0, matches[i].start - start);
                const to = Math.min(value.length, matches[i].end - start);
                if (from > cursor) frag.append(value.slice(cursor, from));
                const span = document.createElement('span');
                span.className = 'find-match';
                span.textContent = value.slice(from, to);
                frag.append(span);
                spans[i].push(span);
                cursor = to;
            }
            if (cursor < value.length) frag.append(value.slice(cursor));
            node.replaceWith(frag);
        }
        if (matches.length) onTextNodesReplaced();

        if (spans.length > 0) {
            current = keepPosition ? Math.min(Math.max(kept, 0), spans.length - 1) : 0;
            markCurrent(!keepPosition);
        }
        return spans.length;
    }

    /** The text before and after each match, for matchForSearchHit. */
    function contexts() {
        const REACH = 200;
        return matches.map(({ start, end }) => ({
            before: source.slice(Math.max(0, start - REACH), start),
            after: source.slice(end, end + REACH),
        }));
    }

    function markCurrent(scroll) {
        spans.forEach((parts, i) => {
            for (const span of parts) span.classList.toggle('active', i === current);
        });
        const span = spans[current]?.[0];
        if (!span || !scroll) return;
        programmatic(() => span.scrollIntoView({ behavior: 'smooth', block: 'center' }));
    }

    /** Take the highlights out of the page. The position stays, for a search
     *  that puts them back. */
    function clearHighlights() {
        matches = [];
        if (spans.length === 0) return;
        const parents = new Set();
        for (const span of spans.flat()) {
            const parent = span.parentNode;
            if (!parent) continue;
            parent.replaceChild(document.createTextNode(span.textContent), span);
            parents.add(parent);
        }
        for (const p of parents) p.normalize();
        spans = [];
        onTextNodesReplaced();
    }

    function clear() {
        clearHighlights();
        current = -1;
    }

    function step(direction) {
        if (direction !== 0) {
            current = nextFindIndex(current, spans.length, direction);
            markCurrent(true);
        }
        return current;
    }

    /** Go to the match that `lines[index]` stands for (see matchForSearchHit).
     *  `searchAgain` counts anew, keeping the position. */
    function goToHit(lines, index, query, searchAgain) {
        const match = matchForSearchHit(lines, index, query, contexts());
        if (match < 0) return;
        current = match;
        searchAgain();
        markCurrent(true);
    }

    return { search, step, clear, clearHighlights, goToHit };
}
