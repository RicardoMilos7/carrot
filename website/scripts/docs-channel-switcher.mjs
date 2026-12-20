/** Add a version picker after both channels are assembled, including older stable release snapshots. */
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

const pathFor = (file) => file === 'index.html' ? '' : file.endsWith('/index.html') ? file.slice(0, -10) : file;
const href = (base, file) => base + pathFor(file).split('/').map(encodeURIComponent).join('/');
const marker = 'data-docs-channel-switcher';
const themeButton = /<button\b(?=[^>]*\bid=["']theme["'])/i;
const apiMobile = /(<header\b[^>]*\bclass=["']mobile-topbar["'][^>]*>[\s\S]*?)(<\/header>)/i;
const apiDesktop = /(<span\b[^>]*\bclass=["']package-label["'][^>]*>[^<]*<\/span>)/i;
const oldPicker = /<select\b(?=[^>]*\bid=["']version-select["'])[^>]*>[\s\S]*?<\/select>/i;
const styles = '<style>.docs-channel-picker{position:relative;flex:none;color:inherit;font:inherit;font-size:.85rem;z-index:5}.docs-channel-picker summary{cursor:pointer;white-space:nowrap;padding:.35rem .45rem;border:1px solid currentColor;border-radius:.375rem}.docs-channel-picker ul{position:absolute;inset-inline-end:0;top:100%;margin:.25rem 0 0;padding:.3rem;list-style:none;background:Canvas;color:CanvasText;border:1px solid currentColor;border-radius:.375rem;min-width:8rem}.docs-channel-picker a{display:block;color:inherit;white-space:nowrap;padding:.45rem}.docs-channel-picker [aria-current]{font-weight:bold}.sidebar-header .docs-channel-picker{grid-column:1/-1}.sidebar-header .docs-channel-picker ul,.mobile-topbar .docs-channel-picker ul{inset-inline-start:0;inset-inline-end:auto}</style>';

function htmlFiles(root, skip, dir = root) {
    return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
        if (dir === root && entry.name === skip) return [];
        const path = join(dir, entry.name);
        return entry.isDirectory() ? htmlFiles(root, skip, path) :
            entry.isFile() && entry.name.endsWith('.html') ? [relative(root, path).split(sep).join('/')] : [];
    });
}

export function installChannelSwitchers(root, base) {
    if (!/^\/(?:[A-Za-z0-9._-]+\/)*$/.test(base) || base.split('/').some(s => s === '.' || s === '..')) {
        throw new Error('Expected an absolute deployment base ending in /');
    }
    const nightly = join(root, 'nightly');
    const stableFiles = new Set(htmlFiles(root, 'nightly'));
    const nightlyFiles = new Set(htmlFiles(nightly));
    if (!stableFiles.has('index.html') || !nightlyFiles.has('index.html')) throw new Error('Missing channel homepage');

    const channels = [
        { label: 'Stable', dir: root, files: stableFiles, base },
        { label: 'Nightly', dir: nightly, files: nightlyFiles, base: base + 'nightly/' },
    ];
    let changed = 0;
    for (const channel of channels) {
        for (const file of channel.files) {
            const path = join(channel.dir, file);
            const html = readFileSync(path, 'utf8');
            const api = apiMobile.test(html) && apiDesktop.test(html);
            if (html.includes(marker) || (!themeButton.test(html) && !api)) continue; // Skip redirects and pages without a site header.
            const options = channels.map((target) => {
                const exact = target.files.has(file);
                const section = file.includes('/') ? file.split('/')[0] + '/index.html' : 'index.html';
                const fallback = target.files.has(section) ? section : 'index.html';
                const current = target === channel ? ' aria-current="true"' : '';
                const note = exact ? '' : ' (overview)';
                return `<li><a href="${href(target.base, exact ? file : fallback)}"${current}>${target.label}${note}</a></li>`;
            }).join('');
            const picker = `<details class="docs-channel-picker" ${marker} data-pagefind-ignore><summary aria-label="Documentation version: ${channel.label}">${channel.label}</summary><ul>${options}</ul></details>`;
            const withPicker = api ? html.replace(apiMobile, '$1' + picker + '$2').replace(apiDesktop, '$&' + picker)
                : html.replace(oldPicker, '').replace(themeButton, picker + '$&');
            const updated = withPicker.replace('</head>', styles + '</head>');
            writeFileSync(path, updated);
            changed += 1;
        }
    }
    return changed;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    const [, , root, base] = process.argv;
    if (!root || !base) throw new Error('Usage: docs-channel-switcher.mjs <site-out> </deployment-base/>');
    console.log(`Installed documentation channel switchers on ${installChannelSwitchers(root, base)} pages`);
}
