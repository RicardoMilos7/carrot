//! Compatibility stubs for dispatch-table entries the Carrot package never calls.
//!
//! Keeping every symbol present preserves the existing wgpu-native v29 ABI, so
//! older programs that resolve the full table continue to load unchanged.

#![allow(clippy::missing_safety_doc, non_snake_case)]

macro_rules! stub {
    ($name:ident) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name() {}
    };
}
stub!(wgpuBindGroupLayoutSetLabel);
stub!(wgpuBindGroupSetLabel);
stub!(wgpuCommandBufferSetLabel);
stub!(wgpuCommandEncoderSetLabel);
stub!(wgpuComputePassEncoderSetLabel);
stub!(wgpuComputePipelineSetLabel);
stub!(wgpuDeviceCreateComputePipelineAsync);
stub!(wgpuDeviceCreateRenderBundleEncoder);
stub!(wgpuDeviceCreateRenderPipelineAsync);
stub!(wgpuDeviceGetLostFuture);
stub!(wgpuDeviceSetLabel);
stub!(wgpuExternalTextureAddRef);
stub!(wgpuExternalTextureRelease);
stub!(wgpuExternalTextureSetLabel);
stub!(wgpuGetInstanceFeatures);
stub!(wgpuGetInstanceLimits);
stub!(wgpuGetProcAddress);
stub!(wgpuHasInstanceFeature);
stub!(wgpuInstanceGetWGSLLanguageFeatures);
stub!(wgpuInstanceHasWGSLLanguageFeature);
stub!(wgpuInstanceProcessEvents);
stub!(wgpuInstanceWaitAny);
stub!(wgpuPipelineLayoutSetLabel);
stub!(wgpuQuerySetDestroy);
stub!(wgpuQuerySetSetLabel);
stub!(wgpuRenderBundleAddRef);
stub!(wgpuRenderBundleEncoderAddRef);
stub!(wgpuRenderBundleEncoderDraw);
stub!(wgpuRenderBundleEncoderDrawIndexed);
stub!(wgpuRenderBundleEncoderDrawIndexedIndirect);
stub!(wgpuRenderBundleEncoderDrawIndirect);
stub!(wgpuRenderBundleEncoderFinish);
stub!(wgpuRenderBundleEncoderInsertDebugMarker);
stub!(wgpuRenderBundleEncoderPopDebugGroup);
stub!(wgpuRenderBundleEncoderPushDebugGroup);
stub!(wgpuRenderBundleEncoderRelease);
stub!(wgpuRenderBundleEncoderSetBindGroup);
stub!(wgpuRenderBundleEncoderSetImmediates);
stub!(wgpuRenderBundleEncoderSetIndexBuffer);
stub!(wgpuRenderBundleEncoderSetLabel);
stub!(wgpuRenderBundleEncoderSetPipeline);
stub!(wgpuRenderBundleEncoderSetVertexBuffer);
stub!(wgpuRenderBundleRelease);
stub!(wgpuRenderBundleSetLabel);
stub!(wgpuRenderPassEncoderExecuteBundles);
stub!(wgpuRenderPassEncoderSetLabel);
stub!(wgpuRenderPipelineSetLabel);
stub!(wgpuSamplerSetLabel);
stub!(wgpuSetLogCallback);
stub!(wgpuSetLogLevel);
stub!(wgpuShaderModuleSetLabel);
stub!(wgpuSupportedInstanceFeaturesFreeMembers);
stub!(wgpuSupportedWGSLLanguageFeaturesFreeMembers);
stub!(wgpuTextureSetLabel);
stub!(wgpuTextureViewSetLabel);
