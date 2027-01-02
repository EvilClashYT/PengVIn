#ifndef PENGVIN_CARD
#define PENGVIN_CARD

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

layout(set = 0, binding = 1) uniform sampler samplers[];
layout(set = 0, binding = 3) uniform texture2D planes[];
layout(set = 0, binding = 12) uniform utexture2D wordPlanes[];
layout(set = 0, binding = 30) uniform writeonly image2D targets[];
layout(set = 0, binding = 37) uniform writeonly uimage2D wordTargets[];

layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Row { uvec4 v; };
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Word { uint v; };

uint64_t rowsOf(uvec4 d) {
    uint64_t at = packUint2x32(uvec2(d.x & ~15u, d.y & 0xffffu));
    return at != 0ul ? at : ZEROES;
}

uvec4 handleAt(uint slot, uint off) {
    return Row(globals.arena + (root.word[slot] & ~15u) + off).v;
}

uint viewAt(uint slot, uint off, bool words) {
    uvec4 h = handleAt(slot, off);
    bool known = (h.x & 0xffff004fu) == 0x4e560001u && ((h.x & 0x30u) != 0u) == words;
    return known ? min(h.y & 0x3fffffffu, 262143u) : 0u;
}

uint targetAt(uint slot, uint off, bool words) {
    uvec4 h = handleAt(slot, off);
    bool known = (h.x & 0xffff0040u) == 0x4e560040u && ((h.x & 0x30u) != 0u) == words;
    return known ? h.y & 0x3fffu : 0u;
}

#endif
