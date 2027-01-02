// Temporal reconstruction can leave coverage dots visible in moving hair. Blend along
// the strands before upscaling to suppress them without blurring across the whole lock.
#include "hair_material.glsl"
// How much of a pixel is blended in hair that stands still, which the upscaler mostly settles itself, and in hair that moves.
const float STILL = 0.5;
const float MOVING = 0.85;
const float FAST = 1.5;
// How fast the weights fall over the distance squared: across a strand, along it, and where there is no clear direction.
const float ACROSS = 0.8;
const float ALONG = 0.4;
const float AROUND = 0.7;

bool hair_near(ivec2 p, ivec2 last) {
    // Every texel is read: stopping at the first one found takes the card longer.
    bool near = false;
    for (int i = 0; i < 9; ++i) {
        ivec2 q = clamp(p + ivec2(i % 3, i / 3) - 1, ivec2(0), last);
        near = hair(q) || near;
    }
    return near;
}

// The square root keeps one bright dot from outweighing the strand.
vec3 rooted(ivec2 p, ivec2 last) {
    vec3 c = texelFetch(colour, clamp(p, ivec2(0), last), 0).rgb;
    return all(finite(c)) ? sqrt(max(c, vec3(0.0))) : vec3(0.0);
}

#ifndef GUIDED
vec3 strands(ivec2 p, ivec2 last, vec3 c) {
    float shade[49];
    for (int i = 0; i < 49; ++i) shade[i] = dot(rooted(p + ivec2(i % 7, i / 7) - 3, last), LUMA);
    // The way the light changes most is across the strands. The dots mostly cancel out in sums of six.
    vec3 slopes = vec3(0.0);
    for (int y = 2; y <= 4; ++y) {
        for (int x = 2; x <= 4; ++x) {
            vec2 slope = vec2(0.0);
            for (int k = -1; k <= 1; ++k) {
                for (int far = 1; far <= 2; ++far) {
                    slope.x += shade[(y + k) * 7 + x + far] - shade[(y + k) * 7 + x - far];
                    slope.y += shade[(y + far) * 7 + x + k] - shade[(y - far) * 7 + x + k];
                }
            }
            slopes += vec3(slope * slope, slope.x * slope.y);
        }
    }
    vec2 twice = vec2(slopes.x - slopes.y, 2.0 * slopes.z);
    float clear = length(twice) / max(slopes.x + slopes.y, 1e-6);
    float angle = clear > 0.0 ? 0.5 * atan(twice.y, twice.x) : 0.0;
    vec2 across = vec2(cos(angle), sin(angle)), fall = mix(vec2(AROUND), vec2(ACROSS, ALONG), clear);
    vec3 sum = vec3(0.0);
    float total = 0.0;
    for (int y = -2; y <= 2; ++y) {
        for (int x = -2; x <= 2; ++x) {
            vec2 at = vec2(dot(vec2(x, y), across), dot(vec2(x, y), vec2(-across.y, across.x)));
            float weight = exp(-dot(fall, at * at));
            sum += weight * rooted(p + ivec2(x, y), last);
            total += weight;
        }
    }
    sum /= total;
    vec2 moved = texelFetch(motion, p, 0).xy;
    // What is no number would go on into the colour, which nothing repairs after this.
    float speed = all(finite(vec3(moved, 0.0))) ? length(moved) : 0.0;
    return mix(c, sum * sum, mix(STILL, MOVING, min(speed / FAST, 1.0)));
}

#else
#include "reflection.glsl"

// Outside the range of atan when the centre has no usable hair tangent.
float guideAngle = -5.0;

// Same tangent frame and packed angle as the HAIR path in tiled_lighting.frag.
vec3 axisAt(ivec2 q) {
    vec3 n = octahedral(bytes(texelFetch(normalGloss, q, 0).gba));
    vec2 code = texelFetch(strandData, q, 0).rg;
    uint flags = uint(round(255.0 * code.y));
    float a = 0.70710678 * code.x;
    float b = sqrt(max(1.0 - a * a, 0.0));
    vec2 t = (flags & 16u) != 0u ? vec2(b, a) : vec2(a, b);
    if ((flags & 32u) != 0u) t.x = -t.x;
    if ((flags & 64u) != 0u) t.y = -t.y;
    float side = n.z >= 0.0 ? 1.0 : -1.0;
    float inv = 1.0 / (side + n.z);
    float m = n.x * n.y * inv;
    return vec3(t.x * (side * n.x * n.x * inv - 1.0) + m * t.y,
                side * t.x * m + (n.y * n.y * inv - side) * t.y,
                side * t.x * n.x + t.y * n.y);
}

vec3 strands(ivec2 p, ivec2 last, vec3 c) {
    vec2 size = vec2(last + 1);
    vec2 ray = (vec2(p) + 0.5) / size - 0.5;
    vec2 focal = 0.5 / vec2(camera.right.w, camera.up.w);
    vec2 axis = vec2(0.0);
    vec2 center = vec2(0.0);
    float coverage = 0.0;
    // A tangent and its negative have the same smoothing direction.
    for (int i = 0; i < 9; ++i) {
        ivec2 q = clamp(p + ivec2(i % 3, i / 3) - 1, ivec2(0), last);
        if (!hair(q)) continue;
        vec3 t = axisAt(q);
        vec2 d = vec2(dot(t, camera.right.xyz), -dot(t, camera.up.xyz));
        d = (d * focal - ray * dot(t, camera.forward.xyz)) * (size / size.y);
        float w = i == 4 ? 4.0 : 1.0;
        coverage += w;
        vec2 vote = vec2(d.x * d.x - d.y * d.y, 2.0 * d.x * d.y) / max(0.04, dot(d, d));
        if (i == 4) center = vote;
        axis += w * vote;
    }
    float strength = length(axis);
    if (strength < 0.001) return c;
    axis /= strength;
    float confidence = clamp(strength / max(coverage, 3.0), 0.0, 1.0);
    // The thresholds below are in render pixels. Keep the still weights if
    // the provider supplies motion in other units or includes camera jitter.
    vec2 moved = (camera.flags & FLAG_RENDER_PIXEL_MOTION) != 0u ? texelFetch(motion, p, 0).xy : vec2(0.0);
    float speed = all(finite(vec3(moved, 0.0))) ? length(moved) : 0.0;
    float moving = smoothstep(0.0, 1.0, speed);

    // As coverage changes, the neighbours can vote for a different lock each frame.
    // Keep their confidence, but steer towards the visible strand where we have one.
    if (moving > 0.0) {
        vec2 aligned = axis + 2.0 * moving * center;
        if (dot(aligned, aligned) > 0.0001) axis = normalize(aligned);

        // Sampling this narrow 5x5 footprint pulls its long axis towards a row or
        // column. Counter-rotate by a fit to the measured second moments of the
        // moving kernel. The correction vanishes on the axes and diagonals.
        float xx = axis.x * axis.x;
        float sixth = xx * xx * xx;
        float turn = 0.56 * moving * axis.x * axis.y * sixth * sixth;
        axis = normalize(axis + turn * vec2(-axis.y, axis.x));
    }

    if (dot(center, center) > 0.01) guideAngle = atan(center.y, center.x);
    // Extend the footprint only along the moving strand. Across it the falloff stays 3.2.
    float extra = 0.1 * moving;
    // The doubled angle projects each offset onto the strand without a sign ambiguity.
    // Confidence falls where several strands cross or point towards the camera.
    vec3 sum = vec3(0.0);
    float total = 0.0;
    for (int y = -2; y <= 2; ++y) {
        for (int x = -2; x <= 2; ++x) {
            vec2 v = vec2(x, y);
            float square = dot(v, v);
            float bias = dot(axis, vec2(v.x * v.x - v.y * v.y, 2.0 * v.x * v.y));
            float weight = exp(-(1.85 - extra) * square + (1.35 + extra) * bias);
            sum += weight * rooted(p + ivec2(x, y), last);
            total += weight;
        }
    }
    sum /= total;
    float amount = mix(STILL, MOVING, min(speed / FAST, 1.0)) * confidence;
    return mix(c, sum * sum, amount);
}
#endif
