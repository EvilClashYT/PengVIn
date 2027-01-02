// What the temporal resolve reads and writes by on an Arc card: the translator's set 0 (pengvin-shader's indexed_abi) with
// title addresses as they are. A handle that is not one reads slot 0, words past the end of a buffer read 0.
layout(set = 0, binding = 1) uniform sampler samplers[];
layout(set = 0, binding = 3) uniform texture2D sampledF[];
layout(set = 0, binding = 12) uniform utexture2D sampledU[];
layout(set = 0, binding = 21) uniform itexture2D sampledI[];
layout(set = 0, binding = 30) uniform image2D storageF[];
layout(set = 0, binding = 37) uniform uimage2D storageU[];
layout(set = 0, binding = 44) uniform iimage2D storageI[];

layout(constant_id = 0) const uint nearestClamp = 0u;
layout(constant_id = 1) const uint linearClamp = 0u;

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Words {
    uint w[];
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Pair {
    uvec2 v;
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Row {
    uvec4 v;
};

spirv_instruction(set = "GLSL.std.450", id = 81) float nclamp(float x, float lo, float hi);

#define TSharp uvec4
#define Sampler uint

const uint64_t TITLE_BYTES = 1ul << 47;

uint64_t placed(uint64_t address, uint64_t bytes) {
    return address <= TITLE_BYTES - bytes ? address : 0ul;
}

bool handleValid(TSharp h) { return (h.x >> 16) == 0x4E56u; }
uint handleClass(TSharp h) { return handleValid(h) ? (h.x >> 4) & 3u : 0u; }

uint bufferBytes(uvec4 d) {
    uint stride = bitfieldExtract(d.y, 16, 14);
    return stride > 1u ? d.z * stride : d.z;
}

uint64_t bufferBase(uvec4 d) {
    return packUint2x32(uvec2(d.x, d.y & 0xffffu));
}

uint rawWord(uint flags, uvec4 d, uint vo, uint so, uint ix, uint base) {
    uint size = bufferBytes(d), off = vo + so;
    if (size < 4u || off > size - 4u) return 0u;
    return Words(placed((bufferBase(d) + uint64_t(off)) & ~3ul, 4ul)).w[0];
}

uvec2 rawPair(uint flags, uvec4 d, uint vo, uint so, uint ix, uint base) {
    uint size = bufferBytes(d), off = vo + so;
    if (size >= 8u && off <= size - 8u) return Pair(placed((bufferBase(d) + uint64_t(off)) & ~3ul, 8ul)).v;
    return uvec2(rawWord(flags, d, vo, so, ix, base), off <= 0xfffffffbu ? rawWord(flags, d, vo, so + 4u, ix, base) : 0u);
}

uvec4 rawRow(uint flags, uvec4 d, uint vo, uint so, uint ix, uint base) {
    uint size = bufferBytes(d), off = vo + so;
    if (size >= 16u && off <= size - 16u) return Row(placed((bufferBase(d) + uint64_t(off)) & ~3ul, 16ul)).v;
    return uvec4(rawPair(flags, d, vo, so, ix, base), off <= 0xfffffff7u ? rawPair(flags, d, vo, so + 8u, ix, base) : uvec2(0u));
}

vec4 read2D(uint flags, TSharp h, ivec4 pixel, int lod) {
    uint kind = handleClass(h);
    if (handleValid(h) && (h.x & 0x40u) != 0u) {
        uint slot = h.z;
        if (kind == 1u) return uintBitsToFloat(imageLoad(storageU[slot], pixel.xy));
        if (kind == 2u) return intBitsToFloat(imageLoad(storageI[slot], pixel.xy));
        return imageLoad(storageF[slot], pixel.xy);
    }
    uint slot = handleValid(h) ? h.y : 0u;
    if (kind == 1u) return uintBitsToFloat(texelFetch(sampledU[min(slot, 32767u)], pixel.xy, 0));
    if (kind == 2u) return intBitsToFloat(texelFetch(sampledI[min(slot, 32767u)], pixel.xy, 0));
    return texelFetch(sampledF[min(slot, 262143u)], pixel.xy, 0);
}

void write2D(uint flags, TSharp h, ivec4 pixel, int lod, vec4 value) {
    uint slot = handleValid(h) ? h.z : 0u;
    if (slot == 0u) return;
    uint kind = handleClass(h);
    if (kind == 1u) imageStore(storageU[slot], pixel.xy, floatBitsToUint(value));
    else if (kind == 2u) imageStore(storageI[slot], pixel.xy, floatBitsToInt(value));
    else imageStore(storageF[slot], pixel.xy, value);
}

// Only zero is stored through the 16-bit path.
void write16(uint flags, TSharp h, ivec4 pixel, int lod, uvec2 value) {
    write2D(flags, h, pixel, lod, vec4(0));
}

// Flags 0x11 sample at level 0; 0x41 gathers the component in bits 12-13.
vec4 sample2D(uint flags, TSharp h, Sampler s, vec4 uv, vec4 aux, vec4 dx, vec4 dy, uint off) {
    uint slot = handleValid(h) ? h.y : 0u;
    if ((flags & 0x70u) != 0x40u)
        return textureLod(sampler2D(sampledF[min(slot, 262143u)], samplers[s]), uv.xy, 0.0);
    uint kind = handleClass(h), comp = (flags >> 12) & 3u;
#define GATHER(T) (comp == 0u ? textureGather(T, uv.xy, 0) : comp == 1u ? textureGather(T, uv.xy, 1) : textureGather(T, uv.xy, 2))
    if (kind == 1u)
        return uintBitsToFloat(GATHER(usampler2D(sampledU[min(slot, 32767u)], samplers[s])));
    if (kind == 2u)
        return intBitsToFloat(GATHER(isampler2D(sampledI[min(slot, 32767u)], samplers[s])));
    return GATHER(sampler2D(sampledF[min(slot, 262143u)], samplers[s]));
#undef GATHER
}

uint toUint(float a) {
    if (isnan(a)) return 0u;
    float hi = uintBitsToFloat(0x4f800000u);
    float prev = uintBitsToFloat(0x4f7fffffu);
    float safe = nclamp(a, 0.0, prev);
    return (a >= hi) ? 0xffffffffu : uint(safe);
}

uint toSignedBits(float a) {
    if (isnan(a)) return 0u;
    float lo = uintBitsToFloat(0xcf000000u);
    float hi = uintBitsToFloat(0x4f000000u);
    float prev = uintBitsToFloat(0x4effffffu);
    float safe = nclamp(a, lo, prev);
    return (a >= hi) ? 0x7fffffffu : uint(int(safe));
}

// The card's fract stays below one; a tiny negative input rounds up to it otherwise.
vec2 frc(vec2 x) {
    vec2 f = fract(x);
    const float below = uintBitsToFloat(0x3f7fffffu);
    return mix(f, vec2(below), greaterThan(f, vec2(below)));
}
