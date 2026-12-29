// Where the source lines of a text, JSON or YAML file are in the preview.

import { KIND_JSON, KIND_YAML, KIND_TXT } from './constants.js';

// Line height over font size, where the page does not give one in pixels.
const LINE_HEIGHT_FALLBACK = 1.4;

/**
 * Line positions in a text file, whose long lines wrap to several rows.
 * topOf(line) and at(offset) are measured from the first line's top.
 */
function wrappedLines(pre, lineHeight) {
    // Where each line starts: a text node (find highlights split them) and an
    // offset into it.
    const starts = [];
    const walker = document.createTreeWalker(pre, NodeFilter.SHOW_TEXT);
    let lineOpen = false;
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const text = node.nodeValue;
        for (let from = 0; from < text.length;) {
            if (!lineOpen) starts.push([node, from]);
            const end = text.indexOf('\n', from);
            lineOpen = end === -1;
            from = lineOpen ? text.length : end + 1;
        }
    }
    const range = document.createRange();
    const rowTop = (i) => {
        const [node, offset] = starts[i];
        range.setStart(node, offset);
        range.setEnd(node, offset + 1);
        const rect = range.getBoundingClientRect();
        return rect.height ? rect.top : null;
    };
    // An empty line may have no box of its own; it is one row above the next.
    const absoluteTop = (i) => {
        for (let next = i; next < starts.length; next++) {
            const top = rowTop(next);
            if (top !== null) return top - (next - i) * lineHeight;
        }
        return pre.getBoundingClientRect().bottom;
    };
    const topOf = (line) => {
        const i = Math.min(Math.max(1, line), starts.length) - 1;
        return i <= 0 ? 0 : absoluteTop(i) - absoluteTop(0);
    };
    const at = (offset) => {
        let low = 1;
        let high = Math.max(1, starts.length);
        while (low < high) {
            const mid = Math.ceil((low + high) / 2);
            if (topOf(mid) <= offset + 0.5) low = mid;
            else high = mid - 1;
        }
        return low;
    };
    return { topOf, at };
}

/**
 * - container: the rendered document; scroller: the element it scrolls in.
 * - kind(): the document's kind. Markdown has no line positions.
 * The positions are measured once; invalidate() after anything that moves or
 * replaces the text.
 */
export function createLinePositions({ container, scroller, kind }) {
    let cached = null; // { pre, lines, preTop }

    function measure() {
        if (cached?.pre.isConnected) return cached;
        cached = null;
        const isText = kind() === KIND_TXT;
        let pre = null;
        if (kind() === KIND_JSON || kind() === KIND_YAML) pre = container.querySelector('.highlight pre');
        else if (isText) pre = container.querySelector('pre.plain-text');
        if (!pre) return null;
        const style = window.getComputedStyle(pre);
        const lineHeight = parseFloat(style.lineHeight) || LINE_HEIGHT_FALLBACK * (parseFloat(style.fontSize) || 16);
        // The first line's top within the scrolled content
        const preTop = pre.getBoundingClientRect().top + parseFloat(style.paddingTop)
            - scroller.getBoundingClientRect().top + scroller.scrollTop;
        const lines = isText
            ? wrappedLines(pre, lineHeight)
            // Highlighted source never wraps: every line is one row.
            : { topOf: (line) => (line - 1) * lineHeight, at: (offset) => Math.floor(offset / lineHeight) + 1 };
        cached = { pre, lines, preTop };
        return cached;
    }

    /** The line at the top of the view, or null when there are no lines. */
    function topLine() {
        const m = measure();
        return m && m.lines.at(Math.max(0, scroller.scrollTop - m.preTop));
    }

    /** Scroll `line` to the top. False when there are no lines. */
    function scrollTo(line) {
        const m = measure();
        if (!m) return false;
        scroller.scrollTop = m.preTop + m.lines.topOf(Math.max(1, line));
    }

    return { topLine, scrollTo, invalidate: () => { cached = null; } };
}
