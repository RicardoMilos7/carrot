// Color operations that read one pixel.
// f[0..3]: rows for r, g, b, a over (r, g, b, a). f[4]: offsets in 0..255.
@compute @workgroup_size(8, 8)
fn matrix(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let v = load(id.x, y);
  store(id.x, y, vec4f(dot(p.f[0], v), dot(p.f[1], v), dot(p.f[2], v), dot(p.f[3], v)) + p.f[4]);
}
// aux: 256 words, the red, green, blue, and alpha tables in the four bytes.
@compute @workgroup_size(8, 8)
fn table(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let v = src[y * p.w + id.x];
  dst[y * p.ow + id.x] = (aux[v & 255u] & 0xffu) | (aux[(v >> 8u) & 255u] & 0xff00u)
    | (aux[(v >> 16u) & 255u] & 0xff0000u) | (aux[v >> 24u] & 0xff000000u);
}
fn mix_bits(v: u32) -> u32 {
  let state = v * 747796405u + 2891336453u;
  let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
  return (word >> 22u) ^ word;
}
// a: 0 vibrance, 1 vignette, 2 noise, 3 chroma key. b, c: integer parameters.
@compute @workgroup_size(8, 8)
fn point(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  var v = load(id.x, y);
  switch p.a {
    case 0u: {
      let high = max(v.x, max(v.y, v.z));
      let low = min(v.x, min(v.y, v.z));
      let gray = luma(v.xyz);
      let k = 1.0 + p.f[0].x * (1.0 - (high - low) / 255.0);
      v = vec4f(vec3f(gray) + (v.xyz - vec3f(gray)) * k, v.w);
    }
    case 1u: {
      let half_size = vec2f(f32(p.w), f32(p.h)) * 0.5;
      let d = (vec2f(f32(id.x), f32(y)) + 0.5 - half_size) / half_size;
      let r = sqrt(dot(d, d) * 0.5);
      let t = clamp((r - p.f[0].y) / max(1.0 - p.f[0].y, 0.000001), 0.0, 1.0);
      v = vec4f(v.xyz * (1.0 - p.f[0].x * t * t * (3.0 - 2.0 * t)), v.w);
    }
    case 2u: {
      let span = p.b * 2u + 1u;
      let seed = mix_bits(p.c + mix_bits(id.x + mix_bits(y)));
      var n = vec3i(i32(mix_bits(seed) % span));
      if p.f[0].x == 0.0 {
        n.y = i32(mix_bits(seed + 1u) % span);
        n.z = i32(mix_bits(seed + 2u) % span);
      }
      v = vec4f(v.xyz + vec3f(n - vec3i(i32(p.b))), v.w);
    }
    default: {
      let delta = v.xyz - p.f[0].xyz;
      let y_delta = dot(delta, vec3f(0.299, 0.587, 0.114));
      let cb = (delta.z - y_delta) * 0.564;
      let cr = (delta.x - y_delta) * 0.713;
      let d = sqrt(cb * cb + cr * cr);
      v.w *= clamp((d - p.f[1].x) / max(p.f[1].y, 0.000001), 0.0, 1.0);
    }
  }
  store(id.x, y, v);
}
