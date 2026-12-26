// SPDX-License-Identifier: LGPL-3.0-or-later
// C interface of librn_m2v.dylib, ABI 2: compute kernels through upstream metal2vulkan.
//
// It is not the interface of librn_air2spirv.dylib (RedNaviMTL/rn_air.h, ABI 1) and shares no symbol with it: a plug-in written for
// ABI 1 that is given this library finds no rn_air_translate and fails with that message; it can never bind a module wrongly.
//
// The binding contract (upstream docs/API.md and docs/RESOURCE-ID.md):
//   - a buffer is either a storage or uniform descriptor in set 0 (rn_m2v_binding) or a device address in push constants;
//   - textures and samplers are elements of the arrays of set 1, the same layout for every module, named by 64-bit resource IDs
//     (index | word << 32) that go in push constants;
//   - the push block is made by rn_m2v_kernel_push, so the caller does not know the encodings.
#pragma once
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

#define RN_M2V_ABI 2
#define RN_M2V_MAX_BINDINGS 64
#define RN_M2V_PUSH_BYTES 256

uint32_t rn_m2v_abi(void);   // check this first: it must answer RN_M2V_ABI

typedef struct rn_m2v_device rn_m2v_device;
typedef struct rn_m2v_kernel rn_m2v_kernel;

// Every function that returns int answers 0 on success, else non-zero with a one-line reason in err.

// Reads the physical device. get_instance_proc_addr, instance and physical_device are the Vulkan handles; instance_api_version is the
// apiVersion the instance was made with (at least 1.2). The caller must enable what rn_m2v_device_enables lists.
int rn_m2v_device_from_vulkan(void *get_instance_proc_addr, void *instance, void *physical_device, uint32_t instance_api_version, rn_m2v_device **out, char *err, size_t errlen);
// "feature NAME" and "extension NAME" lines, at most len - 1 bytes of them; returns the bytes the whole list needs.
size_t rn_m2v_device_enables(const rn_m2v_device *device, char *buf, size_t len);
void rn_m2v_device_free(rn_m2v_device *device);

// A function constant: index, or negative to name it; size bytes at data in Metal's layout. 
typedef struct { int32_t index; const char *name; uint32_t size; const void *data; uint32_t data_type; } rn_m2v_const;   // data_type: MTLDataType, 0 to take the container's (a metallib states it, bare bitcode does not)

// air: a metallib, or one function's AIR bitcode.
int rn_m2v_compile_kernel(const rn_m2v_device *device, const void *air, size_t bytes, const char *entry, const rn_m2v_const *consts, uint32_t nconsts, rn_m2v_kernel **out, char *err, size_t errlen);
void rn_m2v_kernel_free(rn_m2v_kernel *kernel);

typedef struct {
    uint32_t set, binding, descriptor_type, count;   // descriptor_type: VkDescriptorType
    uint32_t metal_index;                            // [[buffer(n)]] of a set-0 binding; 0 for a set-1 array
    uint32_t heap;                                   // 1: one of upstream's set-1 arrays (the caller's heap), not a per-slot descriptor
    uint32_t binding_flags;                          // VkDescriptorBindingFlags
} rn_m2v_binding;

typedef struct {
    uint32_t binding_count;
    rn_m2v_binding bindings[RN_M2V_MAX_BINDINGS];
    uint32_t push_bytes;                             // size of the push range at offset 0, 0 when there is none
    uint32_t required_subgroup_size;                 // 0: none
    uint32_t require_full_subgroups;                 // 1: VK_PIPELINE_SHADER_STAGE_CREATE_REQUIRE_FULL_SUBGROUPS_BIT
    uint32_t threadgroup_multiple;                   // the threadgroup's thread count must be a multiple of this (1: any)
    uint32_t uses_zero_memory;                       // 1: rn_m2v_args.zero_address is needed
    uint32_t buffers_read, buffers_written;          // bit n: [[buffer(n)]]
    uint32_t robust_storage_buffers;                 // 1: make the pipeline with VkPipelineRobustnessCreateInfo, storageBuffers ROBUST_BUFFER_ACCESS_2 (the
                                                     //    pipelineRobustness feature), and end each set-0 descriptor at the last byte of its Metal buffer
} rn_m2v_info;
int rn_m2v_kernel_info(const rn_m2v_kernel *kernel, rn_m2v_info *info);

typedef struct { uint32_t index, bytes; } rn_m2v_tg_length;   // setThreadgroupMemoryLength:atIndex:

// The SPIR-V (entry point "main") specialised for one region's threadgroup size (an edge region of dispatchThreads has its own, smaller,
// size; rn_m2v_args.threadgroup stays the nominal one): make the module and pipeline from it with no
// VkSpecializationInfo. multi_region 1 is for an edge region of dispatchThreads whose size is not the Metal threadgroup size.
// Release with rn_m2v_free.
int rn_m2v_kernel_module(const rn_m2v_kernel *kernel, const uint32_t threadgroup[3], int multi_region, const rn_m2v_tg_length *tgs, uint32_t ntgs, uint32_t **spirv, size_t *spirv_bytes, char *err, size_t errlen);
void rn_m2v_free(uint32_t *spirv, size_t bytes);

typedef struct { uint32_t index; uint64_t address, offset, length; } rn_m2v_buffer;   // address: of the buffer's start
typedef struct { uint32_t index; uint64_t id; } rn_m2v_resource;                     // id: gpuResourceID, 0 for nil

typedef struct {
    const rn_m2v_buffer *buffers;  uint32_t nbuffers;
    const rn_m2v_resource *textures; uint32_t ntextures;
    const rn_m2v_resource *samplers; uint32_t nsamplers;
    uint64_t zero_address;            // 64 zero bytes (16-byte aligned) and, past them, upstream's fence word: see PushField::ZeroAddress
    uint32_t uniform_alignment;       // max(16, minUniformBufferOffsetAlignment): a set-0 uniform descriptor starts at the bind offset rounded down to it;
                                      //   a storage descriptor starts at the first byte of the buffer, whatever the bind offset (an access may lie before it)
    uint32_t region_base[3];          // first threadgroup of this region
    uint32_t threadgroup[3];          // Metal's nominal threadgroup size
    uint32_t grid[3];                 // threads_per_grid; all 0 for an indirect dispatch
} rn_m2v_args;

// Fills push[0 .. info.push_bytes).
int rn_m2v_kernel_push(const rn_m2v_kernel *kernel, const rn_m2v_args *args, uint8_t *push, size_t len, char *err, size_t errlen);

#ifdef __cplusplus
}
#endif
