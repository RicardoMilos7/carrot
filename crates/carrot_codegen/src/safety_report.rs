//! Inspect surviving, actual LLVM calls after the chosen profile's passes (spec/profile.md PF8).
//! This deliberately does not infer a register spill from an alloca or a bounds check from an index expression.
use carrot_diag::{SourceMap, json_escape, portable_path};
use carrot_tir::Program;
use inkwell::{module::Module, values::CallSiteValue};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
struct Counts {
    bounds: usize,
    overflow: usize,
    division: usize,
    shift: usize,
    other_panics: usize,
    drop_calls: usize,
}

impl Counts {
    fn checks(self) -> usize {
        self.bounds + self.overflow + self.division + self.shift + self.other_panics
    }

    fn add(&mut self, o: Self) {
        self.bounds += o.bounds;
        self.overflow += o.overflow;
        self.division += o.division;
        self.shift += o.shift;
        self.other_panics += o.other_panics;
        self.drop_calls += o.drop_calls;
    }

    fn json(self) -> String {
        format!(
            r#"{{"bounds":{},"overflow":{},"division":{},"shift":{},"other_panics":{},"checks":{},"drop_calls":{},"stack_spills":null,"optimization_remarks":null}}"#,
            self.bounds,
            self.overflow,
            self.division,
            self.shift,
            self.other_panics,
            self.checks(),
            self.drop_calls
        )
    }
}

pub(super) fn report(module: &Module<'_>, program: &Program, sources: &SourceMap) -> String {
    let mut files = BTreeMap::new();
    for (_, f) in program.functions.made().filter(|(_, f)| !f.symbolic) {
        let file = portable_path(&sources.get(f.span.file).path).replace('\\', "/");
        if f.exported {
            files.insert(f.name.clone(), file.clone());
            files.insert(format!("carrot.c.body.{}", f.name), file);
        } else {
            files.insert(format!("carrot.{}", f.name), file);
        }
    }
    module_report(module, &files)
}

fn module_report(module: &Module<'_>, files: &BTreeMap<String, String>) -> String {
    let cx = module.get_context();
    let division = cx.get_kind_id("carrot.safety.division");
    let overflow = cx.get_kind_id("carrot.safety.overflow");
    let shift = cx.get_kind_id("carrot.safety.shift");
    let mut functions = BTreeMap::new();
    let mut modules = BTreeMap::<&str, Counts>::new();
    let mut total = Counts::default();
    for f in module.get_functions() {
        let symbol = f.get_name().to_string_lossy();
        if f.count_basic_blocks() == 0
            || !(symbol == "main" || symbol.starts_with("carrot.") || files.contains_key(symbol.as_ref()))
        {
            continue;
        }
        let mut row = Counts::default();
        for block in f.get_basic_block_iter() {
            for ins in block.get_instructions() {
                let Some(callee) = CallSiteValue::try_from(ins).ok().and_then(CallSiteValue::get_called_fn_value)
                else {
                    continue;
                };
                match callee.get_name().to_bytes() {
                    b"carrot_rt_panic_bounds" => row.bounds += 1,
                    b"carrot_rt_panic_overflow" | b"carrot_rt_panic_ctx" => {
                        if ins.get_metadata(division).is_some() {
                            row.division += 1;
                        } else if ins.get_metadata(shift).is_some() {
                            row.shift += 1;
                        } else if ins.get_metadata(overflow).is_some()
                            || callee.get_name().to_bytes() == b"carrot_rt_panic_overflow"
                        {
                            row.overflow += 1;
                        } else {
                            row.other_panics += 1;
                        }
                    }
                    b"carrot_rt_panic" | b"llvm.trap" | b"llvm.debugtrap" => row.other_panics += 1,
                    name if name.starts_with(b"carrot.drop.") => row.drop_calls += 1,
                    _ => {}
                }
            }
        }
        let file = files.get(symbol.as_ref()).map_or("<generated>", String::as_str);
        total.add(row);
        modules.entry(file).or_default().add(row);
        functions.insert(symbol.into_owned(), (file, row));
    }
    let functions = functions
        .into_iter()
        .map(|(name, (file, row))| {
            format!(r#"{{"symbol":"{}","module":"{}","counts":{}}}"#, json_escape(&name), json_escape(file), row.json())
        })
        .collect::<Vec<_>>()
        .join(",");
    let modules = modules
        .into_iter()
        .map(|(name, row)| format!(r#"{{"name":"{}","counts":{}}}"#, json_escape(name), row.json()))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"schema_version\":1,\"stage\":\"optimized-llvm\",\"total\":{},\"modules\":[{}],\"functions\":[{}]}}\n",
        total.json(),
        modules,
        functions
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::{context::Context, memory_buffer::MemoryBuffer};

    #[test]
    fn only_defined_code_and_direct_fail_calls_count() {
        let ir = r#"
          declare void @carrot_rt_panic_ctx()
          declare void @carrot_rt_panic_bounds()
          declare void @llvm.trap()
          declare void @carrot.drop.0()
          define void @"carrot.z"() {
            call void @carrot_rt_panic_ctx(), !carrot.safety.division !0
            call void @carrot_rt_panic_ctx()
            call void @llvm.trap()
            call void @carrot.drop.0()
            ret void
          }
          define void @carrot.a(ptr %f) {
            call void %f()
            call void @carrot_rt_panic_bounds()
            ret void
          }
          define void @carrot_rt_private() {
            call void @llvm.trap()
            ret void
          }
          !0 = !{}
        "#;
        let cx = Context::create();
        let m = cx.create_module_from_ir(MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "test")).unwrap();
        let files = BTreeMap::from([("carrot.a".to_owned(), "main.ct".to_owned())]);
        let text = module_report(&m, &files);
        assert!(text.contains(r#""total":{"bounds":1,"overflow":0,"division":1,"shift":0,"other_panics":2,"checks":4,"drop_calls":1,"stack_spills":null"#), "{text}");
        assert!(!text.contains("private"));
        assert!(text.find("carrot.a") < text.find("carrot.z"));
        assert_eq!(text, module_report(&m, &files));
    }
}
