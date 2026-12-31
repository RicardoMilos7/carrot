//! Gives the macOS provider dylib a relocatable installer name.
//!
//! `packages/gpu/tools/provider.py` builds this crate as both a `cdylib` and a
//! `staticlib`. Apple linkers default a dylib's install name to its absolute
//! build path, so emit `@rpath/libwgpu_native.dylib` for Apple targets. The
//! directive applies only to `cdylib` builds; Linux, Windows and iOS staticlib
//! builds receive nothing.

include!("build_link.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_link.rs");
    let target_vendor = std::env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    for directive in cargo_directives(&target_vendor) {
        println!("{directive}");
    }
}
