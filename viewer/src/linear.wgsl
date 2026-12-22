// Explicit linear DRM RGB formats, one packed word per pixel.
struct Varying {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) opacity: f32,
    @location(2) mask_uv: vec2f,
    @location(3) mask: vec3f,
}
@vertex fn vs_main(
    @location(0) p: vec2f,
    @location(1) uv: vec2f,
    @location(2) aux: vec4f,
    @location(3) mask_uv: vec2f,
) -> Varying {
    return Varying(vec4f(p,0.,1.), uv, aux.y, mask_uv, vec3f(aux.x, aux.z, aux.w));
}
@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var<uniform> info: vec4u;

fn box(p: vec2f, b: vec2f, r: f32) -> f32 {
    let q = abs(p) - b + r;
    return min(max(q.x, q.y), 0.) + length(max(q, vec2f(0.))) - r;
}

fn rounded_coverage(uv: vec2f, extent: vec2f, radius: f32) -> f32 {
    let b = extent * 0.5;
    let d = box((uv - 0.5) * extent, b, min(radius, min(b.x, b.y)));
    return 1. - smoothstep(-0.5, 0.5, d);
}

@fragment fn fs_linear(v: Varying) -> @location(0) vec4f {
    let p = min(vec2u(max(v.uv,vec2f(0.))*vec2f(info.xy)),info.xy-vec2u(1u));
    var rgba = unpack4x8unorm(pixels[p.y*info.z+p.x]);
    if (info.w & 1u) != 0u { rgba = rgba.bgra; }
    if info.w >= 2u { rgba.a = 1.; }
    let coverage = select(1., rounded_coverage(v.mask_uv, v.mask.yz, v.mask.x),
        v.mask.x > 0. && all(v.mask.yz > vec2f(0.)));
    return rgba * (v.opacity * coverage);
}
