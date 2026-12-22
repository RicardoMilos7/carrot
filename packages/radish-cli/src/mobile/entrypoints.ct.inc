// Stable C ABI consumed by the native Android and iOS hosts. The generated start
// export is separate because only the app wrapper knows its model factory.
c fn radish_mobile_abi_version(): u32 {
    1
}

c unsafe fn radish_mobile_resize(
    width: f64,
    height: f64,
    scale: f64,
    top: f64,
    right: f64,
    bottom: f64,
    left: f64,
    keyboard_bottom: f64,
): i32 {
    unsafe { __radish_entry.mobile_resize(width, height, scale, top, right, bottom, left, keyboard_bottom) }
}

c unsafe fn radish_mobile_frame(delta_ms: f64, out: CPtr<__radish_entry.MobileFrame>): i32 {
    unsafe { __radish_entry.mobile_frame(delta_ms, out) }
}

c unsafe fn radish_mobile_event(
    kind: i32,
    x: f64,
    y: f64,
    a: i32,
    b: i32,
    utf8: CPtr<u8>,
    len: usize,
): i32 {
    unsafe { __radish_entry.mobile_event(kind, x, y, a, b, utf8, len) }
}

c unsafe fn radish_mobile_accessibility(out: CPtr<__radish_entry.MobileBytes>): i32 {
    unsafe { __radish_entry.mobile_accessibility(out) }
}

c unsafe fn radish_mobile_stop() {
    unsafe { __radish_entry.mobile_stop() }
}
