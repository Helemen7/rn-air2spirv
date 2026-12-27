// File -> CPU mapping / bounded shared staging -> runtime blit.
// Callers keep source, device and destination alive until rn_io_execute returns.
#pragma once
#include "io_upload.h"
#include <time.h>

typedef enum { RN_IO_BYTES, RN_IO_BUFFER, RN_IO_TEXTURE, RN_IO_BARRIER, RN_IO_SIGNAL, RN_IO_WAIT } rn_io_kind;
typedef enum { RN_IO_SHARED, RN_IO_MANAGED, RN_IO_PRIVATE } rn_io_storage;
typedef struct {
    rn_m2v_device *device;
    int fd;
    uint64_t offset;
} rn_io_source;

typedef struct {
    rn_m2v_device *device;
    rn_io_storage storage;
    bool excluded; // Protected, sparse, aliasable or external resources.
    rn_m2v_buffer *buffer;
    size_t length;
    rn_m2v_texture *texture;
    rn_io_texture shape;
} rn_io_resource;

typedef struct rn_io_request {
    rn_io_kind kind;
    rn_io_source file;
    rn_io_resource target;
    void *bytes;
    size_t offset, size;
    rn_io_region region;
    rn_m2v_event *event;
    uint64_t value;
    // Scratch values populated only by preflight.
    size_t run_count, run_size;
    rn_io_layout layout;
    uint8_t *mapped;
} rn_io_request;

// Collapse sequential asset pages before fstat, mapping checks and pread.
// Never join raw pointers (adjacency does not imply one C allocation), change
// file/target identity, cross a barrier or alter the caller's request sizes.
static inline void rn_io_group(rn_io_request *first, size_t remaining) {
    first->run_count = 1;
    first->run_size = first->size;
    if (first->kind != RN_IO_BUFFER || !first->size) return;
    while (first->run_count < remaining) {
        const rn_io_request *next = first + first->run_count;
        size_t total = first->run_size;
        if (next->kind != RN_IO_BUFFER || !next->size || next->size > SIZE_MAX - total ||
            next->file.fd != first->file.fd || next->file.device != first->file.device ||
            next->target.device != first->target.device || next->target.buffer != first->target.buffer ||
            next->target.storage != first->target.storage || next->target.length != first->target.length ||
            next->target.excluded != first->target.excluded ||
            total > SIZE_MAX - first->offset || next->offset != first->offset + total ||
            total > UINT64_MAX - first->file.offset || next->file.offset != first->file.offset + total)
            break;
        first->run_size += next->size;
        first->run_count++;
    }
}

static inline int rn_io_validate(rn_m2v_device *device, const rn_io_reader *r, rn_io_request *op) {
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
        int rc = rn_io_texture_layout(target.shape, op->region, &op->layout);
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
    const long ms = 25;
    while (!rn_io_cancelled(r)) {
        struct timespec start, end;
        if (clock_gettime(CLOCK_MONOTONIC, &start)) return EIO;
        if (rn_m2v_event_wait(op->event, op->value, ms)) return 0;
        if (clock_gettime(CLOCK_MONOTONIC, &end)) return EIO;
        if ((end.tv_sec - start.tv_sec) * 1000000000LL + end.tv_nsec - start.tv_nsec < ms * 1000000L)
            return EIO;
    }
    return ECANCELED;
}

static inline int rn_io_execute(rn_io_upload *u, const rn_io_reader *r, rn_io_request *ops, size_t n) {
    if (!u->device || !u->count || (!ops && n) || !r->stats || !r->writable || !r->read_at)
        return EINVAL;
    u->error[0] = '\0';
    // Invalid late commands (including known EOF) must not modify early targets.
    for (size_t i = 0; i < n; i += ops[i].run_count) {
        if (rn_io_cancelled(r)) return ECANCELED;
        rn_io_group(&ops[i], n - i);
        int rc = rn_io_validate(u->device, r, &ops[i]);
        if (rc) return rc;
    }
    int rc = 0;
    for (size_t i = 0; i < n && !rc; i += ops[i].run_count) {
        rn_io_request *op = &ops[i];
        rn_io_source f = op->file;
        if (rn_io_cancelled(r)) { rc = ECANCELED; break; }
        switch (op->kind) {
        case RN_IO_SIGNAL:
        case RN_IO_WAIT:
            rc = rn_io_drain(u, r->stats, 0);
            if (!rc) rc = rn_io_event(r, op);
            break;
        case RN_IO_BARRIER:
            rc = rn_io_drain(u, r->stats, 0);
            break;
        case RN_IO_TEXTURE:
            rc = rn_io_upload_texture(u, r, f.fd, f.offset, op->target.texture,
                                      op->target.shape.texel, op->region, op->layout);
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
    return rn_io_drain(u, r->stats, rc);
}
