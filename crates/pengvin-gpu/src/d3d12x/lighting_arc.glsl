// What the irradiance cache's and the primary probes' shading read and write by on an Arc card: the translator's set 0
// (pengvin-shader's indexed_abi) with title addresses as they are. A handle that is not one reads slot 0, buffer words
// past the end read 0, typed buffers go by the format of their descriptor.
#extension GL_EXT_nonuniform_qualifier : require
#extension GL_EXT_samplerless_texture_functions : require
#extension GL_EXT_shader_image_load_formatted : require
#extension GL_EXT_texture_shadow_lod : require
#extension GL_EXT_scalar_block_layout : require
#extension GL_EXT_shader_explicit_arithmetic_types_int16 : require
#extension GL_EXT_shader_explicit_arithmetic_types_int8 : require
#include "buffer_format.glsl"
#include "turns.glsl"

// DenormPreserve for 16 bits, as the translated program has it: without it the card takes a half under 6.1e-5 for 0.
spirv_execution_mode(extensions = ["SPV_KHR_float_controls"], capabilities = [4464], 4459, 16);

// The lane of the console's wave: the 64 lanes of a group of 64 are one wave there and two subgroups here.
#define LANE gl_LocalInvocationIndex

layout(constant_id = 0) const uint S_CLAMP_LIN_14 = 0u;
layout(constant_id = 1) const uint S_CLAMP_LIN_18 = 0u;
layout(constant_id = 2) const uint S_BORDER_LIN_18 = 0u;
layout(constant_id = 3) const uint S_WRAP_LIN_14 = 0u;
layout(constant_id = 4) const uint S_WRAP_LIN_18 = 0u;
layout(constant_id = 5) const uint S_CMP_CLAMP_18 = 0u;
layout(constant_id = 6) const uint S_CLAMP_POINT_14 = 0u;

layout(set = 0, binding = 1) uniform sampler samplers[];
layout(set = 0, binding = 1) uniform samplerShadow samplersShadow[];
layout(set = 0, binding = 2) uniform texture1D sampled1[];
layout(set = 0, binding = 3) uniform texture2D sampledF[];
layout(set = 0, binding = 4) uniform texture3D sampledF3[];
layout(set = 0, binding = 5) uniform textureCube sampledFC[];
layout(set = 0, binding = 7) uniform texture2DArray sampledFA[];
layout(set = 0, binding = 8) uniform textureCubeArray sampledFCA[];
layout(set = 0, binding = 12) uniform utexture2D sampledU[];
layout(set = 0, binding = 13) uniform utexture3D sampledU3[];
layout(set = 0, binding = 21) uniform itexture2D sampledI[];
layout(set = 0, binding = 22) uniform itexture3D sampledI3[];
layout(set = 0, binding = 30) uniform image2D storageF[];
layout(set = 0, binding = 31) uniform readonly image3D storageF3[];
layout(set = 0, binding = 37) uniform uimage2D storageU[];
layout(set = 0, binding = 38) uniform readonly uimage3D storageU3[];
layout(set = 0, binding = 44) uniform iimage2D storageI[];
layout(set = 0, binding = 45) uniform readonly iimage3D storageI3[];

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer DescMem { uvec4 q[]; };
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Word1 { uint v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word2 { uvec2 v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word3 { uvec3 v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Word4 { uvec4 v; };
layout(buffer_reference, std430, buffer_reference_align = 4) buffer WordRW { uint v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) writeonly buffer Word2W { uvec2 v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) writeonly buffer Word3W { uvec3 v; };
layout(buffer_reference, scalar, buffer_reference_align = 4) writeonly buffer Word4W { uvec4 v; };
layout(buffer_reference, scalar, buffer_reference_align = 1) writeonly buffer ByteW { uint8_t v; };
layout(buffer_reference, scalar, buffer_reference_align = 2) writeonly buffer HalfW { uint16_t v; };

// ---------------------------------------------------------------------------
// Descriptors
// ---------------------------------------------------------------------------

// x = first word, y = slot of a sampled view, z = slot of a storage view.
#define TSharp uvec3

uvec4 descriptorAt(uint base, uint off) {
    return DescMem(uint64_t(base & ~3u) + uint64_t(off)).q[0];
}

TSharp handleAt(uint base, uint off) {
    uvec2 h = descriptorAt(base, off).xy;
    if ((h.x >> 16) != 0x4E56u) return uvec3(0u);
    return (h.x & 0x40u) != 0u ? uvec3(h.x, 0u, h.y & 0x3fffu) : uvec3(h.x, h.y & 0x3fffffffu, 0u);
}

uint bufferBytes(uvec4 d) { return d.z * max(bitfieldExtract(d.y, 16, 14), 1u); }

// The settings buffers and how far these programs read into them. `whole` says that every one is that long: main asks once
// and has the program twice, so that the usual one reads its settings without a check.
#ifndef OWN_SETTINGS_BYTES
#define OWN_SETTINGS_BYTES 0x224u
#endif
#define EACH_SETTINGS(DO)                                                                                                 \
    DO(4u, 0x0280u, 0x7f0u) DO(4u, 0x0bc0u, 0xb50u) DO(4u, 0x02e0u, 0x710u) DO(4u, 0x0220u, 0x010u)                       \
    DO(5u, 0x0020u, 0x130u) DO(5u, CB_S5_SUN_OFF, 0x240u) DO(5u, CB_S5_SUN_OFF + 0x40u, OWN_SETTINGS_BYTES)
bool whole;

bool settingsAreWhole() {
    bool all = true;
#define ASK(slot, off, bytes) all = all && bufferBytes(descriptorAt(root.p[slot], off)) >= bytes;
    EACH_SETTINGS(ASK)
#undef ASK
    return all;
}

// The last word of a settings buffer's descriptor says how many bytes are known to be there. No buffer has these two bits.
const uint KNOWN = 0xc0000000u;
uint knownBytes(uint slot, uint byte_off) {
#define FIND(s, off, bytes) if (slot == s && byte_off == off) return bytes;
    EACH_SETTINGS(FIND)
#undef FIND
    return 0u;
}
uvec4 table_vsharp(uint slot, uint byte_off) {
    uvec4 d = descriptorAt(root.p[slot], byte_off);
    uint known = knownBytes(slot, byte_off);
    if (known != 0u) d.w = whole ? KNOWN | known : 0u;
    return d;
}
bool isKnown(uvec4 d, uint off, uint bytes) {
    uint known = (d.w & KNOWN) == KNOWN ? d.w & 0xffffu : 0u;
    return known >= bytes && off <= known - bytes;
}
TSharp table_tsharp(uint slot, uint byte_off) { return handleAt(root.p[slot], byte_off); }
TSharp bindless_tsharp(uint idx) { return handleAt(root.p[6], idx << 5); }

uint numberClass(TSharp t) { return (t.x >> 4) & 3u; }
uint64_t bufferBase(uvec4 d) { return packUint2x32(uvec2(d.x, d.y & 0xffffu)); }

// Raw buffers are (address, bytes): the size once, not at every load.
uvec4 struct_to_raw(uvec4 d) {
    return uvec4(d.x, d.y & 0xffffu, bufferBytes(d), 0u);
}

// ---------------------------------------------------------------------------
// Untyped buffers
// ---------------------------------------------------------------------------

bool wordsInside(uint size, uint off, uint bytes) { return size >= bytes && off <= size - bytes; }

uint rawWord(uint64_t base, uint size, uint off) {
    return wordsInside(size, off, 4u) ? Word1((base + uint64_t(off)) & ~3ul).v : 0u;
}

// A word past the end reads 0 on its own; the words before it are still read.
uint buf_u1(uvec4 d, uint off) { return rawWord(bufferBase(d), d.z, off); }
// A read half over the end: its words one by one. Whole records never come here, so it is kept small.
uvec4 wordsOverEnd(uvec4 d, uint off, uint count) {
    uvec4 r = uvec4(0u);
    COMPACT for (uint c = 0u; c < count; c++) r[c] = rawWord(bufferBase(d), d.z, off + 4u * c);
    return r;
}
uvec2 buf_u2(uvec4 d, uint off) {
    if (wordsInside(d.z, off, 8u)) return Word2((bufferBase(d) + uint64_t(off)) & ~3ul).v;
    return off < d.z ? wordsOverEnd(d, off, 2u).xy : uvec2(0u);
}
uvec3 buf_u3(uvec4 d, uint off) {
    if (wordsInside(d.z, off, 12u)) return Word3((bufferBase(d) + uint64_t(off)) & ~3ul).v;
    return off < d.z ? wordsOverEnd(d, off, 3u).xyz : uvec3(0u);
}
uvec4 buf_u4(uvec4 d, uint off) {
    if (wordsInside(d.z, off, 16u)) return Word4((bufferBase(d) + uint64_t(off)) & ~3ul).v;
    return off < d.z ? wordsOverEnd(d, off, 4u) : uvec4(0u);
}


uint sbuf_u1(uvec4 d, uint off) {
    if (isKnown(d, off, 4u)) return Word1((bufferBase(d) + uint64_t(off)) & ~3ul).v;
    return buf_u1(struct_to_raw(d), off);
}
uvec2 sbuf_u2(uvec4 d, uint off) {
    if (isKnown(d, off, 8u)) return Word2((bufferBase(d) + uint64_t(off)) & ~3ul).v;
    return buf_u2(struct_to_raw(d), off);
}
uvec3 sbuf_u3(uvec4 d, uint off) {
    if (isKnown(d, off, 12u)) return Word3((bufferBase(d) + uint64_t(off)) & ~3ul).v;
    return buf_u3(struct_to_raw(d), off);
}
uvec4 sbuf_u4(uvec4 d, uint off) {
    if (isKnown(d, off, 16u)) return Word4((bufferBase(d) + uint64_t(off)) & ~3ul).v;
    return buf_u4(struct_to_raw(d), off);
}
float sbuf_f1(uvec4 d, uint off) { return uintBitsToFloat(sbuf_u1(d, off)); }
vec2 sbuf_f2(uvec4 d, uint off) { return uintBitsToFloat(sbuf_u2(d, off)); }
vec4 sbuf_f4(uvec4 d, uint off) { return uintBitsToFloat(sbuf_u4(d, off)); }
#define sbuf_last3(d, off) vec4(uintBitsToFloat(sbuf_u3(d, off)), 0.0)

// ---------------------------------------------------------------------------
// Typed buffers (GFX10 formats)
// ---------------------------------------------------------------------------

// Widths of the channels (6 bits each), number format at 24, channel count at 28.
uint formatEntry(uint fmt) {
    const uint formats[78] = uint[78](
        0x00000000u, 0x10000008u, 0x11000008u, 0x12000008u, 0x13000008u, 0x14000008u,
        0x15000008u, 0x10000010u, 0x11000010u, 0x12000010u, 0x13000010u, 0x14000010u,
        0x15000010u, 0x16000010u, 0x20000208u, 0x21000208u, 0x22000208u, 0x23000208u,
        0x24000208u, 0x25000208u, 0x14000020u, 0x15000020u, 0x16000020u, 0x20000410u,
        0x21000410u, 0x22000410u, 0x23000410u, 0x24000410u, 0x25000410u, 0x26000410u,
        0x3000a2cbu, 0x3100a2cbu, 0x3200a2cbu, 0x3300a2cbu, 0x3400a2cbu, 0x3500a2cbu,
        0x3600a2cbu, 0x3000b2cau, 0x3100b2cau, 0x3200b2cau, 0x3300b2cau, 0x3400b2cau,
        0x3500b2cau, 0x3600b2cau, 0x4028a282u, 0x4128a282u, 0x4228a282u, 0x4328a282u,
        0x4428a282u, 0x4528a282u, 0x4008a28au, 0x4108a28au, 0x4208a28au, 0x4308a28au,
        0x4408a28au, 0x4508a28au, 0x40208208u, 0x41208208u, 0x42208208u, 0x43208208u,
        0x44208208u, 0x45208208u, 0x24000820u, 0x25000820u, 0x26000820u, 0x40410410u,
        0x41410410u, 0x42410410u, 0x43410410u, 0x44410410u, 0x45410410u, 0x46410410u,
        0x34020820u, 0x35020820u, 0x36020820u, 0x44820820u, 0x45820820u, 0x46820820u
    );
    return formats[fmt <= 77u ? fmt : 0u];
}

uint formatBytes(uint entry) {
    return ((entry & 63u) + ((entry >> 6) & 63u) + ((entry >> 12) & 63u) + ((entry >> 18) & 63u)) >> 3;
}

bool elementAt(uvec4 d, uint idx, uint bytes, out uint64_t at) {
    uint stride = bitfieldExtract(d.y, 16, 14);
    uint mode = bitfieldExtract(d.w, 28, 2);
    idx += bitfieldExtract(d.w, 23, 1) * LANE;
    at = bufferBase(d) + uint64_t(idx) * uint64_t(stride);
    if ((uint(at) & (min(bytes, 4u) - 1u)) != 0u) return false;
    if (mode == 0u) return idx < d.z && stride >= bytes;
    if (mode == 1u) return idx < d.z;
    if (mode == 2u) return d.z != 0u;
    return d.z >= bytes;
}

uint widen(uint h) {
    if ((h & 0x7c00u) == 0x7c00u) return ((h & 0x8000u) << 16) | 0x7f800000u | ((h & 0x3ffu) << 13);
    return floatBitsToUint(unpackHalf2x16(h).x);
}

// Channel `sel` (a dst_sel of the descriptor) of an element, as the bits the program gets.
uint channelOf(uvec4 words, uint entry, uint sel, bool inside) {
    uint number = (entry >> 24) & 7u;
    uint one = (number & 6u) == 4u ? 1u : 0x3f800000u;
    if (sel == 1u) return one;
    if (sel < 4u || !inside) return 0u;
    uint c = sel - 4u;
    if (c >= ((entry >> 28) & 7u)) return c == 3u ? one : 0u;
    uint at = 0u;
    if (c > 0u) at += entry & 63u;
    if (c > 1u) at += (entry >> 6) & 63u;
    if (c > 2u) at += (entry >> 12) & 63u;
    int width = int((entry >> (6u * c)) & 63u);
    uint word = words[at >> 5];
    int bit = int(at & 31u);
    bool signedNumber = (number & 1u) != 0u;
    uint bits = signedNumber ? uint(bitfieldExtract(int(word), bit, width)) : bitfieldExtract(word, bit, width);
    if ((number & 6u) == 4u) return bits;
    if (number == 6u) return width == 32 ? bits : widen(bits << (width == 11 ? 4u : (width == 10 ? 5u : 0u)));
    float value = signedNumber ? float(int(bits)) : float(bits);
    if (number < 2u) {
        // The quotient with one correcting step, as the translator divides.
        float most = float((1u << uint(width - (signedNumber ? 1 : 0))) - 1u);
        precise float inv = 1.0 / most;
        precise float q = value * inv;
        precise float r = fma(-q, most, value);
        q = fma(r, inv, q);
        value = signedNumber ? max(q, -1.0) : q;
    }
    return floatBitsToUint(value);
}

uvec4 elementWords(uint64_t at, uint bytes) {
    uvec4 words = uvec4(0u);
    if (bytes <= 4u) {
        words.x = Word1(at & ~3ul).v >> ((uint(at) & 3u) << 3);
    } else if (bytes == 8u) {
        words.xy = Word2(at).v;
    } else if (bytes == 12u) {
        words.xyz = Word3(at).v;
    } else {
        words = Word4(at).v;
    }
    return words;
}


uvec3 fmt_load(uvec4 d, uint idx, uint channels) {
    uint entry = formatEntry(bufferFormat(d.w));
    uint bytes = formatBytes(entry);
    uint64_t at;
    bool inside = entry != 0u && elementAt(d, idx, bytes, at);
    uvec4 words = uvec4(0u);
    if (inside) words = elementWords(at, bytes);
    uvec3 r = uvec3(channelOf(words, entry, d.w & 7u, inside), 0u, 0u);
    if (channels > 1u) r.y = channelOf(words, entry, (d.w >> 3) & 7u, inside);
    if (channels > 2u) r.z = channelOf(words, entry, (d.w >> 6) & 7u, inside);
    return r;
}

uint fmt_u1(uvec4 d, uint idx) {
    uint fmt = bufferFormat(d.w);
    // 32 bit and 8 bit unsigned words, which nearly every buffer here is.
    if ((fmt == 20u || fmt == 5u) && (d.w & 7u) == 4u) {
        uint bytes = fmt == 20u ? 4u : 1u;
        uint64_t at;
        if (!elementAt(d, idx, bytes, at)) return 0u;
        uint word = Word1(at & ~3ul).v;
        return fmt == 20u ? word : bitfieldExtract(word, int((uint(at) & 3u) << 3), 8);
    }
    return fmt_load(d, idx, 1u).x;
}
float fmt_f1(uvec4 d, uint idx) { return uintBitsToFloat(fmt_load(d, idx, 1u).x); }
uvec2 fmt_u2(uvec4 d, uint idx) { return fmt_load(d, idx, 2u).xy; }
vec3 fmt_f3(uvec4 d, uint idx) { return uintBitsToFloat(fmt_load(d, idx, 3u)); }

// Stores of whole numbers and of plain 32 bit words: what these programs write (all their typed targets are uint views).
void fmt_store(uvec4 d, uint idx, uvec4 value) {
    uint entry = formatEntry(bufferFormat(d.w));
    uint bytes = formatBytes(entry);
    uint number = (entry >> 24) & 7u;
    uint64_t at;
    if (entry == 0u || !elementAt(d, idx, bytes, at)) return;
    uvec4 words = uvec4(0u);
    uint offset = 0u;
    COMPACT for (uint c = 0u; c < 4u; c++) {
        uint width = (entry >> (6u * c)) & 63u;
        if (width == 0u) continue;
        uint most = bitfieldExtract(0xffffffffu, 0, int(width));
        uint raw = value[c];
        if (number == 4u) {
            raw = min(raw, most);
        } else if (number == 5u) {
            int high = int(most >> 1);
            raw = uint(clamp(int(raw), ~high, high));
        }
        words[offset >> 5] = bitfieldInsert(words[offset >> 5], raw, int(offset & 31u), int(width));
        offset += width;
    }
    if (bytes == 1u) {
        ByteW(at).v = uint8_t(words.x);
    } else if (bytes == 2u) {
        HalfW(at).v = uint16_t(words.x);
    } else if (bytes == 4u) {
        WordRW(at).v = words.x;
    } else if (bytes == 8u) {
        Word2W(at).v = words.xy;
    } else if (bytes == 12u) {
        Word3W(at).v = words.xyz;
    } else {
        Word4W(at).v = words;
    }
}

uint addRecord(uvec4 d, uint idx, uint value) {
    uint64_t at;
    if (!elementAt(d, idx, 4u, at)) return 0u;
    return atomicAdd(WordRW(at).v, value);
}

// ---------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------

#define TEX_F(t) sampledF[nonuniformEXT(min((t).y, 262143u))]
#define TEX_A(t) sampledFA[nonuniformEXT(min((t).y, 32767u))]

vec4 sample2D_l(TSharp t, uint s, vec2 uv, float lod) { return textureLod(sampler2D(TEX_F(t), samplers[s]), uv, lod); }
vec4 sample2D_lz(TSharp t, uint s, vec2 uv) { return sample2D_l(t, s, uv, 0.0); }
// A compute program has no quad to take a gradient from.
vec4 sample2D_normal(TSharp t, uint s, vec2 uv) { return sample2D_l(t, s, uv, 0.0); }
float sample2D_c_lz(TSharp t, uint s, vec2 uv, float dref) {
    return textureLod(sampler2DShadow(TEX_F(t), samplersShadow[s]), vec3(uv, dref), 0.0);
}
float sample2DArr_c_lz(TSharp t, uint s, vec3 uvl, float dref) {
    return textureLod(sampler2DArrayShadow(TEX_A(t), samplersShadow[s]), vec4(uvl, dref), 0.0);
}
vec4 sample2DArr_lz(TSharp t, uint s, vec3 uvl) { return textureLod(sampler2DArray(TEX_A(t), samplers[s]), uvl, 0.0); }
vec4 sample1D_lz(TSharp t, uint s, float u) {
    return textureLod(sampler1D(sampled1[nonuniformEXT(min(t.y, 16383u))], samplers[s]), u, 0.0);
}

// Face coordinates (centre 1.5) back to the direction they came from.
vec4 sampleCube_l(TSharp t, uint s, vec3 uvf, float lod) {
    precise float x = (uvf.x - 1.5) * 2.0;
    precise float y = (uvf.y - 1.5) * 2.0;
    uint layer = uint(int(floor(uvf.z)));
    uint face = layer & 7u;
    vec3 dir = face == 0u ? vec3(1.0, -y, -x)
             : face == 1u ? vec3(-1.0, -y, x)
             : face == 2u ? vec3(x, 1.0, y)
             : face == 3u ? vec3(x, -1.0, -y)
             : face == 4u ? vec3(x, -y, 1.0)
                          : vec3(-x, -y, -1.0);
    if ((t.x & 0x80u) != 0u) {
        return textureLod(samplerCubeArray(sampledFCA[nonuniformEXT(min(t.y, 32767u))], samplers[s]), vec4(dir, float(layer >> 3)), lod);
    }
    return textureLod(samplerCube(sampledFC[nonuniformEXT(min(t.y, 32767u))], samplers[s]), dir, lod);
}
vec4 sampleCube_lz(TSharp t, uint s, vec3 uvf) { return sampleCube_l(t, s, uvf, 0.0); }

vec4 gather4_2D_lz(TSharp t, uint s, vec2 uv) {
    uint kind = numberClass(t);
    if (kind == 1u) return uintBitsToFloat(textureGather(usampler2D(sampledU[nonuniformEXT(min(t.y, 32767u))], samplers[s]), uv));
    if (kind == 2u) return intBitsToFloat(textureGather(isampler2D(sampledI[nonuniformEXT(min(t.y, 32767u))], samplers[s]), uv));
    return textureGather(sampler2D(TEX_F(t), samplers[s]), uv);
}

vec4 fetchPlane(TSharp t, ivec2 at) {
    uint kind = numberClass(t);
    if ((t.x & 0x40u) != 0u) {
        if (kind == 1u) return uintBitsToFloat(imageLoad(storageU[nonuniformEXT(t.z)], at));
        if (kind == 2u) return intBitsToFloat(imageLoad(storageI[nonuniformEXT(t.z)], at));
        return imageLoad(storageF[nonuniformEXT(t.z)], at);
    }
    if (kind == 1u) return uintBitsToFloat(texelFetch(sampledU[nonuniformEXT(min(t.y, 32767u))], at, 0));
    if (kind == 2u) return intBitsToFloat(texelFetch(sampledI[nonuniformEXT(min(t.y, 32767u))], at, 0));
    return texelFetch(TEX_F(t), at, 0);
}

uvec4 volumeAt(TSharp t, ivec3 at) {
    uint kind = numberClass(t);
    if ((t.x & 0x40u) != 0u) {
        if (kind == 1u) return imageLoad(storageU3[nonuniformEXT(t.z)], at);
        if (kind == 2u) return uvec4(imageLoad(storageI3[nonuniformEXT(t.z)], at));
        return floatBitsToUint(imageLoad(storageF3[nonuniformEXT(t.z)], at));
    }
    if (kind == 1u) return texelFetch(sampledU3[nonuniformEXT(min(t.y, 16383u))], at, 0);
    if (kind == 2u) return uvec4(texelFetch(sampledI3[nonuniformEXT(min(t.y, 16383u))], at, 0));
    return floatBitsToUint(texelFetch(sampledF3[nonuniformEXT(min(t.y, 32767u))], at, 0));
}
uint fetchVolume(TSharp t, ivec3 at) { return volumeAt(t, at).x; }

void storeWords(TSharp t, ivec2 at, uvec4 data) {
    if (t.z == 0u) return;
    uint kind = numberClass(t);
    if (kind == 1u) {
        imageStore(storageU[nonuniformEXT(t.z)], at, data);
    } else if (kind == 2u) {
        imageStore(storageI[nonuniformEXT(t.z)], at, ivec4(data));
    } else if (kind == 3u) {
        vec4 v = uintBitsToFloat(data);
        v = mix(clamp(v, 0.0, 1.0), vec4(0.0), isnan(v));
        uvec4 c = uvec4(roundEven(v * vec4(31.0, 31.0, 31.0, 1.0)));
        imageStore(storageU[nonuniformEXT(t.z)], at, uvec4(c.x << 10 | c.y << 5 | c.z | c.w << 15));
    } else {
        imageStore(storageF[nonuniformEXT(t.z)], at, uintBitsToFloat(data));
    }
}
void storePlane(TSharp t, ivec2 at, vec4 data) { storeWords(t, at, floatBitsToUint(data)); }

// ---------------------------------------------------------------------------
// Numbers
// ---------------------------------------------------------------------------

uint f2uSat(float a) {
    if (isnan(a) || a <= 0.0) return 0u;
    return a >= 4294967296.0 ? 0xffffffffu : uint(a);
}
int f2iSat(float a) {
    if (isnan(a)) return 0;
    if (a <= -2147483648.0) return int(0x80000000u);
    return a >= 2147483648.0 ? 2147483647 : int(a);
}

// ---------------------------------------------------------------------------
// The programs' own names
// ---------------------------------------------------------------------------

uint probeHeight(uvec4 d, uint idx) { return fmt_u1(d, idx); }
void storeScore(uvec4 d, uint idx, uint v) { fmt_store(d, idx, uvec4(v)); }

uvec2 visibilityRecord(uvec4 d, uint at) {
    uint b0 = fmt_u1(d, at + 0u);
    uint b1 = fmt_u1(d, at + 1u);
    uint b2 = fmt_u1(d, at + 2u);
    uint b3 = fmt_u1(d, at + 3u);
    uint b4 = fmt_u1(d, at + 4u);
    uint b5 = fmt_u1(d, at + 5u);
    return uvec2((b3 << 24) | (b2 << 16) | (b1 << 8) | b0, (b5 << 8) | b4);
}

#define LOG2(x) log2(x)

#ifdef IRRADIANCE_CACHE_SHADE
// The probe's 64 rays run as more than one subgroup here.
shared uint parts[8];

uint groupAdd(uint value) {
    parts[gl_SubgroupID] = subgroupAdd(value);
    barrier();
    uint sum = 0u;
    for (uint k = 0u; k < gl_NumSubgroups; k++) sum += parts[k];
    return sum;
}
#endif

#define Cell uvec4
#define Cb uvec4
#define Rows uvec4
#define Pairs uvec4
#define Picked TSharp
#define table_cb table_vsharp
#define table_cell table_vsharp
#define table_rows(slot, off) struct_to_raw(table_vsharp(slot, off))
#define table_pairs(slot, off) struct_to_raw(table_vsharp(slot, off))

#define row_u4(d, at, k) lane_u4(d, at + k)
#define row_u2(d, at, k) lane_u2(d, at + k)
#define row_f4(d, at, k) lane_f4(d, at + k)
#define half_row_u4 row_u4
#define rec_u1(d, at, k) buf_u1(d, at + k)
#define rec_u2(d, at, k) buf_u2(d, at + k)
#define rec_u3(d, at, k) buf_u3(d, at + k)
#define rec_u4(d, at, k) buf_u4(d, at + k)
#define pair_u4(d, at, k) buf_u4(d, at + k)
#define pair_u2(d, at, k) buf_u2(d, at + k)
#define pair_f4(d, at, k) lane_f4(d, at + k)
#define cell_u4(d, at, k) buf_u4(d, at + k)
#define head_u2(d, at) lane_u2(d, at)
#define head_u2b(d, at) buf_u2(d, at)
#define plane_f4(d, at, i) lane_f4(d, at + 0xa0u + (i << 5))
#define light_colour(d, i) lane_f4(d, (i) << 4)
#define next_f4(d, at, k, c) lane_f4(d, at)
#define cube_at cube_proj
#define EACH_LIGHT(w, bit, first, mask, words, at)                         \
    COMPACT for (uint w = 0u; w < 8u; w++) {                               \
        uint bits = 0u;                                                    \
        if (w == 0u) {                                                     \
            bits = first;                                                  \
        } else if (bitfieldExtract(mask, int(w - 1u), 1) != 0u) {          \
            bits = fmt_u1(words, at + w);                                  \
        }                                                                  \
        uint wave_bits = subgroupOr(bits);                                 \
        COMPACT while (wave_bits != 0u) {                                  \
            uint bit = uint(findLSB(wave_bits));                           \
            wave_bits ^= (1u << bit);                                      \
            if (bitfieldExtract(bits, int(bit), 1) == 0u) continue;
#define EACH_LIGHT_END }}
#define EACH_VOLUME(bit, mask)                                             \
    uint wave_mask = subgroupOr(mask);                                     \
    COMPACT while (wave_mask != 0u) {                                      \
        uint bit = uint(findLSB(wave_mask));                               \
        wave_mask ^= (1u << bit);
#define EACH_VOLUME_END }
