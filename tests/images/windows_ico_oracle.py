"""Check the legacy two-pixel AND-mask fixture with the actual Win32 renderer.

No screen or clipboard is needed. Render the icon into an in-memory blue DIB:
the red pixel must cover the background and the transparent pixel must leave it.
"""
import base64
import ctypes as C
from ctypes import wintypes as W
import struct
import sys


def main():
    if sys.platform != "win32":
        raise SystemExit("Windows is required for the native icon oracle")
    user, gdi = C.WinDLL("user32", use_last_error=True), C.WinDLL("gdi32", use_last_error=True)

    def bind(dll, name, result, *args):
        f = getattr(dll, name)
        f.argtypes, f.restype = args, result
        return f

    ptr, handle = C.c_void_p, W.HANDLE
    create_icon = bind(user, "CreateIconFromResourceEx", handle, ptr, W.DWORD, W.BOOL, W.DWORD, C.c_int, C.c_int, W.UINT)
    create_dc = bind(gdi, "CreateCompatibleDC", handle, handle)
    create_dib = bind(gdi, "CreateDIBSection", handle, handle, ptr, W.UINT, C.POINTER(ptr), handle, W.DWORD)
    select = bind(gdi, "SelectObject", handle, handle, handle)
    draw = bind(user, "DrawIconEx", W.BOOL, handle, C.c_int, C.c_int, handle, C.c_int, C.c_int, W.UINT, handle, W.UINT)
    destroy = bind(user, "DestroyIcon", W.BOOL, handle)
    delete = bind(gdi, "DeleteObject", W.BOOL, handle)
    delete_dc = bind(gdi, "DeleteDC", W.BOOL, handle)
    flush = bind(gdi, "GdiFlush", W.BOOL)
    icon_bytes = base64.b64decode("AAABAAEAAgEAAAEAIAA0AAAAFgAAACgAAAACAAAAAgAAAAEAIAAAAAAADAAAAAAAAAAAAAAAAAAAAAAAAAAAAP8AAAAAAEAAAAA=")
    dib = C.create_string_buffer(icon_bytes[22:])
    info = C.create_string_buffer(struct.pack("<IiiHHIIiiII", 40, 2, -1, 1, 32, 0, 8, 0, 0, 0, 0))
    icon = dc = bmp = old = None
    try:
        icon = create_icon(dib, len(icon_bytes) - 22, True, 0x30000, 2, 1, 0)
        dc = create_dc(None)
        pixels = ptr()
        bmp = create_dib(dc, info, 0, C.byref(pixels), None, 0)
        if not (icon and dc and bmp and pixels.value):
            raise C.WinError(C.get_last_error())
        old = select(dc, bmp)
        if not old:
            raise C.WinError(C.get_last_error())
        row = (C.c_uint32 * 2).from_address(pixels.value)
        row[:] = [0x0000ff, 0x0000ff]
        if not draw(dc, 0, 0, icon, 2, 1, 0, None, 3) or not flush():  # DI_NORMAL
            raise C.WinError(C.get_last_error())
        actual = [v & 0xffffff for v in row]
        if actual != [0xff0000, 0x0000ff]:
            raise AssertionError(f"Win32 legacy ICO pixels on blue: {actual!r}")
    finally:
        if old:
            select(dc, old)
        if bmp:
            delete(bmp)
        if dc:
            delete_dc(dc)
        if icon:
            destroy(icon)


if __name__ == "__main__":
    main()
