//! `carrot bindgen --rust`: a Rust crate's public API to Carrot declarations and a C-ABI shim crate
//! (`spec/rust-interop.md`).
//!
//! The input is the crate's rustdoc JSON ([`rustdoc`]), which the driver produces with the pinned toolchain. The
//! tool reads it ([`api`]), decides what can cross the C ABI, and prints two things ([`render`]): a Carrot module that
//! declares the shim's functions with their layout checks, and the Rust source of the shim, a static library that
//! depends on the crate and exports one `extern "C"` function per item. Nothing here runs `cargo` or reads a file:
//! the driver does, so this crate is plain text in, plain text out.

mod api;
mod render;
pub mod rustdoc;
mod specialize;

pub use specialize::{AsyncBinding, Instantiation};

pub use api::{Api, Class, snake};

/// Content identity of the generator source and templates, independent of the binary location.
pub const CACHE_FINGERPRINT: &str = env!("CARROT_RUSTGEN_FINGERPRINT");

/// Explicit runtime context for generated async shims. Neither mode creates
/// a runtime or schedules tasks behind the caller's back.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AsyncRuntime {
    /// Poll runtime-independent futures using the caller's wake loop.
    Caller,
    /// Capture the active, application-owned Tokio handle during start.
    Tokio,
}

/// What to name things in the generated shim crate.
pub struct Options {
    /// The path from the shim crate's directory to the Rust crate, as `Cargo.toml` should spell it.
    pub dependency_path: String,
    /// The Rust crate's package name (the `[package] name` of its `Cargo.toml`).
    pub package: String,
    /// The toolchain version the shim is pinned to.
    pub toolchain: String,
}

/// The generated files, as text.
pub struct Output {
    /// The Carrot module.
    pub module: String,
    /// The shim crate's `src/lib.rs`.
    pub shim_source: String,
    /// The shim crate's `Cargo.toml`.
    pub shim_manifest: String,
    /// The shim crate's `rust-toolchain.toml`.
    pub shim_toolchain: String,
    /// The shim package's name, which names its static library.
    pub shim_package: String,
    /// What was skipped or changed, one line each.
    pub notes: Vec<String>,
    pub origins: Vec<(String, rustdoc::SourceLocation)>,
}

/// Reads rustdoc's JSON and generates the module and the shim.
pub fn generate(rustdoc_json: &str, options: &Options) -> Result<Output, String> {
    generate_impl(rustdoc_json, options, &[], &[], AsyncRuntime::Caller, None)
}

/// Compatibility entry point: all Rust bindings carry the upstream documentation.
pub fn generate_documented(rustdoc_json: &str, options: &Options) -> Result<Output, String> {
    generate(rustdoc_json, options)
}

/// Generate registry bindings with explicitly selected Rust monomorphizations.
pub fn generate_instantiated(
    rustdoc_json: &str,
    options: &Options,
    instances: &[Instantiation],
) -> Result<Output, String> {
    generate_impl(rustdoc_json, options, instances, &[], AsyncRuntime::Caller, None)
}

/// Generate registry bindings with explicit concrete and polled async APIs.
pub fn generate_registry(
    rustdoc_json: &str,
    options: &Options,
    instances: &[Instantiation],
    asynchronous: &[AsyncBinding],
) -> Result<Output, String> {
    generate_registry_with_runtime(rustdoc_json, options, instances, asynchronous, AsyncRuntime::Caller)
}

/// Like `generate_registry`, opting into a caller-owned runtime context.
pub fn generate_registry_with_runtime(
    rustdoc_json: &str,
    options: &Options,
    instances: &[Instantiation],
    asynchronous: &[AsyncBinding],
    runtime: AsyncRuntime,
) -> Result<Output, String> {
    generate_impl(rustdoc_json, options, instances, asynchronous, runtime, None)
}

/// Generate from a crate whose actual source root is known. Rustdoc may emit absolute vendored paths;
/// convert only spans inside this root to portable crate-relative paths before rendering or indexing.
pub fn generate_for_crate(
    rustdoc_json: &str,
    options: &Options,
    instances: &[Instantiation],
    asynchronous: &[AsyncBinding],
    runtime: AsyncRuntime,
    source_root: &std::path::Path,
) -> Result<Output, String> {
    generate_impl(rustdoc_json, options, instances, asynchronous, runtime, Some(source_root))
}

fn generate_impl(
    rustdoc_json: &str,
    options: &Options,
    instances: &[Instantiation],
    asynchronous: &[AsyncBinding],
    runtime: AsyncRuntime,
    source_root: Option<&std::path::Path>,
) -> Result<Output, String> {
    let mut krate = rustdoc::Krate::parse(rustdoc_json)?;
    if let Some(root) = source_root {
        krate.make_spans_portable(root);
    }
    let api = api::build(&krate, instances, asynchronous, runtime)?;
    let shim_package = format!("{}_carrot_shim", snake(&krate.name));
    Ok(Output {
        module: render::carrot_module(&api, krate.format_version),
        shim_source: render::shim_source(&api),
        shim_manifest: render::shim_manifest(&shim_package, &krate.name, &options.package, &options.dependency_path),
        shim_toolchain: render::shim_toolchain(&options.toolchain),
        shim_package,
        notes: api.notes,
        origins: api.origins,
    })
}
