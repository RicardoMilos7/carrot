/** Mirror nightly (main) news pages and homepage news blocks onto the stable site during deployment assembly. */
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

const latestSection = /<section\b[^>]*\bclass=["'][^"']*\blatest\b[^"']*["'][^>]*>[\s\S]*?<\/section>/i;
const librarySection = /<section\b[^>]*\bclass=["'][^"']*\blibrary\b[^"']*["'][^>]*>/i;
const heroRelease = /(Latest release:\s*<a\b[^>]*>Carrot\s+([^<]+)<\/a>)/i;
const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

function validateBase(base) {
    if (!/^\/(?:[A-Za-z0-9._-]+\/)*$/.test(base) || base.split('/').some((s) => s === '.' || s === '..')) {
        throw new Error('Expected an absolute deployment base ending in /');
    }
}

function listFiles(dir, root = dir) {
    return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
        const path = join(dir, entry.name);
        return entry.isDirectory() ? listFiles(path, root) : entry.isFile() ? [relative(root, path).split(sep).join('/')] : [];
    });
}

function existsInStable(root, cleanPath) {
    if (!cleanPath || cleanPath === 'nightly' || cleanPath.startsWith('nightly/')) return false;
    const segments = cleanPath.split('/');
    if (segments.some((s) => s === '..')) return false;
    const resolvedRoot = resolve(root);
    const target = resolve(root, cleanPath);
    if (target !== resolvedRoot && !target.startsWith(resolvedRoot + sep)) return false;
    for (const candidate of [target, join(target, 'index.html')]) {
        if (existsSync(candidate) && statSync(candidate).isFile()) return true;
    }
    return false;
}

function rewriteNewsLinks(html, root, base) {
    const nightlyBase = base + 'nightly/';
    const pattern = new RegExp(`(\\bhref=")(${escapeRegExp(nightlyBase)})([^"]*)"`, 'g');
    return html.replace(pattern, (full, prefix, _origin, rest) => {
        // Keep Nightly's bundled assets and search index intact so hashes and indexed articles match.
        if (rest.startsWith('_astro/') || rest.startsWith('pagefind/')) return full;
        const cleanPath = rest.split('#')[0].split('?')[0].replace(/^\/+/, '');
        if (
            cleanPath === '' ||
            cleanPath === 'news' ||
            cleanPath === 'news/' ||
            cleanPath.startsWith('news/') ||
            existsInStable(root, cleanPath)
        ) {
            return `${prefix}${base}${rest}"`;
        }
        return full;
    });
}

function findNewsSlugForVersion(nightlyNewsDir, nightlyHomeHtml, base, version) {
    const escapedVersion = escapeRegExp(version.trim());
    const nightlyBase = escapeRegExp(base + 'nightly/news/');
    const linkMatch = nightlyHomeHtml.match(
        new RegExp(`<a\\b[^>]*\\bhref="${nightlyBase}([^"]+)"[^>]*>What's new in ${escapedVersion}<\\/a>`, 'i'),
    );
    if (linkMatch) return linkMatch[1];

    const normalizedSlug = `carrot-${version.trim().replace(/^v/, '').replaceAll('.', '-')}`;
    if (existsSync(join(nightlyNewsDir, normalizedSlug, 'index.html'))) {
        return `${normalizedSlug}/`;
    }
    return undefined;
}

function updateStableHomepage(root, base, nightlyNewsDir) {
    const stableHomePath = join(root, 'index.html');
    const nightlyHomePath = join(root, 'nightly', 'index.html');
    if (!existsSync(stableHomePath) || !existsSync(nightlyHomePath)) return false;

    const stableHome = readFileSync(stableHomePath, 'utf8');
    const nightlyHome = readFileSync(nightlyHomePath, 'utf8');
    let updated = stableHome;

    const nightlyLatest = nightlyHome.match(latestSection);
    if (nightlyLatest) {
        const stableLatest = nightlyLatest[0].replaceAll(`${base}nightly/news/`, `${base}news/`);
        if (latestSection.test(updated)) {
            updated = updated.replace(latestSection, () => stableLatest);
        } else if (librarySection.test(updated)) {
            updated = updated.replace(librarySection, (match) => `${stableLatest}\n\t${match}`);
        }
    }

    const releaseMatch = updated.match(heroRelease);
    if (releaseMatch) {
        const version = releaseMatch[2].trim();
        const whatsNewLabel = `What's new in ${version}`;
        if (!updated.includes(whatsNewLabel)) {
            const slug = findNewsSlugForVersion(nightlyNewsDir, nightlyHome, base, version);
            if (slug) {
                const link = ` · <a href="${base}news/${slug}">${whatsNewLabel}</a>`;
                updated = updated.replace(heroRelease, `$1${link}`);
            }
        }
    }

    if (updated === stableHome) return false;
    writeFileSync(stableHomePath, updated);
    return true;
}

/**
 * Copy news pages built from main (`<root>/nightly/news/`) to `<root>/news/` and refresh the stable homepage's
 * news list so news is always shared between Stable and Nightly regardless of which tag Stable was built from.
 *
 * Run this before `installChannelSwitchers` so both channels receive matching switchers on every article.
 */
export function syncNews(root, base) {
    validateBase(base);
    const nightlyNewsDir = join(root, 'nightly', 'news');
    if (!existsSync(nightlyNewsDir) || !statSync(nightlyNewsDir).isDirectory()) {
        return { pages: 0, homepageUpdated: false };
    }

    const stableNewsDir = join(root, 'news');
    rmSync(stableNewsDir, { recursive: true, force: true });
    mkdirSync(stableNewsDir, { recursive: true });

    let pages = 0;
    for (const rel of listFiles(nightlyNewsDir)) {
        const src = join(nightlyNewsDir, rel);
        const dest = join(stableNewsDir, rel);
        mkdirSync(dirname(dest), { recursive: true });
        if (rel.endsWith('.html')) {
            const html = readFileSync(src, 'utf8');
            writeFileSync(dest, rewriteNewsLinks(html, root, base));
            pages += 1;
        } else {
            cpSync(src, dest);
        }
    }

    const homepageUpdated = updateStableHomepage(root, base, nightlyNewsDir);
    return { pages, homepageUpdated };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    const [, , root, base] = process.argv;
    if (!root || !base) throw new Error('Usage: sync-news.mjs <site-out> </deployment-base/>');
    const result = syncNews(root, base);
    console.log(`Synced ${result.pages} news pages to stable (homepage updated: ${result.homepageUpdated})`);
}
