#version 460
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_control_flow_attributes : require
#extension GL_EXT_nonuniform_qualifier : require
#extension GL_EXT_samplerless_texture_functions : require
#extension GL_EXT_scalar_block_layout : require
#extension GL_EXT_shader_explicit_arithmetic_types_int64 : require
#extension GL_GOOGLE_include_directive : require
#include "buffer_format.glsl"

// The last full screen pass of the title for an Arc card, which takes title addresses as they are. Its tables and
// constants are the same for the whole draw: they are read in whole blocks of 256 bytes with one check, where the
// translated program checks and reads each row by itself.
layout(early_fragment_tests) in;
layout(location = 0) in vec4 place;
layout(location = 1) flat in vec4 fixedPlace;
layout(location = 0) out vec4 shown;

layout(push_constant, std430) uniform Root { uint word[64]; } root;

layout(set = 0, binding = 1) uniform sampler samplers[];
layout(set = 0, binding = 2) uniform texture1D lines[];
layout(set = 0, binding = 3) uniform texture2D planes[];
layout(set = 0, binding = 4) uniform texture3D volumes[];
layout(set = 0, binding = 7) uniform texture2DArray layers[];

layout(constant_id = 0) const uint nearestClamp = 0u;
layout(constant_id = 1) const uint smoothClamp = 0u;
layout(constant_id = 2) const uint smoothMips = 0u;

layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word { uint v; };
layout(buffer_reference, scalar, buffer_reference_align = 16) readonly buffer Rows { uvec4 v[16]; };

const uint64_t ZEROES = 0x1ffec10000ul;

#define bits(x) uintBitsToFloat(x)
#define SCENE uint64_t(root.word[40] & ~3u)
#define PASS uint64_t(root.word[41] & ~3u)

uint wordAt(uint64_t at) { return Word(at).v; }
uvec4 rowOf(uint64_t at) { return Rows(at).v[0]; }
uint slotOf(uint64_t image, uint most) { return min(wordAt(image + 28ul) & 0xfffffu, most); }

const uint MOST_LINES = 24575u;
const uint MOST_PLANES = 327679u;
const uint MOST_DEEP = 40959u;
uint lineAt(uint64_t at) { return slotOf(at, MOST_LINES); }
uint planeAt(uint64_t at) { return slotOf(at, MOST_PLANES); }
uint deepAt(uint64_t at) { return slotOf(at, MOST_DEEP); }

vec4 seen(uint image, uint how, vec2 at) { return texture(sampler2D(planes[image], samplers[how]), at); }
float curveAt(uint image, float at) { return textureLod(sampler1D(lines[image], samplers[smoothClamp]), at, 0.0).x; }
vec3 cubeAt(uint image, vec3 at) { return textureLod(sampler3D(volumes[image], samplers[smoothClamp]), at, 0.0).xyz; }

bool there(uvec4 view) { return (view.y & 0xffffu) < 32u; }
uint64_t placeOf(uvec4 view) { return packUint2x32(uvec2(view.x & ~15u, view.y & 0xffffu)); }
// The address of row `at`, or of zeroes where the buffer has no such row.
uint64_t rowPlace(uvec4 view, uint at) { return there(view) && at < view.z ? placeOf(view) + uint64_t(at << 4) : ZEROES; }

float sat(float x) { return clamp(x, 0.0, 1.0); }
vec3 sat(vec3 x) { return vec3(sat(x.x), sat(x.y), sat(x.z)); }
float within(float x, vec2 ends) { return min(max(x, ends.x), ends.y); }
// x for black, y for white, along z.
vec3 faded(vec3 from, vec3 to, float by) { return fma(to - from, vec3(by), from); }

// How far a pixel lies out of an ellipse: centre and reach, its two axes, its edge.
float ring(vec4 centre, vec4 axes, vec4 edge) {
    vec2 off = place.xy - centre.xy;
    vec2 on = centre.zw * vec2(fma(axes.y, off.y, axes.x * off.x), fma(axes.w, off.y, axes.z * off.x));
    return edge.w * fma(on.y, on.y, fma(on.x, on.x, -edge.x));
}

float eased(float t) {
    t = max(0.0, t);
    if (t < 1.0) return 1.0 - exp2(-10.0 * t);
    return (1.0 < t ? exp2(10.0 * (t - 2.0)) : 0.0) + bits(0x3f7f8034u);
}

// A number of a typed buffer whose format is not four floats: widths of its parts and their kind, as the translator has them.
uint partsOf(uint form) {
    if (form == 0u || form > 77u) return 0u;
    uint parts = form < 7u ? 0x0f000008u : form < 14u ? 0x09000010u : form < 20u ? 0x12000208u : form < 23u ? 0x00000020u
        : form < 30u ? 0x09000410u : form < 37u ? 0x1200a2cbu : form < 44u ? 0x0b00b2cau : form < 50u ? 0x1428a282u
        : form < 56u ? 0x0e08a28au : form < 62u ? 0x08208208u : form < 65u ? 0xe6000820u : form < 72u ? 0xff410410u
        : form < 75u ? 0xec020820u : 0xf9820820u;
    return (form << 24) + parts;
}

uint partOf(uvec4 view, uint index, uint channel) {
    uint from = bitfieldExtract(view.w, int(channel * 3u), 3);
    uint parts = partsOf(bitfieldExtract(view.w, 12, 7));
    uint kind = bitfieldExtract(parts, 24, 3);
    uint one = (kind >> 1) == 2u ? 1u : 0x3f800000u;
    if (from < 4u) return from == 1u ? one : 0u;
    if (index >= view.z) return 0u;
    uint part = from & 3u;
    uint width = bitfieldExtract(parts, int(part * 6u), 6);
    if (width == 0u) return part == 3u ? one : 0u;
    if (!there(view)) return 0u;
    uint before = 0u;
    if (part > 0u) before = bitfieldExtract(parts, 0, 6);
    if (part > 1u) before += bitfieldExtract(parts, 6, 6);
    if (part > 2u) before += bitfieldExtract(parts, 12, 6);
    uint start = (view.x & 3u) + index * bitfieldExtract(view.y, 16, 14);
    uint word = wordAt(packUint2x32(uvec2(view.x & ~3u, view.y & 0xffffu)) + uint64_t((start & ~3u) + (before >> 5) * 4u));
    if (width == 32u) return word;
    int first = int((start & 3u) * 8u + (before & 31u));
    uint whole = bitfieldExtract(word, first, int(width));
    int signedWhole = bitfieldExtract(int(word), first, int(width));
    bool minus = (kind & 1u) != 0u;
    if (kind == 6u) return floatBitsToUint(unpackHalf2x16(whole << (width == 11u ? 4u : width == 10u ? 5u : 0u)).x);
    if ((kind >> 1) == 2u) return minus ? uint(signedWhole) : whole;
    float value = minus ? float(signedWhole) : float(whole);
    float most = (kind >> 1) == 1u ? 1.0 : float(max((1u << (width - (kind & 1u))) - 1u, 1u));
    precise float inverse = 1.0 / most;
    precise float near = inverse * value;
    float exact = fma(fma(-near, most, value), inverse, near);
    return floatBitsToUint(kind == 1u ? max(exact, -1.0) : exact);
}

uvec4 typedRow(uvec4 view, uint index) {
    bool plain = (view.w & 0x7ffffu) == 0x4dfacu && (view.y >> 16 & 0x3fffu) == 16u && (view.x & 3u) == 0u;
    if (plain) return there(view) && index < view.z ? rowOf(packUint2x32(uvec2(view.x, view.y & 0xffffu)) + uint64_t(index << 4)) : uvec4(0u);
    uvec4 row = uvec4(0u);
    [[dont_unroll]] for (uint i = 0u; i < 4u; i++) row = mix(row, uvec4(partOf(view, index, i)), equal(uvec4(i), uvec4(0u, 1u, 2u, 3u)));
    return row;
}

// The constants from 0x200 on and how the exposure follows a brightness.
struct Exposing {
    bool byCurve;
    bool byLine;
    uint line;
    vec4 row;
    vec4 span;
    vec4 ends;
};

float exposureOf(Exposing e, float brightness) {
    float v;
    if (e.byCurve) {
        v = log2(e.row.x * (1.0 / max(bits(0x358637bdu), brightness)));
        float lift = e.row.z;
        if (e.byLine) lift = within(curveAt(e.line, (within(v, e.span.xy) - e.span.x) * (1.0 / (e.span.y - e.span.x))), e.span.zw);
        v = fma(e.row.y, lift, v);
    } else {
        v = fma(e.row.x, log2(e.row.z + brightness) * bits(0x3f317218u), fma(e.row.w, brightness, -10.0) + e.row.y);
    }
    v = within(v, e.ends.xy);
    float side = v == 0.0 ? 0.0 : bits(floatBitsToUint(v) & 0x80000000u | 0x3f800000u);
    return within(e.ends.z + fma(e.ends.w * abs(v), side, v), e.ends.xy);
}

vec3 graded(vec3 top, vec3 middle, vec3 bottom, float bend, float low, float high, float along) {
    middle = fma(vec3(bend), (bottom + top) * 0.5 - middle, middle);
    return faded(faded(top, middle, low), faded(middle, bottom, high), along);
}

float curved(uint line, float v, vec4 ends, vec2 slopes, vec2 spread) {
    bool under = v < ends.x;
    if (under || v > ends.y) return under ? fma(slopes.x, v - ends.x, ends.z) : fma(slopes.y, v - ends.y, ends.w);
    return curveAt(line, fma(spread.x, v, spread.y));
}

float band(float depth, float from, float up, float to, float down, float least) {
    float by = to > depth ? sat(up * (depth - from)) : 1.0 - sat(down * (depth - to));
    return sat(least + by);
}

void main() {
    vec2 uv = place.xy;
    uint64_t pass = PASS, scene = SCENE;
    Rows images = Rows(pass + 0x400ul);
    Rows buffers = Rows(pass + 0x500ul);
#define image(at) images.v[((at) - 0x400) / 16 + 1].w
    uvec4 view = buffers.v[4];

    uvec4 first[6];
    uvec4 rows[53];
#define uintRow(at) rows[(at) / 16 - 32]
#define row(at) bits(uintRow(at))
    uvec4 dither;
    if (there(view) && view.z >= 85u) {
        uint64_t at = placeOf(view);
        Rows low = Rows(at), one = Rows(at + 0x200ul), two = Rows(at + 0x300ul), three = Rows(at + 0x400ul), four = Rows(at + 0x500ul);
        [[unroll]] for (int i = 0; i < 6; i++) first[i] = low.v[i];
        [[unroll]] for (int i = 0; i < 16; i++) {
            rows[i] = one.v[i];
            rows[i + 16] = two.v[i];
            rows[i + 32] = three.v[i];
        }
        [[unroll]] for (int i = 0; i < 5; i++) rows[i + 48] = four.v[i];
        dither = rowOf(at + 0x180ul);
    } else {
        [[unroll]] for (uint i = 0u; i < 6u; i++) first[i] = rowOf(rowPlace(view, i));
        [[unroll]] for (uint i = 0u; i < 53u; i++) rows[i] = rowOf(rowPlace(view, i + 32u));
        dither = rowOf(rowPlace(view, 24u));
    }

    uint screen = slotOf(pass + 0x80ul, MOST_PLANES);
    float depth = textureLod(sampler2D(planes[min(image(0x400) & 0xfffffu, MOST_PLANES)], samplers[nearestClamp]), uv, 0.0).x;
    vec3 color = seen(min(image(0x4c0) & 0xfffffu, MOST_PLANES), smoothClamp, uv).xyz;
    vec3 upper = texelFetch(planes[screen], ivec2(2, 0), 0).xyz;
    vec3 sides = texelFetch(planes[screen], ivec2(3, 0), 0).xyz;
    depth = bits(first[0].z) * (1.0 / (bits(first[0].w) + 1.0 - depth));

    {
        float least = row(0x320).x;
        float low = sat(row(0x290).w + sat(row(0x2c0).y * uv.y));
        float high = sat(sat(row(0x2c0).x * sat(uv.y - row(0x2a0).w)) - row(0x2b0).w);
        color *= graded(max(vec3(least), fma(vec3(row(0x2c0).z), vec3(upper.x), row(0x290).xyz)),
            max(vec3(least), fma(vec3(row(0x2c0).w), vec3(upper.y), row(0x2a0).xyz)),
            max(vec3(least), fma(vec3(row(0x2d0).x), vec3(upper.z), row(0x2b0).xyz)), row(0x310).z, low, high, uv.y);
        low = sat(row(0x2e0).x + sat(row(0x300).z * uv.x));
        high = sat(sat(row(0x300).y * sat(uv.x - row(0x2f0).x)) - row(0x300).x);
        color *= graded(max(vec3(least), fma(vec3(row(0x300).w), vec3(sides.x), row(0x2d0).yzw)),
            max(vec3(least), fma(vec3(row(0x310).x), vec3(sides.y), row(0x2e0).yzw)),
            max(vec3(least), fma(vec3(row(0x310).y), vec3(sides.z), row(0x2f0).yzw)), row(0x310).w, low, high, uv.x);
    }

    vec4 around = row(0x260);
    bool ringed = uintRow(0x260).w != 0u;
    float shade = 0.0;
    if (ringed) shade = around.w * eased(ring(row(0x250), row(0x270), row(0x280)));
    vec2 mixing = bits(first[5].xy);
    if (first[5].x != 0u) {
        vec3 soft = seen(min(image(0x480) & 0xfffffu, MOST_PLANES), smoothClamp, uv).xyz;
        color = faded(color, soft, sat(fma(mixing.y, sat(shade), mixing.x)));
    }

    float exposure = bits(wordAt(rowPlace(rowOf(scene + 0x80ul), 0u)));
    color *= exposure;
    float brightness = fma(color.x, bits(0x3e59999au), fma(color.z, bits(0x3d93a92au), bits(0x3f372474u) * color.y));

    float start = fixedPlace.z;
    float gain = start;
    Exposing e;
    e.byCurve = uintRow(0x410).x != 0u;
    vec2 weights = row(0x3e0).zw;
    if (e.byCurve) weights = bits(typedRow(rowOf(pass), 0u).xy);
    weights = vec2(sat(weights.x), sat(weights.y));
    if ((floatBitsToUint(weights.x) | floatBitsToUint(weights.y)) != 0u) {
        vec3 blurred = seen(planeAt(pass + 0x100ul), smoothClamp, uv).xyz;
        float wide = fma(exposure * bits(0x3e59999au), blurred.x, fma(exposure * bits(0x3f372474u), blurred.y, (exposure * bits(0x3d93a92au)) * blurred.z));
        wide = within(wide, row(0x430).yz);
        e.row = e.byCurve ? row(0x400) : vec4(row(0x380).yzw, row(0x390).x);
        e.byLine = e.byCurve && uintRow(0x400).w == 0u;
        e.line = 0u;
        if (e.byLine) e.line = lineAt(pass + 0x1c0ul);
        e.span = row(0x3f0);
        e.ends = row(0x420);
        gain = fixedPlace.w;
        gain = fma(weights.x, exposureOf(e, wide) - gain, gain);
        gain = fma(weights.y, exposureOf(e, brightness) - gain, gain);
        gain = exp2(gain);
    }
    if (ringed) color = fma(fma(around.xyz, color, -color), vec3(shade), color);

    uvec4 modes = uintRow(0x510);
    bool film = modes.y != 0u;
    ivec2 pixel = ivec2(gl_FragCoord.xy) & 63;
    uint noise = deepAt(scene + 0x2a0ul);
    int turn = int(wordAt(rowPlace(rowOf(scene + 0xc0ul), 95u)) & 31u);
    float grain = fma(2.0, texelFetch(layers[noise], ivec3(pixel, turn), 0).x, -1.0);

    if (film) {
        float local = 1.0;
        vec4 tone = row(0x3c0);
        if (uintRow(0x3c0).x != 0u) {
            vec2 reach = texelFetch(planes[screen], ivec2(4, 0), 0).yz;
            float coarse = seen(planeAt(pass + 0x3a0ul), smoothClamp, uv).x;
            float tiny = bits(0x322bcc77u);
            float level = log2(brightness + tiny);
            float darkest = log2(reach.x + tiny);
            float across = max(tiny, log2(reach.y + tiny) - darkest);
            vec2 cell = texture(sampler3D(volumes[min(image(0x4a0) & 0xfffffu, MOST_DEEP)], samplers[smoothClamp]),
                vec3(uv, fma(0.96875 * (level - darkest), 1.0 / across, 0.015625))).xy;
            float opened = log2(start);
            float near = bits(0x3a83126fu) > cell.y ? coarse : cell.x * (1.0 / cell.y);
            float base = fma(row(0x3d0).x, coarse - near, near + opened);
            float whole = opened + level;
            float detail = whole - base;
            base += bits(0x401e54e3u);
            local = exp2(fma(0.0 < base ? tone.z : tone.y, base, fma(tone.w, detail, bits(0xc01e54e3u) - whole)));
        }
        vec2 spread = bits(rowOf(rowPlace(buffers.v[2], 4u)).xy);
        vec2 bloom = bits(first[4].xy);
        float other = fma(2.0, texelFetch(layers[noise], ivec3(pixel.yx, turn), 0).x, -1.0);
        vec3 glow = seen(min(image(0x4e0) & 0xfffffu, MOST_PLANES), smoothMips, fma(spread * bloom.y, vec2(grain, other), uv)).xyz;
        color = max(vec3(0.0), fma(vec3(local), color, bloom.x * (exposure * glow)) * start);

        vec4 knee = row(0x520);
        if (uintRow(0x520).y != 0u) color = knee.x * exp2(row(0x510).w * log2(color * (1.0 / knee.x)));
        if (min(modes.y, uintRow(0x500).x) != 0u) {
            uint line = lineAt(pass + 0x2c0ul);
            vec4 ends = row(0x530);
            vec2 slopes = row(0x540).xy;
            vec2 along = row(0x500).yz;
            color = vec3(curved(line, color.x, ends, slopes, along), curved(line, color.y, ends, slopes, along), curved(line, color.z, ends, slopes, along));
        }
        color = cubeAt(deepAt(pass + 0x240ul), fma(vec3(bits(0x3d8dda53u)), log2(color + bits(0x3b4b7e21u)), vec3(bits(0x3f179ac4u))));

        uvec4 ranges = rowOf(pass + 0x60ul);
        if (int(wordAt(rowPlace(ranges, 0u))) > 0) {
            vec4 one = bits(rowOf(rowPlace(ranges, 1u)));
            vec4 two = bits(rowOf(rowPlace(ranges, 2u)));
            vec2 three = bits(rowOf(rowPlace(ranges, 3u)).xy);
            vec3 cells = vec3(bits(0x3f783e10u)), corner = vec3(bits(0x3c783e10u));
            vec3 masks = seen(min(image(0x460) & 0xfffffu, MOST_PLANES), smoothClamp, uv).xyz;
            vec3 far = cubeAt(deepAt(pass + 0x300ul), fma(cells, color, corner));
            color = faded(color, far, band(depth, one.x, one.y, one.z, one.w, two.x));
            vec3 picked = cubeAt(deepAt(pass + 0xc0ul), fma(cells, color, corner));
            float mask = fma(masks.x, bits(0x3e59b3d0u), fma(masks.z, bits(0x3d93dd98u), bits(0x3f371759u) * masks.y));
            color = fma((picked - color) * band(depth, two.y, two.z, two.w, three.x, three.y), vec3(mask), color);
        }
        vec3 light = fma(vec3(bits(0x3e3851ecu)), exp2(14.0 * (color + bits(0xbed6358du))), vec3(bits(0x33d6bf95u)));
        float inverse = 1.0 / knee.z;
        color = cubeAt(deepAt(pass + 0x3e0ul), fma(vec3((knee.z - 1.0) * inverse), fma(vec3(bits(0x3d924925u)), log2(light), vec3(bits(0x3f18579au))), vec3(0.5 * inverse)));
    } else {
        color = max(vec3(0.0), color * gain);
        uvec4 table = rowOf(pass + 0x20ul);
        vec3 a = bits(typedRow(table, 0u).xyz);
        vec4 b = bits(typedRow(table, 1u));
        vec3 above = fma(fma(a.xxx, color, b.xxx), color, b.yyy);
        vec3 below = fma(fma(a.xxx, color, a.yyy), color, b.zzz);
        color = sat(a.z * fma(above, 1.0 / below, vec3(-b.w)));
    }

    vec4 frame = row(0x220);
    if (uintRow(0x220).w != 0u) {
        float by = texture(sampler1D(lines[lineAt(pass + 0xa0ul)], samplers[smoothClamp]), sat(ring(row(0x210), row(0x230), row(0x240)))).w;
        float bound = row(0x240).z;
        bool bounded = 1.0 < bound;
        vec3 edge = frame.xyz;
        if (bounded) {
            edge = min(max(edge, vec3(0.0)), vec3(0.5));
            color *= 1.0 / (bound + color);
        }
        color = faded(color, edge, frame.w * by);
        if (bounded) color = (bound * color) * (1.0 / max(vec3(bits(0x358637bdu)), 1.0 - color));
    }
    uvec4 last = rowOf(rowPlace(buffers.v[0], 0u));
    if (!film) {
        vec4 two = bits(rowOf(rowPlace(buffers.v[0], 2u)));
        vec4 three = bits(rowOf(rowPlace(buffers.v[0], 3u)));
        vec4 g = vec4(two.w, three.xyz);
        color = mix(fma(vec3(g.z), exp2(g.y * log2(color)), vec3(-g.w)), g.x * color, lessThan(color, vec3(bits(0x3b4d2e1cu))));
    }

    {
        float x = max(bits(0x3c23d70au), fma(color.z, bits(0x3e248e8au), fma(color.x, bits(0x3f03d07du), color.y * bits(0x3ea617c2u))));
        float y = max(0.0, fma(color.z, bits(0x3d837b4au), fma(color.x, bits(0x3e87e282u), color.y * bits(0x3f2b9f56u))));
        float z = max(0.0, fma(color.z, bits(0x3f59b3d0u), fma(color.x, bits(0x3ccb295fu), color.y * bits(0x3dff9724u))));
        float dim = sat(fma(row(0x460).x, bits(0x3d23d70au) * (1.0 / (bits(0x3d23d70au) + brightness)), row(0x460).y));
        float rod = row(0x450).w * (fma(bits(0x3faa3d71u), fma(z + y, 1.0 / x, 1.0), bits(0xbfd70a3du)) * y);
        color = fma(fma(row(0x450).xyz, vec3(rod), -color), vec3(dim), color);
    }

    vec4 cover = row(0x480);
    if (uintRow(0x480).w != 0u) {
        vec4 bend = row(0x490);
        vec2 by = vec2(1.0) / vec2(fma(bend.z - bend.w, uv.y, bend.w), fma(bend.y - bend.x, uv.x, bend.x));
        vec3 dirt = seen(min(image(0x420) & 0xfffffu, MOST_PLANES), smoothClamp, fma(cover.z * (uv - 0.5), by, 0.5 - cover.xy)).xyz;
        color = fma(vec3(cover.w), dirt - color, color);
    }

    float seenLight = fma(color.x, bits(0x3e59999au), fma(color.z, bits(0x3d93a92au), bits(0x3f372474u) * color.y));
    vec3 strength = bits(dither.xyz);
    if (last.w == 0u) {
        color = sat(fma(strength, vec3(grain), color));
        seenLight = sat(seenLight);
    } else {
        float side = grain == 0.0 ? 0.0 : bits(floatBitsToUint(grain) & 0x80000000u | 0x3f800000u);
        color = fma(strength, vec3((1.0 - sqrt(1.0 - abs(grain))) * side), color);
    }
    vec4 result = vec4(color, seenLight);
    shown = mix(result, clamp(result, -65504.0, 65504.0), lessThan(abs(result), vec4(bits(0x7f800000u))));
}
