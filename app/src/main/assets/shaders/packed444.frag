#version 300 es
#extension GL_EXT_YUV_target : require
precision highp float;
precision highp int;
uniform highp __samplerExternal2DY2YEXT source;
uniform mat4 textureTransform;
uniform ivec4 picture; // logical width/height, padded width/height
uniform ivec4 colorimetry; // ten bit, full range, matrix, HDR
#ifdef PACKED_V2
const bool residualPacking = true;
#else
const bool residualPacking = false;
#endif
uniform int nativeResolution;
#ifdef LUT3D
uniform highp sampler3D colorLut;
uniform int lutEnabled;
uniform int lutForHdr;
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

vec3 linearToSrgb(vec3 c) {
    vec3 lin = max(c, 0.0);
    return mix(lin * 12.92, 1.055 * pow(lin, vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), lin));
}
#endif

vec3 raw(vec2 pixel) {
    vec2 coordinate = pixel / vec2(picture.z, picture.w * 2);
    coordinate.y = 1.0 - coordinate.y;
    return texture(source, (textureTransform * vec4(coordinate, 0.0, 1.0)).xy).xyz;
}

vec3 reconstructRgb(ivec2 pixel) {
    pixel = clamp(pixel, ivec2(0), picture.xy - 1);
    float maximum = colorimetry.x != 0 ? 1023.0 : 255.0;
    float y = raw(vec2(pixel) + 0.5).x * maximum;
    vec2 chroma;
    if (residualPacking) {
        vec2 base = raw(vec2((pixel / 2) * 2 + 1)).yz * maximum;
        if ((pixel.x & 1) != 0) {
            chroma = vec2(raw(vec2(pixel.x / 2, picture.w + pixel.y) + 0.5).x,
                          raw(vec2(picture.z / 2 + pixel.x / 2, picture.w + pixel.y) + 0.5).x) * maximum;
        } else if ((pixel.y & 1) != 0) {
            chroma = raw(vec2(pixel.x + 1, picture.w + (pixel.y / 2) * 2 + 1)).yz * maximum;
        } else {
            chroma = vec2(colorimetry.x != 0 ? 512.0 : 128.0);
        }
        chroma = clamp(base + 2.0 * (chroma - (colorimetry.x != 0 ? 512.0 : 128.0)), 0.0, maximum);
    } else if ((pixel.x & 1) == 0) {
        chroma = raw(vec2(pixel.x + 1, pixel.y * 2 + 1)).yz * maximum;
    } else {
        chroma = vec2(raw(vec2(pixel.x / 2, picture.w + pixel.y) + 0.5).x,
                      raw(vec2(picture.z / 2 + pixel.x / 2, picture.w + pixel.y) + 0.5).x) * maximum;
    }
    float scale = colorimetry.x != 0 ? 4.0 : 1.0;
    if (colorimetry.y != 0) {
        y /= maximum;
        chroma = (chroma - 128.0 * scale) / maximum;
    } else {
        y = (y - 16.0 * scale) / (219.0 * scale);
        chroma = (chroma - 128.0 * scale) / (224.0 * scale);
    }
    vec2 krkb = colorimetry.z == 2 ? vec2(0.2627, 0.0593) :
                colorimetry.z == 0 ? vec2(0.299, 0.114) : vec2(0.2126, 0.0722);
    float r = y + 2.0 * (1.0 - krkb.x) * chroma.y;
    float b = y + 2.0 * (1.0 - krkb.y) * chroma.x;
    float g = (y - krkb.x * r - krkb.y * b) / (1.0 - krkb.x - krkb.y);
    return clamp(vec3(r, g, b), 0.0, 1.0);
}

// Ten-bit packed output keeps the PQ window across HDR changes. Match the
// Vulkan renderer's reference white for SDR on that surface (BT.2408).
const float sdrWhiteNits = 203.0;

vec3 srgb709ToLinear2020(vec3 rgb) {
    rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, vec3(2.4)), step(vec3(0.04045), rgb));
    return sdrWhiteNits * mat3(0.627404, 0.069097, 0.016391, 0.329283, 0.919540, 0.088013, 0.043313, 0.011362, 0.895595) * rgb;
}

vec3 toLinear(vec3 rgb) {
    if (colorimetry.w != 0) {
        vec3 p = pow(clamp(rgb, 0.0, 1.0), vec3(1.0 / 78.84375));
        return 10000.0 * pow(max(p - 0.8359375, 0.0) / max(18.8515625 - 18.6875 * p, 0.000001), vec3(1.0 / 0.1593017578125));
    }
    if (colorimetry.z == 2) {
        vec3 c = clamp(rgb, 0.0, 1.0);
        rgb = mix(c / 4.5, pow((c + 0.0992968268) / 1.0992968268, vec3(1.0 / 0.45)), step(vec3(0.081242858), c));
        return sdrWhiteNits * rgb;
    }
    return srgb709ToLinear2020(rgb);
}

vec3 toPq(vec3 rgb) {
    vec3 p = pow(max(rgb / 10000.0, 0.0), vec3(0.1593017578125));
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), vec3(78.84375));
}

#ifdef LUT3D
// Shared SDR 3D LUT calibration for linear BT.2020 at reference white.
// converts BT.2020 -> BT.709 sRGB -> 3D LUT -> linear BT.2020 before PQ encoding.
vec3 calibrateLinear2020SdrLut(vec3 linear2020) {
    vec3 sdrLin = clamp(mat3(1.660490, -0.124550, -0.018150,
                             -0.587641, 1.132900, -0.100579,
                             -0.072850, -0.008349, 1.118730) * (linear2020 / sdrWhiteNits), 0.0, 1.0);
    return srgb709ToLinear2020(applyLut3D(linearToSrgb(sdrLin)));
}
#endif

void main() {
    if (nativeResolution != 0) {
        ivec2 pixel = ivec2(floor(vec2(uv.x, 1.0 - uv.y) * vec2(picture.xy)));
        vec3 rgb = reconstructRgb(pixel);
        if (colorimetry.x != 0) {
            if (colorimetry.w != 0) {
                // 10-bit PQ HDR at 1:1 native resolution outputs PQ directly, then applies HDR10 LUT.
                rgb = clamp(rgb, 0.0, 1.0);
#ifdef LUT3D
                if (lutEnabled != 0 && lutForHdr != 0) rgb = applyLut3D(rgb);
#endif
            } else {
                // 10-bit SDR carried over a PQ surface: apply SDR LUT in sRGB/BT.709 domain before PQ conversion.
#ifdef LUT3D
                if (lutEnabled != 0 && lutForHdr == 0) {
                    if (colorimetry.z == 2) {
                        rgb = toPq(calibrateLinear2020SdrLut(toLinear(rgb)));
                    } else {
                        rgb = toPq(toLinear(applyLut3D(rgb)));
                    }
                } else {
                    rgb = toPq(toLinear(rgb));
                }
#else
                rgb = toPq(toLinear(rgb));
#endif
            }
        }
#ifdef LUT3D
        else if (lutEnabled != 0 && lutForHdr == 0) {
            rgb = applyLut3D(rgb);
        }
#endif
        color = vec4(rgb, 1.0);
        return;
    }
    vec2 position = vec2(uv.x, 1.0 - uv.y) * vec2(picture.xy) - 0.5;
    ivec2 base = ivec2(floor(position));
    vec2 weight = fract(position);
    // Interpolate reconstructed color, never the adjacent packed sample regions.
    vec3 c00 = reconstructRgb(base);
    vec3 c10 = reconstructRgb(base + ivec2(1, 0));
    vec3 c01 = reconstructRgb(base + ivec2(0, 1));
    vec3 c11 = reconstructRgb(base + ivec2(1, 1));
    vec3 rgb;
    if (colorimetry.x != 0 && colorimetry.w != 0) {
        rgb = mix(mix(toLinear(c00), toLinear(c10), weight.x),
                  mix(toLinear(c01), toLinear(c11), weight.x), weight.y);
        rgb = toPq(rgb);
#ifdef LUT3D
        if (lutEnabled != 0 && lutForHdr != 0) rgb = applyLut3D(rgb);
#endif
    } else if (colorimetry.x != 0) {
        // Interpolate in linear light so an identity SDR LUT matches the uncalibrated path.
        rgb = mix(mix(toLinear(c00), toLinear(c10), weight.x),
                  mix(toLinear(c01), toLinear(c11), weight.x), weight.y);
#ifdef LUT3D
        if (lutEnabled != 0 && lutForHdr == 0) {
            rgb = calibrateLinear2020SdrLut(rgb);
        }
#endif
        rgb = toPq(rgb);
    } else {
        rgb = mix(mix(c00, c10, weight.x), mix(c01, c11, weight.x), weight.y);
#ifdef LUT3D
        if (lutEnabled != 0 && lutForHdr == 0) rgb = applyLut3D(rgb);
#endif
    }
    color = vec4(rgb, 1.0);
}
