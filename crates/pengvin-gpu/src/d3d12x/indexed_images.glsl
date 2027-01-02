#extension GL_EXT_nonuniform_qualifier : require
#extension GL_EXT_samplerless_texture_functions : require
#extension GL_EXT_shader_image_load_formatted : require

#define real precise float
#define real2 precise vec2
#define real3 precise vec3
#define real4 precise vec4

// Title addresses are the card's own.
const uint64_t TITLE_BYTES = 1ul << 47;
// What a missing constant buffer reads: 4096 bytes nobody writes (native/arc.rs).
const uint64_t ZEROES = 0x1ffec10000ul;

layout(set = 0, binding = 1) uniform sampler samplers[];
layout(set = 0, binding = 3) uniform texture2D planes[];
layout(set = 0, binding = 12) uniform utexture2D planesU[];
layout(set = 0, binding = 30) uniform image2D storedPlanes[];
layout(set = 0, binding = 37) uniform uimage2D storedPlanesU[];

layout(push_constant, std430) uniform Root { uint word[64]; } root;

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Word { uint v; };
layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Row { uvec4 v; };
layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Rows { vec4 v; };

uint64_t placed(uint64_t address, uint64_t bytes) {
    return address <= TITLE_BYTES - bytes ? address : 0ul;
}

uint64_t tableAt(uint slot, uint offset) {
    return placed(uint64_t(root.word[slot] & ~15u) + offset, 16ul);
}

uvec4 descriptor(uint slot, uint offset) {
    return Row(tableAt(slot, offset)).v;
}

uint64_t constants(uint slot, uint offset, uint bytes) {
    uvec4 d = descriptor(slot, offset);
    uint stride = bitfieldExtract(d.y, 16, 14);
    uint size = stride > 1u ? d.z * stride : d.z;
    uint64_t base = uint64_t(d.x & ~15u) | (uint64_t(d.y & 0xffffu) << 32);
    return size >= bytes && base <= TITLE_BYTES - bytes ? base : ZEROES;
}

uint wordAt(uint64_t base, uint offset) { return Word(base + offset).v; }
float scalarAt(uint64_t base, uint offset) { return uintBitsToFloat(Word(base + offset).v); }
vec4 rowAt(uint64_t base, uint offset) { return Rows(base + offset).v; }

bool showsWords(uvec4 h) { return (h.x & 0xffff0070u) == 0x4e560010u; }

uint sampledSlot(uint slot, uint offset, uint last) {
    uvec4 h = descriptor(slot, offset);
    return (h.x & 0xffff0040u) == 0x4e560000u ? min(h.y & 0x3fffffffu, last) : 0u;
}

uvec2 storedSlot(uint slot, uint offset) {
    uvec4 h = descriptor(slot, offset);
    return (h.x & 0xffff0040u) == 0x4e560040u ? uvec2(h.y & 0x3fffu, bitfieldExtract(h.x, 4, 2)) : uvec2(0);
}

#define plane(slot, offset) planes[sampledSlot(slot, offset, 262143u)]

float sat(float x) { return clamp(x, 0.0, 1.0); }
float bits(uint x) { return uintBitsToFloat(x); }
float most(vec3 v) { return max(max(v.x, v.y), v.z); }
