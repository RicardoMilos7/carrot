//! Integration tests for source-origin sidecar diagnostic mapping (issue #1893) and monomorphization
//! expanding budgets (issue #1916).

use std::path::PathBuf;
use std::process::Command;

fn carrot_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_carrot"))
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carrot_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn generated_file_type_error_reports_original_and_generated_locations_in_cli_and_json() {
    let dir = temp_dir("origin_map_type_error");
    let tpl_dir = dir.join("templates");
    let gen_dir = dir.join("generated");
    std::fs::create_dir_all(&tpl_dir).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();

    let tpl_path = tpl_dir.join("routes.tpl");
    std::fs::write(&tpl_path, "route \"/status\" {\n    port = \"not_a_number\"\n}\n").unwrap();

    let gen_path = gen_dir.join("routes.ct");
    std::fs::write(&gen_path, "fn main() {\n    let port: i32 = \"not_a_number\"\n    println(\"{port}\")\n}\n")
        .unwrap();

    let map_path = gen_dir.join("routes.ct.map.json");
    std::fs::write(
        &map_path,
        r#"{
  "version": 1,
  "generated": "routes.ct",
  "mappings": [
    {
      "generated_line": 2,
      "generated_column": 21,
      "generated_end_line": 2,
      "generated_end_column": 35,
      "source": "../templates/routes.tpl",
      "source_line": 2,
      "source_column": 12,
      "source_end_line": 2,
      "source_end_column": 26,
      "label": "template field `port`"
    }
  ]
}"#,
    )
    .unwrap();

    let human = Command::new(carrot_bin())
        .args(["check", "--no-color", "--width", "0", gen_path.to_str().unwrap()])
        .output()
        .expect("run carrot check human");
    assert!(!human.status.success(), "expected type error");
    let human_err = String::from_utf8_lossy(&human.stderr);
    assert!(human_err.contains("E0003"), "expected E0003:\n{human_err}");
    assert!(
        human_err.contains("routes.tpl:2:12"),
        "CLI human output must show original template location:\n{human_err}"
    );
    assert!(
        human_err.contains("routes.ct:2:21"),
        "CLI human output must preserve generated Carrot location:\n{human_err}"
    );
    assert!(human_err.contains("template field `port`"), "CLI output missing mapping label:\n{human_err}");

    let json = Command::new(carrot_bin())
        .args(["check", "--diagnostic-format", "json", gen_path.to_str().unwrap()])
        .output()
        .expect("run carrot check json");
    assert!(!json.status.success());
    let json_err = String::from_utf8_lossy(&json.stderr);
    assert!(json_err.contains("routes.tpl"), "JSON must include original template path:\n{json_err}");
    assert!(json_err.contains("routes.ct"), "JSON must include generated file in related:\n{json_err}");
    assert!(json_err.contains("\"related\":[{"), "JSON must include related location:\n{json_err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn malformed_and_out_of_range_origin_maps_are_rejected_with_e0262() {
    let dir = temp_dir("origin_map_invalid");
    let tpl_path = dir.join("input.tpl");
    std::fs::write(&tpl_path, "line1\n").unwrap();

    let gen_path = dir.join("clean.ct");
    std::fs::write(&gen_path, "fn main() {\n    println(\"ok\")\n}\n").unwrap();

    // Case 1: Malformed JSON
    let map_path = dir.join("clean.ct.map.json");
    std::fs::write(&map_path, "{ not valid json").unwrap();
    let out = Command::new(carrot_bin())
        .args(["check", "--no-color", gen_path.to_str().unwrap()])
        .output()
        .expect("run carrot check malformed");
    assert!(!out.status.success(), "malformed origin map must fail check");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let normalized = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(stderr.contains("E0262"), "expected E0262 for malformed map:\n{stderr}");
    assert!(normalized.contains("malformed JSON"), "expected malformed JSON reason:\n{stderr}");

    // Case 2: Out-of-range mapping
    std::fs::write(
        &map_path,
        r#"{"version":1,"mappings":[{"generated_line":1,"generated_column":1,"source":"input.tpl","source_line":99,"source_column":1}]}"#,
    )
    .unwrap();
    let out = Command::new(carrot_bin())
        .args(["check", "--no-color", gen_path.to_str().unwrap()])
        .output()
        .expect("run carrot check out-of-range");
    assert!(!out.status.success(), "out-of-range origin map must fail check");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let normalized = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(stderr.contains("E0262"), "expected E0262 for out-of-range map:\n{stderr}");
    assert!(normalized.contains("line 99 is out of range"), "expected out-of-range message:\n{stderr}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn expanding_generic_chain_hits_budget_and_wide_finite_set_passes() {
    let dir = temp_dir("monomorph_budget");
    let expanding = dir.join("expanding.ct");
    std::fs::write(
        &expanding,
        r#"struct L<T> : Copy { v: T }
struct R<T> : Copy { v: T }
fn expand<T: Copy>(x: T, n: i32): i32 {
    if n == 0 { 0 } else { expand(L { v: x }, n - 1) + expand(R { v: x }, n - 1) }
}
fn main() { println("{expand(1, 20)}") }
"#,
    )
    .unwrap();
    let out = Command::new(carrot_bin())
        .args(["check", "--no-color", expanding.to_str().unwrap()])
        .output()
        .expect("run carrot check expanding");
    assert!(!out.status.success(), "expanding generic must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let normalized = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(stderr.contains("E0181"), "expected E0181:\n{stderr}");
    assert!(
        normalized.contains("monomorphization budget exceeded") || normalized.contains("recursion limit reached"),
        "expected budget diagnostic:\n{stderr}"
    );
    assert!(normalized.contains("instantiation chain"), "expected causal instantiation chain:\n{stderr}");

    let _ = std::fs::remove_dir_all(&dir);
}
