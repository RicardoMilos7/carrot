import {instantiate} from "./gpu.mjs";

export async function verify() {
    const app = await instantiate();
    try {
        app.run();
        let ticket = app.callExport("start");
        let stages = 0;
        while (ticket > 0) {
            if (++stages > 5) throw new Error("Too many WebGPU continuation stages");
            if (await app.waitTask(ticket) !== 1) throw new Error("Failed WebGPU stage " + stages);
            ticket = app.callExport("next");
        }
        if (stages !== 5 || ticket !== 0) throw new Error("Incomplete WebGPU continuation sequence");
        return "Explicit layouts and mapped upload round-trip passed";
    } finally {
        try {
            app.callExport("cleanup");
        } finally {
            app.dispose();
        }
    }
}
