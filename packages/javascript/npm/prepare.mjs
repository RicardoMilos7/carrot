/** Internal argv-only npm preparation tool. Input and output are private JSON files. */
import { readFile, mkdir, writeFile, lstat, readdir, realpath } from "node:fs/promises";
import { dirname, join, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { version as semver } from "./semver.mjs";
import { declarations, declarationName, carrotBindings } from "./bindings.mjs";
import { Registry, archivePath, resolveNpm, readLock, encodeLock, packageName, materializeNpm } from "./registry.mjs";

const decoder = new TextDecoder("utf-8", {fatal: true});
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const own = (o,k) => Object.hasOwn(o,k) ? o[k] : undefined;
// npm tar entries and import URLs are slash-delimited even when extraction
// uses Windows filesystem paths. Encode segments, never their delimiters.
export function archiveSpecifier(path) {
  return archivePath(path).split("/").map(encodeURIComponent).join("/");
}
const hash = body => createHash("sha256").update(body).digest("hex");
const MAX_JS = 2 * 1024 * 1024;

function choose(value, conditions) {
  if (typeof value === "string") return value;
  if (!object(value)) return null;
  // Conditional export order is significant; exports JSON preserves it.
  for (const [name, item] of Object.entries(value)) {
    if (conditions.has(name)) {
      const match = choose(item, conditions);
      if (match) return match;
    }
  }
  return null;
}

function exportValue(manifest, subpath, conditions) {
  const table = manifest.exports;
  if (table === undefined) return null;
  if (object(table) && Object.keys(table).some(k => k.startsWith("."))) {
    if (Object.hasOwn(table, subpath)) return choose(table[subpath], conditions);
    // Restricted Node exports patterns: an exact subpath wins; otherwise the
    // longest prefix and then the longest key selects one substitution.
    const patterns = Object.keys(table).filter(pattern => pattern.startsWith("./") && pattern.split("*").length === 2)
      .sort((a,b) => b.indexOf("*") - a.indexOf("*") || b.length - a.length);
    for (const pattern of patterns) {
      const [prefix,suffix] = pattern.split("*");
      if (!subpath.startsWith(prefix) || !subpath.endsWith(suffix) || subpath.length <= prefix.length + suffix.length) continue;
      const value = choose(table[pattern],conditions);
      if (!value) return null;
      const capture = subpath.slice(prefix.length,subpath.length - suffix.length);
      return value.replaceAll("*",capture);
    }
    return null;
  }
  return subpath === "." ? choose(table, conditions) : null;
}

function archiveFile(name, files, kind, extensions = []) {
  if (typeof name !== "string") throw new Error(`Cannot find npm ${kind} entry`);
  if (name.startsWith("./")) name = name.slice(2);
  archivePath(name);
  for (const path of [name, ...extensions.map(ext => name + ext)]) if (files.has(path)) return path;
  throw new Error(`npm ${kind} entry not found: ${name}`);
}

function sourceEntry(record, subpath, browser) {
  const {manifest: m, files} = record;
  const conditions = new Set(browser ? ["browser", "import", "default"] : ["node", "import", "require", "default"]);
  let name = exportValue(m, subpath, conditions);
  if (!name && m.exports !== undefined) throw new Error(`No supported npm export for ${subpath}`);
  if (!name) {
    name = subpath !== "." ? subpath : browser ?
      (typeof m.browser === "string" ? m.browser : m.module ?? m.main ?? "index.js") : m.main ?? "index.js";
  }
  return archiveFile(name, files, "JavaScript", [".js", ".mjs", "/index.js"]);
}

function definitionEntry(record, subpath, jsEntry, browser) {
  const {manifest: m, files} = record;
  const exported = exportValue(m, subpath, new Set(browser ? ["types","browser","import","default"] : ["types","node","import","require","default"]));
  const manifest = subpath === "." ? (m.types ?? m.typings) : null;
  const declared = name => typeof name === "string" && /\.d\.[mc]?ts$/.test(name);
  const sibling = entry => typeof entry === "string" ? [
    entry.replace(/\.mjs$/i,".d.mts").replace(/\.cjs$/i,".d.cts"),
    entry.replace(/\.[mc]?js$/i,".d.ts"),
  ].filter(declared) : [];
  const candidates = [
    ...(declared(exported) ? [exported] : []),
    ...(manifest ? (declared(manifest) ? [manifest] : [manifest + ".d.ts", manifest + "/index.d.ts"]) : []),
    ...(subpath !== "." ? [subpath.slice(2) + ".d.ts"] : []),
    ...sibling(exported), ...sibling(jsEntry),
    ...(subpath === "." ? ["index.d.ts"] : []),
  ];
  for (const file of candidates) {
    if (!declared(file)) continue;
    try { return archiveFile(file, files, "TypeScript"); }
    catch (e) { if (!e.message.startsWith("npm TypeScript entry not found:")) throw e; }
  }
  return null;
}

// Follow relative TypeScript re-exports within the checksum-verified package.
// This pass does not resolve ambient modules, conditional types or imports
// speculating about declarations in another package.
function declarationClosure(first, files) {
  const parsed = new Map();
  const seen = new Set();
  let bytes = 0;
  function scan(path, depth = 0) {
    if (depth > 32 || parsed.size > 256) throw new Error("npm TypeScript reexports exceed the scanning limit");
    if (seen.has(path)) return {items:[],records:[],types:new Map(),classes:[],notes:[`${path}: cyclic TypeScript declaration skipped`]};
    if (parsed.has(path)) return parsed.get(path);
    seen.add(path);
    const body = files.get(path);
    bytes += body.length;
    if (bytes > 16 * 1024 * 1024) throw new Error("npm TypeScript declarations exceed the size limit");
    const resolutionNotes = [];
    function nestedType({token,line},context) {
      const specifier = token && token.slice(1,-1);
      if (!token || !/^['"]/.test(token) || !/^\.\.?\//.test(specifier) || /[\\%?#]/.test(specifier)) {
        resolutionNotes.push(`${path}:${line}: unresolved external TypeScript ${context}`);
        return null;
      }
      const local = posix.resolve("/package", posix.dirname(path), specifier);
      const rel = posix.relative("/package", local);
      try { archivePath(rel); } catch { resolutionNotes.push(`${path}:${line}: unsafe TypeScript ${context} path`); return null; }
      const want = [rel.replace(/\.mjs$/, ".d.mts").replace(/\.cjs$/, ".d.cts"),
        rel.replace(/\.[mc]?js$/, ".d.ts"), rel + ".d.ts", rel + "/index.d.ts"]
        .find(file => /\.d\.[mc]?ts$/.test(file) && files.has(file));
      if (!want) { resolutionNotes.push(`${path}:${line}: missing TypeScript ${context} ${specifier}`); return null; }
      return scan(want,depth+1);
    }
    const current = declarations(decoder.decode(body), {path,resolveTypes: imports => {
      const linked = new Map(), linkedClasses = new Map(), layouts = new Map(), distinct = new Set(), duplicate = new Set();
      function visit(type) {
        if (type.kind === "record") {
          const key = type.origin.file + ":" + type.origin.line + ":" + type.origin.column;
          if (layouts.has(type.name) && layouts.get(type.name) !== key) distinct.add(type.name);
          else layouts.set(type.name,key);
          for (const field of type.fields) visit(field.type);
        } else if (type.item) visit(type.item);
      }
      for (const descriptor of imports) {
        const nested = nestedType(descriptor,"import");
        if (!nested) continue;
        for (const [exported,local] of descriptor.names) {
          const cls = nested.classes.find(candidate => candidate.slot === exported);
          if (cls) {
            if (linkedClasses.has(local)) linkedClasses.set(local,null);
            else linkedClasses.set(local,cls);
          }
          const type = nested.types.get(exported);
          if (!type) continue;
          if (linked.has(local)) duplicate.add(local);
          visit(type);
          linked.set(local,type);
        }
      }
      const conflicts = type => type.kind === "record" ? distinct.has(type.name) || type.fields.some(field => conflicts(field.type)) :
        type.item ? conflicts(type.item) : false;
      for (const [name,value] of linked) if (duplicate.has(name) || conflicts(value)) {
        resolutionNotes.push(`${path}: colliding imported TypeScript type ${name} skipped`);
        linked.delete(name);
      }
      return {linked,linkedClasses};
    }});
    const names = new Map(current.items.map(item => [item.name, item]));
    const records = new Map(current.records.map(r => [r.name, r]));
    const localTypes = new Set(current.types.keys());
    const classNames = new Map(current.classes.map(cls => [cls.name,cls]));
    const localClasses = new Set(classNames.keys());
    const collisions = new Set(), conflictingTypes = new Set();
    for (const descriptor of current.reexports) {
      const {names:members,line,typeOnly} = descriptor;
      const nested = nestedType(descriptor,"reexport");
      if (!nested) continue;
      current.notes.push(...nested.notes);
      for (const record of nested.records) {
        const existing = records.get(record.name);
        if (existing && JSON.stringify(existing) !== JSON.stringify(record)) collisions.add(record.name);
        else records.set(record.name, record);
      }
      const exports = new Map();
      for (const item of nested.items) {
        if (item.path.length !== 1) continue;
        const key = item.path[0];
        if (!exports.has(key)) exports.set(key,[]);
        exports.get(key).push(item);
      }
      const selected = members ?? [...new Set([...exports.keys(),...nested.types.keys(),...nested.classes.map(cls => cls.slot)])].filter(name => name !== "default").map(name => [name,name]);
      for (const [original,alias] of selected) {
        if (!typeOnly && !localClasses.has(alias)) {
          const cls = nested.classes.find(entry => entry.slot === original);
          const name = declarationName(alias);
          if (cls && name && name.length <= 72 && !["NpmPending","npm_entry_path"].includes(name)) {
            if (classNames.has(name)) {
              classNames.set(name,null);
              current.notes.push(`${path}:${line}: ambiguous browser class reexport ${alias} skipped`);
            } else classNames.set(name,{...cls,name,slot:alias});
          }
        }
        const type = nested.types.get(original);
        if (!localTypes.has(alias) && type) {
          if (current.types.has(alias) && JSON.stringify(current.types.get(alias)) !== JSON.stringify(type)) conflictingTypes.add(alias);
          else current.types.set(alias,type);
        }
        for (const binding of typeOnly ? [] : exports.get(original) ?? []) {
          const name = declarationName(binding.suffix ? alias + "_" + binding.suffix : alias);
          if (!name || name.length > 128 || ["npm_entry_path", "NpmPending", "poll_npm_ticket"].includes(name)) continue;
          if (names.has(name)) {
            current.notes.push(`${path}:${line}: duplicate TypeScript reexport ${alias} skipped`);
            // Do not guess which value an ambiguous star import denotes.
            if (!current.items.some(local => local.name === name)) names.set(name, null);
          } else names.set(name, {...binding,name,path:[alias]});
        }
      }
      if (names.size > 2048) throw new Error("npm TypeScript reexports exceed binding limit");
    }
    const overlaps = type => type.kind === "record" ? collisions.has(type.name) || type.fields.some(field => overlaps(field.type)) :
      type.item ? overlaps(type.item) : false;
    current.items = [...names.values()].filter(item => item && !overlaps(item.result) && !item.args.some(arg => overlaps(arg.type)));
    current.records = [...records.values()].filter(type => !overlaps(type));
    const occupied = new Set([...current.items.map(item => item.name),...current.records.map(record => declarationName(record.name))]);
    current.classes = [...classNames.values()].filter(cls => {
      if (!cls || occupied.has(cls.name) || occupied.has(cls.name + "Pending") || occupied.has(cls.name + "Handle") || cls.construct.some(arg => overlaps(arg.type))
          || cls.methods.some(method => overlaps(method.result) || method.args.some(arg => overlaps(arg.type)))) return false;
      occupied.add(cls.name);
      occupied.add(cls.name+"Pending");
      occupied.add(cls.name+"Handle");
      return true;
    });
    for (const [name,type] of current.types) if (conflictingTypes.has(name) || overlaps(type)) current.types.delete(name);
    current.notes.push(...resolutionNotes);
    for (const collision of collisions) current.notes.push(`${path}: colliding TypeScript record ${collision} skipped`);
    current.notes = [...new Set(current.notes)].sort().slice(0, 2048);
    seen.delete(path);
    parsed.set(path,current);
    return current;
  }
  return scan(first);
}

function typesRoot(option) {
  if (typeof option !== "string") return null;
  const at = option.lastIndexOf("@");
  if (at < 1 || !semver(option.slice(at + 1))) throw new Error("npm types must be a pinned package@version");
  return [packageName(option.slice(0, at)), option.slice(at + 1)];
}

// First-tier browser packages are freestanding ESM. Inspect all local
// imports statically; reject CommonJS, builtins, dynamic imports and bare
// imports rather than quietly relying on Node or the embedding page.
function browserModules(entry, record) {
  const found = new Set(), pending = [entry];
  const {files, manifest} = record;
  while (pending.length) {
    const file = pending.pop();
    if (found.has(file)) continue;
    if (!/\.mjs$/i.test(file) && !(/\.js$/i.test(file) && manifest.type === "module")) {
      throw new Error(`npm browser requires ESM: ${file}`);
    }
    const raw = files.get(file);
    if (!raw || raw.length > MAX_JS) throw new Error(`Invalid npm browser module: ${file}`);
    const src = decoder.decode(raw);
    // String/comment-aware tokens: imports must be literal and unambiguous.
    const re = /\/\*[^]*?\*\/|\/\/[^\n]*|"(?:[^"\\]|\\[^])*"|'(?:[^'\\]|\\[^])*'|`(?:[^`\\]|\\[^])*`|[A-Za-z_$][\w$]*|[^\s]/g;
    const tokens = [];
    for (const m of src.matchAll(re)) {
      if (!m[0].startsWith("//") && !m[0].startsWith("/*")) tokens.push(m[0]);
      if (tokens.length > 200_000) throw new Error(`npm browser module has too many tokens: ${file}`);
    }
    for (let i = 0; i < tokens.length; i++) {
      const word = tokens[i], after = tokens[i + 1];
      if (word === "require" && after === "(" || word === "import" && after === "(") {
        throw new Error(`npm browser module uses an unsupported host or dynamic import: ${file}`);
      }
      if (word !== "from" && (word !== "import" || !/^['"]/.test(after ?? ""))) continue;
      if (!/^['"]/.test(after ?? "")) continue;
      const specifier = after.slice(1, -1);
      if (!/^\.\.?\//.test(specifier) || /[\\%?#]/.test(specifier)) {
        throw new Error(`npm browser module requires an explicit bundler or uses a Node builtin: ${specifier}`);
      }
      const local = posix.resolve("/package", posix.dirname(file), specifier);
      const path = posix.relative("/package", local);
      archivePath(path);
      pending.push(path);
    }
    found.add(file);
  }
  return [...found].sort();
}

async function ensureDir(path) {
  try { await mkdir(path, {mode: 0o700}); }
  catch (e) { if (e.code !== "EEXIST") throw e; }
  if (!(await lstat(path)).isDirectory()) throw new Error(`Not a plain npm cache directory: ${path}`);
}

async function checkTree(root, expected) {
  if (!(await lstat(root)).isDirectory()) throw new Error("npm cache is not a plain directory");
  const dirs = new Set([""]);
  for (const name of expected.keys()) {
    let parent = name.split("/").slice(0, -1);
    while (parent.length) {
      dirs.add(parent.join("/"));
      parent.pop();
    }
  }
  let files = 0;
  for (const dir of dirs) {
    for (const entry of await readdir(join(root, dir), {withFileTypes: true})) {
      const relative = dir ? `${dir}/${entry.name}` : entry.name;
      if (entry.isDirectory() && dirs.has(relative)) continue;
      const bytes = expected.get(relative), path = join(root, relative);
      if (!entry.isFile() || !bytes || (await lstat(path)).size !== bytes.length || !bytes.equals(await readFile(path))) {
        throw new Error(`Cached npm tree content changed: ${relative}`);
      }
      files++;
    }
  }
  if (files !== expected.size) throw new Error("Cached npm tree is missing verified files");
}

async function ensureExact(path, body) {
  try { await writeFile(path, body, {flag: "wx", mode: 0o600}); }
  catch (e) {
    if (e.code !== "EEXIST") throw e;
    const checked = await lstat(path);
    if (!checked.isFile() || checked.size !== Buffer.byteLength(body) || !Buffer.from(body).equals(await readFile(path))) throw new Error(`npm generated cache content has changed: ${path}`);
  }
}

export async function prepare(request, out) {
  const {alias, package: name, version, target, locked, offline} = request;
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(alias)) throw new Error("Invalid npm Carrot module alias");
  packageName(name);
  const browser = target === "wasm32-browser" || target === "wasm32-unknown-unknown";
  if (target.startsWith("wasm32") && !browser) throw new Error("npm needs a JavaScript host; wasm32-wasi is unsupported");
  const registry = new Registry(request.options.registry, {offline});
  const sub = request.options.export ?? ".";
  if (sub !== "." && (!sub.startsWith("./") || !archivePath(sub.slice(2)))) throw new Error("Expected an exact npm export subpath");
  let typed = typesRoot(request.options.types);
  const roots = [[name, version], ...(typed ? [typed] : [])];
  const cache = resolve(request.artifacts);
  const typeName = name.startsWith("@types/") ? null : "@types/" + name.replace(/^@/, "").replace("/", "__");
  function needsTypes(records) {
    if (typed || request.options.types === false || !typeName || typeName.length > 214 || sub !== ".") return null;
    const pkg = records.get("node_modules/" + name);
    if (!pkg || definitionEntry(pkg, sub, sourceEntry(pkg, sub, browser), browser)) return null;
    return semver(pkg.manifest.version)?.core[0];
  }
  let graph;
  if (request.previous.length) {
    // Committed graphs are immutable until the user explicitly updates them.
    // In particular a missing cache should never silently upgrade versions.
    graph = await readLock(request.previous, records => {
      const major = needsTypes(records);
      const candidate = records.get("node_modules/" + typeName);
      if (major != null && candidate && semver(candidate.manifest.version)?.core[0] === major) {
        typed = [typeName, candidate.manifest.version];
        return [...roots,typed];
      }
      return roots;
    }, cache, registry);
  } else {
    if (locked) throw new Error("npm dependency has no lock entry");
    graph = await resolveNpm(registry, roots, cache, {extraRoots: async records => {
      const major = needsTypes(records);
      if (major == null || registry.offline && registry.base.protocol !== "file:") return [];
      try {
        const candidate = await registry.select(typeName, `${major}.x`);
        typed = [typeName, candidate.version];
        return [typed];
      } catch (e) {
        if (["NPM_NOT_FOUND", "NPM_NO_VERSION", "ENOENT"].includes(e.code)) return [];
        throw e;
      }
    }});
  }
  const lock = encodeLock(graph);
  const source = graph.get("node_modules/" + name);
  if (!source) throw new Error("npm root is absent from resolved graph");
  const entry = sourceEntry(source, sub, browser);
  const defs = typed ? graph.get("node_modules/" + typed[0]) : source;
  const dts = definitionEntry(defs, typed ? "." : sub, typed ? null : entry, browser);
  const bindings = dts ? declarationClosure(dts, defs.files) :
    {items: [], records: [], notes: [`${name}: no TypeScript declarations; specify a pinned types package if available`]};
  const stamp = createHash("sha256").update(JSON.stringify([
    "npm-v1", lock, alias, target, sub, typed,
    ...(await Promise.all(["prepare.mjs", "adapter.mjs", "bindings.mjs", "registry.mjs", "semver.mjs"]
      .map(async path => createHash("sha256").update(await readFile(new URL(path, import.meta.url))).digest("hex")))),
  ])).digest("hex");
  await mkdir(resolve(out), {recursive: true, mode: 0o700});
  const dest = resolve(out, stamp);
  await ensureDir(dest);
  // Always make a private, revalidated native module tree. Reusing the exact
  // path below is safe only after checking every generated file byte-for-byte.
  if (!browser && request.build) {
    try { await materializeNpm(graph, join(dest, "modules")); }
    catch (e) {
      if (!String(e.message).startsWith("npm tree already exists:")) throw e;
      const expected = new Map();
      for (const [slot, record] of graph)
        for (const [name, bytes] of record.files) expected.set(`${slot}/${name}`, bytes);
      await checkTree(join(dest, "modules"), expected);
    }
  }
  let browserAdapter = null;
  if (browser && (bindings.items.length || bindings.classes?.length)) {
    const files = browserModules(entry, source);
    if (request.build) {
      browserAdapter = join(dest, "browser", "adapter.mjs");
      const runtime = dirname(browserAdapter);
      await ensureDir(runtime);
      const copy = new Map(files.map(file => [`module/${file}`, source.files.get(file)]));
      // Treat the copied .js files as modules in Node as well as browser HTTP.
      copy.set("module/package.json", Buffer.from('{"type":"module"}\n'));
      copy.set("runtime.mjs", await readFile(new URL("adapter.mjs", import.meta.url)));
      const inventory = [...copy].map(([name, body]) => [name, hash(body)]);
      copy.set("adapter.mjs", Buffer.from(`// carrot-npm-bundle ${JSON.stringify(inventory)}\n`
        + `import * as module from ${JSON.stringify("./module/" + archiveSpecifier(entry))};\n`
        + `import {checkedOperations,registryFunctions} from "./runtime.mjs";\n`
        + `export const functions = registryFunctions(${JSON.stringify(alias)},checkedOperations(module,${JSON.stringify(bindings.items)}),module,${JSON.stringify(bindings.classes ?? [])});\n`));
      for (const [path, body] of copy) {
        let parent = runtime;
        for (const part of path.split("/").slice(0, -1)) {
          parent = join(parent, part);
          await ensureDir(parent);
        }
        await ensureExact(join(runtime, path), body);
      }
      await checkTree(runtime, copy);
    }
  } else if (browser) { browserModules(entry, source); }
  const bundle = !!(request.bundle && !browser && request.build);
  const files = [];
  if (bundle) for (const [slot, record] of graph)
    for (const [path, bytes] of record.files) files.push({path: "modules/" + slot + "/" + path, sha256: hash(bytes)});
  const adapter = join(dest, "adapter.mjs");
  if (!browser && bindings.items.length && request.build) {
    const runtime = await readFile(new URL("adapter.mjs", import.meta.url));
    await ensureExact(join(dest, "runtime.mjs"), runtime);
    if (bundle) files.push({path:"runtime.mjs",sha256:hash(runtime)});
    const commonJs = entry.endsWith(".cjs") || entry.endsWith(".js") && source.manifest.type !== "module";
    let js = `import * as module from ${JSON.stringify("./modules/node_modules/" + archiveSpecifier(name + "/" + entry))};\n`
      + `import {checkedOperations} from "./runtime.mjs";\n`
      + `const ops = checkedOperations(module,${JSON.stringify(bindings.items)},${commonJs});\n`;
    for (const [i, op] of bindings.items.entries()) {
      js += `const f${i}=ops[${JSON.stringify(op.name)}]; export {f${i} as ${JSON.stringify(op.name)}};\n`;
    }
    await ensureExact(adapter, js);
    if (bundle) files.push({path:"adapter.mjs",sha256:hash(js)});
  }
  const generatedNames = new Set([
    ...bindings.items.map(item => item.name),
    ...bindings.records.map(record => declarationName(record.name)),
    "NpmPending","npm_entry_path","npm_module","npm_runtime_entry_path",
  ]);
  const declarations = [
    ...bindings.items.map(item => [item.name,item.origin]),
    ...(browser ? (bindings.classes ?? []).flatMap(cls => [
      [cls.name,cls.origin],
      ...cls.methods.map(method => [cls.name + "." + method.name,method.origin]),
    ]) : []),
    ...[...bindings.types ?? []].filter(([name,type]) => name !== "default" && !generatedNames.has(declarationName(name)) && type.origin)
      .map(([name,type]) => [declarationName(name),type.origin]),
    ...bindings.records.flatMap(record => {
      const name = declarationName(record.name);
      return [[name,record.origin], ...record.fields.map(field => [`${name}.${field.name}`,
        {file:record.origin.file,line:field.line,column:field.column}])];
    }),
  ].slice(0,8192);
  const definitions = new Map();
  if (dts) {
    for (const path of new Set([dts,...declarations.map(([,source]) => source.file)])) {
      let parent = dest;
      for (const part of ["declarations", ...path.split("/").slice(0, -1)]) {
        parent = join(parent, part);
        await ensureDir(parent);
      }
      const origin = join(dest, "declarations", path);
      await ensureExact(origin, defs.files.get(path));
      definitions.set(path, origin);
    }
  }
  const origin = definitions.get(dts) ?? null;
  const entryPath = !browser ? join(dest, "modules", "node_modules", name, entry) : null;
  const expressFacade = !browser && name === "express" && sub === "." && semver(source.manifest.version)?.core[0] === 5;
  const id = "npm-" + alias + "-" + stamp;
  const bundlePrefix = bundle ? "carrot.foreign/" + id + "/" : null;
  const generated = carrotBindings(bindings, {alias, browser, adapter, node: process.execPath, entryPath, expressFacade,
    bundlePrefix, entryKey: bundle ? "modules/node_modules/" + name + "/" + entry : null});
  const inputs = lock.map(x => join(cache, x.sha256 + ".tgz"));
  inputs.push(...definitions.values());
  return {source: generated, artifacts: lock, origin, inputs, browser: browserAdapter,
    runtime: !browser && request.build ? join(dest, "modules") : null, entry,
    bundle: bundle ? {stamp, files} : null,
    origins: declarations.map(([item,source]) => ({item,file:definitions.get(source.file),line:source.line,column:source.column}))};
}

// Node can canonicalize its module URL while preserving the original argv
// spelling (for example macOS /var -> /private/var, or a Windows junction).
// Compare the actual files; importing from the compiler test runner must not
// enter this argv-only code path.
async function invokedDirectly() {
  if (!process.argv[1]) return false;
  try {
    const [main,own] = await Promise.all([realpath(process.argv[1]),realpath(fileURLToPath(import.meta.url))]);
    return main === own;
  } catch { return false; }
}

if (await invokedDirectly()) {
  try {
    const [, , requestPath, responsePath] = process.argv;
    const request = JSON.parse(decoder.decode(await readFile(requestPath)));
    const result = await prepare(request, request.output);
    await writeFile(responsePath, JSON.stringify(result), {flag: "wx", mode: 0o600});
  } catch (e) {
    console.error(String(e.message).slice(0,4096));
    process.exitCode = 1;
  }
}
