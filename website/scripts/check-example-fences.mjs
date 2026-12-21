import assert from 'node:assert/strict';
import { carrotFences } from './example-fences.mjs';

const ticks = String.fromCharCode(96);
const fence = ticks.repeat(3);
const outer = ticks.repeat(4);
const fixture = [
    '---', 'title: Fixture', '---', '',
    '- A nested example', '',
    '  ~~~carrot no-run radish-app', '  fn nested() {}', '  ~~~', '',
    fence + 'carroty', 'not Carrot', fence, '',
    outer + 'text', fence + 'carrot', 'illustration only', fence, outer, '',
    fence + 'carrot fragment', 'fn ordinary() {}', fence, '',
].join('\n');
const expected = [
    { source: 'fn nested() {}', info: 'no-run radish-app', line: 7 },
    { source: 'fn ordinary() {}', info: 'fragment', line: 21 },
];
assert.deepEqual(carrotFences(fixture), expected);
assert.deepEqual(carrotFences(fixture.replaceAll('\n', '\r\n')), expected);
const mdx = ['<Aside>', '', '> ~~~carrot', '> fn nested() {}', '> ~~~', '', '</Aside>'].join('\n');
assert.deepEqual(carrotFences(mdx, { mdx: true }), [{ source: 'fn nested() {}', info: '', line: 3 }]);
