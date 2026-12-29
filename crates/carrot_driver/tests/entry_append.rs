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
