import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";
import { test } from "node:test";
import { version, range } from "./semver.mjs";
import { unpack } from "./registry.mjs";
import { declarations } from "./bindings.mjs";
import { archiveSpecifier, prepare } from "./prepare.mjs";

function tar(rows) {
  const blob = [];
  for (const [name, text, type = "0"] of rows) {
    const h = Buffer.alloc(512), b = Buffer.from(text);
    h.write(name); h.write("0000600\0", 100); h.write("0000000\0", 108); h.write("0000000\0", 116);
    h.write(b.length.toString(8).padStart(11, "0") + "\0", 124); h.fill(32, 148, 156);
    h.write(type, 156); h.write("ustar\0", 257); h.write("00", 263);
    h.write(h.reduce((a, x) => a + x, 0).toString(8).padStart(6, "0") + "\0 ", 148);
    blob.push(h, b, Buffer.alloc((512 - (b.length % 512)) % 512));
  }
  return gzipSync(Buffer.concat([...blob, Buffer.alloc(1024)]));
}

const declaration = `export interface Post { author: string; tags: string[]; active?: boolean; score?: number; }
/** Sanitize and normalize a post before display. */
export declare function normalize(post: Post, prepend?: string): Promise<Post>;
export declare function binary(bytes: Uint8Array): Uint8Array;
export declare const major: number;
export declare function invalid(callback: (x: number) => void): void;
`;

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), "carrot-npm-test-"));
  t.after(() => rm(root, {recursive: true, force: true}));
  const registry = join(root, "registry"), artifacts = join(root, "artifacts");
  await mkdir(registry); await mkdir(artifacts);
  const base = pathToFileURL(registry + "/").href;
  async function publish(pkg, files) {
    const bytes = tar([["package/package.json", JSON.stringify(pkg)],
      ...Object.entries(files).map(([name, body]) => ["package/" + name, body])]);
    await writeFile(join(registry, pkg.name + ".tgz"), bytes);
    const dist = {tarball: base + pkg.name + ".tgz", integrity: "sha512-" + createHash("sha512").update(bytes).digest("base64")};
    await writeFile(join(registry, pkg.name), JSON.stringify({name: pkg.name, versions: {[pkg.version]: {...pkg,dist}}}));
  }
  await publish({name: "leaf", version: "2.1.1", main: "index.cjs"}, {"index.cjs": "module.exports = true;"});
  await publish({name: "fixture", version: "1.0.0", type: "module", types: "index.d.ts",
    exports: {browser:"./web.mjs", default:"./index.mjs"},
    scripts: {preinstall: "node -e 'process.exit(51)'"}, dependencies: {leaf: "^2.0.0"}}, {
    "index.mjs": `import native from 'leaf';
      export const major = native ? 9 : 0;
      export const binary = b => Uint8Array.from(b).reverse();
      export const normalize = async (p, prefix = '') => ({author: prefix + p.author, tags: p.tags, active: p.active ?? true, score: p.score ?? 1.25});`,
    "web.mjs": `export {active as major} from './version.mjs';
      export const binary = b => Uint8Array.from(b).reverse();
      export const normalize = async (p, prefix = '') => ({author: prefix + p.author, tags: p.tags, active: p.active ?? true, score: p.score ?? 1.25});`,
    "version.mjs": "export const active = 11;", "index.d.ts": declaration,
  });
  const request = {alias: "fixture", package: "fixture", version: "1.0.0", target: "x86_64-unknown-linux-gnu",
    options: {registry: base}, previous: [], artifacts, locked: false, offline: true, build:true};
  return {root, registry, request, out: join(root, "result")};
}

test("archive import specifiers encode components, never Windows-sensitive separators", () => {
  assert.equal(archiveSpecifier("fixture/index.mjs"),"fixture/index.mjs");
  assert.equal(archiveSpecifier("modules/follow.mjs"),"modules/follow.mjs");
  assert.equal(archiveSpecifier("@scope/a b/hash#%.mjs"),"%40scope/a%20b/hash%23%25.mjs");
  assert.throws(() => archiveSpecifier("modules\\follow.mjs"), /Unsafe path/);
});

test("npm semver handles exact, range, wildcard, unions and prerelease exclusion", () => {
  for (const [expr, value, expected] of [
    ["1.2.3", "1.2.3", true], ["^0.2.1", "0.3.0", false], ["^1.2.3", "1.9.9", true],
    ["1.1 - 2.0", "2.0.9", true], ["1.x || ~3.1", "3.1.8", true],
    [">=1.0.0 <2.0.0", "1.5.0-rc.1", false], [">=1.0.0-rc.1", "1.0.0-rc.2", true],
  ]) assert.equal(range(expr)(version(value)), expected, `${expr} ${value}`);
});

test("reject traversal and nonregular tar members", () => {
  for (const row of [["package/../../x", "x"], ["package/link", "", "2"], ["package/name.node","x"],
    ["package/aux.txt","x"], ["/absolute", "x"]]) {
    assert.throws(() => unpack(tar([row])));
  }
  assert.throws(() => unpack(tar([["package/A", "x"],["package/a","y"]])));
});

test("conservative TS binds simple records/promises and reports complex signatures", () => {
  const parsed = declarations(declaration);
  assert.deepEqual(parsed.items.map(x => x.name), ["normalize","binary","major"]);
  assert.deepEqual(parsed.items[0].origin, {file:"index.d.ts",line:3,column:25});
  assert.match(parsed.items[0].docs, /normalize a post/);
  assert.match(parsed.notes.join("\n"), /invalid: unrepresentable/);
  assert.equal(parsed.records[0].fields[1].type.kind, "array");
  assert.equal(parsed.records[0].fields[2].type.kind, "option");
});

test("native npm aliases use hashed local archives; lock replays and host calls are typed", async t => {
  const {request, out} = await fixture(t);
  const result = await prepare(request, out);
  assert.equal(result.artifacts.length, 2);
  assert.deepEqual(result.artifacts[0].dependencies, ["node_modules/leaf"]);
  assert.match(result.source, /npm_entry_path/);
  assert.match(result.source, /fn normalize\(post: Post, prepend: Option<String> = Option.None\): Result<Post>/);
  assert.equal(result.origins[0].column, 25);
  assert.deepEqual(result.origins.filter(o => o.item.startsWith("Post.")).map(o => o.item), ["Post.author","Post.tags","Post.active","Post.score"]);
  const adapter = await import(pathToFileURL(join(result.runtime,"..","adapter.mjs")).href);
  assert.deepEqual({...await adapter.normalize({author:"土🌱",tags:["first"],active:null},null)}, {author:"土🌱",tags:["first"],active:true,score:1.25});
  assert.deepEqual(await adapter.binary([0,2,255]), [255,2,0]);
  assert.equal(await adapter.major(), 9);
  await assert.rejects(() => adapter.binary([256]), /Uint8Array/);
  await assert.rejects(() => adapter.normalize({author:"a",tags:6},null), /array/);
  const locked = {...request, previous: result.artifacts, locked:true};
  assert.equal((await prepare(locked,out)).source, result.source);
  await writeFile(join(result.runtime,"injected.mjs"), "throw new Error('injected')");
  await assert.rejects(() => prepare(locked,out), /tree content changed/);
});

test("verify locked artifact freshness and refuse edge drift", async t => {
  const {request,out,registry} = await fixture(t);
  const first = await prepare({...request,build:false},out);
  await writeFile(join(registry,"leaf"),"unavailable");
  const next = join(request.artifacts,"alt");
  await mkdir(next);
  await prepare({...request,artifacts:next,previous:first.artifacts,locked:true,build:false},out);
  await assert.rejects(() => prepare({...request,previous:first.artifacts.map(a => ({...a, dependencies:[]})),locked:true,build:false},out), /edge drift/);
  await writeFile(join(request.artifacts,first.artifacts[0].sha256+".tgz"), "bad archive");
  await assert.rejects(() => prepare({...request,previous:first.artifacts,locked:true},out), /digest mismatch/);
});

test("browser ESM installs checked promises without loading Node or lifecycle scripts", async t => {
  const {request,out} = await fixture(t);
  const result = await prepare({...request,target:"wasm32-browser"},out);
  assert.match(result.source, /NpmPending<Post>/);
  assert.match(result.browser, /adapter\.mjs$/);
  const {functions} = await import(pathToFileURL(result.browser).href);
  assert.deepEqual(Object.keys(functions), ["npm.fixture.normalize","npm.fixture.binary","npm.fixture.major"]);
  const response = await functions["npm.fixture.normalize"](Buffer.from('[{"author":"🌱","tags":[]},"post:"]'));
  assert.deepEqual(JSON.parse(new TextDecoder().decode(response)), {author:"post:🌱",tags:[],active:true,score:1.25});
  await assert.rejects(() => functions["npm.fixture.major"](Buffer.from("{}")), /argument array/);
  await assert.rejects(() => prepare({...request,target:"wasm32-wasi"},out), /unsupported/);
});

test("follow relative TypeScript reexports with exact original positions", async t => {
  const {request,out,registry} = await fixture(t);
  const name = "reexport", version = "1.0.0";
  const bytes = tar([
    ["package/package.json", JSON.stringify({name,version,type:"module",exports:{".":"./main.mjs","./feature/*":{"types":"./types/*.d.ts","import":"./modules/*.mjs"}},types:"index.d.ts"})],
    ["package/main.mjs", "export {sum as add} from './math.mjs'; export {title} from './labels.mjs';"],
    ["package/math.mjs", "export const sum = (a,b) => a+b;"],
    ["package/labels.mjs", "export const title = 'Carrot';"],
    ["package/index.d.ts", "export {sum as add} from './math.mjs'\nexport * from './labels.js'"],
    ["package/math.d.mts", "/** Sums two numbers. */\nexport declare function sum(a: number, b: number): number;"],
    ["package/labels.d.ts", "export declare const title: string;"],
    ["package/modules/follow.mjs", "export const follow = (a) => '🥕' + a;"],
    ["package/types/follow.d.ts", "export declare function follow(a: string): string;"],
  ]);
  await writeFile(join(registry, "reexport.tgz"), bytes);
  await writeFile(join(registry,name), JSON.stringify({name,versions:{[version]:{name,version,
    dist:{tarball:pathToFileURL(join(registry,"reexport.tgz")).href,integrity:"sha512-"+createHash("sha512").update(bytes).digest("base64")}}}}));
  const result = await prepare({...request,alias:name,package:name,target:"wasm32-browser"},out);
  assert.match(result.source, /fn add\(a: f64, b: f64\)/);
  assert.deepEqual(result.origins.map(({item,file,line,column}) => [item,basename(file),line,column]),
    [["add","math.d.mts",2,25],["title","labels.d.ts",1,22]]);
  const {functions} = await import(pathToFileURL(result.browser).href);
  assert.equal(Number(new TextDecoder().decode(await functions["npm.reexport.add"](Buffer.from("[40,2]")))), 42);
  const sub = await prepare({...request,alias:name,package:name,target:"wasm32-browser",options:{...request.options,export:"./feature/follow"}},out);
  assert.match(sub.source,/fn follow\(a: String\)/);
  const adapted = await import(pathToFileURL(sub.browser).href);
  assert.equal(JSON.parse(new TextDecoder().decode(await adapted.functions["npm.reexport.follow"](Buffer.from('["Hi"]')))), "🥕Hi");
});

async function browserFixture(browser, app, classTest = false) {
  const {createServer} = await import("node:http");
  const {readFile} = await import("node:fs/promises");
  const {execFile} = await import("node:child_process");
  const {promisify} = await import("node:util");
  const page = classTest ? `<!doctype html><meta charset="utf-8"><p id="result">running</p><script type="module">
    import {verify} from "./class-check.mjs";
    try { document.querySelector("#result").textContent = await verify(); }
    catch (error) { document.querySelector("#result").textContent = "FAIL " + error.stack; }
    </script>` : `<!doctype html><meta charset="utf-8"><p id="result">running</p><script type="module">
    import {instantiate} from "./guest.mjs";
    try {
      const guest = await instantiate();
      if (guest.run() !== 0 || await guest.waitTask(guest.callExport("begin")) !== 1 ||
          guest.callExport("finish") !== 11 || await guest.waitTask(guest.callExport("begin_record")) !== 1 ||
          guest.callExport("finish_record") !== 1.125) throw new Error("npm value did not round-trip");
      document.querySelector("#result").textContent = "PASS typed npm Wasm";
    } catch (error) { document.querySelector("#result").textContent = "FAIL " + error; }
    </script>`;
  const server = createServer(async (req,res) => {
    const path = new URL(req.url,"http://127.0.0.1").pathname;
    if (path === "/") {
      res.writeHead(200,{"Content-Type":"text/html; charset=utf-8"}).end(page);
      return;
    }
    const asset = /^\/(?:guest\.(?:mjs|wasm)|class-check\.mjs|carrot-npm-[a-f0-9]{64}\/[a-zA-Z0-9._/-]+\.m?js)$/.test(path) &&
      !path.split("/").includes("..");
    if (!asset) { res.writeHead(404).end(); return; }
    try {
      const data = await readFile(join(app,path.slice(1)));
      res.writeHead(200,{"Content-Type":path.endsWith(".wasm") ? "application/wasm" : "text/javascript"}).end(data);
    } catch { res.writeHead(404).end(); }
  });
  await new Promise(resolve => server.listen(0,"127.0.0.1",resolve));
  try {
    const {stdout} = await promisify(execFile)(browser, ["--headless","--no-sandbox","--disable-dev-shm-usage",
      "--virtual-time-budget=5000","--dump-dom",`http://127.0.0.1:${server.address().port}/`],{timeout:20000});
    assert.match(stdout, classTest ? /<p id="result">PASS opaque npm Wasm handle ownership and isolation<\/p>/ : /<p id="result">PASS typed npm Wasm<\/p>/);
  } finally { server.close(); }
}

// Exercise the real compiler, optional when installing just the JavaScript package.
const compiler = process.env.CARROT_FOREIGN_TEST_COMPILER;
test("real Carrot manifest, generated native executable and browser Wasm calls", {skip: !compiler}, async t => {
  const {root, request} = await fixture(t);
  const app = join(root, "app");
  const {execFileSync} = await import("node:child_process");
  const run = (binary,args) => execFileSync(binary,args,{cwd:app,encoding:"utf8",timeout:180000,stdio:["ignore","pipe","pipe"]});
  await mkdir(join(app,"src"),{recursive:true});
  await writeFile(join(app,"carrot.toml"), `[package]\nname="npm_app"\nversion="1.0.0"\n[foreign.npm]\nfixture = { version = "1.0.0", registry = ${JSON.stringify(request.options.registry)} }\n`);
  const source = join(app,"src/main.ct");
  await writeFile(source, `use fixture
fn main() {
    assert_eq(fixture.major().unwrap(), 9.0)
    let post = fixture.Post { author: "🥕".to_string(), tags: List<String>.new(), active: Option.None, score: Option.Some(1.125) }
    let normalized = fixture.normalize(post).unwrap()
    assert_eq(normalized.author, "🥕".to_string())
    assert_eq(normalized.active, Option.Some(true))
    assert_eq(normalized.score, Option.Some(1.125))
    assert_eq(fixture.binary(List<u8>.from([0 as u8, 2, 255])).unwrap(), List<u8>.from([255 as u8, 2, 0]))
    println("native npm ok")
}
`);
  const exe = join(app,process.platform === "win32" ? "native.exe" : "native");
  run(compiler,["fetch",".","--offline"]);
  run(compiler,["fetch",".","--locked","--offline"]);
  run(compiler,["build",".","--locked","--offline","-o",exe]);
  assert.match(run(exe,[]), /native npm ok/);
  if (process.env.CARROT_FOREIGN_TEST_NATIVE_ONLY === "1") return;
  await writeFile(source, `use fixture
use browser
priv static mut WAITING: Option<browser.Ticket> = Option.None
fn main() {}
js fn begin(): i32 {
    let mut pending = fixture.major().unwrap()
    let ticket = pending.detach()
    unsafe { WAITING = Option.Some(ticket) }
    ticket.id()
}
js fn finish(): f64 {
    let ticket = unsafe { WAITING.unwrap() }
    fixture.poll_npm_ticket<f64>(ticket).unwrap().unwrap()
}
js fn begin_record(): i32 {
    let post = fixture.Post { author: "🥕".to_string(), tags: List<String>.new(), active: Option.None, score: Option.Some(1.125) }
    let mut pending = fixture.normalize(post).unwrap()
    let ticket = pending.detach()
    unsafe { WAITING = Option.Some(ticket) }
    ticket.id()
}
js fn finish_record(): f64 {
    let ticket = unsafe { WAITING.unwrap() }
    let normalized = fixture.poll_npm_ticket<fixture.Post>(ticket).unwrap().unwrap()
    assert_eq(normalized.author, "🥕".to_string())
    assert_eq(normalized.active, Option.Some(true))
    normalized.score.unwrap()
}
`);
  run(compiler,["fetch",".","--offline","--target","wasm32-browser"]);
  const wasm = join(app,"guest.wasm");
  run(compiler,["fetch",".","--locked","--offline","--target","wasm32-browser"]);
  run(compiler,["build",".","--locked","--offline","--target","wasm32-browser","-o",wasm]);
  const {instantiate} = await import(pathToFileURL(join(app,"guest.mjs")).href);
  await assert.rejects(() => instantiate(undefined,{functions:{"npm.fixture.major": () => {}}}),/Reserved npm host function/);
  const runner = await instantiate();
  assert.equal(runner.run(),0);
  assert.equal(await runner.waitTask(runner.callExport("begin")), 1);
  assert.equal(runner.callExport("finish"),11);
  assert.equal(await runner.waitTask(runner.callExport("begin_record")),1);
  assert.equal(runner.callExport("finish_record"),1.125);
  runner.dispose();
  if (process.env.CARROT_FOREIGN_TEST_CHROMIUM) await browserFixture(process.env.CARROT_FOREIGN_TEST_CHROMIUM,app);
});

test("standalone resolver entry point uses argv data files without loading dependencies", async t => {
  const {root, request, out} = await fixture(t);
  const {readFile} = await import("node:fs/promises");
  const {execFileSync} = await import("node:child_process");
  const {fileURLToPath} = await import("node:url");
  const input = join(root,"request.json"), output = join(root,"response.json");
  await writeFile(input,JSON.stringify({...request,build:false,output:out}));
  execFileSync(process.execPath,["--",fileURLToPath(new URL("prepare.mjs",import.meta.url)),input,output],{timeout:10000});
  const result = JSON.parse(await readFile(output,"utf8"));
  assert.match(result.source,/fn normalize/);
  assert.equal(result.artifacts.length, 2);
  assert.equal(result.runtime,null);
});

test("automatic DefinitelyTyped discovery pins same-major declarations without scripts", async t => {
  const {request,out,registry} = await fixture(t);
  async function publish(pkg, artifact, fields) {
    const bytes = tar([["package/package.json",JSON.stringify(pkg)],...fields]);
    const blob = join(registry,artifact);
    await writeFile(blob,bytes);
    await writeFile(join(registry,pkg.name),JSON.stringify({name:pkg.name,versions:{[pkg.version]:{
      ...pkg,dist:{tarball:pathToFileURL(blob).href,integrity:"sha512-"+createHash("sha512").update(bytes).digest("base64")},
    }}}));
  }
  await mkdir(join(registry,"@types"));
  await publish({name:"onlyjs",version:"3.1.0"},"onlyjs.tgz",[["package/index.js","module.exports = x => '🥕' + x;"]]);
  await publish({name:"@types/onlyjs",version:"3.2.0",types:"index.d.ts"},"types-onlyjs.tgz",[["package/index.d.ts","declare function paint(name: string): string; export = paint;"]]);
  const spec = {...request,alias:"onlyjs",package:"onlyjs",version:"3.1.0"};
  const first = await prepare(spec,out);
  assert.match(first.source,/fn paint\(name: String\)/);
  assert.equal(first.artifacts.length,2);
  assert.equal(first.artifacts[0].version,"3.2.0");
  const adapter = await import(pathToFileURL(join(first.runtime,"..","adapter.mjs")).href);
  assert.equal(await adapter.paint("Carrot"),"🥕Carrot");
  await rm(join(registry,"@types"),{recursive:true});
  const replay = await prepare({...spec,locked:true,previous:first.artifacts},out);
  assert.equal(replay.source,first.source);
  const disabled = await prepare({...spec,options:{...spec.options,types:false}},out);
  assert.equal(disabled.artifacts.length,1);
  assert.doesNotMatch(disabled.source,/fn paint/);
});

test("declaration bindgen recognizes callable constants and does not invent merged record layouts", () => {
  const parsed = declarations(`interface InternalRecord { x: string; }
    export interface Collided { x: string; }
    export interface Collided { y: boolean; }
    export interface Collided { z: number; }
    /** Format a post. @param raw - plain text */
    export declare const format: (raw: string) => Promise<string>;
    export declare function excluded(input: Collided): void;`);
  assert.deepEqual(parsed.items.map(item => [item.name,item.constant]),[["format",false]]);
  assert.deepEqual(parsed.records,[]);
  assert.match(parsed.items[0].docs, /@param raw/);
  assert.match(parsed.notes.join("\n"), /excluded: unrepresentable/);
});

test("bind safe distinct TS overloads and closed primitive generics without erasing return types", async () => {
  const {checkedOperations} = await import("./adapter.mjs");
  const parsed = declarations(`/** Works for the two scalar inputs. */
    export declare function double(value: number): number;
    export declare function double(value: string): string;
    export declare function identity<T extends string | boolean>(arg: T): T;
    export declare function ambiguous(value: string): string;
    export declare function ambiguous(value: string): number;
    export declare function unbounded<T>(arg: T): T;`);
  assert.deepEqual(parsed.items.map(item => item.name), ["double_number","double_string","identity_string","identity_boolean"]);
  assert.deepEqual(parsed.items.map(item => item.origin.line), [2,3,4,4]);
  assert.match(parsed.notes.join("\n"), /ambiguous_string: indistinguishable overload/);
  assert.match(parsed.notes.join("\n"), /unbounded: generic declaration is not a closed primitive bound/);
  const api = checkedOperations({double:value => value + value, identity:value => value},parsed.items);
  assert.equal(await api.double_number(2.5), 5);
  assert.equal(await api.double_string("🥕"), "🥕🥕");
  assert.equal(await api.identity_boolean(true),true);
  assert.equal(await api.identity_string("carrot"),"carrot");
  await assert.rejects(() => api.double_string(4),/does not match string/);
});

const expressEntry = process.env.CARROT_FOREIGN_TEST_EXPRESS_ENTRY;
test("real Express wire rejects abandoned offers and completes only the claimed response", {skip:!expressEntry}, async t => {
  const {spawn} = await import("node:child_process");
  const {fileURLToPath} = await import("node:url");
  const {createInterface} = await import("node:readline");
  const {setTimeout: delay} = await import("node:timers/promises");
  const {once} = await import("node:events");
  const {request} = await import("node:http");
  const root = await mkdtemp(join(tmpdir(),"carrot-express-protocol-"));
  const config = join(root,"host.json");
  await writeFile(config, JSON.stringify({version:1,port:0,routes:[{id:1,method:"post",path:"/submit/:name"}]}));
  const child = spawn(process.execPath,[fileURLToPath(new URL("../src/express-host.mjs",import.meta.url)),expressEntry,config],
    {stdio:["pipe","pipe","inherit"]});
  t.after(async () => { if (child.exitCode === null) child.kill(); await rm(root,{force:true,recursive:true}); });
  const reader = createInterface({input:child.stdout})[Symbol.asyncIterator]();
  async function frame() {
    const stop = new AbortController();
    try {
      const row = await Promise.race([reader.next(), delay(5000,undefined,{signal:stop.signal}).then(() => { throw new Error("Express protocol timeout"); })]);
      assert.equal(row.done,false);
      return JSON.parse(row.value);
    } finally { stop.abort(); }
  }
  const ready = await frame();
  assert.equal(ready.event,"ready");
  const control = (op,id,bytes=0) => child.stdin.write(JSON.stringify({version:1,session:ready.session,op,id,bytes})+"\n");
  const url = `http://127.0.0.1:${ready.port}/submit/ada?tag=one&tag=two`;
  control("pull",0);
  const abandoned = request(url,{method:"POST","Content-Type":"text/plain"}, () => {});
  abandoned.on("error", () => {});
  abandoned.end("invalidated");
  const offered = await frame();
  assert.equal(offered.event,"offer");
  abandoned.destroy();
  await delay(150);
  control("claim",offered.id);
  const expired = await frame();
  assert.equal(expired.event,"expired");
  assert.equal(expired.id,offered.id);
  control("pull",0);
  const http = fetch(url,{method:"POST",body:"body 🥕",signal:AbortSignal.timeout(4000)});
  const live = await frame();
  assert.equal(live.event,"offer");
  assert.deepEqual(live.request.params,[{name:"name",value:"ada"}]);
  assert.deepEqual(live.request.query,[{name:"tag",value:"one"},{name:"tag",value:"two"}]);
  assert.equal(live.request.body,"body 🥕");
  control("claim",live.id);
  assert.equal((await frame()).event,"granted");
  const text = "accepted 🥕" + "x".repeat(60_000);
  const payload = JSON.stringify({version:1,session:ready.session,id:live.id,status:201,kind:"text",body:text});
  await writeFile(join(root,"reply-"+live.id+".json"),payload);
  control("reply",live.id,Buffer.byteLength(payload));
  const page = await http;
  assert.equal(page.status,201);
  assert.equal(await page.text(),text);
  child.stdin.end();
  const exit = await Promise.race([once(child,"exit"),delay(5000,undefined,{ref:false}).then(() => { throw new Error("Express child did not exit"); })]);
  assert.equal(exit[0],0);
});

test("bind types imported from real sibling declarations and never execute type-only reexports", async t => {
  const {request,out,registry} = await fixture(t);
  const pkg = {name:"split-types",version:"1.0.0",type:"module",main:"index.mjs",types:"index.d.ts"};
  const bytes = tar([
    ["package/package.json", JSON.stringify(pkg)],
    ["package/index.mjs", "export const total = a => a.limit * 2;"],
    ["package/index.d.ts", `import type { Budget as Options } from "./options.mjs";
      export type { Budget as Limits } from "./options.mjs";
      export type { privateCall } from "./options.mjs";
      export declare function total(input: Options): number;`],
    ["package/options.d.mts", `/** Request budget that lives in a separate declaration. */
      export interface Budget { limit: number; }
      export declare function privateCall(input: string): string;`],
  ]);
  const blob = join(registry,pkg.name+".tgz");
  await writeFile(blob,bytes);
  await writeFile(join(registry,pkg.name),JSON.stringify({name:pkg.name,versions:{[pkg.version]:{
    ...pkg,dist:{tarball:pathToFileURL(blob).href,integrity:"sha512-"+createHash("sha512").update(bytes).digest("base64")},
  }}}));
  const result = await prepare({...request,alias:"split_types",package:pkg.name},out);
  assert.match(result.source,/struct Budget/);
  assert.match(result.source,/type Limits = Budget/);
  assert.match(result.source,/fn total\(input: Budget\): Result<f64>/);
  assert.doesNotMatch(result.source,/fn privateCall/);
  const {file,line} = result.origins.find(o => o.item === "Budget.limit");
  assert.equal(basename(file),"options.d.mts");
  assert.equal(line,2);
  assert.equal(result.origins.find(o => o.item === "Limits").file,file);
  const adapter = await import(pathToFileURL(join(result.runtime,"..","adapter.mjs")).href);
  assert.equal(await adapter.total({limit:21}),42);
});

test("browser class operations retain only scoped live handles, revoke on drop and reject stale use", async () => {
  const {registryFunctions} = await import("./adapter.mjs");
  const typed = declarations(`
    /** A JS instance with state. */
    export declare class Counter {
      constructor(start: number);
      /** Add to this instance. */
      add(delta: number): Promise<number>;
      current(): number;
    }
  `);
  class Counter {
    constructor(start) { this.count = start; }
    async add(delta) { this.count += delta; return this.count; }
    current() { return this.count; }
  }
  assert.equal(typed.classes.length,1);
  assert.match(typed.classes[0].methods[0].docs,/Add to this instance/);
  const registry = registryFunctions("fixture",{}, {Counter}, typed.classes);
  assert.equal(typeof registry["npm.fixture.Counter.new"],"function");
  function instance() {
    const table = new Map();
    const cleanups = [];
    let last = 0;
    return {
      objects:{
        retain(o) { table.set(++last,o); return last; },
        get(id) { if (!table.has(id)) throw new RangeError("unknown handle"); return table.get(id); },
        release(id) { table.delete(id); },
      },
      context:{onDiscard(fn) {cleanups.push(fn);}},
      drop() { for (const fn of cleanups.splice(0)) fn(); },
      table,
    };
  }
  const a=instance(), b=instance();
  const construct = registry["npm.fixture.Counter.new"];
  const release = registry["npm.fixture.Counter.release"];
  const method = registry["npm.fixture.Counter.call.add"];
  const grantA = construct(Buffer.from("[2]"),a.objects,a.context);
  const grantB = construct(Buffer.from("[100]"),b.objects,b.context);
  const args = (grant,delta) => Buffer.concat([grant,Buffer.from(JSON.stringify([delta]))]);
  assert.equal(JSON.parse(new TextDecoder().decode(await method(args(grantA,5),a.objects))),7);
  assert.equal(JSON.parse(new TextDecoder().decode(await method(args(grantB,1),b.objects))),101);
  await assert.rejects(() => method(args(grantA,99),b.objects),/not from this Wasm instance/);
  release(grantA,a.objects);
  await assert.rejects(() => method(args(grantA,1),a.objects),/unknown handle/);
  b.drop();
  assert.equal(b.table.size,0);
  await assert.rejects(() => method(args(grantB,1),b.objects),/unknown handle/);
});

test("real Carrot browser classes: async methods, instance isolation, cancel and dispose",
  {skip:!compiler || process.env.CARROT_FOREIGN_TEST_NATIVE_ONLY === "1"}, async t => {
  const {root, request, registry} = await fixture(t);
  const pkg = {name:"counter-class",version:"1.0.0",type:"module",main:"index.mjs",types:"index.d.ts"};
  const blob = join(registry,pkg.name+".tgz");
  const bytes = tar([
    ["package/package.json", JSON.stringify(pkg)],
    ["package/index.mjs", "export class Counter { constructor(start){this.count=start}; async add(delta){this.count+=delta;return this.count}; value(){return this.count;} }"],
    ["package/index.d.ts", "export declare class Counter { constructor(start: number); add(delta: number): Promise<number>; value(): number; }"],
  ]);
  await writeFile(blob,bytes);
  await writeFile(join(registry,pkg.name),JSON.stringify({name:pkg.name,versions:{[pkg.version]:{
    ...pkg,dist:{tarball:pathToFileURL(blob).href,integrity:"sha512-"+createHash("sha512").update(bytes).digest("base64")},
  }}}));
  const app = join(root,"classes");
  const {execFileSync} = await import("node:child_process");
  const run = args => execFileSync(compiler,args,{cwd:app,encoding:"utf8",timeout:180000,stdio:["ignore","pipe","pipe"]});
  await mkdir(join(app,"src"),{recursive:true});
  await writeFile(join(app,"carrot.toml"), `[package]\nname="npc_fixture"\nversion="1.0.0"\n[foreign.npm]\ncounter = { package = "counter-class", version = "1.0.0", registry = ${JSON.stringify(request.options.registry)} }\n`);
  await writeFile(join(app,"src/main.ct"), `use counter
use browser
priv static mut WAITING: Option<browser.Ticket> = Option.None
priv static mut COUNT: Option<counter.CounterHandle> = Option.None
fn main() {}
js fn construct(initial: f64): i32 {
    let mut pending = counter.Counter.new(initial).unwrap()
    let ticket = pending.detach()
    unsafe { WAITING = Option.Some(ticket) }
    ticket.id()
}
js fn retain(): i32 {
    let ticket = unsafe { WAITING.unwrap() }
    let mut instance = counter.poll_Counter_ticket(ticket).unwrap().unwrap()
    unsafe { COUNT = Option.Some(instance.detach().unwrap()) }
    1
}
js fn add(delta: f64): i32 {
    let mut instance = (unsafe { COUNT.take().unwrap() }).attach()
    let mut pending = instance.add(delta).unwrap()
    let ticket = pending.detach()
    unsafe {
        WAITING = Option.Some(ticket)
        COUNT = Option.Some(instance.detach().unwrap())
    }
    ticket.id()
}
js fn finish(): f64 {
    let ticket = unsafe { WAITING.unwrap() }
    counter.poll_npm_ticket<f64>(ticket).unwrap().unwrap()
}
js fn dispose(): i32 {
    let mut instance = (unsafe { COUNT.take().unwrap() }).attach()
    instance.dispose().unwrap()
    assert(instance.value().is_err())
    instance.dispose().unwrap()
    1
}
js fn cancel_construct() {
    let pending = counter.Counter.new(9.0).unwrap()
    let _ = pending
}
js fn foreign_token(id: i32, a: u64, b: u64): i32 {
    let marker = id.to_le_bytes()
    let head = a.to_le_bytes()
    let tail = b.to_le_bytes()
    let mut data: [u8;22] = [0;22]
    for i in 0..4 { data[i as usize] = marker[i as usize] }
    for i in 0..8 {
        data[(4+i) as usize] = head[i as usize]
        data[(12+i) as usize] = tail[i as usize]
    }
    data[20] = 91
    data[21] = 93
    let mut pending = browser.request_bytes("npm.counter.Counter.call.value",data[0..22]).unwrap()
    let ticket = pending.detach()
    unsafe { WAITING = Option.Some(ticket) }
    ticket.id()
}
js fn foreign_rejected(): i32 {
    let ticket = unsafe { WAITING.unwrap() }
    if counter.poll_npm_ticket<f64>(ticket).is_err() { 1 } else { 0 }
}
`);
  await writeFile(join(app,"class-check.mjs"), `import {instantiate} from "./guest.mjs";
const eq = (a,b) => {if (a !== b) throw new Error(String(a)+" != "+String(b));};
async function setUp(value) {
  const guest = await instantiate();
  eq(guest.run(),0);
  eq(await guest.waitTask(guest.callExport("construct",value)),1);
  eq(guest.callExport("retain"),1);
  return guest;
}
export async function verify() {
  const a=await setUp(5), b=await setUp(100);
  eq(await a.waitTask(a.callExport("add",3)),1);
  eq(a.callExport("finish"),8);
  eq(await a.waitTask(a.callExport("add",0.125)),1);
  eq(a.callExport("finish"),8.125);
  eq(await b.waitTask(b.callExport("add",2)),1);
  eq(b.callExport("finish"),102);
  const x = a.objects.get(1).token;
  const data = new DataView(x.buffer,x.byteOffset,x.byteLength);
  eq(await b.waitTask(b.callExport("foreign_token",data.getUint32(0,true),
    data.getBigUint64(4,true),data.getBigUint64(12,true))),-3);
  eq(b.callExport("foreign_rejected"),1);
  a.callExport("cancel_construct");
  let leaked = false;
  try { a.objects.get(2); leaked = true; } catch {}
  eq(leaked,false);
  eq(a.callExport("dispose"),1);
  let live = false;
  try { a.objects.get(1); live = true; } catch {}
  eq(live,false);
  eq(b.callExport("dispose"),1);
  a.dispose();
  b.dispose();
  return "PASS opaque npm Wasm handle ownership and isolation";
}
`);
  const target = ["--target","wasm32-browser"];
  run(["fetch",".","--offline",...target]);
  run(["build",".","--locked","--offline",...target,"-o",join(app,"guest.wasm")]);
  const {verify} = await import(pathToFileURL(join(app,"class-check.mjs")).href);
  assert.equal(await verify(),"PASS opaque npm Wasm handle ownership and isolation");
  if (process.env.CARROT_FOREIGN_TEST_CHROMIUM) await browserFixture(process.env.CARROT_FOREIGN_TEST_CHROMIUM,app,true);
});

test("browser class scan accepts newline-delimited public methods but refuses a private constructor", () => {
  const parsed = declarations(`
    export declare class Widget {
      constructor(start: number)
      getValue(): number
      setValue(next: number): void
      private resetState(): void
    }
    export declare class Hidden {
      private constructor(value: number)
      value(): number
    }
  `);
  assert.deepEqual(parsed.classes.map(c => [c.name,c.methods.map(m => m.name)]),[["Widget",["getValue","setValue"]]]);
  assert.match(parsed.notes.join("\n"),/Hidden: browser class constructor requires an explicit adapter/);
});

test("Mac-style symlinked staging path still executes the argv npm resolver", async t => {
  const {root, request, out} = await fixture(t);
  const {readFile,symlink} = await import("node:fs/promises");
  const {execFileSync} = await import("node:child_process");
  const {fileURLToPath} = await import("node:url");
  const real = fileURLToPath(new URL(".",import.meta.url));
  const link = join(root,"stage-link");
  await symlink(real,link,process.platform === "win32" ? "junction" : "dir");
  const input = join(root,"request.json"), output = join(root,"response.json");
  await writeFile(input,JSON.stringify({...request,build:false,output:out}));
  execFileSync(process.execPath,["--",join(link,"prepare.mjs"),input,output],{timeout:10000});
  const result = JSON.parse(await readFile(output,"utf8"));
  assert.equal(result.artifacts.length,2);
  assert.match(result.source,/fn normalize/);
});

test("bind a browser default class imported through conditional ESM declarations", async t => {
  const {request,out,registry} = await fixture(t);
  const pkg = {name:"default-class",version:"1.0.0",type:"module",types:"umd/index.d.ts",
    exports:{".":{import:{types:"./index.d.ts",default:"./index.mjs"}}}};
  const bytes = tar([
    ["package/package.json", JSON.stringify(pkg)],
    ["package/index.mjs", "export default class Gauge { constructor(start){this.value=start} read(){return this.value} }"],
    ["package/index.d.ts", 'import {Gauge} from "./types.js"; export default Gauge;'],
    ["package/types.d.ts", "export declare class Gauge { constructor(start:number); read():number; }"],
    ["package/umd/index.d.ts", "declare const unselected: boolean; export = unselected;"],
  ]);
  const blob = join(registry,pkg.name+".tgz");
  await writeFile(blob,bytes);
  await writeFile(join(registry,pkg.name),JSON.stringify({name:pkg.name,versions:{[pkg.version]:{
    ...pkg,dist:{tarball:pathToFileURL(blob).href,integrity:"sha512-"+createHash("sha512").update(bytes).digest("base64")},
  }}}));
  const result = await prepare({...request,alias:"gauge",package:pkg.name,target:"wasm32-browser"},out);
  assert.match(result.source,/struct Gauge/);
  assert.equal(basename(result.origins.find(o => o.item === "Gauge.read").file),"types.d.ts");
  const {functions} = await import(pathToFileURL(result.browser).href);
  let live;
  const objects={retain(value){live=value;return 1;},get(){return live;},release(){live=undefined;}};
  const token=functions["npm.gauge.Gauge.new"](Buffer.from("[42]"),objects,{onDiscard(){}});
  const resultBytes=await functions["npm.gauge.Gauge.call.read"](Buffer.concat([token,Buffer.from("[]")]),objects);
  assert.equal(JSON.parse(new TextDecoder().decode(resultBytes)),42);
  functions["npm.gauge.Gauge.release"](token,objects);
  assert.equal(live,undefined);
});

test("omit only unsupported optional tails, preserving genuine call arity and original source", async () => {
  const {declarations} = await import("./bindings.mjs");
  const parsed = declarations(`interface Options { choose(s: string): string; }
export function kebabCase(input: string, options?: Options): string;
export function callback(input: string, fn?: (s: string) => string): string;
export function required(input: string, options: Options): string;
export function ambiguous(input: string, fn?: Options): string;
export function ambiguous(input: string): number;`, {path:"api.d.ts"});
  assert.deepEqual(parsed.items.map(f => [f.name, f.args.map(a => a.name), f.origin.file, f.origin.line]), [
    ["kebabCase", ["input"], "api.d.ts", 2], ["callback", ["input"], "api.d.ts", 3],
  ]);
  assert.match(parsed.notes.join("\n"), /ambiguous_string: indistinguishable overload/);
});
