import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const base = (process.argv[2] || process.env.CARROT_SITE_BASE || '/').replace(/\/+$/, '');
const page = (route) => readFileSync(fileURLToPath(new URL('../dist/' + route + '/index.html', import.meta.url)), 'utf8');
const links = (fragment) => new Set([...fragment.matchAll(/\bhref="([^"]+)"/g)].map(([,href]) => href));
const href = (route) => base + '/' + route + '/';
const nav = (html, name) => {
	const expression = new RegExp('<nav\\b[^>]*aria-label="' + name + '"[^>]*>([\\s\\S]*?)<\\/nav>');
	const match = expression.exec(html);
	assert.ok(match, 'Missing ' + name + ' navigation');
	return match[1];
};
const guide = page('guide');
const guideChapters = links(nav(guide, 'Chapters'));
for (const slug of ['basics', 'ownership', 'testing', 'c-bridge', 'rust-interop']) {
	assert.ok(guideChapters.has(href('guide/' + slug)), 'Missing language chapter ' + slug);
}
for (const slug of ['simd', 'tui', 'dns', 'json']) {
	assert.ok(!guideChapters.has(href('guide/' + slug)), 'Package still listed as a language chapter: ' + slug);
}
assert.ok(links(nav(guide, 'Main')).has(href('packages')), 'Packages missing from main navigation');

const packages = page('packages');
const packageChapters = links(nav(packages, 'Chapters'));
for (const route of ['packages', 'packages/benchmarks', 'packages/formats', 'packages/graphics-and-media', 'packages/simd']) {
	assert.ok(packageChapters.has(href(route)), 'Missing official package navigation: ' + route);
}
const packageContents = /<article\b[^>]*>([\s\S]*?)<\/article>/.exec(packages)?.[1];
assert.ok(packageContents, 'Packages is missing its article');
assert.ok(links(packageContents).has(href('radish')), 'The package catalog must link out to the Radish site');
assert.ok(links(packageContents).has(href('radish/docs')), 'The package catalog must link into the Radish handbook');
assert.ok(links(packageContents).has(href('beet')), 'The package catalog must link out to the Beet site');
assert.ok(links(packageContents).has(href('beet/docs')), 'The package catalog must link into the Beet documentation');
assert.ok(links(page('packages/tui')).has(href('tui')), 'TUI articles must keep their terminal guide navigation');
assert.ok(page('radish/docs').includes('aria-label="Radish documentation"'), 'Radish must preserve its own docs navigation');
assert.ok(page('beet/docs').includes('aria-label="Beet documentation"'), 'Beet must preserve its own docs navigation');
console.log('Docs navigation separates language, official package, terminal UI, and Radish guides.');
