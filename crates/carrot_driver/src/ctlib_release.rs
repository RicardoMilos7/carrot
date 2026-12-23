//! Release-published `.ctlib` reuse for Git dependencies (issue #1898).
#![allow(dead_code)]
//!
//! Hosting-neutral manifest/asset protocol (`carrot-ctlib-release-v1`) binding published `.ctlib`,
//! `.code` metadata, and native archive artifacts strictly to a Git dependency's resolved commit SHA.
//! Mutable tags or "latest" releases are never trusted; native archives are verified by SHA-256 before
//! reuse; missing or incompatible assets fall back cleanly to ordinary source builds; and integrity
//! failures are surfaced explicitly instead of silently accepted.

use std::path::{Path, PathBuf};

use carrot_diag::Json;

pub(crate) const RELEASE_MANIFEST_VERSION: u64 = 1;

/// One published artifact file with its verified SHA-256 digest and byte size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ArtifactEntry {
    pub(crate) file: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

/// Compatibility identity that a consumer requires before reusing a release-published `.ctlib`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReleaseKey {
    pub(crate) package: String,
    pub(crate) version: String,
    pub(crate) git_commit: String,
    pub(crate) toolchain_version: String,
    pub(crate) ctlib_format_version: u32,
    pub(crate) target_triple: String,
    pub(crate) profile: String,
    pub(crate) features: Vec<String>,
    pub(crate) dependency_digest: String,
    pub(crate) link_settings_digest: String,
}

/// Published release manifest binding a [`ReleaseKey`] to its checked `.ctlib`, `.code`, and native archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReleaseManifest {
    pub(crate) schema_version: u64,
    pub(crate) key: ReleaseKey,
    pub(crate) ctlib: ArtifactEntry,
    pub(crate) code_meta: ArtifactEntry,
    pub(crate) archive: ArtifactEntry,
}

/// Outcome of checking a staged/cached release for opt-in reuse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReuseDecision {
    /// Artifacts matched every compatibility dimension and passed SHA-256 verification.
    Reused { ctlib_path: PathBuf, code_meta_path: PathBuf, archive_path: PathBuf, manifest_sha256: String },
    /// Artifacts were absent or incompatible; caller falls back cleanly to a source build.
    FallbackToSource { reason: String },
    /// An artifact failed integrity verification (tampered/corrupt); must not be silently accepted.
    IntegrityError { reason: String },
}

fn sha256_file(path: &Path) -> Result<(String, u64), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    Ok((carrot_sha256::hex(&bytes), bytes.len() as u64))
}

fn manifest_file_name(key: &ReleaseKey) -> String {
    let mut feats = key.features.clone();
    feats.sort();
    let feat_key = if feats.is_empty() { "default".to_string() } else { feats.join("+") };
    let short_commit = &key.git_commit[..key.git_commit.len().min(12)];
    format!("{}-{}-{}-{}-{}.ctlib-release.json", key.package, short_commit, key.target_triple, key.profile, feat_key)
}

/// Publishes a staged release manifest + required `.ctlib`, `.code`, and native archive into `out_dir`.
pub(crate) fn publish_staged_release(
    mut key: ReleaseKey,
    ctlib_src: &Path,
    code_meta_src: &Path,
    archive_src: &Path,
    out_dir: &Path,
) -> Result<(PathBuf, ReleaseManifest), String> {
    if key.git_commit.len() != 40 || !key.git_commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("release must bind to a 40-hex Git commit SHA, got `{}`", key.git_commit));
    }
    key.features.sort();
    key.features.dedup();
    std::fs::create_dir_all(out_dir).map_err(|e| format!("cannot create `{}`: {e}", out_dir.display()))?;

    let copy_and_hash = |src: &Path, suffix: &str| -> Result<ArtifactEntry, String> {
        let short = &key.git_commit[..12];
        let name = format!("{}-{}-{}-{}{}", key.package, short, key.target_triple, key.profile, suffix);
        let dst = out_dir.join(&name);
        std::fs::copy(src, &dst).map_err(|e| format!("cannot copy `{}`: {e}", src.display()))?;
        let (sha256, size) = sha256_file(&dst)?;
        Ok(ArtifactEntry { file: name, sha256, size })
    };

    let ctlib = copy_and_hash(ctlib_src, ".ctlib")?;
    let code_meta = copy_and_hash(code_meta_src, ".code")?;
    let archive_ext = archive_src.extension().and_then(|e| e.to_str()).unwrap_or("a");
    let archive = copy_and_hash(archive_src, &format!(".{archive_ext}"))?;

    let manifest = ReleaseManifest { schema_version: RELEASE_MANIFEST_VERSION, key, ctlib, code_meta, archive };
    let manifest_path = out_dir.join(manifest_file_name(&manifest.key));
    let json_text = format!("{}\n", manifest.to_json());
    std::fs::write(&manifest_path, json_text)
        .map_err(|e| format!("cannot write `{}`: {e}", manifest_path.display()))?;
    Ok((manifest_path, manifest))
}

impl ReleaseManifest {
    pub(crate) fn to_json(&self) -> Json {
        Json::obj([
            ("schema_version", Json::Num(self.schema_version)),
            ("package", Json::str(self.key.package.as_str())),
            ("version", Json::str(self.key.version.as_str())),
            ("git_commit", Json::str(self.key.git_commit.as_str())),
            ("toolchain_version", Json::str(self.key.toolchain_version.as_str())),
            ("ctlib_format_version", Json::Num(self.key.ctlib_format_version.into())),
            ("target_triple", Json::str(self.key.target_triple.as_str())),
            ("profile", Json::str(self.key.profile.as_str())),
            ("features", Json::Arr(self.key.features.iter().map(|f| Json::str(f.as_str())).collect())),
            ("dependency_digest", Json::str(self.key.dependency_digest.as_str())),
            ("link_settings_digest", Json::str(self.key.link_settings_digest.as_str())),
            (
                "ctlib",
                Json::obj([
                    ("file", Json::str(self.ctlib.file.as_str())),
                    ("sha256", Json::str(self.ctlib.sha256.as_str())),
                    ("size", Json::Num(self.ctlib.size)),
                ]),
            ),
            (
                "code_meta",
                Json::obj([
                    ("file", Json::str(self.code_meta.file.as_str())),
                    ("sha256", Json::str(self.code_meta.sha256.as_str())),
                    ("size", Json::Num(self.code_meta.size)),
                ]),
            ),
            (
                "archive",
                Json::obj([
                    ("file", Json::str(self.archive.file.as_str())),
                    ("sha256", Json::str(self.archive.sha256.as_str())),
                    ("size", Json::Num(self.archive.size)),
                ]),
            ),
        ])
    }
}

/// Evaluates whether a staged/cached release directory provides a compatible, integrity-verified `.ctlib`
/// bundle for `expected`. `opt_in` must be `true` to reuse prebuilt artifacts.
pub(crate) fn resolve_staged_release(
    staged_dir: &Path,
    expected: &ReleaseKey,
    manifest: Option<&ReleaseManifest>,
    opt_in: bool,
) -> ReuseDecision {
    if !opt_in {
        return ReuseDecision::FallbackToSource { reason: "prebuilt .ctlib reuse is opt-in and disabled".to_string() };
    }
    let Some(manifest) = manifest else {
        return ReuseDecision::FallbackToSource {
            reason: "no published .ctlib release manifest found for this dependency".to_string(),
        };
    };
    if manifest.schema_version != RELEASE_MANIFEST_VERSION {
        return ReuseDecision::FallbackToSource {
            reason: format!("unsupported release manifest schema version {}", manifest.schema_version),
        };
    }
    // Commit binding: never trust a moved tag or mismatched commit.
    if manifest.key.git_commit != expected.git_commit {
        return ReuseDecision::FallbackToSource {
            reason: format!(
                "commit mismatch (moved tag): manifest has `{}`, lockfile pins `{}`",
                manifest.key.git_commit, expected.git_commit
            ),
        };
    }
    let mut expected_feats = expected.features.clone();
    expected_feats.sort();
    expected_feats.dedup();
    let mut actual_feats = manifest.key.features.clone();
    actual_feats.sort();
    actual_feats.dedup();

    if manifest.key.toolchain_version != expected.toolchain_version
        || manifest.key.ctlib_format_version != expected.ctlib_format_version
        || manifest.key.target_triple != expected.target_triple
        || manifest.key.profile != expected.profile
        || actual_feats != expected_feats
        || manifest.key.dependency_digest != expected.dependency_digest
        || manifest.key.link_settings_digest != expected.link_settings_digest
    {
        return ReuseDecision::FallbackToSource {
            reason: "release artifact compatibility key mismatch (toolchain/target/profile/features/deps)".to_string(),
        };
    }

    // Verify SHA-256 integrity of all three artifacts before trusting executable code.
    let verify = |label: &str, entry: &ArtifactEntry| -> Result<PathBuf, ReuseDecision> {
        let path = staged_dir.join(&entry.file);
        if !path.is_file() {
            return Err(ReuseDecision::IntegrityError { reason: format!("missing {label} asset `{}`", entry.file) });
        }
        let (actual_hash, actual_size) = match sha256_file(&path) {
            Ok(v) => v,
            Err(e) => return Err(ReuseDecision::IntegrityError { reason: e }),
        };
        if actual_hash != entry.sha256 || actual_size != entry.size {
            return Err(ReuseDecision::IntegrityError {
                reason: format!(
                    "integrity failure for {label} `{}`: expected sha256 `{}`, got `{}`",
                    entry.file, entry.sha256, actual_hash
                ),
            });
        }
        Ok(path)
    };

    let ctlib_path = match verify("ctlib", &manifest.ctlib) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let code_meta_path = match verify("code_meta", &manifest.code_meta) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let archive_path = match verify("archive", &manifest.archive) {
        Ok(p) => p,
        Err(err) => return err,
    };

    let manifest_sha256 = carrot_sha256::hex(manifest.to_json().to_string().as_bytes());
    ReuseDecision::Reused { ctlib_path, code_meta_path, archive_path, manifest_sha256 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_key(commit: &str, target: &str, features: &[&str]) -> ReleaseKey {
        ReleaseKey {
            package: "mylib".to_string(),
            version: "1.2.0".to_string(),
            git_commit: commit.to_string(),
            toolchain_version: "0.11.0".to_string(),
            ctlib_format_version: 4,
            target_triple: target.to_string(),
            profile: "release".to_string(),
            features: features.iter().map(|s| s.to_string()).collect(),
            dependency_digest: "dep-sha".to_string(),
            link_settings_digest: "link-sha".to_string(),
        }
    }

    #[test]
    fn staged_release_tests_reuse_fallback_moved_tag_tampering_and_feature_target_matrix() {
        let dir = crate::TempDir::new().expect("tempdir");
        let src = dir.path.join("src_artifacts");
        let staged = dir.path.join("staged");
        std::fs::create_dir_all(&src).unwrap();
        let ctlib_src = src.join("mylib.ctlib");
        let code_src = src.join("mylib.code");
        let arch_src = src.join("libmylib.a");
        std::fs::write(&ctlib_src, b"CTLIB-BYTES").unwrap();
        std::fs::write(&code_src, b"CODE-META").unwrap();
        std::fs::write(&arch_src, b"NATIVE-ARCHIVE").unwrap();

        let commit_a = "0123456789abcdef0123456789abcdef01234567";
        let commit_b = "fedcba9876543210fedcba9876543210fedcba98";
        let key_linux_a = sample_key(commit_a, "x86_64-unknown-linux-gnu", &["tls"]);
        let key_win_b = sample_key(commit_a, "x86_64-pc-windows-msvc", &["tls", "simd"]);

        let (_mpath, manifest) =
            publish_staged_release(key_linux_a.clone(), &ctlib_src, &code_src, &arch_src, &staged).expect("publish");

        // 1. Opt-out falls back cleanly to source.
        assert!(matches!(
            resolve_staged_release(&staged, &key_linux_a, Some(&manifest), false),
            ReuseDecision::FallbackToSource { .. }
        ));

        // 2. Opt-in with matching commit/target/features reuses cached artifacts.
        assert!(matches!(
            resolve_staged_release(&staged, &key_linux_a, Some(&manifest), true),
            ReuseDecision::Reused { .. }
        ));

        // 3. Moved tag / different commit falls back cleanly.
        let moved = sample_key(commit_b, "x86_64-unknown-linux-gnu", &["tls"]);
        assert!(matches!(
            resolve_staged_release(&staged, &moved, Some(&manifest), true),
            ReuseDecision::FallbackToSource { reason } if reason.contains("commit mismatch")
        ));

        // 4. Different target/feature combination falls back cleanly.
        assert!(matches!(
            resolve_staged_release(&staged, &key_win_b, Some(&manifest), true),
            ReuseDecision::FallbackToSource { .. }
        ));

        // 5. Tampered native archive is rejected with hard IntegrityError (never silently accepted).
        std::fs::write(staged.join(&manifest.archive.file), b"TAMPERED-ARCHIVE").unwrap();
        assert!(matches!(
            resolve_staged_release(&staged, &key_linux_a, Some(&manifest), true),
            ReuseDecision::IntegrityError { reason } if reason.contains("integrity failure")
        ));
    }
}
