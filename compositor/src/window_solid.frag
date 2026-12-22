precision highp float;
uniform vec2 size;
uniform float alpha;
uniform vec2 clip_origin;
uniform vec2 clip_extent;
uniform vec2 viewport;
uniform float radius;
uniform vec4 color;
varying vec2 v_coords;

float rounded_box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

void main() {
    vec2 top_position = vec2(gl_FragCoord.x, viewport.y - gl_FragCoord.y);
    vec2 p = top_position - clip_origin - clip_extent * 0.5;
    vec2 half_size = max(clip_extent * 0.5, vec2(0.0));
    float corner = min(radius, min(half_size.x, half_size.y));
    float sd = rounded_box(p, half_size, corner);
    float coverage = 1.0 - smoothstep(-0.75, 0.75, sd);
    if (coverage <= 0.0)
        discard;
    gl_FragColor = color * (alpha * coverage);
}
