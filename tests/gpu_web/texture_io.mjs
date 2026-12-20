import {instantiate} from "./texture_gpu.mjs";

export async function verify() {
    const app = await instantiate();
    try {
        if (app.run() !== 0) throw new Error("could not initialize texture roundtrip");
        let ticket = app.callExport("start");
        let steps = 0;
        while (ticket > 0) {
            if (++steps > 4) throw new Error("texture roundtrip did not finish");
            let timer;
            try {
                const status = await Promise.race([
                    app.waitTask(ticket),
                    new Promise((_, reject) => {
                        timer = setTimeout(() => reject(new Error("texture task timed out: " + ticket)), 10000);
                    }),
                ]);
                if (status !== 1) throw new Error("texture task failed: " + status);
            } finally {
                clearTimeout(timer);
            }
            ticket = app.callExport("advance");
        }
        if (ticket !== 0 || steps !== 4) throw new Error("texture roundtrip stopped early");
        return "WebGPU large texture roundtrip and alpha conversion passed";
    } finally {
        try {
            app.callExport("cleanup");
        } finally {
            app.dispose();
        }
    }
}
