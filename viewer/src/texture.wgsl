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
@group(0) @binding(0) var frame_sampler: sampler;
@group(0) @binding(1) var frame_texture: texture_2d<f32>;
@fragment fn fs_texture(v: VertexOutput) -> @location(0) vec4<f32> {
  let texel = textureSample(frame_texture, frame_sampler, v.uv);
  // Popup pixels share the shell texture. Mask out the wallpaper at its corners.
  if v.aux.z > 0.0 {
    let half_size = v.aux.zw * 0.5;
    let radius = min(18.0, min(half_size.x,half_size.y));
    let q = abs(v.position.xy-v.aux.xy-half_size)-half_size+radius;
    let d = length(max(q,vec2<f32>(0.0)))+min(0.0,max(q.x,q.y))-radius;
    return texel * (1.0-smoothstep(-0.75,0.25,d));
  }
  return texel * v.aux.y;
}

@fragment fn fs_srgb(v: VertexOutput) -> @location(0) vec4<f32> {
  let c = textureSample(frame_texture, frame_sampler, v.uv);
  let rgb = select(pow((c.rgb+0.055)/1.055, vec3<f32>(2.4)), c.rgb/12.92, c.rgb<=vec3<f32>(0.04045));
  return vec4<f32>(rgb,c.a);
}
