use carrot_rustgen::{Instantiation, Options, Output, generate_instantiated};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output as Process};
use std::sync::atomic::{AtomicU64, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Temp {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rustgen-concrete-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Temp(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cargo_tool(dir: &Path, name: &str) -> Command {
    let mut command = Command::new(name);
    command.current_dir(dir);
    command
}

fn assert_ok(result: Process) {
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

fn fixture(dir: &Path, source: &str) -> String {
    fs::write(dir.join("fixture.rs"), source).unwrap();
    assert_ok(
        cargo_tool(dir, "rustc")
            .args(["--crate-name", "fixture", "--edition", "2024", "--crate-type=rlib", "fixture.rs"])
            .output()
            .unwrap(),
    );
    assert_ok(
        cargo_tool(dir, "rustdoc")
            .args([
                "--crate-name",
                "fixture",
                "--edition",
                "2024",
                "-Z",
                "unstable-options",
                "--output-format",
                "json",
                "fixture.rs",
            ])
            .env("RUSTC_BOOTSTRAP", "1")
            .output()
            .unwrap(),
    );
    fs::read_to_string(dir.join("doc/fixture.json")).unwrap()
}

fn generated(json: &str, specs: &[&str]) -> Result<Output, String> {
    let specs = specs.iter().map(|s| Instantiation::parse(s).unwrap()).collect::<Vec<_>>();
    generate_instantiated(
        json,
        &Options { dependency_path: ".".into(), package: "fixture".into(), toolchain: "1.100.0".into() },
        &specs,
    )
}

fn compile(dir: &Path, shim: &Output, assertion: &str) -> Process {
    fs::write(dir.join("generated.rs"), format!("{}\nfn main() {{ {assertion} }}\n", shim.shim_source)).unwrap();
    let mut rustc = cargo_tool(dir, "rustc");
    rustc.args(["--edition", "2024", "generated.rs", "--extern", "fixture=libfixture.rlib"]);
    // rustc is invoked directly, so it does not read Cargo's MSVC linker override.
    // Forward it to avoid accidentally selecting Git for Windows' link.exe.
    if cfg!(all(target_os = "windows", target_env = "msvc", target_arch = "x86_64"))
        && let Some(linker) = std::env::var_os("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER")
        && !linker.is_empty()
    {
        let mut option = std::ffi::OsString::from("linker=");
        option.push(linker);
        rustc.arg("-C").arg(option);
    }
    rustc.output().unwrap()
}

#[test]
fn rustc_checks_real_type_and_const_monomorphizations() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        #[repr(C)]
        pub struct Pair { pub x: i32, pub y: i32 }
        pub mod numbers {
            /// Add values with the selected Rust Add implementation.
            pub fn add<T: core::ops::Add<Output = T>>(a: T, b: T) -> T { a + b }
            pub fn scaled<T: Into<i32>, const N: u32>(a: T) -> i32 { a.into() * N as i32 }
        }
        pub fn identity<T>(value: T) -> T { value }
        "#,
    );
    let shim = generated(
        &json,
        &[
            "add_f64 = numbers::add::<f64>",
            "add_i32 = numbers::add::<i32>",
            "three_i16 = numbers::scaled::<i16,3>",
            "same_pair = identity::<Pair>",
        ],
    )
    .unwrap();
    assert!(shim.module.contains("fn fixture_add_i32(a: i32, b: i32): i32"));
    assert!(shim.module.contains("/// Add values with the selected Rust Add implementation."));
    assert!(shim.origins.iter().any(|(symbol, _)| symbol == "fixture_add_i32"));
    assert_ok(compile(
        &temp.0,
        &shim,
        r#"
        assert_eq!(fixture_add_i32(20, 22), 42);
        assert_eq!(fixture_add_f64(0.5, 1.25), 1.75);
        assert_eq!(fixture_three_i16(14), 42);
        let mut original = ::fixture::Pair { x: 19, y: 23 };
        let mut result = ::core::mem::MaybeUninit::<::fixture::Pair>::uninit();
        fixture_same_pair(&mut original, result.as_mut_ptr());
        let result = unsafe { result.assume_init() };
        assert_eq!(result.x + result.y, 42);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());

    assert!(generated(&json, &["wrong = numbers::scaled::<i16>"]).err().unwrap().contains("expected 2"));
    assert!(generated(&json, &["unknown = private::<i32>"]).err().unwrap().contains("no public Rust function"));
    let incompatible = generated(&json, &["add_bool = numbers::add::<bool>"]).unwrap();
    let rustc = compile(&temp.0, &incompatible, "");
    assert!(!rustc.status.success());
    assert!(String::from_utf8_lossy(&rustc.stderr).contains("cannot add `bool` to `bool`"));
}

#[test]
fn explicit_inherent_method_generics_preserve_owner_types_bounds_and_checked_only_outputs() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct Label { text: String }
        impl Label {
            /// Create a label from the selected type.
            pub fn new<T: Into<String>>(value: T) -> Self { Self { text: value.into() } }
            /// Append a value formatted by Rust.
            pub fn append<T: ToString + 'static>(&mut self, value: T) { self.text.push_str(&value.to_string()) }
            pub fn length<const N: usize>(&self) -> usize { self.text.len() + N }
            pub fn one<T>(value: T) -> Vec<T> { vec![value] }
            pub fn static_borrow<'a, T: 'static>(&'a self, _: T) where 'a: 'static {}
            pub fn explicit_static<T>(&'static self, _: T) {}
            fn secret<T>(value: T) -> T { value }
        }
        pub struct Generic<T> { value: T }
        impl<T> Generic<T> {
            pub fn new(value: T) -> Self { Self { value } }
            pub fn replace<U: Into<T>>(&mut self, value: U) { self.value = value.into() }
            pub fn read(self) -> T { self.value }
        }
    "#,
    );
    let out = generated(
        &json,
        &[
            "text_new = Label::new::<String>",
            "number_append = Label::append::<i32>",
            "length_plus = Label::length::<3>",
            "one_int = Label::one::<i32>",
            "type IntBox = Generic::<i32> {new, read}",
            "replace_i16 = IntBox::replace::<i16>",
        ],
    )
    .unwrap();
    assert!(out.module.contains("fn text_new(value: str): LabelOwned"));
    assert!(out.module.contains("fn number_append(&mut self, value: i32)"));
    assert!(out.module.contains("fn one_int(value: i32): List<i32>"));
    assert!(out.origins.iter().any(|(s, _)| s == "Label.text_new"));
    assert!(out.origins.iter().any(|(s, _)| s == "LabelOwned.number_append"));
    assert_ok(compile(
        &temp.0,
        &out,
        r#"
        let text = b"good";
        let h = fixture_label_text_new(text.as_ptr(), text.len());
        fixture_label_number_append(h, 123);
        assert_eq!(fixture_label_length_plus(h), 10);
        fixture_label_free(h);
        let b = fixture_int_box_new(1);
        fixture_int_box_replace_i16(b, 42);
        assert_eq!(fixture_int_box_read(b), 42);
        let seq = unsafe { fixture_typed_label_one_int(42) };
        let item = unsafe { fixture_rv_child(seq, 0) };
        assert_eq!(unsafe { fixture_rv_bits(item) }, 42);
        unsafe { fixture_rv_free(seq) };
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
    assert!(generated(&json, &["secret = Label::secret::<i32>"]).err().unwrap().contains("no single public"));
    for requested in ["bad = Label::static_borrow::<i32>", "bad = Label::explicit_static::<i32>"] {
        let error = generated(&json, &[requested]).err().unwrap();
        assert!(error.contains("requiring static storage"), "{error}");
    }
    assert!(generated(&json, &["wrong = Label::length::<i32>"]).err().unwrap().contains("const argument"));
    assert!(
        generated(&json, &["one = Label::one::<i32>", "one = Label::one::<i64>"]).err().unwrap().contains("conflicts")
    );
    let bad = generated(&json, &["wrong = Label::new::<i32>"]).unwrap();
    assert!(!compile(&temp.0, &bad, "").status.success(), "Rust must check its own Into<String> bound");
}

#[test]
fn selects_a_generic_handle_and_only_its_requested_methods() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        /// Stores an owned value.
        pub struct Holder<T> { value: T }
        impl<T: Copy> Holder<T> {
            pub fn new(value: T) -> Self { Self { value } }
            pub fn get(&self) -> T { self.value }
            pub fn retain_else(self, use_current: bool, other: Holder<T>) -> Holder<T> {
                if use_current { self } else { other }
            }
        }
        impl Holder<i32> {
            pub fn positive(&self) -> bool { self.value > 0 }
        }
        impl Holder<u32> {
            pub fn even(&self) -> bool { self.value % 2 == 0 }
        }
        pub fn seed() -> Holder<i32> { Holder::new(8) }
        pub struct Borrowed<'a> { pub bytes: &'a [u8] }
        pub fn borrow(bytes: &[u8]) -> Borrowed<'_> { Borrowed { bytes } }
        "#,
    );
    let shim = generated(
        &json,
        &[
            "type IntHolder = Holder::<i32> { new, get, retain_else, positive }",
            "type UnsignedHolder = Holder::<u32> { new, get, even }",
        ],
    )
    .unwrap();
    assert!(shim.module.contains("struct IntHolder: C"));
    assert!(shim.module.contains("fn fixture_int_holder_new(value: i32): CPtr<IntHolder>"));
    assert!(shim.module.contains("fn fixture_unsigned_holder_get(this: CPtr<UnsignedHolder>): u32"));
    assert!(shim.module.contains("fn fixture_seed(): CPtr<IntHolder>"));
    assert!(!shim.module.contains("fixture_unsigned_holder_positive"));
    assert!(!shim.module.contains("fn fixture_borrow"));
    assert!(shim.notes.iter().any(|note| note.contains("lifetime would escape")));
    assert_ok(compile(
        &temp.0,
        &shim,
        r#"
        let first = fixture_int_holder_new(30);
        let second = fixture_seed();
        let retained = fixture_int_holder_retain_else(first, 0, second);
        assert_eq!(fixture_int_holder_get(retained), 8);
        assert_eq!(fixture_int_holder_positive(retained), 1);
        fixture_int_holder_free(retained);
        let unsigned = fixture_unsigned_holder_new(42);
        assert_eq!(fixture_unsigned_holder_get(unsigned), 42);
        assert_eq!(fixture_unsigned_holder_even(unsigned), 1);
        fixture_unsigned_holder_free(unsigned);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
    assert!(generated(&json, &["type Wrong = Holder::<u32> { positive }"]).err().unwrap().contains("no single"));
}

#[test]
#[ignore = "run with the real Axum 0.8.6 package cached locally"]
fn real_axum_router_is_an_owned_direct_handle() {
    let temp = Temp::new();
    let facade = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/foreign-social/axum/facade/Cargo.toml")
        .canonicalize()
        .unwrap();
    let target = temp.0.join("target");
    assert_ok(
        cargo_tool(&temp.0, "cargo")
            .args(["doc", "--offline", "--locked", "--no-deps", "--lib", "--package", "axum@0.8.6", "--manifest-path"])
            .arg(&facade)
            .arg("--target-dir")
            .arg(&target)
            .env("RUSTC_BOOTSTRAP", "1")
            .env("RUSTDOCFLAGS", "-Z unstable-options --output-format json")
            .output()
            .unwrap(),
    );
    let json = fs::read_to_string(target.join("doc/axum.json")).unwrap();
    let shim = generated(&json, &["type AppRouter = Router::<()> { new, has_routes }"]).unwrap();
    assert!(shim.module.contains("fn axum_app_router_new(): CPtr<AppRouter>"));
    assert!(shim.module.contains("fn axum_app_router_has_routes(this: CPtr<AppRouter>): u8"));
    fs::create_dir(temp.0.join("src")).unwrap();
    fs::copy(&facade, temp.0.join("Cargo.toml")).unwrap();
    fs::copy(facade.with_file_name("Cargo.lock"), temp.0.join("Cargo.lock")).unwrap();
    fs::write(
        temp.0.join("src/main.rs"),
        format!("{}\nfn main() {{ let app = axum_app_router_new(); assert_eq!(axum_app_router_has_routes(app), 0); axum_app_router_free(app); }}\n", shim.shim_source),
    ).unwrap();
    assert_ok(
        cargo_tool(&temp.0, "cargo")
            .args(["run", "--offline", "--locked", "--target-dir"])
            .arg(&target)
            .output()
            .unwrap(),
    );
}

#[test]
fn rust_async_handles_poll_wake_cancel_and_report_failure_explicitly() {
    use carrot_rustgen::{AsyncBinding, generate_registry};

    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        use std::{future::poll_fn, sync::{Mutex, atomic::{AtomicBool, Ordering}}, task::{Poll, Waker}};
        static READY: AtomicBool = AtomicBool::new(false);
        static CANCELED: AtomicBool = AtomicBool::new(false);
        static SAVED: Mutex<Option<Waker>> = Mutex::new(None);
        struct PendingResource;
        impl Drop for PendingResource {
            fn drop(&mut self) { CANCELED.store(true, Ordering::Release); }
        }
        /// Wait until the test signal wakes this Rust future.
        pub async fn wait<T: Send>(value: T) -> T {
            poll_fn(|cx| {
                if READY.load(Ordering::Acquire) {
                    Poll::Ready(())
                } else {
                    *SAVED.lock().unwrap() = Some(cx.waker().clone());
                    Poll::Pending
                }
            }).await;
            value
        }
        pub fn wake() {
            READY.store(true, Ordering::Release);
            SAVED.lock().unwrap().take().unwrap().wake();
        }
        pub async fn forever() {
            let resource = PendingResource;
            std::future::pending::<()>().await;
            drop(resource);
        }
        pub fn released() -> bool { CANCELED.load(Ordering::Acquire) }
        pub async fn optional(ok: bool) -> Option<i32> { ok.then_some(42) }
        pub async fn fallible(value: String) -> Result<u64, &'static str> {
            if value.is_empty() { Err("empty café\0") } else { Ok(value.len() as u64) }
        }
        pub async fn doomed() -> i32 { panic!("fixture panic") }
        pub async fn borrowed(value: &i32) -> i32 { *value }
        "#,
    );
    let parse = |text| AsyncBinding::parse(text).unwrap();
    let options = Options { dependency_path: ".".into(), package: "fixture".into(), toolchain: "1.100.0".into() };
    let shim = generate_registry(
        &json,
        &options,
        &[],
        &[
            parse("count = wait::<u64>"),
            parse("cancellation = forever"),
            parse("maybe = optional"),
            parse("checked = fallible"),
            parse("panic_case = doomed"),
        ],
    )
    .unwrap();
    assert!(shim.module.contains("fn fixture_count_start(value: u64): CPtr<fixture_count_future>"));
    assert!(shim.module.contains("fn fixture_count_poll(state: CPtr<fixture_count_future>, result: CPtr<u64>): i32"));
    assert!(shim.module.contains("/// Wait until") || shim.module.contains("Wait until the test signal"));
    assert!(shim.origins.iter().any(|(symbol, _)| symbol == "fixture_count_start"));
    assert_ok(compile(
        &temp.0,
        &shim,
        r#"
        let task = fixture_count_start(42);
        assert_eq!(fixture_count_is_ready(task), 1);
        let mut result = 5;
        assert_eq!(fixture_count_poll(task, &mut result), 0);
        assert_eq!(result, 5);
        assert_eq!(fixture_count_is_ready(task), 0);
        assert_eq!(fixture_count_poll(task, &mut result), 0);
        fixture_wake();
        assert_eq!(fixture_count_is_ready(task), 1);
        assert_eq!(fixture_count_poll(task, ::core::ptr::null_mut()), -2);
        assert_eq!(fixture_count_poll(task, &mut result), 1);
        assert_eq!(result, 42);
        assert_eq!(fixture_count_poll(task, &mut result), -2);
        assert_eq!(fixture_count_free(task), 1);

        let pending = fixture_cancellation_start();
        assert_eq!(fixture_cancellation_poll(pending), 0);
        assert_eq!(fixture_released(), 0);
        assert_eq!(fixture_cancellation_free(pending), 1);
        assert_eq!(fixture_released(), 1);

        let maybe = fixture_maybe_start(0);
        let mut optional = 7;
        assert_eq!(fixture_maybe_poll(maybe, &mut optional), 2);
        assert_eq!(optional, 7);
        assert_eq!(fixture_maybe_free(maybe), 1);

        let checked = fixture_checked_start(::core::ptr::null(), 0);
        let mut message = ::core::ptr::null_mut();
        assert_eq!(fixture_checked_poll(checked, &mut result, &mut message), -3);
        assert_eq!(unsafe { ::std::ffi::CStr::from_ptr(message) }.to_str().unwrap(), "empty café�");
        fixture_string_free(message);
        assert_eq!(fixture_checked_free(checked), 1);
        let checked = fixture_checked_start("café".as_ptr(), "café".len());
        assert_eq!(fixture_checked_poll(checked, &mut result, ::core::ptr::null_mut()), 1);
        assert_eq!(result, 5);
        assert_eq!(fixture_checked_free(checked), 1);

        let panicked = fixture_panic_case_start();
        assert_eq!(fixture_panic_case_poll(panicked, &mut optional), -1);
        assert_eq!(fixture_panic_case_free(panicked), 1);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
    assert!(
        generate_registry(&json, &options, &[], &[parse("bad = borrowed")]).err().unwrap().contains("owned values")
    );
}

#[test]
#[ignore = "requires the real pinned Tokio 1.48.0 package cached locally"]
fn tokio_timer_runs_on_the_explicit_application_owned_runtime() {
    use carrot_rustgen::{AsyncBinding, AsyncRuntime, generate_registry_with_runtime};
    let temp = Temp::new();
    fs::create_dir(temp.0.join("src")).unwrap();
    fs::write(
        temp.0.join("Cargo.toml"),
        r#"
[package]
name = "fixture"
version = "0.1.0"
edition = "2024"
[dependencies]
tokio = { version = "=1.48.0", default-features = false, features = ["rt", "time"] }
"#,
    )
    .unwrap();
    fs::write(
        temp.0.join("src/lib.rs"),
        r#"
static DROPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub struct Token;
impl Drop for Token {
    fn drop(&mut self) { DROPPED.fetch_add(1, std::sync::atomic::Ordering::AcqRel); }
}
pub fn token() -> Token { Token }
pub fn dropped() -> usize { DROPPED.load(std::sync::atomic::Ordering::Acquire) }
pub async fn take(token: Token) { drop(token); }
pub async fn delay(value: u64) -> u64 {
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    value
}
"#,
    )
    .unwrap();
    let target = temp.0.join("target");
    assert_ok(
        cargo_tool(&temp.0, "cargo")
            .args(["doc", "--offline", "--no-deps", "--lib", "--target-dir"])
            .arg(&target)
            .env("RUSTC_BOOTSTRAP", "1")
            .env("RUSTDOCFLAGS", "-Z unstable-options --output-format json")
            .output()
            .unwrap(),
    );
    let json = fs::read_to_string(target.join("doc/fixture.json")).unwrap();
    let shim = generate_registry_with_runtime(
        &json,
        &Options { dependency_path: ".".into(), package: "fixture".into(), toolchain: "1.100.0".into() },
        &[],
        &[AsyncBinding::parse("delay = delay").unwrap(), AsyncBinding::parse("take = take").unwrap()],
        AsyncRuntime::Tokio,
    )
    .unwrap();
    fs::write(
        temp.0.join("src/main.rs"),
        format!(
            "{}\n{}",
            shim.shim_source,
            r#"
fn main() {
    assert!(fixture_delay_start(42).is_null());
    let token = fixture_token();
    assert!(fixture_take_start(token).is_null());
    assert_eq!(fixture_dropped(), 1);
    let owner = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let task = {
        let _owned_runtime_context = owner.enter();
        fixture_delay_start(42)
    };
    assert!(!task.is_null());
    let mut value = 0;
    assert_eq!(fixture_delay_poll(task, &mut value), 0);
    assert_eq!(fixture_delay_is_ready(task), 0);
    owner.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(20)).await; });
    assert_eq!(fixture_delay_is_ready(task), 1);
    assert_eq!(fixture_delay_poll(task, &mut value), 1);
    assert_eq!(value, 42);
    assert_eq!(fixture_delay_free(task), 1);
}
"#
        ),
    )
    .unwrap();
    assert_ok(
        cargo_tool(&temp.0, "cargo")
            .args(["run", "--offline", "--locked", "--target-dir"])
            .arg(&target)
            .output()
            .unwrap(),
    );
}

#[test]
fn same_named_types_retain_their_own_rust_identity_and_methods() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub mod left { pub mod search { pub struct Search; impl Search { pub fn score() -> u8 { 1 } } } }
        pub mod right { pub mod search { pub struct Search; impl Search { pub fn score() -> u8 { 2 } } } }
        pub struct LeftSearchSearch;
        pub fn forward(x: left::search::Search) -> right::search::Search {
            let _ = x; right::search::Search
        }
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("struct LeftSearchSearch: C"));
    assert!(output.module.contains("struct LeftSearchSearch2: C"));
    assert!(output.module.contains("struct RightSearchSearch: C"));
    assert!(output.module.contains("fn fixture_forward(x: CPtr<LeftSearchSearch2>): CPtr<RightSearchSearch>"));
    assert_ok(compile(
        &temp.0,
        &output,
        r#"
        assert_eq!(fixture_left_search_search2_score(), 1);
        assert_eq!(fixture_right_search_search_score(), 2);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn computed_constant_getters_read_the_rust_value() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        const fn calculate(n: i32) -> i32 { n * 2 + 1 }
        pub mod numbers {
            /// Value calculated by the Rust compiler.
            pub const ANSWER: i32 = super::calculate(20);
        }
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("fn fixture_get_numbers_answer(): i32"));
    assert!(output.origins.iter().any(|(symbol, _)| symbol == "fixture_get_numbers_answer"));
    assert!(!output.shim_source.contains("calculate(20)"));
    assert_ok(compile(&temp.0, &output, "assert_eq!(fixture_get_numbers_answer(), 41);"));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn monomorphic_collection_aliases_have_owning_handles_but_unsized_or_borrowed_aliases_do_not() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub type ColorScheme = std::collections::BTreeMap<String, u8>;
        pub type View<'a> = std::collections::BTreeMap<String, &'a u8>;
        pub type Bytes = [u8];
        pub fn colors() -> ColorScheme { [("red".into(), 17)].into() }
        pub fn red(colors: &ColorScheme) -> u8 { colors["red"] }
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("struct ColorScheme: C"));
    assert!(!output.module.contains("struct View: C"));
    assert!(!output.module.contains("struct Bytes: C"));
    assert_ok(compile(
        &temp.0,
        &output,
        "let c = fixture_colors(); assert_eq!(fixture_red(c), 17); fixture_color_scheme_free(c);",
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn infer_concrete_handles_from_signatures_without_guessing_conditional_methods() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct Value(pub i32);
        pub struct Boxed<T>(T);
        impl<T> Boxed<T> { pub fn consume(self) -> T { self.0 } }
        impl<T: Copy> Boxed<T> { pub fn duplicate(&self) -> T { self.0 } }
        pub fn seed() -> Boxed<Value> { Boxed(Value(42)) }
        pub fn number(value: Value) -> i32 { value.0 }
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("struct BoxedValue: C"));
    assert!(output.module.contains("fn fixture_seed(): CPtr<BoxedValue>"));
    assert!(!output.module.contains("fn fixture_boxed_value_duplicate"));
    assert_ok(compile(
        &temp.0,
        &output,
        "let b = fixture_seed(); assert_eq!(fixture_number(fixture_boxed_value_consume(b)), 42);",
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn variant_tags_static_ownership_trait_default_and_disambiguation() {
    let temp = Temp::new();
    let json = fixture(&temp.0, include_str!("../../../tests/rust/puzzle_api/src/lib.rs"));
    let shim = generated(&json, &[]).unwrap();
    // The projected enum tags have nothing to do with the Rust discriminants (13, 27).
    for expected in include_str!("../../../tests/rust/expected/puzzle_traits.txt").lines() {
        assert!(shim.module.lines().any(|s| s.trim() == expected), "missing {expected}\n{}", shim.module);
    }
    let actual_impl_line = include_str!("../../../tests/rust/puzzle_api/src/lib.rs")
        .lines()
        .position(|line| line.trim() == "fn faces(&self) -> u32 {")
        .unwrap()
        + 1;
    assert!(
        shim.origins.iter().any(|(n, loc)| n == "fixture_cube_puzzle_faces" && loc.line as usize == actual_impl_line)
    );
    for name in ["retain_forever", "retain_nested"] {
        assert!(
            shim.notes.iter().any(|line| line.contains(name) && line.contains("static storage")),
            "{:?}",
            shim.notes
        );
    }
    assert!(shim.module.contains("/// Use the three-layer test puzzle."));
    assert!(shim.origins.iter().any(|(n, _)| n == "PUZZLE_REGISTRY_THREE"));
    assert!(!shim.module.contains("fn fixture_retain_forever"));
    assert!(!shim.module.contains("fn fixture_retain_nested"));
    assert!(!shim.module.contains("fn fixture_cube_static_finish"));
    assert!(!shim.module.contains("fn fixture_cube_static_increment"));
    assert!(!shim.module.contains("fn fixture_cube_static_free"));
    assert!(!shim.shim_source.contains("size_of::<::fixture::PuzzleRegistry>"));
    assert_ok(compile(
        &temp.0,
        &shim,
        r#"
        assert_eq!(fixture_puzzle_registry_clone(1),1);
        assert!(fixture_puzzle_registry_eq(0,0)!=0);
        let mut checked = 1u64;
        assert_eq!(unsafe { fixture_typed_puzzle_registry_number(checked) },3);
        assert_eq!(unsafe { fixture_typed_puzzle_registry_switch(&mut checked) },2);
        assert_eq!(checked,0);
        let mut changing = 1u32;
        assert_eq!(fixture_puzzle_registry_switch(&mut changing),2);
        assert_eq!(changing,0);
        let shared = fixture_puzzle_registry_scrambler(1);
        assert!(std::ptr::eq(shared,fixture_puzzle_registry_scrambler(1)));
        assert_eq!(fixture_cube_static_puzzle_faces(shared),3);
        assert_eq!(fixture_cube_static_other_faces(shared),103);
        assert_eq!(fixture_cube_static_doubled(shared),6);
        assert_eq!(fixture_cube_finish(fixture_cube_neg(fixture_cube_new(1))),u32::MAX);
        let clone = fixture_cube_static_clone(shared);
        // Clone on the static borrow yields a separately owned handle, not the underlying static.
        assert_eq!(fixture_cube_finish(clone),3);
        let cube=fixture_cube_new(40);
        fixture_cube_increment(cube,2);
        assert_eq!(fixture_cube_finish(cube),42);
        assert_eq!(fixture_piece_value(fixture_piece_empty()),0);
        assert_eq!(fixture_piece_value(fixture_piece_cube(fixture_cube_new(12))),12);
        assert_eq!(fixture_piece_value(fixture_piece_pair(16,26)),42);
        if std::env::args().nth(1).is_some(){fixture_puzzle_registry_scrambler(27);}
    "#,
    ));
    let binary = temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX));
    assert_ok(Command::new(&binary).output().unwrap());
    // An unknown foreign tag must fail closed instead of constructing an invalid Rust enum.
    let bad = Command::new(&binary).arg("bad-tag").current_dir(&temp.0).output().unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("not a `PuzzleRegistry` value"));
}

#[test]
fn dynamic_arguments_use_only_concrete_implementors_of_the_exact_trait() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub trait Counter { fn next(&mut self) -> i32; }
        pub mod other { pub trait Counter {} }
        pub struct Tick(i32);
        pub struct Tock;
        pub struct Wrong;
        impl Counter for Tick { fn next(&mut self) -> i32 { self.0+=1; self.0 } }
        impl Counter for Tock { fn next(&mut self) -> i32 { 99 } }
        impl other::Counter for Wrong {}
        pub fn tick() -> Tick { Tick(5) }
        pub fn step(c: &mut dyn Counter) -> i32 { c.next() }
        pub struct Runner;
        static RUNNER: Runner = Runner;
        pub fn runner() -> &'static Runner { &RUNNER }
        impl Runner { pub fn step(&self, c: &mut dyn Counter) -> i32 { c.next() } }
        pub fn retain(_c: &'static mut dyn Counter) {}
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("fn fixture_step_with_tick(c: CPtr<Tick>): i32"));
    assert!(output.module.contains("fn fixture_step_with_tock(c: CPtr<Tock>): i32"));
    assert!(!output.module.contains("fn fixture_step_with_wrong"));
    assert!(!output.module.contains("fn fixture_retain_with_tick"));
    assert!(
        output
            .module
            .contains("fn fixture_runner_static_step_with_tick(this: CPtr<RunnerStaticRef>, c: CPtr<Tick>): i32")
    );
    assert_ok(compile(
        &temp.0,
        &output,
        "let r=fixture_tick(); assert_eq!(fixture_step_with_tick(r),6); assert_eq!(fixture_step_with_tick(r),7); fixture_tick_free(r);",
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn infer_from_associated_type_in_inherited_methods_and_move_out_record_fields() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct Batch<T> { pub element:T, pub description:String }
        pub struct Token(pub i32);
        pub trait Puzzle { type State; fn make(&self) -> Self::State;
          fn batch(&self) -> Batch<Self::State> { Batch{element:self.make(),description:"two".into()} }
        }
        pub struct Source;
        impl Puzzle for Source { type State=Token; fn make(&self)->Token{Token(42)} }
        pub fn source()->Source { Source }
        pub fn count(t: Token)->i32 { t.0 }
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("struct BatchToken: C"));
    assert!(output.module.contains("fn fixture_source_batch(this: CPtr<Source>): CPtr<BatchToken>"));
    assert_ok(compile(
        &temp.0,
        &output,
        r#"
       let s=fixture_source(); let b=fixture_source_batch(s);
       assert_eq!(fixture_count(fixture_batch_token_into_element(b)),42);
       let b=fixture_batch_token_from_fields(fixture_source_make(s),b"hello".as_ptr(),5);
       let p=fixture_batch_token_into_description(b);
       assert_eq!(unsafe{::std::ffi::CStr::from_ptr(p)}.to_bytes(),b"hello");
       fixture_string_free(p); fixture_source_free(s);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn checked_records_are_field_directed_and_do_not_admit_pointer_or_private_construction() {
    let temp = Temp::new();
    let json = fixture(&temp.0, include_str!("../../../tests/rust/checked_records/lib.rs"));
    let out = generated(&json, &[]).unwrap();
    assert!(out.module.contains("struct FrameValue : Copy, Clone"));
    assert!(out.module.contains("/// One frame of puzzle data.\nstruct FrameValue"));
    assert!(out.module.contains("/// The current playback direction.\n    mode: ModeValue,"));
    assert!(out.origins.iter().any(|(name, loc)| name == "FrameValue.mode" && loc.line > 0));
    assert!(!out.module.contains("struct IncompleteValue"));
    assert!(!out.module.contains("struct PointerValue"));
    assert_ok(compile(
        &temp.0,
        &out,
        r#"
        unsafe {
            let frame=fixture_typed_frame_first();
            assert_eq!(fixture_typed_frame_shift(frame,5),8);
            assert_eq!(fixture_typed_frame_read(frame),-3);
            let mode=fixture_rv_child(frame,2); assert_eq!(fixture_rv_bits(mode),7);
            let p=fixture_typed_peek(frame);
            assert_eq!(fixture_rv_bits(fixture_rv_child(p,0)),8);
            fixture_rv_free(p); fixture_rv_free(frame);
        }
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn data_only_crates_publish_checked_types_without_adding_ffi_helpers() {
    let dir = Temp::new();
    let json = fixture(
        &dir.0,
        "/// Model point.\n#[repr(C)] pub struct Point {
    /// Coordinate.
    pub x: i32,
}
/// Mode.
pub enum Mode { Off, On }",
    );
    let out = generated(&json, &[]).unwrap();
    assert!(out.module.contains("/// Model point.\nstruct PointValue :"));
    assert!(out.module.contains("/// Coordinate.\n    x: i32,"));
    assert!(out.module.contains("/// Mode.\nstruct ModeValue"));
    assert!(out.module.contains("fn On(): ModeValue"));
    assert!(out.origins.iter().any(|(s, _)| s == "PointValue.x"));
    assert!(!out.module.contains("_rv_free") && !out.shim_source.contains("_rv_free"));
}

#[test]
fn generated_companions_prelude_and_explicit_aliases_cannot_shadow_one_another() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct Item(pub i32);
        pub struct ItemOwned(pub i32);
        pub struct ItemRef(pub i32);
        pub struct ItemValue(pub i32);
        pub struct CarrotRustValue;
        pub struct String;
        pub struct Option;
        pub struct Boxed<T>(pub T);
        pub fn make(x:i32) -> ItemOwned { ItemOwned(x) }
        pub fn echo(_o: Option,_s:String)->std::option::Option<std::string::String>{Some("unchanged".into())}
    "#,
    );
    let generated_api = generated(&json, &[]).unwrap();
    let m = &generated_api.module;
    assert!(m.contains("struct ItemOwned {"), "owned Item companion exists");
    assert!(
        m.contains("struct RootItemOwned: C")
            && m.contains("struct RootItemRef: C")
            && m.contains("struct RootItemValue: C")
    );
    assert!(
        m.contains("struct RootCarrotRustValue: C")
            && m.contains("struct RootString: C")
            && m.contains("struct RootOption: C")
    );
    assert!(m.contains(": Option<String> {"));
    assert!(generated(&json, &["type ItemRef = Boxed::<i32> { new }"]).is_err());
    assert_ok(compile(
        &temp.0,
        &generated_api,
        "let p=fixture_make(11);assert_eq!(unsafe{(*p).0},11);fixture_root_item_owned_free(p);",
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn dynamically_sized_rust_types_never_become_thin_carrot_handles() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        #[repr(transparent)]
        pub struct Unsized([u8]);
        impl Unsized { pub fn len(&self)->usize { self.0.len() } }
        pub fn view() -> &'static Unsized {
            unsafe { &*(&[1u8,2][..] as *const [u8] as *const Unsized) }
        }
        pub struct SizedValue([u8;2]);
        impl SizedValue { pub fn total(&self)->usize { self.0.iter().map(|x|*x as usize).sum() } }
        pub fn value()->SizedValue { SizedValue([1,2]) }
        pub struct Wrapper<T>([T]);
        pub fn wrong()-> &'static Wrapper<u8> { unsafe { &*(&[1u8,2][..] as *const [u8] as *const Wrapper<u8>) } }
        pub struct Holder<T>(T);
        pub fn holder()->Holder<u8> { Holder(1) }
        pub unsafe fn take_pointer(x:*const i32) -> *const i32 {x}
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("struct SizedValue: C"));
    assert!(output.module.contains("struct HolderU8: C"));
    assert!(!output.module.contains("struct Unsized: C"));
    assert!(!output.module.contains("struct WrapperU8: C"));
    assert!(!output.module.contains("fn fixture_view("));
    assert_ok(compile(
        &temp.0,
        &output,
        r#"
        unsafe { let n=fixture_value(); assert_eq!(fixture_sized_value_total(n),3); fixture_sized_value_free(n);
        let p=&3i32 as *const i32; assert_eq!(fixture_take_pointer(p),p); }
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn infer_borrowed_standard_as_ref_inputs_without_guessing_other_bounds() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        /// Accept UTF-8 bytes, including embedded NULs.
        pub fn bytes<T: AsRef<[u8]>>(data: T) -> usize { data.as_ref().len() }
        pub fn text<T>(value: T) -> usize where T: AsRef<str> { value.as_ref().len() }
        pub fn anonymous(value: impl AsRef<str>) -> usize { value.as_ref().len() }
        pub struct Counter;
        impl Counter {
            pub fn new() -> Self { Self }
            pub fn count<T: AsRef<[u8]>>(&self, value: T) -> usize { value.as_ref().len() }
        }
        pub fn returned<T: AsRef<[u8]>>(value: T) -> T { value }
        pub fn static_only<T: AsRef<[u8]> + 'static>(_: T) {}
        pub fn extra<T: AsRef<[u8]> + Copy>(_: T) {}
        pub mod local {
            pub trait AsRef<T: ?Sized> {}
            pub fn counterfeit<T: AsRef<str>>(_: T) {}
        }
        "#,
    );
    let shim = generated(&json, &[]).unwrap();
    for signature in [
        "fn bytes(data: [u8]): usize",
        "fn text(value: str): usize",
        "fn anonymous(value: str): usize",
        "fn count(&self, value: [u8]): usize",
    ] {
        assert!(shim.module.contains(signature), "{signature}: {}", shim.module);
    }
    for unavailable in ["fixture_returned(", "fixture_static_only(", "fixture_extra(", "fixture_local_counterfeit("] {
        assert!(!shim.module.contains(unavailable), "{unavailable}: {}", shim.module);
    }
    assert!(shim.origins.iter().any(|(name, _)| name == "bytes"));
    assert_ok(compile(
        &temp.0,
        &shim,
        r#"
        let bytes = b"a\0\xff";
        assert_eq!(fixture_bytes(bytes.as_ptr(), bytes.len()), 3);
        assert_eq!(fixture_text("🥕".as_ptr(), "🥕".len()), 4);
        assert_eq!(fixture_anonymous("carrot".as_ptr(), 6), 6);
        let counter = fixture_counter_new();
        assert_eq!(fixture_counter_count(counter, bytes.as_ptr(), bytes.len()), 3);
        fixture_counter_free(counter);
        "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn explicit_array_instantiation_resolves_only_the_matching_trait_projection() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub trait InlineArray { type Item; }
        impl<T> InlineArray for [T; 8] { type Item = T; }
        pub trait OtherArray { type Item; }
        impl<T> OtherArray for [T; 8] { type Item = u64; }
        pub struct Buffer<A: InlineArray>(Vec<A::Item>);
        impl<A: InlineArray> Buffer<A> {
            pub fn new() -> Self { Self(Vec::new()) }
            pub fn push(&mut self, value: A::Item) { self.0.push(value); }
            pub fn pop(&mut self) -> Option<A::Item> { self.0.pop() }
            pub fn len(&self) -> usize { self.0.len() }
        }
        impl<A: InlineArray + OtherArray> Buffer<A> {
            pub fn witness(&self, n: <A as OtherArray>::Item) -> <A as OtherArray>::Item { n }
        }
        pub fn top<T: InlineArray>(v: T::Item) -> Option<T::Item> { Some(v) }
    "#,
    );
    let output = generated(
        &json,
        &["type ByteBuffer = Buffer::<[u8; 8]> { new, push, pop, len, witness }", "top_byte = top::<[u8; 8]>"],
    )
    .unwrap();
    // Pop/top are checked-only Option results. Do not lose the specialization just because the
    // raw ABI cannot represent it, or confuse two distinct traits' associated items.
    assert!(output.module.contains("fn push(&mut self, value: u8)"));
    assert!(output.module.contains("fn pop(&mut self): Option<u8>"));
    assert!(output.module.contains("fn witness(&self, n: u64): u64"));
    assert!(output.module.contains("fn top_byte(v: u8): Option<u8>"));
    assert_ok(compile(
        &temp.0,
        &output,
        r#"
        let buffer = fixture_byte_buffer_new();
        fixture_byte_buffer_push(buffer, 17);
        assert_eq!(fixture_byte_buffer_len(buffer),1);
        assert_eq!(fixture_byte_buffer_witness(buffer,u64::MAX),u64::MAX);
        unsafe {
            let item = fixture_typed_byte_buffer_pop(buffer);
            assert_eq!(fixture_rv_tag(item),1);
            let value = fixture_rv_child(item,0);
            assert_eq!(fixture_rv_bits(value),17);
            fixture_rv_free(item);
        }
        fixture_byte_buffer_free(buffer);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
    // No proven implementation of InlineArray exists for this array length.
    assert!(generated(&json, &["type Bad = Buffer::<[u8; 7]> { push }"]).is_err());
}

#[test]
fn structural_type_aliases_project_owned_values_without_erasing_static_argument_lifetimes() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct Error;
        pub type Reply<T> = Result<T, Error>;
        pub type Response = Reply<Option<i32>>;
        pub type Retain = &'static str;
        pub fn reply(v: i32) -> Response { Ok(Some(v)) }
        pub fn consume_alias(v: Reply<i32>) -> i32 { v.unwrap_or(0) }
        pub fn requires_static(v: Retain) -> usize { v.len() }
        "#,
    );
    let out = generated(&json, &[]).unwrap();
    assert!(out.module.contains("fn reply(v: i32): Result<Option<i32>, ErrorOwned>"));
    assert!(out.module.contains("fn consume_alias(v: Result<i32, ErrorOwned>): i32"));
    assert!(!out.module.contains("fn requires_static("));
    assert_ok(compile(&temp.0, &out, "let p=unsafe { fixture_typed_reply(55) }; unsafe { fixture_rv_free(p) };"));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn standard_from_str_returns_a_checked_result_with_its_actual_error_type() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub enum Level { Low, High }
        pub struct ParseLevel;
        impl std::str::FromStr for Level {
            type Err = ParseLevel;
            fn from_str(s: &str) -> Result<Self,Self::Err> {
                match s { "low" => Ok(Level::Low), "high" => Ok(Level::High), _ => Err(ParseLevel) }
            }
        }
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("fn from_str(s: str): Result<LevelValue, ParseLevelOwned>"), "{}", output.module);
    assert_ok(compile(
        &temp.0,
        &output,
        r#"
        unsafe {
            let item = fixture_typed_level_from_str(b"high".as_ptr(),4);
            assert_eq!(fixture_rv_tag(item),1);
            let value = fixture_rv_child(item,0);
            assert_eq!(fixture_rv_bits(value),1);
            fixture_rv_free(item);
            let item = fixture_typed_level_from_str(b"bogus".as_ptr(),5);
            assert_eq!(fixture_rv_tag(item),0);
            fixture_rv_free(item);
        }
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn standard_formatting_impls_project_checked_strings_not_opaque_formatters() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        #[derive(Debug)]
        pub struct Label(u32);
        impl Label { pub fn new(v: u32) -> Self { Self(v) } }
        impl std::fmt::Display for Label {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "n={}",self.0) }
        }
        "#,
    );
    let out = generated(&json, &[]).unwrap();
    assert!(out.module.contains("fn display(&self): String"));
    assert!(out.module.contains("fn debug(&self): String"));
    assert_ok(compile(
        &temp.0,
        &out,
        r#"
        unsafe {
            let item=fixture_label_new(42);
            let d=fixture_typed_label_display(item);
            let x=fixture_typed_label_debug(item);
            assert_eq!(std::slice::from_raw_parts(fixture_rv_data(d), fixture_rv_len(d)), b"n=42");
            assert_eq!(std::slice::from_raw_parts(fixture_rv_data(x), fixture_rv_len(x)), b"Label(42)");
            fixture_rv_free(d); fixture_rv_free(x); fixture_label_free(item);
        }
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn explicit_borrowed_result_chains_copy_only_selected_observers() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct Loan<'a>(&'a str);
        impl<'a> Loan<'a>{
            pub fn text(&self)->&str{self.0}
            pub fn start(&self)->usize{2}
            pub fn forbidden(&mut self)->usize {panic!("must not run")}
            pub fn not_selected(&self)->usize { panic!("must not run implicitly") }
        }
        pub struct Group<'a>(&'a str);
        impl<'a> Group<'a>{
            pub fn get(&self, n:usize)->Option<Loan<'_>>{ (n==1).then_some(Loan(self.0)) }
        }
        pub fn lookup(haystack:&str)->Option<Group<'_>>{ (!haystack.is_empty()).then_some(Group(haystack)) }
    "#,
    );
    let output = generated(&json, &[]).unwrap();
    assert!(output.module.contains("fn lookup_then_get_then_text(haystack: str, then0_n: usize): Option<String>"));
    assert!(output.module.contains("fn lookup_then_get_then_start"));
    assert!(!output.module.contains("fn lookup_then_get_then_forbidden"));
    assert!(!output.module.contains("struct LoanOwned"));
    assert_ok(compile(
        &temp.0,
        &output,
        r#"
        unsafe {
          let mut haystack=String::from("é\0🦀");
          let root=fixture_typed_lookup_then_get_then_text(haystack.as_ptr(),haystack.len(),1);
          haystack.clear(); drop(haystack);
          assert_eq!(fixture_rv_tag(root),1);
          let child=fixture_rv_child(root,0);
          assert_eq!(std::slice::from_raw_parts(fixture_rv_data(child),fixture_rv_len(child)), "é\0🦀".as_bytes());
          fixture_rv_free(root);
          let root=fixture_typed_lookup_then_get_then_text(b"abc".as_ptr(),3,0);
          assert_eq!(fixture_rv_tag(root),0);fixture_rv_free(root);
        }
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn canonical_string_identity_selects_concrete_non_generic_impl_methods() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct String;
        pub struct Shelf<T>(T);
        impl Shelf<std::string::String>{
            pub fn new(s:std::string::String)->Self {Shelf(s)}
            pub fn get(&self)->&str {&self.0}
        }
        impl Shelf<String> { pub fn other(&self)->u32 {7} }
        pub fn first()->Shelf<std::string::String>{Shelf("sun".into())}
    "#,
    );
    let out = generated(&json, &[]).unwrap();
    assert!(out.module.contains("struct ShelfString: C"));
    assert!(out.module.contains("fn first(): ShelfStringOwned"));
    assert!(out.module.contains("fn new(s: str): ShelfStringOwned"));
    assert!(out.module.contains("fn get(&self): String"));
    assert!(!out.module.contains("fn fixture_shelf_string_other("));
    assert_ok(compile(
        &temp.0,
        &out,
        r#"
        unsafe { let s=fixture_shelf_string_new(b"sun".as_ptr(),3);
        let r=fixture_typed_shelf_string_get(s);
        assert_eq!(std::slice::from_raw_parts(fixture_rv_data(r),fixture_rv_len(r)),b"sun");
        fixture_rv_free(r); fixture_shelf_string_free(s); }
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn specialized_enum_constructors_preserve_payload_types_and_same_named_receiver_methods() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub enum Choice<L,R> { Left(L), Right { value: R }, Empty }
        impl<L,R> Choice<L,R> {
            pub fn left(self) -> Option<L> {
                if let Self::Left(v)=self { Some(v) } else { None }
            }
        }
        pub fn make_choice() -> Choice<u8,i32> { Choice::Empty }
        pub fn unwrap_right(c: Choice<u8,i32>) -> i32 {
            if let Choice::Right { value }=c { value } else { -1 }
        }
    "#,
    );
    let output = generated(&json, &["type Pick = Choice::<u8, i32> { left }"]).unwrap();
    assert!(output.module.contains("fn variant_left(arg0: u8): PickOwned"));
    assert!(output.module.contains("fn variant_right(value: i32): PickOwned"));
    assert!(output.module.contains("fn variant_empty(): PickOwned"));
    assert!(output.module.contains("fn left(self): Option<u8>"));
    assert_ok(compile(
        &temp.0,
        &output,
        r#"
        let choice=fixture_pick_variant_left(17);
        unsafe {
            let item=fixture_typed_pick_left(choice);
            assert_eq!(fixture_rv_tag(item),1);
            assert_eq!(fixture_rv_bits(fixture_rv_child(item,0)),17);
            fixture_rv_free(item);
        }
        assert_eq!(fixture_unwrap_right(fixture_pick_variant_right(42)),42);
        assert_eq!(fixture_unwrap_right(fixture_pick_variant_empty()),-1);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn infer_integer_range_bounds_with_exclusive_and_inclusive_endpoints() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        use std::ops::{Bound, Range, RangeBounds};
        /// Count an integer interval without copying the Rust range layout.
        pub fn count(value: impl RangeBounds<u32>) -> u32 {
            let start = match value.start_bound() { Bound::Included(n) => *n, _ => 0 };
            match value.end_bound() { Bound::Included(n) => *n - start + 1,
                Bound::Excluded(n) => *n - start, Bound::Unbounded => 0 }
        }
        pub fn explicit_range(value: Range<u32>) -> u32 { value.end - value.start }
        pub struct Counter;
        impl Counter {
            pub fn new() -> Self { Self }
            pub fn interval<R: RangeBounds<u32>>(&self, range: R) -> u32 { count(range) }
        }
        pub fn ambiguous<R: RangeBounds<u32> + Copy>(_: R) {}
        "#,
    );
    let shim = generated(&json, &[]).unwrap();
    for sig in [
        "fn count(value: Range<u32>): u32",
        "fn count_inclusive(value: RangeInclusive<u32>): u32",
        "fn explicit_range(value: Range<u32>): u32",
        "fn interval(&self, range: Range<u32>): u32",
        "fn interval_inclusive(&self, range: RangeInclusive<u32>): u32",
    ] {
        assert!(shim.module.contains(sig), "{sig}: {}", shim.module);
    }
    assert!(!shim.module.contains("fixture_ambiguous("));
    assert_ok(compile(
        &temp.0,
        &shim,
        r#"
        assert_eq!(fixture_count(3, 5), 2);
        assert_eq!(fixture_count_inclusive(3, 5), 3);
        assert_eq!(fixture_explicit_range(3, 5), 2);
        let object = fixture_counter_new();
        assert_eq!(fixture_counter_interval(object, 4, 8), 4);
        assert_eq!(fixture_counter_interval_inclusive(object, 4, 8), 5);
        fixture_counter_free(object);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}

#[test]
fn a_generic_sized_witness_does_not_authorize_an_explicit_unsized_owner() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        pub struct Tail<T:?Sized>(T);
        impl<T:?Sized> Tail<T>{pub fn size(&self)->usize{std::mem::size_of_val(&self.0)}}
        pub struct Loan<'a>(pub &'a str);
        pub struct Holder<T>(T);
        impl<T> Holder<T>{pub fn size(&self)->usize{std::mem::size_of_val(&self.0)}}
        pub fn size<T:?Sized>(v:&T)->usize {std::mem::size_of_val(v)}
    "#,
    );
    assert!(matches!(generated(&json,&["type Bad = Tail::<str> { size }"]),Err(e) if e.contains("must be sized")));
    assert!(matches!(generated(&json,&["type Bad = Holder::<Loan> { size }"]),Err(e) if e.contains("lifetime-free")));
    let out = generated(&json, &["str_size = size::<str>", "type Good = Tail::<u32> { size }"]).unwrap();
    assert!(out.module.contains("fn str_size(v: str): usize"));
    assert_ok(compile(&temp.0, &out, "assert_eq!(unsafe { fixture_typed_str_size(b\"text\".as_ptr(),4) },4);"));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());
}
