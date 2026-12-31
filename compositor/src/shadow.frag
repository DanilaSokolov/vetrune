precision highp float;
uniform vec2 size;
uniform float alpha;
uniform float radius;
uniform float output_scale;
varying vec2 v_coords;

float box(vec2 p,vec2 b) {
    vec2 q=abs(p)-b+radius;
    return min(max(q.x,q.y),0.)+length(max(q,0.))-radius;
}
void main() {
    vec2 p=(v_coords-.5)*size;
    vec2 b=size*.5-floor(62.*output_scale+.5);
    float d=box(p,b)/output_scale;
    // The smoothstep below is exactly zero inside this contour.
    if (d <= -1.5) discard;
    float broad=max(0.,box(p-vec2(0.,12.*output_scale),b)/output_scale);
    float contact=max(0.,box(p-vec2(0.,2.*output_scale),b)/output_scale);
    float a=(.205*exp(-broad*broad/905.)+.124*exp(-contact*contact/42.)
        +.145*exp(-d*d/1.1))*smoothstep(-1.5,.4,d)*alpha;
    gl_FragColor=vec4(vec3(.018,.029,.069)*a,a);
}
