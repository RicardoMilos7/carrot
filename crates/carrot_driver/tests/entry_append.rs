//! Framework glue shares the source scope, but not its reported file coordinates.
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn check(target: &Path, suffix: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carrot"))
        .arg("check")
        .arg(target)
        .arg("--entry-append")
        .arg(suffix)
        .arg("--offline")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn entry_uses_package_features_local_modules_and_stable_error_spans() {
    let dir = std::env::temp_dir().join(format!("carrot-generated-entry-{}", std::process::id()));
    let app = dir.join("app");
    let dep = dir.join("dep");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(dep.join("carrot.toml"), "[package]\nname=\"dep\"\nversion=\"0.1.0\"\n").unwrap();
    fs::write(app.join("carrot.toml"),"[package]\nname=\"entry\"\nversion=\"0.1.0\"\n[dependencies]\ndep={path=\"../dep\",optional=true}\n[features]\nuse_dep=[\"dep:dep\"]\n").unwrap();
    let module = dep.join("src/dep.ct");
    fs::write(&module, "fn model(): str { \"model\" }\n").unwrap();
    let entry = app.join("src/main.ct");
    let suffix = dir.join("generated.ct");
    let authored = "priv use dep.model\npriv fn start(): str { model() }\n";
    fs::write(&entry, authored).unwrap();
    fs::write(&suffix, "fn main() { println(start()) }\n").unwrap();
    let opts = ["--features", "use_dep"];
    let success = check(&entry, &suffix, &opts);
    assert!(success.status.success(), "{}", String::from_utf8_lossy(&success.stderr));
    assert!(
        !check(&entry, &suffix, &[]).status.success(),
        "optional dependency must not be enabled without its feature"
    );
    assert_eq!(fs::read_to_string(&entry).unwrap(), authored);
    for (who, bad, location) in [
        (&entry, "priv use dep.model\npriv fn start(): str { missing() }\n", "main.ct:2:24"),
        (&module, "fn model(): str { absent() }\n", "dep.ct:1:19"),
        (&suffix, "fn main() {\n    missing()\n}\n", "generated.ct:2:5"),
    ] {
        let saved = fs::read_to_string(who).unwrap();
        fs::write(who, bad).unwrap();
        let human = check(&entry, &suffix, &opts);
        assert!(!human.status.success());
        let human = String::from_utf8_lossy(&human.stderr);
        assert!(human.contains(location), "{location}: {human}");
        let json = check(&entry, &suffix, &["--features", "use_dep", "--diagnostic-format", "json"]);
        let json = String::from_utf8_lossy(&json.stdout).to_string() + &String::from_utf8_lossy(&json.stderr);
        assert!(json.contains(location.split(':').next().unwrap()) && json.contains("E0002"), "{json}");
        fs::write(who, saved).unwrap();
    }
    fs::write(&entry, "priv fn start(): str {\n").unwrap();
    let syntax = check(&entry, &suffix, &opts);
    assert!(!syntax.status.success());
    assert!(String::from_utf8_lossy(&syntax.stderr).contains("main.ct:"));
    // A project may locate an explicitly declared binary outside src/.
    fs::write(&entry, "fn main() {}\n").unwrap();
    let custom = app.join("ui/view.ct");
    fs::create_dir(app.join("ui")).unwrap();
    fs::write(&custom, authored).unwrap();
    let m = app.join("carrot.toml");
    let manifest = fs::read_to_string(&m).unwrap();
    fs::write(m, format!("{manifest}\n[[bin]]\nname=\"view\"\npath=\"ui/view.ct\"\n")).unwrap();
    let custom = check(&custom, &suffix, &opts);
    assert!(custom.status.success(), "{}", String::from_utf8_lossy(&custom.stderr));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn locked_workspace_entry_uses_pinned_git_dependency_after_branch_moves() {
    // A real local Git remote and an isolated Carrot home; no network or
    // developer cache. The lock belongs to the workspace root, not to the app.
    let tmp = std::env::temp_dir().join(format!("carrot-entry-git-{}", std::process::id()));
    let remote = tmp.join("remote");
    let workspace = tmp.join("workspace");
    let app = workspace.join("ui");
    let home = tmp.join("home");
    fs::create_dir_all(remote.join("src")).unwrap();
    fs::create_dir_all(app.join("src")).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&remote)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    fs::write(remote.join("carrot.toml"), "[package]\nname=\"trail_model\"\nversion=\"1.0.0\"\n").unwrap();
    let api = remote.join("src/trail_model.ct");
    fs::write(&api, "fn caption(): str { \"pinned\" }\n").unwrap();
    git(&["init", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-m", "original"]);
    let rev = git(&["rev-parse", "HEAD"]);
    fs::write(workspace.join("carrot.toml"), "[workspace]\nmembers=[\"ui\"]\n").unwrap();
    let url = remote.to_string_lossy().replace('\\', "/");
    fs::write(app.join("carrot.toml"), format!("[package]\nname=\"trail\"\nversion=\"1.0.0\"\n[dependencies]\ntrail_model={{git=\"{url}\",branch=\"main\"}}\n")).unwrap();
    let entry = app.join("src/main.ct");
    let glue = tmp.join("generated.ct");
    fs::write(&entry, "priv use trail_model.caption\npriv fn start(): str { caption() }\n").unwrap();
    fs::write(&glue, "fn main() { println(start()) }\n").unwrap();
    let run = |locked: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_carrot"));
        cmd.env("CARROT_HOME", &home).arg("check").arg(&entry).arg("--entry-append").arg(&glue);
        if locked {
            cmd.args(["--offline", "--locked"]);
        }
        let output = cmd.current_dir(&app).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    run(false);
    let lock = workspace.join("carrot.lock");
    let before = fs::read_to_string(&lock).unwrap();
    assert!(before.contains(&rev));
    assert!(!app.join("carrot.lock").exists());
    fs::write(&api, "fn changed(): str { \"moved\" }\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "move upstream branch"]);
    assert_ne!(git(&["rev-parse", "HEAD"]), rev);
    run(true);
    assert_eq!(fs::read_to_string(&lock).unwrap(), before);
    fs::remove_dir_all(tmp).unwrap();
}
