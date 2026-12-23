//! Native executable-only small-block reuse. A host library that can be unloaded must not leave
//! a thread destructor pointing into it. Checking, sanitizer, profiler, and freestanding targets
//! continue using their usual allocator; custom allocators are not intercepted.
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::{Linkage, Module};

pub(crate) fn link(module: &Module<'_>, triple: &str) -> Result<(), String> {
    let host = if triple.contains("windows") {
        include_str!("alloccache/windows.ll.in").to_owned()
    } else if triple.contains("apple") || triple.contains("linux") {
        include_str!("alloccache/posix.ll.in").replace("@KEY@", if triple.contains("apple") { "i64" } else { "i32" })
    } else {
        return Ok(());
    };
    let ir = format!("{}\n{}", include_str!("alloccache/cache.ll"), host);
    let bytes = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "carrot_small_heap");
    let part = module.get_context().create_module_from_ir(bytes).map_err(|e| e.to_string())?;
    part.set_triple(&module.get_triple());
    part.set_data_layout(&module.get_data_layout());
    module.link_in_module(part).map_err(|e| e.to_string())?;
    for name in ["carrot_rt_small_alloc", "carrot_rt_small_release"] {
        let entry = module.get_function(name).ok_or("missing small allocator entry")?;
        entry.set_linkage(Linkage::Internal);
        // The cache is thread-local, and a task can resume on another thread. Inlined, both sides of the switch
        // could use one computed address of the variable, as `carrot_rt_tls_get` (taskrt/unix.ll) guards against.
        let noinline = Attribute::get_named_enum_kind_id("noinline");
        entry.add_attribute(AttributeLoc::Function, module.get_context().create_enum_attribute(noinline, 0));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::OptimizationLevel;
    use inkwell::context::Context;
    use inkwell::targets::{CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetTriple};

    #[test]
    fn native_target_objects_and_actual_threaded_cache() {
        Target::initialize_all(&InitializationConfig::default());
        let tmp = std::env::temp_dir().join(format!("carrot-allocator-object-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for triple in [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "aarch64-apple-darwin",
            "x86_64-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
        ] {
            let triple_obj = TargetTriple::create(triple);
            let cpu = Target::from_triple(&triple_obj)
                .unwrap()
                .create_target_machine(
                    &triple_obj,
                    "generic",
                    "",
                    OptimizationLevel::Default,
                    RelocMode::PIC,
                    CodeModel::Default,
                )
                .unwrap();
            let cx = Context::create();
            let m = cx.create_module("carrot-cache-test");
            m.set_triple(&triple_obj);
            m.set_data_layout(&cpu.get_target_data().get_data_layout());
            link(&m, triple).unwrap();
            for name in ["carrot_rt_small_alloc", "carrot_rt_small_release"] {
                let entry = m.get_function(name).unwrap();
                let noinline = Attribute::get_named_enum_kind_id("noinline");
                assert!(entry.get_enum_attribute(AttributeLoc::Function, noinline).is_some(), "{triple}: {name}");
                entry.set_linkage(Linkage::External);
            }
            m.verify().unwrap();
            let object = tmp.join(format!("{triple}.o"));
            cpu.write_to_file(&m, FileType::Object, &object).unwrap();
            assert!(std::fs::metadata(&object).unwrap().len() > 0);
            if cfg!(target_os = "linux")
                && triple.ends_with("-linux-gnu")
                && triple.split('-').next() == Some(std::env::consts::ARCH)
            {
                host_probe(&tmp, &object);
            }
        }
        std::fs::remove_dir_all(tmp).unwrap();
    }

    fn host_probe(dir: &std::path::Path, object: &std::path::Path) {
        use std::process::Command;
        let exe = dir.join("allocator-probe");
        let probe = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/alloccache/probe.c");
        let built = Command::new("cc")
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread"])
            .arg(probe)
            .arg(object)
            .args(["-Wl,--wrap=malloc,--wrap=calloc,--wrap=free", "-o"])
            .arg(&exe)
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        for (mode, no, scrub, guard) in
            [("cache", "0", "0", "0"), ("scrub", "0", "1", "0"), ("bypass", "1", "0", "0"), ("bypass", "0", "1", "1")]
        {
            let output = Command::new(&exe)
                .arg(mode)
                .env("CARROT_RT_NOCACHE", no)
                .env("CARROT_RT_SCRUB", scrub)
                .env("CARROT_RT_GUARD", guard)
                .output()
                .unwrap();
            assert!(output.status.success(), "{mode}: {}", String::from_utf8_lossy(&output.stderr));
            assert_eq!(output.stdout, b"bounded; cross-thread; realloc; all blocks released\n");
        }
    }
}
