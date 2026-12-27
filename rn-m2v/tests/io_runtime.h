// Delayed CPU test double for the real rn_m2v.h ABI, never part of the plugin.
// Copy on wait (not on encode) so reuse before retirement corrupts the oracle.
#pragma once
#include "../plugin/io_load.h"
#ifdef NDEBUG
#error "I/O tests require active assertions"
#endif
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

enum io_fault { IO_OK, IO_QUEUE, IO_ALLOC, IO_MAP, IO_COMMAND, IO_BEGIN, IO_COPY, IO_SUBMIT, IO_WAIT };
struct rn_m2v_device {
    enum io_fault fault;
    atomic_int buffers, queues, commands, pending;
    void (*on_wait)(void);
};
struct rn_m2v_buffer {
    rn_m2v_device *device;
    uint8_t *data;
    size_t length;
    bool gpu_only, owned, busy;
    size_t modified, modified_len;
};
struct rn_m2v_texture {
    rn_m2v_device *device;
    uint8_t *data;
    size_t pitch, image_pitch, depth, texel;
    uint32_t slice, level;
};
struct rn_m2v_queue { rn_m2v_device *device; };
typedef struct {
    const uint8_t *src;
    uint8_t *dst;
    size_t row, rows, src_pitch, dst_pitch, images, src_image, dst_image;
} io_copy;
struct rn_m2v_command {
    rn_m2v_device *device;
    rn_m2v_buffer *source;
    bool open, submitted, waited;
    unsigned count;
    io_copy copies[RN_IO_BATCH];
};

static inline void io_released(rn_m2v_device *d) {
    assert(!d->commands && !d->pending && !d->buffers && !d->queues);
}

static int io_fail(char *s, size_t cap) {
    snprintf(s, cap, "injected I/O runtime error");
    return 1;
}

int rn_m2v_queue_with_limit(rn_m2v_device *d, uint32_t limit, rn_m2v_queue **out, char *s, size_t cap) {
    assert(d && limit && limit <= RN_IO_SLOTS);
    if (d->fault == IO_QUEUE) return io_fail(s, cap);
    *out = calloc(1, sizeof(**out));
    assert(*out);
    (*out)->device = d;
    d->queues++;
    return 0;
}

void rn_m2v_queue_release(rn_m2v_queue *q) {
    q->device->queues--;
    free(q);
}

int rn_m2v_buffer_new(rn_m2v_device *d, uint64_t n, rn_m2v_buffer **out, char *s, size_t cap) {
    assert(n == RN_IO_CHUNK);
    if (d->fault == IO_ALLOC) return io_fail(s, cap);
    *out = calloc(1, sizeof(**out));
    assert(*out);
    **out = (rn_m2v_buffer){.device=d, .data=malloc(n), .length=n, .owned=true};
    assert((*out)->data);
    d->buffers++;
    return 0;
}

void rn_m2v_buffer_release(rn_m2v_buffer *b) {
    assert(!b->busy);
    if (b->owned) {
        b->device->buffers--;
        free(b->data);
        free(b);
    }
}

void *rn_m2v_buffer_contents(rn_m2v_buffer *b) {
    assert(b && !b->gpu_only);
    return b->device->fault == IO_MAP ? NULL : b->data;
}

void rn_m2v_buffer_did_modify_range(rn_m2v_buffer *b, uint64_t start, uint64_t len) {
    assert(!b->gpu_only && rn_io_fits(b->length, start, len));
    b->modified = start;
    b->modified_len = len;
}

int rn_m2v_command_new(rn_m2v_queue *q, rn_m2v_command **out, char *s, size_t cap) {
    if (q->device->fault == IO_COMMAND) return io_fail(s, cap);
    *out = calloc(1, sizeof(**out));
    assert(*out);
    (*out)->device = q->device;
    q->device->commands++;
    return 0;
}

int rn_m2v_blit_begin(rn_m2v_command *c, char *s, size_t cap) {
    assert(!c->open);
    if (c->device->fault == IO_BEGIN) return io_fail(s, cap);
    c->open = true;
    return 0;
}

static int io_encode(rn_m2v_command *c, rn_m2v_buffer *b, uint64_t off, io_copy copy,
                     char *s, size_t cap) {
    assert(c->open && c->device == b->device && b->owned && !b->busy);
    assert(c->count < RN_IO_BATCH && copy.row && copy.rows && copy.dst);
    assert(copy.images && rn_io_fits(b->length, off,
        (copy.images - 1) * copy.src_image + (copy.rows - 1) * copy.src_pitch + copy.row));
    if (c->device->fault == IO_COPY) return io_fail(s, cap);
    c->source = b;
    copy.src = b->data + off;
    c->copies[c->count++] = copy;
    return 0;
}

int rn_m2v_blit_copy_buffer_to_buffer(rn_m2v_command *c, rn_m2v_buffer *b, uint64_t off,
                                      rn_m2v_buffer *dst, uint64_t to, uint64_t n, char *s, size_t cap) {
    assert(c->device == dst->device && dst->gpu_only && rn_io_fits(dst->length, to, n));
    return io_encode(c, b, off, (io_copy){.dst=dst->data+to,.row=n,.rows=1,.images=1}, s, cap);
}

int rn_m2v_blit_copy_buffer_to_texture(rn_m2v_command *c, rn_m2v_buffer *b, uint64_t off,
    uint64_t pitch, uint64_t image, uint32_t w, uint32_t h, uint32_t depth, rn_m2v_texture *dst,
    uint32_t slice, uint32_t level, uint32_t x, uint32_t y, uint32_t z, uint32_t flags,
    char *s, size_t cap) {
    assert(!flags && depth && c->device == dst->device);
    assert(slice == dst->slice && level == dst->level && rn_io_fits(dst->depth,z,depth));
    assert((x + w) * dst->texel <= dst->pitch && (y + h) * dst->pitch <= dst->image_pitch);
    assert(off % dst->texel == 0 && pitch % dst->texel == 0 && pitch >= w * dst->texel);
    if (depth > 1) assert(image % dst->texel == 0 && image >= (h-1)*pitch+w*dst->texel);
    uint8_t *p = dst->data + z * dst->image_pitch + y * dst->pitch + x * dst->texel;
    return io_encode(c, b, off, (io_copy){NULL,p,w*dst->texel,h,pitch,dst->pitch,
                                          depth,image,dst->image_pitch}, s, cap);
}

void rn_m2v_blit_end(rn_m2v_command *c) {
    assert(c->open);
    c->open = false;
}

int rn_m2v_command_commit_async(rn_m2v_command *c, char *s, size_t cap) {
    assert(!c->open && !c->submitted && c->count && !c->source->busy);
    assert(!c->source->modified && c->source->modified_len);
    c->source->modified_len = 0;
    if (c->device->fault == IO_SUBMIT) return io_fail(s, cap);
    c->submitted = c->source->busy = true;
    c->device->pending++;
    return 0;
}

int rn_m2v_command_wait(rn_m2v_command *c, char *s, size_t cap) {
    assert(c->submitted && c->source->busy && !c->waited);
    if (c->device->on_wait) c->device->on_wait();
    c->waited = true;
    c->device->pending--;
    c->source->busy = false;
    if (c->device->fault == IO_WAIT) return io_fail(s, cap);
    for (unsigned i = 0; i < c->count; ++i) {
        io_copy op = c->copies[i];
        for (size_t z = 0; z < op.images; z++)
            for (size_t j = 0; j < op.rows; j++)
                memcpy(op.dst + z*op.dst_image + j*op.dst_pitch,
                       op.src + z*op.src_image + j*op.src_pitch, op.row);
    }
    return 0;
}

void rn_m2v_command_release(rn_m2v_command *c) {
    assert(!c->open && c->submitted == c->waited);
    c->device->commands--;
    free(c);
}

struct rn_m2v_event {
    rn_m2v_device *device;
    atomic_uint_fast64_t value;
    int (*wait)(const rn_m2v_event *, uint64_t, uint64_t);
    bool refuse, early;
};
uint64_t rn_m2v_event_value(const rn_m2v_event *event) {
    return atomic_load(&event->value);
}
void rn_m2v_event_signal(const rn_m2v_event *event, uint64_t value) {
    rn_m2v_event *e = (rn_m2v_event *)event;
    if (e->refuse) return;
    e->early = e->device->pending != 0;
    uint_fast64_t old = atomic_load(&e->value);
    while (old < value && !atomic_compare_exchange_weak(&e->value,&old,value)) {}
}
int rn_m2v_event_wait(const rn_m2v_event *event, uint64_t value, uint64_t ms) {
    return event->wait ? event->wait(event, value, ms) : 0;
}
