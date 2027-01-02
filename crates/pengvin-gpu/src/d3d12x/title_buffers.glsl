// Records of the title for programs that were written for NVIDIA cards, on an Arc card: title addresses as they are.
#ifndef PENGVIN_TITLE_BUFFERS
#define PENGVIN_TITLE_BUFFERS

#include "buffer_format.glsl"

layout(push_constant, std430) uniform Inputs {
    uint p[64];
} root;

// DenormPreserve for 16 bits, as the translated programs have it.
spirv_execution_mode(extensions = ["SPV_KHR_float_controls"], capabilities = [4464], 4459, 16);

struct Arena {
    uint64_t arena;
    uvec2 size;
};
const Arena globals = Arena(0ul, uvec2(0u, 0x8000u));
#define TITLE_READ(name, type, align) \
    layout(buffer_reference, scalar, buffer_reference_align = align) restrict readonly buffer name { type v; }
#define TITLE_WRITE(name, type, align) \
    layout(buffer_reference, scalar, buffer_reference_align = align) restrict writeonly buffer name { type v; }

TITLE_READ(Read1, uint, 4);
TITLE_READ(Read2, uvec2, 4);
TITLE_READ(Read3, uvec3, 4);
TITLE_READ(ReadRow, uvec4, 16);
TITLE_READ(ReadPair, uvec2, 8);
TITLE_READ(Read4, uvec4, 4);
TITLE_WRITE(Write1, uint, 4);
TITLE_WRITE(Write3, uvec3, 4);
TITLE_WRITE(WriteRow, uvec4, 16);
TITLE_WRITE(Write4, uvec4, 4);

uint groupX() {
    return gl_WorkGroupID.x;
}

uint rootWord(uint at) {
    return root.p[at];
}

struct Raw {
    uint64_t at;
    uint size;
};

struct Records {
    uint64_t at;
    uint stride;
    uint count;
    uint width;
};

uint64_t titleAt(uint word) {
    return globals.arena + uint64_t(word);
}

uvec4 tableRow(uint table, uint offset) {
    return ReadRow(titleAt(table) + uint64_t(offset)).v;
}

uvec4 heapRow(uint heap, uint index) {
    return ReadRow(titleAt(heap) + (uint64_t(index) << 5)).v;
}

uvec4 heapView(uint heap, uint index) {
    return heapRow(heap, index);
}

bool inTitle(uvec4 d) {
    return (d.y & 0xffffu) < globals.size.y;
}

uint64_t baseOf(uvec4 d) {
    return globals.arena + packUint2x32(uvec2(d.x, d.y & 0xffffu));
}

uint strideOf(uvec4 d) {
    return max(bitfieldExtract(d.y, 16, 14), 1u);
}

Raw rawBuffer(uvec4 d) {
    return Raw(baseOf(d), all(bvec2(inTitle(d), (d.x & 15u) == 0u)) ? d.z * strideOf(d) : 0u);
}

bool holds(Raw b, uint at, uint bytes) {
    return all(bvec2(at <= b.size - bytes, b.size >= bytes));
}

uint read1(Raw b, uint at) {
    return holds(b, at, 4u) ? Read1(b.at + uint64_t(at)).v : 0u;
}

uvec2 read2(Raw b, uint at) {
    return holds(b, at, 8u) ? Read2(b.at + uint64_t(at)).v : uvec2(0u);
}

uvec3 read3(Raw b, uint at) {
    return holds(b, at, 12u) ? Read3(b.at + uint64_t(at)).v : uvec3(0u);
}

uvec4 readRow(Raw b, uint at) {
    if (!holds(b, at, 16u)) return uvec4(0u);
    uint64_t address = b.at + uint64_t(at);
    if ((uint(address) & 15u) == 0u) return ReadRow(address).v;
    return Read4(address).v;
}

uvec2 readPair(Raw b, uint at) {
    return holds(b, at, 8u) ? ReadPair(b.at + uint64_t(at)).v : uvec2(0u);
}

uvec4 read4(Raw b, uint at) {
    return holds(b, at, 16u) ? Read4(b.at + uint64_t(at)).v : uvec4(0u);
}

void write1(Raw b, uint at, uint v) {
    if (holds(b, at, 4u)) Write1(b.at + uint64_t(at)).v = v;
}

void write3(Raw b, uint at, uvec3 v) {
    if (holds(b, at, 12u)) Write3(b.at + uint64_t(at)).v = v;
}

void write4(Raw b, uint at, uvec4 v) {
    if (holds(b, at, 16u)) Write4(b.at + uint64_t(at)).v = v;
}

void writeRow(Raw b, uint at, uvec4 v) {
    if (holds(b, at, 16u)) WriteRow(b.at + uint64_t(at)).v = v;
}

uint indexWidth(uint word) {
    uint format = bufferFormat(word);
    const uvec2 BYTES = uvec2(1u << 5 | 1u << 6 | 1u << 18 | 1u << 19, 1u << (60 - 32) | 1u << (61 - 32));
    const uvec4 HALVES = uvec4(1u << 11 | 1u << 12 | 1u << 27 | 1u << 28, 0u, 1u << (69 - 64) | 1u << (70 - 64), 0u);
    uint bit = 1u << (format & 31u);
    uint at = format >> 5;
    bool bytes = at < 2u && (BYTES[at & 1u] & bit) != 0u;
    bool halves = (HALVES[at & 3u] & bit) != 0u;
    return bytes ? 8u : halves ? 16u : 32u;
}

Records indexRecords(uvec4 d) {
    return Records(baseOf(d), bitfieldExtract(d.y, 16, 14), inTitle(d) ? d.z : 0u, indexWidth(d.w));
}

uint indexAt(Records r, uint index, uint offset) {
    if (index >= r.count) return 0u;
    uint at = index * r.stride + offset + (uint(r.at) & 3u);
    uint64_t address = (r.at & ~3ul) + uint64_t(at & ~3u);
    uint word = Read1(address).v;
    uint shift = (at & 3u) * 8u;
    if (shift + r.width <= 32u) return bitfieldExtract(word, int(shift), int(r.width));
    uint pair = word >> shift | Read1(address + 4ul).v << (32u - shift);
    return bitfieldExtract(pair, 0, int(r.width));
}

uint readIndex(Records r, uint index) {
    return indexAt(r, index, 0u);
}

#endif
