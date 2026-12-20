"""A loopback-only social feed: a real FastAPI host calls typed Carrot code."""
from pathlib import Path
import sys
import threading

WORK, RUNNER, SCHEMA, WHEELS_FASTAPI, WHEELS_UVICORN, PORT = sys.argv[1:]
if sys.implementation.name != "cpython" or sys.version_info[:3] != (3, 12, 16):
    raise SystemExit("This example pins CPython 3.12.16.")
sys.path.extend((WORK, WHEELS_FASTAPI, WHEELS_UVICORN))

import carrot_exports  # noqa: E402
from fastapi import FastAPI, HTTPException  # noqa: E402
from fastapi.responses import PlainTextResponse  # noqa: E402
from pydantic import BaseModel  # noqa: E402
import uvicorn  # noqa: E402

exports = carrot_exports.load(Path(RUNNER), Path(SCHEMA))
posts = []
guard = threading.Lock()
app = FastAPI(title="Carrot social feed")


class NewPost(BaseModel):
    author: str
    body: str


@app.get("/health", response_class=PlainTextResponse)
def health():
    return "ok"


@app.get("/posts")
def list_posts():
    with guard:
        return posts.copy()


@app.post("/posts", status_code=201)
def add_post(request: NewPost):
    post = exports.make_post(author=request.author, body=request.body)
    if post is None:
        raise HTTPException(400, detail="Invalid author or body byte length")
    with guard:
        if len(posts) >= 128:
            raise HTTPException(409, detail="This example feed is full")
        posts.append(post)
    return post


if __name__ == "__main__":
    uvicorn.run(app, host="127.0.0.1", port=int(PORT), log_level="warning")
