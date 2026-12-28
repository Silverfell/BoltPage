// Shared constants and utilities for preview (main.js) and editor (editor.js)

import {
    KIND_MARKDOWN,
    KIND_JSON,
    KIND_YAML,
    KIND_TXT,
    KIND_PDF,
} from './constants.js';

// Font size boundaries (shared between preview and editor windows)
export const DEFAULT_FONT_SIZE = 18;
export const MIN_FONT_SIZE = 14;
export const MAX_FONT_SIZE = 24;

const KIND_BY_EXTENSION = {
    md: KIND_MARKDOWN,
    markdown: KIND_MARKDOWN,
    mdown: KIND_MARKDOWN,
    mkd: KIND_MARKDOWN,
    mkdn: KIND_MARKDOWN,
    json: KIND_JSON,
    yaml: KIND_YAML,
    yml: KIND_YAML,
    txt: KIND_TXT,
    pdf: KIND_PDF,
};

// The one extension-to-kind rule; null for an extension with no kind.
// The Rust side holds the same rule for rendering (markrust_core::Kind).
export function kindFromPath(filePath) {
    const match = /\.([^./\\]+)$/.exec(String(filePath || ''));
    return (match && KIND_BY_EXTENSION[match[1].toLowerCase()]) || null;
}

export function clampFontSize(fontSize) {
    const parsed = Number.parseInt(fontSize, 10);
    if (!Number.isFinite(parsed)) return DEFAULT_FONT_SIZE;
    return Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, parsed));
}

export function setBadgeState(element, text, tone = null, hidden = false) {
    if (!element) return;
    element.hidden = hidden;
    if (hidden) return;
    element.textContent = text;
    element.classList.remove('badge-tone-accent', 'badge-tone-success', 'badge-tone-warning');
    if (tone) {
        element.classList.add(`badge-tone-${tone}`);
    }
}

/** Show the text size between a window's A- and A+ buttons, whose ids start
 *  with `prefix`. */
export function showFontSize(prefix, fontSize) {
    const el = (name) => document.getElementById(`${prefix}font-size-${name}`);
    el('indicator').textContent = `${fontSize}px`;
    el('decrease-btn').disabled = fontSize <= MIN_FONT_SIZE;
    el('increase-btn').disabled = fontSize >= MAX_FONT_SIZE;
}

export function applyThemeToDocument(theme) {
    document.documentElement.setAttribute('data-theme', theme);
}

// === Font presets ===============================================

export const DEFAULT_DOCUMENT_FONT_ID = 'serif-iowan';
export const DEFAULT_EDITOR_FONT_ID = 'mono-plex';

export const DOCUMENT_FONT_PRESETS = [
    { id: 'serif-iowan',
      stack: '"Iowan Old Style", "Palatino Linotype", "Book Antiqua", Georgia, serif' },
    { id: 'sans-system',
      stack: '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Helvetica Neue", "Segoe UI", system-ui, sans-serif' },
    { id: 'mono-plex',
      stack: '"IBM Plex Mono", "SFMono-Regular", Consolas, monospace' },
];

export const EDITOR_FONT_PRESETS = [
    { id: 'mono-plex',
      stack: '"IBM Plex Mono", "SFMono-Regular", Consolas, monospace' },
    { id: 'mono-jetbrains',
      stack: '"JetBrains Mono", "IBM Plex Mono", Consolas, monospace' },
    { id: 'mono-sf',
      stack: '"SF Mono", "SFMono-Regular", Menlo, Consolas, monospace' },
];

export function resolveFontStack(kind, id) {
    const list = kind === 'editor' ? EDITOR_FONT_PRESETS : DOCUMENT_FONT_PRESETS;
    const fallback = kind === 'editor' ? DEFAULT_EDITOR_FONT_ID : DEFAULT_DOCUMENT_FONT_ID;
    const hit = list.find(p => p.id === id) || list.find(p => p.id === fallback) || list[0];
    return hit.stack;
}

/**
 * Apply font family preferences by writing CSS custom properties.
 * When a given id is null/undefined, the corresponding property is left unchanged.
 */
export function applyFontFamily({ documentId, editorId } = {}) {
    const root = document.documentElement;
    if (documentId) {
        root.style.setProperty('--document-font-family', resolveFontStack('document', documentId));
    }
    if (editorId) {
        root.style.setProperty('--editor-font-family', resolveFontStack('editor', editorId));
    }
}
