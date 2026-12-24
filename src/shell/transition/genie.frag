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
varying vec2 v_coords;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
// Normalized left/right edges at the trailing and leading ends of the lamp.
uniform vec4 edges;
uniform vec3 axis;

void main() {
    vec2 p = mix(v_coords, v_coords.yx, axis.x);
    float along = mix(p.y, 1.0 - p.y, axis.y);
    vec2 span = mix(edges.xy, edges.zw, smoothstep(0.0, 1.0, along));
    float distance_px = min(p.x - span.x, span.y - p.x) * axis.z;
    if (distance_px < -0.5) discard;
    p.x = clamp((p.x - span.x) / max(0.00001, span.y - span.x), 0.0, 1.0);
    vec4 color = texture2D(tex, mix(p, p.yx, axis.x));
#if defined(NO_ALPHA)
    color.a = 1.0;
#endif
    color *= alpha * smoothstep(-0.5, 0.5, distance_px);
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
