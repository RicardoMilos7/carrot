import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { installChannelSwitchers } from './docs-channel-switcher.mjs';
import { syncNews } from './sync-news.mjs';

function writeFixture(root, files) {
    for (const [file, content] of Object.entries(files)) {
        const path = join(root, file);
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, content);
    }
}

test('syncs nightly news onto stable without commit coupling and keeps links and assets valid', () => {
    const root = mkdtempSync(join(tmpdir(), 'carrot-sync-news-'));
    const stableHome =
        '<html><head></head><body><header><nav></nav><button id="theme">Theme</button></header>' +
        '<main><small>Latest release: <a href="https://example.com/v0.11.0">Carrot 0.11.0</a></small>' +
        '<section class="latest"><a href="/carrot/news/old-post/">Old</a></section>' +
        '<section class="library"></section></main></body></html>';
    const nightlyHome =
        '<html><head></head><body><header><nav></nav><button id="theme">Theme</button></header>' +
        '<main><small>Latest release: <a href="https://example.com/v0.12.0">Carrot 0.12.0</a>' +
        ' · <a href="/carrot/nightly/news/carrot-0-12-0/">What\'s new in 0.12.0</a></small>' +
        '<section class="latest" aria-labelledby="latest-news">' +
        '<a href="/carrot/nightly/news/">All news</a>' +
        '<a href="/carrot/nightly/news/post-release/">Post-release</a>' +
        '<a href="/carrot/nightly/news/carrot-0-11-0/">Carrot 0.11.0</a>' +
        '</section></main></body></html>';
    const nightlyArticle =
        '<html><head><link rel="stylesheet" href="/carrot/nightly/_astro/site.abc123.css"></head><body>' +
        '<header><nav><a href="/carrot/nightly/guide/">Docs</a><a href="/carrot/nightly/news/">News</a></nav>' +
        '<button id="theme">Theme</button></header>' +
        '<dialog data-index="/carrot/nightly/pagefind/pagefind.js"></dialog>' +
        '<main><a href="/carrot/nightly/news/">All news</a>' +
        '<a href="/carrot/nightly/">Home</a>' +
        '<a href="/carrot/nightly/guide/existing/">Existing guide</a>' +
        '<a href="/carrot/nightly/guide/brand-new/#section">New nightly guide</a></main></body></html>';

    try {
        writeFixture(root, {
            'index.html': stableHome,
            'guide/index.html': '<html><body>docs</body></html>',
            'guide/existing/index.html': '<html><body>existing</body></html>',
            'news/old-post/index.html': '<html><body>old</body></html>',
            'nightly/index.html': nightlyHome,
            'nightly/news/index.html': nightlyArticle,
            'nightly/news/post-release/index.html': nightlyArticle,
            'nightly/news/carrot-0-11-0/index.html': nightlyArticle,
            'nightly/news/media/cover.txt': 'asset',
        });

        const result = syncNews(root, '/carrot/');
        assert.deepEqual(result, { pages: 3, homepageUpdated: true });

        // Removed/stale stable articles are replaced so both channels match main.
        assert.equal(existsSync(join(root, 'news/old-post/index.html')), false);
        assert.equal(readFileSync(join(root, 'news/media/cover.txt'), 'utf8'), 'asset');

        const syncedArticle = readFileSync(join(root, 'news/post-release/index.html'), 'utf8');
        // Bundled assets and search index stay on nightly so hashes and newly added posts always resolve.
        assert.match(syncedArticle, /href="\/carrot\/nightly\/_astro\/site\.abc123\.css"/);
        assert.match(syncedArticle, /data-index="\/carrot\/nightly\/pagefind\/pagefind\.js"/);
        // Existing stable pages and news routes stay on stable.
        assert.match(syncedArticle, /href="\/carrot\/">Home/);
        assert.match(syncedArticle, /href="\/carrot\/news\/">All news/);
        assert.match(syncedArticle, /href="\/carrot\/guide\/">Docs/);
        assert.match(syncedArticle, /href="\/carrot\/guide\/existing\/">Existing guide/);
        // Nightly-only links remain pointed at nightly so they never 404.
        assert.match(syncedArticle, /href="\/carrot\/nightly\/guide\/brand-new\/#section">New nightly guide/);

        const updatedHome = readFileSync(join(root, 'index.html'), 'utf8');
        assert.match(updatedHome, /href="\/carrot\/news\/post-release\/">Post-release/);
        assert.doesNotMatch(updatedHome, /old-post/);
        assert.match(updatedHome, /href="\/carrot\/news\/carrot-0-11-0\/">What's new in 0\.11\.0/);
        assert.doesNotMatch(updatedHome, /What's new in 0\.12\.0/);

        // Channel switchers link each synced article directly to its counterpart on the other channel.
        installChannelSwitchers(root, '/carrot/');
        assert.match(
            readFileSync(join(root, 'news/post-release/index.html'), 'utf8'),
            /href="\/carrot\/nightly\/news\/post-release\/">Nightly</,
        );
        assert.match(
            readFileSync(join(root, 'nightly/news/post-release/index.html'), 'utf8'),
            /href="\/carrot\/news\/post-release\/">Stable</,
        );

        // Running again is idempotent for the homepage.
        assert.deepEqual(syncNews(root, '/carrot/'), { pages: 3, homepageUpdated: false });
    } finally {
        rmSync(root, { force: true, recursive: true });
    }
});

test('inserts latest news section when an older stable homepage lacks one and no-ops without nightly news', () => {
    const root = mkdtempSync(join(tmpdir(), 'carrot-sync-news-old-'));
    try {
        writeFixture(root, {
            'index.html': '<html><body><section class="library"></section></body></html>',
            'nightly/index.html': '<html><body><section class="latest"><a href="/carrot/nightly/news/hi/">Hi</a></section></body></html>',
        });
        assert.deepEqual(syncNews(root, '/carrot/'), { pages: 0, homepageUpdated: false });

        writeFixture(root, { 'nightly/news/hi/index.html': '<html><body>hi</body></html>' });
        assert.deepEqual(syncNews(root, '/carrot/'), { pages: 1, homepageUpdated: true });
        assert.match(
            readFileSync(join(root, 'index.html'), 'utf8'),
            /<section class="latest"><a href="\/carrot\/news\/hi\/">Hi<\/a><\/section>\n\t<section class="library">/,
        );
    } finally {
        rmSync(root, { force: true, recursive: true });
    }
});
