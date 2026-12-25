// Shared by every image kernel. Pixels are packed RGBA8, red in the low byte.
struct Params {
  w: u32, h: u32,        // source size
  ow: u32, oh: u32,      // output size
  y0: u32,               // first output row of this strip
  a: u32, b: u32, c: u32,
  f: array<vec4f, 6>,
}
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;
@group(0) @binding(3) var<storage, read> aux: array<u32>;

fn load(x: u32, y: u32) -> vec4f {
  return unpack4xU8Float(src[y * p.w + x]);
}
fn unpack4xU8Float(v: u32) -> vec4f {
  return vec4f(vec4u(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u, v >> 24u));
}
fn load_clamped(x: i32, y: i32) -> vec4f {
  return load(u32(clamp(x, 0, i32(p.w) - 1)), u32(clamp(y, 0, i32(p.h) - 1)));
}
fn to_bytes(v: vec4f) -> vec4u {
  return vec4u(floor(clamp(v, vec4f(0.0), vec4f(255.0)) + 0.5));
}
fn pack(v: vec4u) -> u32 {
  return v.x | (v.y << 8u) | (v.z << 16u) | (v.w << 24u);
}
fn store(x: u32, y: u32, v: vec4f) {
  dst[y * p.ow + x] = pack(to_bytes(v));
}
// Straight alpha from color premultiplied by alpha / 255.
fn straight(v: vec4f) -> vec4f {
  if v.w <= 0.0 { return vec4f(0.0); }
  return vec4f(v.xyz * 255.0 / v.w, v.w);
}
fn premul(v: vec4f) -> vec4f {
  return vec4f(v.xyz * (v.w / 255.0), v.w);
}
fn luma(v: vec3f) -> f32 {
  return dot(v, vec3f(0.2126, 0.7152, 0.0722));
}
