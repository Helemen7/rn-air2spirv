// SPDX-License-Identifier: LGPL-3.0-or-later
// C interface of metal2vulkan-runtime (the Metal API on Vulkan) for the RedNavi plug-in: resources, compute, rendering, blits, events and reflection.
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
uint64_t rn_rt_device_vram(const rn_rt_device *);            // the largest device-local heap's size, 0 if not known
int rn_rt_supports_restart_index(const rn_rt_device *);
int rn_rt_supports_sample_count(const rn_rt_device *, uint32_t count);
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
typedef struct rn_rt_function {       // a function of a descriptor; name null: none. specialized: made with constant values (none among them too)
    const rn_rt_library *library;
    const char *name;
    const rn_rt_constant *constants;
    uint32_t nconstants, specialized;
    const char *specialized_name;       // or null
    const struct rn_rt_function *linked;   // the stage's MTLLinkedFunctions: nfunctions of `functions`, then nprivate private and nbinary binary ones
    uint32_t nfunctions, nprivate, nbinary;
} rn_rt_function;
typedef struct {
    uint32_t max_total_threads_per_threadgroup;      // 0: the device's
    uint32_t multiple_of_execution_width;
} rn_rt_compute_options;
typedef struct { const rn_rt_library *library; } rn_rt_dynamic_library;   // a preloaded dynamic library
rn_rt_compute_pipeline *rn_rt_compute_pipeline_new(rn_rt_device *, const rn_rt_function *, const rn_rt_compute_options *);
rn_rt_compute_pipeline *rn_rt_compute_pipeline_new_preloaded(rn_rt_device *, const rn_rt_function *, const rn_rt_compute_options *, const rn_rt_dynamic_library *, uint32_t ndynamic);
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
uint32_t rn_rt_command_buffer_status(const rn_rt_command_buffer *);  // MTLCommandBufferStatus's values; error also for work the driver dropped after a hang
int rn_rt_command_buffer_error(const rn_rt_command_buffer *);        // 0: it did not fail; else the reason is in rn_rt_error(). 2: the GPU hung and the driver dropped its work
void rn_rt_command_buffer_times(const rn_rt_command_buffer *, uint64_t *kernel_start, uint64_t *kernel_end, uint64_t *gpu_start, uint64_t *gpu_end);
typedef void (*rn_rt_handler)(void *context);                        // called once, on a thread of the runtime
int rn_rt_command_buffer_on_scheduled(rn_rt_command_buffer *, rn_rt_handler, void *context);
// Called once the driver has the work, which can be after the command buffer is scheduled: what another process submits from then on runs after it. Also called, before the completion's, for
// one that ends without having been submitted, and at once where this returns 0. It runs on the thread that submits for every queue: no call of the runtime's that waits.
int rn_rt_command_buffer_on_submitted(rn_rt_command_buffer *, rn_rt_handler, void *context);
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

// ---- render pipeline and depth-stencil states. Enums are Metal's, by value.
typedef struct {       // MTLRenderPipelineColorAttachmentDescriptor; pixel_format 0: none
    uint32_t pixel_format, blending, source_rgb, destination_rgb, rgb_operation, source_alpha, destination_alpha, alpha_operation, write_mask;
} rn_rt_color;
typedef struct { uint32_t index, format, offset, buffer_index; } rn_rt_vertex_attribute;
typedef struct { uint32_t index, stride, step_function, step_rate; } rn_rt_vertex_layout;     // stride UINT32_MAX: given at each bind
typedef struct {       // MTLRenderPipelineDescriptor's private properties, which OpenGL on Metal sets; set 0: Metal's defaults, the rest unread
    uint32_t set, open_gl, alpha_test, alpha_function, logic_operation_enabled, logic_operation, point_smooth;
    float sample_coverage;
    uint64_t sample_mask;
} rn_rt_private_state;
typedef struct {       // MTLRenderPipelineDescriptor, and MTLMeshRenderPipelineDescriptor where `mesh` has a name (vertex is not read then)
    rn_rt_function vertex, fragment, object, mesh;
    const rn_rt_vertex_attribute *attributes;
    uint32_t nattributes;
    const rn_rt_vertex_layout *layouts;
    uint32_t nlayouts;
    rn_rt_color color[8];
    uint32_t depth_format, stencil_format, sample_count, alpha_to_coverage, alpha_to_one, rasterization, topology, max_amplification;
    uint32_t tess_max_factor, tess_partition, tess_factor_format, tess_step_function, tess_winding, tess_index_type, tess_factor_scale;
    uint32_t payload_length, max_object_threads, max_mesh_threads, max_mesh_groups;      // 0: Metal's default
    rn_rt_private_state private_state;
} rn_rt_render_desc;
typedef struct rn_rt_render_pipeline rn_rt_render_pipeline;
rn_rt_render_pipeline *rn_rt_render_pipeline_new(rn_rt_device *, const rn_rt_render_desc *);
rn_rt_render_pipeline *rn_rt_render_pipeline_new_preloaded(rn_rt_device *, const rn_rt_render_desc *,
                                                            const rn_rt_dynamic_library *preloaded, uint32_t npreloaded,
                                                            const rn_rt_dynamic_library *vertex_preloaded, uint32_t nvertex_preloaded,
                                                            const rn_rt_dynamic_library *fragment_preloaded, uint32_t nfragment_preloaded);
void rn_rt_render_pipeline_free(rn_rt_render_pipeline *);
typedef struct { uint32_t compare, stencil_fail, depth_fail, pass, read_mask, write_mask; } rn_rt_stencil;
typedef struct { uint32_t depth_compare, depth_write; rn_rt_stencil front, back; } rn_rt_depth_stencil_desc;
typedef struct rn_rt_depth_stencil rn_rt_depth_stencil;
rn_rt_depth_stencil *rn_rt_depth_stencil_new(rn_rt_device *, const rn_rt_depth_stencil_desc *);
void rn_rt_depth_stencil_free(rn_rt_depth_stencil *);

// ---- reflection, as JSON: {"vertex": [binding...], "fragment": ..., "object": ..., "mesh": ...} or {"kernel": [...]}; null on failure. A binding has name, binding (MTLBindingType),
// access, index, used, argument; a buffer's alignment, size, type (MTLDataType), struct (members: name, offset, type, index, struct, array, pointer, texture); a texture's textureType,
// type, depth, length; threadgroup memory's alignment, size.
char *rn_rt_render_reflection(const rn_rt_render_desc *);
char *rn_rt_compute_reflection(const rn_rt_library *, const char *name, const rn_rt_constant *, uint32_t nconstants);
// One function with its linked functions: {"kernel": [...]} for a kernel, {"function": [...]} for any other; null also for a metallib's function without reflection data.
char *rn_rt_function_reflection(const rn_rt_function *);
// The air.stitching_info node of the library's function i ([[stitchable]] functions have one), as nested JSON arrays: a node is an array, then strings, integers and null (also for an
// operand that is none of these, such as a function). Null when the function has none or its AIR is not readable.
char *rn_rt_function_stitching(const rn_rt_library *, uint32_t i);
void rn_rt_string_free(char *);

// ---- argument buffers, as JSON: {"length", "alignment", "members": [{"id", "count", "span", "offset", "stride", "size", "type", "layout"}]}; null on failure, freed by
// rn_rt_string_free. type: 0 buffer (its address), 1 texture, 2 sampler, 3 constant bytes, 4 another object's gpuResourceID, 5 a struct of arguments; span: the argument
// indices one element takes; layout: of a struct's element, or of the argument buffer a buffer points to.
typedef struct { uint32_t data_type, index, array_length, constant_block_alignment; } rn_rt_argument;      // MTLArgumentDescriptor's fields that place an argument
char *rn_rt_argument_layout(const rn_rt_library *, const char *name, const rn_rt_constant *, uint32_t nconstants, uint32_t buffer_index);
char *rn_rt_argument_layout_descriptors(const rn_rt_argument *, uint32_t n);

// ---- visible function tables. A handle is a linked function of the pipeline (null: it does not link that one); a table's entries are handles.
typedef struct rn_rt_handle rn_rt_handle;
typedef struct rn_rt_table rn_rt_table;
rn_rt_handle *rn_rt_compute_function_handle(const rn_rt_compute_pipeline *, const rn_rt_function *);
rn_rt_handle *rn_rt_render_function_handle(const rn_rt_render_pipeline *, const rn_rt_function *, uint32_t stage);
void rn_rt_handle_free(rn_rt_handle *);
rn_rt_table *rn_rt_compute_table_new(const rn_rt_compute_pipeline *, uint64_t count);
rn_rt_table *rn_rt_render_table_new(const rn_rt_render_pipeline *, uint64_t count);
void rn_rt_table_free(rn_rt_table *);
int rn_rt_table_set(rn_rt_table *, const rn_rt_handle *const *, uint32_t first, uint32_t n);      // a null handle: a null entry
uint64_t rn_rt_table_gpu_resource_id(const rn_rt_table *);
int rn_rt_compute_set_table(rn_rt_compute_encoder *, const rn_rt_table *, uint32_t index);        // null: unbinds

// ---- the render encoder
typedef struct {       // an attachment of MTLRenderPassDescriptor; texture null: none. clear: the color, or the depth or stencil value in [0]
    const rn_rt_texture *texture, *resolve;
    uint32_t level, slice, depth_plane, resolve_level, resolve_slice, resolve_depth_plane, load_action, store_action, resolve_filter;
    double clear[4];
} rn_rt_attachment;
typedef struct {
    rn_rt_attachment color[8], depth, stencil;
    uint32_t width, height, sample_count, array_length;      // renderTargetWidth and the like, 0: the attachments'
    const rn_rt_buffer *visibility;
    uint32_t visibility_type;
    const float (*sample_positions)[2];
    uint32_t nsample_positions;
    uint32_t open_gl;       // MTLRenderPassDescriptor's private openGLModeEnabled: z is clipped to [-w, w]
} rn_rt_pass;
typedef struct rn_rt_render_encoder rn_rt_render_encoder;
rn_rt_render_encoder *rn_rt_render_begin(rn_rt_command_buffer *, const rn_rt_pass *);
// A child of a parallel render encoder records its calls, and rn_rt_render_replay makes them on the parent's encoder and frees the child: 0 where one of them was refused.
// A recorded call answers 1. The encoder's state goes on from one child to the next: the caller resets it.
rn_rt_render_encoder *rn_rt_render_recorder(void);
int rn_rt_render_replay(rn_rt_render_encoder *parent, rn_rt_render_encoder *child);
void rn_rt_render_end(rn_rt_render_encoder *);       // ends and frees it
enum { RN_RT_VERTEX = 0, RN_RT_FRAGMENT = 1, RN_RT_OBJECT = 2, RN_RT_MESH = 3 };
int rn_rt_render_set_alpha_test_reference(rn_rt_render_encoder *e, float value);
int rn_rt_render_set_provoking_vertex(rn_rt_render_encoder *e, uint32_t last);
// Where a strip restarts. lists: lists restart too, as in an OpenGL pass.
enum { RN_RT_RESTART_NEVER = 0, RN_RT_RESTART_ALL_ONES = 1, RN_RT_RESTART_INDEX = 2 };
int rn_rt_render_set_restart(rn_rt_render_encoder *e, uint32_t mode, uint32_t index, uint32_t lists);
int rn_rt_render_set_pipeline(rn_rt_render_encoder *e, const rn_rt_render_pipeline *p);
// stage: RN_RT_VERTEX to RN_RT_MESH
int rn_rt_render_set_buffer(rn_rt_render_encoder *e, uint32_t stage, const rn_rt_buffer *b, uint64_t offset, uint32_t index);
int rn_rt_render_set_buffer_offset(rn_rt_render_encoder *e, uint32_t stage, uint64_t offset, uint32_t index);
int rn_rt_render_set_bytes(rn_rt_render_encoder *e, uint32_t stage, const void *p, size_t length, uint32_t index);
int rn_rt_render_set_vertex_buffer_stride(rn_rt_render_encoder *e, const rn_rt_buffer *b, uint64_t offset, uint64_t stride, uint32_t index);
int rn_rt_render_set_vertex_buffer_offset_stride(rn_rt_render_encoder *e, uint64_t offset, uint64_t stride, uint32_t index);
int rn_rt_render_set_vertex_bytes_stride(rn_rt_render_encoder *e, const void *p, size_t length, uint64_t stride, uint32_t index);
int rn_rt_render_set_table(rn_rt_render_encoder *e, uint32_t stage, const rn_rt_table *t, uint32_t index);
int rn_rt_render_set_texture(rn_rt_render_encoder *e, uint32_t stage, const rn_rt_texture *t, uint32_t index);
int rn_rt_render_set_sampler(rn_rt_render_encoder *e, uint32_t stage, const rn_rt_sampler *s, uint32_t index);
int rn_rt_render_set_sampler_lod(rn_rt_render_encoder *e, uint32_t stage, const rn_rt_sampler *s, float min, float max, uint32_t index);
int rn_rt_render_set_object_threadgroup_memory(rn_rt_render_encoder *e, uint32_t length, uint32_t index);
int rn_rt_render_set_viewports(rn_rt_render_encoder *e, const double (*v)[6], uint32_t count);
int rn_rt_render_set_scissors(rn_rt_render_encoder *e, const uint64_t (*v)[4], uint32_t count);
int rn_rt_render_set_cull_mode(rn_rt_render_encoder *e, uint32_t mode);
int rn_rt_render_set_winding(rn_rt_render_encoder *e, uint32_t winding);
int rn_rt_render_set_fill_mode(rn_rt_render_encoder *e, uint32_t mode);
int rn_rt_render_set_depth_clip(rn_rt_render_encoder *e, uint32_t mode);
int rn_rt_render_set_depth_stencil(rn_rt_render_encoder *e, const rn_rt_depth_stencil *s);
int rn_rt_render_set_depth_bias(rn_rt_render_encoder *e, float bias, float slope, float clamp);
int rn_rt_render_set_stencil_reference(rn_rt_render_encoder *e, uint32_t front, uint32_t back);
int rn_rt_render_set_blend_color(rn_rt_render_encoder *e, float red, float green, float blue, float alpha);
int rn_rt_render_set_line_width(rn_rt_render_encoder *e, float width);
int rn_rt_render_set_visibility(rn_rt_render_encoder *e, uint32_t mode, uint64_t offset);
// attachment: 0 to 7 a color one, 8 depth, 9 stencil
int rn_rt_render_set_store_action(rn_rt_render_encoder *e, uint32_t attachment, uint32_t action);
int rn_rt_render_draw(rn_rt_render_encoder *e, uint32_t primitive, uint32_t start, uint32_t count, uint32_t instances, uint32_t base_instance);
int rn_rt_render_draw_indirect(rn_rt_render_encoder *e, uint32_t primitive, const rn_rt_buffer *args, uint64_t offset);
int rn_rt_render_draw_indexed(rn_rt_render_encoder *e, uint32_t primitive, uint32_t count, uint32_t index_type, const rn_rt_buffer *indices, uint64_t offset, uint32_t instances, int32_t base_vertex, uint32_t base_instance);
int rn_rt_render_draw_indexed_indirect(rn_rt_render_encoder *e, uint32_t primitive, uint32_t index_type, const rn_rt_buffer *indices, uint64_t offset, const rn_rt_buffer *args, uint64_t args_offset);
int rn_rt_render_draw_mesh_threadgroups(rn_rt_render_encoder *e, const uint32_t *groups, const uint32_t *object, const uint32_t *mesh);
int rn_rt_render_draw_mesh_threads(rn_rt_render_encoder *e, const uint32_t *grid, const uint32_t *object, const uint32_t *mesh);
int rn_rt_render_draw_mesh_indirect(rn_rt_render_encoder *e, const rn_rt_buffer *args, uint64_t offset, const uint32_t *object, const uint32_t *mesh);
int rn_rt_render_set_tess_factor_buffer(rn_rt_render_encoder *e, const rn_rt_buffer *b, uint64_t offset, uint64_t instance_stride);
int rn_rt_render_set_tess_factor_scale(rn_rt_render_encoder *e, float scale);
// indices: the control points' index buffer (drawIndexedPatches), or null; patches: the patch index buffer, or null
int rn_rt_render_draw_patches(rn_rt_render_encoder *e, uint32_t control_points, uint32_t start, uint32_t count, const rn_rt_buffer *patches, uint64_t patches_offset, const rn_rt_buffer *indices, uint64_t indices_offset, uint32_t instances, uint32_t base_instance);
int rn_rt_render_draw_patches_indirect(rn_rt_render_encoder *e, uint32_t control_points, const rn_rt_buffer *patches, uint64_t patches_offset, const rn_rt_buffer *indices, uint64_t indices_offset, const rn_rt_buffer *args, uint64_t args_offset);
int rn_rt_render_use_buffer(rn_rt_render_encoder *e, const rn_rt_buffer *b, uint32_t bits);
int rn_rt_render_use_texture(rn_rt_render_encoder *e, const rn_rt_texture *t, uint32_t bits);
int rn_rt_render_use_heap(rn_rt_render_encoder *e, const rn_rt_heap *h);
int rn_rt_render_update_fence(rn_rt_render_encoder *e, const rn_rt_fence *f);
int rn_rt_render_wait_fence(rn_rt_render_encoder *e, const rn_rt_fence *f);
int rn_rt_render_barrier(rn_rt_render_encoder *e);
int rn_rt_default_sample_positions(rn_rt_device *d, uint32_t count, float (*out)[2]);
int rn_rt_programmable_sample_positions(const rn_rt_device *d);
#ifdef __cplusplus
}
#endif
