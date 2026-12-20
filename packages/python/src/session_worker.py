"""Private CPython session worker for generated wheel bindings.

A private pipe notification follows the atomic reply file. State stays in one
owned Python process. This is a typed transport, not a sandbox.
"""
import importlib.util
import json
import os
from pathlib import Path
import sys


LIMIT = 1024 * 1024


def response(root, status, value=None):
    """Write at most LIMIT JSON bytes plus a status byte, then publish."""
    staged = root / "reply.tmp"
    wire = root / "reply.bin"
    if status == 0:
        count = 0
        try:
            with staged.open("wb") as stream:
                stream.write(b"\x00")
                encoder = json.JSONEncoder(ensure_ascii=False, allow_nan=False, separators=(",", ":"))
                for part in encoder.iterencode(value):
                    chunk = part.encode("utf-8")
                    count += len(chunk)
                    if count > LIMIT:
                        status = 23
                        break
                    stream.write(chunk)
        except (ValueError, TypeError, RecursionError, UnicodeError):
            status = 26
    if status:
        staged.write_bytes(bytes((status,)))
    os.replace(staged, wire)


def reject_constant(_):
    raise ValueError("nonfinite JSON constant")


def execute(adapter, root, incoming, outgoing):
    from_adapter = vars(adapter).get("carrot_session_dispatch")
    if not callable(from_adapter):
        return 21
    outgoing.write(b"\x01")
    stop = False
    while not stop:
        signal = incoming.read(1)
        if signal == b"":
            return 0
        if signal != b"\x01":
            return 29
        try:
            path = root / "request.json"
            with path.open("rb") as stream:
                raw = stream.read(LIMIT + 1)
            path.unlink()
        except OSError:
            return 29
        status, value = 0, None
        if len(raw) > LIMIT:
            status = 23
        else:
            try:
                request = json.loads(raw, parse_constant=reject_constant)
                if type(request) is not dict or set(request) != {"operation", "arguments"}:
                    raise ValueError("invalid request envelope")
                operation = request["operation"]
                arguments = request["arguments"]
                if not isinstance(operation, str) or not operation.isascii() or not operation.isidentifier():
                    raise ValueError("invalid operation")
                if type(arguments) is not dict:
                    raise ValueError("expected named arguments")
            except (ValueError, UnicodeError, RecursionError):
                status = 25
            else:
                stop = operation == "close"
                try:
                    value = from_adapter(operation, arguments)
                except Exception as failure:
                    errors = vars(adapter)
                    status = 22
                    for name, code in (("_CarrotArgumentError", 25), ("_CarrotResultTypeError", 28),
                                       ("_CarrotInvalidHandle", 29), ("_CarrotMissingCallable", 21)):
                        if type(failure) is errors.get(name):
                            status = code
                            break
        response(root, status, value)
        outgoing.write(b"\x01")
    return 0


def main():
    adapter_path, directory, import_root, expected = sys.argv[1:]
    if sys.implementation.name != "cpython" or ".".join(map(str, sys.version_info[:3])) != expected:
        return 27

    # Reserve the pipes for the protocol. Imports or native wheels accidentally
    # using ordinary stdin/stdout get /dev/null, not the command stream.
    with os.fdopen(os.dup(0), "rb", buffering=0) as incoming:
        with os.fdopen(os.dup(1), "wb", buffering=0) as outgoing:
            with open(os.devnull, "rb+") as null:
                os.dup2(null.fileno(), 0)
                os.dup2(null.fileno(), 1)
            if import_root:
                sys.path.append(import_root)
            try:
                spec = importlib.util.spec_from_file_location("_carrot_python_session_adapter", adapter_path)
                if spec is None or spec.loader is None:
                    return 21
                adapter = importlib.util.module_from_spec(spec)
                sys.modules[spec.name] = adapter
                spec.loader.exec_module(adapter)
            except Exception:
                return 22
            return execute(adapter, Path(directory), incoming, outgoing)


if __name__ == "__main__":
    sys.exit(main())
