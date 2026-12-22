precision highp float;
uniform vec2 size;
uniform float alpha;
uniform float radius;
varying vec2 v_coords;

// Blend a rounded tint directly over the scene. No backdrop texture.
void main() {
    vec2 q = abs((v_coords - .5) * size) - size * .5 + radius;
    float d = min(max(q.x, q.y), 0.) + length(max(q, 0.)) - radius;
    float a = alpha * (.80 - .06 * v_coords.y) * (1. - smoothstep(-.85, .25, d));
    gl_FragColor = vec4(vec3(.948, .966, .995) * a, a);
}
