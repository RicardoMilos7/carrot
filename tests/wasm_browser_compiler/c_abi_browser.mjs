import { instantiate } from "./bodies.mjs";

export async function verify() {
    let output = "";
    const decoder = new TextDecoder();
    const session = await instantiate(undefined, { stdout: bytes => { output += decoder.decode(bytes); } });
    try {
        const status = session.run();
        if (status !== 0) throw new Error(`exit status ${status}`);
    } finally {
        session.dispose();
    }
    return output;
}
