# Foreign dependency release checks

This checklist covers npm, PyPI, crates.io, and Maven. The
[foreign dependency contract](../spec/foreign-dependencies.md) documents
which types and targets the compiler supports. Production readiness means
the supported surface works reliably, not that every source-language
feature has a Carrot equivalent.

## Required checks per release candidate

- Run **Foreign dependencies** on the exact candidate commit. The Linux
  job exercises native and browser targets. The macOS and Windows jobs
  exercise the native registry, binding, editor, and runtime paths. Do
  not count a queued, canceled, or skipped job as passing.
- Start from an empty project directory. Verify that a single
  `carrot fetch` prepares the declared dependencies, writes both lockfiles,
  and makes editor completion, hover, and definition navigation available for
  metadata-only bridges. For Rust, verify a cold fetch only pins the archives;
  explicitly add a native crate with `carrot add --foreign crates` and check its
  generated source, upstream documentation, completion, signature, and navigation
  before the first application build. The add may run the selected Cargo graph's
  build scripts and proc macros for rustdoc; it must not compile the generated
  native static shim, run an unrelated deferred crate, or publish a failed edit.
  Confirm the editor doesn't need the registry or run dependency code.
- Remove access to the registry after fetching. Verify that locked,
  offline builds reproduce the bindings without changing either lockfile,
  and that build depfiles include the archive and the foreign lock.
  A corrupted cache archive must cause an error rather than a repair
  or a surprising version selection under `--locked --offline`.
- Check managed handles and async adapters at the public API boundary:
  independent sessions, normal disposal, cancellation/deadlines where
  specified, stale handles, exceptions, and process cleanup.
- Run the [six loopback HTTP examples](../examples/foreign-social/README.md)
  against real packages. Verify requests, Unicode, invalid input, and that
  shutdown releases the listening port. The local-registry tests don't
  replace these runs. Record the OS, runtime versions, and whether downloaded
  dependencies were warm. Keep compilation and download timings separate.
- Run the website build and link checks, plus `check_tests` and
  `check_error_docs` from the repository test driver. List any remaining
  limitations before recommending the update.

Only run build scripts or dependency code when the relevant command and
trust policy allow it. Keep registry packages, extracted artifacts, and
editor caches separate from the user's system environments. Avoid using
a fallback that silently relaxes artifact integrity or type checking.
