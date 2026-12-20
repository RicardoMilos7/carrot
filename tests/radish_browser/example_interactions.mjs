/** Drive the compiled gallery apps through the host's public DOM/IME surfaces. */
export async function verifyExample(id, card, { semantic, until }) {
    const doc = card.ownerDocument;
    const win = doc.defaultView;
    const node = (name, role) => {
        if (!role) return semantic(card, name);
        return [...card.querySelectorAll(`[role="${role}"][data-radish-access-id]`)]
            .find(item => (item.getAttribute("aria-label") ?? item.textContent) === name);
    };
    const seen = (name, role) => until(`${id}: ${name}`, () => node(name, role));
    const gone = (name, role) => until(`${id}: ${name} removed`, () => !node(name, role));
    const click = async (name, role) => (await seen(name, role)).click();
    const value = (name, text) => until(`${id}: field ${name} has expected text`,
        () => node(name, "textbox")?.dataset.radishValue === text);
    const text = async (name, payload) => {
        const input = await seen(name, "textbox");
        input.focus();
        const editor = await until(`${id}: browser text editor focused`,
            () => doc.activeElement?.hasAttribute("data-radish-ime") && doc.activeElement);
        editor.dispatchEvent(new win.InputEvent("beforeinput", {
            inputType: "insertText", data: payload, bubbles: true, cancelable: true,
        }));
        return editor;
    };
    const putDescriptorBack = (object, key, original) => {
        if (original) Object.defineProperty(object, key, original);
        else delete object[key];
    };

    switch (id) {
        case "peaks":
        case "loom": {
            const canvas = card.querySelector("canvas");
            const before = canvas.toDataURL();
            await click(id === "peaks" ? "Night" : "Inks", "button");
            await until(id + " palette changed", () => canvas.toDataURL() !== before);
            await click(id === "peaks" ? "Dusk" : "Reset", "button");
            await until(id + " palette restored", () => canvas.toDataURL() === before);
            break;
        }
        case "counter":
            // Restart and original click are checked by the gallery runner.
            break;
        case "asset-studio":
            await seen("Illustration of the orchard at sunset", "img");
            await seen("Signal pulse icon", "img");
            await seen("One catalog, two render paths");
            await click("Dark palette", "button");
            await seen("Light palette", "button");
            await click("Light palette", "button");
            await seen("Dark palette", "button");
            break;
        case "form-validation": {
            await click("Save", "button");
            await seen("Enter a display name.");
            await text("Display name", "Nöë");
            await value("Display name", "Nöë");
            await click("Save", "button");
            await seen("Saved as Nöë");
            await gone("Enter a display name.");
            break;
        }
        case "layout-and-styling":
            await click("Filter crops", "button");
            await seen("Filter by harvest stage", "dialog");
            await click("Growing", "radio");
            await click("Cancel", "button");
            await gone("Filter by harvest stage", "dialog");
            await seen("French Breakfast");
            await click("Filter crops", "button");
            await click("Growing", "radio");
            await click("Apply", "button");
            await gone("French Breakfast");
            await seen("Nantes carrot");
            break;
        case "screen-stack":
            await click("Open French Breakfast", "button");
            await text("Planting note", "Bed 04 🌱");
            await value("Planting note", "Bed 04 🌱");
            await click("Preview note", "button");
            await seen("Bed 04 🌱");
            await click("Compare variety", "button");
            await seen("Cherry Belle");
            await click("Back to draft", "button");
            await value("Planting note", "Bed 04 🌱");
            break;
        case "persisted-tasks": {
            const checkbox = await seen("Test UI", "checkbox");
            const checked = checkbox.getAttribute("aria-checked");
            await click("Test UI", "checkbox");
            await until("task checked state toggled", () => node("Test UI", "checkbox")?.getAttribute("aria-checked") ===
                (checked === "true" ? "false" : "true"));
            await text("Next task", "Water sprouts");
            await click("Add task", "button");
            await seen("Water sprouts", "checkbox");
            await seen("Saved to this browser.");
            const key = `carrot.radish.demo.v1.${doc.location.pathname}:persisted-tasks`;
            const saved = JSON.parse(win.localStorage.getItem(key));
            assert(saved.some(item => item.name === "Water sprouts"), "Task was rendered but not persisted");
            win.localStorage.removeItem(key);
            break;
        }
        case "undo-notices":
            await click("Remove Wash the radishes", "button");
            await seen("Task removed");
            await gone("Wash the radishes");
            await click("Undo: Task removed", "button");
            await seen("Wash the radishes");
            await gone("Task removed");
            break;
        case "delivery-calendar":
            await click("Calendar", "button");
            await seen("Choose a delivery date", "dialog");
            await click("2026-12-18", "cell");
            await seen("Delivery saved for 2026-12-18");
            await gone("Choose a delivery date", "dialog");
            break;
        case "chart-canvas":
            await seen("376 kg harvested  /  367 kg target");
            await click("Jan – Jun", "button");
            await seen("293 kg harvested  /  292 kg target");
            break;
        case "local-draft": {
            const key = `carrot.radish.demo.v1.${doc.location.pathname}:local-draft`;
            await click("Clear saved draft", "button");
            await seen("Cleared the saved draft.");
            await text("Planting note", "Remember the shade cloth.");
            await click("Save on this device", "button");
            await seen("Saved. Reload to restore it.");
            assert(win.localStorage.getItem(key) === "Remember the shade cloth.", "Draft was not saved to localStorage");
            await click("Clear saved draft", "button");
            await seen("Cleared the saved draft.");
            assert(win.localStorage.getItem(key) === "", "Draft was not removed");
            break;
        }
        case "clipboard-notes": {
            // Drive the real guest/host path; permission prompts vary across
            // headless browsers, so inject just the platform clipboard seam.
            const original = Object.getOwnPropertyDescriptor(win.navigator, "clipboard");
            let copied;
            try {
                Object.defineProperty(win.navigator, "clipboard", {configurable: true, value: {
                    async writeText(value) { copied = value; },
                }});
                await click("Copy to clipboard", "button");
                await seen("Copied.");
                assert(copied === "Sow radishes every two weeks.", "Clipboard did not receive the guest text");
                Object.defineProperty(win.navigator, "clipboard", {configurable: true, value: {
                    async writeText() { throw new Error("Permission denied in the test"); },
                }});
                await click("Copy to clipboard", "button");
                await seen("The browser denied clipboard access.");
            } finally { putDescriptorBack(win.navigator, "clipboard", original); }
            break;
        }
        case "sprite-editor": {
            // Feed a real PNG as though a user picked a file. Bypass only
            // the OS dialog, not the WebAssembly decoder or download handler.
            const surface = doc.createElement("canvas");
            surface.width = 32;
            surface.height = 32;
            const context = surface.getContext("2d");
            context.fillStyle = "#35a997";
            context.fillRect(0, 0, 32, 32);
            const blob = await new Promise(resolve => surface.toBlob(resolve, "image/png"));
            const files = new win.DataTransfer();
            files.items.add(new win.File([blob], "sprite-test.png", {type: "image/png"}));
            const inputPrototype = win.HTMLInputElement.prototype;
            const anchorPrototype = win.HTMLAnchorElement.prototype;
            const pickerDescriptor = Object.getOwnPropertyDescriptor(inputPrototype, "showPicker");
            const clickDescriptor = Object.getOwnPropertyDescriptor(anchorPrototype, "click");
            const anchorClick = anchorPrototype.click;
            let downloaded;
            try {
                Object.defineProperty(inputPrototype, "showPicker", {configurable: true, value() {
                    this.files = files.files;
                    this.dispatchEvent(new win.Event("change"));
                }});
                Object.defineProperty(anchorPrototype, "click", {configurable: true, value() {
                    if (this.download !== "radish-sprite.png") return anchorClick.call(this);
                    downloaded = win.fetch(this.href).then(response => response.arrayBuffer());
                }});
                await click("Choose PNG", "button");
                await seen("Imported 32 × 32 PNG.");
                await click("Download PNG", "button");
                await seen("PNG download requested.");
                const contents = new Uint8Array(await downloaded);
                assert(contents.length > 32 && contents[0] === 137 && contents[1] === 80 && contents[2] === 78 &&
                    contents[3] === 71 && contents[19] === 32 && contents[23] === 32,
                "The app did not download a 32 × 32 PNG");
                const image = await win.createImageBitmap(new win.Blob([contents], {type: "image/png"}));
                context.drawImage(image, 0, 0);
                assert(context.getImageData(13, 17, 1, 1).data.toString() === "53,169,151,255",
                    "Downloaded PNG did not preserve the imported pixel");
                image.close();
                await click("Undo", "button");
                await seen("Undid the last change.");
            } finally {
                putDescriptorBack(inputPrototype, "showPicker", pickerDescriptor);
                putDescriptorBack(anchorPrototype, "click", clickDescriptor);
            }
            break;
        }
        default:
            throw new Error(`The live gallery has no interaction check for ${id}`);
    }
}

function assert(condition, message) {
    if (!condition) throw new Error(message);
}
