#include "indexed_images.glsl"
#include "indexed_layers.glsl"
#include "nan_limits.glsl"

vec3 lumaWeights() {
    float gain = scalarAt(constants(4u, 0x80u, 4u), 0u);
    return vec3(bits(0x3e59999au), bits(0x3f372474u), bits(0x3d93a92au)) * gain;
}

float luminance(vec3 c, vec3 weights) {
    return fma(weights.x, c.x, fma(weights.y, c.y, weights.z * c.z));
}

struct Lens {
    vec3 low;
    vec3 middle;
    vec3 high;
    vec4 bounds;
    float slope;
};

Lens lens(uint64_t base, bool horizontal) {
    uint64_t start = base + (horizontal ? 68ul : 0ul);
    vec3 white = texelFetch(plane(5u, 0u), ivec2(horizontal ? 3 : 2, 0), 0).rgb;
    vec4 a, b, c, d;
    if (horizontal) {
        vec4 first = rowAt(base, 64u);
        vec4 second = rowAt(base, 80u);
        vec4 third = rowAt(base, 96u);
        vec4 fourth = rowAt(base, 112u);
        a = vec4(first.yzw, second.x);
        b = vec4(second.yzw, third.x);
        c = vec4(third.yzw, fourth.x);
        d = vec4(fourth.yzw, scalarAt(base, 128u));
    } else {
        a = rowAt(base, 0u);
        b = rowAt(base, 16u);
        c = rowAt(base, 32u);
        d = rowAt(base, 48u);
    }
    float floorValue = scalarAt(base, 144u);
    real3 low = nmax(vec3(floorValue), fma(vec3(d.z), vec3(white.x), a.xyz));
    real3 mid = nmax(vec3(floorValue), fma(vec3(d.w), vec3(white.y), b.xyz));
    real3 high = nmax(vec3(floorValue), fma(vec3(scalarAt(start, 64u)), vec3(white.z), c.xyz));
    float bias = scalarAt(base, horizontal ? 140u : 136u);
    mid = fma(vec3(bias), fma(vec3(0.5), high + low, -mid), mid);
    return Lens(low, mid, high, vec4(a.w, b.w, c.w, d.x), d.y);
}

vec3 shadeAt(Lens l, float t) {
    real a = nsat(l.bounds.x + nsat(l.slope * t));
    real b = nsat(nsat(l.bounds.w * nsat(t - l.bounds.y)) - l.bounds.z);
    real3 left = fma(l.middle - l.low, vec3(a), l.low);
    real3 right = fma(l.high - l.middle, vec3(b), l.middle);
    return fma(right - left, vec3(t), left);
}
