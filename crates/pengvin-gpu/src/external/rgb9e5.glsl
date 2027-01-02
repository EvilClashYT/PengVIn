uint pack_rgb9e5(vec3 c) {
    const float max_value = 65408.0;
    // clamp of a NaN is undefined, and may give the brightest value.
    c = mix(c, vec3(0.0), isnan(c));
    c = clamp(c, vec3(0.0), vec3(max_value));
    float most = max(c.r, max(c.g, c.b));
    if (most == 0.0) {
        return 0u;
    }
    int e = clamp(int(floor(log2(most))) + 16, 0, 31);
    float scale = exp2(float(e) - 24.0);
    if (floor(most / scale + 0.5) >= 512.0) {
        e = min(e + 1, 31);
        scale = exp2(float(e) - 24.0);
    }
    uint r = uint(clamp(floor(c.r / scale + 0.5), 0.0, 511.0));
    uint g = uint(clamp(floor(c.g / scale + 0.5), 0.0, 511.0));
    uint b = uint(clamp(floor(c.b / scale + 0.5), 0.0, 511.0));
    return r | (g << 9) | (b << 18) | (uint(e) << 27);
}
