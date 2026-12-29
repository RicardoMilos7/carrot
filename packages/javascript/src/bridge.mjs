import { statSync, readFileSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { jsonValue, max, PayloadLimit } from './json-value.mjs';

const [modulePath, name, inputPath, outputPath, mode] = process.argv.slice(2);

// Each row is awaited in order. Only explicitly batched calls share module state.
// Encode row bodies independently so one rejected call never shifts later indices.
async function batch(fn, receiver, rows) {
  const segments = [];
  let size = 2;
  for (const row of rows) {
    let code = 0, body = "";
    let value;
    try { value = await Reflect.apply(fn, receiver, row); } catch { code = 1; }
    if (!code) {
      try { body = JSON.stringify(jsonValue(value)); }
      catch (err) { code = err instanceof PayloadLimit ? 3 : 2; }
    }
    const segment = JSON.stringify({code, body});
    size += Buffer.byteLength(segment) + (segments.length ? 1 : 0);
    if (size > max) process.exit(22);
    segments.push(segment);
  }
  return Buffer.from("[" + segments.join(",") + "]");
}

try {
  const size = statSync(inputPath).size;
  if (size > max) throw new RangeError();
  const input = readFileSync(inputPath);
  let args = [input];
  if (mode === 'json' || mode === 'batch') {
    try {
      args = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(input));
      if (!Array.isArray(args)) throw new TypeError();
      if (mode === 'batch') {
        if (args.length > 256 || args.some(row => !Array.isArray(row) || row.length > 64)) throw new TypeError();
      } else if (args.length > 64) throw new TypeError();
      // It is already plain parsed JSON; validate numeric range and depth.
      jsonValue(args);
    } catch {
      process.exit(24);
    }
  }
  const local = await import(pathToFileURL(modulePath).href);
  if (!Object.hasOwn(local, name) || typeof local[name] !== 'function') {
    process.exitCode = 20;
  } else {
    let result = mode === "batch" ? await batch(local[name], local, args) : await local[name](...args);
    if (mode === 'json') {
      try {
        result = Buffer.from(JSON.stringify(jsonValue(result)));
      } catch (error) {
        process.exit(error instanceof PayloadLimit ? 22 : 25);
      }
    }
    if (!(result instanceof Uint8Array)) {
      process.exitCode = 21;
    } else if (result.byteLength > max) {
      process.exitCode = 22;
    } else {
      writeFileSync(outputPath, result, { flag: 'wx' });
    }
  }
} catch {
  process.exitCode = 23;
}
