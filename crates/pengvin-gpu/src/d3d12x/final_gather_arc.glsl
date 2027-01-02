// How final_gather.comp reads and writes on an Intel Arc card: buffers at the title's own addresses, images through the
// translator's set 0.

// DenormPreserve for 16 bits, as the translated program has it: without it the card takes a half under 6.1e-5 for 0.
spirv_execution_mode(extensions = ["SPV_KHR_float_controls"], capabilities = [4464], 4459, 16);

layout(set = 0, binding = 1) uniform sampler gSamplers[];
layout(set = 0, binding = 3) uniform texture2D gTex2dF[];
layout(set = 0, binding = 12) uniform utexture2D gTex2dU[];
layout(set = 0, binding = 30) uniform image2D gImg2dF[];
layout(set = 0, binding = 37) uniform uimage2D gImg2dU[];

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer ReadWords {
    uint w[];
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer ReadVec2 {
    uvec2 v;
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer ReadVec4 {
    uvec4 v;
};

spirv_instruction(set = "GLSL.std.450", id = 81) float nclamp(float x, float lo, float hi);

const uint RAW_IMG_2D = 0x1u;
const uint RAW_IMG_2D_D16 = 0x200001u;
const uint RAW_SAMPLE_LOD = 0x11u;
const uint RAW_BUF = 0x9u;
const uint RAW_BUF_SCALAR = 0x80009u;
const uint RAW_BUF_FMT = 0x100009u;

layout(constant_id = 0) const uint SAMPLER_LINEAR_CLAMP = 0u;
layout(constant_id = 1) const uint SAMPLER_LINEAR_WRAP = 0u;

#define TSharp uvec4

uvec4 loadDesc(uint base, uint off) {
    return DescMem(uint64_t(base & ~3u) + uint64_t(off)).q[0];
}

TSharp loadTSharp(uint base, uint off) {
    uvec4 h = loadDesc(base, off);
    // An entry that is not an image reads slot 0, the empty image, as in the translated programs.
    if ((h.x >> 16u) != 0x4E56u) return uvec4(0u);
    if ((h.x & 0x40u) != 0u) return uvec4(h.x, 0u, h.y & 0x3fffu, 0u);
    return uvec4(h.x, h.y & 0x3fffffffu, 0u, 0u);
}

uvec4 slot0Desc(uint off) { return loadDesc(root.p[4], off); }
uvec4 slot1Desc(uint off) { return loadDesc(root.p[5], off); }
TSharp slot0Img(uint off) { return loadTSharp(root.p[4], off); }
TSharp slot1Img(uint off) { return loadTSharp(root.p[5], off); }

uvec4 rawBuffer(uvec4 d) {
    uint stride = max(bitfieldExtract(d.y, 16, 14), 1u);
    return uvec4(d.x, d.y & 0xffffu, d.z * stride, 0u);
}

uint bufSizeBytes(uvec4 d) {
    uint stride = bitfieldExtract(d.y, 16, 14);
    return stride > 1u ? d.z * stride : d.z;
}

// Every offset below is a multiple of 4, so the low bits of the address are those of the buffer, dropped once.
uint64_t bufferBase(uvec4 d) { return packUint2x32(uvec2(d.x & ~3u, d.y & 0xffffu)); }
bool wordsInside(uint size, uint off, uint bytes) { return size >= bytes && off <= size - bytes; }

uint checkedWord(uint64_t base, uint size, uint off) {
    return wordsInside(size, off, 4u) ? ReadWords(base + uint64_t(off)).w[0] : 0u;
}

// A read half over the end: a word past it reads 0, the words before it are still read.
uvec4 wordsOverEnd(uint64_t base, uint size, uint off, uint count) {
    uvec4 r = uvec4(0u);
    [[dont_unroll]]
    for (uint c = 0u; c < count; c++) r[c] = checkedWord(base, size, off + 4u * c);
    return r;
}

uvec2 words2(uint64_t at) { return ReadVec2(at).v; }
uvec3 words3(uint64_t at) { return uvec3(ReadVec2(at).v, ReadWords(at + 8ul).w[0]); }
uvec4 words4(uint64_t at) { return ReadVec4(at).v; }

uint checked1(uvec4 d, uint size, uint off) { return checkedWord(bufferBase(d), size, off); }
uvec2 checked2(uvec4 d, uint size, uint off) {
    if (wordsInside(size, off, 8u)) return words2(bufferBase(d) + uint64_t(off));
    return off < size ? wordsOverEnd(bufferBase(d), size, off, 2u).xy : uvec2(0u);
}
uvec3 checked3(uvec4 d, uint size, uint off) {
    if (wordsInside(size, off, 12u)) return words3(bufferBase(d) + uint64_t(off));
    return off < size ? wordsOverEnd(bufferBase(d), size, off, 3u).xyz : uvec3(0u);
}
uvec4 checked4(uvec4 d, uint size, uint off) {
    if (wordsInside(size, off, 16u)) return words4(bufferBase(d) + uint64_t(off));
    return off < size ? wordsOverEnd(bufferBase(d), size, off, 4u) : uvec4(0u);
}

uint rawBufLoad1(uint f, uvec4 d, uint vo, uint so, uint ix, uint b) { return checked1(d, d.z, vo + so + b); }
uvec2 rawBufLoad2(uint f, uvec4 d, uint vo, uint so, uint ix, uint b) { return checked2(d, d.z, vo + so + b); }
uvec3 rawBufLoad3(uint f, uvec4 d, uint vo, uint so, uint ix, uint b) { return checked3(d, d.z, vo + so + b); }
uvec4 rawBufLoad4(uint f, uvec4 d, uint vo, uint so, uint ix, uint b) { return checked4(d, d.z, vo + so + b); }

// Settings at fixed offsets. `whole`: their buffers hold every offset the program names. That is asked once, and the
// program is there twice, so that the usual one reads without a check.
bool whole;
bool holds(uvec4 d, uint bytes) { return bufSizeBytes(d) >= bytes; }
uint cbvLoad1(uvec4 d, uint off) {
    if (whole) return ReadWords(bufferBase(d) + uint64_t(off)).w[0];
    return checked1(d, bufSizeBytes(d), off);
}
uvec2 cbvLoad2(uvec4 d, uint off) {
    if (whole) return words2(bufferBase(d) + uint64_t(off));
    return checked2(d, bufSizeBytes(d), off);
}
uvec4 cbvLoad4(uvec4 d, uint off) {
    if (whole) return words4(bufferBase(d) + uint64_t(off));
    return checked4(d, bufSizeBytes(d), off);
}

uint gfx10FmtEntry(uint fmt) {
    uint w0 = 0u, w1 = 0u, w2 = 0u, w3 = 0u, nfmt = 0u, cnt = 0u;
    if (fmt >= 1u && fmt <= 6u) {
        w0 = 8u; nfmt = fmt - 1u; cnt = 1u;
    } else if (fmt >= 7u && fmt <= 13u) {
        w0 = 16u; nfmt = fmt - 7u; cnt = 1u;
    } else if (fmt >= 14u && fmt <= 19u) {
        w0 = 8u; w1 = 8u; nfmt = fmt - 14u; cnt = 2u;
    } else if (fmt >= 20u && fmt <= 22u) {
        w0 = 32u; nfmt = fmt - 20u + 4u; cnt = 1u;
    } else if (fmt >= 23u && fmt <= 29u) {
        w0 = 16u; w1 = 16u; nfmt = fmt - 23u; cnt = 2u;
    } else if (fmt >= 30u && fmt <= 36u) {
        w0 = 11u; w1 = 11u; w2 = 10u; nfmt = fmt - 30u; cnt = 3u;
    } else if (fmt >= 37u && fmt <= 43u) {
        w0 = 10u; w1 = 11u; w2 = 11u; nfmt = fmt - 37u; cnt = 3u;
    } else if (fmt >= 44u && fmt <= 49u) {
        w0 = 2u; w1 = 10u; w2 = 10u; w3 = 10u; nfmt = fmt - 44u; cnt = 4u;
    } else if (fmt >= 50u && fmt <= 55u) {
        w0 = 10u; w1 = 10u; w2 = 10u; w3 = 2u; nfmt = fmt - 50u; cnt = 4u;
    } else if (fmt >= 56u && fmt <= 61u) {
        w0 = 8u; w1 = 8u; w2 = 8u; w3 = 8u; nfmt = fmt - 56u; cnt = 4u;
    } else if (fmt >= 62u && fmt <= 64u) {
        w0 = 32u; w1 = 32u; nfmt = fmt - 62u + 4u; cnt = 2u;
    } else if (fmt >= 65u && fmt <= 71u) {
        w0 = 16u; w1 = 16u; w2 = 16u; w3 = 16u; nfmt = fmt - 65u; cnt = 4u;
    } else if (fmt >= 72u && fmt <= 74u) {
        w0 = 32u; w1 = 32u; w2 = 32u; nfmt = fmt - 72u + 4u; cnt = 3u;
    } else if (fmt >= 75u && fmt <= 77u) {
        w0 = 32u; w1 = 32u; w2 = 32u; w3 = 32u; nfmt = fmt - 75u + 4u; cnt = 4u;
    } else {
        return 0u;
    }
    return w0 | (w1 << 6) | (w2 << 12) | (w3 << 18) | (nfmt << 24) | (cnt << 28);
}

float normDivide(float value, float denom, float inv) {
    precise float q = value * inv;
    precise float r = fma(-q, denom, value);
    return fma(r, inv, q);
}

uint widenHalfBits(uint halfBits) {
    uint widened = floatBitsToUint(unpackHalf2x16(halfBits).x);
    if ((halfBits & 0x7c00u) == 0x7c00u) {
        return ((halfBits & 0x8000u) << 16) | 0x7f800000u | ((halfBits & 0x03ffu) << 13);
    }
    return widened;
}

uint decodeFmtChan(uint word, uint at, uint w, uint nfmt) {
    if (nfmt == 4u) return bitfieldExtract(word, int(at), int(w));
    if (nfmt == 5u) return uint(bitfieldExtract(int(word), int(at), int(w)));
    if (nfmt == 0u || nfmt == 2u) {
        float f = float(bitfieldExtract(word, int(at), int(w)));
        if (nfmt == 0u) {
            float denom = float((1u << w) - 1u);
            float inv = (w == 2u) ? (1.0 / 3.0)
                      : (w == 8u) ? (1.0 / 255.0)
                      : (w == 10u) ? (1.0 / 1023.0)
                      : (w == 11u) ? (1.0 / 2047.0)
                      : (1.0 / 65535.0);
            f = normDivide(f, denom, inv);
        }
        return floatBitsToUint(f);
    }
    if (nfmt == 1u || nfmt == 3u) {
        float f = float(bitfieldExtract(int(word), int(at), int(w)));
        if (nfmt == 1u) {
            float denom = float((1u << (w - 1u)) - 1u);
            float inv = (w == 2u) ? 1.0
                      : (w == 8u) ? (1.0 / 127.0)
                      : (w == 10u) ? (1.0 / 511.0)
                      : (w == 11u) ? (1.0 / 1023.0)
                      : (1.0 / 32767.0);
            f = max(normDivide(f, denom, inv), -1.0);
        }
        return floatBitsToUint(f);
    }
    uint u = bitfieldExtract(word, int(at), int(w));
    if (w == 32u) return u;
    uint halfBits = (w == 11u) ? (u << 4) : (w == 10u ? (u << 5) : u);
    return widenHalfBits(halfBits);
}

uvec2 fmtOutside(uint sx, uint sy, uint oneBits) {
    return uvec2(sx == 1u ? oneBits : 0u, sy == 1u ? oneBits : 0u);
}

uint selectChan(uint sel, uvec4 raw, uint oneBits) {
    if (sel == 0u) return 0u;
    if (sel == 1u) return oneBits;
    if (sel == 4u) return raw.x;
    if (sel == 5u) return raw.y;
    if (sel == 6u) return raw.z;
    if (sel == 7u) return raw.w;
    return 0u;
}

uint decodeSelected(uint sel, uvec4 raw, uint w0, uint w1, uint w2, uint w3, uint nfmt, uint cnt, uint oneBits) {
    if (sel == 0u) return 0u;
    if (sel == 1u) return oneBits;
    if (sel < 4u) return 0u;
    uint ci = sel - 4u;
    if (ci >= cnt) return ci == 3u ? oneBits : 0u;
    uint w = (ci == 0u) ? w0 : ((ci == 1u) ? w1 : ((ci == 2u) ? w2 : w3));
    uint bitOff = (ci == 0u) ? 0u : ((ci == 1u) ? w0 : ((ci == 2u) ? (w0 + w1) : (w0 + w1 + w2)));
    uint wi = bitOff >> 5;
    uint word = (wi == 0u) ? raw.x : ((wi == 1u) ? raw.y : ((wi == 2u) ? raw.z : raw.w));
    return decodeFmtChan(word, bitOff & 31u, w, nfmt);
}

// X and Y of an element of a typed buffer. One that is outside or off its format's alignment reads 0, or 1 where the
// descriptor selects it.
uvec2 fmtLoadCommon(uvec4 d, uint idx) {
    uint fmt = bitfieldExtract(d.w, 12, 7);
    uint stride = bitfieldExtract(d.y, 16, 14);
    uint mode = bitfieldExtract(d.w, 28, 2);
    uint effIdx = idx + bitfieldExtract(d.w, 23, 1) * gl_SubgroupInvocationID;
    uint sx = d.w & 7u;
    uint sy = (d.w >> 3) & 7u;

    // The formats the title binds here.
    if (fmt == 20u || fmt == 21u || fmt == 22u || fmt == 27u || fmt == 28u) {
        uint oneBits = (fmt == 22u) ? 0x3f800000u : 1u;
        uint needed = (mode == 1u || mode == 2u) ? 1u : 4u;
        bool enabled = (mode == 0u ? stride : d.z) >= needed;
        if (!enabled || (mode < 2u && effIdx >= d.z)) return fmtOutside(sx, sy, oneBits);
        uint64_t base = uint64_t(d.x) | (uint64_t(d.y & 0xffffu) << 32);
        uint64_t addr = base + uint64_t(effIdx) * uint64_t(stride);
        if ((addr & 3ul) != 0ul) return fmtOutside(sx, sy, oneBits);
        uint word = ReadWords(addr).w[0];
        uvec4 ch = uvec4(word, 0u, 0u, oneBits);
        if (fmt == 27u) {
            ch = uvec4(word & 0xffffu, word >> 16u, 0u, 1u);
        } else if (fmt == 28u) {
            ch = uvec4(
                uint(bitfieldExtract(int(word), 0, 16)),
                uint(bitfieldExtract(int(word), 16, 16)),
                0u,
                1u
            );
        }
        return uvec2(selectChan(sx, ch, oneBits), selectChan(sy, ch, oneBits));
    }

    uint entry = gfx10FmtEntry(fmt);
    if (entry == 0u) return fmtOutside(sx, sy, 0x3f800000u);
    uint w0 = entry & 63u;
    uint w1 = (entry >> 6) & 63u;
    uint w2 = (entry >> 12) & 63u;
    uint w3 = (entry >> 18) & 63u;
    uint nfmt = (entry >> 24) & 7u;
    uint cnt = (entry >> 28) & 7u;
    uint oneBits = (nfmt == 4u || nfmt == 5u) ? 1u : 0x3f800000u;
    uint elemBytes = (w0 + w1 + w2 + w3) >> 3;
    uint alignMask = min(elemBytes, 4u) - 1u;
    uint needed = (mode == 1u || mode == 2u) ? 1u : elemBytes;
    bool enabled = (mode == 0u ? stride : d.z) >= needed;
    if (!enabled || (mode < 2u && effIdx >= d.z)) return fmtOutside(sx, sy, oneBits);

    uint64_t base = uint64_t(d.x) | (uint64_t(d.y & 0xffffu) << 32);
    uint64_t addr = base + uint64_t(effIdx) * uint64_t(stride);
    if ((addr & uint64_t(alignMask)) != 0ul) {
        return fmtOutside(sx, sy, oneBits);
    }

    uvec4 raw = uvec4(0u);
    if (elemBytes == 1u) {
        uint word = ReadWords(addr & ~3ul).w[0];
        raw.x = (word >> (uint(addr & 3ul) << 3u)) & 0xffu;
    } else if (elemBytes == 2u) {
        uint word = ReadWords(addr & ~3ul).w[0];
        raw.x = (word >> (uint(addr & 2ul) << 3u)) & 0xffffu;
    } else if (elemBytes == 4u) {
        raw.x = ReadWords(addr).w[0];
    } else if (elemBytes == 8u) {
        raw.xy = ReadVec2(addr).v;
    } else if (elemBytes == 12u) {
        raw.xy = ReadVec2(addr).v;
        raw.z = ReadWords(addr + 8ul).w[0];
    } else if (elemBytes == 16u) {
        raw = ReadVec4(addr).v;
    }

    return uvec2(
        decodeSelected(sx, raw, w0, w1, w2, w3, nfmt, cnt, oneBits),
        decodeSelected(sy, raw, w0, w1, w2, w3, nfmt, cnt, oneBits)
    );
}

uint fmtLoad1(uvec4 d, uint idx) { return fmtLoadCommon(d, idx).x; }
uvec2 fmtLoad2(uvec4 d, uint idx) { return fmtLoadCommon(d, idx); }

vec4 rawImageLoadF(uint f, TSharp h, ivec4 coord, int s) {
    if ((h.x & 0x40u) != 0u) return imageLoad(gImg2dF[h.z], coord.xy);
    return texelFetch(gTex2dF[h.y], coord.xy, 0);
}

uvec4 rawImageLoadU(uint f, TSharp h, ivec4 coord, int s) {
    if ((h.x & 0x40u) != 0u) return imageLoad(gImg2dU[h.z], coord.xy);
    return texelFetch(gTex2dU[h.y], coord.xy, 0);
}

vec4 rawSample(uint f, TSharp h, uint sampSlot, vec4 coords, vec4 aux, vec4 ddx, vec4 ddy, uint off) {
    return textureLod(sampler2D(gTex2dF[h.y], gSamplers[sampSlot]), coords.xy, aux.x);
}

void rawImageStoreF(uint f, TSharp h, ivec4 coord, int s, vec4 data) {
    if ((h.x >> 16u) != 0x4E56u || h.z == 0u) return;
    imageStore(gImg2dF[h.z], coord.xy, data);
}

void rawImageStoreU(uint f, TSharp h, ivec4 coord, int s, uvec4 data) {
    if ((h.x >> 16u) != 0x4E56u || h.z == 0u) return;
    imageStore(gImg2dU[h.z], coord.xy, data);
}

void rawImageStoreD16(uint f, TSharp h, ivec4 coord, int s, uvec2 data) {
    if ((h.x >> 16u) != 0x4E56u || h.z == 0u) return;
    uint nc = (h.x >> 4u) & 3u;
    if (nc == 1u) {
        imageStore(gImg2dU[h.z], coord.xy, uvec4(0u));
    } else {
        imageStore(gImg2dF[h.z], coord.xy, vec4(0.0));
    }
}

uint f2uSat(float a) {
    float hi = uintBitsToFloat(0x4f800000u);
    float prev = uintBitsToFloat(0x4f7fffffu);
    float safe = nclamp(a, 0.0, prev);
    return (a >= hi) ? 0xffffffffu : uint(safe);
}

int f2iSat(float a) {
    if (isnan(a)) return 0;
    float lo = uintBitsToFloat(0xcf000000u);
    float hi = uintBitsToFloat(0x4f000000u);
    float prev = uintBitsToFloat(0x4effffffu);
    float safe = nclamp(a, lo, prev);
    return (a >= hi) ? 2147483647 : int(safe);
}

#define LOG2(x) log2(x)
