// The title's wind on NVK: what blows at a place, and how far that moves what grows there. The title works all of it out
// for every vertex. The wind itself is the same for a whole instance, so here an instance has it once, and a vertex only
// its boughs. The title's compiler fused the sums of the last frame's wind and left this frame's apart: `fused`.

// Model table row containing the one-dimensional bend and distance curves.
#ifndef PENGVIN_WIND_CURVE
#define PENGVIN_WIND_CURVE 0x140u
#endif

const uint samplerHeap = 16u;
const float TINY = uintBitsToFloat(0x3a83126fu), SMALL = uintBitsToFloat(0x38d1b717u);

float mulAdd(bool fused, float a, float b, float c) {
    precise float r = fused ? fma(a, b, c) : a * b + c;
    return r;
}

vec2 mulAdd(bool fused, vec2 a, vec2 b, vec2 c) {
    precise vec2 r = fused ? fma(a, b, c) : a * b + c;
    return r;
}

vec3 mulAdd(bool fused, vec3 a, vec3 b, vec3 c) {
    precise vec3 r = fused ? fma(a, b, c) : a * b + c;
    return r;
}

float squared(bool fused, vec3 v) {
    precise float r = fma(v.z, v.z, fma(v.y, v.y, v.x * v.x));
    return fused ? lengthSquared(v) : r;
}

float magnitude(bool fused, vec3 v) {
    precise float r = fused ? fma(v.z, v.z, fma(v.x, v.x, v.y * v.y)) : v.x * v.x + v.y * v.y + v.z * v.z;
    return sqrt(r);
}

float aligned(bool fused, vec3 a, vec3 b) {
    precise float r = fused ? fma(a.x, b.x, fma(a.y, b.y, a.z * b.z)) : fma(a.z, b.z, fma(a.y, b.y, a.x * b.x));
    return r;
}

float unit01(float v) { return clamp(v, 0.0, 1.0); }

#define sceneImage(offset) tableImage(root.p[sceneTable], offset)
#define windSampler(offset) tableSampler(root.p[samplerHeap], offset)
#define wind1(at) uintBitsToFloat(card1(wind, at))
#define wind2(at) uintBitsToFloat(card2(wind, at, 8u))
#define wind4(at) uintBitsToFloat(card4(wind, at, 8u))

// The wind has its own tables for this frame and for the last. The words of the last are after this frame's.
#define LAST_WORDS 0x2a8u
#define ofFrame(last, now, was) ((last) ? was : now)

// Where a place is in one of the wind's volumes, and how far from its middle.
struct Volume {
    vec3 at;
    float off;
    bool inside;
};

Volume volumeAt(Card wind, uint words, vec3 place, bool sizeFirst) {
    vec3 scale = wind4(words + 0x20u).yzw;
    float size = wind1(words + 0x34u);
    precise vec3 from = place - wind4(words).xyz;
    precise vec3 at = sizeFirst ? scale * (size * from) : size * (scale * from);
    precise vec3 off = abs(at - 0.5);
    return Volume(at, max(max(off.x, off.y), off.z), all(lessThanEqual(off, vec3(0.5))));
}

float edgeOf(float steep, float off) {
    precise float r = steep * (off - 0.5);
    return unit01(r);
}

// The wind with the gusts that pass over a place.
vec3 gusted(Card wind, uint words, bool last, vec3 place, vec3 blow, bool fused) {
    uint state = windSampler(0x420u);
    vec4 a = wind4(words + 0xb8u), b = wind4(words + 0xc8u);
    precise vec2 atA = a.z * (place.xy - a.xy), atB = b.z * (place.xy - b.xy);
    vec3 way = sampleBase2(sceneImage(0x1320u), state, atA).xyz;
    precise vec3 force = vec3(b.w, wind2(words + 0xd8u)) * sampleBase2(sceneImage(0x16e0u), state, atB).xyz;
    float len = squared(fused, way);
    precise vec3 toward = TINY < len ? way * inversesqrt(len) : vec3(0.0);
    precise vec2 shake = fma(vec2(2.0), way.xy, vec2(-1.0));

    uint count = card1(wind, words + 0x11cu), image = sceneImage(0x16a0u);
    Bytes gusts = table(sceneTable, ofFrame(last, 0x400u, 0x7c0u));
    vec3 most = vec3(0.0), along = vec3(0.0);
    for (uint k = 0u; k < count; k++) {
        uint at = k * 60u;
        vec4 q = uintBitsToFloat(load4(gusts, at, 0u, 4u)), r = uintBitsToFloat(load4(gusts, at, 16u, 4u)),
             s = uintBitsToFloat(load4(gusts, at, 32u, 4u));
        vec2 t = uintBitsToFloat(load2(gusts, at, 52u, 4u));
        precise vec3 from = place - q.xyz;
        from = vec3(mulAdd(fused, vec2(a.w), shake, from.xy), from.z);
        precise vec2 uv = vec2(t.x * aligned(fused, s.yzw, from), -t.x * aligned(fused, vec3(q.w, r.xy), from));
        precise vec3 force1 = t.y * force * sampleBase2(image, state, uv).xyz * toward;
        vec3 way1 = vec3(r.zw, s.x);
        along = mix(along, way1, lessThan(abs(along), abs(way1)));
        most = max(most, force1);
    }
    precise float sum = most.y + most.x + most.z;
    return mulAdd(fused, along, vec3(sum), blow);
}

// The ground's height at a place, and which way it faces, with what is up negated.
vec4 groundAt(Card wind, uint words, vec3 place, bool fused) {
    uint image = sceneImage(0x1260u);
    vec2 size = vec2(moduleSize(DIM_2D | PLACED, image, 0).xy);
    vec4 from = wind4(words + 0xe8u), scale = wind4(words + 0x100u);
    vec2 slope = wind2(words + 0x110u);
    precise float u = scale.y * (place.x - from.y), y = place.y - from.z;
    vec2 at = vec2(u, mulAdd(fused, -scale.z, y, 1.0));
    vec4 s = imageAt2(DIM_2D | AT_BASE | GATHER, PLACED, image, gatherSamp, at);
    vec2 f = fract(mulAdd(fused, size, at, vec2(-0.5)));

    precise vec2 side = s.xz - s.w, rise = slope.y * side;
    precise float cross = slope.y * (s.y - s.z - side.x), low = s.y - s.x;
    float overX = mulAdd(fused, cross, f.x, rise.x);
    float overY = mulAdd(fused, mulAdd(fused, slope.y, s.y, mulAdd(fused, -slope.y, s.x, -rise.y)), f.y, rise.y);
    precise float twice = slope.x * 2.0;
    precise vec3 up = vec3(twice * overY, scale.w * -2.0 * overX, twice * (scale.w * 2.0));
    precise vec3 n = up * inversesqrt(squared(fused, up));

    float top = mulAdd(fused, side.y, f.x, s.w), bottom = mulAdd(fused, low, f.x, s.x);
    precise float between = bottom - top;
    return vec4(n.xy, -n.z, mulAdd(fused, scale.x, mulAdd(fused, between, f.y, top), from.w));
}

// What the zones of wind around a place add.
vec3 zonesAt(Card wind, uint words, bool last, vec3 place, float ground, bool fused) {
    Card zones = cardOf(tableRow(root.p[sceneTable], 0xa60u), 8u);
    uint count = card1(wind, words), state = windSampler(0x400u);
    precise float over = place.z - ground, under = ground - place.z;
    vec3 sum = vec3(0.0);
    for (uint k = 0u; k < count; k++) {
        uint at = (last ? count + k : k) * 0x90u;
#define zone4(offset) uintBitsToFloat(card4(zones, at + offset, 8u))
        vec4 a = zone4(0u), b = zone4(0x18u), c = zone4(0x28u), d = zone4(0x38u), last4 = zone4(0x80u);
        precise vec3 from = place - a.xyz;
        precise vec3 uv = vec3(b.x * from.x, mulAdd(fused, -b.y, from.y, 1.0), last4.y * from.z);
        uvec2 mode = floatBitsToUint(last4.zw);
        vec3 s = pickedLevel2(heapImage(root.p[resourceHeap], mode.y), state, uv.xy, uv.z).xyz;

        precise float above = d.y * (over - d.x), below = c.w * (c.z + under);
        float high = unit01(above), deep = unit01(below);
        precise float flank = 0.0 < high ? c.x * high : b.w * deep, stands = 1.0 - max(high, deep);
        float strength = max(0.0, above) < 1.0 ? last4.x : 0.0;
        precise vec3 part = zone4(0x50u).xyz * (s - vec3(d.zw, uintBitsToFloat(card1(zones, at + 0x48u))));
        vec3 v = mulAdd(fused, zone4(0x70u).xyz, clamp(part, 0.0, 1.0), zone4(0x60u).xyz);

        precise float flatApart = v.x * v.x + v.y * v.y, fullApart = v.x * v.x + fma(v.z, v.z, v.y * v.y);
        precise float flatFused = fma(v.y, v.y, v.x * v.x), fullFused = fma(v.z, v.z, flatFused);
        float level = fused ? flatApart : flatFused, full = fused ? fullApart : fullFused;
        precise vec3 levelled = vec3(v.xy * (SMALL < level ? inversesqrt(level) : 0.0), v.z);
        precise vec3 whole = v * (SMALL < full ? inversesqrt(full) : 0.0);
        v = mode.x == 1u ? levelled : mode.x == 2u ? whole : v;
        precise vec3 force = vec3(flank * v.xy, c.y * v.z * stands);
        sum = mulAdd(fused, force, vec3(strength), sum);
    }
    return sum;
}

// The wind at a place. Where it is calm it is that of the volume near the camera.
vec3 windAt(Card wind, bool last, vec3 place, float shelter, bool fused) {
    uint words = last ? LAST_WORDS : 0u, state = windSampler(0x400u), flags = card1(wind, words + 0x8cu);
    vec3 blow = vec3(0.0);
    float inside = 0.0, calm = 0.0;
    precise float most = wind1(words + 0x5cu) * shelter;
    if ((flags & 4u) != 0u) {
        Volume v = volumeAt(wind, words + 0x1e8u, place, false);
        if (v.inside) {
            vec4 s = sampleBase3(sceneImage(ofFrame(last, 0x1700u, 0xfa0u)), state, v.at);
            precise float calms = s.w * most;
            blow = s.xyz;
            calm = unit01(calms);
            inside = edgeOf(-10.0, v.off);
        }
    } else {
        Volume v = volumeAt(wind, words + 0x128u, place, false);
        if (v.inside) {
            blow = sampleBase3(sceneImage(ofFrame(last, 0xf60u, 0x10e0u)), state, v.at).xyz;
            if (0.0 < most && (flags & 2u) != 0u) {
                float s = sampleBase3(sceneImage(0xd80u), state, v.at).x;
                precise float left = 2.0 - wind1(words + 0x60u), speed = -magnitude(fused, blow);
                float power = clamp(mulAdd(fused, speed, recip(wind1(words + 0x174u)), left), TINY, 1.0);
                precise float calms = (1.0 - exp2(log2(1.0 - s) * recip(power))) * most;
                calm = unit01(calms);
            }
            inside = edgeOf(-5.0, v.off);
        }
    }
    if (0.0 < calm) {
        Volume v = volumeAt(wind, words + 0x248u, place, false);
        precise vec3 there = wind1(words + 0x124u) * sampleBase3(sceneImage(ofFrame(last, 0x14c0u, 0x1600u)), state, v.at).xyz;
        precise vec3 change = there - blow;
        return mulAdd(fused, change, vec3(calm), blow);
    }

    vec4 always = wind4(words + 0xa0u);
    vec2 speeds = wind2(words + 0xb0u);
    precise float faster = speeds.y - speeds.x, high = always.w * place.z;
    float speed = mulAdd(fused, faster, unit01(high), speeds.x);
    if (inside < 1.0) {
        Volume v = volumeAt(wind, words + 0x188u, place, true);
        if (v.inside) {
            precise vec3 base = always.xyz * speed;
            precise vec3 change = sampleBase3(sceneImage(ofFrame(last, 0x1360u, 0xc20u)), state, v.at).xyz - base;
            vec3 far = mulAdd(fused, vec3(wind1(words + 0x120u)), change, base);
            precise vec3 nearer = blow - far;
            blow = mulAdd(fused, nearer, vec3(inside), far);
            inside = edgeOf(-10.0, v.off);
        }
    }
    if (inside < 1.0 || (flags & 4u) == 0u) blow = gusted(wind, words, last, place, blow, fused);
    if (inside < 1.0) {
        // Past the volumes the wind follows the ground.
        vec4 ground = groundAt(wind, words, place, fused);
        vec3 all = mulAdd(fused, always.xyz, vec3(speed), zonesAt(wind, words, last, place, ground.w, fused));
        vec3 past = mulAdd(fused, vec3(-aligned(fused, ground.xyz, all)), ground.xyz, all);
        float len = squared(fused, past);
        precise vec3 sloped = TINY < len ? inversesqrt(len) * past * magnitude(fused, all) : vec3(0.0);
        vec2 height = wind2(words + 0xe0u);
        precise float low = height.y * (height.x + (ground.w - place.z));
        precise float share = wind1(words + 0xe8u) * unit01(low);
        precise vec3 change = sloped - all;
        vec3 far = mulAdd(fused, vec3(share), change, all);
        precise vec3 nearer = blow - far;
        blow = mulAdd(fused, nearer, vec3(inside), far);
    }
    return blow;
}

// Two numbers of 24 bits out of one.
uint mad24(uint a, uint b, uint c) { return (a & 0xffffffu) * (b & 0xffffffu) + c; }

const uint STIR = 0xc083c5u, STIR_MORE = 0x3c6ef35fu;

uvec2 stir(uint seed) {
    uint a = mad24(STIR, seed, STIR_MORE), b = mad24(STIR, a, STIR_MORE), c = mad24(STIR, b, a), d = mad24(STIR, c, b);
    uint e = c >> 12 ^ c, f = d >> 12 ^ d, g = mad24(STIR, f, e), h = mad24(STIR, g, f);
    return (uvec2(g, h) >> 12 ^ uvec2(g, h)) & 0xffffffu;
}

// Where in the noise an instance's boughs start.
struct Phase {
    vec2 from;
    uint seed;
};

Phase phaseOf(uint word) {
    uint a = mad24(STIR, word, STIR_MORE), k = STIR * (a & 0xffffffu), b = k + STIR_MORE, c = mad24(STIR, k + 0x4cdf5a75u, STIR_MORE);
    uint d = mad24(b, c, a), e = mad24(d, c, b), f = mad24(d, e, c);
    uint g = d >> 12 ^ d, h = e >> 12 ^ e, i = f >> 12 ^ f;
    uint x = mad24(h, i, g) & 0xffffffu, y = mad24(x, i, h) & 0xffffffu, z = mad24(x, y, i) & 0xffffffu;
    precise float seed = uintBitsToFloat(0x33800000u) * float(z);
    return Phase(vec2(x, y), floatBitsToUint(seed));
}

// What the wind does to an instance in a frame: up close to its boughs, and from afar to all of it at once. It is along
// the instance's own axes.
struct Sway {
    vec3 near, far;
    float close, stands;
};

// How much of the wind something under what grows there takes, from the 2 x 2 maps around the camera.
float standing(vec2 place) {
    uvec4 row = tableRow(root.p[sceneTable], 0x940u);
    Constants maps = constantsOf(row);
    precise vec2 cell = uintBitsToFloat(0x3b000000u) * (place - uintBitsToFloat(constant2(maps, 0u)));
    if (!(all(lessThanEqual(vec2(0.0), cell)) && all(lessThan(cell, vec2(2.0))))) return 1.0;
    uvec2 which = uvec2(cell);
    uint image = heapImage(root.p[resourceHeap], load1(bytesOf(row, 4u), (which.y << 1) + which.x << 2, 8u));
    precise vec2 uv = vec2(fract(cell.x), 1.0 - fract(cell.y));
    precise float left = 1.0 - imageAt2(DIM_2D | AT_BASE, PICKED, image, windSampler(0x410u), uv).y;
    return left;
}

vec3 ownAxes(vec3 x, vec3 y, vec3 z, vec3 blow, bool fused) {
    vec3 len = vec3(squared(fused, x), squared(fused, y), squared(fused, z));
    vec3 along = vec3(aligned(false, x, blow), aligned(false, y, blow), aligned(false, z, blow));
    precise vec3 r = inversesqrt(len) * along;
    return mix(vec3(0.0), r, lessThan(vec3(0.0), len));
}

Sway swayOf(Frame it, vec2 fade, float shelter, float height, bool fused) {
    Constants camera = tableUniforms(modelTable, CAMERA);
    Card wind = cardOf(tableRow(root.p[sceneTable], 0x380u), 8u);
    vec3 eye = uniformRow(camera, 0xc0u).xyz;
    Sway s;
    precise vec2 tile = it.at.xy - eye.xy;
    s.stands = standing(tile);
    s.close = 1.0;
    if (0.0 < fade.x) {
        Constants view = tableUniforms(modelTable, VIEW);
        precise vec3 from = it.at - vec3(uintBitsToFloat(constant1(view, 0x54u)), uintBitsToFloat(constant2(view, 0x58u)));
        precise float past = fade.y * (magnitude(fused, from) - fade.x);
        precise float x = 1.0 - unit01(past);
        precise float close = 1.0 - sample1(DIM_1D | AT_BASE, tableImage(root.p[modelTable], PENGVIN_WIND_CURVE), windSampler(0x410u), x).z;
        s.close = close;
    }
    s.near = vec3(0.0);
    s.far = vec3(0.0);
    for (uint k = 0u; k < 2u; k++) {
        bool afar = k == 1u, last = fused && !afar;
        if (afar ? !(s.close < 1.0) : s.close == 0.0) continue;
        precise float h = afar ? height : uintBitsToFloat(0x3f4ccccdu) * height;
        precise vec3 place = mulAdd(fused, vec3(h), it.z, it.at) - eye;
        precise vec3 blow = wind1((last ? LAST_WORDS : 0u) + 0x118u) * windAt(wind, last, place, shelter, fused);
        blow = ownAxes(it.x, it.y, it.z, blow, fused);
        if (afar) s.far = blow; else s.near = blow;
    }
    return s;
}

// The boughs: 80 bytes each. A vertex has one, which grows on up to eight others. The last is the whole plant.
#define BOUGH 80u
#define boughOf(which, row) load4(boughs.rows, (which) * BOUGH, (row) * 16u, 16u)

struct Boughs {
    Bytes rows;
    uint count, curve, noise, curveState, noiseState;
    float turnsNear, turnsFar;
};

Boughs boughsOf(bool last) {
    uvec4 row = tableRow(root.p[modelTable], 0u);
    precise vec2 turns = uintBitsToFloat(load2(table(sceneTable, 0x6e0u), 0x608u, 0u, 4u)) * uintBitsToFloat(0x3e22f983u);
    return Boughs(bytesOf(row, 16u), row.z, tableImage(root.p[modelTable], PENGVIN_WIND_CURVE), sceneImage(0xf00u), windSampler(0x410u),
                  windSampler(0x430u), last ? turns.y : turns.x, turns.x);
}

// How far along its curve a bough moves (of the fourth power and the second), of eight curves. How much it turns there is
// what that grows by, but for one. An array of them would be in scratch memory.
vec2 curveOf(uint which) {
    bool odd = (which & 1u) != 0u;
    vec2 a = odd ? vec2(0.398924, 0.3326) : vec2(0.754029, 0.221875), b = odd ? vec2(0.024577, 0.364816) : vec2(0.129428, 0.374571);
    vec2 c = odd ? vec2(-0.01, 0.22) : vec2(0.0, 0.3), d = odd ? vec2(0.0) : vec2(-0.02, 0.12);
    bool second = (which & 2u) != 0u;
    a = second ? b : a;
    c = second ? d : c;
    return which < 4u ? a : c;
}

vec3 swayed(Sway sway, Phase phase, Boughs boughs, uint own, vec3 local, bool fused) {
    uvec4 head = boughOf(own, 0u);
    uint depth = head.x & 0xffu;
    uint nears = sway.close != 0.0 ? depth + 1u : 0u, all = nears + (sway.close < 1.0 ? 1u : 0u);

    vec3 x = vec3(1.0, 0.0, 0.0), y = vec3(0.0, 1.0, 0.0), z = vec3(0.0, 0.0, 1.0), moved = vec3(0.0), near = vec3(0.0);
    uint seed = phase.seed;
    for (uint level = 0u; level < all; level++) {
        bool afar = level == nears;
        if (afar) {
            x = vec3(1.0, 0.0, 0.0);
            y = vec3(0.0, 1.0, 0.0);
            z = vec3(0.0, 0.0, 1.0);
            near = moved;
            moved = vec3(0.0);
            seed = phase.seed;
        }
#define grownOn(k) bitfieldExtract((k) < 4u ? head.y : head.z, int((k) & 3u) << 3, 8)
        uint which = afar ? boughs.count - 1u : level == depth ? own : grownOn(level);
        uvec4 a = boughOf(which, 0u), b = boughOf(which, 1u);
        vec4 c = uintBitsToFloat(boughOf(which, 2u)), d = uintBitsToFloat(boughOf(which, 3u)), e = uintBitsToFloat(boughOf(which, 4u));

        // How far up this bough the vertex is, or the next bough.
        float along;
        if (level < depth && !afar) {
            uint next = level + 1u == depth ? own : grownOn(level + 1u);
            along = unpackHalf2x16(load1(boughs.rows, next * BOUGH, 12u)).x;
        } else {
            precise vec3 from = local - vec3(d.zw, e.x);
            along = unit01(aligned(fused, e.yzw, from));
        }

        vec3 blow = afar ? sway.far : sway.near;
        precise float squares = fma(blow.z, blow.z, fma(blow.x, blow.x, blow.y * blow.y));
        float speed = fused ? sqrt(squares) : magnitude(false, blow);
        precise vec3 way = blow * (fused && (afar || level != depth) ? inversesqrt(squares) : recip(speed));
        way = SMALL < speed ? way : vec3(0.0);

        vec2 range = unpackHalf2x16(b.x), rates = unpackHalf2x16(b.y), sizes = unpackHalf2x16(b.z);
        precise float at = (speed - range.x) * recip(range.y - range.x);
        float bent = unit01(at);
        if (!afar) bent = sample1(DIM_1D | AT_BASE, boughs.curve, boughs.curveState, bent).x;
        precise float power = unpackHalf2x16(a.w).y * (afar ? 1.0 : sway.close) * bent;

        // The noise moves along a line of the bough's own.
        uvec2 first = stir(seed + which), second = stir(first.x);
        seed = second.x;
        vec2 line = mulAdd(fused, vec2(uintBitsToFloat(0x34000000u)), vec2(second), vec2(-1.0));
        precise float len = fma(line.y, line.y, line.x * line.x);
        precise vec2 dir = line * inversesqrt(len), from = uintBitsToFloat(0x33800000u) * (vec2(first) + phase.from);
        precise vec2 rate = uintBitsToFloat(0x3c23d70au) * rates * (afar ? boughs.turnsFar : boughs.turnsNear);
        vec2 n0 = sampleBase2(boughs.noise, boughs.noiseState, mulAdd(fused, vec2(rate.x), dir, from)).xy;
        precise vec2 change = 2.0 * (sampleBase2(boughs.noise, boughs.noiseState, mulAdd(fused, vec2(rate.y), dir, from)).xy - n0);
        precise vec2 one = fma(vec2(2.0), n0, vec2(-1.0));
        precise float more = sizes.y - sizes.x, push = power * uintBitsToFloat(b.w);
        precise vec2 wild = mulAdd(fused, change, vec2(power), one) * mulAdd(fused, power, more, sizes.x);

        // It swings about its two axes, and what is on it turns with it.
        vec3 axisX = turned(x, y, z, c.xyz), axisY = turned(x, y, z, vec3(c.w, d.xy));
        precise vec3 half1 = axisY.zxy * axisX.yzx;
        vec3 up = mulAdd(fused, -axisY.yzx, axisX.zxy, half1);
        vec2 swing = mulAdd(fused, vec2(aligned(fused, axisX, way), aligned(fused, axisY, way)), vec2(push), wild);
        uint which8 = bitfieldExtract(a.x, 8, 3);
        vec2 shape = curveOf(which8);
        precise float two = along * along, four = two * two, second2 = two * shape.y;
        float reach = mulAdd(fused, shape.x, four, second2);
        float steep = shape.x * (which8 == 6u ? -4.0 : 4.0);
        precise float turn = mulAdd(fused, two, steep, 2.0 * shape.y) * along * recip(max(SMALL, unpackHalf2x16(a.x).y));
        precise vec2 slopes = turn * swing, offs = reach * swing;
        vec2 lens = mulAdd(fused, slopes, slopes, vec2(1.0)), roots = sqrt(lens);
        vec2 shrink = fused ? inversesqrt(lens) : vec2(recip(roots.x), recip(roots.y));
        precise vec2 falls = offs * vec2(recip(slopes.x), recip(slopes.y)) * (roots - 1.0);
        falls = mix(vec2(0.0), falls, lessThan(vec2(TINY), abs(slopes)));
        precise vec3 down1 = falls.x * up, down2 = falls.y * up;
        precise vec3 to1 = -(mulAdd(fused, vec3(-offs.x), axisX, down1) * shrink.x);
        vec3 to = mulAdd(fused, -mulAdd(fused, vec3(-offs.y), axisY, down2), vec3(shrink.y), to1);
        moved = mulAdd(fused, to, vec3(level == 0u && !afar ? sway.stands : 1.0), moved);

        x = mulAdd(fused, vec3(-slopes.x), up, axisX);
        y = mulAdd(fused, vec3(-slopes.y), up, axisY);
        z = mulAdd(fused, vec3(slopes.y), axisY, mulAdd(fused, vec3(slopes.x), axisX, up));
        x = vec3(x * inversesqrt(squared(fused, x)));
        y = vec3(y * inversesqrt(squared(fused, y)));
        z = vec3(z * inversesqrt(squared(fused, z)));
    }
    if (nears == 0u || !(sway.close < 1.0)) return moved;
    precise vec3 nearer = near - moved;
    return mulAdd(fused, nearer, vec3(sway.close), moved);
}
