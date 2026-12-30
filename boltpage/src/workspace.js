// The workspace folder in the viewer's sidebar: the file tree, the search tab,
// the tabs themselves and the quick switcher.

import { createCommandPalette } from './command-palette.js';

const SEARCH_TYPE_DEBOUNCE_MS = 250;

/**
 * - currentFile(): the file this window shows, or null.
 * - openFile(path): show a file; without a path, ask for one.
 * - openHit(hit, hits, query): show the file of a search hit, at the hit.
 * - showSidebar(): make sure the sidebar is open.
 * - folderOrTabChanged(): the outline and the sidebar's visibility follow from
 *   the folder and the tab; calls updateTabs() in turn.
 */
export function createWorkspace({ invoke, currentFile, openFile, openHit, showSidebar, folderOrTabChanged }) {
    const el = (id) => document.getElementById(id);
    let folder = null;
    let activeTab = 'outline'; // 'files' | 'search' | 'outline'

    // --- Tabs ---

    function updateTabs() {
        const showFiles = !!folder && activeTab === 'files';
        const showSearch = !!folder && activeTab === 'search';
        el('sidebar-tabs').hidden = !folder;
        el('file-tree').hidden = !showFiles;
        el('search-panel').hidden = !showSearch;
        el('toc-nav').hidden = showFiles || showSearch;
        const setTabState = (tab, active) => {
            tab.classList.toggle('active', active);
            tab.setAttribute('aria-selected', active ? 'true' : 'false');
        };
        setTabState(el('sidebar-tab-files'), showFiles);
        setTabState(el('sidebar-tab-search'), showSearch);
        setTabState(el('sidebar-tab-outline'), !showFiles && !showSearch);
        if (showFiles || showSearch) {
            document.querySelector('.sidebar-label').textContent = showFiles ? 'Files' : 'Search';
            document.querySelector('.sidebar-caption').textContent = folder.split(/[/\\]/).pop() || folder;
        }
    }

    function setTab(tab) {
        activeTab = tab;
        updateTabs();
        // Re-assert the labels the outline owns when switching back.
        if (tab === 'outline') folderOrTabChanged();
        if (tab === 'search') {
            el('search-input').focus();
            el('search-input').select();
        }
    }

    // --- File tree ---

    const expandedDirs = new Set();
    // Refreshes can overlap (window focus, a new folder): the newest one counts.
    let treeRefresh = 0;

    async function refreshTree() {
        const refresh = ++treeRefresh;
        if (!folder) return;
        const fresh = document.createElement('div');
        await renderDirInto(fresh, folder, 0);
        if (refresh !== treeRefresh) return;
        el('file-tree').replaceChildren(...fresh.childNodes);
        markCurrentFile();
    }

    async function renderDirInto(container, dirPath, depth) {
        let entries;
        try {
            entries = await invoke('list_dir', { path: dirPath });
        } catch (err) {
            console.error('Failed to list folder:', err);
            return;
        }
        for (const entry of entries) {
            const row = document.createElement('button');
            row.type = 'button';
            row.className = 'tree-item ' + (entry.is_dir ? 'tree-dir' : 'tree-file');
            row.style.paddingLeft = `${8 + depth * 14}px`;
            row.textContent = entry.name;
            row.title = entry.name;
            row.dataset.path = entry.path;
            container.appendChild(row);
            if (entry.is_dir) {
                const childrenBox = document.createElement('div');
                childrenBox.className = 'tree-children';
                container.appendChild(childrenBox);
                let clicks = 0;
                row.addEventListener('click', async () => {
                    const click = ++clicks;
                    if (expandedDirs.has(entry.path)) {
                        childrenBox.replaceChildren();
                        expandedDirs.delete(entry.path);
                        row.classList.remove('expanded');
                    } else {
                        expandedDirs.add(entry.path);
                        row.classList.add('expanded');
                        const fresh = document.createElement('div');
                        await renderDirInto(fresh, entry.path, depth + 1);
                        if (click !== clicks) return; // clicked again meanwhile
                        childrenBox.replaceChildren(...fresh.childNodes);
                        markCurrentFile();
                    }
                });
                if (expandedDirs.has(entry.path)) {
                    row.classList.add('expanded');
                    // Awaited so refreshTree swaps in a complete tree.
                    await renderDirInto(childrenBox, entry.path, depth + 1);
                }
            } else {
                row.addEventListener('click', () => openFile(entry.path));
            }
        }
    }

    function markCurrentFile() {
        document.querySelectorAll('#file-tree .tree-file').forEach(row => {
            row.classList.toggle('active', row.dataset.path === currentFile());
        });
    }

    // --- The folder ---

    /** Show `next` in the sidebar, or no folder when null. All windows share
     *  the folder, so this also runs when another window picked or closed it. */
    async function showFolder(next) {
        if (next !== folder) {
            folder = next;
            expandedDirs.clear();
            clearTimeout(searchTimer);
            searches++;
            if (!folder) activeTab = 'outline';
            else if (!currentFile()) activeTab = 'files';
            el('file-tree').innerHTML = '';
            el('search-results').innerHTML = '';
            el('search-input').value = '';
            el('search-status').hidden = true;
        }
        folderOrTabChanged();
        updateTabs();
        await refreshTree();
    }

    async function openFolder() {
        try {
            const picked = await invoke('open_folder_dialog');
            if (!picked) return;
            activeTab = 'files';
            showSidebar();
            await showFolder(picked);
        } catch (err) {
            console.error('Failed to open folder:', err);
        }
    }

    async function closeFolder() {
        try {
            await invoke('clear_workspace_folder');
        } catch (err) {
            console.error('Failed to clear workspace folder:', err);
            return;
        }
        await showFolder(null);
    }

    // --- Quick switcher ---

    let files = [];
    const switcher = createCommandPalette(() => [
        { id: 'browse', label: 'Browse Files…', hint: 'dialog', run: () => openFile() },
        ...files.map(f => ({ id: f.path, label: f.name, run: () => openFile(f.path) })),
    ]);

    async function openSwitcher() {
        try {
            const res = await invoke('list_workspace_files');
            files = res.files || [];
            if (res.truncated) console.info(`Workspace index truncated at ${files.length} files.`);
        } catch (err) {
            console.error('Failed to index workspace:', err);
            files = [];
        }
        switcher.open();
    }

    // --- Search tab ---

    let searchTimer = null;
    let searches = 0;

    async function runSearch(query) {
        if (!folder) return;
        const search = ++searches;
        let res;
        try {
            res = await invoke('search_workspace', { query });
        } catch (err) {
            console.error('Workspace search failed:', err);
            return;
        }
        if (search !== searches) return; // a newer search or folder superseded this one
        const hits = res.hits || [];
        const term = query.trim();
        el('search-status').hidden = term.length < 2;
        el('search-status').textContent = hits.length === 0
            ? 'No matches'
            : `${hits.length} match${hits.length === 1 ? '' : 'es'}${res.truncated ? ' (truncated)' : ''}`;
        el('search-results').replaceChildren(...hits.map((hit) => {
            const row = document.createElement('button');
            row.type = 'button';
            row.className = 'search-hit';
            row.setAttribute('role', 'listitem');
            const loc = document.createElement('span');
            loc.className = 'search-hit-loc';
            loc.textContent = `${hit.name}:${hit.line}`;
            const preview = document.createElement('span');
            preview.className = 'search-hit-preview';
            preview.textContent = hit.preview;
            row.append(loc, preview);
            row.title = loc.textContent;
            row.addEventListener('click', () => openHit(hit, hits, term));
            return row;
        }));
    }

    /** Reveal the Search tab, when there is a folder to search. */
    function openSearch() {
        if (!folder) {
            console.info('Workspace search needs an open folder (Cmd+Shift+O).');
            return;
        }
        showSidebar();
        setTab('search');
    }

    // --- Start ---

    async function start() {
        for (const tab of ['files', 'search', 'outline']) {
            el(`sidebar-tab-${tab}`).addEventListener('click', () => setTab(tab));
        }
        el('search-input').addEventListener('input', () => {
            clearTimeout(searchTimer);
            searchTimer = setTimeout(() => runSearch(el('search-input').value), SEARCH_TYPE_DEBOUNCE_MS);
        });
        el('search-input').addEventListener('keydown', (e) => {
            if (e.key !== 'Enter') return;
            e.preventDefault();
            clearTimeout(searchTimer);
            runSearch(el('search-input').value);
        });
        try {
            await showFolder(await invoke('get_workspace_folder'));
        } catch (err) {
            console.error('Failed to load workspace folder:', err);
        }
    }

    return {
        start,
        showFolder,
        openFolder,
        closeFolder,
        openSwitcher,
        openSearch,
        updateTabs,
        markCurrentFile,
        /** The folder is not watched: created and removed files show up when
         *  the window gets the focus. */
        focused() {
            if (folder && activeTab === 'files') refreshTree();
        },
        get folder() {
            return folder;
        },
    };
}
