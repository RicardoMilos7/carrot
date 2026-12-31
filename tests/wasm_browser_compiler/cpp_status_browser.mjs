import {instantiate} from "./cpp-status.mjs";
export async function verify() {
    let output = "";
    const decoder = new TextDecoder();
    const app = await instantiate(undefined, {stdout: bytes => { output += decoder.decode(bytes); }});
    try {
        if (app.run() !== 0) throw Error("C++ status bridge failed");
    } finally { app.dispose(); }
    return output;
}
