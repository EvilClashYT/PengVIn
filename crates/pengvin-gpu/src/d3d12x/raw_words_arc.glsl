// Reads and writes of a raw buffer on an Arc card, title addresses as they are. `d` holds the address in x and y and the
// bytes in z. A word past the end reads 0 and is not written; the words before it still are.
layout(buffer_reference, std430, buffer_reference_align = 4) buffer RawWords {
    uint w[];
};

bool wordsInside(uvec4 d, uint off, uint bytes) { return d.z >= bytes && off <= d.z - bytes; }
RawWords wordsAt(uvec4 d, uint off) { return RawWords(packUint2x32(d.xy) + uint64_t(off)); }

uint loadWords1(uvec4 d, uint off) { return wordsInside(d, off, 4u) ? wordsAt(d, off).w[0] : 0u; }

uvec4 loadWordsOverEnd(uvec4 d, uint off, uint count) {
    uvec4 r = uvec4(0u);
    for (uint c = 0u; c < count && wordsInside(d, off + 4u * c, 4u); c++) r[c] = wordsAt(d, off).w[c];
    return r;
}

uvec2 loadWords2(uvec4 d, uint off) {
    if (!wordsInside(d, off, 8u)) return loadWordsOverEnd(d, off, 2u).xy;
    RawWords p = wordsAt(d, off);
    return uvec2(p.w[0], p.w[1]);
}

uvec3 loadWords3(uvec4 d, uint off) {
    if (!wordsInside(d, off, 12u)) return loadWordsOverEnd(d, off, 3u).xyz;
    RawWords p = wordsAt(d, off);
    return uvec3(p.w[0], p.w[1], p.w[2]);
}

uvec4 loadWords4(uvec4 d, uint off) {
    if (!wordsInside(d, off, 16u)) return loadWordsOverEnd(d, off, 4u);
    RawWords p = wordsAt(d, off);
    return uvec4(p.w[0], p.w[1], p.w[2], p.w[3]);
}

void storeWords3(uvec4 d, uint off, uvec3 v) {
    for (uint c = 0u; c < 3u && wordsInside(d, off + 4u * c, 4u); c++) wordsAt(d, off).w[c] = v[c];
}
