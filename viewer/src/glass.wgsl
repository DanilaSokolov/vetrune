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

fn box(p:vec2<f32>,b:vec2<f32>,r:f32)->f32{
    let q=abs(p)-b+r;
    return min(max(q.x,q.y),0.)+length(max(q,vec2<f32>(0.)))-r;
}
@fragment fn fs_glass(v:VertexOutput)->@location(0) vec4<f32>{
    let p=(v.uv-0.5)*v.aux.zw;
    let b=v.aux.zw*0.5;
    let radius=v.aux.x;
    let d=box(p,b,radius);
    if d>0.5 { discard; }
    let n=normalize(vec2<f32>(box(p+vec2<f32>(0.6,0.),b,radius)-d,box(p+vec2<f32>(0.,0.6),b,radius)-d)+0.00001);
    let edge=exp(-abs(d)*0.106);
    let uv=v.position.xy-n*(11.*edge);
    let viewport=vec2<f32>(textureDimensions(frame_texture));
    var col=textureSampleLevel(frame_texture,frame_sampler,uv/viewport,0.).rgb*2.;
    var a=vec2<f32>(1.,0.);
    for(var i=0;i<18;i++){
        a=vec2<f32>(-0.73737*a.x+0.67549*a.y, -0.67549*a.x-0.73737*a.y);
        col+=textureSampleLevel(frame_texture,frame_sampler,(uv+a*sqrt(f32(i)+0.5)*6.2)/viewport,0.).rgb;
    }
    col/=20.;
    col=mix(vec3<f32>(dot(col,vec3<f32>(0.21,0.72,0.07))),col,1.16);
    let light=dot(n,vec2<f32>(-0.49,-0.87));
    col=mix(col,vec3<f32>(0.948,0.966,0.995),0.68+0.065*(1.-v.uv.y));
    col+=vec3<f32>(0.081*edge*light+0.052*edge+pow(abs(light),3.)*0.27*exp(-abs(d+1.1)*1.55)-0.052*exp(-abs(d+2.6)*0.83));
    let f=v.aux.y*(1.-smoothstep(-0.85,0.25,d));
    return vec4<f32>(col*f,f);
}
