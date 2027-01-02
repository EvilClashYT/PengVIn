// What tiled_lighting.frag reads by on an Arc card: the translator's set 0 (pengvin-shader's indexed_abi) with title
// addresses as they are. A handle that is not one reads slot 0, buffer words past the end read 0.
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_nonuniform_qualifier : require
#extension GL_EXT_samplerless_texture_functions : require
#extension GL_EXT_scalar_block_layout : require
#extension GL_EXT_shader_explicit_arithmetic_types_int64 : require
#extension GL_EXT_spirv_intrinsics : require
#include "buffer_format.glsl"
#include "turns.glsl"

// DenormPreserve for 16 bits, as the translated programs have it: the card takes a small half float for 0 without it, and
// the lamps keep their reach and fades in halves.
spirv_execution_mode(extensions = ["SPV_KHR_float_controls"], capabilities = [4464], 4459, 16);

layout(set = 0, binding = 1) uniform sampler samplers[];
layout(set = 0, binding = 2) uniform texture1D lines[];
layout(set = 0, binding = 3) uniform texture2D planes[];
layout(set = 0, binding = 4) uniform texture3D volumes[];
layout(set = 0, binding = 5) uniform textureCube cubes[];
layout(set = 0, binding = 7) uniform texture2DArray layers[];
layout(set = 0, binding = 8) uniform textureCubeArray cubeLayers[];
layout(set = 0, binding = 12) uniform utexture2D planesU[];
layout(set = 0, binding = 13) uniform utexture3D volumesU[];

layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word1 { uint v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word2 { uvec2 v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word3 { uvec3 v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word4 { uvec4 v; };

// What a buffer that is missing reads: 4096 bytes nobody writes (native/arc.rs).
const uint64_t ZEROES = 0x1ffec10000ul;

const uint FIXED = 4u;
const uint DIM_1D = 0u;
const uint DIM_2D = 1u;
const uint DIM_CUBE = 3u;
const uint AT_BASE = 0u;
const uint AT_LEVEL = 0u;
const uint PLACED = 0u;

struct Constants {
    uint64_t base;
    uint rows;
};

// No address of the title has this half: a view with it holds nothing.
bool strays(uint word) { return (word & 0xffffu) >= 0x7fffu; }
uint heldBy(uvec4 view) { return strays(view.y) ? 0u : view.z; }
uint titleHigh(uint word) { return word & 0xffffu; }
uint64_t titleTable(uint low) { return uint64_t(low & ~15u); }

Constants constantsOf(uvec4 view) {
    uint bytes = min(heldBy(view), 65536u) * max(bitfieldExtract(view.y, 16, 14), 1u);
    return Constants(packUint2x32(uvec2(view.x & ~15u, titleHigh(view.y))), min((bytes + 15u) >> 4, 4096u));
}

// A vector is there as a whole or not at all, as the card's own constant buffers have it for a row.
uint64_t rowPlace(uint64_t base, uint lead, uint rows, uint at, uint bytes) {
    return ((lead + at + bytes - 1u) >> 4) < rows ? base + uint64_t(lead) + uint64_t(at) : ZEROES + uint64_t(at & 0xff0u);
}
#define moduleConstants1(base, lead, rows, at, unit, grain) Word1(rowPlace(base, lead, rows, at, 4u)).v
#define moduleConstants2(base, lead, rows, at, unit, grain) Word2(rowPlace(base, lead, rows, at, 8u)).v
#define moduleConstants3(base, lead, rows, at, unit, grain) Word3(rowPlace(base, lead, rows, at, 12u)).v
#define moduleConstants4(base, lead, rows, at, unit, grain) Word4(rowPlace(base, lead, rows, at, 16u)).v
#define constant1(c, at) moduleConstants1((c).base, 0u, (c).rows, at, 4u, 16u)
#define constant2(c, at) moduleConstants2((c).base, 0u, (c).rows, at, 4u, 16u)
#define constantRow(c, at) moduleConstants4((c).base, 0u, (c).rows, at, 16u, 16u)
#define constantRowAt(c, moving, at) moduleConstants4((c).base, moving, (c).rows, at, 16u, 16u)

uint64_t recordPlace(uint64_t base, uint offset, bool live, uint at) {
    return live ? base + uint64_t(offset) + uint64_t(at) : ZEROES + uint64_t(at);
}
#define moduleLoad1(base, offset, live, at, unit, how) Word1(recordPlace(base, offset, live, at)).v
#define moduleLoad2(base, offset, live, at, unit, how) Word2(recordPlace(base, offset, live, at)).v
#define moduleLoad3(base, offset, live, at, unit, how) Word3(recordPlace(base, offset, live, at)).v
#define moduleLoad4(base, offset, live, at, unit, how) Word4(recordPlace(base, offset, live, at)).v

#define tableWord(table, at) Word1(titleTable(table) + uint64_t(at)).v
#define tableRow(table, at) Word4(titleTable(table) + uint64_t(at)).v

// An image is its slot, with the top bit where a cube lies in an array of cubes.
const uint CUBE_ARRAY = 0x80000000u;
uint slotOf(uvec2 handle) {
    if ((handle.x & 0xffff0040u) != 0x4e560000u) return 0u;
    return min(handle.y & 0x3fffffffu, 262143u) | ((handle.x & 0x80u) != 0u ? CUBE_ARRAY : 0u);
}
#define tableImage(table, at) slotOf(Word2(titleTable(table) + uint64_t(at)).v)
#define heapImage(table, id) slotOf(Word2(titleTable(table) + (uint64_t(id) << 5)).v)
#define flat18(image) ((image) & 0x3ffffu)
#define flat15(image) min(flat18(image), 32767u)
#define flat14(image) min(flat18(image), 16383u)

vec4 fetch2F(uint image, ivec2 p) { return texelFetch(planes[flat18(image)], p, 0); }
uvec4 fetch2U(uint image, ivec2 p) { return texelFetch(planesU[flat15(image)], p, 0); }
uvec4 fetch3U(uint image, ivec3 p) { return texelFetch(volumesU[flat15(image)], p, 0); }
vec4 sampleLevel2(uint image, uint state, vec2 at, float level) { return textureLod(sampler2D(planes[flat18(image)], samplers[state]), at, level); }
vec4 sampleBase2(uint image, uint state, vec2 at) { return sampleLevel2(image, state, at, 0.0); }
vec4 sampleBase3(uint image, uint state, vec3 at) { return textureLod(sampler3D(volumes[flat15(image)], samplers[state]), at, 0.0); }
vec4 sampleArrayBase(uint image, uint state, vec3 at) { return textureLod(sampler2DArray(layers[flat15(image)], samplers[state]), at, 0.0); }
vec4 gather2(uint image, uint state, vec2 at) { return textureGather(sampler2D(planes[flat18(image)], samplers[state]), at); }
uvec4 gatherBits(uint table, uint offset, uint state, vec2 at) {
    uvec2 handle = tableRow(table, offset).xy;
    uint image = slotOf(handle);
    if ((handle.x >> 4 & 3u) != 0u) return textureGather(usampler2D(planesU[flat15(image)], samplers[state]), at);
    return floatBitsToUint(gather2(image, state, at));
}
#define sample1(how, image, state, x) textureLod(sampler1D(lines[flat14(image)], samplers[state]), x, 0.0)
#define moduleSize(how, image, level) uvec4(textureSize(planes[flat18(image)], level), 0u, 0u)

vec4 cubeOf(uint image, uint state, vec3 way, float level) {
    if ((image & CUBE_ARRAY) != 0u) return textureLod(samplerCubeArray(cubeLayers[flat15(image)], samplers[state]), vec4(way, 0.0), level);
    return textureLod(samplerCube(cubes[flat15(image)], samplers[state]), way, level);
}
#define imageAt3(how, HERE, image, state, at) cubeOf(image, state, at, 0.0)
#define imageAt4(how, HERE, image, state, at) cubeOf(image, state, (at).xyz, (at).w)

// One whole number of a typed buffer of 8, 16 or 32 bits a texel.
uint wholeAt(uvec4 view, uint index) {
    uint format = bufferFormat(view.w);
    uint bytes = format == 20u ? 4u : format == 11u ? 2u : format == 5u ? 1u : 0u;
    uint stride = bitfieldExtract(view.y, 16, 14);
    if (bytes == 0u || (view.w & 7u) != 4u || index >= view.z || stride < bytes || strays(view.y)) return 0u;
    uint64_t place = packUint2x32(uvec2(view.x, titleHigh(view.y))) + uint64_t(index) * uint64_t(stride);
    uint word = Word1(place & ~3ul).v;
    return bytes == 4u ? word : bitfieldExtract(word, int(uint(place) & 3u) << 3, int(bytes) << 3);
}

float satFast(float x) { return clamp(x, 0.0, 1.0); }

// Half floats rounded towards zero, without their signs.
uint halfDown(float v) {
    uint word = floatBitsToUint(v) & 0x7fffffffu;
    return word < 0x38800000u ? uint(uintBitsToFloat(word) * 16777216.0) : (word >> 13) - 0x1c000u;
}
#define packHalvesDown(low, high) halfDown(low)

#define sineOfTurns(x) sine_turns(x)
#define cosineOfTurns(x) cosine_turns(x)
