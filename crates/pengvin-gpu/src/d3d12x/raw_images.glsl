#extension GL_EXT_buffer_reference2 : require
#extension GL_EXT_shader_explicit_arithmetic_types_int64 : require
#extension GL_EXT_spirv_intrinsics : require

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Table { uvec4 data[]; };
#define View spirv_type(id = 23, uint, 8)
spirv_instruction(id = 80) View viewOf(uint a, uint b, uint c, uint d, uint e, uint f, uint g, uint h);
spirv_instruction(set = "RADV.raw_desc", id = 4) uvec4 fetchUint(uint flags, View image, ivec4 pixel, int sampleIndex);
spirv_instruction(set = "RADV.raw_desc", id = 5) void store(uint flags, View image, ivec4 pixel, int sampleIndex, vec4 data);
spirv_instruction(set = "RADV.raw_desc", id = 7) uint word(uint flags, uvec4 desc, uint vo, uint so, uint index, uint binding);
spirv_instruction(set = "RADV.raw_desc", id = 7) uvec2 pair(uint flags, uvec4 desc, uint vo, uint so, uint index, uint binding);

View tableImage(uint base, uint offset) {
    Table table = Table(uint64_t(base & ~3u) + offset);
    uvec4 a = table.data[0], b = table.data[1];
    return viewOf(a.x, a.y, a.z, a.w, b.x, b.y, b.z, b.w);
}
