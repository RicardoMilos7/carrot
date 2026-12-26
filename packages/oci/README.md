# oci

Local OCI Image Layout v1.0 (`oci-layout`, `index.json`, `blobs/sha256/<hex>`) packaging, inspection, and verification in pure Carrot (issue #1834).

## Scope

- Local, interoperable OCI Image Layout v1.0 directories on disk using Carrot's official `archive`, `compress`, `crypto`, and `json` packages.
- Deterministic tar+gzip layer creation from a staged local directory (lexicographically sorted normalized `/` paths, epoch `mtime = 0`, `uid = 0`, `gid = 0`, normalized permissions, deterministic gzip header).
- Single-platform image manifests and multi-platform image indexes (`linux/amd64`, `linux/arm64`, etc.).
- Strict `LayoutReader` and `verify_layout(dir)` checking layout version, manifest schema version, digest syntax (`sha256:<64-lowercase-hex>` with path-traversal rejection), exact byte sizes, SHA-256 blob digests, and uncompressed layer `diff_ids`.
- Strictly local: no registry push/pull, no image signing, and no container runtime execution.

## Example

```carrot
use oci.{ImageConfig, ImageSpec, LayoutWriter, Platform, verify_layout}
use std.fs
use std.io

fn main(): Result<()> {
    fs.create_dir_all("stage/bin")?
    io.write_file("stage/bin/hello.txt", "hello from carrot\n")?

    let mut writer = LayoutWriter.init("dist-oci")?
    let mut cfg = ImageConfig.new()
    cfg.entrypoint = Option.Some(List.from([String.from("/bin/hello")]))
    let spec = ImageSpec.new(Platform.new("linux", "amd64"), "stage").with_config(cfg)
    let _ = writer.add_platform_image(&spec)?
    let _ = writer.finish()?

    let verified = verify_layout("dist-oci")?
    println("verified {} blobs", verified.verified_blobs)
    Result.Ok(())
}
```
