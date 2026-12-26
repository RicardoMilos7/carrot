// Geometric warps: each output pixel reads one source position. a: 0 projective, 1 swirl, 2 bulge, 3 wave.
// b: 0 nearest, 1 bilinear, 2 bicubic. c: packed background color for positions outside the source.
fn sample_at(x: i32, y: i32) -> vec4f {
  if x < 0 || y < 0 || x >= i32(p.w) || y >= i32(p.h) {
    return premul(unpack4xU8Float(p.c));
  }
  return premul(load(u32(x), u32(y)));
}
fn cubic(t: f32) -> vec4f {
  let t2 = t * t;
  let t3 = t2 * t;
  return vec4f(-0.5 * t + t2 - 0.5 * t3, 1.0 - 2.5 * t2 + 1.5 * t3, 0.5 * t + 2.0 * t2 - 1.5 * t3, -0.5 * t2 + 0.5 * t3);
}
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let q = vec2f(f32(id.x) + 0.5, f32(y) + 0.5);
  var at = q;
  switch p.a {
    case 0u: {
      let z = p.f[2].x * q.x + p.f[2].y * q.y + p.f[2].z;
      if z <= 0.0000001 { dst[y * p.ow + id.x] = p.c; return; }
      at = vec2f(p.f[0].x * q.x + p.f[0].y * q.y + p.f[0].z, p.f[1].x * q.x + p.f[1].y * q.y + p.f[1].z) / z;
    }
    case 1u: {
      let d = q - p.f[0].xy;
      let k = 1.0 - sqrt(dot(d, d)) / p.f[0].z;
      if k > 0.0 {
        let angle = p.f[0].w * k * k;
        at = p.f[0].xy + vec2f(d.x * cos(angle) - d.y * sin(angle), d.x * sin(angle) + d.y * cos(angle));
      }
    }
    case 2u: {
      let d = q - p.f[0].xy;
      let k = 1.0 - sqrt(dot(d, d)) / p.f[0].z;
      if k > 0.0 { at = p.f[0].xy + d * (1.0 - p.f[0].w * k * k); }
    }
    default: {
      at = q + vec2f(p.f[0].x * sin(q.y * p.f[0].y + p.f[0].z), p.f[1].x * sin(q.x * p.f[1].y + p.f[1].z));
    }
  }
  if p.a != 0u {
    // These effects continue the edge instead of showing a background.
    at = clamp(at, vec2f(0.5), vec2f(f32(p.w), f32(p.h)) - 0.5);
  }
  if p.b == 0u {
    let n = vec2i(floor(at));
    store(id.x, y, straight(sample_at(n.x, n.y)));
    return;
  }
  let u = at - 0.5;
  let base = floor(u);
  let t = u - base;
  let n = vec2i(base);
  if p.b == 1u {
    let top = sample_at(n.x, n.y) * (1.0 - t.x) + sample_at(n.x + 1, n.y) * t.x;
    let bottom = sample_at(n.x, n.y + 1) * (1.0 - t.x) + sample_at(n.x + 1, n.y + 1) * t.x;
    store(id.x, y, straight(top * (1.0 - t.y) + bottom * t.y));
    return;
  }
  let wx = cubic(t.x);
  let wy = cubic(t.y);
  var sum = vec4f(0.0);
  for (var j = 0; j < 4; j++) {
    var row = vec4f(0.0);
    for (var i = 0; i < 4; i++) { row += sample_at(n.x + i - 1, n.y + j - 1) * wx[i]; }
    sum += row * wy[j];
  }
  store(id.x, y, straight(sum));
}
