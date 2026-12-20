/** Build the real Carrot/Wasm demos that the static Radish website serves. */
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { radishAppCommand } from './radish-app-command.mjs';
import { examples } from '../src/components/radish/examples.ts';

const repo = fileURLToPath(new URL('../..', import.meta.url));
const parent = join(repo, 'website/public/radish');
const destination = join(parent, 'live');
const configured = process.env.CARROT;
const carrot = (configured && /[/\\]/.test(configured) ? resolve(configured) : configured) || ['target/ci/carrot', 'target/release/carrot', 'target/debug/carrot']
    .map((path) => resolve(repo, path + (process.platform === 'win32' ? '.exe' : '')))
    .find(existsSync) || 'carrot';

const browserModules = (folder) => readdirSync(join(repo, folder), { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith('.mjs'))
    .map(({ name }) => `${folder}/${name}`)
    .sort();
const hostModules = [
    ...browserModules('packages/radish/browser'),
    ...browserModules('packages/javascript/browser'),
    'packages/radish/browser-examples/capabilities.mjs',
];

function copyModule(name, staging) {
    const source = join(repo, name);
    const target = join(staging, name);
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(source, target);
}

function buildExample(example, staging, environment, annotatedApp) {
    if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(example.id)) {
        throw new Error(`Invalid example ID: ${example.id}`);
    }
    const source = join(repo, example.sourceFile);
    const folder = join(staging, example.id);
    // Not recursive: duplicate IDs are an error, never a silently overwritten demo.
    mkdirSync(folder);
    const object = join(folder, 'app.wasm');
    console.log(`Building Radish demo: ${example.id}`);
    const annotated = /^\s*#\[\s*radish_app\s*\(/m.test(readFileSync(source, 'utf8'));
    const run = annotated ? annotatedApp(source, object, {target: 'wasm32-browser', release: true}) :
        spawnSync(carrot, ['build', '--offline', '--release', '--target', 'wasm32-browser', source, '-o', object], {
        cwd: repo,
        env: environment,
        stdio: 'inherit',
        timeout: 240_000,
    });
    if (run.error || run.status !== 0) {
        if (annotated) process.stderr.write((run.stdout ?? '') + (run.stderr ?? ''));
        throw new Error(`Failed to build ${relative(repo, source)}: ${run.error ?? run.signal ?? run.status}`);
    }
    const header = readFileSync(object).subarray(0, 8).toString('hex');
    if (header !== '0061736d01000000' || !existsSync(join(folder, 'app.mjs'))) {
        throw new Error(`Carrot did not produce both WebAssembly and its loader for ${example.id}`);
    }
}

mkdirSync(parent, { recursive: true });
const staging = mkdtempSync(join(tmpdir(), 'carrot-radish-site-'));
const output = join(staging, 'live');
try {
    mkdirSync(output);
    const environment = {
        ...process.env,
        CARROT_PACKAGES: resolve(repo, 'packages'),
        CARROT_TARGET_DIR: join(staging, 'target'),
        CARROT_HOME: process.env.CARROT_HOME ? resolve(process.env.CARROT_HOME) : join(staging, 'home'),
        CARROT_JOBS: process.env.CARROT_JOBS || '2',
    };
    for (const entry of ['packages/radish/browser/host.mjs', 'packages/javascript/browser/interop.mjs']) {
        if (!hostModules.includes(entry)) throw new Error(`Required browser module is missing: ${entry}`);
    }
    for (const module of hostModules) copyModule(module, output);
    const annotatedApp = radishAppCommand(carrot, repo, staging, environment);
    for (const example of examples) buildExample(example, output, environment, annotatedApp);
    const artwork = ['orchard.png', 'pulse.svg'].map((name) => {
        const path = `asset-studio/${name}`;
        copyFileSync(join(repo, 'packages/radish/examples/assets/gallery', name), join(output, path));
        return path;
    });
    writeFileSync(join(output, 'manifest.json'), JSON.stringify(examples.map(({ id }) => id)) + '\n');

    // Keep compiler caches out of public content and only replace a generated preview after every build passes.
    const installed = mkdtempSync(join(parent, '.radish-install-'));
    try {
        for (const module of [...hostModules, ...artwork, 'manifest.json', ...examples.flatMap(({ id }) => [`${id}/app.wasm`, `${id}/app.mjs`])]) {
            const target = join(installed, module);
            mkdirSync(dirname(target), { recursive: true });
            copyFileSync(join(output, module), target);
        }
        rmSync(destination, { recursive: true, force: true });
        renameSync(installed, destination);
    } finally {
        rmSync(installed, { recursive: true, force: true });
    }
    console.log(`Built ${examples.length} Radish apps for wasm32-browser`);
} finally {
    rmSync(staging, { recursive: true, force: true });
}
