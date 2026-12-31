//! Verified pass receipts. Incomplete writes, unknown schemas, missing markers and corrupt records
//! all miss. Failure records cannot be mistaken for passes; cache I/O cannot fail the test run.

use super::{Args, CompiledPackage, Planned, Run};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Fits below the daemon frame limit even when every digest is present.
pub(crate) const MAX_BATCH: usize = 256;

pub(super) struct Receipt {
    directory: PathBuf,
    // The logical test identity and proof digest are also the compact, path-free daemon request.
    proof: Option<(String, String)>,
}

pub(super) struct Policy {
    root: Option<PathBuf>,
    prefix: String,
    replay: bool,
}

impl Policy {
    pub fn new(args: &Args, failed_file: Option<&Path>) -> Self {
        let root = failed_file.and_then(Path::parent).and_then(Path::parent).map(|p| p.join("verdicts/v1"));
        // An explicit backend selection is a request to exercise that implementation. A passing
        // receipt from an automatic or other backend must not stand in for running it.
        let replay = !args.jit
            && !args.metrics
            && args.backend.is_none()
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
        let Run::Block { exe, index, .. } = &case.run else { return None };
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
        let directory = root.join(&identity[..2]).join(&identity[2..]);
        Some(Receipt { directory, proof: digest.map(|digest| (identity, digest)) })
    }
}

/// Resolve eligible receipts in bounded batches. Indices stay attached to their requests so a miss,
/// an ignored test, or a request boundary cannot accidentally authorize a different case. A missing
/// response always falls back to the same disk validator used by a standalone test run.
pub(super) fn verified_hits<'r>(
    root: Option<&Path>,
    size: usize,
    eligible: impl Iterator<Item = (usize, &'r Receipt)>,
) -> Vec<bool> {
    resolve_batches(size, eligible, |keys| crate::daemon::probe_verdicts(root?, keys))
}

fn resolve_batches<'r>(
    size: usize,
    eligible: impl Iterator<Item = (usize, &'r Receipt)>,
    mut probe: impl FnMut(&[(&str, &str)]) -> Option<Vec<bool>>,
) -> Vec<bool> {
    let mut hits = vec![false; size];
    let mut eligible = eligible.filter(|(_, receipt)| receipt.proof.is_some());
    let mut batch = Vec::with_capacity(MAX_BATCH.min(size));
    let mut available = true;
    loop {
        batch.clear();
        batch.extend((&mut eligible).take(MAX_BATCH));
        if batch.is_empty() {
            return hits;
        }
        if available {
            let keys: Vec<_> = batch
                .iter()
                .map(|(_, r)| {
                    let (id, digest) = r.proof.as_ref().expect("only proven receipts entered this batch");
                    (id.as_str(), digest.as_str())
                })
                .collect();
            if let Some(results) = probe(&keys).filter(|results| results.len() == batch.len()) {
                for ((i, _), hit) in batch.iter().zip(results) {
                    hits[*i] = hit;
                }
                continue;
            }
            // Avoid retrying an unavailable daemon for every batch of a large suite. The next run
            // (including the next watch edit) can rediscover a freshly started daemon.
            available = false;
        }
        for (i, receipt) in &batch {
            hits[*i] = receipt.hit();
        }
    }
}

/// The server and standalone runner must validate the exact same bytes. In particular, a previously
/// observed inode/timestamp/size is never itself evidence of a past pass. The two paths are derived
/// only from a compile-verified digest and the runner's sharded receipt directory.
pub(crate) struct ProofFiles {
    marker: PathBuf,
    receipt: PathBuf,
    want: String,
}

impl ProofFiles {
    pub(crate) fn new(directory: &Path, digest: &str) -> Self {
        Self { marker: directory.join("current"), receipt: directory.join(digest), want: Receipt::content(digest) }
    }

    pub(crate) fn verified(&self) -> bool {
        let matches = |path: &Path| {
            let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
            if !meta.is_file() || meta.len() != self.want.len() as u64 {
                return false;
            }
            let Ok(file) = std::fs::File::open(path) else { return false };
            // Bound the read even if another runner replaced the file after the metadata check.
            let mut observed = [0_u8; 128];
            let mut reader = file.take((self.want.len() + 1) as u64);
            let expected = self.want.as_bytes();
            if expected.len() >= observed.len() {
                return false;
            }
            reader.read_exact(&mut observed[..expected.len()]).is_ok()
                && &observed[..expected.len()] == expected
                && reader.read(&mut observed[..1]).is_ok_and(|n| n == 0)
        };
        matches(&self.marker) && matches(&self.receipt)
    }
}

impl Receipt {
    fn content(digest: &str) -> String {
        format!("carrot-verdict 1 pass {digest}\n")
    }

    pub fn hit(&self) -> bool {
        let Some((_, digest)) = &self.proof else { return false };
        ProofFiles::new(&self.directory, digest).verified()
    }

    pub fn pass(&self) {
        let Some((_, digest)) = &self.proof else { return };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_alignment_and_fail_closed_fallback_are_per_eligible_case() {
        let count = MAX_BATCH * 2 + 19;
        let receipts: Vec<_> = (0..count)
            .map(|i| Receipt {
                directory: PathBuf::from("does-not-exist"),
                // Valid cases here have no disk proof. The mock reports alternating verified hits.
                proof: (i % 7 != 2).then(|| (i.to_string(), "digest".into())),
            })
            .collect();
        let selected = || receipts.iter().enumerate().filter(|(i, _)| i % 11 != 3);
        let mut frames = vec![];
        let hits = resolve_batches(count, selected(), |rows| {
            frames.push(rows.len());
            Some(rows.iter().map(|(i, _)| i.parse::<usize>().unwrap() % 2 == 0).collect())
        });
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0], MAX_BATCH);
        for (i, hit) in hits.into_iter().enumerate() {
            assert_eq!(hit, i % 2 == 0 && i % 7 != 2 && i % 11 != 3);
        }
        // A truncated/malformed response is never zipped onto a prefix. All remaining cases use
        // only real disk receipts, and disconnection costs one failed round trip, not one per test.
        for result in [None, Some(vec![true])] {
            let mut attempts = 0;
            let hits = resolve_batches(count, selected(), |_| {
                attempts += 1;
                result.clone()
            });
            assert_eq!(attempts, 1);
            assert!(hits.into_iter().all(|hit| !hit));
        }
    }
}
