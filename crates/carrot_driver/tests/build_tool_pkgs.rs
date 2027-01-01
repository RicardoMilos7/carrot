//! Black-box CLI tests for issues #345, #346, #347, and #1783:
//! - #345: content-addressed package cache, source replacement, and offline mode
//! - #346: `carrot update`, `carrot tree`, and `carrot metadata`
//! - #347: `carrot login`, `carrot publish`, `carrot yank`, and `carrot search`
//! - #1783: doc tests reuse the package's pinned git dependency and honor `--offline`/`--locked`/`--frozen`
//! - #1794: doc-test dependency paths round trip through generated TOML manifests
//! - #1817: `carrot tree --format dot` deterministic Graphviz export

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("carrot-bt-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carrot(args: &[&str], cwd: &Path, home: &Path, extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_carrot"));
    cmd.args(args)
        .current_dir(cwd)
        .env("CARROT_HOME", home)
        .env_remove("CARROT_REGISTRY_TOKEN")
        .env_remove("CARROT_REGISTRY")
        .env_remove("CARROT_CONFIG");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.output().expect("run carrot")
}

fn git(args: &[&str], cwd: &Path) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

#[test]
fn issue_345_source_replacement_and_offline_mode() {
    let root = temp_dir("345");
    let home = root.join("home");

    // Create a git dependency repository.
    let repo = root.join("colors-repo");
    write_file(&repo.join("carrot.toml"), "[package]\nname = \"colors\"\nversion = \"1.0.0\"\n");
    write_file(&repo.join("src/lib.ct"), "fn red(): i64 { 1 }\n");
    git(&["init", "-b", "main"], &repo);
    git(&["add", "."], &repo);
    git(&["commit", "-m", "v1"], &repo);
    let url = repo.to_string_lossy().replace('\\', "/");

    // Create app depending on the git repo.
    let app = root.join("app");
    write_file(
        &app.join("carrot.toml"),
        &format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ncolors = {{ git = \"{url}\", branch = \"main\" }}\n"
        ),
    );
    write_file(&app.join("src/main.ct"), "use colors\nfn main() { let _ = colors.red() }\n");

    // Vendor dependencies so we have a vendored copy + carrot.lock.
    let vend = carrot(&["vendor"], &app, &home, &[]);
    assert!(vend.status.success(), "vendor failed: {}", String::from_utf8_lossy(&vend.stderr));

    // Delete the git cache and original repo to prove source replacement works completely offline.
    let _ = std::fs::remove_dir_all(home.join("git"));
    let _ = std::fs::remove_dir_all(&repo);

    // Configure `.carrot/config.toml` source replacement to point to `vendor`.
    write_file(
        &app.join(".carrot/config.toml"),
        &format!(
            "[source.\"{}\"]\nreplace-with = \"vendored\"\n\n[source.vendored]\ndirectory = \"vendor\"\n",
            url.replace('\\', "\\\\")
        ),
    );

    // `carrot check --locked --offline` succeeds using the vendored source replacement.
    let chk = carrot(&["check", "--locked", "--offline"], &app, &home, &[]);
    assert!(
        chk.status.success(),
        "check --locked --offline failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&chk.stdout),
        String::from_utf8_lossy(&chk.stderr)
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn issue_346_update_tree_and_metadata() {
    let root = temp_dir("346");
    let home = root.join("home");

    // Create a git dependency repository with two commits on `main`.
    let repo = root.join("greeter-repo");
    write_file(&repo.join("carrot.toml"), "[package]\nname = \"greeter\"\nversion = \"0.1.0\"\n");
    write_file(&repo.join("src/lib.ct"), "fn code(): i64 { 1 }\n");
    git(&["init", "-b", "main"], &repo);
    git(&["add", "."], &repo);
    git(&["commit", "-m", "v1"], &repo);
    let commit1 = git(&["rev-parse", "HEAD"], &repo);
    let url = repo.to_string_lossy().replace('\\', "/");

    // Create a local path dependency `util`.
    let util = root.join("util");
    write_file(&util.join("carrot.toml"), "[package]\nname = \"util\"\nversion = \"0.2.0\"\n");
    write_file(&util.join("src/lib.ct"), "fn two(): i64 { 2 }\n");

    // Create `app` depending on both `greeter` (git) and `util` (path).
    let app = root.join("app");
    write_file(
        &app.join("carrot.toml"),
        &format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[features]\ndefault = [\"fast\"]\nfast = []\n\n[dependencies]\ngreeter = {{ git = \"{url}\", branch = \"main\" }}\nutil = {{ path = \"../util\", version = \"^0.2\" }}\n"
        ),
    );
    write_file(&app.join("src/main.ct"), "fn main() {}\n");

    // Initial check creates carrot.lock pinned to commit1.
    let chk = carrot(&["check"], &app, &home, &[]);
    assert!(chk.status.success(), "initial check failed: {}", String::from_utf8_lossy(&chk.stderr));
    let lock1 = std::fs::read_to_string(app.join("carrot.lock")).unwrap();
    assert!(lock1.contains(&commit1));

    // Push a second commit to greeter-repo.
    write_file(&repo.join("carrot.toml"), "[package]\nname = \"greeter\"\nversion = \"0.1.1\"\n");
    write_file(&repo.join("src/lib.ct"), "fn code(): i64 { 2 }\n");
    git(&["add", "."], &repo);
    git(&["commit", "-m", "v2"], &repo);
    let commit2 = git(&["rev-parse", "HEAD"], &repo);

    // `carrot update --dry-run -p greeter` reports the update without modifying carrot.lock.
    let dry = carrot(&["update", "--dry-run", "-p", "greeter"], &app, &home, &[]);
    assert!(dry.status.success(), "update --dry-run failed: {}", String::from_utf8_lossy(&dry.stderr));
    let dry_out = String::from_utf8_lossy(&dry.stdout);
    assert!(dry_out.contains("Would update `greeter`"), "dry_out was: {dry_out}");
    assert!(std::fs::read_to_string(app.join("carrot.lock")).unwrap().contains(&commit1));

    // `carrot update -p greeter` updates carrot.lock to commit2.
    let upd = carrot(&["update", "-p", "greeter"], &app, &home, &[]);
    assert!(upd.status.success(), "update failed: {}", String::from_utf8_lossy(&upd.stderr));
    let upd_out = String::from_utf8_lossy(&upd.stdout);
    assert!(upd_out.contains("Updated `greeter`"), "upd_out was: {upd_out}");
    assert!(std::fs::read_to_string(app.join("carrot.lock")).unwrap().contains(&commit2));

    // Unknown package fails cleanly.
    let bad_upd = carrot(&["update", "-p", "nonexistent"], &app, &home, &[]);
    assert!(!bad_upd.status.success());

    // `carrot tree` prints app, greeter, and util.
    let tr = carrot(&["tree"], &app, &home, &[]);
    assert!(tr.status.success(), "tree failed: {}", String::from_utf8_lossy(&tr.stderr));
    let tr_out = String::from_utf8_lossy(&tr.stdout);
    assert!(tr_out.contains("app v0.1.0"), "tree: {tr_out}");
    assert!(tr_out.contains("greeter v0.1.1"), "tree: {tr_out}");
    assert!(tr_out.contains("util v0.2.0"), "tree: {tr_out}");

    // `carrot tree --depth 0` prints only the root.
    let tr0 = carrot(&["tree", "--depth", "0"], &app, &home, &[]);
    assert!(tr0.status.success());
    let tr0_out = String::from_utf8_lossy(&tr0.stdout);
    assert!(!tr0_out.contains("util"), "depth 0 should omit deps: {tr0_out}");

    // `carrot tree --invert util` shows app depends on util.
    let inv = carrot(&["tree", "--invert", "util"], &app, &home, &[]);
    assert!(inv.status.success());
    let inv_out = String::from_utf8_lossy(&inv.stdout);
    assert!(inv_out.contains("util v0.2.0") && inv_out.contains("app v0.1.0"), "invert: {inv_out}");

    // `carrot metadata` emits valid JSON with packages, targets, features, resolve.
    let md = carrot(&["metadata", "--format-version", "1"], &app, &home, &[]);
    assert!(md.status.success(), "metadata failed: {}", String::from_utf8_lossy(&md.stderr));
    let md_out = String::from_utf8_lossy(&md.stdout);
    assert!(md_out.contains("\"version\":1"), "metadata: {md_out}");
    assert!(md_out.contains("\"name\":\"app\""), "metadata: {md_out}");
    assert!(md_out.contains("\"name\":\"greeter\""), "metadata: {md_out}");
    assert!(md_out.contains("\"name\":\"util\""), "metadata: {md_out}");
    assert!(md_out.contains("\"resolve\":{"), "metadata: {md_out}");

    // `carrot metadata --no-deps` omits resolve and only includes workspace members.
    let md_no = carrot(&["metadata", "--no-deps"], &app, &home, &[]);
    assert!(md_no.status.success());
    let md_no_out = String::from_utf8_lossy(&md_no.stdout);
    assert!(md_no_out.contains("\"name\":\"app\""), "metadata --no-deps: {md_no_out}");
    assert!(!md_no_out.contains("\"version\":\"0.2.0\""), "metadata --no-deps: {md_no_out}");
    assert!(md_no_out.contains("\"resolve\":null"), "metadata --no-deps: {md_no_out}");

    // Unsupported format version fails with exit 2.
    let md_bad = carrot(&["metadata", "--format-version", "99"], &app, &home, &[]);
    assert_eq!(md_bad.status.code(), Some(2));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn issue_1817_tree_dot_export() {
    let root = temp_dir("1817");
    let home = root.join("home");

    // Diamond app -> b, c -> d, plus app's dev-dependency testkit -> helper.
    let d = root.join("d");
    write_file(&d.join("carrot.toml"), "[package]\nname = \"d\"\nversion = \"0.4.0\"\n");
    write_file(&d.join("src/lib.ct"), "fn d(): i64 { 4 }\n");
    let b = root.join("b");
    write_file(
        &b.join("carrot.toml"),
        "[package]\nname = \"b\"\nversion = \"0.2.0\"\n\n[dependencies]\nd = { path = \"../d\" }\n",
    );
    write_file(&b.join("src/lib.ct"), "fn b(): i64 { 2 }\n");
    let c = root.join("c");
    write_file(
        &c.join("carrot.toml"),
        "[package]\nname = \"c\"\nversion = \"0.3.0\"\n\n[dependencies]\nd = { path = \"../d\" }\n",
    );
    write_file(&c.join("src/lib.ct"), "fn c(): i64 { 3 }\n");
    let helper = root.join("helper");
    write_file(&helper.join("carrot.toml"), "[package]\nname = \"helper\"\nversion = \"0.5.0\"\n");
    write_file(&helper.join("src/lib.ct"), "fn helper(): i64 { 5 }\n");
    let testkit = root.join("testkit");
    write_file(
        &testkit.join("carrot.toml"),
        "[package]\nname = \"testkit\"\nversion = \"0.6.0\"\n\n[dependencies]\nhelper = { path = \"../helper\" }\n",
    );
    write_file(&testkit.join("src/lib.ct"), "fn testkit(): i64 { 6 }\n");
    let app = root.join("app");
    let manifest_bc = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                       b = { path = \"../b\" }\nc = { path = \"../c\" }\n\n\
                       [dev-dependencies]\ntestkit = { path = \"../testkit\" }\n";
    write_file(&app.join("carrot.toml"), manifest_bc);
    write_file(&app.join("src/main.ct"), "fn main() {}\n");

    let dot = carrot(&["tree", "--format", "dot"], &app, &home, &[]);
    assert!(
        dot.status.success(),
        "tree --format dot failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&dot.stdout),
        String::from_utf8_lossy(&dot.stderr)
    );
    let out = String::from_utf8(dot.stdout).unwrap();
    assert_eq!(
        out,
        "digraph dependencies {\n  \"app@0.1.0 (path .)\" [label=\"app v0.1.0\\npath .\"];\n  \
         \"b@0.2.0 (path ../b)\" [label=\"b v0.2.0\\npath ../b\"];\n  \
         \"c@0.3.0 (path ../c)\" [label=\"c v0.3.0\\npath ../c\"];\n  \
         \"d@0.4.0 (path ../d)\" [label=\"d v0.4.0\\npath ../d\"];\n  \
         \"app@0.1.0 (path .)\" -> \"b@0.2.0 (path ../b)\" [label=\"normal\"];\n  \
         \"app@0.1.0 (path .)\" -> \"c@0.3.0 (path ../c)\" [label=\"normal\"];\n  \
         \"b@0.2.0 (path ../b)\" -> \"d@0.4.0 (path ../d)\" [label=\"normal\"];\n  \
         \"c@0.3.0 (path ../c)\" -> \"d@0.4.0 (path ../d)\" [label=\"normal\"];\n}\n"
    );

    // Deterministic: a second run and a manifest with the dependencies in the opposite order agree.
    let dot_again = carrot(&["tree", "--format=dot"], &app, &home, &[]);
    assert!(dot_again.status.success());
    assert_eq!(out, String::from_utf8(dot_again.stdout).unwrap());
    write_file(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
         c = { path = \"../c\" }\nb = { path = \"../b\" }\n\n\
         [dev-dependencies]\ntestkit = { path = \"../testkit\" }\n",
    );
    let reordered = carrot(&["tree", "--format", "dot"], &app, &home, &[]);
    assert!(reordered.status.success());
    assert_eq!(out, String::from_utf8(reordered.stdout).unwrap());

    // Edge kinds: normal excludes dev edges, dev keeps only the root dev edge, all keeps both and
    // transitive normal edges of dev-dependencies.
    let normal = String::from_utf8(carrot(&["tree", "--format", "dot"], &app, &home, &[]).stdout).unwrap();
    assert!(!normal.contains("testkit"), "{normal}");
    let dev = carrot(&["tree", "--edges", "dev", "--format", "dot"], &app, &home, &[]);
    assert!(dev.status.success(), "{}", String::from_utf8_lossy(&dev.stderr));
    let dev_out = String::from_utf8(dev.stdout).unwrap();
    assert!(dev_out.contains("\"testkit@0.6.0 (path ../testkit)\""), "{dev_out}");
    assert!(dev_out.contains("[label=\"dev\", style=dashed]"), "{dev_out}");
    assert!(!dev_out.contains("label=\"normal\""), "{dev_out}");
    assert!(!dev_out.contains("helper") && !dev_out.contains("path ../b"), "{dev_out}");
    let all = carrot(&["tree", "--edges", "all", "--format", "dot"], &app, &home, &[]);
    assert!(all.status.success(), "{}", String::from_utf8_lossy(&all.stderr));
    let all_out = String::from_utf8(all.stdout).unwrap();
    assert!(all_out.contains("helper@0.5.0 (path ../helper)"), "{all_out}");
    assert!(all_out.contains("[label=\"dev\", style=dashed]"), "{all_out}");
    assert!(all_out.contains("[label=\"normal\"]"), "{all_out}");

    // `--invert d` shows what depends on d with arrows reversed; `--invert testkit --edges all`
    // preserves the dev edge kind in the reversed view.
    let invert = carrot(&["tree", "--invert", "d", "--format", "dot"], &app, &home, &[]);
    assert!(invert.status.success(), "{}", String::from_utf8_lossy(&invert.stderr));
    let invert_out = String::from_utf8(invert.stdout).unwrap();
    assert!(
        invert_out.contains("\"d@0.4.0 (path ../d)\" -> \"b@0.2.0 (path ../b)\" [label=\"normal\"];"),
        "{invert_out}"
    );
    assert!(
        invert_out.contains("\"b@0.2.0 (path ../b)\" -> \"app@0.1.0 (path .)\" [label=\"normal\"];"),
        "{invert_out}"
    );
    assert!(!invert_out.contains("testkit") && !invert_out.contains("helper"), "{invert_out}");
    let invert_dev = carrot(&["tree", "--invert", "testkit", "--edges", "all", "--format", "dot"], &app, &home, &[]);
    assert!(invert_dev.status.success(), "{}", String::from_utf8_lossy(&invert_dev.stderr));
    let invert_dev_out = String::from_utf8(invert_dev.stdout).unwrap();
    assert!(
        invert_dev_out
            .contains("\"testkit@0.6.0 (path ../testkit)\" -> \"app@0.1.0 (path .)\" [label=\"dev\", style=dashed];"),
        "{invert_dev_out}"
    );
    assert!(!invert_dev_out.contains("helper"), "{invert_dev_out}");

    // `--depth` limits the DOT view like the text tree; the text format is unchanged.
    let depth0 = carrot(&["tree", "--depth", "0", "--format", "dot"], &app, &home, &[]);
    assert!(depth0.status.success());
    let depth0_out = String::from_utf8(depth0.stdout).unwrap();
    assert!(depth0_out.contains("\"app@0.1.0 (path .)\"") && !depth0_out.contains(" -> "), "{depth0_out}");
    let depth1 = carrot(&["tree", "--depth", "1", "--format", "dot"], &app, &home, &[]);
    assert!(depth1.status.success());
    let depth1_out = String::from_utf8(depth1.stdout).unwrap();
    assert!(depth1_out.contains(" -> ") && !depth1_out.contains("path ../d"), "{depth1_out}");
    let text = carrot(&["tree", "--format", "text"], &app, &home, &[]);
    assert!(text.status.success());
    assert_eq!(
        String::from_utf8(text.stdout).unwrap(),
        String::from_utf8(carrot(&["tree"], &app, &home, &[]).stdout).unwrap()
    );

    // Validation errors are usage errors (exit 2).
    let bad_format = carrot(&["tree", "--format", "svg"], &app, &home, &[]);
    assert_eq!(bad_format.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_format.stderr).contains("invalid `--format` value `svg`"));
    let dup_dot = carrot(&["tree", "--duplicates", "--format", "dot"], &app, &home, &[]);
    assert_eq!(dup_dot.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&dup_dot.stderr).contains("cannot be combined"));

    // Duplicate names and versions get distinct stable IDs, including the same version from two sources.
    for (dir, version) in [("liba", "1.0.0"), ("libb", "2.0.0"), ("libc", "1.0.0")] {
        let pkg = root.join(dir);
        write_file(&pkg.join("carrot.toml"), &format!("[package]\nname = \"lib\"\nversion = \"{version}\"\n"));
        write_file(&pkg.join("src/lib.ct"), "fn lib(): i64 { 1 }\n");
    }
    let dups = root.join("dups");
    write_file(
        &dups.join("carrot.toml"),
        "[package]\nname = \"dups\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
         lib_a = { path = \"../liba\" }\nlib_b = { path = \"../libb\" }\nlib_c = { path = \"../libc\" }\n",
    );
    write_file(&dups.join("src/main.ct"), "fn main() {}\n");
    let dup_dot = carrot(&["tree", "--format", "dot"], &dups, &home, &[]);
    assert!(dup_dot.status.success(), "{}", String::from_utf8_lossy(&dup_dot.stderr));
    let dup_out = String::from_utf8(dup_dot.stdout).unwrap();
    for id in ["\"lib@1.0.0 (path ../liba)\"", "\"lib@2.0.0 (path ../libb)\"", "\"lib@1.0.0 (path ../libc)\""] {
        assert!(dup_out.contains(&format!("  {id} [label=")), "{dup_out}");
        assert!(dup_out.contains(&format!("\"dups@0.1.0 (path .)\" -> {id} [label=\"normal\"];")), "{dup_out}");
    }
    assert_eq!(dup_out.matches(" -> ").count(), 3, "{dup_out}");

    // Unicode path escaping and an empty package (no dependencies).
    let unicode = root.join("ünïcode-lib");
    write_file(&unicode.join("carrot.toml"), "[package]\nname = \"uni\"\nversion = \"0.1.0\"\n");
    write_file(&unicode.join("src/lib.ct"), "fn uni(): i64 { 1 }\n");
    let uniapp = root.join("uniapp");
    write_file(
        &uniapp.join("carrot.toml"),
        "[package]\nname = \"uniapp\"\nversion = \"0.1.0\"\n\n[dependencies]\nuni = { path = \"../ünïcode-lib\" }\n",
    );
    write_file(&uniapp.join("src/main.ct"), "fn main() {}\n");
    let unicode_dot = carrot(&["tree", "--format", "dot"], &uniapp, &home, &[]);
    assert!(unicode_dot.status.success(), "{}", String::from_utf8_lossy(&unicode_dot.stderr));
    let unicode_out = String::from_utf8(unicode_dot.stdout).unwrap();
    assert!(unicode_out.contains("\"uni@0.1.0 (path ../ünïcode-lib)\""), "{unicode_out}");
    #[cfg(not(windows))]
    {
        let quoted = root.join("q\"uote-lib");
        write_file(&quoted.join("carrot.toml"), "[package]\nname = \"quoted\"\nversion = \"0.1.0\"\n");
        write_file(&quoted.join("src/lib.ct"), "fn quoted(): i64 { 1 }\n");
        let quoteapp = root.join("quoteapp");
        write_file(
            &quoteapp.join("carrot.toml"),
            "[package]\nname = \"quoteapp\"\nversion = \"0.1.0\"\n\n[dependencies]\nquoted = { path = \"../q\\\"uote-lib\" }\n",
        );
        write_file(&quoteapp.join("src/main.ct"), "fn main() {}\n");
        let quote_dot = carrot(&["tree", "--format", "dot"], &quoteapp, &home, &[]);
        assert!(quote_dot.status.success(), "{}", String::from_utf8_lossy(&quote_dot.stderr));
        let quote_out = String::from_utf8(quote_dot.stdout).unwrap();
        assert!(quote_out.contains("q\\\"uote-lib"), "{quote_out}");
    }
    let empty = root.join("empty");
    write_file(&empty.join("carrot.toml"), "[package]\nname = \"empty\"\nversion = \"0.1.0\"\n");
    write_file(&empty.join("src/main.ct"), "fn main() {}\n");
    let empty_dot = carrot(&["tree", "--format", "dot"], &empty, &home, &[]);
    assert!(empty_dot.status.success(), "{}", String::from_utf8_lossy(&empty_dot.stderr));
    assert_eq!(
        String::from_utf8(empty_dot.stdout).unwrap(),
        "digraph dependencies {\n  \"empty@0.1.0 (path .)\" [label=\"empty v0.1.0\\npath .\"];\n}\n"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn issue_347_login_publish_yank_and_search() {
    let root = temp_dir("347");
    let home = root.join("home");
    let reg = root.join("registry");
    let reg_str = reg.to_string_lossy().to_string();

    let pkg = root.join("mylib");
    write_file(
        &pkg.join("carrot.toml"),
        "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\ndescription = \"A tiny test library\"\nlicense = \"MIT\"\nrepository = \"https://example.com/mylib\"\n",
    );
    write_file(&pkg.join("src/lib.ct"), "fn hello() -> i64 { 42 }\n");
    write_file(&pkg.join("README.md"), "# mylib\n");

    // `publish --dry-run` works without authentication.
    let dry = carrot(&["publish", "--dry-run"], &pkg, &home, &[]);
    assert!(dry.status.success(), "dry-run failed: {}", String::from_utf8_lossy(&dry.stderr));
    assert!(String::from_utf8_lossy(&dry.stdout).contains("Verified mylib@0.1.0"));

    // `publish` without a token fails.
    let unauth = carrot(&["publish", "--registry", &reg_str], &pkg, &home, &[]);
    assert!(!unauth.status.success());
    assert!(String::from_utf8_lossy(&unauth.stderr).contains("no registry token"));

    // `carrot login` saves token in CARROT_HOME/credentials.toml (outside the repo).
    let login = carrot(&["login", "secret-token-123"], &pkg, &home, &[]);
    assert!(login.status.success(), "login failed: {}", String::from_utf8_lossy(&login.stderr));
    assert!(home.join("credentials.toml").is_file());
    assert!(!pkg.join("credentials.toml").exists());

    // `carrot publish` succeeds using the saved token.
    let pub1 = carrot(&["publish", "--registry", &reg_str], &pkg, &home, &[]);
    assert!(pub1.status.success(), "publish failed: {}", String::from_utf8_lossy(&pub1.stderr));
    assert!(String::from_utf8_lossy(&pub1.stdout).contains("Published mylib@0.1.0"));

    // Publishing the same version again fails.
    let dup = carrot(&["publish", "--registry", &reg_str], &pkg, &home, &[]);
    assert!(!dup.status.success());
    assert!(String::from_utf8_lossy(&dup.stderr).contains("already published"));

    // `carrot search` finds the published package.
    let srch = carrot(&["search", "mylib", "--registry", &reg_str], &pkg, &home, &[]);
    assert!(srch.status.success(), "search failed: {}", String::from_utf8_lossy(&srch.stderr));
    let srch_out = String::from_utf8_lossy(&srch.stdout);
    assert!(srch_out.contains("mylib = \"0.1.0\""), "search output: {srch_out}");
    assert!(srch_out.contains("A tiny test library"), "search output: {srch_out}");

    // `carrot yank` using CARROT_REGISTRY_TOKEN (CI mode, no credentials file needed).
    let empty_home = root.join("ci-home");
    let yk = carrot(
        &["yank", "mylib@0.1.0", "--registry", &reg_str],
        &pkg,
        &empty_home,
        &[("CARROT_REGISTRY_TOKEN", "ci-secret")],
    );
    assert!(yk.status.success(), "yank failed: {}", String::from_utf8_lossy(&yk.stderr));
    assert!(String::from_utf8_lossy(&yk.stdout).contains("Yanked mylib@0.1.0"));

    // Yanked package no longer appears in search.
    let srch2 = carrot(&["search", "mylib", "--registry", &reg_str], &pkg, &home, &[]);
    assert!(srch2.status.success());
    assert!(String::from_utf8_lossy(&srch2.stdout).contains("No packages found"));

    // `carrot yank --undo` restores it.
    let unyk = carrot(
        &["yank", "mylib@0.1.0", "--undo", "--registry", &reg_str],
        &pkg,
        &empty_home,
        &[("CARROT_REGISTRY_TOKEN", "ci-secret")],
    );
    assert!(unyk.status.success(), "unyank failed: {}", String::from_utf8_lossy(&unyk.stderr));
    assert!(String::from_utf8_lossy(&unyk.stdout).contains("Unyanked mylib@0.1.0"));

    let srch3 = carrot(&["search", "mylib", "--registry", &reg_str], &pkg, &home, &[]);
    assert!(srch3.status.success());
    assert!(String::from_utf8_lossy(&srch3.stdout).contains("mylib = \"0.1.0\""));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn issue_1783_doc_tests_reuse_pinned_dependencies() {
    let root = temp_dir("1783");
    let home = root.join("home");
    let repo = root.join("colors-repo");
    write_file(&repo.join("carrot.toml"), "[package]\nname = \"colors\"\nversion = \"0.1.0\"\n");
    write_file(&repo.join("src/lib.ct"), "fn code(): i32 { 1 }\n");
    git(&["init", "-b", "main"], &repo);
    git(&["add", "."], &repo);
    git(&["commit", "-m", "v1"], &repo);
    let commit1 = git(&["rev-parse", "HEAD"], &repo);
    let url = repo.to_string_lossy().replace('\\', "/");

    let app = root.join("app");
    write_file(
        &app.join("carrot.toml"),
        &format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ncolors = {{ git = \"{url}\", branch = \"main\" }}\n"
        ),
    );
    write_file(
        &app.join("src/lib.ct"),
        "/// Uses the pinned dependency.\n///\n/// ```\n/// # use app.{pinned}\n/// assert_eq(pinned(), 1)\n/// ```\nfn pinned(): i32 {\n    colors.code()\n}\n\n/// A compile-fail example.\n///\n/// ```carrot,compile_fail\n/// let n: i32 = \"nope\"\n/// ```\nfn compile_fails() {}\n\ntest \"ordinary test uses pinned dependency\" {\n    assert_eq(colors.code(), 1)?\n}\n",
    );

    // Pin the dependency and verify both ordinary and doc tests pass on the first commit.
    let first = carrot(&["test", "."], &app, &home, &[]);
    assert!(
        first.status.success() && String::from_utf8_lossy(&first.stdout).contains("test result: 3 passed, 0 failed"),
        "initial test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    let pinned_lock = std::fs::read_to_string(app.join("carrot.lock")).unwrap();
    assert!(pinned_lock.contains(&commit1), "lock did not pin the first commit:\n{pinned_lock}");

    // Move the branch; the pinned commit must still win for ordinary tests and doc tests, without touching the
    // project's lockfile.
    write_file(&repo.join("src/lib.ct"), "fn code(): i32 { 2 }\n");
    git(&["commit", "-am", "v2"], &repo);
    let commit2 = git(&["rev-parse", "HEAD"], &repo);
    assert_ne!(commit1, commit2);
    let moved = carrot(&["test", "."], &app, &home, &[]);
    assert!(
        moved.status.success() && String::from_utf8_lossy(&moved.stdout).contains("test result: 3 passed, 0 failed"),
        "tests after moving the branch failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&moved.stdout),
        String::from_utf8_lossy(&moved.stderr)
    );
    assert_eq!(std::fs::read_to_string(app.join("carrot.lock")).unwrap(), pinned_lock);

    // With the cached checkout, `--doc --frozen` works without the repository at all and without rewriting the lock.
    let _ = std::fs::remove_dir_all(&repo);
    let frozen = carrot(&["test", ".", "--doc", "--frozen"], &app, &home, &[]);
    assert!(
        frozen.status.success() && String::from_utf8_lossy(&frozen.stdout).contains("test result: 2 passed, 0 failed"),
        "`test --doc --frozen` with a cached checkout failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&frozen.stdout),
        String::from_utf8_lossy(&frozen.stderr)
    );
    assert_eq!(std::fs::read_to_string(app.join("carrot.lock")).unwrap(), pinned_lock);

    // Without the cached checkout, `--frozen` is a setup failure, never a passing compile_fail doc test.
    let _ = std::fs::remove_dir_all(home.join("git"));
    let missing = carrot(&["test", ".", "--doc", "--frozen"], &app, &home, &[]);
    assert!(!missing.status.success(), "`test --doc --frozen` passed without the cached dependency");
    let missing_out = String::from_utf8_lossy(&missing.stdout);
    let missing_err = String::from_utf8_lossy(&missing.stderr);
    assert!(!missing_out.contains("passed"), "missing cache reported as passing tests:\n{missing_out}");
    assert!(missing_err.contains("is not in the git cache"), "missing cache error was:\n{missing_err}");
    assert!(missing_err.contains("--offline fetches nothing"), "missing cache error was:\n{missing_err}");
    assert_eq!(std::fs::read_to_string(app.join("carrot.lock")).unwrap(), pinned_lock);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn issue_1794_doc_tests_escape_dependency_paths() {
    let root = temp_dir("1794");
    let home = root.join("home");
    // Quote and backslash are legal filename characters on POSIX, not Windows separators. A common regression
    // fixture runs on every platform, including a non-ASCII path with spaces. The POSIX case also includes the
    // characters which could otherwise change the generated TOML table or start a comment.
    let names = ["ordinary", "checkout é space"];
    #[cfg(unix)]
    let names = [names[0], names[1], r#"checkout-"é, #quote\literal"#];
    for name in names {
        let app = root.join(name);
        write_file(&app.join("carrot.toml"), "[package]\nname = \"app\"\n");
        write_file(
            &app.join("src/lib.ct"),
            "/// ```carrot\n/// use app.{answer}\n/// assert_eq(answer(), 42)\n/// ```\n///\n/// ```carrot\n/// use app.{answer}\n/// assert_eq(answer() + 1, 43)\n/// ```\n///\n/// ```carrot,standalone\n/// use app.{answer}\n/// assert_eq(answer(), 42)\n/// ```\nfn answer(): i32 { 42 }\n",
        );
        // Both the compatible merged examples and the standalone program import the actual documented package.
        for profile in ["test", "release"] {
            let out = carrot(&["test", ".", "--doc", "--profile", profile], &app, &home, &[]);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && stdout.contains("test result: 3 passed, 0 failed"),
                "doc tests in {name:?} {profile} failed:\nstdout: {stdout}\nstderr: {stderr}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Resolve a real compile-time expression in each declaring package, including after a warm
/// build changes only the workspace manifest. No source embedding or runtime filesystem access.
#[test]
fn issue_2148_package_local_manifest_constants() {
    let root = temp_dir("2148");
    let home = root.join("home");
    let app = root.join("app");
    let lib = root.join("helper");
    let workspace = |version| {
        format!("[workspace]\nmembers = [\"app\", \"helper\"]\n[workspace.package]\nversion = \"{version}\"\n")
    };
    write_file(&root.join("carrot.toml"), &workspace("1.2.3"));
    write_file(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion.workspace = true\n[dependencies]\nhelper = { path = \"../helper\" }\n",
    );
    write_file(&lib.join("carrot.toml"), "[package]\nname = \"helper\"\nversion = \"4.5.6\"\n");
    write_file(
        &lib.join("src/lib.ct"),
        "use package_info\nconst RELEASE: str = package_info.version orelse \"dev\"\nfn own(): str { RELEASE }\n",
    );
    write_file(
        &app.join("src/main.ct"),
        "use package_info\nuse helper\nconst RELEASE: str = package_info.version orelse \"dev\"\nfn main() { println(RELEASE); println(helper.own()) }\n",
    );
    let standalone = "use package_info\nconst VERSION: str = package_info.version orelse \"no-version\"\nfn main() { println(VERSION) }\n";
    write_file(&app.join("examples/version.ct"), standalone);
    let run = |cwd: &Path, args: &[&str], text: &str| {
        let out = carrot(args, cwd, &home, &[]);
        assert!(out.status.success(), "{args:?} in {cwd:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n").trim(), text);
    };
    run(&app, &["run"], "1.2.3\n4.5.6");
    run(&app, &["run"], "1.2.3\n4.5.6");
    // Only the inheriting app, not the explicit-version path library, has an extra input.
    let fingerprint = root.join("target/carrot/debug/bin/app.fingerprint");
    let inputs = std::fs::read_to_string(&fingerprint).unwrap();
    let inherited: Vec<_> = inputs.lines().filter(|line| line.starts_with("inherited-version ")).collect();
    assert_eq!(inherited.len(), 1, "{inherited:?}");
    assert!(inherited[0].ends_with(" carrot.toml"), "{inherited:?}");
    write_file(&root.join("carrot.toml"), &format!("{}license = \"MIT\"\n", workspace("1.2.3")));
    run(&app, &["run"], "1.2.3\n4.5.6");
    assert_eq!(std::fs::read_to_string(fingerprint).unwrap(), inputs, "unrelated workspace fields have no effect");
    write_file(&root.join("carrot.toml"), &workspace("2.0.0"));
    run(&app, &["run"], "2.0.0\n4.5.6");
    run(&app, &["run", "--example", "version"], "2.0.0");

    let unversioned = root.join("standalone");
    write_file(&unversioned.join("carrot.toml"), "[package]\nname = \"unversioned\"\n");
    write_file(&unversioned.join("src/main.ct"), standalone);
    run(&unversioned, &["run"], "no-version");
    write_file(&app.join("script.ct"), standalone);
    run(&app, &["run", "script.ct"], "no-version");
    std::fs::remove_dir_all(&root).unwrap();
}
