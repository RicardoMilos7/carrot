import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { installChannelSwitchers } from './docs-channel-switcher.mjs';

test('adds both channel controls to old releases, preserving matching routes without JavaScript', () => {
    const root = mkdtempSync(join(tmpdir(), 'carrot-docs-channels-'));
    const old = '<html><head></head><body><header><nav></nav><button id="theme">Theme</button></header></body></html>';
    const newPage = old.replace('<button', '<select id="version-select"><option>Stable</option></select><button');
    const api = '<html><head></head><body><header class="mobile-topbar"><a>API</a></header><nav><span class="package-label">package</span></nav></body></html>';
    try {
        for (const [file, html] of Object.entries({
            'index.html': old, 'nightly/index.html': newPage,
            'guide/index.html': old, 'nightly/guide/index.html': newPage,
            'guide/hello/index.html': old, 'nightly/guide/hello/index.html': newPage,
            'nightly/guide/new/index.html': newPage, 'nightly/radish/docs/browser/index.html': newPage,
            'api/example/index.html': api, 'nightly/api/example/index.html': api,
            'legacy.html': '<meta http-equiv="refresh" content="0;url=./guide/">',
        })) {
            const path = join(root, file);
            mkdirSync(dirname(path), { recursive: true });
            writeFileSync(path, html);
        }
        assert.equal(installChannelSwitchers(root, '/carrot/'), 10);
        const read = file => readFileSync(join(root, file), 'utf8');
        assert.match(read('guide/hello/index.html'), /href="\/carrot\/nightly\/guide\/hello\/">Nightly/);
        assert.match(read('nightly/guide/hello/index.html'), /href="\/carrot\/guide\/hello\/">Stable/);
        assert.match(read('nightly/guide/new/index.html'), /href="\/carrot\/guide\/">Stable \(overview\)/);
        assert.match(read('nightly/radish/docs/browser/index.html'), /href="\/carrot\/">Stable \(overview\)/);
        assert.doesNotMatch(read('nightly/index.html'), /version-select/);
        assert.equal(read('api/example/index.html').match(/href="\/carrot\/nightly\/api\/example\/"/g).length, 2);
        assert.doesNotMatch(read('legacy.html'), /data-docs-channel-switcher/);
        assert.equal(installChannelSwitchers(root, '/carrot/'), 0);
    } finally { rmSync(root, { force: true, recursive: true }); }
});
