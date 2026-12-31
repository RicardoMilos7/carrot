// Run with the selected local libktx_read distribution and built Carrot check guest:
// node verify.mjs /path/libktx_read.js /path/libktx_read.wasm /path/guest.mjs
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { ktxBasisFunctions } from "../../../images/browser/basis.mjs";

const [modulePath, binaryPath, guestPath] = process.argv.slice(2);
if (!guestPath) throw new Error("expected libktx_read.js, libktx_read.wasm and guest.mjs paths");
const initKtx = createRequire(import.meta.url)(resolve(modulePath));
const ktx = await initKtx({ wasmBinary: await readFile(binaryPath) });
const { instantiate } = await import(pathToFileURL(resolve(guestPath)));
const fixtures = await Promise.all([
    "basis-optional.gltf", "basis-required.glb", "rich.glb",
    "etc1s-color.ktx2", "uastc-data.ktx2", "etc1s-color.rgba", "uastc-data.rgba",
].map(name => readFile(new URL("../../src/fixtures/" + name, import.meta.url))));
const fixtureFunctions = {
    "fixture.gltf": bytes => {
        if (bytes.length !== 1 || bytes[0] >= fixtures.length) throw new Error("bad fixture request");
        return new Uint8Array(fixtures[bytes[0]]);
    },
};
for (const enabled of [false, true]) {
    const functions = enabled ? { ...fixtureFunctions, ...ktxBasisFunctions(ktx) } : fixtureFunctions;
    const session = await instantiate(undefined, { functions });
    session.run();
    const status = session.callExport("verify_gltf", Number(enabled));
    if (status !== 0) throw new Error("glTF Basis provider=" + enabled + " returned " + status);
    session.dispose();
    console.log(enabled
        ? "glTF external and embedded (static/animated): 12 byte-exact Basis mip decodes"
        : "glTF without Basis provider: PNG fallback and required extension rejection");
}
