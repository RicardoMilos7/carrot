//! A bounded read-through ledger of **verified** test verdicts. The ordinary runner publishes a
//! pass atomically and persists it immediately; the daemon does not execute tests, invent verdicts,
//! or resurrect an old pass after a failing run. In-memory entries share prepared paths/record
//! bytes over repeated watch and CLI requests; every hit rereads both authoritative files.

use crate::test_runner::verdicts::{MAX_BATCH, ProofFiles};
use carrot_lsp::json::Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CAPACITY: usize = 1024;

/// At most one active output directory, like the resident analysis database. Switching projects
/// drops prepared entries; restarting the service lazily restores them from the package receipts.
#[derive(Default)]
pub(super) struct Ledger {
    root: Option<PathBuf>,
    entries: BTreeMap<String, (String, ProofFiles)>,
}

fn hex(value: &Json) -> Result<&str, String> {
    value
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
        .ok_or_else(|| "expected a lowercase 64-digit verdict key".into())
}

impl Ledger {
    /// Each row is [test identity, cone/policy digest]. No client-provided filename, source text or
    /// filesystem write is accepted here. The project selects the same configured target as the CLI.
    pub(super) fn evaluate(&mut self, req: &Json) -> Result<Json, String> {
        let dir = Path::new(req.get("path").as_str().ok_or("missing verdict project")?);
        if !dir.is_absolute() || !dir.is_dir() || !dir.join("carrot.toml").is_file() {
            return Err("verdicts require an absolute package or workspace root".into());
        }
        let dir = dir.canonicalize().map_err(|_| "cannot resolve verdict project")?;
        let root = carrot_query::workspace::target_dir(&dir).join("carrot/verdicts/v1");
        let Json::Arr(rows) = req.get("entries") else { return Err("expected verdict rows".into()) };
        if rows.len() > MAX_BATCH {
            return Err("verdict batch exceeds 256".into());
        }
        let mut keys = Vec::with_capacity(rows.len());
        for row in rows {
            let Json::Arr(parts) = row else { return Err("expected verdict row".into()) };
            let [id, digest] = parts.as_slice() else { return Err("verdict row must have exactly two keys".into()) };
            keys.push((hex(id)?, hex(digest)?));
        }
        if self.root.as_ref() != Some(&root) {
            self.entries.clear();
            self.root = Some(root.clone());
        }
        let mut results = Vec::with_capacity(keys.len());
        for (id, digest) in keys {
            let verified = if let Some((held, paths)) = self.entries.get(id)
                && held == digest
            {
                paths.verified()
            } else {
                let paths = ProofFiles::new(&root.join(&id[..2]).join(&id[2..]), digest);
                let ok = paths.verified();
                if ok {
                    if self.entries.len() >= CAPACITY {
                        self.entries.clear();
                    }
                    self.entries.insert(id.into(), (digest.into(), paths));
                }
                ok
            };
            if !verified {
                self.entries.remove(id);
            }
            results.push(Json::Bool(verified));
        }
        Ok(Json::Arr(results))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn ledger_survives_restart_but_never_supersedes_modified_or_revoked_receipts() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("carrot-ledger-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("carrot.toml"), "[package]\nname = \"ledger\"\n").unwrap();
        let id = "a".repeat(64);
        let digest = "b".repeat(64);
        let root = carrot_query::workspace::target_dir(&dir).join("carrot/verdicts/v1").join(&id[..2]).join(&id[2..]);
        fs::create_dir_all(&root).unwrap();
        let content = format!("carrot-verdict 1 pass {digest}\n");
        let request = |i: &str| {
            Json::Obj(vec![
                ("path".into(), Json::Str(dir.to_str().unwrap().into())),
                ("entries".into(), Json::Arr(vec![Json::Arr(vec![Json::Str(i.into()), Json::Str(digest.clone())])])),
            ])
        };
        let req = request(&id);
        let check = |ledger: &mut Ledger, expected| {
            assert_eq!(ledger.evaluate(&req).unwrap(), Json::Arr(vec![Json::Bool(expected)]));
        };
        let mut ledger = Ledger::default();
        check(&mut ledger, false);
        fs::write(root.join(&digest), &content).unwrap();
        check(&mut ledger, false);
        fs::write(root.join("current"), &content).unwrap();
        check(&mut ledger, true);
        check(&mut Ledger::default(), true);
        assert!(ledger.evaluate(&request("../not-a-digest")).is_err());
        assert!(ledger.evaluate(&request(&"A".repeat(64))).is_err());
        fs::write(root.join(&digest), content.replace('b', "c")).unwrap(); // same length, must miss
        check(&mut ledger, false);
        fs::write(root.join(&digest), &content).unwrap();
        check(&mut ledger, true);
        fs::remove_file(root.join("current")).unwrap();
        check(&mut ledger, false);
        assert!(ledger.entries.is_empty());
        // A bad row rejects the entire frame; a valid-looking path or digest may never escape the shard.
        let batch = |rows| Json::obj().with("path", dir.to_str().unwrap()).with("entries", Json::Arr(rows));
        let Json::Arr(rows) = req.get("entries") else { unreachable!() };
        assert_eq!(ledger.evaluate(&batch(vec![])).unwrap(), Json::Arr(vec![]));
        assert!(ledger.evaluate(&batch(vec![rows[0].clone(); MAX_BATCH + 1])).is_err());
        assert!(ledger.evaluate(&batch(vec![rows[0].clone(), Json::Arr(vec![])])).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
