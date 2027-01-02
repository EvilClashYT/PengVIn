// The low five bits of the surface alpha byte identify the material.
bool hair(ivec2 p) {
    const uint HAIR = 6u;
    return (uint(round(texelFetch(surface, p, 0).w * 255.0)) & 31u) == HAIR;
}
