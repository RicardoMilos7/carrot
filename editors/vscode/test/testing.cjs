// Headless integration test of the VS Code Testing client. Its API boundary is a small in-memory
// editor double; discovery, filtering, output, failure and cancellation use the actual Carrot CLI.
// Run: node editors/vscode/test/testing.cjs /absolute/path/to/carrot
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { command, registerTesting } = require("../testing");

const executable = process.argv[2] || process.env.CARROT || "carrot";
const compiler = executable.includes(path.sep) || executable.includes("/") ? path.resolve(executable) : executable;
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
function events() {
  const listeners = new Set();
  return {
    on(fn) { listeners.add(fn); return { dispose() { listeners.delete(fn); } }; },
    fire(value) { for (const fn of [...listeners]) fn(value); },
  };
}
function cancellation() {
  const ev = events();
  return { isCancellationRequested: false, onCancellationRequested: ev.on,
    cancel() { this.isCancellationRequested = true; ev.fire(); } };
}
function collection() {
  const map = new Map();
  return { add(item) { map.set(item.id, item); }, delete(id) { map.delete(id); }, get(id) { return map.get(id); },
    replace(items) { map.clear(); for (const item of items) map.set(item.id, item); },
    forEach(fn) { map.forEach(fn); }, get size() { return map.size; }, values() { return [...map.values()]; } };
}
function uri(file) { return { scheme: "file", fsPath: path.resolve(file), toString: () => pathToFileURL(path.resolve(file)).href }; }
function harness(root) {
  const created = events(), changed = events(), deleted = events(), folders = events(), config = events();
  const starts = events(), ends = events();
  const runs = [], launches = [], stops = [], profiles = {}, invalidations = [];
  let trackerFactory;
  const controller = {
    items: collection(),
    createTestItem(id, label, file) { return { id, label, uri: file, children: collection() }; },
    createRunProfile(label, kind, handler) { profiles[kind] = handler; },
    invalidateTestResults(item) { invalidations.push(item); },
    createTestRun() {
      const result = { states: new Map(), output: [], ended: false, onStarted: undefined };
      for (const state of ["enqueued", "started", "passed", "failed", "errored", "skipped"]) {
        result[state] = (item, message) => {
          result.states.set(item.id, { state, message });
          if (state === "started") result.onStarted?.(item);
        };
      }
      result.appendOutput = (text, _location, item) => result.output.push({ text, item: item?.id });
      result.end = () => { result.ended = true; };
      runs.push(result);
      return result;
    },
    dispose() {},
  };
  const vscode = {
    Uri: { file: uri }, Range: class { constructor(sl, sc, el, ec) { this.start = { line: sl, character: sc }; this.end = { line: el, character: ec }; } },
    TestMessage: class { constructor(message) { this.message = message; } }, TestRunProfileKind: { Run: 1, Debug: 2 },
    tests: { createTestController: () => controller },
    workspace: {
      isTrusted: true, findFiles: async () => [uri(path.join(root, "carrot.toml"))],
      asRelativePath: file => path.relative(root, file.fsPath), getWorkspaceFolder: () => ({ uri: uri(root), name: "fixture" }),
      createFileSystemWatcher: () => ({ onDidCreate: created.on, onDidChange: changed.on, onDidDelete: deleted.on, dispose() {} }),
      onDidChangeWorkspaceFolders: folders.on, onDidChangeConfiguration: config.on,
    },
    debug: {
      registerDebugAdapterTrackerFactory: (_type, factory) => { trackerFactory = factory; return { dispose() {} }; },
      onDidStartDebugSession: starts.on, onDidTerminateDebugSession: ends.on,
      async startDebugging(folder, launch) {
        const session = { id: String(launches.length), configuration: launch, workspaceFolder: folder };
        launches.push(session);
        const tracker = trackerFactory.createDebugAdapterTracker(session);
        setImmediate(() => {
          starts.fire(session);
          if (stops.includes(session)) return;
          tracker.onDidSendMessage({ type: "event", event: "output", body: { output: "debug stream\n" } });
          tracker.onDidSendMessage({ type: "event", event: "exited", body: { exitCode: 0 } });
          // An unrelated session ending must not finish the selected test's session.
          ends.fire({ id: "unrelated", configuration: { type: "carrot" } });
          ends.fire(session);
        });
        return true;
      },
      async stopDebugging(session) { stops.push(session); ends.fire(session); },
    },
  };
  return { vscode, controller, profiles, runs, launches, stops, changed, invalidations };
}

// A process-tree cancellation witness independent of the test runner. The child owns a real grandchild;
// cancellation must end both, not just close the runner's pipe. Unix zombies are already dead.
function alive(pid) {
  try { process.kill(pid, 0); } catch (e) { if (e.code === "ESRCH") return false; throw e; }
  if (process.platform === "linux") {
    try { if (/\) Z /.test(fs.readFileSync(`/proc/${pid}/stat`, "utf8"))) return false; }
    catch (e) { if (e.code === "ENOENT") return false; throw e; }
  }
  return true;
}
async function processCancellation(root) {
  const token = cancellation();
  const owned = new Set();
  let parent, grandchild;
  const script = `const cp = require('node:child_process');
    const child = cp.spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], {stdio:'ignore'});
    console.log(JSON.stringify({parent:process.pid, grandchild:child.pid}));
    setInterval(() => {}, 1000);`;
  try {
    const result = await command(process.execPath, ["-e", script], root, token, owned, event => {
      parent = event.parent; grandchild = event.grandchild;
      try { assert(alive(parent) && alive(grandchild)); } finally { token.cancel(); }
    }, () => {});
    assert(result.cancelled);
    assert.equal(result.error, undefined);
    assert.equal(owned.size, 0);
    assert(parent && grandchild);
    for (let i = 0; i < 50 && (alive(parent) || alive(grandchild)); i++) await delay(50);
    assert(!alive(parent), "owned process survived cancellation");
    assert(!alive(grandchild), "owned grandchild survived cancellation");
  } finally {
    token.cancel();
    for (const pid of [grandchild, parent]) if (pid && alive(pid)) { try { process.kill(pid, "SIGKILL"); } catch (_) {} }
  }
}

async function verify() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "carrot-testing view-"));
  const src = path.join(root, "src");
  fs.mkdirSync(src);
  fs.writeFileSync(path.join(root, "carrot.toml"), '[package]\nname = "testing_fixture"\n');
  const main = path.join(src, "main.ct");
  fs.writeFileSync(main, `fn main() {}

test "same" { println("entry output") }
test "same longer" { println("WRONG SIBLING") }
test "123" { println("numeric output") }
test "-quoted \\"ñ\\"" { println("unicode ñ") }
test "failure" { println("before fail")
    assert(false)? }
#[ignore]
test "ignored" { assert(false)? }
test "slow" { sleep(Duration.from_millis(30000)) }
`);
  fs.writeFileSync(path.join(src, "other.ct"), 'test "same" { println("module output") }\n');
  const h = harness(root);
  const testing = registerTesting(h.vscode, _uri => compiler);
  try {
    await h.controller.resolveHandler();
    const pkg = h.controller.items.values()[0];
    assert(pkg, "one package must be shown");
    assert.equal(pkg.error, undefined, pkg.error);
    assert.equal(pkg.label, "testing_fixture");
    let byName = name => pkg.children.values().find(item => item.label === name);
    assert.equal(pkg.children.size, 8);
    const entry = byName("same");
    const mod = byName("other.same");
    assert(entry && mod && entry.id !== mod.id);
    // The CLI reports canonical source paths. A temporary or workspace directory may
    // be reached through a symlink (macOS /var is /private/var) or a Windows 8.3
    // alias (RUNNER~1). Use the native realpath to resolve both to the same file.
    assert.equal(fs.realpathSync.native(entry.uri.fsPath), fs.realpathSync.native(main));
    assert.equal(entry.range.start.line, 2);
    assert.equal(fs.realpathSync.native(mod.uri.fsPath), fs.realpathSync.native(path.join(src, "other.ct")));
    assert.equal(byName("ignored").description, "ignored");

    // Line insertion changes source range but not the stable item identity or object.
    fs.writeFileSync(main, "\n\n" + fs.readFileSync(main, "utf8"));
    h.changed.fire(uri(main));
    assert(h.invalidations.length > 0);
    await h.controller.refreshHandler(cancellation());
    assert.equal(byName("same"), entry);
    assert.equal(entry.range.start.line, 4);

    async function run(include, exclude = [], token = cancellation()) {
      await h.profiles[1]({ include, exclude }, token);
      const actual = h.runs.at(-1);
      assert(actual.ended);
      return actual;
    }
    const state = (run, item) => run.states.get(item.id)?.state;
    const output = run => run.output.map(value => value.text).join("");

    console.log("Testing discovery and stable source ranges passed");
    const preCancelled = cancellation();
    preCancelled.cancel();
    const notStarted = await run([entry], [], preCancelled);
    assert.equal(state(notStarted, entry), "skipped");
    const selected = await run([entry]);
    assert.equal(state(selected, entry), "passed", output(selected));
    assert(!selected.states.has(mod.id));
    assert.match(output(selected), /entry output\r\n/);
    assert.doesNotMatch(output(selected), /WRONG SIBLING|module output/);
    // Same exact path on rerun; Unicode and flag-like names are not interpreted as shell/options.
    const weird = byName('-quoted "ñ"');
    assert(weird, pkg.children.values().map(i => i.label).join(", "));
    const second = await run([mod, byName("123"), weird, byName("failure"), byName("ignored")]);
    assert.equal(state(second, mod), "passed", output(second));
    assert.equal(state(second, weird), "passed", output(second));
    assert.equal(state(second, byName("123")), "passed");
    assert.equal(state(second, byName("failure")), "failed");
    assert.equal(state(second, byName("ignored")), "skipped");
    assert.match(output(second), /module output/);
    assert.match(output(second), /before fail/);
    assert.match(output(second), /unicode ñ/);
    assert.doesNotMatch(output(second), /WRONG SIBLING|entry output/);
    const excluding = await run([pkg], pkg.children.values().filter(item => item !== entry));
    assert.equal(state(excluding, entry), "passed", output(excluding));
    assert.equal(excluding.states.size, 1);
    const rerun = await run([entry]);
    assert.equal(state(rerun, entry), "passed");

    console.log("Testing exact selection, failures, exclusions and rerun passed");
    // A real runner build failure must be an error, not a passed or silently skipped test.
    const original = fs.readFileSync(main, "utf8");
    fs.writeFileSync(main, original + "\nnot_valid_carrot_at_all\n");
    h.changed.fire(uri(main));
    const broken = await run([entry]);
    assert.equal(state(broken, entry), "errored", output(broken));
    fs.writeFileSync(main, original);
    h.changed.fire(uri(main));
    assert.equal(state(await run([entry]), entry), "passed");

    console.log("Testing build-error recovery passed");
    // Cancel only after the actual test_started event, so the real worker is running, not just discovery.
    const slow = byName("slow");
    const token = cancellation();
    let startTime;
    const slowRun = run([slow], [], token);
    h.runs.at(-1).onStarted = item => { if (item === slow) { startTime = Date.now(); setTimeout(() => token.cancel(), 300); } };
    const cancelled = await slowRun;
    assert(startTime, output(cancelled));
    assert(Date.now() - startTime < 15000, "cancel waited for the 30-second test");
    assert.equal(state(cancelled, slow), "skipped", output(cancelled));
    await processCancellation(root);
    console.log("Testing actual runner and process-tree cancellation passed");

    // Debugging chooses an exact semantic path, even if it is all digits, with the existing DAP adapter.
    const number = byName("123");
    await h.profiles[2]({ include: [number] }, cancellation());
    const launch = h.launches.at(-1).configuration;
    assert.equal(launch.test, "123");
    assert.equal(launch.testExact, true);
    assert.equal(launch.target, root);
    assert.equal(launch.cwd, root);
    assert.equal(state(h.runs.at(-1), number), "passed");
    assert.match(output(h.runs.at(-1)), /debug stream\r\n/);
    const debugToken = cancellation();
    const debug = h.profiles[2]({ include: [number] }, debugToken);
    h.runs.at(-1).onStarted = () => debugToken.cancel();
    await debug;
    assert.equal(h.stops.length, 1, "debug cancellation must stop only its own session");
    assert.equal(h.stops[0], h.launches.at(-1));
    assert.equal(state(h.runs.at(-1), number), "skipped");
    console.log("Carrot Testing view: real CLI discovery, stable locations, exact selection, run/retry, failure, ignored, output and process-tree cancellation passed; editor/DAP integration API contract passed.");
  } finally {
    testing.dispose();
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}

verify().catch(error => { console.error(error); process.exitCode = 1; });
