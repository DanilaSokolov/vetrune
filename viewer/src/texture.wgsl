struct VertexInput {
  @location(0) position: vec2<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) aux: vec4<f32>,
  @location(3) mask_uv: vec2<f32>,
};
struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) aux: vec4<f32>,
  @location(2) mask_uv: vec2<f32>,
};
@vertex fn vs_main(v: VertexInput) -> VertexOutput {
  var o: VertexOutput;
  o.position = vec4<f32>(v.position, 0.0, 1.0);
  o.uv = v.uv;
  o.aux = v.aux;
  o.mask_uv = v.mask_uv;
  return o;
}
@group(0) @binding(0) var frame_sampler: sampler;
@group(0) @binding(1) var frame_texture: texture_2d<f32>;

fn box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
  let q = abs(p) - b + r;
  return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

fn rounded_coverage(uv: vec2<f32>, extent: vec2<f32>, radius: f32) -> f32 {
  let b = extent * 0.5;
  let d = box((uv - 0.5) * extent, b, min(radius, min(b.x, b.y)));
  // One-pixel transition keeps the corners smooth at both Metal and Vulkan
  // sample rates while retaining premultiplied RGB/alpha together.
  return 1.0 - smoothstep(-0.5, 0.5, d);
}

@fragment fn fs_texture(v: VertexOutput) -> @location(0) vec4<f32> {
  let texel = textureSample(frame_texture, frame_sampler, v.uv);
  if v.aux.x > 0.0 && all(v.aux.zw > vec2<f32>(0.0)) {
    return texel * (v.aux.y * rounded_coverage(v.mask_uv, v.aux.zw, v.aux.x));
  }
  return texel * v.aux.y;
}

@fragment fn fs_srgb(v: VertexOutput) -> @location(0) vec4<f32> {
  let c = textureSample(frame_texture, frame_sampler, v.uv);
  let rgb = select(pow((c.rgb+0.055)/1.055, vec3<f32>(2.4)), c.rgb/12.92, c.rgb<=vec3<f32>(0.04045));
  return vec4<f32>(rgb,c.a);
}

@fragment fn fs_clear(v: VertexOutput) -> @location(0) vec4<f32> {
  return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}
