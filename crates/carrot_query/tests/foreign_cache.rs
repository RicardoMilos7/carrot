use carrot_json::json::Json;
use carrot_query::package::foreign_cache::{self, LOCK, SCHEMA};
use carrot_query::package::{Workspace, parse_manifest};
use carrot_sha256::hex;
use carrot_tir::target::Target;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const DRIVER_SOURCE: &str = "pub fn add(a: i32, b: i32): i32 { a + b }\n";
const MANIFEST: &str =
    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[foreign.crates]\none = \"1.0.0\"\ntwo = \"2.0.0\"\n";

struct Project {
    dir: PathBuf,
    index: PathBuf,
    lock: PathBuf,
    manifest: PathBuf,
}

impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("carrot-foreign-{}-{now}-{id}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let index = foreign_cache::index_path(&dir, Target::host().triple());
        let lock = dir.join(LOCK);
        let manifest = dir.join("carrot.toml");
        fs::create_dir_all(index.parent().unwrap()).unwrap();
        fs::create_dir(dir.join("src")).unwrap();
        fs::write(dir.join("src/main.ct"), "fn main(): i32 { 0 }\n").unwrap();
        fs::write(&lock, "test lock\n").unwrap();
        fs::write(&manifest, MANIFEST).unwrap();
        Self { dir, index, lock, manifest }
    }

    fn base(&self) -> &Path {
        self.index.parent().unwrap()
    }

    fn index(&self, modules: Vec<Json>) -> Json {
        Json::obj()
            .with("schema", SCHEMA)
            .with("manifest_sha256", hex(&fs::read(&self.manifest).unwrap()))
            .with("lock_sha256", hex(&fs::read(&self.lock).unwrap()))
            .with("modules", Json::Arr(modules))
    }

    fn write(&self, index: Json) {
        fs::write(&self.index, index.to_text()).unwrap();
    }

    fn load(&self, target: &str) -> foreign_cache::Snapshot {
        foreign_cache::load(&self.dir, &parse_manifest(&self.manifest).unwrap(), target)
    }

    fn verified(&self) -> foreign_cache::Snapshot {
        self.load(Target::host().triple())
    }

    fn module(&self, alias: &str, source: &[u8]) -> Json {
        let path = format!("{alias}/version1/binding.ct");
        let file = self.base().join(&path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, source).unwrap();
        Json::obj().with("alias", alias).with("file", path).with("sha256", hex(source))
    }

    fn workspace(&self) -> Workspace {
        carrot_query::package::load(&self.dir).unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn target_and_current_manifest_and_lock_are_required_even_before_loading_source() {
    let project = Project::new();
    let first = project.module("one", DRIVER_SOURCE.as_bytes());
    let second = project.module("two", DRIVER_SOURCE.as_bytes());
    project.write(project.index(vec![first.clone(), second.clone()]));
    assert_eq!(project.verified().bindings.len(), 2);
    let unsupported = project.load("wasm32-wasi");
    assert!(unsupported.bindings.is_empty());
    assert_eq!(unsupported.issues.len(), 2);
    assert_eq!(unsupported.issues[0].code, "E0316");
    assert_eq!(unsupported.issues[0].line, 5);

    fs::write(&project.manifest, format!("{MANIFEST}\n# changed\n")).unwrap();
    let stale = project.verified();
    assert!(stale.bindings.is_empty());
    assert_eq!(stale.issues.len(), 2);
    assert!(stale.issues[0].message.contains("stale"));
    project.write(project.index(vec![first.clone(), second.clone()]));
    fs::write(&project.lock, "another lock").unwrap();
    assert!(project.verified().bindings.is_empty());
    project.write(project.index(vec![first, second]));
    assert_eq!(project.verified().bindings.len(), 2);
}

#[test]
fn injected_paths_duplicates_and_corrupt_content_never_hide_a_healthy_sibling() {
    let project = Project::new();
    let one = project.module("one", DRIVER_SOURCE.as_bytes());
    let two = project.module("two", DRIVER_SOURCE.as_bytes());
    for path in [
        "/one/version1/binding.ct",
        "one//version1/binding.ct",
        "one/../two/version1/binding.ct",
        "one/./version1/binding.ct",
        "one/version1\\binding.ct",
        "one/C:/binding.ct",
        "two/version1/binding.ct",
        "one/version1./binding.ct",
    ] {
        let mut bad = one.clone();
        bad.set("file", path);
        project.write(project.index(vec![bad, two.clone()]));
        let snapshot = project.verified();
        assert_eq!(snapshot.bindings.len(), 1, "{path}");
        assert_eq!(snapshot.bindings[0].alias, "two", "{path}");
        assert_eq!(snapshot.issues[0].alias, "one", "{path}");
    }

    project.write(project.index(vec![one.clone(), one, two]));
    assert_eq!(project.verified().bindings[0].alias, "two");
    let invalid_utf8 = project.module("one", b"error \xff");
    let too_large = project.module("two", &vec![b'a'; 4 * 1024 * 1024 + 1]);
    project.write(project.index(vec![invalid_utf8, too_large]));
    assert!(project.verified().bindings.is_empty());

    let good = project.module("one", DRIVER_SOURCE.as_bytes());
    project.write(project.index(vec![good.clone()]));
    assert_eq!(project.verified().bindings.len(), 1);
    fs::write(project.base().join(good.get("file").as_str().unwrap()), "try to replace binding").unwrap();
    assert!(project.verified().bindings.is_empty());
}

#[test]
fn local_alias_conflicts_leave_user_modules_and_other_bindings_intact() {
    let project = Project::new();
    fs::create_dir_all(project.dir.join("src/one")).unwrap();
    fs::write(project.dir.join("src/one/helper.ct"), DRIVER_SOURCE).unwrap();
    let one = project.module("one", DRIVER_SOURCE.as_bytes());
    let two = project.module("two", DRIVER_SOURCE.as_bytes());
    project.write(project.index(vec![one, two]));
    let workspace = project.workspace();
    let entry = &workspace.packages[workspace.entry_package];
    assert!(entry.modules.iter().any(|m| m.path == ["one", "helper"]));
    assert!(!entry.modules.iter().any(|m| m.path == ["one"]));
    assert!(entry.modules.iter().any(|m| m.path == ["two"] && m.text.as_deref() == Some(DRIVER_SOURCE)));
    assert_eq!(workspace.foreign.issues.len(), 1);
    assert!(workspace.foreign.issues[0].message.contains("conflicts"));
}

#[test]
fn entries_for_unrequested_aliases_and_wrong_schema_do_not_become_modules() {
    let project = Project::new();
    let one = project.module("one", DRIVER_SOURCE.as_bytes());
    let undeclared = project.module("three", DRIVER_SOURCE.as_bytes());
    project.write(project.index(vec![one.clone(), undeclared]));
    assert_eq!(project.verified().bindings[0].alias, "one");
    assert_eq!(project.verified().issues[0].alias, "two");
    let mut index = project.index(vec![one]);
    index.set("schema", SCHEMA + 1);
    project.write(index);
    assert!(project.verified().bindings.is_empty());
}

#[test]
#[cfg(unix)]
fn a_symlink_is_rejected_at_every_cache_level_even_if_the_hash_matches() {
    use std::os::unix::fs::symlink;
    let project = Project::new();
    let one = project.module("one", DRIVER_SOURCE.as_bytes());
    let file = project.base().join(one.get("file").as_str().unwrap());
    project.write(project.index(vec![one]));
    let outside = project.dir.join("unverified.ct");
    fs::rename(&file, &outside).unwrap();
    symlink(&outside, &file).unwrap();
    assert!(project.verified().bindings.is_empty());
    fs::remove_file(&file).unwrap();
    fs::rename(&outside, &file).unwrap();
    assert_eq!(project.verified().bindings.len(), 1);

    let index = project.dir.join(foreign_cache::INDEX);
    fs::rename(&project.index, &index).unwrap();
    symlink(&index, &project.index).unwrap();
    assert!(project.verified().bindings.is_empty());
    fs::remove_file(&project.index).unwrap();
    fs::rename(&index, &project.index).unwrap();

    let moved = project.dir.join("moved");
    fs::rename(project.base(), &moved).unwrap();
    symlink(&moved, project.base()).unwrap();
    assert!(project.verified().bindings.is_empty());
}
