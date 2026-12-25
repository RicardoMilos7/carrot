// Operations that read a square around each pixel; positions past an edge use the edge pixel. a: radius.
// aux: the (2a+1)^2 weights. f[0].x: offset added to each color channel. Alpha is kept.
@compute @workgroup_size(8, 8)
fn convolve(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let r = i32(p.a);
  var sum = vec3f(0.0);
  var k = 0u;
  for (var dy = -r; dy <= r; dy++) {
    for (var dx = -r; dx <= r; dx++) {
      sum += load_clamped(i32(id.x) + dx, i32(y) + dy).xyz * bitcast<f32>(aux[k]);
      k++;
    }
  }
  store(id.x, y, vec4f(sum + p.f[0].x, load(id.x, y).w));
}
@compute @workgroup_size(8, 8)
fn sobel(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  var n: array<f32, 9>;
  for (var k = 0; k < 9; k++) {
    n[k] = luma(load_clamped(i32(id.x) + k % 3 - 1, i32(y) + k / 3 - 1).xyz);
  }
  let gx = n[2] + 2.0 * n[5] + n[8] - n[0] - 2.0 * n[3] - n[6];
  let gy = n[6] + 2.0 * n[7] + n[8] - n[0] - 2.0 * n[1] - n[2];
  store(id.x, y, vec4f(vec3f(sqrt(gx * gx + gy * gy) * p.f[0].x), load(id.x, y).w));
}
// The middle value of each channel, found by halving the range of values eight times.
@compute @workgroup_size(8, 8)
fn median(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let r = i32(p.a);
  let rank = (2u * p.a + 1u) * (2u * p.a + 1u) / 2u;
  var low = vec4f(0.0);
  var high = vec4f(255.0);
  for (var step = 0; step < 8; step++) {
    let middle = floor((low + high) * 0.5);
    var count = vec4u(0u);
    for (var dy = -r; dy <= r; dy++) {
      for (var dx = -r; dx <= r; dx++) {
        count += select(vec4u(0u), vec4u(1u), load_clamped(i32(id.x) + dx, i32(y) + dy) <= middle);
      }
    }
    let above = count > vec4u(rank);
    high = select(high, middle, above);
    low = select(middle + 1.0, low, above);
  }
  store(id.x, y, high);
}
// One axis of a square minimum (c == 0) or maximum. b: 0 horizontal, 1 vertical.
@compute @workgroup_size(8, 8)
fn extreme(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let r = i32(p.a);
  var v = load(id.x, y);
  for (var d = -r; d <= r; d++) {
    let other = load_clamped(i32(id.x) + select(d, 0, p.b == 1u), i32(y) + select(0, d, p.b == 1u));
    v = select(min(v, other), max(v, other), p.c != 0u);
  }
  store(id.x, y, v);
}
// f[0].x: 1 / (2 sigma_space^2), f[0].y: 1 / (2 sigma_color^2).
@compute @workgroup_size(8, 8)
fn bilateral(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let r = i32(p.a);
  let center = load(id.x, y);
  var sum = vec3f(0.0);
  var total = 0.0;
  for (var dy = -r; dy <= r; dy++) {
    for (var dx = -r; dx <= r; dx++) {
      let v = load_clamped(i32(id.x) + dx, i32(y) + dy);
      let d = v.xyz - center.xyz;
      let weight = exp(-(f32(dx * dx + dy * dy) * p.f[0].x + dot(d, d) * p.f[0].y));
      sum += v.xyz * weight;
      total += weight;
    }
  }
  store(id.x, y, vec4f(sum / total, center.w));
}
// aux: the blurred image. f[0].x: amount, f[0].y: threshold.
@compute @workgroup_size(8, 8)
fn unsharp(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let v = load(id.x, y);
  let d = v.xyz - unpack4xU8Float(aux[y * p.w + id.x]).xyz;
  let kept = select(vec3f(0.0), d, abs(d) >= vec3f(p.f[0].y));
  store(id.x, y, vec4f(v.xyz + kept * p.f[0].x, v.w));
}
// aux: the blurred image. f[0]: the color, f[1].xy: the offset.
@compute @workgroup_size(8, 8)
fn shadow(@builtin(global_invocation_id) id: vec3u) {
  let y = id.y + p.y0;
  if id.x >= p.ow || y >= p.oh { return; }
  let v = load(id.x, y);
  let at = vec2i(i32(id.x), i32(y)) - vec2i(p.f[1].xy);
  var below = 0.0;
  if at.x >= 0 && at.y >= 0 && at.x < i32(p.w) && at.y < i32(p.h) {
    below = unpack4xU8Float(aux[u32(at.y) * p.w + u32(at.x)]).w / 255.0 * p.f[0].w / 255.0;
  }
  let a = v.w / 255.0;
  let alpha = a + below * (1.0 - a);
  if alpha <= 0.0 { store(id.x, y, vec4f(0.0)); return; }
  store(id.x, y, vec4f((v.xyz * a + p.f[0].xyz * below * (1.0 - a)) / alpha, alpha * 255.0));
}
