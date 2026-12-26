// Runs a batch of draws over tiles of the canvas: each pixel applies, in order, the draws whose bounds touch its tile.
// It mirrors draw.ct and paint.ct, and rounds to a byte after each draw as they do.
struct Params {
  width: u32,    // of the canvas, in pixels
  rows: u32,     // in the buffer
  top: u32,      // the canvas row of the buffer's first row
  first: u32,    // the first buffer row of this dispatch
  tiles: u32,    // where the tile index starts in `d`
  across: u32,   // tiles in a row
  pad0: u32,
  pad1: u32,
}
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read_write> pixels: array<u32>;
@group(0) @binding(2) var<storage, read> d: array<u32>;

// The words of a draw; see `encode` in batch.ct.
const ROWS = 4u; const MODE = 5u; const KIND = 6u; const COLOR = 7u; const COUNT = 8u; const SPREAD = 9u;
const CLIP = 10u; const CLIP_X = 11u; const CLIP_Y = 12u; const CLIP_W = 13u; const CLIP_H = 14u; const FILTER = 15u;
const MAP = 16u; const FOCUS = 22u; const IMAGE_W = 24u; const IMAGE_H = 25u;

fn real(at: u32) -> f32 { return bitcast<f32>(d[at]); }
fn unpack(v: u32) -> vec4f { return vec4f(f32(v & 255u), f32((v >> 8u) & 255u), f32((v >> 16u) & 255u), f32(v >> 24u)); }
fn whole(v: vec4f) -> vec4f { return clamp(floor(v + 0.5), vec4f(0.0), vec4f(255.0)); }

fn coverage(op: u32, x: u32, y: u32) -> f32 {
  let row = d[op + ROWS] + y - d[op + 1u];
  let left = f32(x);
  var sum = 0.0;
  for (var i = d[row]; i < d[row + 1u]; i += 2u) {
    sum += max(0.0, min(real(i + 1u), left + 1.0) - max(real(i), left));
  }
  sum = min(sum * 0.25, 1.0);
  let clip = d[op + CLIP];
  if clip != 0u {
    let cx = x - d[op + CLIP_X];
    let cy = y - d[op + CLIP_Y];
    let w = d[op + CLIP_W];
    if cx >= w || cy >= d[op + CLIP_H] { return 0.0; }
    sum *= real(clip + cy * w + cx);
  }
  return sum;
}

// Between two straight colors in premultiplied alpha.
fn mix_colors(a: vec4f, b: vec4f, u: f32) -> vec4f {
  let alpha = a.w + (b.w - a.w) * u;
  if alpha <= 0.0 { return vec4f(0.0); }
  return whole(vec4f((a.xyz * a.w + (b.xyz * b.w - a.xyz * a.w) * u) / alpha, alpha));
}

fn wrap(t: f32, spread: u32) -> f32 {
  if spread == 0u { return clamp(t, 0.0, 1.0); }
  if spread == 1u { return t - floor(t); }
  let m = t - 2.0 * floor(t * 0.5);
  return select(m, 2.0 - m, m > 1.0);
}

fn stops(op: u32, at: f32) -> vec4f {
  let first = d[op + COLOR];
  let count = d[op + COUNT];
  if count == 0u { return vec4f(0.0); }
  let t = wrap(at, d[op + SPREAD]);
  if count == 1u || t <= real(first) { return unpack(d[first + 1u]); }
  for (var i = first + 2u; i < first + count * 2u; i += 2u) {
    let end = real(i);
    if t <= end {
      let start = real(i - 2u);
      let span = end - start;
      let u = select((t - start) / span, 1.0, span <= 1e-12);
      return mix_colors(unpack(d[i - 1u]), unpack(d[i + 1u]), u);
    }
  }
  return unpack(d[first + count * 2u - 1u]);
}

fn index(i: i32, n: i32, spread: u32) -> u32 {
  if spread == 0u { return u32(clamp(i, 0, n - 1)); }
  if spread == 1u { return u32(((i % n) + n) % n); }
  let m = ((i % (n * 2)) + n * 2) % (n * 2);
  return u32(select(m, n * 2 - 1 - m, m >= n));
}

fn texel(op: u32, x: i32, y: i32) -> vec4f {
  let w = i32(d[op + IMAGE_W]);
  let spread = d[op + SPREAD];
  let px = index(x, w, spread);
  let py = index(y, i32(d[op + IMAGE_H]), spread);
  return unpack(d[d[op + COLOR] + py * u32(w) + px]);
}

fn paint(op: u32, x: u32, y: u32) -> vec4f {
  let kind = d[op + KIND];
  if kind == 0u { return unpack(d[op + COLOR]); }
  // Relative to the draw's corner, where an f32 is precise enough.
  let at = vec2f(f32(x - d[op]), f32(y - d[op + 1u]));
  let q = vec2f(
    real(op + MAP) * at.x + real(op + MAP + 1u) * at.y + real(op + MAP + 2u),
    real(op + MAP + 3u) * at.x + real(op + MAP + 4u) * at.y + real(op + MAP + 5u));
  if kind == 1u { return stops(op, q.x); }
  if kind == 2u { return stops(op, length(q)); }
  if kind == 3u {
    // q is relative to the center, in radii, and so is the focus.
    let focus = vec2f(real(op + FOCUS), real(op + FOCUS + 1u));
    let v = q - focus;
    let a = dot(focus, focus) - 1.0;
    let b = 2.0 * dot(v, focus);
    let disc = b * b - 4.0 * a * dot(v, v);
    if disc < 0.0 { return stops(op, length(q)); }
    return stops(op, max(0.0, (-b - sqrt(disc)) / (2.0 * a)));
  }
  if d[op + FILTER] == 0u { return texel(op, i32(floor(q.x)), i32(floor(q.y))); }
  let low = floor(q - 0.5);
  let t = q - 0.5 - low;
  let ix = i32(low.x);
  let iy = i32(low.y);
  let above = mix_colors(texel(op, ix, iy), texel(op, ix + 1, iy), t.x);
  let below = mix_colors(texel(op, ix, iy + 1), texel(op, ix + 1, iy + 1), t.x);
  return mix_colors(above, below, t.y);
}

fn compose(mode: u32, src: vec4f, cover: f32, dst: vec4f) -> vec4f {
  let sa = src.w / 255.0;
  let da = dst.w / 255.0;
  var f = vec2f(0.0);
  switch mode {
    case 1u: { f = vec2f(1.0, 0.0); }
    case 2u: { f = vec2f(0.0, 1.0); }
    case 3u: { f = vec2f(1.0, 1.0 - sa); }
    case 4u: { f = vec2f(1.0 - da, 1.0); }
    case 5u: { f = vec2f(da, 0.0); }
    case 6u: { f = vec2f(0.0, sa); }
    case 7u: { f = vec2f(1.0 - da, 0.0); }
    case 8u: { f = vec2f(0.0, 1.0 - sa); }
    case 9u: { f = vec2f(da, 1.0 - sa); }
    case 10u: { f = vec2f(1.0 - da, sa); }
    case 11u: { f = vec2f(1.0 - da, 1.0 - sa); }
    default: {}
  }
  f = vec2f(f.x * cover, f.y * cover + (1.0 - cover));
  let alpha = clamp(sa * f.x + da * f.y, 0.0, 1.0);
  if alpha <= 1e-7 { return vec4f(0.0); }
  let color = clamp(src.xyz * sa * f.x + dst.xyz * da * f.y, vec3f(0.0), vec3f(alpha * 255.0));
  return whole(vec4f(color / alpha, alpha * 255.0));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
  let row = id.y + p.first;
  if id.x >= p.width || row >= p.rows { return; }
  let at = row * p.width + id.x;
  let y = row + p.top;
  let tile = p.tiles + (row / 32u) * p.across + id.x / 32u;
  if d[tile] == d[tile + 1u] { return; }
  let before = pixels[at];
  var color = unpack(before);
  for (var i = d[tile]; i < d[tile + 1u]; i++) {
    let op = d[i];
    if id.x < d[op] || y < d[op + 1u] || id.x >= d[op + 2u] || y >= d[op + 3u] { continue; }
    let cover = coverage(op, id.x, y);
    if cover <= 0.0001 { continue; }
    let src = paint(op, id.x, y);
    if src.w <= 0.0 { continue; }
    color = compose(d[op + MODE], src, cover, color);
  }
  let v = vec4u(color);
  pixels[at] = v.x | (v.y << 8u) | (v.z << 16u) | (v.w << 24u);
}
