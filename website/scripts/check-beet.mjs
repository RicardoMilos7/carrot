// Checks the Beet site after a build: text contrast of its palette in both themes (WCAG AA), including the code
// colours on its code surface; every page of the sidebar exists and is listed once; and the navigation is there.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { beetDocs } from '../src/data/beet.ts';
import { ironDark, ironLight } from '../src/styles/code-themes.mjs';

const read = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const css = read('src/styles/beet.css');

function luminance(hex) {
	const [r, g, b] = hex.slice(1).match(/../g).map((pair) => {
		const c = parseInt(pair, 16) / 255;
		return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
	});
	return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

for (const theme of [ironLight, ironDark]) {
	const block = css.split(`html[data-theme='${theme.type}']:has(body.beet-site) {`)[1].split('}')[0];
	const color = Object.fromEntries([...block.matchAll(/--([\w-]+): (#[\da-f]{6});/gi)].map(([, key, hex]) => [key, hex]));
	let minimum = Infinity;
	const check = (foreground, background) => {
		const [lo, hi] = [foreground, background].map(luminance).sort((a, b) => a - b);
		const ratio = (hi + 0.05) / (lo + 0.05);
		assert(ratio >= 4.5, `${theme.type}: ${foreground} on ${background} has contrast ${ratio.toFixed(2)}`);
		minimum = Math.min(minimum, ratio);
	};
	for (const text of ['white', 'gray-1', 'gray-2', 'gray-3', 'text-accent']) {
		for (const surface of ['black', 'gray-7']) check(color['sl-color-' + text], color['sl-color-' + surface]);
	}
	for (const surface of [color['sl-color-black'], color['bt-code'], color['sl-color-gray-7']]) check(color['bt-leaf'], surface);
	check(color['bt-crown-ink'], color['bt-crown']);
	check(color['bt-crown-soft'], color['bt-crown']);
	for (const token of theme.tokenColors) check(token.settings.foreground, color['bt-code']);
	console.log(`Beet ${theme.type} text contrast ≥ ${minimum.toFixed(2)}:1`);
}

const slugs = beetDocs.flatMap((group) => group.pages.map(([slug]) => slug || 'index'));
const files = readdirSync(new URL('../src/content/docs/beet/docs/', import.meta.url)).map((f) => f.replace(/\.md$/, ''));
assert.deepEqual([...slugs].sort(), files.sort(), 'the sidebar in src/data/beet.ts must list every Beet docs page once');

const home = read('dist/beet/index.html');
assert.match(home, /<nav[^>]*aria-label="Beet"/);
assert.match(home, /aria-label="Search documentation"/);
for (const slug of slugs) {
	const html = read(`dist/beet/docs/${slug === 'index' ? '' : slug + '/'}index.html`);
	assert.match(html, /aria-label="Beet documentation"/, slug);
	assert.match(html, /<meta property="og:site_name" content="Beet"/, slug);
}
assert.match(read('dist/packages/beet/index.html'), /href="[^"]*\/beet\/docs\/"/);
console.log(`Beet site: ${slugs.length} documentation pages and the landing page check out.`);
