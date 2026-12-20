/** Express owns its native HTTP callbacks; a typed Carrot client owns the domain API. */
import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";

const [, , modulePath, clientPath, runnerPath, schemaPath, portText] = process.argv;
const {default: express} = await import(pathToFileURL(modulePath).href);
const {createBindings} = await import(pathToFileURL(clientPath).href);
const schema = JSON.parse(await readFile(schemaPath, "utf8"));
const api = createBindings(runnerPath, schema, {timeoutMs: 2000});
const app = express();
const posts = [];
app.disable("x-powered-by");
app.use(express.json({limit:"4kb", strict:true}));
app.get("/health", (_request,response) => response.type("text").send("ok"));
app.get("/posts", (_request,response) => response.json(posts));
app.post("/posts", async (request,response) => {
  const body = request.body;
  if (!body || typeof body.author !== "string" || typeof body.body !== "string") {
    return response.sendStatus(400);
  }
  const post = await api.make_post({author:body.author, body:body.body});
  if (post === null) return response.sendStatus(400);
  if (posts.length === 128) return response.sendStatus(409);
  posts.push(post);
  return response.status(201).json(post);
});
app.use((error,_request,response,_next) => {
  if (error?.type === "entity.parse.failed") return response.sendStatus(400);
  if (error?.type === "entity.too.large") return response.sendStatus(413);
  return response.sendStatus(500);
});
app.listen(Number(portText), "127.0.0.1");
