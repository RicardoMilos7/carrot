# Stage 3 native platform checks

The [native platform workflow](../.github/workflows/stage3-native.yml) runs
before merge on GitHub's standard Intel macOS and Windows ARM64 runners for
public repositories. It verifies the native compiler and runs both Carrot
profiles. Windows ARM64 acceptance no longer needs to wait for a release.
The same workflow runs the strict Apple Silicon CPU and topology probe
in both profiles on a separate standard ARM64 runner. That lane does not
depend on the broad macOS matrix or build peripheral providers.
The Intel job uses the pinned [conda-forge LLVM SDK](https://anaconda.org/conda-forge/llvmdev/files?version=23.1.7)
and checks the actual Mach-O architecture and LLVM version before building
Carrot. It does not rebuild the unbottled Homebrew formula from source.

The CPU probe compares the active logical processor count and CPU features with
the OS. On Intel macOS it also compares physical core count, CPU identity,
and the available vector capability selectors from sysctl.
The affinity gate requires an affirmative check of the documented unsupported
hard-affinity operation on macOS, and checks hard pinning, processor-group
membership, and NUMA topology on Windows. The workflow also runs synthetic USB
and Bluetooth fixtures, file-range and loopback transfers, and miniaudio
layout and Null-device checks. It compares C bindings against pinned headers
and builds the pinned Box2D and GLFW libraries for headless runtime oracles.
It does not open a USB device, use a physical radio or sound card, or assume
two NUMA nodes or processor groups on a hosted machine.
The Windows affinity check uses [VirtualQuery](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-virtualquery)
to require that both old and final `NodeAllocator` List mappings become free,
independent of the heap checker. This check also works on single-node hosts.

Run the same CPU and affinity checks from a native Visual Studio developer
shell on Windows ARM64:

```powershell
$carrot = 'target/ci/carrot.exe'
python tests/check_cpu.py --carrot $carrot --expect-platform Windows --expect-arch aarch64
python tests/check_cpu.py --carrot $carrot --expect-platform Windows --expect-arch aarch64 --release
python tests/check_affinity.py --carrot $carrot --expect-platform Windows --expect-arch aarch64 --require windows-hard-affinity --require windows-process-groups --require windows-numa-topology --require windows-numa-release
```

On Intel macOS:

```sh
python3 tests/check_cpu.py --carrot target/ci/carrot \
  --expect-platform Darwin --expect-arch x86_64 --require-topology
python3 tests/check_cpu.py --carrot target/ci/carrot \
  --expect-platform Darwin --expect-arch x86_64 --require-topology --release
python3 tests/check_affinity.py --carrot target/ci/carrot \
  --expect-platform Darwin --expect-arch x86_64 --require macos-affinity-unsupported
```

For layout-only versus runtime or sanitizer evidence, see the
[native binding guide](stage3-native-bindings.md). For optional real-device
and virtual-controller testing, see the [USB](../packages/usb/README.md)
and [Bluetooth](../packages/bluetooth/README.md) package guides. A hosted
check passing does not count as a real-device result.
