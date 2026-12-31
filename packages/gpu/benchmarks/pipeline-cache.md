# Persistent cache evidence (#2289)

Use the actual linked provider and the native test oracle:

```sh
python3 tests/check_gpu.py --carrot target/ci/carrot --provider target/wgpu/libwgpu_native.so --release
```

This gate checks exact output with and without a cache, changed entry points
and shaders, explicit group layouts, wrong device, corrupt/truncated/wrong
identity/oversize imports, unsupported backend fallback and stable identity
between independent processes. On supported backends it prints the export
size and the duration to construct one compute and one graphics pipeline.
The timer excludes device setup, shader module creation, export/import and
readback; these numbers are **not** whole-program startup latency.

## Local engineering result

2026-12-31, Linux x86-64 cloud host, standard Carrot GPU provider (wgpu
31.0.1), Mesa lavapipe Vulkan software adapter, Release Carrot compiler built
from the integration branch, `LP_NUM_THREADS=2` and
`MESA_SHADER_CACHE_DISABLE=true`. Each row launches new cold and warm
processes. The warm process uses only the fresh prior cold process's export
in an isolated temporary directory. Five matched observations, all compute
and pixel oracles passed:

| Run | Cold µs | Warm µs |
|---:|---:|---:|
| 1 | 514 | 377 |
| 2 | 523 | 380 |
| 3 | 415 | 555 |
| 4 | 645 | 572 |
| 5 | 722 | 409 |
| Median | 523 | 409 |

The native envelope was 176 bytes in every run. The same key was returned
across process boundaries and corruption was refused before import.
The fallback readbacks passed. A prior provider with no cache extension
and the GL software backend both correctly reported unsupported caching and
ran normal compute. This is noisy, tiny workload evidence, not proof of
driver cache hits, a reproducible speedup or a hardware performance claim.
Real DX12 PSO persistence is not implemented by wgpu's current PipelineCache,
and Metal/GL/browser caching are unsupported. A real Chromium 156 headless
SwiftShader WebGPU run passed the extended guest gate (cache feature disabled,
identity absent, empty-cache creation refused, ordinary explicit layouts and
mapped upload round-trip intact). The full native Release GPU gate passed
336 standard test/doc cases (one skip) and 80 provider-enabled library cases
(one opt-in BC1 skip); Auto, Vulkan and GL software and requested fallback
adapters passed. Hosted Windows/macOS and physical GPU validation remain
distinct.
