/** A private framed bridge. Live Express objects remain in this child only. */
import { randomUUID } from "node:crypto";
import { readFile, lstat, unlink } from "node:fs/promises";
import { dirname, isAbsolute, join } from "node:path";
import { pathToFileURL } from "node:url";
import { Console } from "node:console";

const BODY_LIMIT = 65536;
const FRAME_LIMIT = 512 * 1024;
const CONTROL_LIMIT = 192;
const MAX_PENDING = 16;
const DEADLINE = 10_000;
const utf8 = new TextDecoder("utf-8", {fatal:true});
const methods = new Set(["get","post","put","patch","delete"]);
const routePath = /^\/(?:[A-Za-z0-9._-]+|:[A-Za-z_][A-Za-z0-9_]*)(?:\/(?:[A-Za-z0-9._-]+|:[A-Za-z_][A-Za-z0-9_]*))*$/;
const validRoute = value => value && methods.has(value.method) && Number.isInteger(value.id)
  && value.id > 0 && value.id <= 128 && typeof value.path === "string" && value.path.length <= 256
  && (value.path === "/" || routePath.test(value.path) && !value.path.split("/").some(part => part === "." || part === ".."));
const contentTypes = new Map([
  ["json","application/json; charset=utf-8"],
  ["text","text/plain; charset=utf-8"],
]);

async function main(modulePath, configPath) {
  if (![modulePath,configPath].every(value => typeof value === "string" && isAbsolute(value))) {
    throw new Error("expected absolute locked module and private configuration paths");
  }
  const stat = await lstat(configPath);
  if (!stat.isFile() || stat.size > 64 * 1024) throw new Error("invalid private configuration");
  const config = JSON.parse(utf8.decode(await readFile(configPath)));
  if (config?.version !== 1 || !Number.isInteger(config.port) || config.port < 0 || config.port > 65535 ||
     !Array.isArray(config.routes) || config.routes.length < 1 || config.routes.length > 128 ||
     config.routes.some(route => !validRoute(route)) ||
     new Set(config.routes.map(route => route.id)).size !== config.routes.length ||
     new Set(config.routes.map(route => route.method + ":" + route.path.toLowerCase())).size !== config.routes.length) {
    throw new Error("invalid Express route configuration");
  }

  // Stdout carries only frames. A trusted dependency's ordinary console logs
  // remain visible on stderr but cannot accidentally become protocol frames.
  globalThis.console = new Console({stdout:process.stderr,stderr:process.stderr});
  const imported = await import(pathToFileURL(modulePath).href);
  const express = imported.default;
  if (typeof express !== "function" || typeof express.raw !== "function") throw new Error("unsupported Express API");

  const app = express();
  const session = randomUUID();
  const queue = [];
  let wire, listener, shuttingDown = false, demand = false, lastId = 0, pending = 0, admitted = 0;
  let pieces = [], frameBytes = 0;

  function send(frame) {
    const bytes = Buffer.from(JSON.stringify(frame) + "\n","utf8");
    if (bytes.length > FRAME_LIMIT) return false;
    process.stdout.write(bytes);
    return true;
  }
  function finish(item, status, kind, body) {
    if (item.finished) return;
    item.finished = true;
    clearTimeout(item.timer);
    pending--;
    if (!item.response.destroyed) {
      item.response.status(status);
      if (kind) item.response.set("Content-Type",contentTypes.get(kind));
      if (body === undefined || [204,304].includes(status)) item.response.end();
      else item.response.send(body);
    }
    const queued = queue.indexOf(item);
    if (queued >= 0) queue.splice(queued,1);
    pump();
  }
  function pump() {
    if (shuttingDown || !demand || wire || process.stdout.writableNeedDrain || !queue.length) return;
    const item = queue.shift();
    demand = false;
    wire = {item,claimed:false};
    if (!send({version:1,event:"offer",session,id:item.snapshot.id,port:0,request:item.snapshot})) {
      wire = undefined;
      finish(item,413);
      send({version:1,event:"expired",session,id:item.snapshot.id,port:0,request:null});
    }
  }
  function shutdown(code) {
    if (shuttingDown) return;
    shuttingDown = true;
    if (wire) finish(wire.item,503);
    while (queue.length) finish(queue.shift(),503);
    if (!listener) return process.exit(code);
    listener.close(() => process.exit(code));
    listener.closeAllConnections();
    setTimeout(() => process.exit(code),250).unref();
  }

  async function control(frame) {
    if (frame?.version !== 1 || frame.session !== session || !Number.isInteger(frame.id)
        || frame.id < 0 || frame.id > lastId) throw new Error("invalid Express control frame");
    if (frame.op === "pull" && frame.id === 0 && !demand && !wire) {
      demand = true;
      pump();
      return;
    }
    if (!wire || wire.item.snapshot.id !== frame.id) throw new Error("stale Express wire ticket");
    const {item,claimed} = wire;
    if (frame.op === "claim" && !claimed) {
      // Only a successful claim permits application side effects. An offered
      // request can be declined if its HTTP client expired before claiming it.
      const granted = !item.finished && !item.response.destroyed;
      if (granted) wire.claimed = true;
      else {
        wire = undefined;
        finish(item,499);
      }
      send({version:1,event:granted ? "granted" : "expired",session,id:frame.id,port:0,request:null});
      return;
    }
    if (frame.op !== "reply" || !claimed || !Number.isInteger(frame.bytes)
        || frame.bytes < 1 || frame.bytes > FRAME_LIMIT) throw new Error("invalid Express reply control");
    // All pipe controls are well below PIPE_BUF/the Windows pipe capacity.
    // Response payloads aren't written into a pipe that a stopped child could stop draining.
    const path = join(dirname(configPath),"reply-" + frame.id + ".json");
    const info = await lstat(path);
    if (!info.isFile() || info.size !== frame.bytes) throw new Error("invalid Express reply file");
    const body = await readFile(path);
    await unlink(path);
    if (body.length !== frame.bytes) throw new Error("Express reply size changed during transfer");
    const value = JSON.parse(utf8.decode(body));
    if (value?.version !== 1 || value.session !== session || value.id !== frame.id || !Number.isInteger(value.status)
        || value.status < 200 || value.status > 599 || !contentTypes.has(value.kind)
        || typeof value.body !== "string" || Buffer.byteLength(value.body) > BODY_LIMIT) {
      throw new Error("invalid Express response payload");
    }
    if (value.kind === "json" && ![204,304].includes(value.status)) JSON.parse(value.body);
    wire = undefined;
    finish(item,value.status,value.kind,value.body);
  }

  async function readControls() {
    try {
      for await (const chunk of process.stdin) {
        for (let at = 0; at < chunk.length;) {
          const atLf = chunk.indexOf(10,at);
          const end = atLf === -1 ? chunk.length : atLf;
          const segment = chunk.subarray(at,end);
          frameBytes += segment.length;
          if (frameBytes > CONTROL_LIMIT) throw new Error("oversized Express control frame");
          pieces.push(segment);
          if (atLf === -1) break;
          const text = utf8.decode(Buffer.concat(pieces,frameBytes));
          pieces = [];
          frameBytes = 0;
          await control(JSON.parse(text));
          at = end + 1;
        }
      }
      shutdown(frameBytes ? 1 : 0);
    } catch (error) {
      console.error("Express bridge:",error.message);
      shutdown(1);
    }
  }

  app.disable("x-powered-by");
  // Admission is checked before body bytes are buffered. HTTP connections
  // are separately bounded so slow readers cannot defeat the request limit.
  app.use((_req,res,next) => {
    if (admitted >= MAX_PENDING) return res.sendStatus(503);
    admitted++;
    res.once("close",() => { admitted--; });
    next();
  });
  app.use(express.raw({limit:BODY_LIMIT,inflate:false,type:() => true}));
  for (const route of config.routes) {
    app[route.method](route.path,(req,res) => {
      if (pending >= MAX_PENDING) return res.sendStatus(503);
      if (lastId === 0xffff_ffff) {
        res.sendStatus(503);
        shutdown(0);
        return;
      }
      let body;
      try { body = Buffer.isBuffer(req.body) ? utf8.decode(req.body) : ""; }
      catch { res.sendStatus(400); return; }
      const params = Object.entries(req.params).map(([name,value]) => ({name,value}));
      const query = Array.from(new URL(req.originalUrl,"http://127.0.0.1").searchParams, ([name,value]) => ({name,value}));
      if (params.length + query.length > 128) return res.sendStatus(414);
      const snapshot = {
        session,id:++lastId,route:route.id,method:req.method,path:req.path,params,query,body,
        content_type:req.get("Content-Type") ?? "",
      };
      const item = {snapshot,response:res,finished:false};
      pending++;
      item.timer = setTimeout(() => finish(item,504),DEADLINE);
      res.once("close",() => finish(item,499));
      queue.push(item);
      pump();
    });
  }
  app.use((error,_req,res,_next) => {
    if (error?.type === "entity.too.large") return res.sendStatus(413);
    if (error?.type === "encoding.unsupported") return res.sendStatus(415);
    if (error instanceof URIError || error?.type === "request.aborted") return res.sendStatus(400);
    return res.sendStatus(500);
  });
  process.stdout.on("drain",pump);
  process.stdout.on("error",() => shutdown(1));
  listener = app.listen({host:"127.0.0.1",port:config.port},() => {
    listener.maxConnections = 32;
    listener.requestTimeout = DEADLINE;
    listener.headersTimeout = DEADLINE;
    listener.setTimeout(DEADLINE);
    send({version:1,event:"ready",session,id:0,port:listener.address().port,request:null});
  });
  listener.on("error",error => {
    console.error("Express listener:",error.code ?? error.message);
    shutdown(1);
  });
  await readControls();
}

main(process.argv[2],process.argv[3]).catch(error => {
  console.error("Express bridge:",String(error.message).slice(0,512));
  process.exitCode = 1;
});
