// A lane owns up to two mapped Shared buffers. Read directly into the next
// free span, then blit via rn-m2v's existing command ABI. Never map a Private
// destination and never recycle a span until its own submission retires.
#pragma once
#include "io_scratch.h"
#include <string.h>

enum { RN_IO_SLOTS = 2, RN_IO_BATCH = 64 };

typedef struct {
    rn_m2v_buffer *buffer;
    rn_io_loan loan;
    rn_m2v_command *command;
    size_t used;
    unsigned copies;
    bool submitted;
} rn_io_slot;

typedef struct {
    rn_m2v_device *device;
    rn_m2v_queue *queue;
    rn_io_pool *pool;
    const rn_io_request *requests;
    size_t request_count;
    rn_io_slot slots[RN_IO_SLOTS];
    unsigned next, count, max_copies;
    size_t allocated;
    char error[512];
} rn_io_upload;

static inline void rn_io_upload_init(rn_io_upload *u, rn_m2v_device *device, size_t limit) {
    // Respect a small maxCommandsInFlight even with two command buffers.
    unsigned slots = limit == 1 ? 1 : RN_IO_SLOTS;
    unsigned batch = limit && limit < RN_IO_BATCH * slots ? (unsigned)(limit / slots) : RN_IO_BATCH;
    *u = (rn_io_upload){.device=device, .count=slots, .max_copies=batch};
}

static inline int rn_io_retire(rn_io_upload *u, rn_io_slot *s, rn_io_stats *stats) {
    if (!s->command) return 0;
    int rc = 0;
    if (s->submitted) {
        stats->waits++;
        char detail[512] = {0};
        if (rn_m2v_command_wait(s->command, detail, sizeof(detail))) {
            if (!u->error[0]) memcpy(u->error, detail, sizeof(detail));
            rc = EIO;
        }
    } else {
        rn_m2v_blit_end(s->command); // Discard a failed or cancelled encoding.
    }
    rn_m2v_command_release(s->command);
    s->command = NULL;
    s->used = s->copies = 0;
    s->submitted = false;
    return rc;
}

static inline int rn_io_submit(rn_io_upload *u, rn_io_stats *stats) {
    rn_io_slot *s = &u->slots[u->next];
    if (!s->command || s->submitted) return 0;
    // One publication per batch, including application-supplied scratch.
    rn_m2v_buffer_did_modify_range(s->buffer, 0, s->used);
    rn_m2v_blit_end(s->command);
    if (rn_m2v_command_commit_async(s->command, u->error, sizeof(u->error))) {
        rn_m2v_command_release(s->command);
        s->command = NULL;
        s->used = s->copies = 0;
        return EIO;
    }
    stats->submits++;
    s->submitted = true;
    u->next = (u->next + 1) % u->count;
    return 0;
}

static inline int rn_io_drain(rn_io_upload *u, rn_io_stats *stats, int rc) {
    if (!rc) rc = rn_io_submit(u, stats);
    for (unsigned i = 0; i < u->count; ++i) {
        int done = rn_io_retire(u, &u->slots[(u->next + i) % u->count], stats);
        if (!rc || (rc == ECANCELED && done)) rc = done;
    }
    return rc;
}

static inline void rn_io_free_slot(rn_io_upload *u, rn_io_slot *s) {
    if (!s->buffer) return;
    u->allocated -= s->loan.capacity;
    if (u->pool) rn_io_return(u->pool, &s->loan);
    else rn_m2v_buffer_release(s->buffer);
    *s = (rn_io_slot){0};
}

// Called on an idle lane, with the parent device still retained.
static inline void rn_io_upload_destroy(rn_io_upload *u) {
    for (unsigned i = 0; i < u->count; ++i) rn_io_free_slot(u, &u->slots[i]);
    if (u->queue) rn_m2v_queue_release(u->queue);
    *u = (rn_io_upload){0};
}

static inline int rn_io_reserve(rn_io_upload *u, const rn_io_reader *r, size_t minimum,
                                rn_io_slot **result) {
    if (!minimum || minimum > RN_IO_CHUNK) return EINVAL;
    if (rn_io_cancelled(r)) return ECANCELED;
    rn_io_slot *s = &u->slots[u->next];
    if (s->command && !s->submitted && (s->loan.capacity - s->used < minimum || s->copies >= u->max_copies)) {
        int rc = rn_io_submit(u, r->stats);
        if (rc) return rc;
        s = &u->slots[u->next];
    }
    if (s->submitted && rn_io_retire(u, s, r->stats)) return EIO;
    if (rn_io_cancelled(r)) return ECANCELED;
    if (!u->queue && rn_m2v_queue_with_limit(u->device, u->count, &u->queue,
                                            u->error, sizeof(u->error))) return EIO;
    if (s->buffer && s->loan.capacity < minimum) rn_io_free_slot(u, s);
    if (!s->buffer) {
        if (u->pool) {
            int rc = rn_io_borrow(u->pool, u->device, r, u->requests, u->request_count,
                                  minimum, &s->loan, &s->buffer);
            if (rc) return rc;
        } else {
            if (rn_m2v_buffer_new(u->device, RN_IO_CHUNK, &s->buffer, u->error, sizeof(u->error)))
                return ENOMEM;
            uint8_t *p = rn_m2v_buffer_contents(s->buffer);
            if (!p || !r->writable(p, RN_IO_CHUNK)) {
                rn_m2v_buffer_release(s->buffer);
                s->buffer = NULL;
                return EFAULT;
            }
            s->loan = (rn_io_loan){NULL, p, RN_IO_CHUNK};
        }
        u->allocated += s->loan.capacity;
        r->stats->allocations++;
    }
    if (u->allocated > r->stats->peak_stage) r->stats->peak_stage = u->allocated;
    if (!s->command) {
        if (rn_m2v_command_new(u->queue, &s->command, u->error, sizeof(u->error))) return EIO;
        if (rn_m2v_blit_begin(s->command, u->error, sizeof(u->error))) {
            rn_m2v_command_release(s->command);
            s->command = NULL;
            return EIO;
        }
    }
    *result = s;
    return 0;
}

static inline void rn_io_advance(rn_io_slot *s, size_t span) {
    // All admitted texel sizes divide 16, including when uploads are mixed.
    s->used += (span + 15) & ~(size_t)15;
    if (s->used > s->loan.capacity) s->used = s->loan.capacity;
    s->copies++;
}

static inline int rn_io_upload_buffer(rn_io_upload *u, const rn_io_reader *r,
                                      int fd, uint64_t src, rn_m2v_buffer *dst,
                                      uint64_t offset, size_t left) {
    while (left) {
        rn_io_slot *s;
        size_t len = left < RN_IO_CHUNK ? left : RN_IO_CHUNK;
        int rc = rn_io_reserve(u, r, len, &s);
        if (rc) return rc;
        rc = rn_io_read(r, fd, src, s->loan.mapping + s->used, len);
        if (rc) return rc;
        if (rn_m2v_blit_copy_buffer_to_buffer(s->command, s->buffer, s->used, dst, offset, len,
                                              u->error, sizeof(u->error))) return EIO;
        rn_io_advance(s, len);
        r->stats->upload_bytes += len;
        src += len;
        offset += len;
        left -= len;
    }
    return 0;
}

// Preserve both pitches of an aligned 3D source. Never read the trailing
// padding of the last image (it may end exactly at EOF). Preflight proved
// row*height <= image span <= image pitch <= RN_IO_CHUNK on this path.
static inline int rn_io_upload_volume(rn_io_upload *u, const rn_io_reader *r, int fd,
                                      uint64_t src, rn_m2v_texture *dst, rn_io_region region,
                                      rn_io_layout layout) {
    rn_io_xyz p = region.origin, n = region.size;
    size_t pitch = n.y == 1 ? layout.row : layout.row_pitch;
    size_t image = (n.y - 1) * pitch + layout.row;
    for (uint64_t z = 0; z < n.z; ) {
        rn_io_slot *s;
        int rc = rn_io_reserve(u, r, image, &s);
        if (rc) return rc;
        size_t count = 1 + (s->loan.capacity - s->used - image) / layout.image_pitch;
        if (count > n.z - z) count = n.z - z;
        size_t span = (count - 1) * layout.image_pitch + image;
        rc = rn_io_read(r, fd, src + z * layout.image_pitch, s->loan.mapping + s->used, span);
        if (rc) return rc;
        if (rn_m2v_blit_copy_buffer_to_texture(s->command, s->buffer, s->used, pitch,
                count > 1 ? layout.image_pitch : 0, (uint32_t)n.x, (uint32_t)n.y, (uint32_t)count,
                dst, 0, (uint32_t)region.level, (uint32_t)p.x, (uint32_t)p.y, (uint32_t)(p.z + z),
                0, u->error, sizeof(u->error))) return EIO;
        rn_io_advance(s, span);
        r->stats->upload_bytes += count * layout.row * n.y;
        z += count;
    }
    return 0;
}

// Split only between whole texels. Read modest row padding in the same pread
// when the blit can skip it. Odd or very large file strides are gathered
// directly into adjacent staging rows, without a second packing buffer.
static inline int rn_io_upload_texture(rn_io_upload *u, const rn_io_reader *r, int fd,
                                       uint64_t src, rn_m2v_texture *dst, uint64_t texel,
                                       rn_io_region region, rn_io_layout layout) {
    rn_io_xyz p = region.origin, n = region.size;
    if (n.z > 1 && layout.image_pitch <= RN_IO_CHUNK &&
        layout.row_pitch % texel == 0 && layout.image_pitch % texel == 0) {
        size_t packed = layout.row * n.y;
        if (layout.image_pitch <= packed + packed / 4)
            return rn_io_upload_volume(u, r, fd, src, dst, region, layout);
    }
    for (uint64_t z = 0; z < n.z; z++) {
        for (uint64_t x = 0; x < layout.row; ) {
            size_t row = layout.row - x < RN_IO_CHUNK ? layout.row - x : RN_IO_CHUNK;
            bool together = layout.row_pitch % texel == 0 && layout.row_pitch <= row + row / 4;
            size_t pitch = together ? layout.row_pitch : row;
            for (uint64_t y = 0; y < n.y; ) {
                rn_io_slot *s;
                int rc = rn_io_reserve(u, r, row, &s);
                if (rc) return rc;
                size_t count = 1 + (s->loan.capacity - s->used - row) / pitch;
                if (count > n.y - y) count = n.y - y;
                size_t span = (count - 1) * pitch + row;
                uint64_t offset = src + z * layout.image_pitch + y * layout.row_pitch + x;
                uint8_t *base = s->loan.mapping + s->used;
                if (together) {
                    rc = rn_io_read(r, fd, offset, base, span);
                } else {
                    for (size_t i = 0; i < count && !rc; i++)
                        rc = rn_io_read(r, fd, offset + i * layout.row_pitch, base + i * pitch, row);
                }
                if (rc) return rc;
                if (rn_m2v_blit_copy_buffer_to_texture(s->command, s->buffer, s->used, pitch, 0,
                        (uint32_t)(row / texel), (uint32_t)count, 1, dst,
                        (uint32_t)region.slice, (uint32_t)region.level,
                        (uint32_t)(p.x + x / texel), (uint32_t)(p.y + y), (uint32_t)(p.z + z),
                        0, u->error, sizeof(u->error))) return EIO;
                rn_io_advance(s, span);
                r->stats->upload_bytes += count * row;
                y += count;
            }
            x += row;
        }
    }
    return 0;
}
