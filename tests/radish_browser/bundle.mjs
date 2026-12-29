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
        return "Standalone counter bundle incremented";
    } finally { frame.remove(); }
}
