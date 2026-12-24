"""Small stdio protocol probe for actual CLI-generated foreign binding indexes.

The caller prepares a project with an explicit fetch/build, then disconnects its
test registry before this probe. No toolchain or application is run by the
probe except the Carrot language server itself.
"""
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
from urllib.parse import unquote


def _messages(binary):
    wire = io.BytesIO(binary)
    while True:
        line = wire.readline()
        if not line:
            return
        headers = {}
        while line.strip():
            key, value = line.decode("ascii").split(":", 1)
            headers[key.lower().strip()] = value.strip()
            line = wire.readline()
        length = int(headers["content-length"])
        payload = wire.read(length)
        assert len(payload) == length, "short LSP response"
        yield json.loads(payload)


def _same_uri(url, source):
    lhs, rhs = unquote(url), unquote(source.resolve().as_uri())
    return os.path.normcase(lhs) == os.path.normcase(rhs)


def verify_callable(carrot, project, env, *, alias, call, name, types, docs,
                    upstream=None, source_text=None):
    """Check completion, hover, signature, and definition of one generated callable.

    `call` is a unique prefix ending with the function's opening parenthesis,
    for example `"counter.increment("`. The source-map key can be qualified
    (e.g. `"Counter.increment"`). A missing `upstream` checks the generated
    Carrot fallback location, not a potentially unrelated registry URL.
    """
    project = Path(project).resolve()
    indexes = list((project / "target/carrot/foreign/v1").glob("*/index.json"))
    matches = [
        (index, module)
        for index in indexes
        for module in json.loads(index.read_bytes())["modules"]
        if module["alias"] == alias
    ]
    assert len(matches) == 1, (alias, indexes, matches)
    index, module = matches[0]
    binding = index.parent / module["file"]
    lock = project / "carrot.foreign.lock"
    watch_bytes = {path: path.read_bytes() for path in (index, binding, lock, project / "carrot.toml")}

    source = project / "src/main.ct"
    text = source.read_text(encoding="utf-8") if source_text is None else source_text
    assert call.endswith(name + "("), call
    start = text.index(call) + len(call) - len(name) - 1
    document = {"uri": source.as_uri()}
    frames = bytearray()

    def send(method, params=None, request=None):
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if request is not None:
            msg["id"] = request
        payload = json.dumps(msg).encode("utf-8")
        frames.extend(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)

    def at(offset):
        prefix = text[:offset]
        return {"textDocument": document, "position": {
            "line": prefix.count("\n"),
            "character": len(prefix.rsplit("\n", 1)[-1].encode("utf-16-le")) // 2}}

    send("initialize", {"rootUri": project.as_uri(), "capabilities": {}}, 1)
    send("initialized", {})
    send("textDocument/didOpen", {"textDocument": {**document, "languageId": "carrot", "version": 1, "text": text}})
    send("textDocument/completion", at(start), 2)
    send("textDocument/hover", at(start + 1), 3)
    send("textDocument/signatureHelp", at(start + len(name) + 1), 4)
    send("textDocument/definition", at(start + 1), 5)
    send("shutdown", request=6)
    send("exit")
    result = subprocess.run([carrot, "lsp"], cwd=project, env=env, input=frames, capture_output=True, timeout=60)
    assert result.returncode == 0, result.stderr.decode("utf-8", "replace")
    replies = {}
    for message in _messages(result.stdout):
        if "id" in message:
            assert "error" not in message, message
            replies[message["id"]] = message["result"]

    assert replies[1]["capabilities"]["positionEncoding"] == "utf-16", replies[1]
    matches = [item for item in replies[2]["items"] if item["label"] == name]
    assert len(matches) == 1, (name, [item["label"] for item in replies[2]["items"]])
    completion = matches[0]
    contents = replies[3]["contents"]["value"]
    signature = replies[4]["signatures"][0]
    for part in types:
        assert part in completion["detail"], completion
        assert part in contents, contents
        assert part in signature["label"], signature
    assert docs in completion["documentation"]["value"], completion
    assert docs in contents, contents
    assert docs in signature["documentation"]["value"], signature
    resolved = replies[5]
    locations = resolved if isinstance(resolved, list) else [resolved]
    assert any(_same_uri(loc["uri"], binding) for loc in locations if loc), locations
    if upstream is not None:
        key, suffix = upstream
        origins = module.get("origins", [])
        if "origin_map" in module:
            pointer = module["origin_map"]
            data = (index.parent / pointer["file"]).read_bytes()
            assert hashlib.sha256(data).hexdigest() == pointer["sha256"], pointer
            origins = json.loads(data)
        [origin] = [origin for origin in origins if origin["item"] == key]
        assert origin["file"].endswith(suffix), origin
        [loc] = [loc for loc in locations if loc and _same_uri(loc["uri"], index.parent / origin["file"])]
        assert loc["range"]["start"] == {"line": origin["line"] - 1, "character": origin["column"] - 1}, loc
    assert all(path.read_bytes() == before for path, before in watch_bytes.items()), "LSP rewrote project/cache bytes"
