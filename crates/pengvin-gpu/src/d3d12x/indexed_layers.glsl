// More images and stores for a program over indexed_images.glsl.
layout(set = 0, binding = 4) uniform texture3D volumes[];
layout(set = 0, binding = 7) uniform texture2DArray layers[];

#define volume(slot, offset) volumes[sampledSlot(slot, offset, 32767u)]
#define layered(slot, offset) layers[sampledSlot(slot, offset, 32767u)]

void storePlane(uint slot, uint offset, ivec2 at, vec4 value) {
    uvec2 h = storedSlot(slot, offset);
    if (h.x == 0u) return;
    if (h.y == 1u) imageStore(storedPlanesU[h.x], at, floatBitsToUint(value));
    else imageStore(storedPlanes[h.x], at, value);
}
