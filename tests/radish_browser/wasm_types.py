"""Read the core Wasm function types emitted by the browser backend."""

WASM_V1 = b"\x00asm\x01\x00\x00\x00"
# Single-byte scalar, vector and reference types. The LLVM output used here
# does not emit GC recursive type groups or typed reference encodings.
VALUE_TYPES = frozenset((0x7F, 0x7E, 0x7D, 0x7C, 0x7B, 0x70, 0x6F))


def read_uleb32(data, offset, end):
    value = 0
    for shift in range(0, 35, 7):
        if offset == end:
            raise ValueError("truncated Wasm u32")
        byte = data[offset]
        offset += 1
        if shift == 28 and byte >= 16:
            raise ValueError("overflowing Wasm u32")
        value |= (byte & 0x7F) << shift
        if byte & 0x80 == 0:
            return value, offset
    raise AssertionError("unreachable Wasm u32 length")


def read_value_types(data, offset, end):
    count, offset = read_uleb32(data, offset, end)
    if count > end - offset:
        raise ValueError("truncated Wasm value type vector")
    if any(tag not in VALUE_TYPES for tag in data[offset:offset + count]):
        raise ValueError("unexpected type in Wasm value type vector")
    return count, offset + count


def function_arities(data):
    """Return parameter counts for all function signatures in the type section."""
    if not data.startswith(WASM_V1):
        raise ValueError("expected a core Wasm v1 module")
    offset = len(WASM_V1)
    while offset < len(data):
        section_id = data[offset]
        length, start = read_uleb32(data, offset + 1, len(data))
        end = start + length
        if end > len(data):
            raise ValueError("truncated Wasm section")
        if section_id == 1:
            count, offset = read_uleb32(data, start, end)
            arities = []
            for _ in range(count):
                if offset == end or data[offset] != 0x60:
                    raise ValueError("expected an ordinary Wasm function type")
                params, offset = read_value_types(data, offset + 1, end)
                _, offset = read_value_types(data, offset, end)
                arities.append(params)
            if offset != end:
                raise ValueError("trailing bytes in Wasm type section")
            return arities
        offset = end
    raise ValueError("Wasm module has no type section")
