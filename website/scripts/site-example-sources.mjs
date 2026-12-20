// Keep source selection and execution policy shared with the regression tests.
export function hasRadishApp(source) {
    return /^\s*#\[\s*radish_app\s*\(/m.test(source);
}

export function documentationSource(source, { info = '', radish = false } = {}) {
    const flags = info.trim().split(/\s+/);
    if (flags.includes('fragment')) return undefined;
    const hasMain = /\bfn\s+main\s*\(/.test(source);
    const annotated = hasRadishApp(source);
    const hasTests = /^\s*test\s+"/m.test(source);
    return {
        source: hasMain || annotated ? source : `${source}\nfn main() {}\n`,
        command: flags.includes('no-run') ? 'check' : hasTests ? 'test' : radish && !annotated ? 'run' : 'check',
    };
}

export function embeddedSources(examples, counterSource) {
    const ids = new Set();
    const sources = examples.map(({ id, source, sourceFile, browser }) => {
        if (!id || ids.has(id)) throw new Error(`Missing or duplicate example ID: ${id}`);
        ids.add(id);
        if (!source?.trim()) throw new Error(`Missing source for Radish example: ${id}`);
        // Browser code is type-checked for its actual target; the site build emits its module.
        return { name: sourceFile ?? `src/components/radish/examples.ts#${id}`, source, command: 'check',
            ...(browser ? { target: 'wasm32-browser' } : {}) };
    });
    if (!counterSource.trim()) throw new Error('Missing Architecture source');
    sources.push({ name: 'src/pages/radish/architecture.astro#counterSource', source: counterSource, command: 'run' });
    return sources;
}
