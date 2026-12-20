"""Generated runtime adapter. Only executed after an application calls a trusted wheel."""
import asyncio
import dataclasses
import importlib
import inspect
import math


class _CarrotArgumentError(TypeError):
    """The supplied values could not be represented by the agreed binding schema."""


class _CarrotResultTypeError(TypeError):
    """The Python result did not match the statically selected binding schema."""


class _CarrotInvalidHandle(RuntimeError):
    """The operation requires the session's open instance."""


class _CarrotMissingCallable(ValueError):
    """The expected public Python class or binding is not available."""


_session_state = None


def _session_class(name):
    value = vars(importlib.import_module(_module_name)).get(name)
    if not isinstance(value, type):
        raise _CarrotMissingCallable("expected a declared Python class")
    return value


def _session_open(name, mode, factory):
    global _session_state
    if _session_state is not None:
        raise _CarrotInvalidHandle("session already owns an instance")
    instance = factory()
    if type(instance) is not _session_class(name):
        raise _CarrotResultTypeError("constructor returned a different runtime type")
    if mode == "context":
        entered = type(instance).__enter__(instance)
        if entered is not instance:
            type(instance).__exit__(instance, None, None, None)
            raise _CarrotResultTypeError("context returned a different object")
    _session_state = (name, mode, instance)
    return True


def _session_object(name):
    if _session_state is None or _session_state[0] != name:
        raise _CarrotInvalidHandle("instance is missing or has a different type")
    return _session_state[2]


def _session_close():
    global _session_state
    state, _session_state = _session_state, None
    if state is not None:
        _, mode, instance = state
        if mode == "context":
            type(instance).__exit__(instance, None, None, None)
        elif mode == "close":
            instance.close()
    return True


def get_constant(name):
    module = vars(importlib.import_module(_module_name))
    if name not in module:
        raise _CarrotMissingCallable("declared Python constant is unavailable")
    return module[name]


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
        raise _CarrotArgumentError("expected named record or positional list")
    return asyncio.run(value) if inspect.iscoroutine(value) else value


def _union_match(schema, value):
    """Select by exact runtime shape, never by coercion or declaration order."""
    kind = schema[0]
    if kind == "record":
        name = schema[1]
        representation, _ = _records[name]
        if representation == "dict":
            return type(value) is dict
        cls = vars(importlib.import_module(_module_name)).get(name)
        return isinstance(cls, type) and type(value) is cls
    if kind == "list":
        return type(value) in (list, tuple)
    if kind in ("tuple", "tuple_of"):
        return type(value) is tuple
    if kind in ("set", "frozenset"):
        return type(value) is (set if kind == "set" else frozenset)
    target = {"bool": bool, "int": int, "float": float, "str": str, "bytes": bytes, "map": dict}
    return type(value) is target.get(kind)


def convert(schema, value, outbound):
    kind = schema[0]
    shape_error = _CarrotResultTypeError if outbound else _CarrotArgumentError
    if kind == "union":
        alternatives = schema[1]
        if outbound:
            choices = [(tag, t) for tag, t in alternatives if _union_match(t, value)]
            if len(choices) != 1:
                raise shape_error("Python value has no unique union alternative")
            tag, t = choices[0]
            return {tag: convert(t, value, True)}
        if type(value) is not dict or len(value) != 1:
            raise shape_error("expected a single tagged Carrot union value")
        tag, raw = next(iter(value.items()))
        for candidate, t in alternatives:
            if candidate == tag:
                return convert(t, raw, False)
        raise shape_error("unknown Carrot union alternative")
    if kind == "record":
        name = schema[1]
        representation, fields = _records[name]
        keys = tuple(key for key, _ in fields)
        if representation == "dict":
            if type(value) is not dict or set(value) != set(keys):
                raise shape_error("TypedDict keys do not match the verified declaration")
            return {key: convert(spec, value[key], outbound) for key, spec in fields}
        cls = vars(importlib.import_module(_module_name)).get(name)
        if not isinstance(cls, type):
            raise shape_error("Python class does not match the verified declaration")
        if representation == "dataclass":
            if not dataclasses.is_dataclass(cls) or tuple(field.name for field in dataclasses.fields(cls)) != keys:
                raise shape_error("dataclass fields do not match the verified declaration")
        elif not issubclass(cls, tuple) or getattr(cls, "_fields", None) != keys:
            raise shape_error("NamedTuple fields do not match the verified declaration")
        if outbound:
            if type(value) is not cls:
                raise shape_error("Python record value has an unexpected type")
            return {key: convert(spec, getattr(value, key), True) for key, spec in fields}
        if type(value) is not dict or set(value) != set(keys):
            raise shape_error("Carrot record fields do not match the verified declaration")
        return cls(**{key: convert(spec, value[key], False) for key, spec in fields})
    if kind == "optional":
        return None if value is None else convert(schema[1], value, outbound)
    if kind == "list" and type(value) in (list, tuple):
        return [convert(schema[1], item, outbound) for item in value]
    if kind in ("tuple", "tuple_of"):
        expected = tuple if outbound else list
        if type(value) is not expected:
            raise shape_error("expected a tuple value")
        if kind == "tuple":
            fields = schema[1]
            if len(fields) != len(value):
                raise shape_error("wrong number of Python tuple elements")
            converted = [convert(t, item, outbound) for t, item in zip(fields, value)]
        else:
            converted = [convert(schema[1], item, outbound) for item in value]
        return converted if outbound else tuple(converted)
    if kind in ("set", "frozenset"):
        set_type = set if kind == "set" else frozenset
        if type(value) is not (set_type if outbound else list):
            raise shape_error("expected a homogeneous set value")
        converted = [convert(schema[1], item, outbound) for item in value]
        if outbound:
            return sorted(converted)
        out = set_type(converted)
        if len(out) != len(converted):
            raise shape_error("Carrot set values may not contain duplicates")
        return out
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
    raise shape_error(f"Python result or argument does not satisfy {kind}")
