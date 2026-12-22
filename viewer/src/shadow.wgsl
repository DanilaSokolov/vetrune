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

fn box(p:vec2<f32>,b:vec2<f32>,r:f32)->f32{
    let q=abs(p)-b+r;
    return min(max(q.x,q.y),0.)+length(max(q,vec2<f32>(0.)))-r;
}
@fragment fn fs_shadow(v:VertexOutput)->@location(0) vec4<f32>{
    let p=(v.uv-0.5)*(v.aux.zw+124.);
    let b=v.aux.zw*0.5;
    let d=box(p,b,v.aux.x);
    if d <= -1.5 { discard; }
    let broad=max(0.,box(p-vec2<f32>(0.,12.),b,v.aux.x));
    let contact=max(0.,box(p-vec2<f32>(0.,2.),b,v.aux.x));
    let a=(0.205*exp(-broad*broad/905.)+0.124*exp(-contact*contact/42.)
        +0.145*exp(-d*d/1.1))*smoothstep(-1.5,0.4,d)*v.aux.y;
    return vec4<f32>(vec3<f32>(0.018,0.029,0.069)*a,a);
}
