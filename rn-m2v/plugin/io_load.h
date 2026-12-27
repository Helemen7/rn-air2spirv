// File -> CPU mapping / bounded shared staging -> runtime blit.
// Callers keep source, device and destination alive until rn_io_execute returns.
#pragma once
#include "io_upload.h"

typedef enum { RN_IO_BYTES, RN_IO_BUFFER, RN_IO_TEXTURE, RN_IO_BARRIER } rn_io_kind;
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
    // Scratch values populated only by preflight.
    rn_io_layout layout;
    uint8_t *mapped;
} rn_io_request;

static inline int rn_io_validate(rn_m2v_device *device, const rn_io_reader *r, rn_io_request *op) {
    if (op->kind == RN_IO_BARRIER) return 0;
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
        !rn_io_fits(target.length, op->offset, op->size))) return ERANGE;
    int rc = rn_io_file_range(op->file.fd, op->file.offset, op->size);
    if (rc || !op->size) return rc;
    if (op->kind == RN_IO_BUFFER && target.storage == RN_IO_PRIVATE) return 0;
    void *base = op->kind == RN_IO_BUFFER ? rn_m2v_buffer_contents(target.buffer) : op->bytes;
    size_t start = op->kind == RN_IO_BUFFER ? op->offset : 0;
    if (!base || !rn_io_fits(UINTPTR_MAX - (uintptr_t)base, start, op->size)) return EFAULT;
    op->mapped = (uint8_t *)base + start;
    if (!r->writable(op->mapped, op->size)) return EFAULT;
    return 0;
}

static inline int rn_io_execute(rn_io_upload *u, const rn_io_reader *r, rn_io_request *ops, size_t n) {
    if (!u->device || !u->count || (!ops && n) || !r->stats || !r->writable || !r->read_at)
        return EINVAL;
    u->error[0] = '\0';
    // Invalid late commands (including known EOF) must not modify early targets.
    for (size_t i = 0; i < n; i++) {
        if (rn_io_cancelled(r)) return ECANCELED;
        int rc = rn_io_validate(u->device, r, &ops[i]);
        if (rc) return rc;
    }
    int rc = 0;
    for (size_t i = 0; i < n && !rc; i++) {
        rn_io_request *op = &ops[i];
        rn_io_source f = op->file;
        if (rn_io_cancelled(r)) { rc = ECANCELED; break; }
        switch (op->kind) {
        case RN_IO_BARRIER:
            rc = rn_io_drain(u, r->stats, 0);
            break;
        case RN_IO_TEXTURE:
            rc = rn_io_upload_texture(u, r, f.fd, f.offset, op->target.texture,
                                      op->target.shape.texel, op->region, op->layout);
            break;
        case RN_IO_BUFFER:
        case RN_IO_BYTES:
            if (!op->size) break;
            if (op->kind == RN_IO_BUFFER && op->target.storage == RN_IO_PRIVATE) {
                rc = rn_io_upload_buffer(u, r, f.fd, f.offset, op->target.buffer, op->offset, op->size);
                break;
            }
            uint64_t before = r->stats->file_bytes;
            rc = rn_io_read(r, f.fd, f.offset, op->mapped, op->size);
            size_t modified = r->stats->file_bytes - before;
            if (op->kind == RN_IO_BUFFER && modified)
                rn_m2v_buffer_did_modify_range(op->target.buffer, op->offset, modified);
            break;
        }
    }
    if (!rc && rn_io_cancelled(r)) rc = ECANCELED;
    // Even on cancellation or failure, outstanding copies own their slots.
    return rn_io_drain(u, r->stats, rc);
}
