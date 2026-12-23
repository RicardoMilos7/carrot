//! Internal Carrot ABI for passing large WebAssembly aggregates without flattening them.
//!
//! LLVM expands first-class aggregate parameters into scalar Wasm parameters, and Wasm validators limit
//! those independently of the size of the value. Pass large aggregates in a private caller slot
//! instead. The callee uses the slot as its local storage (and drops an owned value normally).
//! This does not change public JS or C signatures or the native calling conventions.

use super::{Codegen, GenResult, llvm_err};
use carrot_tir::Ty;
use inkwell::AddressSpace;
use inkwell::builder::Builder;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

const MAX_FLAT_AGGREGATE_PARAMS: u32 = 4;

/// Count only up to the point where indirect passing wins. Do not iterate array elements, or
/// count empty carrier arrays used for alignment. Wasm legalizes wide integers to i64 limbs;
/// count vector lanes conservatively because vectors can be scalarized if SIMD is unavailable.
fn flat_params(ty: BasicTypeEnum<'_>) -> u32 {
    const OVER: u32 = MAX_FLAT_AGGREGATE_PARAMS + 1;
    match ty {
        BasicTypeEnum::ArrayType(a) if a.is_empty() => 0,
        BasicTypeEnum::ArrayType(a) => flat_params(a.get_element_type()).saturating_mul(a.len()).min(OVER),
        BasicTypeEnum::StructType(s) => {
            let mut count = 0;
            for field in s.get_field_types_iter() {
                count += flat_params(field);
                if count >= OVER {
                    return OVER;
                }
            }
            count
        }
        BasicTypeEnum::IntType(i) => i.get_bit_width().div_ceil(64).min(OVER),
        BasicTypeEnum::VectorType(v) => v.get_size().min(OVER),
        BasicTypeEnum::ScalableVectorType(_) => OVER,
        _ => 1,
    }
}

/// Whether Carrot functions built for `triple` take an aggregate of more than [`MAX_FLAT_AGGREGATE_PARAMS`] scalars by
/// address.
pub(super) fn passes_large_params_indirectly(triple: &str) -> bool {
    matches!(
        triple,
        "wasm32-unknown-unknown" | "wasm32-wasi" | "wasm32-wasip1" | "wasm32-unknown-wasi" | "wasm32-unknown-wasip1"
    )
}

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    pub(super) fn indirect_carrot_param(&self, ty: BasicTypeEnum<'ctx>) -> bool {
        passes_large_params_indirectly(&self.triple)
            && matches!(ty, BasicTypeEnum::StructType(_) | BasicTypeEnum::ArrayType(_))
            && flat_params(ty) > MAX_FLAT_AGGREGATE_PARAMS
    }

    pub(super) fn carrot_param_type(&self, ty: &Ty, by_ref: bool) -> Option<BasicTypeEnum<'ctx>> {
        let ptr = self.cx.ptr_type(AddressSpace::default());
        if by_ref {
            return Some(ptr.into());
        }
        self.llvm_ty(ty).map(|t| if self.indirect_carrot_param(t) { ptr.into() } else { t })
    }

    pub(super) fn carrot_arg(&self, arg: BasicValueEnum<'ctx>) -> GenResult<BasicMetadataValueEnum<'ctx>> {
        self.carrot_arg_with_builders(&self.entry_builder, &self.builder, arg)
    }

    /// The caller reserves a distinct slot per argument and shallow-stores the already
    /// moved/copied value at its evaluation point. It must not drop this slot: the argument's
    /// ordinary drop rules belong to the callee, not to the storage owner.
    pub(super) fn carrot_arg_with_builders(
        &self,
        allocas: &Builder<'ctx>,
        builder: &Builder<'ctx>,
        arg: BasicValueEnum<'ctx>,
    ) -> GenResult<BasicMetadataValueEnum<'ctx>> {
        let ty = arg.get_type();
        if self.indirect_carrot_param(ty) {
            let slot = allocas.build_alloca(ty, "wasm.arg").map_err(llvm_err)?;
            builder.build_store(slot, arg).map_err(llvm_err)?;
            Ok(slot.into())
        } else {
            Ok(arg.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    #[test]
    fn counts_nested_fields_wide_integers_and_empty_arrays() {
        let cx = Context::create();
        let zero_sized = cx.struct_type(&[], false);
        assert_eq!(flat_params(zero_sized.array_type(10_000).into()), 0);
        let pair = cx.struct_type(&[cx.i128_type().into(), cx.i8_type().into()], false);
        let aggregate = cx.struct_type(&[pair.into(), cx.i32_type().into(), cx.i8_type().array_type(0).into()], false);
        assert_eq!(flat_params(aggregate.into()), 4);
        assert_eq!(flat_params(aggregate.array_type(1_000_000).into()), 5);
    }
}

#[cfg(test)]
mod wasm_target_tests {
    use super::passes_large_params_indirectly;

    #[test]
    fn wasm_validator_limits_apply_to_browser_and_preview_one_but_not_native_abi() {
        for name in ["wasm32-unknown-unknown", "wasm32-wasi", "wasm32-unknown-wasip1"] {
            assert!(passes_large_params_indirectly(name), "{name}");
        }
        for name in ["aarch64-apple-ios", "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"] {
            assert!(!passes_large_params_indirectly(name), "{name}");
        }
    }
}
