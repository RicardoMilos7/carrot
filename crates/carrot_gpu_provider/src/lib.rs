//! Native GPU provider for Carrot's `gpu` package.
//!
//! The crate implements the WebGPU C ABI consumed by the Carrot package on
//! top of the Rust `wgpu` crate.  Existing C symbols, structures and enum
//! values stay compatible; new capabilities are added only by extending the
//! headers and dispatch table.

#![allow(unsafe_op_in_unsafe_fn)]

mod api;
mod api_device;
mod api_encoder;
mod api_lifecycle;
mod api_queue_surface;
mod api_ray_tracing;
#[allow(dead_code, non_camel_case_types, non_snake_case, non_upper_case_globals)]
mod bindings;
mod conv;
#[cfg(any(target_os = "windows", test))]
mod dxc;
mod helpers;
mod objects;
mod pipeline_cache;
mod stubs;
#[cfg(test)]
mod tests;
