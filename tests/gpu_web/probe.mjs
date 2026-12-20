// A separate platform probe: fixture or host failures after this probe must
// never count as a browser that does not implement WebGPU.
export async function verify() {
    if (!isSecureContext) throw new Error("WebGPU test did not get a secure loopback origin");
    if (!navigator.gpu) return "SKIP: navigator.gpu is unavailable";
    const adapter = await navigator.gpu.requestAdapter();
    if (!adapter) return "SKIP: navigator.gpu.requestAdapter returned no usable adapter";
    return "WebGPU adapter available";
}
