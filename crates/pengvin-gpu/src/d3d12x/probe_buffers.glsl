#include "normalized_rows.glsl"
#include "nan_limits.glsl"
layout(buffer_reference, std430, buffer_reference_align = 4) writeonly buffer OutWord {
    uint v;
};
layout(buffer_reference, std430, buffer_reference_align = 2) writeonly buffer OutHalf {
    uint16_t v;
};
layout(buffer_reference, std430, buffer_reference_align = 1) writeonly buffer OutByte {
    uint8_t v;
};

float signOf(float v, bool up) { return up ? abs(v) : -abs(v); }

vec3 unfold(float a, float b) {
    float z = 1.0 - (abs(a) + abs(b));
    float r = 1.0 - abs(z), square = r * r;
    float angle = uintBitsToFloat(0x3f490fdbu) * ((abs(b) - abs(a)) * (1.0 / r) + 1.0);
    float turn = r == 0.0 ? 0.0 : uintBitsToFloat(0x3e22f983u) * angle;
    float wide = r * sqrt(2.0 - square);
    return vec3(wide * signOf(turns_trig(turn, true), 0.0 <= a), wide * signOf(turns_trig(turn, false), 0.0 <= b),
        signOf(1.0 - square, 0.0 <= z));
}

float shortened(float v) {
    float cut = uintBitsToFloat(floatBitsToUint(v) & 0xffffe000u);
    return isinf(cut) ? cut : nmin(cut, 65504.0);
}

uint typed(uvec4 d, uint index) {
    uint stride = bitfieldExtract(d.y, 16, 14);
    uint64_t at = packUint2x32(uvec2(d.x, d.y & 0xffffu)) + uint64_t(index) * uint64_t(stride);
    uint word = Word(inArena(index < d.z ? at & ~3ul : 0ul, 4u)).v;
    word = index < d.z ? word : 0u;
    return stride >= 4u ? word : bitfieldExtract(word, int(uint(at) & 3u) * 8, int(stride * 8u));
}

float typedFloat(uvec4 d, uint index) {
    uint word = typed(d, index);
    uint format = bufferFormat(d.w);
    return format == 13u || format == 29u || format == 71u ? unpackHalf2x16(word).x
        : format == 7u ? unormWord(word)
        : format == 1u ? unormByte(word) : uintBitsToFloat(word);
}

void typedStore(uvec4 d, uint index, uint value) {
    if (index >= d.z) return;
    uint stride = bitfieldExtract(d.y, 16, 14);
    uint64_t at = globals.arena + packUint2x32(uvec2(d.x, d.y & 0xffffu)) + uint64_t(index) * uint64_t(stride);
    if (stride >= 4u) OutWord(at).v = value;
    else if (stride == 2u) OutHalf(at).v = uint16_t(value);
    else OutByte(at).v = uint8_t(value);
}

uint raw(uvec4 d, uint off) {
    bool held = 4u <= roomFrom(bytesIn(d), off);
    uint word = Word(inArena(held ? packUint2x32(uvec2(d.x, d.y & 0xffffu)) + uint64_t(off) : 0ul, 4u)).v;
    return held ? word : 0u;
}

uint packed9(vec3 v) {
    v = nclamp(v, vec3(0.0), vec3(uintBitsToFloat(0x477f8000u)));
    float most = nmax(uintBitsToFloat(0x37800000u), nmax(nmax(v.x, v.y), v.z));
    uint scale = (floatBitsToUint(most) + 0x07804000u) & 0x7f800000u;
    uvec3 bits = floatBitsToUint(v + uintBitsToFloat(scale));
    return (bits.x & 0x1ffu) | (bits.y << 9 | (bits.z << 18 | ((scale << 4) + 0x10000000u)));
}

struct Probe {
    uint at;
    float depth;
    uint normal;
};

Probe probeOf(uvec4 d, uint index) {
    uint off = 12u * index;
    uvec3 v = words3(packUint2x32(uvec2(d.x, d.y & 0xffffu)) + uint64_t(off), roomFrom(bytesIn(d), off));
    return Probe(v.x, uintBitsToFloat(v.y), v.z);
}
