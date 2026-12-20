"""Generated runtime adapter. Only executed after an application calls a trusted wheel."""
import asyncio
import importlib
import inspect
import math


def get_callable(name):
    if not name or not name.isascii() or not name.isidentifier() or name.startswith("_"):
        raise ValueError("not a public Python module function")
    function = vars(importlib.import_module(_module_name)).get(name)
    if not (inspect.isroutine(function) or inspect.iscoroutinefunction(function)):
        raise ValueError("not a Python module function")
    return function


def carrot_dynamic_call(name, arguments):
    function = get_callable(name)
    if type(arguments) is dict:
        value = function(**arguments)
    elif type(arguments) is list:
        value = function(*arguments)
    else:
        raise TypeError("expected named record or positional list")
    return asyncio.run(value) if inspect.iscoroutine(value) else value


def convert(schema, value, outbound):
    kind = schema[0]
    if kind == "optional":
        return None if value is None else convert(schema[1], value, outbound)
    if kind == "list" and type(value) in (list, tuple):
        return [convert(schema[1], item, outbound) for item in value]
    if kind == "map" and type(value) is dict and all(type(k) is str for k in value):
        return {key: convert(schema[1], item, outbound) for key, item in value.items()}
    if kind == "bytes":
        if outbound and type(value) is bytes:
            return list(value)
        if not outbound and type(value) is list and all(type(x) is int and 0 <= x <= 255 for x in value):
            return bytes(value)
    if kind == "none" and value is None and outbound:
        return True
    if kind == "bool" and type(value) is bool:
        return value
    if kind == "int" and type(value) is int and -(2**63) <= value < 2**63:
        return value
    if kind == "float" and type(value) in (float, int) and math.isfinite(value):
        return float(value)
    if kind == "str" and type(value) is str:
        return value
    raise TypeError(f"Python result or argument does not satisfy {kind}")
