import {decodeBrowserText} from "../../javascript/browser/interop.mjs";

const validRoles = new Set([
    "region", "group", "button", "checkbox", "radio", "switch", "slider", "progressbar", "img",
    "separator", "tablist", "menu", "tooltip", "dialog", "textbox", "list", "listbox",
    "table", "tree", "combobox", "menuitem", "tab", "menubar", "listitem", "rowgroup",
    "row", "columnheader", "cell", "treeitem", "option", "spinbutton", "menuitemcheckbox",
    "menuitemradio", "heading", "status", "treegrid", "scrollbar",
]);
const maxNodes = 8192;
const roleAliases = {label: "text", progress: "progressbar", image: "img", radiobutton: "radio",
    multiline: "textbox", password: "textbox", canvas: "group", scrollview: "group", splitter: "separator"};
const attr = (node, name, value) => {
    if (value === null || value === undefined || value === "") node.removeAttribute(name);
    else if (node.getAttribute(name) !== String(value)) node.setAttribute(name, String(value));
};

function validNode(node) {
    return node && Number.isInteger(node.id) && node.id > 0 && node.id <= 0x7fff_ffff;
}

/** Mirror a bounded Radish semantic snapshot without inserting untrusted HTML. */
export function createAccessibility(document, dispatch, label) {
    const element = document.createElement("div");
    element.dataset.radishAccessibility = "";
    element.setAttribute("role", "group");
    element.setAttribute("aria-label", label);
    element.style.cssText = "position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%);white-space:nowrap";
    const records = new Map();
    const empty = new Uint8Array();
    let pending = null;
    let active = null;
    let enabled = false;

    function receive(bytes) {
        const snapshot = JSON.parse(decodeBrowserText(bytes));
        if (!snapshot || !Array.isArray(snapshot.nodes) || snapshot.nodes.length > maxNodes) {
            throw new RangeError("Invalid Radish browser accessibility snapshot");
        }
        pending = snapshot;
        return empty;
    }

    function apply() {
        if (pending === null) return false;
        const {nodes, editing} = pending;
        pending = null;
        const ids = new Set();
        const ordered = [];
        active = null;
        enabled = editing === true;
        for (const n of nodes) {
            if (!validNode(n) || ids.has(n.id)) continue;
            ids.add(n.id);
            let record = records.get(n.id);
            if (!record) {
                const child = document.createElement("div");
                const content = document.createElement("span");
                child.append(content);
                child.dataset.radishAccessId = String(n.id);
                record = {child, content};
                records.set(n.id, record);
            }
            record.data = n;
            ordered.push(record);
            if (n.focused === true) active = n;
            const {child, content} = record;
            let role = roleAliases[n.role] ?? n.role;
            if (!validRoles.has(role)) role = null;
            attr(child, "role", role);
            attr(child, "aria-label", role === null ? null : n.name);
            attr(child, "aria-description", n.description);
            attr(child, "aria-disabled", n.enabled === false ? "true" : null);
            attr(child, "aria-checked", typeof n.checked === "boolean" ? n.checked : null);
            attr(child, "aria-selected", typeof n.selected === "boolean" ? n.selected : null);
            attr(child, "aria-expanded", typeof n.expanded === "boolean" ? n.expanded : null);
            attr(child, "aria-level", Number.isFinite(n.level) ? n.level : null);
            attr(child, "aria-rowcount", Number.isInteger(n.rowCount) ? n.rowCount : null);
            attr(child, "aria-rowindex", Number.isInteger(n.rowIndex) ? n.rowIndex : null);
            attr(child, "aria-live", n.live ? "polite" : null);
            attr(child, "aria-valuenow", Number.isFinite(n.number) ? n.number : null);
            attr(child, "aria-valuemin", Number.isFinite(n.minimum) ? n.minimum : null);
            attr(child, "aria-valuemax", Number.isFinite(n.maximum) ? n.maximum : null);
            attr(child, "aria-valuetext", Number.isFinite(n.number) ? n.value : null);
            attr(child, "aria-multiline", role === "textbox" && n.multiline === true ? "true" : null);
            attr(child, "tabindex", n.canFocus === true && n.enabled !== false ? "-1" : null);
            attr(child, "data-radish-focused", n.focused === true ? "true" : null);
            attr(child, "data-radish-bounds", [n.x, n.y, n.width, n.height].every(Number.isFinite)
                ? [n.x, n.y, n.width, n.height].join(",") : null);
            const value = typeof n.value === "string" ? n.value : "";
            const name = typeof n.name === "string" ? n.name : "";
            attr(child, "data-radish-value", value);
            const text = role === null ? (name || value) : role === "textbox" ? value : "";
            if (content.textContent !== text) content.textContent = text;
        }
        for (const [id, r] of records) {
            if (ids.has(id)) continue;
            r.child.remove();
            records.delete(id);
        }

        // Snapshots are pre-order, so only accept a parent already reached.
        // This rejects cycles/forward references independently of the guest.
        const placed = new Set();
        const siblings = new Map();
        for (const r of ordered) {
            const parent = placed.has(r.data.parent) ? records.get(r.data.parent)?.child : element;
            const previous = siblings.get(parent);
            const before = previous ? previous.nextSibling : (parent === element ? parent.firstChild : parent.firstChild?.nextSibling);
            if (before !== r.child) parent.insertBefore(r.child, before ?? null);
            siblings.set(parent, r.child);
            placed.add(r.data.id);
        }
        return true;
    }

    let actionWhileFocused = false;
    function focused(event) {
        const node = records.get(Number(event.target?.dataset?.radishAccessId))?.data;
        if (!node?.canFocus || node.enabled === false) return;
        actionWhileFocused = true;
        try { dispatch(15, 0, 0, node.id, 0); } finally { actionWhileFocused = false; }
    }

    function activated(event) {
        const node = records.get(Number(event.target?.closest?.("[data-radish-access-id]")?.dataset.radishAccessId))?.data;
        if (!node?.canActivate || node.enabled === false) return;
        dispatch(16, 0, 0, node.id, 0);
        event.preventDefault();
    }

    function keyboard(event) {
        const node = records.get(Number(event.target?.dataset?.radishAccessId))?.data;
        if (node?.enabled === false) return;
        if (node?.canActivate && (event.key === "Enter" || event.key === " ")) {
            dispatch(16, 0, 0, node.id, 0);
            event.preventDefault();
        } else if (node?.canSetNumber && Number.isFinite(node.number)) {
            const direction = {ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1}[event.key];
            if (direction === undefined) return;
            let value = node.number + direction * (node.step || 1);
            if (Number.isFinite(node.minimum)) value = Math.max(value, node.minimum);
            if (Number.isFinite(node.maximum)) value = Math.min(value, node.maximum);
            dispatch(17, value, 0, node.id, 0);
            event.preventDefault();
        }
    }

    element.addEventListener("focusin", focused);
    element.addEventListener("click", activated);
    element.addEventListener("keydown", keyboard);
    return {
        element, receive, apply,
        get editing() { return enabled; },
        get focused() { return active; },
        get handlingFocus() { return actionWhileFocused; },
        get focusable() { return [...records.values()].map(r => r.data).filter(n => n.canFocus && n.enabled !== false); },
        clear() {
            element.remove();
            records.clear();
            pending = null;
            active = null;
            enabled = false;
        },
    };
}
