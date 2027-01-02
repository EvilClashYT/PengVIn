// The translator's set 0 for a card which takes title addresses as they are but no console descriptors: a handle in the
// title's heap names a slot of these tables (pengvin-shader's indexed_abi).
layout(set = 0, binding = 1) uniform sampler samplers[];
layout(set = 0, binding = 3) uniform texture2D sampledF[];
layout(set = 0, binding = 4) uniform texture3D sampledF3[];
layout(set = 0, binding = 13) uniform utexture3D sampledU3[];
layout(set = 0, binding = 22) uniform itexture3D sampledI3[];
layout(set = 0, binding = 31) uniform image3D storageF3[];
layout(set = 0, binding = 38) uniform uimage3D storageU3[];
layout(set = 0, binding = 45) uniform iimage3D storageI3[];

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Words {
    uint w[];
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Words4 {
    uvec4 v;
};

uvec4 descriptorAt(uint64_t at) {
    return Words4(at).v;
}

uvec4 descriptor(uint word, uint off) {
    return descriptorAt(uint64_t(root.word[word] & ~3u) + off);
}

uint64_t address(uvec4 d) {
    return packUint2x32(uvec2(d.x, d.y & 0xffffu));
}

uint sizeOf(uvec4 d) {
    return d.z * max(1u, bitfieldExtract(d.y, 16, 14));
}

uint wordAt(uvec4 d, uint off) {
    uint size = sizeOf(d);
    if (size < 4u || off > size - 4u) return 0u;
    return Words((address(d) + off) & ~3ul).w[0];
}

float numberAt(uvec4 d, uint off) {
    return uintBitsToFloat(wordAt(d, off));
}

// x = number class (0 float, 1 uint, 2 int, 3 packed 5551), y = sampled slot, z = storage slot; the unused one is 0.
uvec3 handleOf(uvec4 h) {
    if ((h.x >> 16) != 0x4E56u) return uvec3(0u);
    uint kind = (h.x >> 4) & 3u;
    return (h.x & 0x40u) != 0u ? uvec3(kind, 0u, h.y & 0x3fffu) : uvec3(kind, h.y & 0x3fffffffu, 0u);
}

uvec3 handle(uint word, uint off) {
    return handleOf(descriptor(word, off));
}
