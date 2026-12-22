struct VertexInput {
  @location(0) position: vec2<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) aux: vec4<f32>,
};

struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) aux: vec4<f32>,
};

@vertex fn vs_main(v: VertexInput) -> VertexOutput {
  var o: VertexOutput;
  o.position = vec4<f32>(v.position, 0.0, 1.0);
  o.uv = v.uv;
  o.aux = v.aux;
  return o;
}

fn box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
  let q = abs(p) - b + r;
  return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

// A deliberately local Liquid Glass treatment. It keeps the rounded panel,
// a readable translucent tint, and a restrained top/edge highlight, but does
// not sample or blur the backdrop. This lets the compositor avoid a texture
// copy and the extra render pass required by the full refraction shader.
@fragment fn fs_eco_glass(v: VertexOutput) -> @location(0) vec4<f32> {
  let p = (v.uv - 0.5) * v.aux.zw;
  let b = v.aux.zw * 0.5;
  let radius = v.aux.x;
  let d = box(p, b, radius);
  if d > 0.5 {
    discard;
  }

  let inside = 1.0 - smoothstep(-0.85, 0.25, d);
  let edge = exp(-abs(d) * 0.15);
  let top_light = (1.0 - smoothstep(0.02, 0.55, v.uv.y)) * edge;
  let side_light = (1.0 - smoothstep(0.0, 0.1, abs(v.uv.x - 0.5))) * 0.06;
  let tint = vec3<f32>(0.948, 0.966, 0.995) + vec3<f32>(0.025, 0.02, 0.01) * top_light;
  // Match the GLES tint's roughly 80% local opacity so text and controls keep
  // their contrast over busy backgrounds while still reading as glass.
  let alpha = v.aux.y * (0.80 - 0.06 * v.uv.y + side_light) * inside;
  return vec4<f32>(tint * alpha, alpha);
}
