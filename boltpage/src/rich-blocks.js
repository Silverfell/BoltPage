// Math and diagrams in the preview. KaTeX and Mermaid are large, so each is
// loaded when the first document needs it.

import { collectRenderTargets } from './preview-patcher.js';

/** Load a vendored script and resolve to the global it defines. */
function loadScript(src, name) {
    return new Promise((resolve, reject) => {
        const s = document.createElement('script');
        s.src = src;
        s.onload = () => resolve(window[name]);
        s.onerror = reject;
        document.head.appendChild(s);
    });
}

/**
 * - container: the rendered document.
 * - theme(): the app's theme, which the diagrams follow.
 */
export function createRichBlocks({ container, theme }) {
    let katexReady = null;
    let mermaidReady = null;

    function ensureKatex() {
        katexReady ??= loadScript('/assets/vendor/katex/katex.min.js', 'katex');
        return katexReady;
    }

    function configureMermaid(mermaid) {
        mermaid.initialize({
            startOnLoad: false,
            theme: theme() === 'light' ? 'default' : 'dark',
            securityLevel: 'strict',
        });
    }

    function ensureMermaid() {
        mermaidReady ??= loadScript('/assets/vendor/mermaid/mermaid.min.js', 'mermaid').then((mermaid) => {
            configureMermaid(mermaid);
            return mermaid;
        });
        return mermaidReady;
    }

    async function renderMath(scope) {
        const nodes = collectRenderTargets(scope, '.math');
        if (!nodes.length) return;
        let katex;
        try { katex = await ensureKatex(); }
        catch (e) { console.error('Failed to load KaTeX:', e); return; }
        for (const el of nodes) {
            const display = el.classList.contains('math-display');
            const src = el.textContent || '';
            el.dataset.bpSrc = src;
            try {
                katex.render(src, el, { displayMode: display, throwOnError: false });
            } catch (err) {
                // Leave the original text on failure.
                console.warn('KaTeX render failed for:', src, err);
            }
        }
    }

    // Settles when every diagram asked for so far has been drawn, or has failed.
    let mermaidIdle = Promise.resolve();

    function renderMermaid(scope) {
        const drawing = drawMermaid(scope);
        mermaidIdle = Promise.all([mermaidIdle, drawing]);
        return drawing;
    }

    async function drawMermaid(scope) {
        const nodes = collectRenderTargets(scope, 'pre.mermaid');
        if (!nodes.length) return;
        let mermaid;
        try { mermaid = await ensureMermaid(); }
        catch (e) { console.error('Failed to load Mermaid:', e); return; }
        // Mermaid replaces the source with SVG; a theme change needs it again.
        for (const node of nodes) {
            if (node.dataset.bpSrc === undefined) node.dataset.bpSrc = node.textContent;
        }
        try {
            await mermaid.run({ nodes });
        } catch (err) {
            console.warn('Mermaid run failed:', err);
        }
    }

    /** Draw the diagrams again, in the colours of the theme now set. */
    async function redrawMermaid() {
        if (!mermaidReady) return;
        try {
            configureMermaid(await mermaidReady);
        } catch (err) {
            console.warn('Mermaid re-initialize failed:', err);
        }
        // Restore each diagram's source and clear the processed marker, otherwise
        // mermaid.run skips them and the old theme's SVG stays.
        for (const node of container.querySelectorAll('pre.mermaid')) {
            if (node.dataset.bpSrc !== undefined) {
                node.removeAttribute('data-processed');
                node.textContent = node.dataset.bpSrc;
            }
        }
        await renderMermaid(container);
    }

    /** Math and diagrams as this preview renders them, for the exported file.
     *  Math becomes MathML, which needs neither KaTeX's stylesheet nor its fonts. */
    async function renderedBlocks() {
        const blocks = [];
        const math = container.querySelectorAll('.math');
        if (math.length) {
            const katex = await ensureKatex();
            for (const el of math) {
                const display = el.classList.contains('math-display');
                const source = el.dataset.bpSrc ?? el.textContent;
                blocks.push({
                    kind: display ? 'math-display' : 'math-inline',
                    source,
                    html: katex.renderToString(source, { displayMode: display, throwOnError: false, output: 'mathml' }),
                });
            }
        }
        await mermaidIdle;
        for (const el of container.querySelectorAll('pre.mermaid')) {
            const svg = el.querySelector('svg');
            if (svg) blocks.push({ kind: 'mermaid', source: el.dataset.bpSrc, html: svg.outerHTML });
        }
        return blocks;
    }

    return { renderMath, renderMermaid, redrawMermaid, renderedBlocks };
}
