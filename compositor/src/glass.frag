#version 100
//_DEFINES_
#ifdef EXTERNAL
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
#ifdef EXTERNAL
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
varying vec2 v_coords;
uniform float alpha;
uniform vec2 viewport;
uniform vec2 extent;
uniform float radius;
float sd(vec2 p, vec2 b) {
    vec2 q=abs(p)-b+radius;
    return min(max(q.x,q.y),0.)+length(max(q,0.))-radius;
}
void main(){
    vec2 p=(v_coords-.5)*extent;
    vec2 b=extent*.5;
    float d=sd(p,b);
    if(d>.5) discard;
    vec2 n=normalize(vec2(sd(p+vec2(.6,0),b)-d,sd(p+vec2(0,.6),b)-d)+.00001);
    n.y=-n.y;
    float edge=exp(-abs(d)*.106);
    vec2 uv=(gl_FragCoord.xy-n*(11.*edge))/viewport;
    vec3 col=texture2D(tex,uv).rgb*2.;
    // Vogel disk for a softly frosted, refracted backdrop.
    vec2 a=vec2(1.,0.);
    for(int i=0;i<18;i++){
        a=mat2(-.73737,.67549,-.67549,-.73737)*a;
        col+=texture2D(tex,uv+a*sqrt(float(i)+.5)*6.2/viewport).rgb;
    }
    col/=20.;
    col=mix(vec3(dot(col,vec3(.21,.72,.07))),col,1.16);
    float light=dot(n,vec2(-.49,.87));
    col=mix(col,vec3(.948,.966,.995),.68+.065*(1.-v_coords.y));
    col+=.081*edge*light+.052*edge;
    col+=pow(abs(light),3.)*.27*exp(-abs(d+1.1)*1.55);
    col-=.052*exp(-abs(d+2.6)*.83);
    float f=alpha*(1.-smoothstep(-.85,.25,d));
    gl_FragColor=vec4(col*f,f);
}
