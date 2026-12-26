// Integer pixel moves (crop, flips, quarter turns) and nearest-neighbor scaling. a: 1 scales, 0 moves.
// f[0..2]: source x = f0.x*x + f0.y*y + f0.z, source y = f1.x*x + f1.y*y + f1.z.
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  if p.a == 1u {
    dst[y * p.ow + id.x] = src[(y * p.h / p.oh) * p.w + id.x * p.w / p.ow];
    return;
  }
  let at = vec2i(vec2u(id.x, y));
  let m0 = vec3i(p.f[0].xyz);
  let m1 = vec3i(p.f[1].xyz);
  let sx = u32(m0.x * at.x + m0.y * at.y + m0.z);
  let sy = u32(m1.x * at.x + m1.y * at.y + m1.z);
  dst[y * p.ow + id.x] = src[sy * p.w + sx];
}
