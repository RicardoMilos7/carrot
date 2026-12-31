// Link-step directives shared by `build.rs` and its unit tests.

/// Cargo directives for the provider library built for `target_vendor`.
///
/// Apple Mach-O `cdylib`s otherwise get the absolute path of the artifact in
/// the build folder as their install name, which breaks when the library is
/// moved into an app bundle or toolchain. Use an `@rpath` install name instead.
/// `cargo:rustc-cdylib-link-arg` applies only to `cdylib` builds, so staticlib
/// targets such as iOS are unaffected.
fn cargo_directives(target_vendor: &str) -> Vec<&'static str> {
    if target_vendor == "apple" {
        vec!["cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libwgpu_native.dylib"]
    } else {
        Vec::new()
    }
}
