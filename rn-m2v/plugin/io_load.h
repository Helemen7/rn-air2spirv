// File -> CPU mapping / bounded shared staging -> runtime blit.
// Keep source, device and destination alive across a deferred event wait.
#pragma once
#include "io_upload.h"
#include "io_queue.h"
#include <time.h>

// The encoder checks Objective-C identity, the executor checks resolved
// handles. Both must agree on adjacency and never wrap a byte range.
static inline bool rn_io_contiguous(const rn_io_request *first, size_t total, const rn_io_request *next) {
    return first->kind == RN_IO_BUFFER && next->kind == RN_IO_BUFFER && total && next->size &&
        next->size <= SIZE_MAX - total &&
        total <= SIZE_MAX - first->offset && next->offset == first->offset + total &&
        total <= UINT64_MAX - first->file.offset && next->file.offset == first->file.offset + total;
}

// Vertically adjacent strips of a single image, with the same row stride.
// Preserve the validity of every constituent request: a nonzero image pitch
// describes the original region, so leave those requests independent.
static inline bool rn_io_contiguous_rows(const rn_io_request *first, size_t rows,
                                         const rn_io_request *next) {
    rn_io_region a = first->region, b = next->region;
    return first->kind == RN_IO_TEXTURE && next->kind == RN_IO_TEXTURE &&
        rows && rows <= UINT32_MAX && b.size.y && b.size.y <= UINT32_MAX - rows &&
        a.level == b.level && a.slice == b.slice && a.size.x == b.size.x &&
        a.size.z == 1 && b.size.z == 1 && !a.image_pitch && !b.image_pitch &&
        a.origin.x == b.origin.x && a.origin.z == b.origin.z &&
        a.origin.y <= UINT32_MAX - rows && a.origin.y + rows == b.origin.y &&
        a.row_pitch && a.row_pitch == b.row_pitch &&
        rows <= (UINT64_MAX - first->file.offset) / a.row_pitch &&
        next->file.offset == first->file.offset + rows * a.row_pitch;
}

static inline bool rn_io_same_shape(rn_io_texture a, rn_io_texture b) {
    return a.extent.x == b.extent.x && a.extent.y == b.extent.y && a.extent.z == b.extent.z &&
        a.levels == b.levels && a.arrays == b.arrays && a.samples == b.samples &&
        a.texel == b.texel && a.dimension == b.dimension;
}

static inline rn_io_region rn_io_group_region(const rn_io_request *op) {
    rn_io_region region = op->region;
    region.size.y = op->run_size;
    return region;
}

// Collapse sequential asset pages before fstat, mapping checks and pread.
// Never join raw pointers (adjacency does not imply one C allocation), change
// file/target identity, cross a barrier or alter the caller's request sizes.
static inline void rn_io_group(rn_io_request *first, size_t remaining) {
    first->run_count = 1;
    bool texture = first->kind == RN_IO_TEXTURE;
    first->run_size = texture ? first->region.size.y : first->size;
    if ((!texture && first->kind != RN_IO_BUFFER) || !first->run_size) return;
    while (first->run_count < remaining) {
        const rn_io_request *next = first + first->run_count;
        size_t total = first->run_size;
        if (next->kind != first->kind ||
            next->file.fd != first->file.fd || next->file.device != first->file.device ||
            next->target.device != first->target.device || next->target.storage != first->target.storage ||
            next->target.excluded != first->target.excluded)
            break;
        if (texture) {
            if (next->target.texture != first->target.texture ||
                !rn_io_same_shape(first->target.shape, next->target.shape) ||
                !rn_io_contiguous_rows(first, total, next)) break;
            first->run_size += next->region.size.y;
        } else {
            if (next->target.buffer != first->target.buffer || next->target.length != first->target.length ||
                !rn_io_contiguous(first, total, next)) break;
            first->run_size += next->size;
        }
        first->run_count++;
    }
}

static inline int rn_io_validate(rn_m2v_device *device, const rn_io_reader *r, rn_io_request *op) {
    op->mapped = NULL;
    if (op->kind == RN_IO_BARRIER) return 0;
    if (op->kind == RN_IO_SIGNAL || op->kind == RN_IO_WAIT)
        return !op->event ? EINVAL : (op->target.device == device ? 0 : EXDEV);
    if (op->file.device != device || op->file.fd < 0) return EBADF;
    rn_io_resource target = op->target;
    if (op->kind != RN_IO_BYTES) {
        if (target.device != device) return EXDEV;
        if (target.excluded || (unsigned)target.storage > RN_IO_PRIVATE) return ENOTSUP;
    }
    if (op->kind == RN_IO_TEXTURE) {
        if (!target.texture) return EINVAL;
        int rc = rn_io_texture_layout(target.shape, rn_io_group_region(op), &op->layout);
        if (rc) return rc;
        return rn_io_file_range(op->file.fd, op->file.offset, op->layout.span);
    }
    if (op->kind != RN_IO_BUFFER && op->kind != RN_IO_BYTES) return EINVAL;
    if (op->kind == RN_IO_BUFFER && (!target.buffer ||
        !rn_io_fits(target.length, op->offset, op->run_size))) return ERANGE;
    int rc = rn_io_file_range(op->file.fd, op->file.offset, op->run_size);
    if (rc || !op->run_size) return rc;
    if (op->kind == RN_IO_BUFFER && target.storage == RN_IO_PRIVATE) return 0;
    void *base = op->kind == RN_IO_BUFFER ? rn_m2v_buffer_contents(target.buffer) : op->bytes;
    size_t start = op->kind == RN_IO_BUFFER ? op->offset : 0;
    if (!base || !rn_io_fits(UINTPTR_MAX - (uintptr_t)base, start, op->run_size)) return EFAULT;
    op->mapped = (uint8_t *)base + start;
    if (!r->writable(op->mapped, op->run_size)) return EFAULT;
    return 0;
}

// Only same-device RNM2VSharedEvent objects reach this point. The pinned
// runtime wakes a host wait immediately on signal. Finite slices let a
// cancellation interrupt an otherwise indefinite dependency. A false return
// *before* the timeout is a failed wait (e.g. device loss), never success.
static inline int rn_io_event(const rn_io_reader *r, const rn_io_request *op) {
    if (rn_io_cancelled(r)) return ECANCELED;
    if (op->kind == RN_IO_SIGNAL) {
        rn_m2v_event_signal(op->event, op->value);
        return rn_m2v_event_value(op->event) >= op->value ? 0 : EIO;
    }
    if (rn_m2v_event_value(op->event) >= op->value) return 0;
    const long ms = 10;
    struct timespec start, end;
    if (clock_gettime(CLOCK_MONOTONIC, &start)) return EIO;
    if (rn_m2v_event_wait(op->event, op->value, ms)) return 0;
    if (clock_gettime(CLOCK_MONOTONIC, &end)) return EIO;
    if ((end.tv_sec - start.tv_sec) * 1000000000LL + end.tv_nsec - start.tv_nsec < ms * 1000000L)
        return EIO;
    return rn_io_cancelled(r) ? ECANCELED : RN_IO_DEFER;
}

typedef struct { size_t next; bool prepared; } rn_io_progress;

static inline int rn_io_execute(rn_io_upload *u, const rn_io_reader *r, rn_io_request *ops, size_t n,
                                rn_io_progress *progress) {
    if (!u->device || !u->count || (!ops && n) || !r->stats || !r->writable || !r->read_at || !progress)
        return EINVAL;
    u->error[0] = '\0';
    // Invalid late commands (including known EOF) must not modify early targets.
    if (!progress->prepared) {
        for (size_t i = 0; i < n; i += ops[i].run_count) {
            if (rn_io_cancelled(r)) return ECANCELED;
            rn_io_group(&ops[i], n - i);
            int rc = rn_io_validate(u->device, r, &ops[i]);
            if (rc) return rc;
        }
        progress->prepared = true;
    }
    u->requests = ops;
    u->request_count = n;
    int rc = 0;
    for (size_t i = progress->next; i < n && !rc; i += ops[i].run_count) {
        rn_io_request *op = &ops[i];
        rn_io_source f = op->file;
        if (rn_io_cancelled(r)) { rc = ECANCELED; break; }
        switch (op->kind) {
        case RN_IO_SIGNAL:
        case RN_IO_WAIT:
            rc = rn_io_drain(u, r->stats, 0);
            if (!rc) rc = rn_io_event(r, op);
            if (rc == RN_IO_DEFER) progress->next = i;
            break;
        case RN_IO_BARRIER:
            rc = rn_io_drain(u, r->stats, 0);
            break;
        case RN_IO_TEXTURE:
            rc = rn_io_upload_texture(u, r, f.fd, f.offset, op->target.texture,
                                      op->target.shape.texel, rn_io_group_region(op), op->layout);
            break;
        case RN_IO_BUFFER:
        case RN_IO_BYTES:
            if (!op->run_size) break;
            if (op->kind == RN_IO_BUFFER && op->target.storage == RN_IO_PRIVATE) {
                rc = rn_io_upload_buffer(u, r, f.fd, f.offset, op->target.buffer, op->offset, op->run_size);
                break;
            }
            uint64_t before = r->stats->file_bytes;
            rc = rn_io_read(r, f.fd, f.offset, op->mapped, op->run_size);
            size_t modified = r->stats->file_bytes - before;
            if (op->kind == RN_IO_BUFFER && modified)
                rn_m2v_buffer_did_modify_range(op->target.buffer, op->offset, modified);
            break;
        }
    }
    rn_io_slot *last = &u->slots[u->next];
    if (!rc && last->command && !last->submitted && rn_io_cancelled(r)) rc = ECANCELED;
    // Even on cancellation or failure, outstanding copies own their slots.
    rc = rn_io_drain(u, r->stats, rc);
    if (u->pool) {
        for (unsigned i = 0; i < u->count; ++i) rn_io_free_slot(u, &u->slots[i]);
    }
    u->requests = NULL;
    u->request_count = 0;
    return rc;
}
