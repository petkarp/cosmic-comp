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
// Pick a representative background from three locations just inside
// the client's visible viewport. A single glyph should not tint the strip.
uniform vec4 line;
void main() {
    if (v_coords.x < 0.0) discard;
    vec4 a = texture2D(tex, line.xy);
    vec4 b = texture2D(tex, mix(line.xy, line.zw, 0.47));
    vec4 c = texture2D(tex, line.zw);
    vec4 color = max(min(a, b), min(max(a, b), c));
#if defined(NO_ALPHA)
    color.a = 1.0;
#endif
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) color = mix(color, vec4(0.0, 0.2, 0.0, 1.0), 0.2);
#endif
    gl_FragColor = color * alpha;
}
