/** npm packuments and SRI-verified archives. Resolution never evaluates package code. */
import { createHash, timingSafeEqual } from "node:crypto";
import { mkdir, mkdtemp, link, open, readFile, realpath, rename, rm, stat, writeFile, lstat } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";
import { compare, range, version } from "./semver.mjs";

const MAX_META = 8 * 1024 * 1024;
const MAX_META_CACHED = 32;
const MAX_ARCHIVE = 16 * 1024 * 1024;
const MAX_EXPANDED = 64 * 1024 * 1024;
const MAX_FILES = 8192;
const MAX_GRAPH = 512;
const MAX_GRAPH_EXPANDED = 160 * 1024 * 1024;
const decode = new TextDecoder("utf-8", {fatal: true});
const bytesHash = bytes => createHash("sha256").update(bytes).digest("hex");
const cleanObject = x => x !== null && typeof x === "object" && !Array.isArray(x);
const own = (o, k) => Object.hasOwn(o, k) ? o[k] : undefined;
const sort = a => [...a].sort();

export function packageName(name) {
  // Restrict npm's path-safe modern names; reject traversal even for legacy archives.
  if (typeof name !== "string" || name.length < 1 || name.length > 214 ||
      !/^(?:@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*$/.test(name) ||
      /(?:^|\/)(?:node_modules|favicon\.ico|con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|\/|$)/i.test(name) ||
      name.endsWith(".")) {
    throw new Error(`Invalid npm package name: ${String(name)}`);
  }
  return name;
}

function safeUrl(url, base) {
  const u = new URL(url, base);
  if (u.username || u.password || u.hash) throw new Error("Credentials or fragments are not allowed in npm registry URLs");
  const loopback = ["127.0.0.1", "localhost", "[::1]"].includes(u.hostname);
  if (u.protocol !== "https:" && u.protocol !== "file:" && !(u.protocol === "http:" && loopback)) {
    throw new Error("Use HTTPS, a local file registry, or HTTP loopback for npm");
  }
  if (base && (u.protocol !== base.protocol || u.origin !== base.origin)) {
    throw new Error(`npm archive or redirect left the selected registry: ${u.href}`);
  }
  if (base?.protocol === "file:" && !u.pathname.startsWith(base.pathname)) {
    throw new Error("npm archive is outside the local registry");
  }
  return u;
}

async function boundedFile(path, max) {
  if (!(await lstat(path)).isFile()) throw new Error(`Not a plain npm file: ${path}`);
  const fd = await open(path, "r");
  try {
    const info = await fd.stat();
    if (!info.isFile() || info.size > max) throw new Error(`Invalid or oversized npm file: ${path}`);
    const bytes = Buffer.alloc(info.size + 1);
    let used = 0;
    while (used < bytes.length) {
      const n = (await fd.read(bytes, used, bytes.length - used, used)).bytesRead;
      if (!n) break;
      used += n;
    }
    if (used !== info.size) throw new Error(`npm file changed while reading: ${path}`);
    return bytes.subarray(0, used);
  } finally { await fd.close(); }
}

function inside(path, root) {
  const rel = relative(root, path);
  return rel !== "" && rel !== ".." && !rel.startsWith(".." + sep) && !isAbsolute(rel);
}

export class Registry {
  constructor(url = "https://registry.npmjs.org/", {offline = false} = {}) {
    this.base = safeUrl(url);
    if (!this.base.pathname.endsWith("/")) this.base.pathname += "/";
    if (this.base.search) throw new Error("npm registry URL must not have a query string");
    this.offline = offline;
    this.meta = new Map();
  }

  async read(url, max, accept) {
    let next = safeUrl(url, this.base);
    if (next.protocol === "file:") {
      const root = await realpath(fileURLToPath(this.base));
      const path = await realpath(fileURLToPath(next));
      if (!inside(path, root)) throw new Error("npm local registry entry escapes the registry root");
      return boundedFile(path, max);
    }
    if (this.offline) throw new Error("npm registry fetch refused in offline mode");
    const signal = AbortSignal.timeout(20_000);
    for (let count = 0; count <= 3; count++) {
      const r = await fetch(next, {redirect: "manual", signal, headers: {Accept: accept}});
      if ([301, 302, 303, 307, 308].includes(r.status)) {
        const to = r.headers.get("location");
        await r.body?.cancel();
        if (!to || count === 3) throw new Error("Invalid npm registry redirect");
        next = safeUrl(new URL(to, next), this.base);
        continue;
      }
      if (!r.ok || Number(r.headers.get("content-length")) > max || !r.body) {
        await r.body?.cancel();
        const e = new Error(`npm registry response invalid or too large (${r.status}): ${next.href}`);
        if (r.status === 404) e.code = "NPM_NOT_FOUND";
        throw e;
      }
      const reader = r.body.getReader();
      const parts = [];
      let len = 0;
      try {
        for (;;) {
          const {value, done} = await reader.read();
          if (done) return Buffer.concat(parts, len);
          len += value.byteLength;
          if (len > max) throw new Error("npm registry response exceeded the size limit");
          parts.push(value);
        }
      } finally { await reader.cancel().catch(() => undefined); }
    }
    throw new Error("npm registry redirect limit exceeded");
  }

  async metadata(name) {
    packageName(name);
    if (this.meta.has(name)) {
      const existing = this.meta.get(name);
      this.meta.delete(name);
      this.meta.set(name, existing);
    } else {
      if (this.meta.size >= MAX_META_CACHED) this.meta.delete(this.meta.keys().next().value);
      this.meta.set(name, (async () => {
        const endpoint = this.base.protocol === "file:" ? name : name.replace("/", "%2F");
        const json = JSON.parse(decode.decode(await this.read(endpoint, MAX_META, "application/vnd.npm.install-v1+json")));
        if (!cleanObject(json) || !cleanObject(json.versions) || json.name && json.name !== name) {
          throw new Error(`Invalid npm metadata for ${name}`);
        }
        // Preserve only data needed to select and verify a release; npm
        // descriptions and large dependency/body metadata are not needed.
        const versions = Object.create(null);
        for (const [key, record] of Object.entries(json.versions)) {
          if (!version(key) || !cleanObject(record) || record.version !== key || record.name !== name) continue;
          versions[key] = {name,version:key,os:record.os,cpu:record.cpu,dist:record.dist};
        }
        return {versions,"dist-tags":json["dist-tags"]};
      })());
    }
    return this.meta.get(name);
  }

  async select(name, requirement) {
    const meta = await this.metadata(name);
    const tag = cleanObject(meta["dist-tags"]) ? own(meta["dist-tags"], requirement) : undefined;
    const require = range(tag ?? requirement);
    const versions = Object.keys(meta.versions).map(s => [s, version(s)]).filter(([,v]) => v && require(v));
    versions.sort(([a, x], [b, y]) => compare(y, x) || (a < b ? -1 : a === b ? 0 : 1));
    if (!versions.length) {
      const e = new Error(`No npm version satisfies ${name}@${requirement}`);
      e.code = "NPM_NO_VERSION";
      throw e;
    }
    return meta.versions[versions[0][0]];
  }
}

function sri(value, bytes) {
  if (typeof value !== "string" || value.length > 512) throw new Error("npm archive requires a SHA-256 or SHA-512 SRI digest");
  const values = value.trim().split(/\s+/).map(s => /^(sha256|sha512)-([A-Za-z0-9+/]+={0,2})$/.exec(s));
  if (values.some(m => m === null)) throw new Error("Invalid npm registry integrity digest");
  const algorithm = values.some(m => m[1] === "sha512") ? "sha512" : "sha256";
  const actual = createHash(algorithm).update(bytes).digest();
  const valid = values.some(m => {
    if (m[1] !== algorithm) return false;
    const digest = Buffer.from(m[2], "base64");
    return digest.length === actual.length && digest.toString("base64") === m[2] && timingSafeEqual(digest, actual);
  });
  if (!valid) throw new Error("npm archive integrity mismatch");
}

function tarString(bytes, at, n) {
  const raw = bytes.subarray(at, at + n);
  const end = raw.indexOf(0);
  return decode.decode(end >= 0 ? raw.subarray(0, end) : raw);
}

function tarOctal(bytes, at, n) {
  const raw = tarString(bytes, at, n).trim();
  if (!/^[0-7]+$/.test(raw)) throw new Error("Invalid numeric field in npm archive");
  const number = Number.parseInt(raw, 8);
  if (!Number.isSafeInteger(number)) throw new Error("Oversized npm archive field");
  return number;
}

export function archivePath(name) {
  if (typeof name !== "string" || name.length === 0 || name.length > 2048 || /^[\/]/.test(name) ||
      /[\\:\u0000-\u001f\u007f]/.test(name)) throw new Error("Unsafe path in npm archive");
  const parts = name.split("/");
  if (parts.some(p => p === "" || p === "." || p === ".." || /[. ]$/.test(p) ||
      /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i.test(p) || p === "node_modules")) {
    throw new Error(`Unsafe path in npm archive: ${name}`);
  }
  return name;
}

export function unpack(bytes) {
  const tar = gunzipSync(bytes, {maxOutputLength: MAX_EXPANDED});
  const files = new Map();
  const canonical = new Set();
  let end = false, entries = 0, root;
  for (let at = 0; at + 512 <= tar.length;) {
    if (tar.subarray(at, at + 512).every(b => b === 0)) {
      if (!tar.subarray(at).every(b => b === 0)) throw new Error("Trailing data in npm archive");
      end = true;
      break;
    }
    if (++entries > MAX_FILES) throw new Error("npm archive contains too many entries");
    const expected = tarOctal(tar, at + 148, 8);
    let sum = 0;
    for (let i = 0; i < 512; i++) sum += i >= 148 && i < 156 ? 32 : tar[at + i];
    if (sum !== expected) throw new Error("Invalid npm tar header checksum");
    const prefix = tarString(tar, at + 345, 155);
    const name = (prefix ? prefix + "/" : "") + tarString(tar, at, 100);
    const size = tarOctal(tar, at + 124, 12);
    const kind = tar[at + 156];
    const start = at + 512;
    at = start + Math.ceil(size / 512) * 512;
    if (at > tar.length) throw new Error("Truncated npm archive");
    const slash = name.indexOf("/");
    const folder = slash < 0 ? name : name.slice(0, slash);
    if (!/^[a-z0-9][a-z0-9._-]*$/.test(folder)) throw new Error("Invalid npm archive directory");
    if (root === undefined) root = folder;
    if (folder !== root) throw new Error("npm archive has multiple root directories");
    if (kind === 53 && (name === root || name === root + "/") && size === 0) continue;
    if (slash < 0) throw new Error("npm archive entry is outside the package directory");
    const path = archivePath(name.slice(slash + 1).replace(/\/$/, ""));
    if (kind === 53 && size === 0) continue;
    if (kind !== 0 && kind !== 48) throw new Error(`Unsupported entry type in npm archive: ${name}`);
    if (/\.node$/i.test(path)) throw new Error(`Native Node addons are unsupported: ${path}`);
    if (canonical.has(path.toLowerCase())) throw new Error(`Duplicate npm archive path: ${path}`);
    canonical.add(path.toLowerCase());
    files.set(path, tar.subarray(start, start + size));
  }
  if (!end || !files.has("package.json")) throw new Error("npm archive is missing a clean terminator or package.json");
  const manifest = JSON.parse(decode.decode(files.get("package.json")));
  if (!cleanObject(manifest)) throw new Error("Invalid archived npm package.json");
  packageName(manifest.name);
  if (root !== "package" && root !== manifest.name.split("/").at(-1)) {
    throw new Error("npm archive directory differs from its manifest name");
  }
  if (!version(manifest.version)) throw new Error("Invalid archived npm version");
  return {files, manifest, expanded: tar.length};
}

async function archive(registry, meta, cache) {
  if (!cleanObject(meta?.dist) || typeof meta.dist.tarball !== "string") throw new Error("npm package has no verified archive");
  const source = safeUrl(meta.dist.tarball, registry.base).href;
  const bytes = await registry.read(source, MAX_ARCHIVE, "application/octet-stream");
  sri(meta.dist.integrity, bytes);
  const unpacked = unpack(bytes);
  if (meta.name !== unpacked.manifest.name || meta.version !== unpacked.manifest.version) {
    throw new Error("npm archive identity differs from the selected registry version");
  }
  const sha256 = bytesHash(bytes);
  await mkdir(cache, {recursive: true, mode: 0o700});
  await cacheBlob(cache, sha256, bytes);
  return {source, sha256, ...unpacked};
}

async function cacheBlob(cache, sha256, bytes) {
  const blob = join(cache, sha256 + ".tgz");
  const staging = await mkdtemp(join(cache, ".npm-archive-"));
  try {
    const path = join(staging, "archive");
    await writeFile(path, bytes, {flag: "wx", mode: 0o600});
    // link publishes atomically without replacing a preexisting digest path.
    try { await link(path, blob); }
    catch (e) {
      if (e.code !== "EEXIST") throw e;
      if (bytesHash(await boundedFile(blob, MAX_ARCHIVE)) !== sha256) throw new Error("npm cache integrity mismatch");
    }
  } finally { await rm(staging, {recursive: true, force: true}); }
}

export async function lockedArchive(cache, sha256, registry, source) {
  if (!/^[0-9a-f]{64}$/.test(sha256)) throw new Error("Invalid locked npm archive digest");
  const path = join(cache, sha256 + ".tgz");
  let fromCache = true;
  const bytes = await boundedFile(path, MAX_ARCHIVE).catch(async e => {
    if (e.code !== "ENOENT") throw e;
    if (!registry || registry.offline && registry.base.protocol !== "file:") {
      throw new Error(`Locked npm archive missing from cache: ${sha256}; run carrot fetch online`);
    }
    fromCache = false;
    return registry.read(source, MAX_ARCHIVE, "application/octet-stream");
  });
  if (bytesHash(bytes) !== sha256) throw new Error(`Locked npm archive digest mismatch: ${sha256}`);
  const result = unpack(bytes);
  if (!fromCache) await cacheBlob(cache, sha256, bytes);
  return result;
}

function depTable(manifest, key) {
  const v = manifest[key];
  if (v === undefined) return {};
  if (!cleanObject(v) || Object.keys(v).length > MAX_GRAPH || Object.entries(v).some(([name, requirement]) =>
    !packageName(name) || typeof requirement !== "string" || requirement.length > 256)) {
    throw new Error(`Invalid npm ${key} declarations: ${manifest.name}`);
  }
  return v;
}

function platformAllowed(manifest, platform, arch) {
  return [["os", platform], ["cpu", arch]].every(([field, value]) => {
    const a = manifest[field];
    if (a === undefined) return true;
    if (!Array.isArray(a) || a.some(x => typeof x !== "string")) {
      throw new Error(`Invalid npm ${field} condition`);
    }
    return !a.includes("!" + value) && !a.includes("!any") &&
      (a.every(x => x.startsWith("!")) || a.includes(value) || a.includes("any"));
  });
}

function installSlot(parent, name) {
  return (parent ? parent + "/" : "") + "node_modules/" + packageName(name);
}

function parentSlot(slot) {
  const idx = slot.lastIndexOf("/node_modules/");
  return idx < 0 ? "" : slot.slice(0, idx);
}

function lookup(records, parent, name) {
  for (;;) {
    const key = installSlot(parent, name);
    if (records.has(key)) return key;
    if (!parent) return null;
    parent = parentSlot(parent);
  }
}

/** Resolve without invoking npm; place conflicts under the requesting package. */
export async function resolveNpm(registry, roots, cache, {platform = process.platform, arch = process.arch, extraRoots} = {}) {
  const records = new Map();
  const queue = [];
  const selected = new Map();
  const archives = new Map();
  let expanded = 0;
  function select(name, requirement) {
    const key = name + "\0" + requirement;
    if (!selected.has(key)) {
      selected.set(key, (async () => {
        // Different sibling ranges can select identical bytes; keep a single
        // verified archive in memory for that exact coordinate and digest.
        const meta = await registry.select(name, requirement);
        if (!platformAllowed(meta, platform, arch)) return null;
        const archiveKey = JSON.stringify([meta.name,meta.version,meta.dist?.tarball,meta.dist?.integrity]);
        if (!archives.has(archiveKey)) {
          archives.set(archiveKey, archive(registry, meta, cache).then(result => {
            expanded += result.expanded;
            if (expanded > MAX_GRAPH_EXPANDED) throw new Error("npm graph exceeds expanded bytes limit");
            return result;
          }));
        }
        return archives.get(archiveKey);
      })());
    }
    return selected.get(key);
  }
  async function add(name, requirement, parent, required, peer = false) {
    packageName(name);
    const check = range(requirement);
    const actual = lookup(records, parent, name);
    if (actual && check(version(records.get(actual).manifest.version))) return actual;
    if (actual && peer) throw new Error(`Unsatisfied npm peer ${name}@${requirement} from ${parent}`);
    const path = !parent || records.has(installSlot("", name)) ? installSlot(parent, name) : installSlot("", name);
    if (records.has(path)) throw new Error(`Conflicting npm requirements for ${path}`);
    if (records.size >= MAX_GRAPH || path.length > 2048) throw new Error("npm dependency graph exceeds package/depth limit");
    const a = await select(name, requirement);
    if (!a || !platformAllowed(a.manifest, platform, arch)) {
      if (!required) return null;
      throw new Error(`npm package ${name}@${requirement} does not support ${platform}/${arch}`);
    }
    records.set(path, {...a, edges: []});
    queue.push(path);
    return path;
  }

  const orderedRoots = [...roots].sort(([a],[b]) => a < b ? -1 : a === b ? 0 : 1);
  for (const [name, requirement] of orderedRoots) {
    await add(name, requirement, "", true);
  }
  if (extraRoots) for (const [name,requirement] of await extraRoots(records)) await add(name,requirement,"",true);
  for (let i = 0; i < queue.length; i++) {
    const path = queue[i], record = records.get(path), m = record.manifest;
    const optional = depTable(m, "optionalDependencies");
    const dependencies = {...depTable(m, "dependencies"), ...optional};
    const dependencyNames = sort(Object.keys(dependencies));
    for (const name of dependencyNames) {
      const dependency = await add(name, dependencies[name], path, !Object.hasOwn(optional, name));
      if (dependency) record.edges.push(dependency);
    }
    const peers = depTable(m, "peerDependencies");
    for (const name of sort(Object.keys(peers))) {
      const opt = cleanObject(m.peerDependenciesMeta) && own(m.peerDependenciesMeta, name)?.optional === true;
      if (opt && !lookup(records, parentSlot(path), name)) continue;
      const dependency = await add(name, peers[name], parentSlot(path), !opt, true);
      if (dependency) record.edges.push(dependency);
    }
    record.edges = sort(new Set(record.edges));
  }
  return records;
}

export function encodeLock(records) {
  return sort(records.keys()).map(path => {
    const a = records.get(path);
    return {package: path, version: a.manifest.version, source: a.source, sha256: a.sha256, dependencies: a.edges};
  });
}

function validateSlot(path) {
  const parts = typeof path === "string" ? path.split(/(?:^|\/)node_modules\//) : [];
  if (parts.length < 2 || parts[0] !== "" || path.length > 2048) throw new Error("Invalid locked npm installation slot");
  const names = parts.slice(1).map(packageName);
  return names[names.length - 1];
}

/** Revalidate content and dependency edges before consuming an existing lock. */
export async function readLock(entries, roots, cache, registry, {platform = process.platform, arch = process.arch} = {}) {
  if (!Array.isArray(entries) || entries.length > MAX_GRAPH) throw new Error("Oversized npm lock graph");
  const records = new Map();
  const contents = new Map();
  let expanded = 0;
  for (const entry of entries) {
    const name = validateSlot(entry.package);
    if (records.has(entry.package)) throw new Error("Duplicate npm lock installation slot");
    if (typeof entry.source !== "string" || typeof entry.version !== "string" || !Array.isArray(entry.dependencies)) {
      throw new Error("Invalid npm lock entry");
    }
    const source = safeUrl(entry.source, registry.base).href;
    if (!contents.has(entry.sha256)) {
      const verified = await lockedArchive(cache, entry.sha256, registry, source);
      expanded += verified.expanded;
      if (expanded > MAX_GRAPH_EXPANDED) throw new Error("npm graph exceeds expanded bytes limit");
      contents.set(entry.sha256, verified);
    }
    const a = contents.get(entry.sha256);
    if (a.manifest.name !== name || a.manifest.version !== entry.version || !platformAllowed(a.manifest, platform, arch)) {
      throw new Error("npm lock entry no longer matches cache identity or target");
    }
    records.set(entry.package, {...a, source, sha256: entry.sha256, edges: entry.dependencies});
  }
  const used = new Set();
  const queue = [];
  for (const [name, requirement] of typeof roots === "function" ? roots(records) : roots) {
    const path = installSlot("", name);
    const a = records.get(path);
    if (!a || !range(requirement)(version(a.manifest.version))) {
      throw new Error(`npm lock does not satisfy ${name}@${requirement}`);
    }
    queue.push(path);
  }
  while (queue.length) {
    const path = queue.pop();
    if (used.has(path)) continue;
    used.add(path);
    const a = records.get(path), m = a.manifest;
    const optional = depTable(m, "optionalDependencies");
    const deps = {...depTable(m, "dependencies"), ...optional};
    const expected = new Set();
    function check(name, requirement, from, opt) {
      const match = lookup(records, from, name);
      if (!match && opt) return;
      if (!match || !range(requirement)(version(records.get(match).manifest.version))) {
        throw new Error(`npm lock dependency edge is missing or incompatible: ${path} → ${name}@${requirement}`);
      }
      expected.add(match);
    }
    for (const [name, requirement] of Object.entries(deps)) check(name, requirement, path, Object.hasOwn(optional, name));
    for (const [name, requirement] of Object.entries(depTable(m, "peerDependencies"))) {
      check(name, requirement, parentSlot(path), own(m.peerDependenciesMeta ?? {}, name)?.optional === true);
    }
    if (JSON.stringify(sort(expected)) !== JSON.stringify(a.edges)) throw new Error(`npm lock edge drift: ${path}`);
    queue.push(...expected);
  }
  if (used.size !== records.size) throw new Error("npm lock contains unreachable artifacts");
  return records;
}

/** Stage the verified tree without interpreting manifests, archives, or scripts. */
export async function materializeNpm(records, destination) {
  destination = resolve(destination);
  const parent = dirname(destination);
  await mkdir(parent, {recursive: true, mode: 0o700});
  const staging = await mkdtemp(join(parent, ".npm-tree-"));
  try {
    for (const [slot, entry] of records) {
      const target = join(staging, validateSlot(slot) && slot);
      for (const [name, bytes] of entry.files) {
        const path = join(target, archivePath(name));
        await mkdir(dirname(path), {recursive: true});
        await writeFile(path, bytes, {flag: "wx", mode: 0o600});
      }
    }
    // A caller can use a fresh content-derived output key, but preparation
    // must not replace an existing, possibly unrelated directory.
    try { await stat(destination); throw new Error(`npm tree already exists: ${basename(destination)}`); }
    catch (e) { if (e.code !== "ENOENT") throw e; }
    await rename(staging, destination);
  } finally { await rm(staging, {recursive: true, force: true}); }
}
