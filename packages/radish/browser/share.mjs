/** Optional, user-mediated browser sharing. Import only from a host that wants it. */
const maxText = 64 * 1024;
const maxFile = 16 * 1024 * 1024;
const size = value => new TextEncoder().encode(value).length;

function shareData(request) {
    if (!request || typeof request !== 'object') throw new TypeError('Expected share data');
    switch (request.kind) {
    case 'text':
        if (typeof request.text !== 'string' || request.text.length > maxText || size(request.text) > maxText
            || request.text.length === 0) throw new RangeError('Invalid share text');
        return {text: request.text};
    case 'url': {
        if (typeof request.url !== 'string' || request.url.length > 4096) throw new RangeError('Invalid share URL');
        const url = new URL(request.url);
        if (!['https:', 'http:'].includes(url.protocol) || url.username || url.password) {
            throw new RangeError('Only public HTTP(S) URLs without credentials can be shared');
        }
        return {url: url.href};
    }
    case 'file':
        // File contents are explicitly selected or exported by the app. Never
        // read paths, fetch URLs, or open a chooser to construct a payload.
        if (typeof File !== 'function' || !(request.file instanceof File) || request.file.size > maxFile
            || request.file.name.length === 0) throw new RangeError('Invalid exported share file');
        return {files: [request.file]};
    default: throw new TypeError('Unknown share kind');
    }
}

/** Without prompting, tell whether this host and payload support system sharing. */
export function canShareBrowser(request, provider = globalThis.navigator) {
    try {
        if (typeof provider?.share !== 'function') return false;
        const data = shareData(request);
        return typeof provider.canShare === 'function' ? provider.canShare(data) : request.kind !== 'file';
    } catch {
        return false;
    }
}

/**
 * Call directly from a trusted host click handler, before awaiting anything.
 * This deliberately never falls back to copying, fetching or opening a URL.
 * The selected File remains referenced until the platform flow settles.
 */
export async function shareBrowser(event, request, provider = globalThis.navigator) {
    if (!event?.isTrusted || event.type !== 'click' || provider?.userActivation?.isActive === false) {
        return {status: 'not-activated'};
    }
    let data;
    try {
        data = shareData(request);
    } catch {
        return {status: 'invalid'};
    }
    if (typeof provider?.share !== 'function') return {status: 'unsupported'};
    try {
        if (typeof provider.canShare === 'function' ? !provider.canShare(data) : request.kind === 'file') {
            return {status: 'unsupported'};
        }
        await provider.share(data);
        return {status: 'shared'};
    } catch (error) {
        if (error?.name === 'AbortError') return {status: 'cancelled'};
        return {status: 'refused'};
    }
}
