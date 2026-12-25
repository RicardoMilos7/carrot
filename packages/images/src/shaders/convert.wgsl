// Packed 1, 2, 3, or 4-channel bytes to RGBA8. a: channels.
fn byte_at(i: u32) -> u32 {
  return (src[i >> 2u] >> ((i & 3u) * 8u)) & 255u;
}
@compute @workgroup_size(8, 8)
fn unpack(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let i = (y * p.ow + id.x) * p.a;
  var v = vec4u(byte_at(i), 0u, 0u, 255u);
  if p.a == 1u { v.y = v.x; v.z = v.x; }
  else if p.a == 2u { v.y = v.x; v.z = v.x; v.w = byte_at(i + 1u); }
  else { v.y = byte_at(i + 1u); v.z = byte_at(i + 2u); }
  dst[y * p.ow + id.x] = pack(v);
}
// RGBA8 to packed 1, 2, or 3-channel bytes, one output word per invocation. a: channels, b: words, ow: words per row.
fn channel_at(i: u32) -> u32 {
  let pixel = i / p.a;
  if pixel >= p.w * p.h { return 0u; }
  let v = src[pixel];
  let c = i % p.a;
  if p.a == 3u { return (v >> (c * 8u)) & 255u; }
  if c == 1u { return v >> 24u; }
  let color = unpack4xU8Float(v);
  return u32(floor(clamp(luma(color.xyz), 0.0, 255.0) + 0.5));
}
@compute @workgroup_size(8, 8)
fn repack(@builtin(global_invocation_id) id: vec3u) {
  let i = (id.y + p.y0) * p.ow + id.x;
  if id.x >= p.ow || i >= p.b { return; }
  let k = i * 4u;
  dst[i] = channel_at(k) | (channel_at(k + 1u) << 8u) | (channel_at(k + 2u) << 16u) | (channel_at(k + 3u) << 24u);
}
