#pragma once
#include <stdint.h>
#include <stddef.h>

typedef struct rn_m2v_device rn_m2v_device;
typedef struct rn_m2v_buffer rn_m2v_buffer;
typedef struct rn_m2v_library rn_m2v_library;
typedef struct rn_m2v_compute rn_m2v_compute;
typedef struct rn_m2v_render rn_m2v_render;
typedef struct rn_m2v_texture rn_m2v_texture;
typedef struct rn_m2v_sampler rn_m2v_sampler;
typedef struct rn_m2v_depth_stencil rn_m2v_depth_stencil;
typedef struct rn_m2v_queue rn_m2v_queue;
typedef struct rn_m2v_command rn_m2v_command;
typedef struct rn_m2v_fence rn_m2v_fence;

typedef struct { uint32_t format, offset, buffer_index; } rn_m2v_vertex_attr;
typedef struct { uint32_t buffer_index, stride, step_function, step_rate; } rn_m2v_vertex_layout;
typedef struct {
    uint32_t pixel_format, blending, src_rgb, dst_rgb, rgb_op, src_alpha, dst_alpha, alpha_op, write_mask;
} rn_m2v_color_attachment;
typedef struct { uint32_t index, ty, nbytes; uint8_t bytes[32]; char name[64]; } rn_m2v_constant;
typedef struct {
    uint32_t failure_op, depth_failure_op, pass_op, compare, read_mask, write_mask;
} rn_m2v_stencil_desc;
typedef struct {
    uint32_t depth_compare, depth_write;
    rn_m2v_stencil_desc front, back;
} rn_m2v_depth_stencil_desc;
typedef struct {
    uint32_t texture_type, pixel_format, width, height, depth, mipmap_level_count, sample_count, array_length, usage;
    uint8_t swizzle_r, swizzle_g, swizzle_b, swizzle_a;
    uint32_t swizzle_set;
    uint32_t storage_mode;
} rn_m2v_texture_desc;
typedef struct {
    uint32_t min_filter, mag_filter, mip_filter;
    uint32_t s_address, t_address, r_address;
    uint32_t border_color, normalized, lod_average, max_anisotropy, compare_function;
    float lod_min_clamp, lod_max_clamp;
} rn_m2v_sampler_desc;
typedef struct {
    rn_m2v_texture *texture;
    uint32_t level, slice, depth_plane, load_action, store_action;
    double clear_r, clear_g, clear_b, clear_a;
    rn_m2v_texture *resolve_texture;
    uint32_t resolve_level, resolve_slice, resolve_depth_plane;
} rn_m2v_render_color_pass;
typedef struct {
    rn_m2v_texture *texture;
    uint32_t level, slice, load_action, store_action;
    double clear_depth;
    rn_m2v_texture *resolve_texture;
    uint32_t resolve_level, resolve_slice, resolve_depth_plane, resolve_filter;
} rn_m2v_render_depth_pass;
typedef struct {
    rn_m2v_texture *texture;
    uint32_t level, slice, load_action, store_action, clear_stencil;
    rn_m2v_texture *resolve_texture;
    uint32_t resolve_level, resolve_slice, resolve_depth_plane, resolve_filter;
} rn_m2v_render_stencil_pass;
typedef struct {
    uint32_t render_target_width, render_target_height, render_target_array_length, default_raster_sample_count;
    rn_m2v_buffer *visibility_result_buffer;
} rn_m2v_render_pass_info;

// Use live handles. Serialize encoding/commit on each command; keep the device
// alive through child destruction. Owned imports consume ctx on success AND
// failure; release may run off-thread. Non-owned imports require the caller to
// keep pages mapped through runtime teardown. Never mix handles across dylibs.
extern int rn_m2v_probe_floor(const char *, const char *, char *, size_t);
extern int rn_m2v_wait_idle(rn_m2v_device *);
extern void rn_m2v_compositor_mirrors(rn_m2v_device *);
extern int rn_m2v_open(const char *, const char *, const char *, rn_m2v_device **, char *, size_t);
extern void rn_m2v_close(rn_m2v_device *);
// Private, linear render targets. No display access or IOSurface publication.
// Release both handles. A rejected in-place bind never creates a substitute image.
typedef struct {
    uint64_t submissions, implicit_bytes, over_copies, over_bytes;
    uint64_t managed_bytes, synchronizations, blit_barriers;
} rn_m2v_target_stats;
extern int rn_m2v_target_counters(rn_m2v_device *, rn_m2v_target_stats *);
extern int rn_m2v_target_new(rn_m2v_device *, uint32_t width, uint32_t height, uint64_t pitch,
                             rn_m2v_buffer **, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_buffer_new(rn_m2v_device *, uint64_t, rn_m2v_buffer **, char *, size_t);
extern int rn_m2v_buffer_from_host(rn_m2v_device *, void *, uint64_t, rn_m2v_buffer **, char *, size_t);
extern void *rn_m2v_buffer_contents(rn_m2v_buffer *);
extern void rn_m2v_buffer_release(rn_m2v_buffer *);
extern int rn_m2v_library_new(const uint8_t *, size_t, rn_m2v_library **, char *, size_t);
extern int rn_m2v_function_type(rn_m2v_library *, const char *);
extern int rn_m2v_library_is_dynamic(const rn_m2v_library *);
extern int rn_m2v_library_has_visible(const rn_m2v_library *);
// Borrowed UTF-8 bytes; copy before releasing the library.
extern const uint8_t *rn_m2v_library_install_name(const rn_m2v_library *, size_t *);
extern uint32_t rn_m2v_library_function_count(rn_m2v_library *);
extern int rn_m2v_library_function_name(rn_m2v_library *, uint32_t, char *, size_t);
extern void rn_m2v_library_release(rn_m2v_library *);
extern int rn_m2v_compute_pipeline(rn_m2v_device *, rn_m2v_library *, const char *, rn_m2v_compute **, char *, size_t);
extern void rn_m2v_compute_release(rn_m2v_compute *);
extern int rn_m2v_render_pipeline(rn_m2v_device *, rn_m2v_library *, const char *, const char *, rn_m2v_render **, char *, size_t);
extern int rn_m2v_render_pipeline_ex(rn_m2v_device *, rn_m2v_library *, const char *, rn_m2v_library *, const char *,
                                    const rn_m2v_color_attachment *, const rn_m2v_vertex_attr *, uint32_t,
                                    const rn_m2v_vertex_layout *, uint32_t, const rn_m2v_constant *, uint32_t,
                                    const rn_m2v_constant *, uint32_t, rn_m2v_render **, char *, size_t);
extern uint64_t rn_m2v_render_code_bytes(const rn_m2v_render *);
extern int rn_m2v_render_finish(const rn_m2v_render *);
extern void rn_m2v_render_release(rn_m2v_render *);
extern int rn_m2v_texture_new(rn_m2v_device *, uint32_t, uint32_t, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_new_fmt(rn_m2v_device *, uint32_t, uint32_t, uint32_t, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_from_host(rn_m2v_device *, void *, uint64_t, uint32_t, uint32_t, uint64_t, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_from_host_fmt(rn_m2v_device *, void *, uint64_t, uint32_t, uint32_t, uint64_t, uint32_t, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_get_bytes(rn_m2v_texture *, void *, uint64_t, uint64_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern void rn_m2v_texture_release(rn_m2v_texture *);
extern int rn_m2v_sampler_new(rn_m2v_device *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, rn_m2v_sampler **, char *, size_t);
extern void rn_m2v_sampler_release(rn_m2v_sampler *);
extern int rn_m2v_queue_new(rn_m2v_device *, rn_m2v_queue **, char *, size_t);
extern void rn_m2v_queue_release(rn_m2v_queue *);
extern int rn_m2v_command_new(rn_m2v_queue *, rn_m2v_command **, char *, size_t);
extern int rn_m2v_compute_begin(rn_m2v_command *, char *, size_t);
extern int rn_m2v_compute_set_pipeline(rn_m2v_command *, rn_m2v_compute *, char *, size_t);
extern int rn_m2v_compute_set_buffer(rn_m2v_command *, rn_m2v_buffer *, uint32_t, char *, size_t);
extern int rn_m2v_compute_dispatch(rn_m2v_command *, uint32_t, char *, size_t);
extern void rn_m2v_compute_end(rn_m2v_command *);
extern int rn_m2v_render_begin(rn_m2v_command *, rn_m2v_texture *, char *, size_t);
extern int rn_m2v_render_begin_ex(rn_m2v_command *, rn_m2v_texture *, uint32_t, uint32_t, double, double, double, double, char *, size_t);
extern int rn_m2v_render_set_pipeline(rn_m2v_command *, rn_m2v_render *, char *, size_t);
extern int rn_m2v_render_set_vertex_buffer(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_fragment_buffer(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_vertex_bytes(rn_m2v_command *, const void *, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_fragment_bytes(rn_m2v_command *, const void *, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_vertex_texture(rn_m2v_command *, rn_m2v_texture *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_fragment_texture(rn_m2v_command *, rn_m2v_texture *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_fragment_sampler(rn_m2v_command *, rn_m2v_sampler *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_viewport(rn_m2v_command *, double, double, double, double, double, double, char *, size_t);
extern int rn_m2v_render_set_scissor(rn_m2v_command *, uint64_t, uint64_t, uint64_t, uint64_t, char *, size_t);
extern int rn_m2v_render_draw(rn_m2v_command *, char *, size_t);
extern int rn_m2v_render_draw_ex(rn_m2v_command *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_render_draw_indexed(rn_m2v_command *, uint32_t, uint32_t, uint32_t, rn_m2v_buffer *, uint64_t, uint32_t, int32_t, uint32_t, char *, size_t);
extern void rn_m2v_render_end(rn_m2v_command *);
extern int rn_m2v_blit_begin(rn_m2v_command *, char *, size_t);
extern int rn_m2v_blit_copy_texture(rn_m2v_command *, rn_m2v_texture *, rn_m2v_texture *, char *, size_t);
extern int rn_m2v_blit_copy_texture_region(rn_m2v_command *, rn_m2v_texture *, uint32_t, uint32_t, rn_m2v_texture *, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern void rn_m2v_blit_end(rn_m2v_command *);
extern int rn_m2v_command_commit(rn_m2v_command *, char *, size_t);
extern int rn_m2v_command_plan_snapshot(rn_m2v_command *, const rn_m2v_buffer *, const rn_m2v_texture *);
extern int rn_m2v_command_export_target(rn_m2v_command *, const rn_m2v_buffer *, const rn_m2v_texture *);
extern int rn_m2v_command_keep_local(rn_m2v_command *, const rn_m2v_texture *);
// Logical synchronization requests for an already completed command.
typedef struct {
    uint64_t mirrored, export_bytes, region_bytes, local, chained;
} rn_m2v_output_usage;
extern int rn_m2v_command_surface_usage(const rn_m2v_command *, rn_m2v_output_usage *);
extern int rn_m2v_command_commit_async(rn_m2v_command *, char *, size_t);
extern int rn_m2v_command_wait_scheduled(const rn_m2v_command *, char *, size_t);
extern int rn_m2v_command_wait(rn_m2v_command *, char *, size_t);
extern uint32_t rn_m2v_command_status(rn_m2v_command *);
extern void rn_m2v_command_release(rn_m2v_command *);

typedef void (*rn_release)(void *);
extern int rn_m2v_buffer_from_host_owned(rn_m2v_device *, void *, uint64_t, void *, rn_release, rn_m2v_buffer **, char *, size_t);
extern int rn_m2v_texture_from_host_fmt_owned(rn_m2v_device *, void *, uint64_t, uint32_t, uint32_t, uint64_t, uint32_t, void *, rn_release, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_replace(rn_m2v_texture *, const void *, uint64_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_pipeline_ex(rn_m2v_device *, rn_m2v_library *, const char *, const rn_m2v_constant *, uint32_t, rn_m2v_compute **, char *, size_t);
extern int rn_m2v_compute_set_buffer_ex(rn_m2v_command *, rn_m2v_buffer *, uint32_t, uint64_t, char *, size_t);
extern int rn_m2v_compute_set_bytes(rn_m2v_command *, const void *, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_texture(rn_m2v_command *, rn_m2v_texture *, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_sampler(rn_m2v_command *, rn_m2v_sampler *, uint32_t, char *, size_t);
extern int rn_m2v_compute_dispatch_ex(rn_m2v_command *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_vertex_sampler(rn_m2v_command *, rn_m2v_sampler *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_offset(rn_m2v_command *, uint32_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_cull_mode(rn_m2v_command *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_front_facing_winding(rn_m2v_command *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_triangle_fill_mode(rn_m2v_command *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_blend(rn_m2v_command *, float, float, float, float, char *, size_t);
extern int rn_probe_admitted(void);
extern int rn_device_admitted(unsigned port);
extern int rn_m2v_texture_read(rn_m2v_texture *, void *, uint64_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_texture_with_usage(rn_m2v_device *, uint32_t, uint32_t, uint32_t, uint32_t, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_import(rn_m2v_device *, void *, uint64_t, uint32_t, uint32_t, uint64_t, uint32_t, uint32_t, void *, rn_release, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_queue_with_limit(rn_m2v_device *, uint32_t, rn_m2v_queue **, char *, size_t);
extern int rn_m2v_compute_dispatch_threads(rn_m2v_command *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern uint32_t rn_m2v_threadgroup_memory(const rn_m2v_device *);
extern uint32_t rn_m2v_unified_memory(const rn_m2v_device *);
extern uint32_t rn_m2v_compute_max_threads(const rn_m2v_compute *);
extern uint32_t rn_m2v_compute_width(const rn_m2v_compute *);

typedef struct rn_m2v_event rn_m2v_event;
extern rn_m2v_event *rn_m2v_event_new(const rn_m2v_device *, uint32_t);
extern void rn_m2v_event_release(rn_m2v_event *);
extern int rn_m2v_command_event(const rn_m2v_command *, const rn_m2v_event *, uint64_t, uint32_t, char *, size_t);
extern uint64_t rn_m2v_event_value(const rn_m2v_event *);
extern void rn_m2v_event_signal(const rn_m2v_event *, uint64_t);
extern int rn_m2v_event_wait(const rn_m2v_event *, uint64_t, uint64_t);
extern int rn_m2v_event_notify(const rn_m2v_event *, uint64_t, void *, void (*)(void *, uint64_t), rn_release);

extern int rn_m2v_depth_stencil_new(rn_m2v_device *, const rn_m2v_depth_stencil_desc *, rn_m2v_depth_stencil **, char *, size_t);
extern void rn_m2v_depth_stencil_release(rn_m2v_depth_stencil *);
extern int rn_m2v_texture_new_desc(rn_m2v_device *, const rn_m2v_texture_desc *, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_new_view(rn_m2v_device *, rn_m2v_texture *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_buffer_new_texture(rn_m2v_device *, rn_m2v_buffer *, const rn_m2v_texture_desc *, uint64_t, uint64_t, uint32_t, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_import_desc(rn_m2v_device *, void *, uint64_t, const rn_m2v_texture_desc *, uint64_t, uint64_t, void *, rn_release, rn_m2v_texture **, char *, size_t);
extern int rn_m2v_texture_replace_ex(rn_m2v_texture *, const uint8_t *, uint64_t, uint64_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_texture_get_bytes_ex(rn_m2v_texture *, uint8_t *, uint64_t, uint64_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern void rn_m2v_buffer_did_modify_range(rn_m2v_buffer *, uint64_t, uint64_t);
extern int rn_m2v_render_pipeline_full(rn_m2v_device *, rn_m2v_library *, const char *, rn_m2v_library *, const char *,
                                       const rn_m2v_color_attachment *, uint32_t, uint32_t, uint32_t, uint32_t,
                                       uint32_t, uint32_t,
                                       const rn_m2v_vertex_attr *, uint32_t, const rn_m2v_vertex_layout *, uint32_t,
                                       const rn_m2v_constant *, uint32_t, const rn_m2v_constant *, uint32_t,
                                       rn_m2v_render **, char *, size_t);
extern int rn_m2v_render_begin_pass(rn_m2v_command *, const rn_m2v_render_color_pass *, uint32_t,
                                    const rn_m2v_render_depth_pass *, const rn_m2v_render_stencil_pass *, char *, size_t);
extern int rn_m2v_render_begin_pass_ex(rn_m2v_command *, const rn_m2v_render_color_pass *, uint32_t,
                                       const rn_m2v_render_depth_pass *, const rn_m2v_render_stencil_pass *,
                                       const rn_m2v_render_pass_info *, char *, size_t);
extern int rn_m2v_render_set_depth_stencil_state(rn_m2v_command *, rn_m2v_depth_stencil *, char *, size_t);
extern int rn_m2v_render_set_depth_clip_mode(rn_m2v_command *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_depth_bias(rn_m2v_command *, float, float, float, char *, size_t);
extern int rn_m2v_render_set_visibility_result_mode(rn_m2v_command *, uint32_t, uint64_t, char *, size_t);
extern int rn_m2v_render_memory_barrier(rn_m2v_command *, char *, size_t);
extern int rn_m2v_render_set_stencil_reference(rn_m2v_command *, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_viewports(rn_m2v_command *, const double *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_scissor_rects(rn_m2v_command *, const uint64_t *, uint32_t, char *, size_t);
extern int rn_m2v_compute_begin_ex(rn_m2v_command *, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_buffer_offset(rn_m2v_command *, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_threadgroup_memory(rn_m2v_command *, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_imageblock_size(rn_m2v_command *, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_memory_barrier(rn_m2v_command *, char *, size_t);
extern int rn_m2v_blit_copy_texture_ex(rn_m2v_command *, rn_m2v_texture *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t,
                                       uint32_t, uint32_t, uint32_t, rn_m2v_texture *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_blit_copy_buffer_to_texture(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint64_t, uint64_t,
                                              uint32_t, uint32_t, uint32_t, rn_m2v_texture *, uint32_t, uint32_t,
                                              uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_blit_copy_texture_to_buffer(rn_m2v_command *, rn_m2v_texture *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t,
                                              uint32_t, uint32_t, uint32_t, rn_m2v_buffer *, uint64_t, uint64_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_blit_copy_buffer_to_buffer(rn_m2v_command *, rn_m2v_buffer *, uint64_t, rn_m2v_buffer *, uint64_t, uint64_t, char *, size_t);
extern int rn_m2v_blit_generate_mipmaps(rn_m2v_command *, rn_m2v_texture *, char *, size_t);
extern int rn_m2v_blit_synchronize_buffer(rn_m2v_command *, rn_m2v_buffer *, char *, size_t);
extern int rn_m2v_blit_synchronize_texture(rn_m2v_command *, rn_m2v_texture *, char *, size_t);
extern int rn_m2v_blit_fill_buffer(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint64_t, uint8_t, char *, size_t);
extern int rn_m2v_command_desktop_stats(const rn_m2v_device *, const rn_m2v_command *, char *, size_t);
extern double rn_m2v_command_gpu_start_time(const rn_m2v_command *);
extern double rn_m2v_command_gpu_end_time(const rn_m2v_command *);
extern double rn_m2v_command_kernel_start_time(const rn_m2v_command *);
extern double rn_m2v_command_kernel_end_time(const rn_m2v_command *);
extern uint64_t rn_m2v_buffer_gpu_address(const rn_m2v_buffer *);
extern uint64_t rn_m2v_texture_gpu_resource_id(const rn_m2v_texture *);
extern uint64_t rn_m2v_sampler_gpu_resource_id(const rn_m2v_sampler *);
extern int rn_m2v_compute_set_buffer_stride(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_buffer_offset_stride(rn_m2v_command *, uint64_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_bytes_stride(rn_m2v_command *, const void *, uint64_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_sampler_lod(rn_m2v_command *, rn_m2v_sampler *, float, float, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_stage_in_region(rn_m2v_command *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_compute_set_stage_in_region_indirect(rn_m2v_command *, rn_m2v_buffer *, uint64_t, char *, size_t);
extern int rn_m2v_compute_dispatch_indirect(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint32_t, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_vertex_buffer_stride(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_vertex_buffer_offset_stride(rn_m2v_command *, uint64_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_vertex_bytes_stride(rn_m2v_command *, const void *, uint64_t, uint64_t, uint32_t, char *, size_t);
extern uint64_t rn_m2v_device_min_linear_align(const rn_m2v_device *, uint32_t);
extern uint64_t rn_m2v_device_linear_row(const rn_m2v_device *, uint32_t, uint32_t);
extern uint64_t rn_m2v_device_min_texbuf_align(const rn_m2v_device *, uint32_t);
extern uint32_t rn_m2v_device_read_write_tier(const rn_m2v_device *);
extern int rn_m2v_texture_new_view_swizzle(rn_m2v_device *, rn_m2v_texture *, uint32_t, uint32_t, uint32_t, uint32_t,
                                           uint32_t, uint32_t, uint8_t, uint8_t, uint8_t, uint8_t,
                                           rn_m2v_texture **, char *, size_t);
extern int rn_m2v_sampler_new_desc(rn_m2v_device *, const rn_m2v_sampler_desc *, rn_m2v_sampler **, char *, size_t);
extern rn_m2v_fence *rn_m2v_fence_new(const rn_m2v_device *);
extern void rn_m2v_fence_release(rn_m2v_fence *);
extern int rn_m2v_compute_update_fence(rn_m2v_command *, const rn_m2v_fence *, char *, size_t);
extern int rn_m2v_compute_wait_fence(rn_m2v_command *, const rn_m2v_fence *, char *, size_t);
extern int rn_m2v_render_update_fence(rn_m2v_command *, const rn_m2v_fence *, char *, size_t);
extern int rn_m2v_render_wait_fence(rn_m2v_command *, const rn_m2v_fence *, char *, size_t);
extern int rn_m2v_blit_update_fence(rn_m2v_command *, const rn_m2v_fence *, char *, size_t);
extern int rn_m2v_blit_wait_fence(rn_m2v_command *, const rn_m2v_fence *, char *, size_t);
extern int rn_m2v_render_set_color_store_action(rn_m2v_command *, uint32_t, uint32_t, char *, size_t);
extern int rn_m2v_render_set_depth_store_action(rn_m2v_command *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_stencil_store_action(rn_m2v_command *, uint32_t, char *, size_t);
extern int rn_m2v_render_set_vertex_sampler_lod(rn_m2v_command *, rn_m2v_sampler *, float, float, uint32_t, char *, size_t);
extern int rn_m2v_render_set_fragment_sampler_lod(rn_m2v_command *, rn_m2v_sampler *, float, float, uint32_t, char *, size_t);
extern int rn_m2v_render_draw_indirect(rn_m2v_command *, uint32_t, rn_m2v_buffer *, uint64_t, char *, size_t);
extern int rn_m2v_render_draw_indexed_indirect(rn_m2v_command *, uint32_t, uint32_t, rn_m2v_buffer *, uint64_t, rn_m2v_buffer *, uint64_t, char *, size_t);
extern int rn_m2v_render_set_line_width(rn_m2v_command *, float, char *, size_t);
typedef int (*rn_sole_owner)(void *);
extern int rn_m2v_buffer_new_with_storage(rn_m2v_device *, uint64_t, uint32_t, rn_m2v_buffer **, char *, size_t);
extern int rn_m2v_texture_import_surface(rn_m2v_device *, uint32_t, void *, uint64_t, const rn_m2v_texture_desc *, uint64_t, uint64_t, void *, rn_release, rn_sole_owner, rn_m2v_texture **, char *, size_t);
typedef uint32_t (*rn_read_seed)(void *);
extern int rn_m2v_texture_import_seeded_surface(rn_m2v_device *, uint32_t, void *, uint64_t, const rn_m2v_texture_desc *, uint64_t, uint64_t, void *, rn_release, rn_sole_owner, rn_read_seed, rn_m2v_texture **, char *, size_t);
typedef struct {
    uint64_t offsets[2], pitches[2];
    uint32_t width, height;
} rn_m2v_x420_layout;
extern int rn_m2v_texture_import_planes(rn_m2v_device *, uint32_t, void *, uint64_t, const rn_m2v_texture_desc *, uint64_t, uint64_t, const rn_m2v_x420_layout *, void *, rn_release, rn_sole_owner, rn_read_seed, rn_m2v_texture **, char *, size_t);
extern void rn_m2v_command_surface_published(const rn_m2v_command *, uint32_t, uint32_t, uint32_t);

// Extended entry points use explicit descriptors so old probe clients keep their ABI.
typedef struct {
    rn_m2v_library *library;
    const char *name, *alias;
    const rn_m2v_constant *values;
    uint32_t count, specialized, binary, kind;
} rn_m2v_fn;
// A callback consumes borrowed UTF-8 (or raw bitcode) synchronously.
typedef struct {
    uint32_t kind,depth,index,type,data,flags,access,count;
    uint64_t size,alignment;
} rn_m2v_meta;
enum { RN_PROPERTIES, RN_CONSTANTS, RN_BINDINGS, RN_BITCODE };
enum { RN_ROOT, RN_PATCH, RN_VERTEX_ATTR, RN_STAGE_ATTR, RN_CONSTANT, RN_ANNOTATION,
       RN_BINDING, RN_STRUCT, RN_MEMBER, RN_ARRAY, RN_POINTER, RN_TEXTURE_REF, RN_CODE };
typedef void (*rn_m2v_visit)(void *,const rn_m2v_meta *,const uint8_t *,size_t);
extern int rn_m2v_metadata(const rn_m2v_fn *,uint32_t,void *,rn_m2v_visit);
typedef struct { rn_m2v_visit callback; void *lanes[5]; } rn_m2v_reflect;
typedef struct { const rn_m2v_fn *items; uint32_t count; } rn_m2v_links;
typedef struct {
    rn_m2v_links links[2];
    uint32_t max_factor, partition, format, step, winding, control_type, scale, amplification;
    rn_m2v_reflect reflection;
} rn_m2v_graphics;
typedef struct {
    rn_m2v_links links;
    uint32_t indirect, max_threads, multiple, required[3], add_binary;
    rn_m2v_reflect reflection;
} rn_m2v_kernel;
typedef struct {
    rn_m2v_fn object, mesh, fragment;
    rn_m2v_links links[3];
    rn_m2v_color_attachment colors[8];
    uint32_t depth, stencil, samples, flags, max_object, max_mesh, max_groups, payload, amplification;
    uint32_t object_threads[3], mesh_threads[3];
    rn_m2v_reflect reflection;
} rn_m2v_mesh;
typedef struct {
    uint64_t bytes;
    uint32_t indirect, shared_bytes, image_sample, max_object, max_mesh, max_groups;
    uint32_t object_width, mesh_width, object_threads[3], mesh_threads[3], threads[3];
} rn_m2v_facts;
typedef struct { uint32_t arguments, functions, render_functions, positions, sampler_count; } rn_m2v_caps;
extern uint64_t rn_m2v_allocated_bytes(const rn_m2v_device *);
typedef struct {
    uint32_t texture_1d, texture_2d, texture_3d, cube, layers, texels;
    uint64_t constant_alignment;
    uint32_t fp16;
} rn_m2v_limits;
extern rn_m2v_limits rn_m2v_device_limits(const rn_m2v_device *);
extern rn_m2v_caps rn_m2v_device_caps(const rn_m2v_device *);
extern int rn_m2v_sample_positions(const rn_m2v_device *, uint64_t, float (*)[2]);
extern int rn_m2v_render_begin_samples(rn_m2v_command *, const rn_m2v_render_color_pass *, uint32_t,
                                      const rn_m2v_render_depth_pass *, const rn_m2v_render_stencil_pass *,
                                      const rn_m2v_render_pass_info *, const float (*)[2], uint32_t, char *, size_t);
extern int rn_m2v_device_samples(const rn_m2v_device *, uint64_t);
extern rn_m2v_facts rn_m2v_pipeline_facts(const rn_m2v_compute *, const rn_m2v_render *);
extern uint64_t rn_m2v_image_memory(const rn_m2v_compute *, const rn_m2v_render *, uint32_t, uint32_t, uint32_t);
extern int rn_m2v_compute_configured(rn_m2v_device *, rn_m2v_library *, const char *, const rn_m2v_constant *, uint32_t,
                                      const rn_m2v_kernel *, rn_m2v_compute **, char *, size_t);
extern int rn_m2v_render_configured(rn_m2v_device *, rn_m2v_library *, const char *, rn_m2v_library *, const char *,
                                    const rn_m2v_color_attachment *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t,
                                    const rn_m2v_vertex_attr *, uint32_t, const rn_m2v_vertex_layout *, uint32_t,
                                    const rn_m2v_constant *, uint32_t, const rn_m2v_constant *, uint32_t,
                                    const rn_m2v_graphics *, rn_m2v_render **, char *, size_t);
extern int rn_m2v_mesh_pipeline(rn_m2v_device *, const rn_m2v_mesh *, rn_m2v_render **, char *, size_t);
extern int rn_m2v_mesh_buffer(rn_m2v_command *, uint32_t, rn_m2v_buffer *, uint64_t, uint64_t, uint32_t, char *, size_t);
extern int rn_m2v_mesh_bytes(rn_m2v_command *, uint32_t, const void *, uint64_t, uint64_t, char *, size_t);
extern int rn_m2v_mesh_texture(rn_m2v_command *, uint32_t, rn_m2v_texture *, uint64_t, char *, size_t);
extern int rn_m2v_mesh_sampler(rn_m2v_command *, uint32_t, rn_m2v_sampler *, uint64_t, uint32_t, float, float, char *, size_t);
extern int rn_m2v_object_memory(rn_m2v_command *, uint64_t, uint64_t, char *, size_t);
typedef struct { uint64_t grid[3], object[3], mesh[3]; } rn_m2v_mesh_sizes;
extern int rn_m2v_mesh_draw(rn_m2v_command *, uint32_t, const rn_m2v_mesh_sizes *, rn_m2v_buffer *, uint64_t, char *, size_t);
typedef struct {
    uint64_t points, start, count, instances, base;
    rn_m2v_buffer *patch, *control, *indirect;
    uint64_t patch_offset, control_offset, indirect_offset;
} rn_m2v_patches;
extern int rn_m2v_patch_draw(rn_m2v_command *, const rn_m2v_patches *, char *, size_t);
extern int rn_m2v_tess_buffer(rn_m2v_command *, rn_m2v_buffer *, uint64_t, uint64_t, char *, size_t);
extern int rn_m2v_tess_scale(rn_m2v_command *, float, char *, size_t);

typedef struct rn_m2v_function_handle rn_m2v_function_handle;
typedef struct rn_m2v_table rn_m2v_table;
extern rn_m2v_function_handle *rn_m2v_linked_function(const rn_m2v_compute *, const rn_m2v_render *, uint32_t, const rn_m2v_fn *);
extern uint32_t rn_m2v_function_word(const rn_m2v_function_handle *);
extern void rn_m2v_function_free(rn_m2v_function_handle *);
extern rn_m2v_table *rn_m2v_table_new(const rn_m2v_compute *, const rn_m2v_render *, uint64_t);
extern void rn_m2v_table_free(rn_m2v_table *);
extern int rn_m2v_table_put(const rn_m2v_table *, const rn_m2v_function_handle *, uint64_t);
extern uint64_t rn_m2v_table_id(const rn_m2v_table *);
extern int rn_m2v_bind_table(rn_m2v_command *, uint32_t, const rn_m2v_table *, uint64_t, char *, size_t);
extern int rn_m2v_add_compute(const rn_m2v_device *, const rn_m2v_compute *, const rn_m2v_links *, rn_m2v_compute **, char *, size_t);
extern int rn_m2v_add_render(const rn_m2v_device *, const rn_m2v_render *, const rn_m2v_links *, rn_m2v_render **, char *, size_t);
typedef struct rn_m2v_layout rn_m2v_layout;
typedef struct { uint32_t type, index, count, alignment; } rn_m2v_arg;
enum { RN_ARG_CONSTANT, RN_ARG_BUFFER, RN_ARG_TEXTURE, RN_ARG_SAMPLER, RN_ARG_INDIRECT, RN_ARG_TABLE };
extern rn_m2v_layout *rn_m2v_layout_desc(const rn_m2v_arg *, size_t);
extern rn_m2v_layout *rn_m2v_layout_function(const rn_m2v_fn *, uint64_t);
extern rn_m2v_layout *rn_m2v_layout_child(const rn_m2v_layout *, uint64_t);
extern void rn_m2v_layout_free(rn_m2v_layout *);
extern uint64_t rn_m2v_layout_length(const rn_m2v_layout *);
extern uint64_t rn_m2v_layout_alignment(const rn_m2v_layout *);
extern uint64_t rn_m2v_layout_offset(const rn_m2v_layout *, uint64_t, uint32_t);

typedef struct rn_m2v_icb rn_m2v_icb;
typedef struct {
    uint64_t types,count,vertex,fragment,kernel,memory;
    uint32_t pipeline,buffers,stride;
} rn_m2v_icb_desc;
extern rn_m2v_icb *rn_m2v_icb_new(const rn_m2v_device *, const rn_m2v_icb_desc *, char *, size_t);
extern void rn_m2v_icb_free(rn_m2v_icb *);
extern uint64_t rn_m2v_icb_id(const rn_m2v_icb *);
extern uint64_t rn_m2v_icb_size(const rn_m2v_icb *);
extern int rn_m2v_icb_reset(const rn_m2v_icb *, uint64_t, uint64_t, char *, size_t);
enum { RN_ICB_RESET, RN_ICB_BARRIER, RN_ICB_CLEAR_BARRIER, RN_ICB_PIPELINE, RN_ICB_BUFFER, RN_ICB_BUFFER_STRIDE,
       RN_ICB_FRAGMENT, RN_ICB_DRAW, RN_ICB_INDEXED, RN_ICB_MEMORY, RN_ICB_IMAGE, RN_ICB_REGION, RN_ICB_GROUPS,
       RN_ICB_THREADS, RN_ICB_PATCHES, RN_ICB_INDEXED_PATCHES, RN_ICB_CHECK };
typedef struct {
    uint32_t op;
    uint64_t args[6];
    int64_t base_vertex;
    rn_m2v_buffer *buffer;
    rn_m2v_compute *compute;
    rn_m2v_render *render;
    const rn_m2v_patches *patches;
} rn_m2v_icb_record;
extern int rn_m2v_icb_encode(const rn_m2v_icb *, uint32_t, uint64_t, const rn_m2v_icb_record *, char *, size_t);
enum { RN_ICB_EXECUTE, RN_ICB_EXECUTE_RANGE, RN_ICB_BLIT_RESET, RN_ICB_BLIT_OPTIMIZE, RN_ICB_BLIT_COPY };
extern int rn_m2v_icb_commands(rn_m2v_command *, uint32_t, const rn_m2v_icb *, uint64_t, uint64_t, const rn_m2v_icb *, const rn_m2v_buffer *, uint64_t, char *, size_t);
extern int rn_m2v_use_resource(rn_m2v_command *, const rn_m2v_buffer *, const rn_m2v_texture *, const rn_m2v_icb *, uint32_t, char *, size_t);

typedef struct rn_m2v_heap rn_m2v_heap;
typedef struct { uint64_t size, align; } rn_m2v_fit;
extern rn_m2v_fit rn_m2v_heap_fit(const rn_m2v_device *, uint64_t, uint64_t, const rn_m2v_texture_desc *);
extern rn_m2v_heap *rn_m2v_heap_new(const rn_m2v_device *, uint64_t, uint32_t);
extern void rn_m2v_heap_free(rn_m2v_heap *);
extern rn_m2v_buffer *rn_m2v_heap_buffer(const rn_m2v_device *, const rn_m2v_heap *, uint64_t, uint64_t);
extern rn_m2v_texture *rn_m2v_heap_texture(const rn_m2v_device *, const rn_m2v_heap *, uint64_t, const rn_m2v_texture_desc *);
extern int rn_m2v_use_heap(rn_m2v_command *, const rn_m2v_heap *, char *, size_t);
