import {
    kindFromPath,
    applyThemeToDocument,
    applyFontFamily,
    resolveFontStack,
    setBadgeState,
    showFontSize,
} from './shared.js';
import {
    EVENT_FILE_CHANGED,
    EVENT_EDITOR_WINDOW_CLOSED,
    EVENT_EDITOR_BUFFER_CHANGED,
    EVENT_EXPORT_REQUESTED,
    EVENT_WORKSPACE_CHANGED,
    EVENT_MENU_OPEN,
    EVENT_MENU_OPEN_FOLDER,
    EVENT_MENU_CLOSE,
    EVENT_MENU_FIND,
    EVENT_MENU_FIND_NEXT,
    EVENT_MENU_FIND_PREV,
    EVENT_MENU_FIND_USE_SELECTION,
    EVENT_MENU_FIND_REPLACE,
    EVENT_MENU_EXPORT_HTML,
    EVENT_MENU_COMMAND_PALETTE,
    KIND_MARKDOWN,
    KIND_JSON,
    KIND_YAML,
    KIND_TXT,
    KIND_PDF,
} from './constants.js';
import { createPreviewPatcher, collectRenderTargets } from './preview-patcher.js';
import { createScrollSync } from './scroll-sync.js';
import { createAppearance, savePreference } from './appearance.js';
import { createFindBar } from './find-bar.js';
import { createCommands } from './commands.js';
import { createCommandPalette } from './command-palette.js';
import { IS_MAC, setupKeyboardShortcuts, setupChordShortcuts, showShortcuts } from './shortcuts.js';
import { createPreviewFind } from './preview-find.js';
import { createLinePositions } from './line-positions.js';
import { createRichBlocks } from './rich-blocks.js';
import { createWorkspace } from './workspace.js';

const { invoke } = window.__TAURI__.core;
const { getCurrentWindow } = window.__TAURI__.window;
const { listen } = window.__TAURI__.event;

const appWindow = getCurrentWindow();
const previewContainer = document.getElementById('markdown-content');
const contentEl = document.querySelector('.content-wrapper'); // scrolls the preview

let currentFilePath = null;
// Last path registered with open_tracked_file. Window-created opens are
// registered by Rust, so this is seeded with the initial path at boot.
let lastTrackedPath = null;
let currentKind = KIND_MARKDOWN;
let currentPdfUrl = null;
let updateStatusTimeout = null;
let tocVisible = true;
let tocScrollDebounce = null;

const linePositions = createLinePositions({
    container: previewContainer,
    scroller: contentEl,
    kind: () => currentKind,
});

// Synced prefs (appearance.js) and how this window shows them.
const appearance = createAppearance({ invoke, listen, effects: {
    theme: async (theme) => {
        applyThemeToDocument(theme);
        updateViewMenuState();
        await ensureSyntaxCss(theme);
        richBlocks.redrawMermaid().catch(() => {});
    },
    fontSize: (fontSize) => {
        const anchor = currentFilePath ? scrollSync.top() : null;
        document.documentElement.style.setProperty('--document-font-size', `${fontSize}px`);
        linePositions.invalidate();
        updateViewMenuState();
        requestAnimationFrame(() => scrollSync.scrollTo(anchor));
    },
    toolbarDensity: (density) => {
        document.documentElement.dataset.toolbarDensity = density;
        updateViewMenuState();
    },
    documentFont: (id) => {
        applyFontFamily({ documentId: id });
        updateViewMenuState();
    },
    editorFont: (id) => {
        applyFontFamily({ editorId: id });
        updateViewMenuState();
    },
} });

/** The document's headings, in order. */
function headings() {
    return previewContainer.querySelectorAll('h1, h2, h3, h4, h5, h6');
}

function currentSidebarModeLabel() {
    if (!currentFilePath) return 'Context Rail';
    return currentKind === KIND_MARKDOWN && headings().length > 0 ? 'Contents Rail' : 'Info Rail';
}

function updateViewMenuState() {
    document.querySelectorAll('.theme-option').forEach(btn => {
        btn.classList.toggle('active', btn.dataset.themeChoice === appearance.get('theme'));
    });

    const railToggle = document.getElementById('rail-toggle-option');
    const railTitle = document.getElementById('rail-toggle-title');
    const railCaption = document.getElementById('rail-toggle-caption');
    const railState = document.getElementById('rail-toggle-state');
    if (!railToggle || !railTitle || !railCaption || !railState) return;

    const railLabel = currentSidebarModeLabel();
    railTitle.textContent = railLabel;
    railCaption.textContent = currentFilePath
        ? (railLabel === 'Contents Rail'
            ? 'Keep the outline and document details visible beside the preview.'
            : 'Keep file details and workflow state visible beside the preview.')
        : 'Remember whether the context panel opens with each document.';
    railState.textContent = tocVisible ? 'On' : 'Off';
    railToggle.classList.toggle('active', tocVisible);
    railToggle.setAttribute('aria-pressed', tocVisible ? 'true' : 'false');

    showFontSize('', appearance.get('fontSize'));

    document.querySelectorAll('.density-option').forEach(btn => {
        btn.classList.toggle('active', btn.dataset.density === appearance.get('toolbarDensity'));
    });

    document.querySelectorAll('.doc-font-option').forEach(btn => {
        btn.classList.toggle('active', btn.dataset.font === appearance.get('documentFont'));
    });
    document.querySelectorAll('.ed-font-option').forEach(btn => {
        btn.classList.toggle('active', btn.dataset.font === appearance.get('editorFont'));
    });
}

/** A button's tooltip: what it does and the key for it. */
function withKeys(label, commandId) {
    return `${label} (${commands.hint(commandId)})`;
}

function updateExportButtonState() {
    const exportBtn = document.getElementById('export-btn');
    if (!exportBtn) return;
    if (!currentFilePath || currentKind === KIND_PDF) {
        exportBtn.setAttribute('disabled', 'true');
        exportBtn.title = currentKind === KIND_PDF
            ? 'HTML export is unavailable for PDF files'
            : 'Open a file to export HTML';
    } else {
        exportBtn.removeAttribute('disabled');
        exportBtn.title = withKeys('Export HTML', 'export-html');
    }
}

function updateFindButtonState() {
    const findBtn = document.getElementById('find-btn');
    if (!findBtn) return;
    if (!currentFilePath) {
        findBtn.setAttribute('disabled', 'true');
        findBtn.title = 'Open a file to search';
        return;
    }
    if (currentKind === KIND_PDF) {
        findBtn.setAttribute('disabled', 'true');
        findBtn.title = 'Search is unavailable for PDF files';
        return;
    }
    findBtn.removeAttribute('disabled');
    findBtn.title = withKeys('Find', 'find');
}

async function ensureSyntaxCss(theme) {
    try {
        // Paper is white, so printing takes the light colours.
        const [css, printCss] = await Promise.all([
            invoke('get_syntax_css', { theme }),
            invoke('get_syntax_css', { theme: 'light' }),
        ]);
        let styleEl = document.getElementById('syntax-css');
        if (!styleEl) {
            styleEl = document.createElement('style');
            styleEl.id = 'syntax-css';
            document.head.appendChild(styleEl);
            // The user stylesheet must stay last in the cascade; this invoke
            // can resolve after ensureCustomCss appended it at boot.
            const userCss = document.getElementById('user-css');
            if (userCss) document.head.appendChild(userCss);
        }
        styleEl.textContent = `@media screen {\n${css}\n}\n@media print {\n${printCss}\n}`;
    } catch (err) {
        console.error('Failed to load syntax CSS:', err);
    }
}

/**
 * Load the user's stylesheet into a <style> kept last in <head>, so it wins
 * the cascade over theme and syntax styles.
 */
async function ensureCustomCss() {
    try {
        const css = await invoke('get_custom_css');
        let styleEl = document.getElementById('user-css');
        if (!styleEl) {
            styleEl = document.createElement('style');
            styleEl.id = 'user-css';
        }
        if (styleEl.textContent !== css) styleEl.textContent = css;
        document.head.appendChild(styleEl);
    } catch (err) {
        console.error('Failed to load custom CSS:', err);
    }
}

// Every preview render goes through the patcher (see preview-patcher.js).
const richBlocks = createRichBlocks({ container: previewContainer, theme: () => appearance.get('theme') });
const previewPatcher = createPreviewPatcher({
    container: previewContainer,
    parse: (html) => {
        const range = document.createRange();
        range.selectNodeContents(previewContainer);
        return Array.from(range.createContextualFragment(html).childNodes);
    },
    enhancers: [richBlocks.renderMath, richBlocks.renderMermaid, loadLocalImages],
    find: { beforePatch: () => previewFind.clearHighlights(), afterPatch: () => findBar.contentChanged() },
    onOutlineChanged: buildTOC,
    onMetricsInvalidated: linePositions.invalidate,
});

/** Show a short message in the header's status pill. */
function flashStatus(text, tone, ms = 2500) {
    const pill = document.getElementById('update-status');
    if (!pill) return;
    setBadgeState(pill, text, tone, false);
    clearTimeout(updateStatusTimeout);
    updateStatusTimeout = setTimeout(() => setBadgeState(pill, '', null, true), ms);
}

async function exportHtml() {
    if (!currentFilePath) return;
    if (currentKind === KIND_PDF) return;
    try {
        const saved = await invoke('save_html_export', {
            path: currentFilePath,
            theme: appearance.get('theme'),
            documentFontStack: resolveFontStack('document', appearance.get('documentFont')),
            rendered: await richBlocks.renderedBlocks(),
        });
        if (saved) flashStatus('Exported', 'success');
    } catch (err) {
        console.error('HTML export failed:', err);
        flashStatus(`Export failed: ${err?.message || err}`, 'warning', 8000);
    }
}

const workspace = createWorkspace({
    invoke,
    currentFile: () => currentFilePath,
    openFile,
    openHit: openSearchHit,
    showSidebar: () => { if (!tocVisible) toggleTOC(); },
    folderOrTabChanged: buildTOC,
});

/** Open a hit's file with the find bar on the match the hit stands for. */
async function openSearchHit(hit, hits, query) {
    await openFile(hit.path);
    if (currentFilePath !== hit.path) return; // another file was opened meanwhile
    findBar.open(query);
    const inFile = hits.filter(h => h.path === hit.path);
    previewFind.goToHit(inFile.map(h => h.preview), inFile.indexOf(hit), query, findBar.contentChanged);
}

/** Cmd+O / File > Open: fuzzy switcher when a workspace is set, dialog otherwise. */
function openFileSmart() {
    return workspace.folder ? workspace.openSwitcher() : openFile();
}

/** Show the sidebar, or the button that opens it; neither while there is no
 *  file and no folder to show in it. */
function applySidebarVisibility() {
    const hasContent = !!(currentFilePath || workspace.folder);
    document.getElementById('toc-sidebar').classList.toggle('show', hasContent && tocVisible);
    document.getElementById('toc-open-btn').hidden = !hasContent || tocVisible;
}

function buildTOC() {
    const tocNav = document.getElementById('toc-nav');
    const sidebarLabel = document.querySelector('.sidebar-label');
    const sidebarCaption = document.querySelector('.sidebar-caption');

    tocNav.innerHTML = '';
    applySidebarVisibility();

    if (!currentFilePath) {
        updateViewMenuState();
        workspace.updateTabs();
        return;
    }

    const found = headings();
    const isMarkdownWithHeadings = currentKind === KIND_MARKDOWN && found.length > 0;

    sidebarLabel.textContent = isMarkdownWithHeadings ? 'Contents' : 'Document';
    sidebarCaption.textContent = isMarkdownWithHeadings ? 'Markdown outline' : 'Document details';

    updateViewMenuState();
    // The Files and Search tabs put their own labels over these.
    workspace.updateTabs();

    if (!isMarkdownWithHeadings) {
        return;
    }

    found.forEach((heading, i) => {
        const level = parseInt(heading.tagName[1], 10);
        const link = document.createElement('a');
        link.className = 'toc-link';
        link.textContent = heading.textContent;
        link.style.paddingLeft = ((level - 1) * 12) + 'px';
        link.dataset.index = i;
        link.addEventListener('click', (e) => {
            e.preventDefault();
            scrollContentToHeading(heading);
        });
        tocNav.appendChild(link);
    });
}

/**
 * Scroll .content-wrapper so the heading sits near the top. Clamped by hand:
 * scrollIntoView({block:'start'}) scrolls past the end in WebKit when the last
 * section is short.
 */
function scrollContentToHeading(heading) {
    const wrapRect = contentEl.getBoundingClientRect();
    const headRect = heading.getBoundingClientRect();
    const desired = headRect.top - wrapRect.top + contentEl.scrollTop - 8;
    const maxScroll = Math.max(0, contentEl.scrollHeight - contentEl.clientHeight);
    const target = Math.min(Math.max(0, desired), maxScroll);
    scrollSync.programmatic(() => contentEl.scrollTo({ top: target, behavior: 'smooth' }));
}

function updateActiveTOCLink() {
    const tocNav = document.getElementById('toc-nav');
    if (!tocNav || !tocNav.children.length) return;

    const found = headings();
    if (!found.length) return;
    const wrapperTop = contentEl.getBoundingClientRect().top;

    let activeIndex = 0;
    for (let i = 0; i < found.length; i++) {
        const rect = found[i].getBoundingClientRect();
        if (rect.top - wrapperTop <= 8) {
            activeIndex = i;
        } else {
            break;
        }
    }

    const links = tocNav.querySelectorAll('.toc-link');
    links.forEach((link, i) => {
        link.classList.toggle('active', i === activeIndex);
    });

    // Scroll the active link into view within the sidebar
    const activeLink = links[activeIndex];
    if (activeLink) {
        const sidebar = document.getElementById('toc-sidebar');
        const linkTop = activeLink.offsetTop;
        const sidebarScroll = sidebar.scrollTop;
        const sidebarHeight = sidebar.clientHeight;
        if (linkTop < sidebarScroll || linkTop > sidebarScroll + sidebarHeight - 30) {
            activeLink.scrollIntoView({ block: 'nearest' });
        }
    }
}

function toggleTOC() {
    tocVisible = !tocVisible;
    applySidebarVisibility();
    savePreference(invoke, 'toc_visible', tocVisible);
    updateViewMenuState();
}

// Loads can overlap when a file is slow to read: only the newest may touch the
// window.
let loadSequence = 0;
let opening = null; // the open under way, { path }
// Registrations go out one at a time, so the last one Rust sees is the newest.
let trackingQueue = Promise.resolve();

/** Show `filePath` in this window; without one, ask for a file. */
async function openFile(filePath) {
    if (!filePath) {
        filePath = await invoke('open_file_dialog');
        if (!filePath) return;
    }

    const sequence = ++loadSequence;
    const open = { path: filePath };
    opening = open;
    try {
        // Before rendering: this also grants access to a file opened from the
        // recents.
        if (filePath !== lastTrackedPath) {
            lastTrackedPath = filePath;
            trackingQueue = trackingQueue
                .then(() => invoke('open_tracked_file', { path: filePath }))
                .catch((e) => console.error('Failed to register file open:', e));
        }
        await trackingQueue;
        if (opening !== open) return;
        await load(filePath, sequence);
        if (opening !== open) return;
        await showWindow();
        await startFileWatcher();
    } catch (err) {
        console.error('Failed to open file:', err);
    } finally {
        if (opening === open) opening = null;
    }
}

/** Show the file as it is on disk now. `byUser`: the user asked, so images are
 *  read again too, and the file is watched anew in case its folder was gone for
 *  a while. A reload after every save does neither. */
async function refreshFile({ byUser = false } = {}) {
    if (!currentFilePath) return;
    // Another file is on its way in; reloading this one would replace it.
    if (!opening || opening.path === currentFilePath) {
        try {
            await load(currentFilePath, ++loadSequence);
            if (byUser) {
                await loadLocalImages(previewContainer, { again: true });
                await startFileWatcher();
            }
        } catch (err) {
            console.error('Failed to reload file:', err);
        }
    }
    document.getElementById('refresh-indicator').classList.remove('show');
}

/** Read and render `filePath` into the window, unless a newer load began. */
async function load(filePath, sequence) {
    const superseded = () => sequence !== loadSequence;
    const kind = kindFromPath(filePath) || KIND_MARKDOWN;
    const isPdf = kind === KIND_PDF;
    const sameFile = currentFilePath === filePath;
    const anchor = sameFile && !isPdf ? scrollSync.top() : null;

    let html;
    let pdfUrl = null;
    try {
        if (isPdf) {
            const b64 = await invoke('read_file_bytes_b64', { path: filePath });
            if (superseded()) return;
            pdfUrl = showablePdf(b64);
            html = `<embed class="pdf-embed" src="${pdfUrl}" type="application/pdf" />`;
        } else {
            html = await invoke('render_file_to_html', { path: filePath });
        }
    } catch (err) {
        console.error('Failed to load file:', err);
        html = errorPage(err);
    }
    if (superseded()) return;

    currentKind = kind;
    currentFilePath = filePath;
    let fullSwap = true;
    if (!sameFile) previewPatcher.reset();
    if (pdfUrl) previewPatcher.swap(html);
    else fullSwap = previewPatcher.patch(html, { outlineOnFull: true }).full;
    document.body.classList.toggle('pdf-mode', !!pdfUrl);

    await updateEditButtonState();
    if (superseded()) return;
    updateFindButtonState();
    updateExportButtonState();
    workspace.markCurrentFile();
    if (!sameFile) {
        // Another document starts at its top, not where the last one was.
        scrollSync.programmatic(() => { contentEl.scrollTop = 0; });
    } else if (fullSwap) {
        // Restore scroll position only after a full swap; patches leave the
        // scroll untouched and the percent-based anchor would jolt it.
        scrollSync.scrollTo(anchor);
    }
}

/** A URL for the PDF in `b64`, in place of the last one. Three CSP rules allow
 *  blob: for this: object-src for the embed, connect-src for the macOS viewer,
 *  which fetches the file in parts, and frame-src for the Windows one, which
 *  opens it as a frame. */
function showablePdf(b64) {
    const bytes = Uint8Array.from(atob(b64), c => c.charCodeAt(0));
    releasePdf();
    currentPdfUrl = URL.createObjectURL(new Blob([bytes], { type: 'application/pdf' }));
    return currentPdfUrl;
}

function releasePdf() {
    if (currentPdfUrl) URL.revokeObjectURL(currentPdfUrl);
    currentPdfUrl = null;
}

function errorPage(err) {
    const pre = document.createElement('pre');
    pre.style.cssText = 'color: var(--danger, #c00); white-space: pre-wrap;';
    pre.textContent = String(err?.message || err);
    return `<div class="markdown-body">${pre.outerHTML}</div>`;
}

/** Viewer windows are created hidden; show this one now that it has content. */
async function showWindow() {
    try {
        if (!(await appWindow.isVisible())) {
            await invoke('show_window', { windowLabel: appWindow.label });
        }
    } catch (err) {
        console.error('Failed to show window:', err);
    }
}

const scrollSync = createScrollSync({
    adapter: {
        label: appWindow.label,
        filePath: () => currentFilePath,
        kind: () => (currentKind === KIND_PDF ? null : currentKind),
        topLine: linePositions.topLine,
        topPercent() {
            const maxScroll = Math.max(1, contentEl.scrollHeight - contentEl.clientHeight);
            return Math.max(0, Math.min(1, contentEl.scrollTop / maxScroll));
        },
        scrollToLine: linePositions.scrollTo,
        scrollToPercent(percent) {
            const scrollableHeight = contentEl.scrollHeight - contentEl.clientHeight;
            if (scrollableHeight <= 0) return false;
            contentEl.scrollTop = percent * scrollableHeight;
        },
    },
    emit: (payload) => invoke('broadcast_scroll_sync', { payload })
        .catch((e) => console.warn('Failed to broadcast scroll sync:', e)),
    listen,
    clock: window,
});

// --- On-type preview from editor buffers ---
let bufferRenderBusy = false;
let bufferRenderPending = null;

async function renderBufferToPreview(path, kind, content) {
    // Single-flight with latest-pending: renders can't interleave, and only
    // the newest buffered keystroke matters.
    if (bufferRenderBusy) {
        bufferRenderPending = { path, kind, content };
        return;
    }
    bufferRenderBusy = true;
    try {
        let html;
        try {
            html = await invoke('render_buffer_to_html', { kind, content });
        } catch (err) {
            // Mid-typing JSON/YAML is usually invalid; keep the last good render.
            if (kind === KIND_JSON || kind === KIND_YAML) return;
            throw err;
        }
        if (currentFilePath !== path) return; // switched away meanwhile
        previewPatcher.patch(html);
    } catch (err) {
        console.warn('On-type preview render failed:', err);
    } finally {
        bufferRenderBusy = false;
        if (bufferRenderPending) {
            const next = bufferRenderPending;
            bufferRenderPending = null;
            renderBufferToPreview(next.path, next.kind, next.content);
        }
    }
}

function toggleThemeMenu() {
    const menu = document.getElementById('theme-menu');
    menu.classList.toggle('show');
}

async function openEditor() {
    if (!currentFilePath) return;
    if (!isEditableType(currentFilePath)) return;
    try {
        const writable = await invoke('is_writable', { path: currentFilePath });
        if (!writable) return;
    } catch (_) {
        return;
    }
    
    try {
        await invoke('open_editor_window', { 
            filePath: currentFilePath,
            position: scrollSync.top()
        });
    } catch (err) {
        console.error('Failed to open editor:', err);
    }
}

async function fetchRecents() {
    const recentList = document.querySelector('.recent-list');
    if (!recentList) return;
    const welcome = document.querySelector('.welcome-message');
    const welcomeVisible = !!welcome && welcome.isConnected && welcome.offsetParent !== null;
    if (!welcomeVisible) {
        recentList.setAttribute('hidden', '');
        return;
    }
    let files = [];
    try {
        files = await invoke('get_recent_files');
    } catch (err) {
        console.error('Failed to load recent files:', err);
        return;
    }
    if (!Array.isArray(files) || files.length === 0) {
        recentList.setAttribute('hidden', '');
        renderRecentItems(recentList, []);
        return;
    }
    recentList.removeAttribute('hidden');
    renderRecentItems(recentList, files);
}

function renderRecentItems(container, files) {
    const existing = container.querySelectorAll('.recent-item');
    existing.forEach(el => el.remove());
    const frag = document.createDocumentFragment();
    for (const f of files) {
        const item = document.createElement('button');
        item.type = 'button';
        item.className = 'recent-item';
        item.dataset.path = f.path;
        const name = document.createElement('span');
        name.className = 'ri-name';
        name.textContent = f.display_name || f.path;
        const dir = document.createElement('span');
        dir.className = 'ri-path';
        dir.textContent = f.directory || '';
        item.appendChild(name);
        item.appendChild(dir);
        item.addEventListener('click', () => openFile(f.path));
        frag.appendChild(item);
    }
    container.appendChild(frag);
}

async function createNewMarkdownFile() {
    try {
        const windowLabel = await invoke('create_new_markdown_file');
        return windowLabel || null;
    } catch (err) {
        console.error('Failed to create new file:', err);
        return null;
    }
}

async function updateEditButtonState() {
    const editBtn = document.getElementById('edit-btn');
    if (!editBtn) return;
    if (!currentFilePath) {
        editBtn.setAttribute('disabled', 'true');
        editBtn.title = 'Open a file to edit';
        return;
    }
    if (!isEditableType(currentFilePath)) {
        editBtn.setAttribute('disabled', 'true');
        editBtn.title = 'This file type is view-only';
        return;
    }
    try {
        const writable = await invoke('is_writable', { path: currentFilePath });
        if (writable) {
            editBtn.removeAttribute('disabled');
            editBtn.title = withKeys('Edit', 'use-selection-or-edit');
        } else {
            editBtn.setAttribute('disabled', 'true');
            editBtn.title = 'This file is write-protected';
        }
    } catch (e) {
        // On error, be conservative and disable
        editBtn.setAttribute('disabled', 'true');
        editBtn.title = 'Unable to verify edit permission';
    }
}

function isEditableType(filePath) {
    const kind = kindFromPath(filePath);
    return kind !== null && kind !== KIND_PDF;
}

function setupEventListeners() {
    // Paper cannot be unfolded: collapsed sections are open while printing.
    window.addEventListener('beforeprint', () => {
        for (const el of previewContainer.querySelectorAll('details:not([open])')) {
            el.open = true;
            el.dataset.bpOpenedToPrint = '';
        }
    });
    window.addEventListener('afterprint', () => {
        for (const el of previewContainer.querySelectorAll('details[data-bp-opened-to-print]')) {
            el.open = false;
            delete el.dataset.bpOpenedToPrint;
        }
    });

    // Toolbar buttons
    document.getElementById('open-btn').addEventListener('click', () => openFile());
    document.getElementById('new-btn').addEventListener('click', createNewMarkdownFile);
    document.getElementById('refresh-btn').addEventListener('click', () => refreshFile({ byUser: true }));
    document.getElementById('theme-btn').addEventListener('click', toggleThemeMenu);
    document.getElementById('font-size-decrease-btn').addEventListener('click', () => appearance.changeFontSize(-1));
    document.getElementById('font-size-increase-btn').addEventListener('click', () => appearance.changeFontSize(1));
    const railToggleBtn = document.getElementById('rail-toggle-option');
    if (railToggleBtn) railToggleBtn.addEventListener('click', toggleTOC);
    document.getElementById('edit-btn').addEventListener('click', openEditor);
    document.getElementById('export-btn').addEventListener('click', exportHtml);
    const findBtn = document.getElementById('find-btn');
    if (findBtn) findBtn.addEventListener('click', findBar.toggle);
    const welcomeOpenBtn = document.getElementById('welcome-open-btn');
    if (welcomeOpenBtn) welcomeOpenBtn.addEventListener('click', () => document.getElementById('open-btn').click());
    const welcomeFolderBtn = document.getElementById('welcome-folder-btn');
    if (welcomeFolderBtn) welcomeFolderBtn.addEventListener('click', workspace.openFolder);
    const welcomeNewBtn = document.getElementById('welcome-new-btn');
    if (welcomeNewBtn) welcomeNewBtn.addEventListener('click', () => document.getElementById('new-btn').click());
    const tocCloseBtn = document.getElementById('toc-close-btn');
    if (tocCloseBtn) tocCloseBtn.addEventListener('click', toggleTOC);
    const tocOpenBtn = document.getElementById('toc-open-btn');
    if (tocOpenBtn) tocOpenBtn.addEventListener('click', toggleTOC);
    // Theme menu
    document.querySelectorAll('.theme-option').forEach(btn => {
        btn.addEventListener('click', (e) => {
            appearance.set('theme', e.target.dataset.themeChoice);
            toggleThemeMenu();
        });
    });

    // Toolbar density seg buttons
    document.querySelectorAll('.density-option').forEach(btn => {
        btn.addEventListener('click', (e) => {
            appearance.set('toolbarDensity', e.currentTarget.dataset.density);
        });
    });

    // Typography font-family seg buttons
    document.querySelectorAll('.doc-font-option').forEach(btn => {
        btn.addEventListener('click', (e) => appearance.set('documentFont', e.currentTarget.dataset.font));
    });
    document.querySelectorAll('.ed-font-option').forEach(btn => {
        btn.addEventListener('click', (e) => appearance.set('editorFont', e.currentTarget.dataset.font));
    });
    
    // Click outside theme menu to close
    document.addEventListener('click', (e) => {
        const themeMenu = document.getElementById('theme-menu');
        const themeBtn = document.getElementById('theme-btn');
        if (!themeMenu.contains(e.target) && e.target !== themeBtn && !themeBtn.contains(e.target)) {
            themeMenu.classList.remove('show');
        }
    });

    
    setupKeyboardShortcuts(commands.shortcuts);
    setupChordShortcuts(commands.chords);
}

// --- Commands (viewer): keys, menu events and palette entries ---
const notPdf = () => currentKind !== KIND_PDF;
const hasTextFile = () => !!currentFilePath && currentKind !== KIND_PDF;

// Palette order is table order.
const commands = createCommands([
    { id: 'open',        keys: 'Mod+O',       menu: EVENT_MENU_OPEN,        label: 'Open File…',          action: () => openFileSmart() },
    { id: 'open-dialog',                                                    label: 'Open File (Dialog)…', action: () => openFile() },
    { id: 'open-folder', keys: 'Mod+Shift+O', menu: EVENT_MENU_OPEN_FOLDER, label: 'Open Folder…',        action: () => workspace.openFolder() },
    { id: 'new',         keys: 'Mod+N',                                     label: 'New File…',           action: () => createNewMarkdownFile() },
    { id: 'new-window',  keys: 'Mod+Shift+N',                               label: 'New Window',
      action: () => invoke('create_new_window_command').catch(err => console.error('Failed to create new window:', err)) },
    { id: 'ws-search',   keys: 'Mod+Shift+F', label: 'Search in Workspace…', listed: () => !!workspace.folder, action: () => workspace.openSearch() },
    { id: 'close-folder',                     label: 'Close Folder',      available: () => !!workspace.folder, action: () => workspace.closeFolder() },
    { id: 'refresh',     keys: 'Mod+R',       label: 'Refresh',              listed: () => !!currentFilePath, action: () => refreshFile({ byUser: true }) },
    { id: 'toggle-sidebar',                   label: 'Toggle Sidebar',                                        action: () => toggleTOC() },
    { id: 'find',        keys: 'Mod+F',       menu: EVENT_MENU_FIND,      label: 'Find…',
      available: notPdf, listed: hasTextFile, action: () => findBar.open() },
    { id: 'find-next',   keys: 'Mod+G',       menu: EVENT_MENU_FIND_NEXT, label: 'Find Next',
      available: notPdf, listed: hasTextFile, action: () => findBar.next() },
    { id: 'find-prev',   keys: 'Mod+Shift+G', menu: EVENT_MENU_FIND_PREV, label: 'Find Previous',
      available: notPdf, listed: hasTextFile, action: () => findBar.previous() },
    { id: 'export-html', keys: 'Mod+Shift+E', menu: EVENT_MENU_EXPORT_HTML, menuDelay: 50, label: 'Export as HTML…',
      listed: hasTextFile, action: () => exportHtml() },
    { id: 'edit',                             label: 'Edit…', available: hasTextFile, action: () => openEditor() },
    // Cmd+P does nothing on a PDF; the palette entry is always there.
    { id: 'print',       keys: 'Mod+P',       label: 'Print…', available: notPdf, listed: () => true,
      action: () => invoke('print_current_window').catch(err => console.error('Print failed:', err)) },
    { id: 'custom-css',    label: 'Edit Custom CSS…',    action: () => invoke('open_custom_css').catch(console.error) },
    { id: 'reload-css',    label: 'Reload Custom CSS',   action: () => ensureCustomCss() },
    ...appearance.commands,
    { id: 'close',       keys: 'Mod+W',       menu: EVENT_MENU_CLOSE, label: 'Close Window', action: () => appWindow.close() },
    // Not in the palette.
    { id: 'replace',     keys: 'Mod+Alt+F',   menu: EVENT_MENU_FIND_REPLACE, action: () => findBar.openReplace() },
    { id: 'use-selection-or-edit', keys: 'Mod+E', action: () => { if (!findBar.useSelection()) openEditor(); } },
    { id: 'use-selection', menu: EVENT_MENU_FIND_USE_SELECTION, action: () => findBar.useSelection() },
    { id: 'theme-menu',  keys: 'Mod+T',       action: () => toggleThemeMenu() },
    { id: 'select-all',  keys: 'Mod+A',       action: () => selectAllDocument() },
    { id: 'palette',     keys: 'Mod+K Mod+P', menu: EVENT_MENU_COMMAND_PALETTE, action: () => commandPalette.open() },
    { id: 'export-pdf',  keys: 'Mod+Shift+P',
      action: () => invoke('print_current_window').catch(err => console.error('Print failed:', err)) },
    // The Mac's own Quit takes Cmd+Q.
    ...(IS_MAC ? [] : [{ id: 'quit', keys: 'Mod+Q', action: () => invoke('quit_app').catch(err => console.error('Quit failed:', err)) }]),
], { mac: IS_MAC, hasFocus: () => document.hasFocus() });

const commandPalette = createCommandPalette(commands.paletteActions);

function selectAllDocument() {
    // Scope Select All to the rendered document; avoid dragging welcome buttons
    // into the selection when no file is open.
    const sel = window.getSelection();
    if (!sel) return;
    const activeEl = document.activeElement;
    if (activeEl && (activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'INPUT')) {
        activeEl.select();
        return;
    }
    if (!currentFilePath) return;
    const container = document.getElementById('markdown-content');
    if (container) {
        const range = document.createRange();
        range.selectNodeContents(container);
        sel.removeAllRanges();
        sel.addRange(range);
    }
}

function isAllowedExternalUrl(url) {
    try {
        // No base: an anchor or a relative path is not an external URL.
        const u = new URL(url);
        return u.protocol === 'http:' || u.protocol === 'https:';
    } catch (_) {
        return false;
    }
}

// --- In-document anchors and relative links ---

/** Scroll to a `#name` anchor. The Rust render already rewrote links to
 *  heading-slug form, so the prefixed id is the only lookup. */
function navigateToAnchor(rawName) {
    let name;
    try { name = decodeURIComponent(rawName); } catch (_) { name = rawName; }
    const target = document.getElementById('md-' + name);
    if (target) scrollContentToHeading(target);
    else reportDeadLink('No such section in this document');
}

/** Say why a click on a link went nowhere. */
function reportDeadLink(reason) {
    flashStatus(String(reason), 'warning', 5000);
}

/** Resolve a relative link against the current document and open it in-window.
 *  Percent-decoding and fragment/query stripping happen in Rust (URL join). */
async function openRelativeLink(href) {
    if (!currentFilePath || currentKind === KIND_PDF) return;
    try {
        const resolved = await invoke('resolve_doc_link', { base: currentFilePath, href });
        if (!resolved) return;
        await openFile(resolved);
        const fragment = href.split('#')[1];
        if (fragment && currentFilePath === resolved) navigateToAnchor(fragment);
    } catch (err) {
        console.warn('Cannot open link:', href, err);
        reportDeadLink(`Link not opened: ${err?.message || err}`);
    }
}

/**
 * Swap relative image sources (<img src>, <picture> <source srcset>) in
 * `scope` for data: URIs read through Rust: the webview cannot reach the
 * filesystem, and the CSP allows data: images. With `again`, images already
 * swapped in are read from disk once more.
 */
async function loadLocalImages(scope, { again = false } = {}) {
    if (!currentFilePath || currentKind === KIND_PDF) return;
    const docPath = currentFilePath;
    const images = [];
    for (const el of collectRenderTargets(scope, 'img, picture > source')) {
        const attribute = el.tagName === 'SOURCE' ? 'srcset' : 'src';
        const src = (again && el.dataset.bpSrc) || el.getAttribute(attribute) || '';
        if (src && !/^(data:|blob:|https?:)/i.test(src)) {
            images.push({ el, attribute, src });
        } else if (el.tagName === 'SOURCE' && !/^data:/i.test(src)) {
            // The CSP blocks remote images; without this source the picture
            // falls back to one that may load.
            el.remove();
        }
    }
    if (!images.length) return;
    // Small worker pool: each load can move a ~27MB base64 payload over IPC,
    // so an image-heavy document must not fire them all at once.
    const MAX_CONCURRENT_IMAGE_LOADS = 4;
    let next = 0;
    const worker = async () => {
        while (next < images.length) {
            const { el, attribute, src } = images[next++];
            try {
                const asset = await invoke('load_doc_asset', { base: docPath, src });
                if (currentFilePath !== docPath) return;
                el.dataset.bpSrc = src;
                el.setAttribute(attribute, `data:${asset.mime};base64,${asset.data_b64}`);
            } catch (err) {
                if (el.tagName === 'SOURCE') el.remove();
                else el.title = String(err);
            }
        }
    };
    await Promise.all(
        Array.from({ length: Math.min(MAX_CONCURRENT_IMAGE_LOADS, images.length) }, worker)
    );
}

function attachLinkInterceptor() {
    const container = document.getElementById('markdown-content');
    if (!container) return;
    container.addEventListener('click', async (e) => {
        const a = e.target && e.target.closest ? e.target.closest('a') : null;
        if (!a) return;
        // Let multi-click and selection-drags fall through so users can select link text.
        if (e.detail >= 2) return;
        const sel = window.getSelection && window.getSelection().toString();
        if (sel) return;
        const href = a.getAttribute('href') || '';
        e.preventDefault();
        if (isAllowedExternalUrl(href)) {
            try {
                await invoke('plugin:opener|open_url', { url: href });
            } catch (err) {
                console.error('Failed to open external link:', err);
                reportDeadLink(`Link not opened: ${err?.message || err}`);
            }
            return;
        }
        const scheme = /^[a-zA-Z][a-zA-Z0-9+.-]*:/.exec(href);
        if (href.startsWith('#')) {
            navigateToAnchor(href.slice(1));
        } else if (scheme) {
            // Only web links leave the app.
            reportDeadLink(`Link not opened: ${scheme[0]} links are blocked`);
        } else if (href) {
            // Relative path: resolve against the current document (Rust
            // validates containment and grants).
            await openRelativeLink(href);
        }
    });
}

// WebView2 can copy the preview as plain text only, so the HTML is put on the
// clipboard here.
function attachRichCopyHandler() {
    document.addEventListener('copy', (e) => {
        const sel = window.getSelection();
        if (!sel || sel.isCollapsed) return;
        const activeEl = document.activeElement;
        if (activeEl && (activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'INPUT')) return;
        const container = document.getElementById('markdown-content');
        if (!container) return;
        let anyInside = false;
        for (let i = 0; i < sel.rangeCount; i++) {
            if (container.contains(sel.getRangeAt(i).commonAncestorContainer)) {
                anyInside = true;
                break;
            }
        }
        if (!anyInside) return;
        const wrapper = document.createElement('div');
        for (let i = 0; i < sel.rangeCount; i++) {
            wrapper.appendChild(sel.getRangeAt(i).cloneContents());
        }
        if (!wrapper.childNodes.length) return;
        try {
            e.clipboardData.setData('text/html', wrapper.innerHTML);
            e.clipboardData.setData('text/plain', sel.toString());
            e.preventDefault();
        } catch (_) {
            // Fall back to native behavior if clipboardData is locked down.
        }
    });
}

async function startFileWatcher() {
    if (!currentFilePath) return;
    
    try {
        await invoke('start_file_watcher', {
            filePath: currentFilePath,
            windowLabel: appWindow.label
        });
    } catch (err) {
        console.error('Failed to start file watcher:', err);
    }
}

async function stopFileWatcher() {
    try {
        await invoke('stop_file_watcher', {
            windowLabel: appWindow.label
        });
    } catch (err) {
        console.error('Failed to stop file watcher:', err);
    }
}

// Initialize app
window.addEventListener('DOMContentLoaded', async () => {
  let filePath = null;
  try {

        showShortcuts(document, commands.hint);
        setupEventListeners();
        attachLinkInterceptor();
        attachRichCopyHandler();
        const prefs = await appearance.start();
        tocVisible = prefs?.toc_visible !== false;
        updateViewMenuState();
        await ensureCustomCss();
        await workspace.start();
        // Initial button states
        await updateEditButtonState();
        updateFindButtonState();
        updateExportButtonState();
        attachPreviewScrollSync();

        // Render recent files in the welcome card
        fetchRecents();
        try {
            await appWindow.onFocusChanged(({ payload: focused }) => {
                if (focused) {
                    fetchRecents();
                    ensureCustomCss();
                    workspace.focused();
                }
            });
        } catch (err) {
            console.warn('Failed to bind focus-changed listener:', err);
        }

        // Listen for file change events -- auto-refresh the preview
        await listen(EVENT_FILE_CHANGED, async (event) => {
            if (event.payload !== currentFilePath) return;
            const indicator = document.getElementById('refresh-indicator');
            if (indicator) indicator.classList.add('show');
            await refreshFile();
            flashStatus('Updated', 'accent');
        });

        // Render unsaved editor buffers on type (ahead of autosave + watcher).
        await listen(EVENT_EDITOR_BUFFER_CHANGED, (event) => {
            const p = event.payload || {};
            if (!currentFilePath || p.source === appWindow.label) return;
            if (p.file_path !== currentFilePath) return;
            if (currentKind === KIND_PDF) return;
            renderBufferToPreview(p.file_path, p.kind, p.content);
        });

        // This file's editor is gone, with its last text saved or given up.
        await listen(EVENT_EDITOR_WINDOW_CLOSED, (event) => {
            if (currentFilePath && event.payload === currentFilePath) refreshFile();
        });

        await listen(EVENT_WORKSPACE_CHANGED, (event) => workspace.showFolder(event.payload));

        // An editor showing this file asks for an export (it has just saved).
        await listen(EVENT_EXPORT_REQUESTED, async (event) => {
            if (event.payload?.window !== appWindow.label) return;
            await refreshFile();
            await exportHtml();
        });

        // Menu events that run commands
        await commands.listenMenu(listen);

        // Listen for scroll sync events from other windows
        await scrollSync.listening;
        
        // Rust sets the initial file in the window's initialization script.
        filePath = window.__INITIAL_FILE_PATH__ || null;

        if (filePath) {
            // Rust registered this window-creation open; don't double-track.
            lastTrackedPath = filePath;
            try {
                await openFile(filePath);
            } catch (error) {
                console.error('Failed to open file:', error);
            }
        }
    } catch (error) {
        console.error('[CRITICAL ERROR] Initialization failed:', error);
    }
    // No-file (welcome / blank) windows are created hidden like document
    // windows; show once the card is ready so the startup gate can veto it.
    // Runs outside the try so a mid-init exception still surfaces the window.
    if (!filePath) await showWindow();
});

// Clean up on window close
window.addEventListener('beforeunload', () => {
    stopFileWatcher();
    releasePdf();
});

// Send scroll position changes to editor (or other listeners)
function attachPreviewScrollSync() {
    contentEl.addEventListener('scroll', () => {
        if (tocScrollDebounce) clearTimeout(tocScrollDebounce);
        tocScrollDebounce = setTimeout(updateActiveTOCLink, 50);
        scrollSync.onScroll();
    });
}

// --- Find bar ---
const previewFind = createPreviewFind({
    container: previewContainer,
    programmatic: scrollSync.programmatic,
    onTextNodesReplaced: linePositions.invalidate,
});

const findBar = createFindBar({
    document,
    parent: document.getElementById('find-bar-slot'),
    adapter: {
        available: () => !!currentFilePath && currentKind !== KIND_PDF,
        search: previewFind.search,
        step: previewFind.step,
        clear: previewFind.clear,
        selectionText: () => window.getSelection().toString(),
        jumpToSelection: true,
    },
});
