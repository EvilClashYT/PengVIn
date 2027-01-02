#include "nan_limits.glsl"

layout(push_constant, std430) uniform Root {
    uint s[64];
} root;

// Title addresses are the card's own.
const uint64_t TITLE_BYTES = 1ul << 47;

layout(set = 0, binding = 3) uniform texture2D sampled[];

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Read1 {
    uint v;
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Read2 {
    uvec2 v;
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Read3 {
    uint x, y, z;
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Read4 {
    uint x, y, z, w;
};
layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Row {
    uvec4 v;
};
layout(buffer_reference, std430, buffer_reference_align = 4) buffer Word {
    uint v;
};

struct Buf {
    uint64_t base;
    uint size;
};

uvec4 desc(uint64_t at) {
    return Row((at <= TITLE_BYTES - 16ul ? at : 0ul)).v;
}

uvec4 tableDesc(uint offset) {
    return desc(uint64_t(root.s[4] & ~31u) + offset);
}

uvec4 heapDesc(uint heap, uint index) {
    return desc(uint64_t(heap & ~31u) + (index << 5));
}

uint64_t descBase(uvec4 d) {
    return packUint2x32(uvec2(d.x, d.y & 0xffffu));
}

Buf open(uvec4 d) {
    uint64_t base = descBase(d) & ~3ul;
    uint size = d.z * max(bitfieldExtract(d.y, 16, 14), 1u);
    uint64_t room = base < TITLE_BYTES ? TITLE_BYTES - base : 0ul;
    return Buf(base, room < uint64_t(size) ? uint(room) : size);
}

Buf constants(uvec4 d) {
    d.x &= ~15u;
    return open(d);
}

bool holds(Buf b, uint offset, uint bytes) {
    return b.size >= bytes && offset <= b.size - bytes;
}

uint load1(Buf b, uint offset) {
    return holds(b, offset, 4u) ? Read1(b.base + offset).v : 0u;
}

uvec2 load2(Buf b, uint offset) {
    return holds(b, offset, 8u) ? Read2(b.base + offset).v : uvec2(0u);
}

uvec3 load3(Buf b, uint offset) {
    if (!holds(b, offset, 12u)) return uvec3(0u);
    Read3 r = Read3(b.base + offset);
    return uvec3(r.x, r.y, r.z);
}

uvec4 load4(Buf b, uint offset) {
    if (!holds(b, offset, 16u)) return uvec4(0u);
    uint64_t at = b.base + offset;
    if ((uint(at) & 15u) == 0u) return Row(at).v;
    Read4 r = Read4(at);
    return uvec4(r.x, r.y, r.z, r.w);
}

uvec4 row(Buf constants, uint offset) {
    return holds(constants, offset, 16u) ? Row(constants.base + offset).v : uvec4(0u);
}

uvec4 spanned(Buf constants, uint offset) {
    return uvec4(row(constants, offset - 4u).yzw, load1(constants, offset + 12u));
}

mat4 columns(Buf b, uint offset) {
    uint at = offset & ~15u;
    vec4 r0 = uintBitsToFloat(row(b, at));
    vec4 r1 = uintBitsToFloat(row(b, at + 16u));
    vec4 r2 = uintBitsToFloat(row(b, at + 32u));
    vec4 r3 = uintBitsToFloat(row(b, at + 48u));
    if ((offset & 15u) == 0u) return mat4(r0, r1, r2, r3);
    vec4 r4 = uintBitsToFloat(row(b, at + 64u));
    return mat4(vec4(r0.w, r1.xyz), vec4(r1.w, r2.xyz), vec4(r2.w, r3.xyz), vec4(r3.w, r4.xyz));
}

vec4 apply(mat4 m, vec3 p) {
    precise vec4 r = fma(m[0], p.xxxx, m[3]);
    r = fma(m[1], p.yyyy, r);
    r = fma(m[2], p.zzzz, r);
    return r;
}

float along(vec4 plane, vec3 p) {
    precise float r = fma(plane.z, p.z, plane.w);
    r = fma(plane.y, p.y, r);
    r = fma(plane.x, p.x, r);
    return r;
}

float rebase(float at, float origin, int tile) {
    precise float whole = trunc(at * 0.03125);
    precise float apart = whole - float(tile);
    precise float r = fma(-32.0, whole, at - origin);
    r = fma(32.0, apart, r);
    return r;
}

uint reserve(Buf counter, uint offset, uint count) {
    return holds(counter, offset, 4u) ? atomicAdd(Word(counter.base + offset).v, count) : 0u;
}

bool elementAt(uvec4 d, uint index, uint bytes, out uint64_t at) {
    uint stride = bitfieldExtract(d.y, 16, 14);
    uint mode = bitfieldExtract(d.w, 28, 2);
    at = descBase(d) + uint64_t(index) * stride;
    if (mode == 0u && stride < bytes || mode < 2u && index >= d.z || mode == 2u && d.z == 0u || mode == 3u && d.z < bytes) return false;
    return TITLE_BYTES >= bytes && at <= TITLE_BYTES - bytes;
}

uint typed1(uvec4 d, uint index) {
    uint64_t at;
    uint format = bitfieldExtract(d.w, 12, 7);
    uint bytes = format >= 7u && format <= 13u ? 2u : 4u;
    if (!elementAt(d, index, bytes, at)) return 0u;
    uint word = Read1((at & ~3ul)).v;
    if (bytes == 4u) return word;
    uint shift = uint(at & 2ul) << 3;
    return format == 12u ? uint(bitfieldExtract(int(word), int(shift), 16)) : bitfieldExtract(word, int(shift), 16);
}

void emit(uvec4 d, uint index, uint value) {
    uint64_t at;
    if (elementAt(d, index, 4u, at)) Word(at).v = value;
}

struct Pyramid {
    uint slot;
    ivec3 size;
};

Pyramid openPyramid(uint offset) {
    uvec4 h = tableDesc(offset);
    uint slot = (h.x >> 16) == 0x4e56u ? min(h.y & 0x3fffffffu, 262143u) : 0u;
    return Pyramid(slot, ivec3(textureSize(sampled[slot], 0), textureQueryLevels(sampled[slot])));
}

float powerBelow(float x) {
    return uintBitsToFloat(floatBitsToUint(x) & 0x7f800000u);
}

float farthest(Pyramid pyramid, vec2 screen, vec4 box) {
    vec2 grid = vec2(powerBelow(screen.x * 0.5), powerBelow(screen.y * 0.5));
    precise vec4 edge = vec4(floor(grid * box.xy), ceil(grid * box.zw));
    if (!all(lessThanEqual(abs(edge), vec4(1048576.0)))) return 0.0;
    ivec4 b = ivec4(edge);
    int top = max(findMSB(max(max(b.z - b.x, b.w - b.y) - 1, 0)), 0);
    int level = max(top - 1, 0);
    ivec4 t = ivec4(b.xy >> level, -(-b.zw >> level));
    if (max(t.z - t.x, t.w - t.y) >= 5) {
        level = top;
        t = ivec4(b.xy >> level, -(-b.zw >> level));
    }
    ivec2 count = min(t.zw - t.xy, ivec2(4));
    if (any(lessThan(count, ivec2(1)))) return 1.0;
    ivec2 first = t.xy, size = ivec2(grid) >> level;
    if (any(equal(size, ivec2(0)))) return 0.0;
    int last = pyramid.size.z - 1;
    if (level > last || ivec2(grid) != pyramid.size.xy) {
        vec2 uv = (vec2(first) + 0.5) / vec2(size);
        level = min(level, last);
        size = max(pyramid.size.xy >> level, ivec2(1));
        first = ivec2(floor(uv * vec2(size) - 0.498046875));
    }
    if (any(lessThan(first, ivec2(0))) || any(greaterThan(first + count, size))) return 0.0;
    float depth = 1.0;
    [[unroll]] for (int y = 0; y < 4; ++y)
        [[unroll]] for (int x = 0; x < 4; ++x)
            depth = nmin(depth, texelFetch(sampled[pyramid.slot], first + min(ivec2(x, y), count - 1), level).x);
    return depth;
}

struct Meshlet {
    vec3 center;
    float radius;
    vec3 normal;
    float cutoff;
    bool coned;
};

float lengthOf(vec3 a) {
    precise float r = a.y * a.y;
    r = fma(a.x, a.x, r);
    r = fma(a.z, a.z, r);
    return sqrt(r);
}

Meshlet decode(Buf mesh, uint index, vec3 center, vec3 ax, vec3 ay, vec3 az) {
    Meshlet m;
    uvec4 w = uvec4(load1(mesh, index * 16u + 12u), load4(mesh, index * 16u + 16u));
    float unit = uintBitsToFloat(0x3d020821u);
    m.coned = (w.w >> 14) != 0u;
    vec3 n = vec3(0.0);
    m.cutoff = 0.0;
    if (m.coned) {
        precise vec2 o = fma(vec2(unit), vec2(bitfieldExtract(w.w, 14, 6), bitfieldExtract(w.w, 20, 6)), vec2(-1.0));
        precise float z = 1.0 - abs(o.x) - abs(o.y);
        precise float t = nsat(-z);
        o += vec2(0.0 <= o.x ? -t : t, 0.0 <= o.y ? -t : t);
        precise float sum = o.y * o.y;
        sum = fma(z, z, sum);
        sum = fma(o.x, o.x, sum);
        n = vec3(o, z) * inversesqrt(sum);
        m.cutoff = fma(unit, float(w.w >> 26), -1.0);
    }
    float reach = float(1u << ((w.z >> 28) + 7u));
    precise float grain = uintBitsToFloat(0x3a000801u) * reach;
    precise vec3 local = fma(vec3(grain), vec3(w.z & 0xfffu, bitfieldExtract(w.z, 12, 12), w.w & 0xfffu), vec3(-reach));
    precise vec3 c = fma(local.xxx, ax, center);
    c = fma(local.yyy, ay, c);
    c = fma(local.zzz, az, c);
    m.center = c;
    m.radius = nmax(nmax(lengthOf(ay), lengthOf(az)), lengthOf(ax)) * unpackHalf2x16(w.x).y;
    precise vec3 turned = n.x * ax;
    turned = fma(n.yyy, ay, turned);
    turned = fma(n.zzz, az, turned);
    precise float sum = turned.y * turned.y;
    sum = fma(turned.z, turned.z, sum);
    sum = fma(turned.x, turned.x, sum);
    m.normal = turned * inversesqrt(sum);
    return m;
}

float beyond(vec4 side, vec3 eye) {
    precise float sum = side.z * side.z;
    sum = fma(side.w, side.w, sum);
    sum = fma(side.y, side.y, sum);
    sum = fma(side.x, side.x, sum);
    side *= inversesqrt(sum);
    precise float r = fma(eye.z, side.z, side.w);
    r = fma(eye.y, side.y, r);
    r = fma(eye.x, side.x, r);
    return r;
}

bool framed(Buf frame, uint viewAt, uint clipAt, Meshlet m) {
    vec3 eye = apply(columns(frame, viewAt), m.center).xyz;
    mat4 rows = transpose(columns(frame, clipAt));
    float a = beyond(rows[3] + rows[0], eye);
    float b = beyond(rows[3] - rows[0], eye);
    float c = beyond(rows[3] - rows[1], eye);
    float d = beyond(rows[3] + rows[1], eye);
    return !(0.0 >= m.radius) && !(a < -m.radius) && !(nmin(nmin(c, b), d) < -m.radius);
}

bool uncovered(Buf frame, uint screenAt, Pyramid pyramid, uvec4 screenV, Meshlet m) {
    mat4 clip = columns(frame, screenAt);
    precise vec3 lo = m.center - m.radius, hi = m.center + m.radius;
    precise vec4 x[2] = vec4[2](clip[0] * lo.x, clip[0] * hi.x);
    vec2 least = vec2(1.0), most = vec2(-1.0);
    float nearest = -1.0;
    [[unroll]] for (int i = 0; i < 8; ++i) {
        precise vec4 p = fma(clip[1], vec4((i & 2) != 0 ? hi.y : lo.y), x[i & 1]);
        p = fma(clip[2], vec4((i & 4) != 0 ? hi.z : lo.z), p) + clip[3];
        precise vec3 q = p.xyz * (1.0 / p.w);
        least = nmin(least, q.xy);
        most = nmax(most, q.xy);
        nearest = nmax(nearest, p.w >= p.z ? q.z : 1.0);
    }
    if (!(1.0 > nearest)) return true;
    vec2 screen = uintBitsToFloat(load2(constants(screenV), 0x44u));
    precise vec4 box = vec4(0.5 + least.x * 0.5, 0.5 - most.y * 0.5, 0.5 + most.x * 0.5, 0.5 - least.y * 0.5);
    return nearest >= farthest(pyramid, screen, box);
}
