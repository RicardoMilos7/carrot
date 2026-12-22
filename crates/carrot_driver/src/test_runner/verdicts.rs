//! Verified pass receipts. Incomplete writes, unknown schemas, missing markers and corrupt records
//! all miss. Failure records cannot be mistaken for passes; cache I/O cannot fail the test run.

use super::{Args, CompiledPackage, Planned, Run};
use std::path::{Path, PathBuf};

pub(super) struct Receipt {
    directory: PathBuf,
    digest: Option<String>,
}

pub(super) struct Policy {
    root: Option<PathBuf>,
    prefix: String,
    replay: bool,
}

impl Policy {
    pub fn new(args: &Args, failed_file: Option<&Path>) -> Self {
        let root = failed_file.and_then(Path::parent).and_then(Path::parent).map(|p| p.join("verdicts/v1"));
        let replay = !args.metrics
            && !args.failed
            && args.shard.is_none()
            && !args.exact
            && args.filters.is_empty()
            && !args.verbose
            && !args.interpret
            && !args.fuzz_replay
            && !args.mutate
            && args.snapshots == super::snapshots::SnapshotMode::Check
            && !args.update_golden
            && args.seed.is_none()
            && args.shuffle.is_none()
            && args.repeat.is_none()
            && !args.repeat_until_fail
            && args.explore.is_none()
            && !args.sanitize.needs_runtime()
            && !args.sanitize.instruments()
            && args.timeout_ms.is_none()
            && args.pgo_use.is_none()
            && !args.pgo_generate
            && !matches!(std::env::var("CARROT_NO_VERDICT_CACHE").as_deref(), Ok("1"))
            && std::env::var_os("CARROT_TEST_TRACE").is_none();
        let prefix = if root.is_some() && replay {
            // Include the environment actually admitted to the isolated process. Temporary directory
            // and display name use a sentinel: proven code cannot inspect the directory, and identity
            // is added separately. The raw environment is never written to a receipt.
            let isolated = super::isolation_env(Path::new("."), "CARROT_TEST", "");
            format!(
                "verdict-v1\0{}\0{}\0{:?}\0{:?}\0{:?}\0{}\0{}\0{}\0{}",
                carrot_query::library::compiler_identity(),
                carrot_tir::target::current().triple(),
                args.profile,
                args.features,
                isolated,
                args.debug,
                args.lto,
                args.strip,
                args.short
            )
        } else {
            String::new()
        };
        Self { root, replay, prefix }
    }

    pub fn receipt(&self, planned: &Planned, packages: &[CompiledPackage]) -> Option<Receipt> {
        let root = self.root.as_ref()?;
        let case = &planned.case;
        let Run::Block { exe, index } = &case.run else { return None };
        let package = packages.iter().find(|p| &p.exe == exe)?;
        let identity = carrot_sha256::hex(format!("{}\0{}\0{}", case.package, case.file, case.local).as_bytes());
        let a = &case.attrs;
        let plain = !a.should_panic
            && !a.should_fail
            && a.retries == 0
            && a.pass_env.is_empty()
            && a.only_if_env.is_empty()
            && a.only_if_command.is_empty()
            && a.skip_if_env.is_empty()
            && a.skip_if_command.is_empty()
            && !a.virtual_time
            && a.resources.is_empty()
            && a.serial.is_none()
            && a.timeout_ms.is_none()
            && a.deterministic_seed.is_none()
            && a.property_cases.is_none()
            && a.should_not_compile.is_none();
        let digest = if self.replay && plain {
            package
                .proofs
                .get(*index)
                .and_then(Option::as_ref)
                .map(|proof| carrot_sha256::hex(format!("{}\0{identity}\0{proof}", self.prefix).as_bytes()))
        } else {
            None
        };
        Some(Receipt { directory: root.join(&identity[..2]).join(&identity[2..]), digest })
    }
}

impl Receipt {
    fn content(digest: &str) -> String {
        format!("carrot-verdict 1 pass {digest}\n")
    }

    pub fn hit(&self) -> bool {
        let Some(digest) = &self.digest else { return false };
        let want = Self::content(digest);
        let matches = |p: PathBuf| {
            std::fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() == want.len() as u64)
                && std::fs::read(p).is_ok_and(|b| b == want.as_bytes())
        };
        matches(self.directory.join("current")) && matches(self.directory.join(digest))
    }

    pub fn pass(&self) {
        let Some(digest) = &self.digest else { return };
        let content = Self::content(digest);
        let write = |path: &Path| std::fs::write(path, &content).map_err(|e| e.to_string());
        if carrot_query::library::store(&self.directory.join(digest), write).is_ok() {
            let _ = carrot_query::library::store(&self.directory.join("current"), write);
        }
    }

    pub fn revoke(&self) {
        let _ = std::fs::remove_file(self.directory.join("current"));
    }
}
