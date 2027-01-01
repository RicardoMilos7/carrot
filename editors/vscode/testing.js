// VS Code Testing view. The runner is the only discovery and execution protocol (spec/test-runner.md).
"use strict";

const cp = require("node:child_process");
const path = require("node:path");
const { randomUUID } = require("node:crypto");

// Own the whole runner process tree, including its compiler/linker and isolated test processes.
// A detached process on Unix has its own process group; Windows taskkill walks the child tree.
function stopTree(child) {
  if (!child.pid) return;
  if (process.platform === "win32") {
    const killer = cp.spawn("taskkill.exe", ["/pid", String(child.pid), "/t", "/f"], { windowsHide: true, stdio: "ignore" });
    const fallback = () => { try { child.kill(); } catch (_) {} };
    killer.once("error", fallback);
    killer.once("exit", code => { if (code !== 0) fallback(); });
  } else {
    try { process.kill(-child.pid, "SIGKILL"); } catch (e) {
      if (e.code !== "ESRCH") child.kill("SIGKILL");
    }
  }
}

// Read complete UTF-8 lines even when one JSON object or multibyte character crosses pipe chunks.
// stderr is not JSON: compile diagnostics must reach the user, including when there are no events.
function command(executable, args, cwd, token, active, onLine, onStderr) {
  if (token?.isCancellationRequested) return Promise.resolve({ cancelled: true, code: null });
  return new Promise(resolve => {
    let child;
    try {
      child = cp.spawn(executable, args, { cwd, windowsHide: true, detached: process.platform !== "win32", stdio: ["ignore", "pipe", "pipe"] });
    } catch (error) {
      resolve({ code: null, error });
      return;
    }
    let cancelled = false;
    let error;
    let closed = false;
    let pending = "";
    const cancel = () => {
      if (closed || cancelled) return;
      cancelled = true;
      stopTree(child);
    };
    active.add(cancel);
    const subscription = token?.onCancellationRequested(cancel);
    if (token?.isCancellationRequested) cancel();
    const line = text => {
      if (!cancelled && text.trim()) {
        try { onLine(JSON.parse(text)); }
        catch (e) {
          error ??= new Error(`Invalid Carrot test JSON: ${e.message}`);
          if (!closed) stopTree(child);
        }
      }
    };
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", chunk => {
      pending += chunk;
      let end;
      while ((end = pending.indexOf("\n")) !== -1) {
        line(pending.slice(0, end));
        pending = pending.slice(end + 1);
      }
    });
    child.stderr.on("data", onStderr);
    child.on("error", e => { error ??= e; });
    child.once("close", (code, signal) => {
      closed = true;
      active.delete(cancel);
      subscription?.dispose();
      line(pending);
      resolve({ code, signal, error, cancelled });
    });
  });
}

function itemId(rootId, record) {
  // Stable across discovery order, line edits and refresh. Never use a dispatcher index as an identity.
  return JSON.stringify([rootId, record.package, record.path]);
}

function terminalText(text) {
  // TestRun.appendOutput renders terminal output; its API requires CRLF rather than bare LF.
  return text.replace(/\r?\n/g, "\r\n");
}

function errorText(result, diagnostics) {
  return result.error?.message || diagnostics.trim() || `Carrot exited with ${result.code ?? result.signal ?? "no status"}.`;
}

// Passing names as individual argv entries, with '=', keeps names beginning with '-' literal.
// Limit command-line size on Windows when a user selects many individual tests.
function batches(records) {
  const out = [];
  let batch = [];
  let size = 0;
  for (const record of records) {
    const cost = 16 + record.path.length * 2;
    if (batch.length && size + cost > 8000) { out.push(batch); batch = []; size = 0; }
    batch.push(record);
    size += cost;
  }
  if (batch.length) out.push(batch);
  return out;
}

function registerTesting(vscode, carrotPath) {
  const controller = vscode.tests.createTestController("carrot.tests", "Carrot");
  const subscriptions = [];
  const active = new Set();
  const packages = new Map();
  const items = new WeakMap();
  const debugRuns = new Map();
  let disposed = false;
  let scanPromise;

  function packageId(root) { return `package:${vscode.Uri.file(root).toString()}`; }
  function scanPackages() {
    if (scanPromise) return scanPromise;
    scanPromise = (async () => {
      // Discovery builds a package and can run its build script. Do not execute code in an untrusted workspace.
      if (disposed || !vscode.workspace.isTrusted) return;
      const manifests = await vscode.workspace.findFiles("**/carrot.toml", "**/{target,node_modules,.git,.carrot}/**");
      if (disposed) return;
      const seen = new Set();
      for (const uri of manifests) {
        if (uri.scheme !== "file") continue;
        const root = path.dirname(uri.fsPath);
        const id = packageId(root);
        seen.add(id);
        if (!packages.has(id)) {
          const item = controller.createTestItem(id, path.basename(root), uri);
          item.canResolveChildren = true;
          item.description = vscode.workspace.asRelativePath(vscode.Uri.file(root), true);
          const pkg = { root, item, records: new Map(), dirty: true, loaded: false, revision: 0 };
          items.set(item, { pkg });
          packages.set(id, pkg);
          controller.items.add(item);
        }
      }
      for (const [id, pkg] of packages) {
        if (!seen.has(id)) {
          packages.delete(id);
          controller.items.delete(pkg.item.id);
          pkg.revision++;
        }
      }
    })().finally(() => { scanPromise = undefined; });
    return scanPromise;
  }

  async function discover(pkg, token) {
    if (disposed || !vscode.workspace.isTrusted) return false;
    if (!pkg.dirty && pkg.loaded) return true;
    if (pkg.discovery) {
      if (!token) return pkg.discovery;
      if (token.isCancellationRequested) return false;
      // A joined request must stop waiting on cancellation, without killing another request's discovery.
      let subscription;
      try {
        return await Promise.race([pkg.discovery, new Promise(resolve => {
          subscription = token.onCancellationRequested(() => resolve(false));
          if (token.isCancellationRequested) resolve(false);
        })]);
      } finally { subscription?.dispose(); }
    }
    const revision = pkg.revision;
    pkg.discovery = (async () => {
      pkg.item.busy = true;
      pkg.item.error = undefined;
      const records = new Map();
      const paths = new Set();
      const names = new Set();
      let diagnostics = "";
      try {
        // First milestone: the package's own test blocks, not stand-alone doc or integration programs.
        const result = await command(carrotPath(pkg.item.uri), ["test", pkg.root, "--lib", "--list", "--format", "json"], pkg.root,
          token, active, record => {
            if (!record || typeof record.package !== "string" || typeof record.path !== "string" ||
                typeof record.file !== "string" || typeof record.name !== "string" || !Number.isSafeInteger(record.line) || record.line < 1) {
              throw new Error("a listing record lacks its package, path, source location or name");
            }
            names.add(record.package);
            if (paths.has(record.path)) throw new Error(`multiple tests have the same exact path: ${record.path}`);
            paths.add(record.path);
            records.set(itemId(pkg.item.id, record), record);
          }, chunk => { diagnostics += chunk; });
        if (disposed || result.cancelled || packages.get(pkg.item.id) !== pkg || pkg.revision !== revision) return false;
        if (result.code !== 0 || result.error) throw new Error(errorText(result, diagnostics));
        if (names.size > 1) throw new Error("Open or expand a member's package instead of this multi-package workspace.");
        const next = new Map();
        for (const [id, record] of records) {
          const uri = vscode.Uri.file(path.resolve(pkg.root, record.file));
          const item = pkg.records.get(id)?.item || controller.createTestItem(id, record.path, uri);
          // TestItem.uri is readonly: recreate only if the source moved, preserving the stable ID.
          const leaf = item.uri?.toString() === uri.toString() ? item : controller.createTestItem(id, record.path, uri);
          leaf.range = new vscode.Range(record.line - 1, 0, record.line - 1, 0);
          leaf.description = record.attributes?.ignore ? "ignored" : undefined;
          leaf.error = undefined;
          const value = { ...record, item: leaf, pkg };
          items.set(leaf, value);
          next.set(id, value);
        }
        pkg.records = next;
        if (names.size === 1) pkg.item.label = names.values().next().value;
        pkg.item.children.replace([...next.values()].map(record => record.item));
        pkg.dirty = false;
        pkg.loaded = true;
        return true;
      } catch (error) {
        pkg.item.error = `Carrot test discovery: ${error.message}`;
        return false;
      } finally {
        pkg.item.busy = false;
      }
    })().finally(() => { pkg.discovery = undefined; });
    return pkg.discovery;
  }

  function invalidate(pkg) {
    pkg.dirty = true;
    pkg.revision++;
    controller.invalidateTestResults(pkg.item);
  }
  controller.resolveHandler = async item => {
    if (item) {
      const pkg = items.get(item)?.pkg;
      if (pkg && item === pkg.item) await discover(pkg);
    } else {
      await scanPackages();
      if (packages.size === 1) await discover(packages.values().next().value);
    }
  };
  controller.refreshHandler = async token => {
    await scanPackages();
    for (const pkg of packages.values()) {
      invalidate(pkg);
      // Expanding a newly found package resolves it lazily (so opening the compiler repo isn't 100 builds).
      if (pkg.loaded || packages.size === 1) await discover(pkg, token);
      if (token.isCancellationRequested) break;
    }
  };

  // Saving a source or manifest marks already-discovered locations/results stale. A manual Refresh, expanding
  // the package or running tests resolves them again using the real compiler, never an editor regex parser.
  const watcher = vscode.workspace.createFileSystemWatcher("**/*.{ct,toml}");
  function changed(uri) {
    if (uri.scheme !== "file") return;
    for (const pkg of packages.values()) {
      const rel = path.relative(pkg.root, uri.fsPath);
      if (rel && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel) && !rel.split(path.sep).includes("target")) invalidate(pkg);
    }
    if (path.basename(uri.fsPath) === "carrot.toml") void scanPackages();
  }
  subscriptions.push(watcher, watcher.onDidCreate(changed), watcher.onDidChange(changed), watcher.onDidDelete(changed),
    vscode.workspace.onDidChangeWorkspaceFolders(() => { void scanPackages(); }),
    vscode.workspace.onDidChangeConfiguration(e => {
      if (e.affectsConfiguration("carrot.path")) for (const pkg of packages.values()) invalidate(pkg);
    }));

  async function runBatch(pkg, records, run, token, wholePackage) {
    const selected = new Map(records.map(record => [record.item.id, record]));
    const remaining = new Set(selected.keys());
    let diagnostics = "";
    let compatible = false;
    let finished = false;
    let reportedFailure = false;
    const append = (text, item) => { if (text) run.appendOutput(terminalText(text), undefined, item); };
    const args = ["test", pkg.root, "--lib", "--format", "json", "--verbose"];
    if (!wholePackage) args.push("--exact", ...records.map(record => `--filter=${record.path}`));
    append(`Carrot: running ${records.length} test(s) in ${pkg.root}\n`);
    const result = await command(carrotPath(pkg.item.uri), args, pkg.root, token, active, event => {
      if (event.event === "suite_started") { compatible = event.version === 1; return; }
      if (!compatible) return;
      if (event.event === "suite_finished") { finished = true; return; }
      const id = itemId(pkg.item.id, event);
      const record = selected.get(id);
      if (!record || !remaining.has(id)) return;
      const item = record.item;
      if (event.event === "test_started") { run.started(item); return; }
      if (event.event === "subtest_failed" || event.event === "subtest_passed") {
        append(`${event.event}: ${event.subtest}${event.message ? `: ${event.message}` : ""}\n`, item);
        return;
      }
      if (!["test_passed", "test_failed", "test_flaky", "test_ignored", "test_skipped", "test_not_run"].includes(event.event)) return;
      append(event.stdout, item);
      append(event.stderr, item);
      remaining.delete(id);
      if (event.event === "test_passed") {
        if (event.cached) append("Carrot: verified cached verdict.\n", item);
        run.passed(item, event.duration_ms);
      } else if (event.event === "test_failed" || event.event === "test_flaky") {
        reportedFailure = true;
        run.failed(item, new vscode.TestMessage(event.reason || (event.event === "test_flaky" ? "Flaky test (a retry passed)." : (event.stderr?.trim() || "Test failed."))), event.duration_ms);
      } else {
        append(`Carrot: ${event.event.slice(5)}${event.reason ? `: ${event.reason}` : ""}\n`, item);
        run.skipped(item);
      }
    }, chunk => { diagnostics += chunk; append(chunk); });
    for (const id of remaining) {
      const item = selected.get(id).item;
      if (result.cancelled || token.isCancellationRequested) run.skipped(item);
      else if (compatible && finished && !result.error) {
        append("Carrot: the runner did not select this test; refresh the listing if its name changed.\n", item);
        run.skipped(item);
      } else {
        run.errored(item, new vscode.TestMessage(result.code === 0 && !compatible ? "Unsupported Carrot test event schema." : errorText(result, diagnostics)));
      }
    }
    if (!result.cancelled && (result.error || !finished || !compatible || (result.code !== 0 && !reportedFailure))) {
      const message = errorText(result, diagnostics);
      append(`Carrot: incomplete or unsuccessful test report: ${message}\n`);
      // A failure outside individual test bodies (e.g. a failing suite hook) must not leave the tree green.
      run.errored(pkg.item, new vscode.TestMessage(message));
    }
  }

  // Track only sessions launched by this run, not the user's unrelated debugger. DAP output and exit events
  // are relayed through the registered tracker (there is no second debugger protocol).
  subscriptions.push(vscode.debug.registerDebugAdapterTrackerFactory("carrot", {
    createDebugAdapterTracker(session) {
      const current = debugRuns.get(session.configuration.carrotTestingRun);
      if (!current) return undefined;
      return {
        onDidSendMessage(message) {
          if (message.type === "event" && message.event === "output" && typeof message.body?.output === "string") {
            current.run.appendOutput(terminalText(message.body.output), undefined, current.record.item);
          } else if (message.type === "event" && message.event === "exited") {
            current.exitCode = message.body?.exitCode;
          } else if (message.type === "response" && message.command === "launch" && !message.success) {
            current.error = message.message || "The debugger could not launch the test.";
          }
        },
        onError(error) { current.error = error.message; },
      };
    },
  }));
  function stopDebugSession(current) {
    if (!current.session || current.stopRequested) return;
    current.stopRequested = true;
    Promise.resolve(vscode.debug.stopDebugging(current.session)).catch(error => {
      current.error = error.message;
      current.finish();
    });
  }
  subscriptions.push(vscode.debug.onDidStartDebugSession(session => {
    const current = debugRuns.get(session.configuration.carrotTestingRun);
    if (!current) return;
    current.session = session;
    current.run.started(current.record.item);
    if (current.cancelled) stopDebugSession(current);
  }), vscode.debug.onDidTerminateDebugSession(session => {
    const current = debugRuns.get(session.configuration.carrotTestingRun);
    if (current?.session?.id === session.id) current.finish();
  }));

  async function debugTest(record, run, token) {
    const id = randomUUID();
    let finish;
    const done = new Promise(resolve => { finish = resolve; });
    const current = { run, record, finish, cancelled: false };
    debugRuns.set(id, current);
    const cancel = () => {
      current.cancelled = true;
      stopDebugSession(current);
    };
    const subscription = token.onCancellationRequested(cancel);
    active.add(cancel);
    const started = Date.now();
    try {
      if (token.isCancellationRequested) { run.skipped(record.item); return; }
      const launch = { type: "carrot", request: "launch", name: `Carrot test: ${record.path}`, target: record.pkg.root,
        cwd: record.pkg.root, test: record.path, testExact: true, carrotTestingRun: id };
      if (!(await vscode.debug.startDebugging(vscode.workspace.getWorkspaceFolder(record.pkg.item.uri), launch))) {
        current.error ??= "The debug session could not be started.";
      } else {
        // startDebugging resolves when the session starts, not when it finishes.
        await done;
      }
      const special = record.attributes?.should_panic || record.attributes?.should_fail || record.attributes?.kind === "should_not_compile";
      if (current.cancelled || token.isCancellationRequested) run.skipped(record.item);
      else if (current.error) run.errored(record.item, new vscode.TestMessage(current.error));
      else if (!Number.isInteger(current.exitCode) || special) {
        run.appendOutput("Debug session ended; run the test normally for its runner verdict.\r\n", undefined, record.item);
        run.skipped(record.item);
      } else if (current.exitCode === 0) run.passed(record.item, Date.now() - started);
      else run.failed(record.item, new vscode.TestMessage(`Debuggee exited with code ${current.exitCode}.`), Date.now() - started);
    } catch (error) {
      if (current.cancelled || token.isCancellationRequested) run.skipped(record.item);
      else run.errored(record.item, new vscode.TestMessage(error.message));
    } finally {
      active.delete(cancel);
      subscription.dispose();
      debugRuns.delete(id);
    }
  }

  async function execute(request, token, debug) {
    const run = controller.createTestRun(request);
    try {
      if (!vscode.workspace.isTrusted || disposed) return;
      await scanPackages();
      const groups = new Map();
      const excludes = new Set((request.exclude || []).map(item => item.id));
      const include = request.include ?? [...packages.values()].map(pkg => pkg.item);
      for (const item of include) {
        const pkg = items.get(item)?.pkg;
        if (!pkg || excludes.has(pkg.item.id) || excludes.has(item.id)) continue;
        if (!groups.has(pkg)) groups.set(pkg, { all: false, items: new Map() });
        const group = groups.get(pkg);
        if (item === pkg.item) group.all = true;
        else group.items.set(item.id, item);
      }
      for (const [pkg, group] of groups) {
        if (token.isCancellationRequested) {
          run.skipped(pkg.item);
          for (const item of group.items.values()) run.skipped(item);
          continue;
        }
        if (!(await discover(pkg, token))) {
          const message = new vscode.TestMessage(String(pkg.item.error || "Test discovery changed; refresh and try again."));
          if (token.isCancellationRequested) run.skipped(pkg.item);
          else run.errored(pkg.item, message);
          for (const item of group.items.values()) {
            if (token.isCancellationRequested) run.skipped(item); else run.errored(item, message);
          }
          continue;
        }
        const records = [...pkg.records.values()].filter(r => !excludes.has(r.item.id) && (group.all || group.items.has(r.item.id)));
        for (const [id, item] of group.items) if (!pkg.records.has(id)) {
          run.errored(item, new vscode.TestMessage("This test no longer exists; refresh the Testing view."));
        }
        for (const record of records) run.enqueued(record.item);
        if (debug) {
          for (const record of records) {
            if (token.isCancellationRequested || record.attributes?.ignore) run.skipped(record.item);
            else await debugTest(record, run, token);
          }
        } else {
          const whole = group.all && records.length === pkg.records.size;
          for (const batch of whole && records.length ? [records] : batches(records)) {
            if (token.isCancellationRequested) for (const record of batch) run.skipped(record.item);
            else await runBatch(pkg, batch, run, token, whole);
          }
        }
      }
    } catch (error) {
      run.appendOutput(`Carrot Testing: ${terminalText(error.message)}\r\n`);
    } finally { run.end(); }
  }

  controller.createRunProfile("Run", vscode.TestRunProfileKind.Run, (request, token) => execute(request, token, false), true);
  controller.createRunProfile("Debug", vscode.TestRunProfileKind.Debug, (request, token) => execute(request, token, true), true);
  return {
    dispose() {
      disposed = true;
      for (const cancel of active) cancel();
      for (const subscription of subscriptions) subscription.dispose();
      for (const current of debugRuns.values()) current.finish();
      controller.dispose();
    },
  };
}

module.exports = { registerTesting, command };
