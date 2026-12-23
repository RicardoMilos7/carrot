# `carrot watch`

Watch mode (stage 3; issue #632). `carrot watch [check|build|test|run] <target>` runs a command, waits for the files it
reads to change, and runs it again; `--watch` on `build`, `run`, `test`, and `check` is the same thing. This file is the
exact behavior, with a rule ID for each point and the tests that cover it. Every behavior below is covered by
`carrot_test_driver check_watch` (the end-to-end runs against a built driver) and by the unit tests in
`crates/carrot_driver/src/watch.rs` (the pure parts: the flags, the positional words, the imports, the snapshot).

## The command

```
carrot watch [check|build|test|run] <file.ct | package directory> [OPTIONS] [--no-clear]
carrot <check|build|test|run> <target> --watch [--no-clear] [OPTIONS]
```

The command defaults to `check`. Every other word is the command's own: a watched command takes exactly the options the
plain command takes (`--release`, `-o`, filters, `-- <program arguments>`, the diagnostics options, ...), and
`--watch` and `--no-clear` are removed before the command sees them.

**WT1. The same commands.** By default each run is the `carrot` executable started as a child process with the command's
arguments, so a watched run prints exactly what the plain command prints, exits with the same status (which the watcher
reports instead of exiting), and uses the cached and incremental builds when they exist (issue #243): there is no
second code path to drift from the first. `carrot` exits with status 2 for a usage error: a missing or unknown target,
a directory without `carrot.toml`, or `--no-clear` without `--watch` on a plain command. Otherwise it runs until it is
interrupted (Ctrl-C), then stops its owned process tree and exits with the status of the last run (0 when it passed,
1 when it failed, or that command's exit status).
When `CARROT_DAEMON=1`, a watched `check` enters that same check command in the watcher process, without
the one-shot memory policy. A compatible daemon answers eligible checks directly. If it is unavailable or
the input needs the ordinary compiler, that frontend checks the edit and reports the same exit status.
Tests: `carrot_test_driver check_watch` (the usage errors; every run).

**WT2. What is watched.** For a package: every file under its directory, its workspace root manifest, and the same
for every path dependency (transitively), so the sources, `carrot.toml`, `build.ct`, headers, and `embed`ded files
are all inputs. Every reachable dependency manifest is traversed even when its directory lies inside an already
watched root, so a nested dependency can add an external sibling. After a manifest or workspace edit the transitive
graph is refreshed: added and retargeted path dependencies are watched, and removed roots are retired. While a
manifest is temporarily invalid the previous subscriptions stay watched so the watcher remains usable. For a one-file
target: that file. For `build` and `run`, the files and directories a build read besides the sources (`--emit-deps`,
the files `embed` and a build script declared) are watched too, wherever they are; a declared directory input stands
for every file under it, recursively (`spec/build-scripts.md` BS5). A change is a file that was added, removed, or
whose modification time or length changed.
Tests: `carrot_test_driver check_watch` (an edit, a new source file, a file inside a build script's declared directory input
outside the package; issue #1806: adding, retargeting, and removing sibling path dependencies, edits to nested and
transitive dependency sources, workspace dependency retargeting, an invalid manifest during editing, and retired
roots); `watch.rs` (the snapshot, and roots following a dependency under a watched root to an external sibling).

**WT3. What is not.** The `target` directory at the top of a watched directory, every entry whose name starts with a dot
(`.git` and other version-control metadata), `carrot.lock` (the commands rewrite it), and the files the command itself
writes: the executable `carrot build` leaves in the working directory (named after the package, or `-o`'s path),
`--emit-ir`'s and `--emit-deps`'s files. A command's own output never starts the next run.
Tests: `carrot_test_driver check_watch` (files under `target/`, `.git/`, and `carrot.lock`; the build's executable inside the
package directory); `watch.rs` (the snapshot).

**WT4. Debounce.** The watcher looks at the files every 50 ms. After it sees a change it waits until the files have been
unchanged for 150 ms, so an editor's save that touches several files, or writes one in two steps, starts one run. An
edit made while a command is running is seen as soon as the run ends and starts the next run.
Tests: `carrot_test_driver check_watch` (one run per edit).

**WT5. The screen.** Before each run, including the first, the screen is cleared with `ESC [ 2 J ESC [ 3 J ESC [ H`
on standard output, unless `--no-clear` is given. The watcher's own lines go to standard error, start with `watch:`, and
name what happened: `watch: <file> changed, rerunning` (the first changed file, and the number of others), `watch:
<command> finished` or `watch: <command> failed with exit status <n>`, and `watch: waiting for changes (Ctrl-C to
stop)` once a run is over. A failing run is not the end of watching: fixing the file starts the next run.
Tests: `carrot_test_driver check_watch` (every run's lines; the clear sequence and `--no-clear`).

**WT6. `run` restarts the program.** `watch run` builds with `carrot build` (with the run options, into a temporary
file), starts the program with the arguments after `--`, and leaves it running while it waits for changes. A change
kills the program (it is not left running), builds again, and starts the new one; when the program exits by itself the
watcher says `watch: the program exited with exit status <n>` and keeps waiting. A build that fails starts no program.
The program and the helpers it starts form an owned process tree: a process group of its own on Unix, and a job object
on Windows. On a change, on Ctrl-C, and when the watch state is dropped, the watcher stops that whole tree with a
bounded graceful request (SIGTERM on Unix, Ctrl-Break on Windows when a console is attached) followed by a forced stop
(SIGKILL to the group, `TerminateJobObject`) when it does not exit promptly, and the next program starts only after the
tree is gone. Only the owned group or job is signalled, never unrelated processes. A process that deliberately
detaches from the tree (a new Unix session or process group, or an allowed Windows job breakaway) is outside the
managed tree and may survive a restart.
Tests: `carrot_test_driver check_watch` (`watch run`: the first output, the restart; an app-owned helper holding a
local listener disappears on restart and when the watcher is interrupted, and the listener can be bound again);
`watch/process_tree.rs` (the owned process group cleanup on drop on Unix and the job shutdown on Windows).

**WT7. Test only affected or unproven verdicts after an edit.** The first `carrot watch test` runs the full plan. After a change it performs one `carrot test --changed` pass. A still-valid passing verdict appears as skipped with a reason; the runner starts every changed or unproven test, including tests in otherwise unchanged modules. Deleting a receipt, changing the target/profile, or introducing a host effect cannot silently skip a test (see [test verdicts](test-runner.md)).

**Ordering runnable tests.** After a change, one `carrot test` run builds and discovers the
selected tests once, then prefers the tests of each changed module and each module that imports one of them, directly
or through others (`use` declarations are read from the source text; `use a.b.item` makes the module the importing
one of `a.b`), written `<module>.`. The watcher says `watch: running the tests of <modules> first` and gives the
runner those filters (`CARROT_TEST_PRIORITY`, `spec/test-runner.md`): the runner runs each runnable test once, the
affected tests first and then the remaining selected tests in declaration order, with the report still in declaration
order. A failing affected test stops the run before the remaining tests start (they are reported not run), so the
failure is not buried. The first run after starting, and every run where the change cannot be mapped to modules, runs
every runnable test once with no priority: a change to anything but a `.ct` file under the package's own `src/` (the
manifest, a build input, a path dependency, a new file the module list does not know), a change that reaches
`src/main.ct` (the entry module's tests have no module prefix to filter by), a one-file target, and a command line
that selects tests itself (`--filter`, a positional filter, `--exact`, `--shard`, `--failed`, `--list`, `--doc`,
`--ignored`, `--workspace`).
With `CARROT_NO_VERDICT_CACHE=1`, every selected test is runnable.
Tests: `carrot_test_driver check_watch` (`watch test`: the unsplit first run; an edit to `alpha` runs `alpha` and its
dependent `beta` before `gamma` in one plan with each runnable test once; a failing affected test stops before the
remaining test; JSON events show one `suite_started`); `watch.rs` (the imports, the dependents, and the explicit
selectors); `test_runner/select.rs` (the priority split).

## Notes

- The files are polled, not subscribed to, so it works the same on every platform and over network and container file
  systems, at the price of a delay of up to the poll interval plus the debounce. A change that keeps both the
  modification time and the length of a file is not seen.
- Ctrl-C stops the watcher and the program `run` started with it, and the watcher exits with the status of the last
  run.
