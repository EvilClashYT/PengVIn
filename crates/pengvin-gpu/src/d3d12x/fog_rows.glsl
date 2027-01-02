// Set 0 of the translator and the title's own addresses, as fog_march_arc.comp reads them on Arc. A read past the end of a
// typed buffer gives 0, and so does a constant buffer that is too short.
layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Row {
    uvec4 v;
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Word {
    uint v;
};
layout(buffer_reference, std430, buffer_reference_align = 2) readonly buffer Half {
    uint16_t v;
};
layout(buffer_reference, std430, buffer_reference_align = 1) readonly buffer Byte {
    uint8_t v;
};

spirv_instruction(set = "GLSL.std.450", id = 79) float nmin(float x, float y);
spirv_instruction(set = "GLSL.std.450", id = 80) float nmax(float x, float y);
spirv_instruction(set = "GLSL.std.450", id = 80) vec3 nmax(vec3 x, vec3 y);
spirv_instruction(set = "GLSL.std.450", id = 81) float nclamp(float x, float lo, float hi);
spirv_instruction(set = "GLSL.std.450", id = 81) vec3 nclamp(vec3 x, vec3 lo, vec3 hi);
spirv_instruction(set = "GLSL.std.450", id = 81) vec4 nclamp(vec4 x, vec4 lo, vec4 hi);

// As the console converts: 0 for what is not a number, the ends for what does not fit. SPIR-V leaves both open, so
// only what fits is converted: 2147483520 is the largest float below 2 to the 31.
int toInt(float v) {
    int whole = int(nclamp(v, -2147483648.0, 2147483520.0));
    return isnan(v) ? 0 : v >= 2147483648.0 ? 0x7fffffff : whole;
}

uvec4 tableRow(uint table, uint off) {
    return Row(uint64_t(table & ~15u) + uint64_t(off)).v;
}

// 4096 bytes nobody writes, see native/arc.rs.
const uint64_t ZEROES = 0x1ffec10000ul;

// No address of the title has this half: a buffer with it holds nothing.
uint heldBy(uvec4 d) {
    return (d.y & 0xffffu) >= 0x7fffu ? 0u : d.z;
}

// Up to 65536 records are counted, more than any read here needs.
uint bytesOf(uvec4 d) {
    return min(heldBy(d), 65536u) * max(bitfieldExtract(d.y, 16, 14), 1u);
}

uint64_t bufferAt(uvec4 d, uint bytes) {
    uint64_t at = packUint2x32(uvec2(d.x, d.y & 0xffffu));
    return bytesOf(d) >= bytes ? at : ZEROES;
}

uvec2 imageRow(uint table, uint off) {
    return tableRow(table, off).xy;
}

// "last" is the last slot of the table the image is read from: 262143 for flat ones, less for the others.
uint sampledSlot(uint table, uint off, uint last) {
    uvec2 h = imageRow(table, off);
    return (h.x & 0xffff0040u) == 0x4e560000u ? min(h.y & 0x3fffffffu, last) : 0u;
}

uint sampledSlot(uint table, uint off) {
    return sampledSlot(table, off, 262143u);
}

// A view to write: its slot, 0 for none, and its kind of number: 0 = float, 1 = unsigned, 2 = signed, 3 = B5G5R5A1.
uvec2 storedView(uint table, uint off) {
    uvec2 h = imageRow(table, off);
    return (h.x & 0xffff0040u) == 0x4e560040u ? uvec2(h.y & 0x3fffu, bitfieldExtract(h.x, 4, 2)) : uvec2(0u);
}

// The host has no storage image of B5G5R5A1: its texels are whole numbers there, packed and unpacked here.
uvec4 toTexel(uint kind, vec4 v) {
    if (kind != 3u) return floatBitsToUint(v);
    vec4 scaled = nclamp(v, vec4(0.0), vec4(1.0)) * vec4(31.0, 31.0, 31.0, 1.0);
    uvec4 c = uvec4(roundEven(scaled));
    return uvec4(c.x << 10 | c.y << 5 | c.z | c.w << 15, 0u, 0u, 0u);
}

vec4 fromTexel(uint kind, uvec4 bits) {
    if (kind != 3u) return uintBitsToFloat(bits);
    uint word = bits.x;
    vec3 c = vec3(bitfieldExtract(word, 10, 5), bitfieldExtract(word, 5, 5), bitfieldExtract(word, 0, 5));
    const float part = uintBitsToFloat(0x3d042108u);
    vec3 q = c * part;
    return vec4(fma(fma(-q, vec3(31.0), c), vec3(part), q), float(word >> 15 & 1u));
}

float sat(float x) { return nclamp(x, 0.0, 1.0); }
vec3 sat(vec3 x) { return nclamp(x, vec3(0.0), vec3(1.0)); }
float nmax3(float a, float b, float c) { return nmax(nmax(a, b), c); }
float nmin3(float a, float b, float c) { return nmin(nmin(a, b), c); }
// The console gives the least of the others when one of the three is not a number.
float median(float a, float b, float c) {
    float least = nmin(a, b);
    return isnan(a) || isnan(b) || isnan(c) ? nmin(least, c) : nmax(least, nmin(nmax(a, b), c));
}
float squareZ(vec3 v) { return fma(v.z, v.z, fma(v.x, v.x, v.y * v.y)); }
float square(vec3 v) { return fma(v.x, v.x, fma(v.z, v.z, v.y * v.y)); }

float normalizedRow(float value, float high, float low) {
    precise float first = value * high;
    return fma(value, low, first);
}

float unormByte(uint v) {
    return normalizedRow(float(v), 65793.0 / 16777216.0, (1.0 / 255.0) / 16777216.0);
}

float unormWord(uint v) {
    return normalizedRow(float(v), 1.0 / 65536.0, (1.0 / 65535.0) / 65536.0);
}

float snormByte(uint v) {
    return max(-1.0, normalizedRow(float(bitfieldExtract(int(v), 0, 8)), 16513.0 / 2097152.0, (1.0 / 127.0) / 2097152.0));
}

float snormWord(uint v) {
    return max(-1.0, normalizedRow(float(bitfieldExtract(int(v), 0, 16)), 1.0 / 32768.0, (1.0 / 32767.0) / 32768.0));
}

uint bufferFormat(uint word) {
    uint own = bitfieldExtract(word, 12, 7);
    bool console = (word & 0x1000000u) != 0u;
    return console || own < 30u ? own : own + (own >= 34u ? 14u : own >= 31u ? 12u : 6u);
}

float element(uint64_t at, uint bits, uint kind) {
    if (bits == 32u) return uintBitsToFloat(Word(at).v);
    if (bits == 16u) {
        uint v = uint(Half(at).v);
        return kind == 6u ? unpackHalf2x16(v).x
            : kind == 1u ? snormWord(v)
            : kind == 0u ? unormWord(v)
            : kind == 3u ? float(bitfieldExtract(int(v), 0, 16)) : float(v);
    }
    uint v = uint(Byte(at).v);
    return kind == 1u ? snormByte(v)
        : kind == 0u ? unormByte(v)
        : kind == 3u ? float(bitfieldExtract(int(v), 0, 8)) : float(v);
}

float smallFloat(uint bits, uint mantissa) {
    return unpackHalf2x16(bits << (10u - mantissa)).x;
}

vec3 typedRgb(uvec4 d, uint index) {
    uint fmt = bufferFormat(d.w);
    uint stride = bitfieldExtract(d.y, 16, 14);
    if (index >= heldBy(d) || stride == 0u) return vec3(0.0);
    uint64_t at = packUint2x32(uvec2(d.x, d.y & 0xffffu)) + uint64_t(index) * uint64_t(stride);
    if (fmt == 71u) {
        uvec2 v = uvec2(Word(at).v, Word(at + 4ul).v);
        return vec3(unpackHalf2x16(v.x), unpackHalf2x16(v.y).x);
    }
    if (fmt == 36u || fmt == 43u) {
        uint v = Word(at).v;
        return fmt == 36u
            ? vec3(smallFloat(v & 0x7ffu, 6u), smallFloat((v >> 11) & 0x7ffu, 6u), smallFloat(v >> 22, 5u))
            : vec3(smallFloat(v & 0x3ffu, 5u), smallFloat((v >> 10) & 0x7ffu, 6u), smallFloat(v >> 21, 6u));
    }
    uint channels = fmt >= 75u ? 4u : fmt >= 72u ? 3u : fmt >= 65u ? 4u : fmt >= 62u ? 2u : fmt >= 56u ? 4u
        : fmt >= 23u ? 2u : fmt >= 20u ? 1u : fmt >= 14u ? 2u : 1u;
    uint bits = fmt >= 72u || fmt >= 62u && fmt < 65u || fmt >= 20u && fmt < 23u ? 32u
        : fmt >= 65u || fmt >= 23u && fmt < 30u || fmt >= 7u && fmt < 14u ? 16u : 8u;
    uint kind = fmt >= 65u ? fmt - 65u : fmt >= 56u ? fmt - 56u : fmt >= 23u ? fmt - 23u
        : fmt >= 14u ? fmt - 14u : fmt >= 7u ? fmt - 7u : fmt - 1u;
    uint bytes = bits >> 3;
    if (fmt == 0u || fmt > 77u || fmt >= 30u && fmt < 56u || stride < channels * bytes) return vec3(0.0);
    vec3 v = vec3(element(at, bits, kind), 0.0, 0.0);
    if (channels > 1u) v.y = element(at + uint64_t(bytes), bits, kind);
    if (channels > 2u) v.z = element(at + uint64_t(2u * bytes), bits, kind);
    return v;
}

uint typedUint(uvec4 d, uint index) {
    uint stride = bitfieldExtract(d.y, 16, 14);
    if (index >= heldBy(d) || stride == 0u) return 0u;
    uint64_t at = packUint2x32(uvec2(d.x, d.y & 0xffffu)) + uint64_t(index) * uint64_t(stride);
    return stride >= 4u ? Word(at).v
        : stride == 2u ? uint(Half(at).v) : uint(Byte(at).v);
}
