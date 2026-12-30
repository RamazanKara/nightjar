#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform highp samplerExternalOES source;
uniform mat4 textureTransform;
uniform vec2 halfTexel;
#ifdef LUT3D
uniform highp sampler3D colorLut;
uniform int lutEnabled;
uniform vec3 lutDomainMin;
uniform vec3 lutDomainInvSpan;
uniform float lutSize;
#endif
in vec2 uv;
out vec4 color;

#ifdef LUT3D
vec3 applyLut3D(vec3 c) {
    vec3 norm = clamp((c - lutDomainMin) * lutDomainInvSpan, 0.0, 1.0);
    vec3 uvw = norm * ((lutSize - 1.0) / lutSize) + (0.5 / lutSize);
    return clamp(texture(colorLut, uvw).rgb, 0.0, 1.0);
}
#endif

void main() {
    vec2 at = clamp(uv, halfTexel, 1.0 - halfTexel);
    vec3 rgb = texture(source, (textureTransform * vec4(at, 0.0, 1.0)).xy).rgb;
#ifdef LUT3D
    if (lutEnabled != 0) rgb = applyLut3D(rgb);
#endif
    color = vec4(rgb, 1.0);
}
