// Checks the Turnip site after a build: text contrast of its palette in both themes (WCAG AA), including the code
// colours on its code surface; every page of the sidebar exists and is listed once; and the navigation is there.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { turnipDocs } from '../src/data/turnip.ts';
import { ironDark, ironLight } from '../src/styles/code-themes.mjs';

const read = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const css = read('src/styles/turnip.css');

function luminance(hex) {
	const [r, g, b] = hex.slice(1).match(/../g).map((pair) => {
		const c = parseInt(pair, 16) / 255;
		return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
	});
	return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

for (const theme of [ironLight, ironDark]) {
	const block = css.split(`html[data-theme='${theme.type}']:has(body.turnip-site) {`)[1].split('}')[0];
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
	for (const surface of [color['sl-color-black'], color['tp-code'], color['sl-color-gray-7']]) check(color['tp-leaf'], surface);
	check(color['tp-crown-ink'], color['tp-crown']);
	check(color['tp-crown-soft'], color['tp-crown']);
	for (const token of theme.tokenColors) check(token.settings.foreground, color['tp-code']);
	console.log(`Turnip ${theme.type} text contrast ≥ ${minimum.toFixed(2)}:1`);
}

const slugs = turnipDocs.flatMap((group) => group.pages.map(([slug]) => slug || 'index'));
const files = readdirSync(new URL('../src/content/docs/turnip/docs/', import.meta.url)).map((f) => f.replace(/\.md$/, ''));
assert.deepEqual([...slugs].sort(), files.sort(), 'the sidebar in src/data/turnip.ts must list every Turnip docs page once');

const home = read('dist/turnip/index.html');
assert.match(home, /<nav[^>]*aria-label="Turnip"/);
assert.match(home, /aria-label="Search documentation"/);
for (const slug of slugs) {
	const html = read(`dist/turnip/docs/${slug === 'index' ? '' : slug + '/'}index.html`);
	assert.match(html, /aria-label="Turnip documentation"/, slug);
	assert.match(html, /<meta property="og:site_name" content="Turnip"/, slug);
}
assert.match(read('dist/packages/turnip/index.html'), /href="[^"]*\/turnip\/docs\/"/);
console.log(`Turnip site: ${slugs.length} documentation pages and the landing page check out.`);
