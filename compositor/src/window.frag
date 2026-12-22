#version 100
//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
uniform vec2 clip_origin;
uniform vec2 clip_extent;
uniform vec2 viewport;
uniform float radius;
varying vec2 v_coords;

float rounded_box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

void main() {
    vec4 color = texture2D(tex, v_coords);

    // Smithay's scene coordinates are top-origin while gl_FragCoord is
    // bottom-origin. Evaluate one mask for the complete window, rather than
    // rounding each client surface independently.
    vec2 top_position = vec2(gl_FragCoord.x, viewport.y - gl_FragCoord.y);
    vec2 p = top_position - clip_origin - clip_extent * 0.5;
    vec2 half_size = max(clip_extent * 0.5, vec2(0.0));
    float corner = min(radius, min(half_size.x, half_size.y));
    float sd = rounded_box(p, half_size, corner);
    float coverage = 1.0 - smoothstep(-0.75, 0.75, sd);
    if (coverage <= 0.0)
        discard;

#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    gl_FragColor = color * (alpha * coverage);
}
