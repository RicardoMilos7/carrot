// Composites aux, an RGBA8 image, over the source. a: blend mode, or 15 to
// multiply the source's alpha by its luma, b, c: size of the image on top.
// f[0].xy: its position, f[0].z: opacity. The formulas are those of W3C Compositing and Blending Level 1.
fn channel(mode: u32, b: f32, s: f32) -> f32 {
  switch mode {
    case 1u: { return b * s; }
    case 2u: { return b + s - b * s; }
    case 3u: { return hard_light(s, b); }
    case 4u: { return min(b, s); }
    case 5u: { return max(b, s); }
    case 6u: { if b <= 0.0 { return 0.0; } if s >= 1.0 { return 1.0; } return min(1.0, b / (1.0 - s)); }
    case 7u: { if b >= 1.0 { return 1.0; } if s <= 0.0 { return 0.0; } return 1.0 - min(1.0, (1.0 - b) / s); }
    case 8u: { return hard_light(b, s); }
    case 9u: {
      if s <= 0.5 { return b - (1.0 - 2.0 * s) * b * (1.0 - b); }
      var d = sqrt(b);
      if b <= 0.25 { d = ((16.0 * b - 12.0) * b + 4.0) * b; }
      return b + (2.0 * s - 1.0) * (d - b);
    }
    case 10u: { return abs(b - s); }
    case 11u: { return b + s - 2.0 * b * s; }
    case 12u: { return min(1.0, b + s); }
    case 13u: { return max(0.0, b - s); }
    case 14u: { if s <= 0.0 { return 1.0; } return min(1.0, b / s); }
    default: { return s; }
  }
}
fn hard_light(b: f32, s: f32) -> f32 {
  if s <= 0.5 { return b * 2.0 * s; }
  let k = 2.0 * s - 1.0;
  return b + k - b * k;
}
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let at = vec2i(i32(id.x), i32(y)) - vec2i(p.f[0].xy);
  if at.x < 0 || at.y < 0 || at.x >= i32(p.b) || at.y >= i32(p.c) {
    dst[y * p.ow + id.x] = src[y * p.w + id.x];
    return;
  }
  let back = load(id.x, y) / 255.0;
  let top = unpack4xU8Float(aux[u32(at.y) * p.b + u32(at.x)]) / 255.0;
  let ta = top.w * p.f[0].z;
  if p.a == 15u {
    store(id.x, y, vec4f(back.xyz, back.w * (1.0 - p.f[0].z + luma(top.xyz) * ta)) * 255.0);
    return;
  }
  let alpha = ta + back.w * (1.0 - ta);
  if ta <= 0.0 { dst[y * p.ow + id.x] = src[y * p.w + id.x]; return; }
  var color = vec3f(0.0);
  for (var c = 0; c < 3; c++) {
    let mixed = channel(p.a, back[c], top[c]);
    color[c] = ta * (1.0 - back.w) * top[c] + ta * back.w * mixed + (1.0 - ta) * back.w * back[c];
  }
  store(id.x, y, vec4f(color / alpha, alpha) * 255.0);
}
