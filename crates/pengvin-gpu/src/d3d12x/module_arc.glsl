// What a compute program that is written over nvk.glsl reads and writes by on an Arc card: tiled_lighting_arc.glsl's
// constants and images, and the records, typed buffers and stored images such a program needs besides.
#extension GL_EXT_shader_image_load_formatted : require
#extension GL_EXT_texture_shadow_lod : require
#include "tiled_lighting_arc.glsl"

layout(set = 0, binding = 1) uniform samplerShadow samplersShadow[];
layout(set = 0, binding = 30) uniform writeonly image2D storedPlanes[];
layout(set = 0, binding = 37) uniform writeonly uimage2D storedPlanesU[];
layout(set = 0, binding = 44) uniform writeonly iimage2D storedPlanesI[];

spirv_instruction(set = "GLSL.std.450", id = 81) vec4 nclamp(vec4 x, vec4 lo, vec4 hi);

layout(buffer_reference, std430, buffer_reference_align = 4) writeonly buffer WordOut { uint v; };

#define constant3(c, at) moduleConstants3((c).base, 0u, (c).rows, at, 4u, 16u)
#define constant4(c, at) moduleConstants4((c).base, 0u, (c).rows, at, 4u, 16u)

struct Card {
    uint64_t base;
    bool held;
};
Card cardOf(uvec4 view, uint unit) {
    return Card(packUint2x32(uvec2(view.x & ~(unit - 1u), titleHigh(view.y))), heldBy(view) != 0u);
}
#define card2(c, at, unit) Word2(recordPlace((c).base, 0u, (c).held, at)).v
#define card4(c, at, unit) Word4(recordPlace((c).base, 0u, (c).held, at)).v

struct Bytes {
    uint64_t base;
    uint size;
};
Bytes bytesOf(uvec4 view, uint unit) {
    uint stride = max(bitfieldExtract(view.y, 16, 14), 1u);
    return Bytes(packUint2x32(uvec2(view.x & ~(unit - 1u), titleHigh(view.y))), heldBy(view) * stride);
}
#define holds(b, offset, end) ((offset) < max((b).size, (end) - 1u) - ((end) - 1u))
#define load1(b, offset, at) moduleLoad1((b).base, offset, holds(b, offset, (at) + 4u), at, 4u, 0u)
#define load2(b, offset, at, unit) moduleLoad2((b).base, offset, holds(b, offset, (at) + 8u), at, unit, 0u)
#define load3(b, offset, at, unit) moduleLoad3((b).base, offset, holds(b, offset, (at) + 12u), at, unit, 0u)
#define load4(b, offset, at, unit) moduleLoad4((b).base, offset, holds(b, offset, (at) + 16u), at, unit, 0u)

// Whole numbers of a typed buffer. Stores are for 32 bits a texel, all these programs write.
#define Texels uvec4
#define tableTexels(table, at) tableRow(table, at)
uvec4 texelU(uvec4 view, uint index) { return uvec4(wholeAt(view, index), 0u, 0u, 1u); }
void writeTexel(uvec4 view, uint index, uvec4 value) {
    uint stride = bitfieldExtract(view.y, 16, 14);
    if (bufferFormat(view.w) != 20u || index >= view.z || stride < 4u || strays(view.y)) return;
    WordOut(packUint2x32(uvec2(view.x & ~3u, titleHigh(view.y))) + uint64_t(index) * uint64_t(stride)).v = value.x;
}

vec4 fetchArrayF(uint image, ivec3 p) { return texelFetch(layers[flat15(image)], p, 0); }
#define compareAt2(how, HERE, image, state, at, than) textureLod(sampler2DShadow(planes[flat18(image)], samplersShadow[state]), vec3(at, than), 0.0)

// A view to write: its slot and its kind of number.
#define Stored uvec2
uvec2 tableStored(uint table, uint at) {
    uvec2 handle = Word2(titleTable(table) + uint64_t(at)).v;
    return (handle.x & 0xffff0040u) == 0x4e560040u ? uvec2(handle.y & 0x3fffu, handle.x >> 4 & 3u) : uvec2(0u);
}
// Kind 3 is B5G5R5A1, whose texels are whole numbers packed here.
uvec4 packed5551(vec4 v) {
    uvec4 c = uvec4(roundEven(nclamp(v, vec4(0.0), vec4(1.0)) * vec4(31.0, 31.0, 31.0, 1.0)));
    return uvec4(c.x << 10 | c.y << 5 | c.z | c.w << 15, 0u, 0u, 0u);
}
// Slot 0 is the zero every missing view reads: nothing is written there.
void write2F(uvec2 image, ivec2 p, vec4 v) {
    if (image.x == 0u) return;
    if (image.y == 0u) imageStore(storedPlanes[image.x], p, v);
    else if (image.y == 2u) imageStore(storedPlanesI[image.x], p, floatBitsToInt(v));
    else imageStore(storedPlanesU[image.x], p, image.y == 3u ? packed5551(v) : floatBitsToUint(v));
}

#define recip(x) (1.0 / (x))
#define sineTurns(x) sine_turns(x)
#define cosineTurns(x) cosine_turns(x)
