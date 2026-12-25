// Two passes of a weighted sum along one axis. aux: first index per output position, then `a` weights for each.
// b: weigh color by alpha. The value between the passes is four floats.
@compute @workgroup_size(8, 8)
fn horizontal(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let first = aux[id.x];
  let weights = p.ow + id.x * p.a;
  var sum = vec4f(0.0);
  for (var k = 0u; k < p.a; k++) {
    let weight = bitcast<f32>(aux[weights + k]);
    var v = load(min(first + k, p.w - 1u), y);
    if p.b != 0u { v = premul(v); }
    sum += v * weight;
  }
  let at = (y * p.ow + id.x) * 4u;
  dst[at] = bitcast<u32>(sum.x);
  dst[at + 1u] = bitcast<u32>(sum.y);
  dst[at + 2u] = bitcast<u32>(sum.z);
  dst[at + 3u] = bitcast<u32>(sum.w);
}
@compute @workgroup_size(8, 8)
fn vertical(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let first = aux[y];
  let weights = p.oh + y * p.a;
  var sum = vec4f(0.0);
  for (var k = 0u; k < p.a; k++) {
    let weight = bitcast<f32>(aux[weights + k]);
    let at = (min(first + k, p.h - 1u) * p.w + id.x) * 4u;
    sum += bitcast<vec4f>(vec4u(src[at], src[at + 1u], src[at + 2u], src[at + 3u])) * weight;
  }
  if p.b != 0u { sum = straight(sum); }
  store(id.x, y, sum);
}
