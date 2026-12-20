/** Checked data transfer for generated npm bindings. Runtime JS executes only here. */
const max = 1024 * 1024;
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", {fatal: true});
function convert(value, t, input, budget, depth = 0) {
  if (--budget.left < 0 || depth > 64) throw new RangeError("npm value exceeds transport limits");
  switch (t.kind) {
    case "string":
      if (typeof value !== "string") break;
      budget.left -= value.length;
      if (budget.left < 0) throw new RangeError("npm string exceeds transfer limit");
      return value;
    case "number":
      if (typeof value !== "number" || !Number.isFinite(value)) break;
      return value;
    case "boolean":
      if (typeof value !== "boolean") break;
      return value;
    case "void":
      if (value !== undefined && value !== null) break;
      return null;
    case "option":
      return value == null ? null : convert(value, t.item, input, budget, depth + 1);
    case "Uint8Array": case "ArrayBuffer": {
      if (!input) {
        const bytes = t.kind === "ArrayBuffer" && value instanceof ArrayBuffer ? new Uint8Array(value) : value;
        if (!(bytes instanceof Uint8Array) || bytes.byteLength > budget.left) break;
        budget.left -= bytes.byteLength;
        return Array.from(bytes);
      }
      if (!Array.isArray(value) || value.length > budget.left ||
          value.some(n => !Number.isInteger(n) || n < 0 || n > 255)) break;
      budget.left -= value.length;
      const bytes = Uint8Array.from(value);
      return t.kind === "ArrayBuffer" ? bytes.buffer : bytes;
    }
    case "array":
      if (!Array.isArray(value) || value.length > budget.left) break;
      return Array.from({length: value.length}, (_, i) => {
        const p = Object.getOwnPropertyDescriptor(value, String(i));
        if (!p || !Object.hasOwn(p, "value")) throw new TypeError("npm arrays cannot contain sparse or accessor entries");
        return convert(p.value, t.item, input, budget, depth + 1);
      });
    case "record": {
      if (!value || typeof value !== "object" || Array.isArray(value)) break;
      const result = Object.create(null);
      for (const f of t.fields) {
        const prop = Object.getOwnPropertyDescriptor(value, f.name);
        if (!prop && f.optional) { if (!input) result[f.name] = null; continue; }
        if (!prop || !Object.hasOwn(prop, "value")) throw new TypeError(`npm record missing data field ${f.name}`);
        if (input && f.optional && prop.value === null) continue;
        result[f.name] = convert(prop.value, f.type, input, budget, depth + 1);
      }
      return result;
    }
  }
  throw new TypeError(`npm value does not match ${t.kind}`);
}

export function checkedOperations(module, items, commonJs = false) {
  const ops = Object.create(null);
  for (const item of items) {
    ops[item.name] = async (...provided) => {
      if (provided.length !== item.args.length) throw new TypeError("npm argument count mismatch");
      const budget = {left: max};
      const args = item.args.map((arg, i) => arg.optional && provided[i] === null
        ? undefined : convert(provided[i], arg.type, true, budget));
      let receiver;
      let value = module;
      for (const key of item.path) {
        receiver = value;
        if (commonJs && receiver === module && key !== "default" && module.default != null && Object.hasOwn(module.default,key)) {
          receiver = module.default;
        }
        if (receiver == null || !Object.hasOwn(receiver, key)) throw new TypeError(`Missing npm export ${item.path.join(".")}`);
        value = receiver[key];
      }
      const result = item.constant ? value : typeof value === "function" ? await Reflect.apply(value, receiver, args) : undefined;
      if (!item.constant && typeof value !== "function") throw new TypeError(`npm export ${item.path.join(".")} is not callable`);
      return convert(result, item.result, false, {left: max});
    };
  }
  return ops;
}

export function registryFunctions(alias, ops) {
  const out = Object.create(null);
  for (const [name, op] of Object.entries(ops)) {
    out[`npm.${alias}.${name}`] = async input => {
      if (!(input instanceof Uint8Array) || input.length > max) throw new RangeError("npm request exceeds 1 MiB");
      const args = JSON.parse(decoder.decode(input));
      if (!Array.isArray(args)) throw new TypeError("npm request is not an argument array");
      const result = encoder.encode(JSON.stringify(await op(...args)));
      if (result.length > max) throw new RangeError("npm result exceeds 1 MiB");
      return result;
    };
  }
  return out;
}
