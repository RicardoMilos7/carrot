//! Reference-count exports shared by every handle type.

#![allow(clippy::missing_safety_doc)]

use crate::bindings as b;
use crate::objects::{add_ref, release};

macro_rules! addref_release {
    ($add:ident, $release:ident, $ty:ty) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $add(handle: $ty) {
            unsafe { add_ref(handle) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $release(handle: $ty) {
            unsafe { release(handle) }
        }
    };
}

addref_release!(wgpuInstanceAddRef, wgpuInstanceRelease, b::WGPUInstance);
addref_release!(wgpuAdapterAddRef, wgpuAdapterRelease, b::WGPUAdapter);
addref_release!(wgpuDeviceAddRef, wgpuDeviceRelease, b::WGPUDevice);
addref_release!(wgpuQueueAddRef, wgpuQueueRelease, b::WGPUQueue);
addref_release!(wgpuBufferAddRef, wgpuBufferRelease, b::WGPUBuffer);
addref_release!(wgpuTextureAddRef, wgpuTextureRelease, b::WGPUTexture);
addref_release!(wgpuTextureViewAddRef, wgpuTextureViewRelease, b::WGPUTextureView);
addref_release!(wgpuSamplerAddRef, wgpuSamplerRelease, b::WGPUSampler);
addref_release!(wgpuShaderModuleAddRef, wgpuShaderModuleRelease, b::WGPUShaderModule);
addref_release!(wgpuBindGroupLayoutAddRef, wgpuBindGroupLayoutRelease, b::WGPUBindGroupLayout);
addref_release!(wgpuBindGroupAddRef, wgpuBindGroupRelease, b::WGPUBindGroup);
addref_release!(wgpuPipelineLayoutAddRef, wgpuPipelineLayoutRelease, b::WGPUPipelineLayout);
addref_release!(wgpuComputePipelineAddRef, wgpuComputePipelineRelease, b::WGPUComputePipeline);
addref_release!(wgpuRenderPipelineAddRef, wgpuRenderPipelineRelease, b::WGPURenderPipeline);
addref_release!(wgpuCommandEncoderAddRef, wgpuCommandEncoderRelease, b::WGPUCommandEncoder);
addref_release!(wgpuComputePassEncoderAddRef, wgpuComputePassEncoderRelease, b::WGPUComputePassEncoder);
addref_release!(wgpuRenderPassEncoderAddRef, wgpuRenderPassEncoderRelease, b::WGPURenderPassEncoder);
addref_release!(wgpuCommandBufferAddRef, wgpuCommandBufferRelease, b::WGPUCommandBuffer);
addref_release!(wgpuQuerySetAddRef, wgpuQuerySetRelease, b::WGPUQuerySet);
addref_release!(wgpuSurfaceAddRef, wgpuSurfaceRelease, b::WGPUSurface);
addref_release!(wgpuBlasAddRef, wgpuBlasRelease, b::WGPUBlas);
addref_release!(wgpuTlasAddRef, wgpuTlasRelease, b::WGPUTlas);
addref_release!(wgpuRayTracingPipelineAddRef, wgpuRayTracingPipelineRelease, b::WGPURayTracingPipeline);
addref_release!(wgpuRayTracingPassEncoderAddRef, wgpuRayTracingPassEncoderRelease, b::WGPURayTracingPassEncoder);
