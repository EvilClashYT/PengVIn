#include "normalized_rows.glsl"
#include "nan_limits.glsl"

struct Arena {
    uint64_t arena;
    uint64_t size;
};
// Title addresses are the card's own.
const Arena globals = Arena(0ul, 1ul << 47);
// What a missing buffer reads: 4096 bytes nobody writes (native/arc.rs).
const uint64_t ZEROES = 0x1ffec10000ul;
// DenormPreserve for 16 bits, as the translated programs have it.
spirv_execution_mode(extensions = ["SPV_KHR_float_controls"], capabilities = [4464], 4459, 16);

layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Row {
    uvec4 v;
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Word {
    uint v;
};

uint64_t inArena(uint64_t at, uint bytes) {
    return at != 0ul && at <= globals.size - uint64_t(bytes) ? at : ZEROES;
}

uint bytesIn(uvec4 d) { return d.z * max(1u, bitfieldExtract(d.y, 16, 14)); }

uint roomFrom(uint size, uint off) { return size - min(size, off); }

uvec3 words3(uint64_t at, uint room) {
    if (12u <= room) {
        at = inArena(at, 12u);
        return uvec3(Word(at).v, Word(at + 4ul).v, Word(at + 8ul).v);
    }
    return uvec3(4u <= room ? Word(inArena(at, 4u)).v : 0u, 8u <= room ? Word(inArena(at + 4ul, 4u)).v : 0u, 0u);
}

uvec4 tableRow(uint table, uint off) {
    return Row(inArena(uint64_t(table & ~15u) + uint64_t(off), 16u)).v;
}

uint64_t bufferAt(uvec4 d, uint bytes) {
    uint stride = bitfieldExtract(d.y, 16, 14);
    uint held = stride > 1u ? d.z * stride : d.z;
    uint64_t at = packUint2x32(uvec2(d.x, d.y & 0xffffu));
    return inArena(held >= bytes ? at : 0ul, bytes);
}

uvec2 imageRow(uint table, uint off) {
    return tableRow(table, off).xy;
}

uint sampledSlot(uvec2 h) {
    return (h.x & 0xffff0040u) == 0x4e560000u ? min(h.y & 0x3fffffffu, 262143u) : 0u;
}

uint storageSlot(uvec2 h) {
    return (h.x & 0xffff0040u) == 0x4e560040u ? h.y & 0x3fffu : 0u;
}

uint sampledSlot(uint table, uint off) {
    return sampledSlot(imageRow(table, off));
}

uint storageSlot(uint table, uint off) {
    return storageSlot(imageRow(table, off));
}

float nmax3(float a, float b, float c) { return nmax(nmax(a, b), c); }
float square(vec3 v) { return fma(v.x, v.x, fma(v.z, v.z, v.y * v.y)); }
float along(vec3 a, vec3 b) { return fma(a.x, b.x, fma(a.y, b.y, a.z * b.z)); }
