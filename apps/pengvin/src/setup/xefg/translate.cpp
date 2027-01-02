#include "dxil_spirv_c.h"
#include <cstddef>
#include <cstdint>

namespace {
struct Program {
    uint32_t space, index;
    uint32_t *bindings;
    uint32_t capacity, count;
};

enum Kind : uint32_t { Read, Write, Constants, Sampler };
enum Type : uint32_t { StorageBuffer, UniformBuffer, SampledImage, StorageImage, SamplerState };

dxil_spv_bool bind(void *data, Kind kind, const dxil_spv_d3d_binding &from, dxil_spv_vulkan_binding &to) {
    auto &program = *static_cast<Program *>(data);
    if (from.register_space != 0 || from.register_index >= 64 || from.range_size != 1 || program.count == program.capacity) return DXIL_SPV_FALSE;
    uint32_t type;
    switch (from.kind) {
    case DXIL_SPV_RESOURCE_KIND_RAW_BUFFER:
    case DXIL_SPV_RESOURCE_KIND_STRUCTURED_BUFFER:
        to.descriptor_type = DXIL_SPV_VULKAN_DESCRIPTOR_TYPE_SSBO;
        type = StorageBuffer;
        break;
    case DXIL_SPV_RESOURCE_KIND_CONSTANT_BUFFER: type = UniformBuffer; break;
    case DXIL_SPV_RESOURCE_KIND_SAMPLER: type = SamplerState; break;
    case DXIL_SPV_RESOURCE_KIND_TEXTURE_2D:
    case DXIL_SPV_RESOURCE_KIND_TEXTURE_2D_ARRAY: type = kind == Write ? StorageImage : SampledImage; break;
    default: return DXIL_SPV_FALSE;
    }
    to.set = 0;
    to.binding = kind * 64 + from.register_index;
    program.bindings[program.count++] = to.binding | type << 16;
    return DXIL_SPV_TRUE;
}

struct Converter {
    dxil_spv_parsed_blob blob{};
    dxil_spv_converter handle{};
    Converter() { dxil_spv_begin_thread_allocator_context(); }
    ~Converter() {
        if (handle) dxil_spv_converter_free(handle);
        if (blob) dxil_spv_parsed_blob_free(blob);
        dxil_spv_end_thread_allocator_context();
    }
    template <class T> bool option(T value) {
        return dxil_spv_converter_add_option(handle, &value.base) == DXIL_SPV_SUCCESS;
    }
};
}

// Turns one DXIL program into SPIR-V whose bindings are range type * 64 + register, as the XeFG archive has them. The
// constants at `space` and `index`, `words` of them, become push constants. 0 when it cannot.
extern "C" int pengvin_translate(const void *code, size_t size, uint32_t space, uint32_t index, uint32_t words,
                                 uint32_t *bindings, uint32_t *count, void *out,
                                 void (*done)(void *, const uint32_t *, size_t)) {
    Program program{words ? space : ~0u, index, bindings, *count, 0};
    Converter converter;
    if (dxil_spv_parse_dxil_blob(code, size, &converter.blob) != DXIL_SPV_SUCCESS ||
        dxil_spv_create_converter(converter.blob, &converter.handle) != DXIL_SPV_SUCCESS)
        return 0;
    auto handle = converter.handle;
    dxil_spv_converter_set_srv_remapper(
        handle,
        [](void *data, const dxil_spv_d3d_binding *from, dxil_spv_srv_vulkan_binding *to) {
            *to = {};
            to->offset_binding.set = 15;
            return bind(data, Read, *from, to->buffer_binding);
        },
        &program);
    dxil_spv_converter_set_uav_remapper(
        handle,
        [](void *data, const dxil_spv_uav_d3d_binding *from, dxil_spv_uav_vulkan_binding *to) {
            *to = {};
            to->offset_binding.set = 15;
            return from->has_counter ? DXIL_SPV_FALSE : bind(data, Write, from->d3d_binding, to->buffer_binding);
        },
        &program);
    dxil_spv_converter_set_cbv_remapper(
        handle,
        [](void *data, const dxil_spv_d3d_binding *from, dxil_spv_cbv_vulkan_binding *to) {
            *to = {};
            auto &program = *static_cast<Program *>(data);
            if (from->register_space == program.space && from->register_index == program.index) {
                to->push_constant = DXIL_SPV_TRUE;
                return DXIL_SPV_TRUE;
            }
            return bind(data, Constants, *from, to->vulkan.uniform_binding);
        },
        &program);
    dxil_spv_converter_set_sampler_remapper(
        handle,
        [](void *data, const dxil_spv_d3d_binding *from, dxil_spv_vulkan_binding *to) {
            *to = {};
            return bind(data, Sampler, *from, *to);
        },
        &program);
    dxil_spv_converter_set_root_constant_word_count(handle, words);
    dxil_spv_compiled_spirv result{};
    if (!converter.option(dxil_spv_option_ssbo_alignment{{DXIL_SPV_OPTION_SSBO_ALIGNMENT}, 1}) ||
        !converter.option(dxil_spv_option_scalar_block_layout{{DXIL_SPV_OPTION_SCALAR_BLOCK_LAYOUT}, true, true}) ||
        !converter.option(dxil_spv_option_denorm_preserve_support{{DXIL_SPV_OPTION_DENORM_PRESERVE_SUPPORT}, true, true}) ||
        // Every card this runs on has the instruction. Without it each product is spelled out in 16 steps.
        !converter.option(dxil_spv_option_shader_i8_dot{{DXIL_SPV_OPTION_SHADER_I8_DOT}, true}) ||
        dxil_spv_converter_run(handle) != DXIL_SPV_SUCCESS ||
        dxil_spv_converter_get_compiled_spirv(handle, &result) != DXIL_SPV_SUCCESS)
        return 0;
    *count = program.count;
    done(out, static_cast<const uint32_t *>(result.data), result.size / 4);
    return 1;
}
