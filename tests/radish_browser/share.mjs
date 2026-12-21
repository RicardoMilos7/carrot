import {test} from 'node:test';
import {strict as assert} from 'node:assert';
import {canShareBrowser, shareBrowser} from '../../packages/radish/browser/share.mjs';

const click = {type: 'click', isTrusted: true};
const text = {kind: 'text', text: 'Radish'};

test('sharing is opt-in, respects activation, and distinguishes cancellation and unsupported', async () => {
    let calls = 0;
    const provider = {
        canShare: () => true,
        share() { calls += 1; throw new DOMException('Closed', 'AbortError'); },
    };
    assert(canShareBrowser(text, provider));
    assert.deepEqual(await shareBrowser({type: 'click', isTrusted: false}, text, provider), {status: 'not-activated'});
    assert.deepEqual(await shareBrowser(click, text, {share: provider.share, userActivation: {isActive: false}}),
        {status: 'not-activated'});
    assert.deepEqual(await shareBrowser(click, text, {}), {status: 'unsupported'});
    assert.equal(calls, 0);
    assert.deepEqual(await shareBrowser(click, text, provider), {status: 'cancelled'});
    assert.equal(calls, 1);
});

test('share retains only the supplied file until settlement and rejects bad payloads', async () => {
    let resolve;
    const file = new File(['mock'], 'export.txt');
    const provider = {canShare: data => !!data.files, share(data) {
        assert.equal(data.files[0], file);
        return new Promise(done => { resolve = done; });
    }};
    const work = shareBrowser(click, {kind: 'file', file}, provider);
    assert.equal(typeof resolve, 'function');
    resolve();
    assert.deepEqual(await work, {status: 'shared'});
    assert.deepEqual(await shareBrowser(click, {kind: 'url', url: 'file:///local'}, provider), {status: 'invalid'});
    assert.deepEqual(await shareBrowser(click, {kind: 'url', url: 'https://u:p@example.org'}, provider), {status: 'invalid'});
    assert.deepEqual(await shareBrowser(click, {kind: 'text', text: 'é'.repeat(32769)}, provider), {status: 'invalid'});
    assert.deepEqual(await shareBrowser(click, {kind: 'file', file: '/local'}, provider), {status: 'invalid'});
});
