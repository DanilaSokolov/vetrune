// Explicit linear DRM RGB formats, one packed word per pixel.
struct Varying {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) opacity: f32,
}
@vertex fn vs_main(@location(0) p: vec2f, @location(1) uv: vec2f, @location(2) aux: vec4f) -> Varying {
    return Varying(vec4f(p,0.,1.),uv,aux.y);
}
@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var<uniform> info: vec4u;
@fragment fn fs_linear(v: Varying) -> @location(0) vec4f {
    let p = min(vec2u(max(v.uv,vec2f(0.))*vec2f(info.xy)),info.xy-vec2u(1u));
    var rgba = unpack4x8unorm(pixels[p.y*info.z+p.x]);
    if (info.w & 1u) != 0u { rgba = rgba.bgra; }
    if info.w >= 2u { rgba.a = 1.; }
    return rgba * v.opacity;
}
