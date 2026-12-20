import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { examples } from '../src/components/radish/examples.ts';

const repo = new URL('../../', import.meta.url);
const dist = new URL('../dist/radish/', import.meta.url);
const base = (process.env.CARROT_SITE_BASE || '/').replace(/\/+$/, '') + '/';
const html = readFileSync(new URL('examples/index.html', dist), 'utf8');
const readAsset = (path) => readFileSync(new URL('live/' + path, dist));
const manifest = JSON.parse(readAsset('manifest.json').toString('utf8'));
assert.deepEqual(manifest, examples.map(({ id }) => id), 'the built target list must match the gallery');
assert.match(readAsset('packages/radish/browser/host.mjs').toString('utf8'), /mountRadish/);
assert.match(readAsset('packages/javascript/browser/interop.mjs').toString('utf8'), /textFunction/);
assert.match(readAsset('packages/radish/browser-examples/capabilities.mjs').toString('utf8'), /createExampleCapabilities/);
assert.ok(readAsset('asset-studio/orchard.png').length);
assert.ok(readAsset('asset-studio/pulse.svg').length);
const read = (file) => readFileSync(new URL(file, repo), 'utf8').replace(/\r\n/g, '\n');
const decode = (highlighted) => highlighted
    .replace(/<\/?span(?: class="tok-[^"]+")?>/g, '')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');

const cards = new Map([...html.matchAll(/<article\b[^>]*\bid="([^"]+)"[^>]*\bdata-example-card[^>]*>([\s\S]*?)<\/article>/g)]
    .map(([card, id]) => [id, card]));
assert.equal(cards.size, examples.length);
for (const example of examples) {
    const card = cards.get(example.id);
    assert.ok(card, `missing example card: ${example.id}`);
    const source = read(example.sourceFile);
    assert.equal(example.source, source, example.sourceFile);
    const code = /<code\b[^>]*class="rdx-source"[^>]*>([\s\S]*?)<\/code>/.exec(card)?.[1];
    assert.notEqual(code, undefined, `missing displayed source: ${example.id}`);
    assert.equal(decode(code), source, `displayed source drift: ${example.id}`);
    assert.ok(card.includes(`data-example-source="${example.sourceFile}"`), example.id);
    if (example.captureFile) {
        assert.ok(card.includes(`data-example-capture="${example.captureFile}"`), example.id);
        assert.ok(read(example.captureFile).trim(), example.captureFile);
        assert.ok(card.includes('Still preview from a separate Radish capture.'), example.id);
    }
    const asset = `${example.id}/app.mjs`;
    assert.ok(card.includes(`data-module="${base}radish/live/${asset}"`), example.id);
    assert.ok(card.includes(`data-host="${base}radish/live/packages/radish/browser/host.mjs"`), example.id);
    assert.match(card, /data-radish-run/, example.id);
    assert.match(readAsset(asset).toString('utf8'), /export async function instantiate\(/);
    assert.equal(readAsset(`${example.id}/app.wasm`).subarray(0, 8).toString('hex'), '0061736d01000000', example.id);
    for (const filename of [example.image, example.imageNight].filter(Boolean)) {
        const bytes = readFileSync(new URL(`website/public/radish/${filename}`, repo));
        assert.equal(bytes.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', filename);
        assert.ok(card.includes(`/radish/${filename}`), filename);
    }
    assert.ok(card.includes('Browser source'), example.id);
}
console.log(`Radish examples: ${examples.length} browser modules, source blocks, and preview captures verified`);
