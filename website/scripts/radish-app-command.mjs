import { spawnSync } from 'node:child_process';
import { join } from 'node:path';

export function radishCliCommands(carrot, repo, work, env = process.env) {
    const cli = join(work, process.platform === 'win32' ? 'radish.exe' : 'radish');
    const childEnv = { ...env, CARROT: carrot };
    let ready = false;
    function run(args, timeout = 240_000) {
        if (!ready) {
            const build = spawnSync(carrot, ['build', '--offline', join(repo, 'packages/radish-cli'), '-o', cli], {
                cwd: repo, env: childEnv, encoding: 'utf8', timeout: 240_000,
            });
            if (build.status !== 0 || build.error) return build;
            ready = true;
        }
        return spawnSync(cli, args, {
            cwd: repo, env: childEnv, encoding: 'utf8', timeout,
        });
    }
    return {
        app(source, output, { target = 'native', check = false, release = false, timeout } = {}) {
            return run(['app', source, output, '--target', target, ...(check ? ['--check'] : []), ...(release ? ['--release'] : [])], timeout);
        },
        checkProject(project, target) {
            return run(['check', '--project', project, '--target', target]);
        },
    };
}
