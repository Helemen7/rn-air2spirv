// SPDX-License-Identifier: LGPL-3.0-or-later
// C interface of metal2vulkan-runtime (the Metal API on Vulkan) for the RedNavi plug-in: resources, compute, blits and events; no render encoder yet.
// A call that can fail returns 0 (or null) on failure and leaves its reason in rn_rt_error(), per thread. Every object is freed once by its
// own _free call, in any order: what the GPU still uses stays alive below. Any thread may call; one encoder belongs to one thread at a time.
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
#define RN_RT_ABI 1

typedef struct rn_rt_device rn_rt_device;
typedef struct rn_rt_buffer rn_rt_buffer;
typedef struct rn_rt_library rn_rt_library;
typedef struct rn_rt_compute_pipeline rn_rt_compute_pipeline;
typedef struct rn_rt_queue rn_rt_queue;
typedef struct rn_rt_command_buffer rn_rt_command_buffer;
typedef struct rn_rt_compute_encoder rn_rt_compute_encoder;
typedef struct rn_rt_blit_encoder rn_rt_blit_encoder;
typedef struct rn_rt_event rn_rt_event;
typedef struct rn_rt_texture rn_rt_texture;
typedef struct rn_rt_sampler rn_rt_sampler;
typedef struct rn_rt_heap rn_rt_heap;
typedef struct rn_rt_fence rn_rt_fence;

uint32_t rn_rt_abi(void);
const char *rn_rt_error(void);        // this thread's last failure; valid until its next call

// loader: a Vulkan loader; driver: a Vulkan driver (vk_icdGetInstanceProcAddr); null for either: the system's own search.
// cache_dir: where lowered functions and the pipeline cache are kept, or null.
rn_rt_device *rn_rt_device_new(const char *loader, const char *driver, const char *cache_dir);
void rn_rt_device_free(rn_rt_device *);
const char *rn_rt_device_name(const rn_rt_device *);
const char *rn_rt_device_lost(const rn_rt_device *);      // null, or the reason in rn_rt_error's storage
void rn_rt_device_vulkan(const rn_rt_device *, void **instance, void **physical_device, void **device, uint32_t *queue_family);

enum { RN_RT_SHARED = 0, RN_RT_MANAGED = 1, RN_RT_PRIVATE = 2, RN_RT_MEMORYLESS = 3 };     // MTLStorageMode's values (memoryless: textures only)
// bytes: null for a zeroed buffer; not with RN_RT_PRIVATE.
rn_rt_buffer *rn_rt_buffer_new(rn_rt_device *, uint64_t length, uint32_t storage, const void *bytes);
// A shared buffer that is the caller's own pages: address and length at a multiple of the page size. They stay mapped until `release` is called, once, on any
// thread, after the buffer is freed and the GPU is done with it. On failure they are the caller's again and `release` is not called.
rn_rt_buffer *rn_rt_buffer_new_no_copy(rn_rt_device *, void *bytes, uint64_t length, void (*release)(void *context), void *context);
void rn_rt_buffer_free(rn_rt_buffer *);
void *rn_rt_buffer_contents(const rn_rt_buffer *);        // null for RN_RT_PRIVATE
uint64_t rn_rt_buffer_gpu_address(const rn_rt_buffer *);
int rn_rt_buffer_did_modify(rn_rt_buffer *, uint64_t start, uint64_t length);

// ---- textures. Every one shaders reach has an index of the library's own pool (1 to 65535), and with it a gpuResourceID; the pool gives the longest free index first.
typedef struct {       // MTLTextureDescriptor's fields, its enums by value; storage: RN_RT_*; swizzle: MTLTextureSwizzle of red, green, blue, alpha
    uint32_t texture_type, pixel_format, width, height, depth, mipmap_level_count, sample_count, array_length, usage, storage;
    uint8_t swizzle[4];
} rn_rt_texture_desc;
rn_rt_texture *rn_rt_texture_new(rn_rt_device *, const rn_rt_texture_desc *);
// newTextureWithDescriptor:offset:bytesPerRow: (a texture buffer too). The texture keeps the buffer's memory.
rn_rt_texture *rn_rt_texture_new_buffer(rn_rt_device *, const rn_rt_buffer *, const rn_rt_texture_desc *, uint64_t offset, uint64_t bytes_per_row);
// A view; swizzle: null for the texture's own.
rn_rt_texture *rn_rt_texture_new_view(const rn_rt_texture *, uint32_t pixel_format, uint32_t texture_type, uint32_t level, uint32_t levels, uint32_t slice, uint32_t slices,
                                      const uint8_t swizzle[4]);
void rn_rt_texture_free(rn_rt_texture *);
void rn_rt_texture_descriptor(const rn_rt_texture *, rn_rt_texture_desc *);
uint64_t rn_rt_texture_gpu_resource_id(const rn_rt_texture *);      // index 0 where no shader reaches it
int rn_rt_texture_size_and_align(rn_rt_device *, const rn_rt_texture_desc *, uint64_t *size, uint64_t *align);      // in a heap
int rn_rt_texture_replace_region(rn_rt_texture *, const uint32_t origin[3], const uint32_t size[3], uint32_t level, uint32_t slice, const void *bytes,
                                 uint64_t bytes_per_row, uint64_t bytes_per_image);
int rn_rt_texture_get_bytes(const rn_rt_texture *, void *bytes, uint64_t bytes_per_row, uint64_t bytes_per_image, const uint32_t origin[3], const uint32_t size[3],
                            uint32_t level, uint32_t slice);
int rn_rt_texture_did_modify(rn_rt_texture *);
uint64_t rn_rt_linear_texture_alignment(rn_rt_device *, uint32_t pixel_format);     // 0: refused
uint64_t rn_rt_texture_buffer_alignment(rn_rt_device *, uint32_t pixel_format);     // 0: refused

// ---- samplers
typedef struct {       // MTLSamplerDescriptor's fields, its enums by value
    uint32_t min_filter, mag_filter, mip_filter, s_address_mode, t_address_mode, r_address_mode, border_color, normalized_coordinates, lod_average, max_anisotropy,
             compare_function, reduction_mode;
    float lod_min_clamp, lod_max_clamp, lod_bias;
} rn_rt_sampler_desc;
rn_rt_sampler *rn_rt_sampler_new(rn_rt_device *, const rn_rt_sampler_desc *);
void rn_rt_sampler_free(rn_rt_sampler *);
uint64_t rn_rt_sampler_gpu_resource_id(const rn_rt_sampler *);

// ---- heaps. A resource keeps the heap's memory. storage: RN_RT_SHARED or RN_RT_PRIVATE; placement: resources are made at the caller's offsets, and may overlap.
rn_rt_heap *rn_rt_heap_new(rn_rt_device *, uint64_t size, uint32_t storage, int placement);
void rn_rt_heap_free(rn_rt_heap *);
uint64_t rn_rt_heap_used_size(const rn_rt_heap *);                                   // an automatic heap's live, not aliasable resources; 0 for a placement heap
uint64_t rn_rt_heap_max_available(const rn_rt_heap *, uint64_t alignment);
// offset: UINT64_MAX in an automatic heap. Such a buffer is freed by rn_rt_buffer_free.
rn_rt_buffer *rn_rt_heap_buffer_new(rn_rt_heap *, uint64_t length, uint64_t offset);
rn_rt_texture *rn_rt_heap_texture_new(rn_rt_heap *, const rn_rt_texture_desc *, uint64_t offset);
void rn_rt_buffer_size_and_align(rn_rt_device *, uint64_t length, uint64_t *size, uint64_t *align);
uint64_t rn_rt_buffer_heap_offset(const rn_rt_buffer *);
uint64_t rn_rt_texture_heap_offset(const rn_rt_texture *);
void rn_rt_buffer_make_aliasable(rn_rt_buffer *);
void rn_rt_texture_make_aliasable(rn_rt_texture *);

rn_rt_fence *rn_rt_fence_new(rn_rt_device *);
void rn_rt_fence_free(rn_rt_fence *);

rn_rt_library *rn_rt_library_new(const void *data, size_t bytes);    // a metallib or AIR bitcode
void rn_rt_library_free(rn_rt_library *);
uint32_t rn_rt_library_count(const rn_rt_library *);
size_t rn_rt_library_name(const rn_rt_library *, uint32_t i, char *buf, size_t len);      // returns the bytes needed, with the final 0

uint32_t rn_rt_library_type(const rn_rt_library *, uint32_t i);      // MTLFunctionType, 0 where the stage is not one
int rn_rt_library_hash(const rn_rt_library *, uint32_t i, uint8_t out[32]);                // of the function's AIR

typedef struct { int32_t index; const char *name; uint32_t data_type; const void *data; size_t size; } rn_rt_constant;   // index -1: by name; data_type: MTLDataType, 0: the function's
typedef struct {
    uint32_t max_total_threads_per_threadgroup;      // 0: the device's
    uint32_t multiple_of_execution_width;
} rn_rt_compute_options;
rn_rt_compute_pipeline *rn_rt_compute_pipeline_new(rn_rt_device *, const rn_rt_library *, const char *name, const rn_rt_constant *, uint32_t nconstants,
                                                   const rn_rt_compute_options *);
void rn_rt_compute_pipeline_free(rn_rt_compute_pipeline *);
void rn_rt_compute_pipeline_limits(const rn_rt_compute_pipeline *, uint32_t *max_threads, uint32_t *execution_width, uint32_t *static_threadgroup_memory);

rn_rt_queue *rn_rt_queue_new(rn_rt_device *, uint32_t max_command_buffers);
void rn_rt_queue_free(rn_rt_queue *);

rn_rt_command_buffer *rn_rt_command_buffer_new(rn_rt_queue *);       // waits while the queue is full, as Metal does
void rn_rt_command_buffer_free(rn_rt_command_buffer *);
int rn_rt_command_buffer_enqueue(rn_rt_command_buffer *);
int rn_rt_command_buffer_commit(rn_rt_command_buffer *);
int rn_rt_command_buffer_wait_scheduled(rn_rt_command_buffer *);
int rn_rt_command_buffer_wait_completed(rn_rt_command_buffer *);
uint32_t rn_rt_command_buffer_status(const rn_rt_command_buffer *);  // MTLCommandBufferStatus's values
int rn_rt_command_buffer_error(const rn_rt_command_buffer *);        // 1: it failed, the reason in rn_rt_error()
void rn_rt_command_buffer_times(const rn_rt_command_buffer *, uint64_t *kernel_start, uint64_t *kernel_end, uint64_t *gpu_start, uint64_t *gpu_end);
typedef void (*rn_rt_handler)(void *context);                        // called once, on a thread of the runtime
int rn_rt_command_buffer_on_scheduled(rn_rt_command_buffer *, rn_rt_handler, void *context);
int rn_rt_command_buffer_on_completed(rn_rt_command_buffer *, rn_rt_handler, void *context);
int rn_rt_command_buffer_signal(rn_rt_command_buffer *, const rn_rt_event *, uint64_t value);
int rn_rt_command_buffer_wait_event(rn_rt_command_buffer *, const rn_rt_event *, uint64_t value);

rn_rt_event *rn_rt_event_new(rn_rt_device *);        // MTLSharedEvent
void rn_rt_event_free(rn_rt_event *);
uint64_t rn_rt_event_value(const rn_rt_event *);
void rn_rt_event_set(rn_rt_event *, uint64_t value);
int rn_rt_event_notify(rn_rt_event *, uint64_t value, void (*f)(void *context, uint64_t value), void *context);     // called once, when the value is reached
int rn_rt_event_wait(rn_rt_event *, uint64_t value, uint64_t timeout_ms);       // 1: reached, 0: timed out, -1: failed

rn_rt_compute_encoder *rn_rt_compute_begin(rn_rt_command_buffer *, int concurrent);
int rn_rt_compute_set_pipeline(rn_rt_compute_encoder *, const rn_rt_compute_pipeline *);
int rn_rt_compute_set_buffer(rn_rt_compute_encoder *, const rn_rt_buffer *, uint64_t offset, uint32_t index);      // null buffer: unbinds
int rn_rt_compute_set_buffer_offset(rn_rt_compute_encoder *, uint64_t offset, uint32_t index);
int rn_rt_compute_set_bytes(rn_rt_compute_encoder *, const void *bytes, size_t length, uint32_t index);
int rn_rt_compute_set_threadgroup_memory(rn_rt_compute_encoder *, uint32_t length, uint32_t index);
int rn_rt_compute_use_buffer(rn_rt_compute_encoder *, const rn_rt_buffer *, uint32_t usage);                       // MTLResourceUsage
void rn_rt_compute_barrier(rn_rt_compute_encoder *);
int rn_rt_compute_dispatch_threadgroups(rn_rt_compute_encoder *, const uint32_t groups[3], const uint32_t threads[3]);
int rn_rt_compute_dispatch_threads(rn_rt_compute_encoder *, const uint32_t grid[3], const uint32_t threads[3]);
int rn_rt_compute_dispatch_indirect(rn_rt_compute_encoder *, const rn_rt_buffer *, uint64_t offset, const uint32_t threads[3]);
int rn_rt_compute_set_texture(rn_rt_compute_encoder *, const rn_rt_texture *, uint32_t index);      // null: unbinds
int rn_rt_compute_set_sampler(rn_rt_compute_encoder *, const rn_rt_sampler *, uint32_t index);
int rn_rt_compute_set_sampler_lod(rn_rt_compute_encoder *, const rn_rt_sampler *, float lod_min_clamp, float lod_max_clamp, uint32_t index);
int rn_rt_compute_use_texture(rn_rt_compute_encoder *, const rn_rt_texture *, uint32_t usage);
int rn_rt_compute_use_heap(rn_rt_compute_encoder *, const rn_rt_heap *);
int rn_rt_compute_update_fence(rn_rt_compute_encoder *, const rn_rt_fence *);
int rn_rt_compute_wait_fence(rn_rt_compute_encoder *, const rn_rt_fence *);
void rn_rt_compute_end(rn_rt_compute_encoder *);     // ends and frees it

rn_rt_blit_encoder *rn_rt_blit_begin(rn_rt_command_buffer *);
int rn_rt_blit_copy_buffer(rn_rt_blit_encoder *, const rn_rt_buffer *from, uint64_t from_offset, const rn_rt_buffer *to, uint64_t to_offset, uint64_t size);
int rn_rt_blit_fill_buffer(rn_rt_blit_encoder *, const rn_rt_buffer *, uint64_t start, uint64_t length, uint8_t value);
int rn_rt_blit_synchronize_buffer(rn_rt_blit_encoder *, const rn_rt_buffer *);
typedef struct { uint32_t slice, level, origin[3]; } rn_rt_texture_place;
typedef struct { uint64_t offset, bytes_per_row, bytes_per_image; } rn_rt_buffer_layout;
int rn_rt_blit_copy_texture(rn_rt_blit_encoder *, const rn_rt_texture *from, const rn_rt_texture_place *, const uint32_t size[3], const rn_rt_texture *to,
                            const rn_rt_texture_place *);
int rn_rt_blit_copy_texture_levels(rn_rt_blit_encoder *, const rn_rt_texture *from, uint32_t slice, uint32_t level, const rn_rt_texture *to, uint32_t to_slice,
                                   uint32_t to_level, uint32_t slices, uint32_t levels);
int rn_rt_blit_copy_texture_whole(rn_rt_blit_encoder *, const rn_rt_texture *from, const rn_rt_texture *to);
int rn_rt_blit_copy_buffer_to_texture(rn_rt_blit_encoder *, const rn_rt_buffer *from, const rn_rt_buffer_layout *, const uint32_t size[3], const rn_rt_texture *to,
                                      const rn_rt_texture_place *, uint32_t blit_option);
int rn_rt_blit_copy_texture_to_buffer(rn_rt_blit_encoder *, const rn_rt_texture *from, const rn_rt_texture_place *, const uint32_t size[3], const rn_rt_buffer *to,
                                      const rn_rt_buffer_layout *, uint32_t blit_option);
int rn_rt_blit_generate_mipmaps(rn_rt_blit_encoder *, const rn_rt_texture *);
int rn_rt_blit_synchronize_texture(rn_rt_blit_encoder *, const rn_rt_texture *);
int rn_rt_blit_synchronize_texture_level(rn_rt_blit_encoder *, const rn_rt_texture *, uint32_t slice, uint32_t level);
int rn_rt_blit_optimize_contents(rn_rt_blit_encoder *, const rn_rt_texture *, int for_cpu);
int rn_rt_blit_optimize_contents_level(rn_rt_blit_encoder *, const rn_rt_texture *, int for_cpu, uint32_t slice, uint32_t level);
int rn_rt_blit_update_fence(rn_rt_blit_encoder *, const rn_rt_fence *);
int rn_rt_blit_wait_fence(rn_rt_blit_encoder *, const rn_rt_fence *);
void rn_rt_blit_end(rn_rt_blit_encoder *);           // ends and frees it
#ifdef __cplusplus
}
#endif
