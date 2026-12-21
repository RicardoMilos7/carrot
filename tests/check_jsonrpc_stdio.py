"""Verify JSON-RPC framing through child-process pipes and same-process Linux pipes."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""


def frame(message):
    body = json.dumps(message, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    return f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body


def frames(stream):
    while stream:
        header, marker, rest = stream.partition(b"\r\n\r\n")
        assert marker and header.startswith(b"Content-Length: "), header
        length = int(header.removeprefix(b"Content-Length: "))
        assert 0 < length <= len(rest), (length, len(rest))
        yield json.loads(rest[:length])
        stream = rest[length:]


def verify(server):
    query = {"jsonrpc": "2.0", "method": "echo", "params": {"message": "Hello 🥕"}, "id": "request-1"}
    notify = {"jsonrpc": "2.0", "method": "echo", "params": [12]}
    unknown = {"jsonrpc": "2.0", "method": "missing", "id": 2}
    batch_query = dict(query, id="batch-1")
    batch = [batch_query, notify, 123, unknown]
    request_bytes = b"".join(map(frame, (query, notify, unknown, batch, [notify])))
    result = subprocess.run([server], input=request_bytes, capture_output=True, timeout=15, check=True)
    assert not result.stderr, result.stderr
    assert list(frames(result.stdout)) == [
        {"jsonrpc": "2.0", "result": query["params"], "id": "request-1"},
        {"jsonrpc": "2.0", "error": {"code": -32601, "message": "Method not found"}, "id": 2},
        [
            {"jsonrpc": "2.0", "result": query["params"], "id": "batch-1"},
            {"jsonrpc": "2.0", "error": {"code": -32600, "message": "Invalid Request"}, "id": None},
            {"jsonrpc": "2.0", "error": {"code": -32601, "message": "Method not found"}, "id": 2},
        ],
    ], result.stdout

    # Incomplete input must return a framing error, not wait again after EOF.
    truncated = subprocess.run(
        [server], input=b"Content-Length: 8\r\n\r\n{}", capture_output=True, timeout=15,
    )
    assert truncated.returncode != 0 and not truncated.stdout, truncated


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / f"carrot{SUFFIX}")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="carrot-jsonrpc-stdio-") as work:
        env = os.environ | {"CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_TARGET_DIR": str(Path(work) / "target")}
        examples = ROOT / "packages" / "jsonrpc" / "examples"
        example = examples / "stdio_echo.ct"
        for profile in ("debug", "release"):
            target = Path(work) / f"rpc-{profile}{SUFFIX}"
            flags = ["--release"] if profile == "release" else []
            subprocess.run(
                [str(args.carrot.resolve()), "build", "--offline", str(example), "-o", str(target), *flags],
                cwd=ROOT, env=env, timeout=180, check=True,
            )
            verify(str(target))
            print(f"JSON-RPC stdio ({profile}): Unicode, mixed batches, notification silence, errors, and EOF passed")
            if sys.platform == "linux":
                pipe_target = Path(work) / f"rpc-in-process-{profile}"
                subprocess.run(
                    [str(args.carrot.resolve()), "build", "--offline", str(examples / "in_process_pipe.ct"),
                     "-o", str(pipe_target), *flags],
                    cwd=ROOT, env=env, timeout=180, check=True,
                )
                subprocess.run([str(pipe_target)], env=env, timeout=15, check=True)
                print(f"JSON-RPC same-process anonymous pipes ({profile}): call, notification, EOF passed")


if __name__ == "__main__":
    main()
