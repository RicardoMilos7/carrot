// Isolated static bundle: no compiler tree or fallback host modules to import.
export async function verify() {
    const frame = document.createElement("iframe");
    frame.style.cssText = "width:640px;height:400px";
    frame.src = "./site/index.html";
    document.body.append(frame);
    const button = async (label) => {
        for (let i=0; i<500; i++) {
            const found=frame.contentDocument?.querySelector('[role="button"][aria-label="'+label+'"]');
            if (found) return found;
            await new Promise(resolve => setTimeout(resolve, 10));
        }
        throw new Error("Missing " + label + ": " + frame.contentDocument?.body.innerText);
    };
    try {
        const first=await button("Count: 0");
        const [x,y,w,h]=first.getAttribute("data-radish-bounds").split(",").map(Number);
        const canvas=frame.contentDocument.querySelector("canvas");
        const box=canvas.getBoundingClientRect();
        for (const type of ["pointerdown","pointerup"]) {
            canvas.dispatchEvent(new frame.contentWindow.PointerEvent(type,{bubbles:true,cancelable:true,
                pointerId:1,isPrimary:true,pointerType:"mouse",button:0,buttons:type==="pointerdown"?1:0,
                clientX:box.left+x+w/2,clientY:box.top+y+h/2}));
        }
        await button("Count: 1");
        await checkIdle();
        return "Standalone counter bundle incremented";
    } finally { frame.remove(); }
}

async function checkIdle() {
    const {mountRadish} = await import("./site/packages/radish/browser/host.mjs");
    const loader = await import("./site/app.mjs");
    const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
    const canvas = document.createElement("canvas");
    document.body.append(canvas);
    let calls = 0, sizeCalls = 0;
    const wrapped = {async instantiate(...args) {
        const instance = await loader.instantiate(...args);
        return {...instance, callExport(name, ...args) {
            if (name === "radish_web_frame") ++calls;
            if (name === "radish_web_resize") ++sizeCalls;
            return instance.callExport(name, ...args);
        }};
    }};
    const handle = await mountRadish({canvas, module:wrapped, renderer:"canvas2d"});
    try {
        await wait(200);
        const initial = calls;
        await wait(350);
        if (!initial || calls !== initial) throw Error("static Wasm app did not park: " + initial + " -> " + calls);
        const button = document.querySelector('[role="button"][aria-label="Count: 0"]');
        if (!button) throw Error("no idle counter");
        button.click();
        await wait(120);
        if (!document.querySelector('[role="button"][aria-label="Count: 1"]') || calls <= initial)
            throw Error("parked app did not process accessibility input");
        const sizes = sizeCalls;
        canvas.style.width = "275px";
        await wait(120);
        if (sizeCalls <= sizes) throw Error("parked app did not wake for resize");
        canvas.remove();
        await wait(30);
        if (!handle.closed) throw Error("parked, detached app was not cleaned up");
    } finally { handle.dispose(); canvas.remove(); }
}
