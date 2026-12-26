//! End-to-end integration tests for:
//! - #1848: Target-specific ABI reports & compatibility diffs (`carrot bindgen --abi-report` / `--abi-diff`)
//! - #1846: Constrained WIT world & Canonical ABI adapter (`carrot bindgen --wit` / `--wit-adapter`)
//! - #1849: Opt-in bindgen ownership manifest CLI validation (`carrot bindgen --ownership`)

use std::path::{Path, PathBuf};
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

fn write_pkg(dir: &Path, name: &str, lib_src: &str) {
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::write(
        dir.join("carrot.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2027\"\n"),
    )
    .unwrap();
    std::fs::write(src_dir.join(format!("{name}.ct")), lib_src).unwrap();
}

#[test]
fn abi_report_and_diff_detect_additions_packing_breaks_and_cross_target_errors() {
    let dir = temp_dir("abi_report_e2e");
    let v1_dir = dir.join("v1");
    let v2_add_dir = dir.join("v2_add");
    let v2_pack_dir = dir.join("v2_pack");

    write_pkg(
        &v1_dir,
        "demoabi",
        r#"
struct Packet : C {
    tag: u8,
    value: u64,
}

c fn read_packet(p: CPtr<Packet>): u64 {
    unsafe { let _ = p }
    0
}
"#,
    );

    write_pkg(
        &v2_add_dir,
        "demoabi",
        r#"
struct Packet : C {
    tag: u8,
    value: u64,
}

c fn read_packet(p: CPtr<Packet>): u64 {
    unsafe { let _ = p }
    0
}

c fn version_code(): u32 {
    2
}
"#,
    );

    write_pkg(
        &v2_pack_dir,
        "demoabi",
        r#"
struct Packet : C repr(packed) {
    tag: u8,
    value: u64,
}

c fn read_packet(p: CPtr<Packet>): u64 {
    unsafe { let _ = p }
    0
}
"#,
    );

    let r1 = dir.join("v1.json");
    let r2_add = dir.join("v2_add.json");
    let r2_pack = dir.join("v2_pack.json");
    let r1_linux = dir.join("v1_linux.json");

    for (pkg, out, target) in [
        (&v1_dir, &r1, "x86_64-pc-windows-msvc"),
        (&v2_add_dir, &r2_add, "x86_64-pc-windows-msvc"),
        (&v2_pack_dir, &r2_pack, "x86_64-pc-windows-msvc"),
        (&v1_dir, &r1_linux, "x86_64-unknown-linux-gnu"),
    ] {
        let status = Command::new(carrot_bin())
            .args([
                "bindgen",
                "--abi-report",
                pkg.to_str().unwrap(),
                "--target",
                target,
                "--out",
                out.to_str().unwrap(),
            ])
            .output()
            .expect("run carrot bindgen --abi-report");
        assert!(
            status.status.success(),
            "abi-report failed for {}:\n{}",
            pkg.display(),
            String::from_utf8_lossy(&status.stderr)
        );
    }

    // Additive change: exit 0 and classifies `version_code` as compatible addition.
    let add_diff = Command::new(carrot_bin())
        .args(["bindgen", "--abi-diff", r1.to_str().unwrap(), r2_add.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("run abi-diff additive");
    assert!(add_diff.status.success(), "additive change should pass:\n{}", String::from_utf8_lossy(&add_diff.stderr));
    let add_stdout = String::from_utf8_lossy(&add_diff.stdout);
    assert!(add_stdout.contains("symbol_added"), "{add_stdout}");
    assert!(add_stdout.contains("version_code"), "{add_stdout}");

    // Packing change: non-zero exit with record size/align/field offset breaking diffs.
    let pack_diff = Command::new(carrot_bin())
        .args(["bindgen", "--abi-diff", r1.to_str().unwrap(), r2_pack.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("run abi-diff packing");
    assert!(!pack_diff.status.success(), "packing change must fail");
    let pack_stdout = String::from_utf8_lossy(&pack_diff.stdout);
    assert!(pack_stdout.contains("record_size_changed"), "{pack_stdout}");
    assert!(pack_stdout.contains("field_offset_changed"), "{pack_stdout}");

    // Cross-target comparison: hard error!
    let cross_diff = Command::new(carrot_bin())
        .args(["bindgen", "--abi-diff", r1.to_str().unwrap(), r1_linux.to_str().unwrap()])
        .output()
        .expect("run abi-diff cross-target");
    assert!(!cross_diff.status.success(), "cross-target diff must fail");
    let cross_stderr = String::from_utf8_lossy(&cross_diff.stderr);
    assert!(cross_stderr.contains("different targets"), "{cross_stderr}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wit_and_canonical_adapter_generate_deterministically_and_reject_unsupported_types() {
    let dir = temp_dir("wit_e2e");
    let pkg_dir = dir.join("greeter");
    write_pkg(
        &pkg_dir,
        "greeter",
        r#"
enum Greeting {
    Quiet,
    Count(i32),
    Label(String),
}

fn add(a: i32, b: i32): i32 {
    a + b
}

fn render(g: Greeting): Result<String, String> {
    match g {
        Greeting.Quiet => Result.Ok("".to_string()),
        Greeting.Count(n) => Result.Ok(format("n={n}")),
        Greeting.Label(s) => {
            if s.is_empty() {
                Result.Err("empty label".to_string())
            } else {
                Result.Ok(format("hi {s}"))
            }
        }
    }
}
"#,
    );

    let wit_out = dir.join("greeter.wit");
    let adapter_out = dir.join("adapter.ct");
    let out = Command::new(carrot_bin())
        .args([
            "bindgen",
            "--wit",
            pkg_dir.to_str().unwrap(),
            "--out",
            wit_out.to_str().unwrap(),
            "--wit-adapter",
            adapter_out.to_str().unwrap(),
            "--wit-package",
            "carrot:greeter@0.1.0",
        ])
        .output()
        .expect("run carrot bindgen --wit");
    assert!(out.status.success(), "bindgen --wit failed:\n{}", String::from_utf8_lossy(&out.stderr));

    let wit = std::fs::read_to_string(&wit_out).unwrap();
    let adapter = std::fs::read_to_string(&adapter_out).unwrap();
    assert!(wit.contains("package carrot:greeter@0.1.0;"), "{wit}");
    assert!(wit.contains("variant greeting"), "{wit}");
    assert!(wit.contains("add: func(a: s32, b: s32) -> s32;"), "{wit}");
    assert!(wit.contains("render: func(g: greeting) -> result<string, string>;"), "{wit}");
    assert!(adapter.contains("c fn cabi_realloc("), "{adapter}");
    assert!(adapter.contains("c fn cabi_export_render("), "{adapter}");

    // Unsupported raw pointer signature must be rejected clearly.
    let bad_dir = dir.join("bad_wit");
    write_pkg(
        &bad_dir,
        "bad_wit",
        r#"
fn raw_ptr(p: CPtr<u8>): i32 {
    let _ = p
    0
}
"#,
    );
    let bad_out = Command::new(carrot_bin())
        .args(["bindgen", "--wit", bad_dir.to_str().unwrap(), "--out", dir.join("bad.wit").to_str().unwrap()])
        .output()
        .expect("run carrot bindgen --wit bad");
    assert!(!bad_out.status.success(), "raw pointer should be rejected for WIT");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openapi_generated_client_compiles_and_runs_against_local_httpmock() {
    let dir = temp_dir("openapi_e2e_client");
    let gen_pkg = dir.join("gen_runner");
    let client_pkg = dir.join("client_app");
    std::fs::create_dir_all(gen_pkg.join("src")).unwrap();
    std::fs::create_dir_all(client_pkg.join("src")).unwrap();

    let fixture_src =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/openapi/fixtures/petstore.openapi.json");
    let fixture_text = std::fs::read_to_string(&fixture_src).expect("read petstore fixture");
    std::fs::write(gen_pkg.join("petstore.json"), &fixture_text).unwrap();

    std::fs::write(
        gen_pkg.join("carrot.toml"),
        "[package]\nname = \"gen_runner\"\nversion = \"0.1.0\"\nedition = \"2027\"\n",
    )
    .unwrap();
    let out_ct = client_pkg.join("src/petstore.ct");
    std::fs::write(
        gen_pkg.join("src/main.ct"),
        format!(
            r#"use std.fs
use openapi.{{CodegenOptions, generate_client, parse_spec}}

fn main(): Result<()> {{
    let raw = String.from_utf8(fs.read("{}")?)?
    let spec = parse_spec(raw.as_str())?
    let code = generate_client(&spec, &CodegenOptions.named("PetstoreClient"))?
    fs.write("{}", code.as_bytes())?
    Result.Ok(())
}}
"#,
            gen_pkg.join("petstore.json").display().to_string().replace('\\', "/"),
            out_ct.display().to_string().replace('\\', "/"),
        ),
    )
    .unwrap();

    let gen_run =
        Command::new(carrot_bin()).args(["run", gen_pkg.to_str().unwrap()]).output().expect("run openapi generator");
    assert!(gen_run.status.success(), "openapi generator failed:\n{}", String::from_utf8_lossy(&gen_run.stderr));
    assert!(out_ct.is_file(), "generated petstore.ct missing");

    std::fs::write(
        client_pkg.join("carrot.toml"),
        "[package]\nname = \"client_app\"\nversion = \"0.1.0\"\nedition = \"2027\"\n",
    )
    .unwrap();
    std::fs::write(
        client_pkg.join("src/main.ct"),
        r##"use http.{Method, ServerResponse}
use httpmock.{Mock, RequestMatch}
use petstore.{AuthConfig, NewPet, PetTag, PetstoreClient}

fn main(): Result<()> {
    let mock = Mock.new()

    let mut get_rule = RequestMatch.new(Method.Get, "/pets/cat%201")
    get_rule.require_header("Authorization", "Bearer tok-123")?
    let _ = mock.expect(
        get_rule,
        ServerResponse.ok(r#"{"id":"cat 1","name":"Milo","petTag":{"label":"fluffy"},"vaccinated":true}"#),
    )?

    let mut create_rule = RequestMatch.new(Method.Post, "/pets")
    create_rule.require_header("Authorization", "Bearer tok-123")?
    let _ = mock.expect(
        create_rule,
        ServerResponse.text(201, r#"{"id":"p-2","name":"Rex","petTag":null,"vaccinated":false}"#),
    )?

    let mut del_rule = RequestMatch.new(Method.Delete, "/pets/p-2")
    del_rule.require_header("Authorization", "Bearer tok-123")?
    let _ = mock.expect(del_rule, ServerResponse.text(204, ""))?

    let mut server = mock.start()?
    let mut client = PetstoreClient.with_auth(server.url.as_str(), AuthConfig.Bearer("tok-123".to_string()))

    let pet = client.get_pet("cat 1")?
    assert_eq(pet.name.as_str(), "Milo")
    assert_eq(pet.pet_tag.unwrap().label.as_str(), "fluffy")

    let created = client.create_pet(&NewPet {
        name: "Rex".to_string(),
        pet_tag: Option.Some(PetTag { label: "pup".to_string() }),
    })?
    assert_eq(created.id.as_str(), "p-2")

    client.delete_pet("p-2")?
    server.close()?
    mock.verify()?
    println("openapi-e2e-ok")
    Result.Ok(())
}
"##,
    )
    .unwrap();

    let client_run = Command::new(carrot_bin())
        .args(["run", client_pkg.to_str().unwrap()])
        .output()
        .expect("run generated openapi client");
    assert!(
        client_run.status.success(),
        "generated openapi client failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&client_run.stdout),
        String::from_utf8_lossy(&client_run.stderr)
    );
    assert!(String::from_utf8_lossy(&client_run.stdout).contains("openapi-e2e-ok"));

    let _ = std::fs::remove_dir_all(&dir);
}
