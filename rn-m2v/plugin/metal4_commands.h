// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared by the Objective-C adapter and the no-device tests. One writer per
// allocator. Each recording is externally serialized, as are claims across
// queues of the same device. Retirements may race another recording or reset.
#pragma once

#include "metal4_resources.h"
#include <pthread.h>
#include <stdatomic.h>

typedef enum {
    RN4_BEGIN, RN4_PIPELINE, RN4_BIND_BUFFER, RN4_BUFFER_OFFSET, RN4_BIND_TEXTURE, RN4_BIND_SAMPLER,
    RN4_GROUPS, RN4_THREADS, RN4_INDIRECT, RN4_EXECUTE, RN4_EXECUTE_RANGE,
    RN4_MEMORY, RN4_IMAGEBLOCK, RN4_BARRIER,
    RN4_UPDATE_FENCE, RN4_WAIT_FENCE, RN4_BLIT_BEGIN, RN4_COPY, RN4_FILL,
    RN4_UPLOAD, RN4_DOWNLOAD, RN4_IMAGE_COPY, RN4_MIPMAP, RN4_END
} rn4_opcode;

typedef struct { uint32_t width, height; } rn4_imageblock;

typedef struct rn4_op {
    rn4_opcode code;
    union { uint32_t index, length, whole; };
    void *object;
    union {
        rn4_binding bind; // non-owning shadow. Only op.object owns a binding.
        struct { uint32_t grid[3], group[3]; } direct;
        struct { uint64_t offset; uint32_t group[3]; } indirect;
        struct { void *range; uint64_t offset; uint32_t first, count; } icb;
        struct { void *dest; uint64_t from, to; } copy;
        struct { uint64_t offset; uint8_t value; } fill;
        struct { void *texture; uint32_t offset, row; uint16_t x, y, width, height; } linear;
        struct { void *dest; uint16_t x, y, width, height, dx, dy; uint8_t src, dst, levels; } region;
        const struct rn4_op *previous_update;
        rn4_imageblock imageblock;
        uint32_t bytes;
    };
} rn4_op;

// All transfer payloads fit in the original dispatch record.
_Static_assert(sizeof(rn4_op) <= 40, "do not enlarge the compute command pages");

static inline void *rn4_second_object(const rn4_op *op) {
    switch (op->code) {
        case RN4_EXECUTE_RANGE: return op->icb.range;
        case RN4_COPY: return op->copy.dest;
        case RN4_IMAGE_COPY: return op->region.dest;
        case RN4_UPLOAD: case RN4_DOWNLOAD: return op->linear.texture;
        default: return NULL;
    }
}

enum { RN4_PAGE_OPS = 64, RN4_DEFAULT_LIMIT = 4 * 1024 * 1024,
       RN4_MAX_BATCH = 64, RN4_MAX_SETS = 32 };

typedef struct rn4_page {
    struct rn4_page *next;
    rn4_op ops[RN4_PAGE_OPS];
} rn4_page;

typedef struct {
    pthread_mutex_t gate;
    const void *device;
    rn4_refs refs;
    size_t limit, live, cursor;
    atomic_size_t allocated;
    size_t allocations;
    bool writing;
    rn4_page *first, *current;
} rn4_arena;

typedef enum { RN4_IDLE, RN4_OPEN, RN4_ENCODING, RN4_SEALED, RN4_FLIGHT } rn4_phase;
typedef struct {
    rn4_arena *arena;
    rn4_page *first;
    size_t start, count;
    rn4_phase phase;
    rn4_result error;
} rn4_record;

static inline rn4_result rn4_arena_init(rn4_arena *a, const void *device, rn4_refs refs, size_t limit) {
    if (!device || !refs.retain || !refs.release || limit < sizeof(rn4_page)) return RN4_RANGE;
    memset(a, 0, sizeof(*a));
    if (pthread_mutex_init(&a->gate, NULL)) return RN4_CAPACITY;
    atomic_init(&a->allocated, 0);
    a->device = device;
    a->refs = refs;
    a->limit = limit;
    return RN4_OK;
}

static inline rn4_result rn4_reset(rn4_arena *a) {
    pthread_mutex_lock(&a->gate);
    bool busy = a->live != 0;
    if (!busy) {
        a->current = a->first;
        a->cursor = 0;
    }
    pthread_mutex_unlock(&a->gate);
    return busy ? RN4_BUSY : RN4_OK;
}

// The last owner destroys the arena after all recordings have let go.
static inline rn4_result rn4_arena_destroy(rn4_arena *a) {
    if (rn4_reset(a) != RN4_OK) return RN4_BUSY;
    while (a->first) {
        rn4_page *page = a->first;
        a->first = page->next;
        free(page);
    }
    pthread_mutex_destroy(&a->gate);
    return RN4_OK;
}

static inline rn4_result rn4_begin(rn4_record *r, rn4_arena *a, const void *device) {
    if (device != a->device) return RN4_FOREIGN;
    if (r->phase != RN4_IDLE) return RN4_STATE;
    pthread_mutex_lock(&a->gate);
    rn4_result result = RN4_BUSY;
    if (!a->writing && a->live != SIZE_MAX) {
        a->writing = true;
        a->live++;
        *r = (rn4_record){ .phase = RN4_OPEN, .arena = a };
        result = RN4_OK;
    }
    pthread_mutex_unlock(&a->gate);
    return result;
}

// Pages never move. The first slot and exact count delimit every immutable
// recording, even when a newer recording uses the rest of its final page.
static inline rn4_op *rn4_append(rn4_record *r, rn4_op op) {
    if (r->error || (r->phase != RN4_OPEN && r->phase != RN4_ENCODING)) return NULL;
    rn4_arena *a = r->arena;
    if (!a->current || a->cursor == RN4_PAGE_OPS) {
        rn4_page **next = a->current ? &a->current->next : &a->first;
        if (!*next) {
            size_t size = atomic_load_explicit(&a->allocated, memory_order_relaxed);
            if (sizeof(rn4_page) > a->limit - size || !(*next = malloc(sizeof(rn4_page)))) {
                r->error = RN4_CAPACITY;
                return NULL;
            }
            (*next)->next = NULL;
            atomic_store_explicit(&a->allocated, size + sizeof(rn4_page), memory_order_relaxed);
            a->allocations++;
        }
        a->current = *next;
        a->cursor = 0;
    }
    if (!r->count) {
        r->first = a->current;
        r->start = a->cursor;
    }
    rn4_op *dst = a->current->ops + a->cursor++;
    *dst = op;
    if (op.object) a->refs.retain(op.object);
    void *other = rn4_second_object(&op);
    if (other) a->refs.retain(other);
    r->count++;
    return dst;
}

static inline rn4_result rn4_seal(rn4_record *r) {
    if (r->phase != RN4_OPEN) return RN4_STATE;
    if (r->error) return r->error;
    r->phase = RN4_SEALED;
    pthread_mutex_lock(&r->arena->gate);
    r->arena->writing = false;
    pthread_mutex_unlock(&r->arena->gate);
    return RN4_OK;
}

typedef bool (*rn4_emit)(void *, const rn4_op *);

// Never read the final page's next pointer: a different thread can be
// allocating the next page while this recording is replayed or retired.
static inline bool rn4_visit(const rn4_record *r, rn4_emit emit, void *context) {
    rn4_page *page = r->first;
    size_t pos = r->start;
    for (size_t n = 0; n < r->count; n++) {
        if (pos == RN4_PAGE_OPS) {
            page = page->next;
            pos = 0;
        }
        if (!emit(context, page->ops + pos++)) return false;
    }
    return true;
}

static inline bool rn4_drop_op(void *context, const rn4_op *op) {
    rn4_arena *a = context;
    if (op->object) a->refs.release(op->object);
    void *other = rn4_second_object(op);
    if (other) a->refs.release(other);
    return true;
}

static inline rn4_result rn4_finish(rn4_record *r, bool retirement) {
    if (r->phase == RN4_IDLE || (r->phase == RN4_FLIGHT) != retirement) return RN4_STATE;
    rn4_arena *a = r->arena;
    bool writing = r->phase == RN4_OPEN || r->phase == RN4_ENCODING;
    rn4_visit(r, rn4_drop_op, a);
    *r = (rn4_record){0};
    pthread_mutex_lock(&a->gate);
    if (writing) a->writing = false;
    a->live--;
    pthread_mutex_unlock(&a->gate);
    return RN4_OK;
}

// Validation has no side effects. An unmatched or repeated member must leave
// every sealed sibling available for a corrected commit on either queue.
static inline rn4_result rn4_claim(rn4_record *const *batch, size_t count, const void *device) {
    if (!batch || !count || count > RN4_MAX_BATCH) return RN4_RANGE;
    for (size_t i = 0; i < count; i++) {
        rn4_record *r = batch[i];
        if (!r || r->phase != RN4_SEALED || r->error) return RN4_STATE;
        if (r->arena->device != device) return RN4_FOREIGN;
        for (size_t j = 0; j < i; j++) if (r == batch[j]) return RN4_DUPLICATE;
    }
    for (size_t i = 0; i < count; i++) batch[i]->phase = RN4_FLIGHT;
    return RN4_OK;
}

static inline rn4_result rn4_replay(const rn4_record *r, rn4_emit emit, void *context) {
    if (r->phase != RN4_FLIGHT || !emit) return RN4_STATE;
    return rn4_visit(r, emit, context) ? RN4_OK : RN4_BACKEND;
}

// The shadow only holds pointers to immutable, retained operations from this
// encoder. It cannot outlive a pass or leak bindings into a new recording.
typedef struct {
    rn4_record *record;
    void *pipeline;
    uint64_t max_threads, serial, version;
    uint64_t active[RN4_WORDS];
    const rn4_op *bound[RN4_SLOTS], *updates;
    uint32_t memory[RN4_BUFFERS];
    rn4_imageblock imageblock;
    rn4_opcode pass;
    bool dispatched, blitted;
} rn4_encoder;

static inline rn4_result rn4_compute_begin(rn4_encoder *e, rn4_record *r) {
    if (r->phase != RN4_OPEN) return RN4_STATE;
    r->phase = RN4_ENCODING;
    *e = (rn4_encoder){ .record = r, .pass = RN4_END };
    return RN4_OK;
}

static inline rn4_result rn4_check(const rn4_encoder *e) {
    if (!e->record || e->record->phase != RN4_ENCODING) return RN4_STATE;
    return e->record->error;
}

static inline rn4_result rn4_compute_end(rn4_encoder *e) {
    rn4_record *r = e->record;
    if (!r || r->phase != RN4_ENCODING) return RN4_STATE;
    if (e->pass != RN4_END) rn4_append(r, (rn4_op){ .code = RN4_END });
    r->phase = RN4_OPEN;
    e->record = NULL;
    return r->error;
}

// Metal 4 combines dispatch and blit. Open the first native pass lazily and
// group adjacent transfers. The pinned runtime orders consecutive passes.
// A resumed compute pass needs its own bindings even for an unchanged table.
static inline rn4_result rn4_pass(rn4_encoder *e, rn4_opcode next) {
    if (e->pass == next) return RN4_OK;
    rn4_record *r = e->record;
    if (e->pass != RN4_END && !rn4_append(r, (rn4_op){ .code = RN4_END })) return r->error;
    if (!rn4_append(r, (rn4_op){ .code = next })) return r->error;
    e->pass = next;
    // A barrier can already have closed the blit. The first compute
    // afterward must still rebind everything, even when pass was END.
    if (next == RN4_BEGIN && e->blitted) {
        e->serial = e->version = 0;
        memset(e->active, 0, sizeof(e->active));
        memset(e->bound, 0, sizeof(e->bound));
        if (e->pipeline && !rn4_append(r, (rn4_op){ .code = RN4_PIPELINE, .object = e->pipeline }))
            return r->error;
        if (e->imageblock.width && !rn4_append(r, (rn4_op){ .code = RN4_IMAGEBLOCK, .imageblock = e->imageblock }))
            return r->error;
        for (unsigned i = 0; i < RN4_BUFFERS; i++)
            if (e->memory[i] && !rn4_append(r, (rn4_op){ .code = RN4_MEMORY, .index = i, .bytes = e->memory[i] }))
                return r->error;
    }
    return RN4_OK;
}

static inline rn4_result rn4_span(const rn4_encoder *e, const rn4_resource *b, uint64_t at, uint64_t size) {
    if (!b || !b->object || b->kind != RN4_BUFFER || b->device != e->record->arena->device)
        return RN4_FOREIGN;
    if (!size || size > UINT32_MAX || at > b->length || size > b->length - at) return RN4_RANGE;
    return RN4_OK;
}

static inline rn4_result rn4_copy(rn4_encoder *e, const rn4_resource *src, uint64_t from,
                                  const rn4_resource *dst, uint64_t to, uint64_t size) {
    rn4_result rc = rn4_check(e);
    if (!rc) rc = rn4_span(e, src, from, size);
    if (!rc) rc = rn4_span(e, dst, to, size);
    if (rc) return rc;
    if (src->object == dst->object && (from < to ? to - from : from - to) < size) return RN4_RANGE;
    if (rn4_pass(e, RN4_BLIT_BEGIN)) return e->record->error;
    rn4_op op = { .code = RN4_COPY, .object = src->object, .length = (uint32_t)size,
                  .copy = { dst->object, from, to } };
    if (!rn4_append(e->record, op)) return e->record->error;
    e->blitted = true;
    return RN4_OK;
}

static inline rn4_result rn4_fill(rn4_encoder *e, const rn4_resource *dst, uint64_t at,
                                  uint64_t size, uint8_t value) {
    rn4_result rc = rn4_check(e);
    if (!rc) rc = rn4_span(e, dst, at, size);
    if (rc) return rc;
    if (rn4_pass(e, RN4_BLIT_BEGIN)) return e->record->error;
    rn4_op op = { .code = RN4_FILL, .object = dst->object, .length = (uint32_t)size, .fill = {at, value} };
    if (!rn4_append(e->record, op)) return e->record->error;
    e->blitted = true;
    return RN4_OK;
}

static inline rn4_result rn4_pipeline(rn4_encoder *e, const void *device, void *object, uint64_t max_threads) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (device != e->record->arena->device || !object) return RN4_FOREIGN;
    if (!max_threads || max_threads > UINT32_MAX) return RN4_RANGE;
    if (e->pipeline != object) {
        e->pipeline = NULL; // a new PSO supersedes any saved one
        if (rn4_pass(e, RN4_BEGIN)) return e->record->error;
        if (!rn4_append(e->record, (rn4_op){ .code = RN4_PIPELINE, .object = object }))
            return e->record->error;
        e->pipeline = object;
        e->max_threads = max_threads;
    }
    return RN4_OK;
}

// setArgumentTable: selects a mutable table. Both direct and indirect
// dispatch snapshot it here, including changes since setArgumentTable:.
// Scan only occupied or formerly occupied slots when a version changed.
static inline rn4_result rn4_snapshot(rn4_encoder *e, const rn4_table *t) {
    if (t && t->device != e->record->arena->device) return RN4_FOREIGN;
    if (rn4_pass(e, RN4_BEGIN)) return e->record->error;
    if (t && t->version && t->serial == e->serial && t->version == e->version) return RN4_OK;
    if (!t && !e->serial) return RN4_OK;
    for (unsigned w = 0; w < RN4_WORDS; w++) {
        uint64_t active = t ? t->active[w] : 0;
        uint64_t bits = e->active[w] | active;
        while (bits) {
            unsigned pos = (unsigned)__builtin_ctzll(bits);
            unsigned bit = 64 * w + pos;
            rn4_kind kind = bit < RN4_BUFFERS ? RN4_BUFFER :
                            bit < RN4_BUFFERS + RN4_TEXTURES ? RN4_TEXTURE : RN4_SAMPLER;
            unsigned i = bit - rn4_slot(kind, 0);
            rn4_binding b = {0};
            if ((active >> pos) & 1) b = t->slots[kind][i];
            const rn4_op *old = e->bound[bit];
            if (!old || b.object != old->bind.object || b.offset != old->bind.offset ||
                b.stride != old->bind.stride) {
                // The last full binding already retains this buffer through
                // retirement. An offset-only op never crosses an encoder reset,
                // unbind, resource change or return from a native blit pass.
                bool move = kind == RN4_BUFFER && b.object && old && b.object == old->bind.object;
                rn4_op op = { .code = move ? RN4_BUFFER_OFFSET : kind == RN4_BUFFER ? RN4_BIND_BUFFER :
                                      kind == RN4_TEXTURE ? RN4_BIND_TEXTURE : RN4_BIND_SAMPLER,
                              .object = move ? NULL : b.object, .index = i, .bind = b };
                const rn4_op *saved = rn4_append(e->record, op);
                if (!saved) return e->record->error;
                e->bound[bit] = b.object ? saved : NULL;
            }
            bits &= bits - 1;
        }
        e->active[w] = active;
    }
    e->serial = t ? t->serial : 0;
    e->version = t ? t->version : 0;
    return RN4_OK;
}

typedef struct { uint64_t x, y, z; } rn4_size;

static inline rn4_result rn4_group(const rn4_encoder *e, rn4_size group) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (!e->pipeline) return RN4_STATE;
    if (!group.x || !group.y || !group.z || group.x > 1024 || group.y > 1024 || group.z > 64 ||
        group.x * group.y * group.z > e->max_threads) return RN4_RANGE;
    return RN4_OK;
}

static inline rn4_result rn4_dispatch(rn4_encoder *e, const rn4_table *table, bool threads,
                                      rn4_size grid, rn4_size group) {
    rn4_result check = rn4_group(e, group);
    if (check) return check;
    if (!grid.x || !grid.y || !grid.z || (grid.x | grid.y | grid.z) > UINT32_MAX ||
        (!threads && (grid.x * group.x > UINT32_MAX || grid.y * group.y > UINT32_MAX ||
                      grid.z * group.z > UINT32_MAX))) return RN4_RANGE;
    check = rn4_snapshot(e, table);
    if (check) return check;
    rn4_op op = { .code = threads ? RN4_THREADS : RN4_GROUPS,
                  .direct = { { (uint32_t)grid.x, (uint32_t)grid.y, (uint32_t)grid.z },
                              { (uint32_t)group.x, (uint32_t)group.y, (uint32_t)group.z } } };
    if (!rn4_append(e->record, op)) return e->record->error;
    e->dispatched = true;
    return RN4_OK;
}

static inline rn4_result rn4_dispatch_indirect(rn4_encoder *e, const rn4_table *table,
                                               const rn4_resource *buffer, uint64_t address,
                                               rn4_size group) {
    rn4_result check = rn4_group(e, group);
    if (check) return check;
    rn4_binding resolved;
    check = rn4_resolve(e->record->arena->device, RN4_BUFFER, address, 12, buffer, &resolved);
    if (check) return check;
    check = rn4_snapshot(e, table);
    if (check) return check;
    rn4_op op = { .code = RN4_INDIRECT, .object = resolved.object,
                  .indirect = { resolved.offset, { (uint32_t)group.x, (uint32_t)group.y,
                                                    (uint32_t)group.z } } };
    if (!rn4_append(e->record, op)) return e->record->error;
    e->dispatched = true;
    return RN4_OK;
}

typedef struct {
    void *object;
    const void *device;
    uint64_t size;
} rn4_icb;

// An ICB may carry its own compute states. The pinned runtime checks the
// actual runs, inheritance and pipeline flags when replaying it. Snapshot
// inherited arguments at execute, independently of any earlier dispatch.
static inline rn4_result rn4_execute(rn4_encoder *e, const rn4_table *table, rn4_icb icb,
                                     uint64_t first, uint64_t count, bool indirect,
                                     const rn4_resource *range, uint64_t address) {
    rn4_result result = rn4_check(e);
    if (result) return result;
    const void *device = e->record->arena->device;
    if (!icb.object || icb.device != device) return RN4_FOREIGN;
    if (!icb.size || icb.size > UINT32_MAX) return RN4_RANGE;
    rn4_binding binding = {0};
    if (indirect) {
        if (first || count) return RN4_RANGE;
        // MTLIndirectCommandBufferExecutionRange is two uint32_t fields.
        result = rn4_resolve(device, RN4_BUFFER, address, 8, range, &binding);
        if (result) return result;
    } else if (range || address || !count || count > icb.size || first > icb.size - count) {
        return RN4_RANGE;
    }
    result = rn4_snapshot(e, table);
    if (result) return result;
    rn4_op op = { .code = indirect ? RN4_EXECUTE_RANGE : RN4_EXECUTE, .object = icb.object,
        .icb = { binding.object, binding.offset, (uint32_t)first, (uint32_t)count } };
    if (!rn4_append(e->record, op)) return e->record->error;
    e->dispatched = true;
    return RN4_OK;
}

static inline rn4_result rn4_threadgroup_memory(rn4_encoder *e, uint64_t index, uint64_t bytes,
                                                uint64_t limit) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (index >= RN4_BUFFERS || bytes > UINT32_MAX || bytes > limit || (bytes & 15)) return RN4_RANGE;
    if (e->memory[index] == bytes) return RN4_OK;
    e->memory[index] = 0;
    if (rn4_pass(e, RN4_BEGIN)) return e->record->error;
    e->memory[index] = (uint32_t)bytes;
    rn4_append(e->record, (rn4_op){ .code = RN4_MEMORY, .index = (uint32_t)index, .bytes = (uint32_t)bytes });
    return e->record->error;
}

// Match imageblock_checked in the pinned runtime before narrowing. The
// runtime is still authoritative for the specialized kernel's memory limit.
static inline rn4_result rn4_imageblock_size(rn4_encoder *e, uint64_t width, uint64_t height) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (!width || !height || width > 1024 || height > 1024 || (width & (width - 1)) ||
        (height & (height - 1)) || width * height > 1024) return RN4_RANGE;
    if (e->imageblock.width == width && e->imageblock.height == height) return RN4_OK;
    e->imageblock = (rn4_imageblock){0};
    if (rn4_pass(e, RN4_BEGIN)) return e->record->error;
    e->imageblock = (rn4_imageblock){(uint32_t)width, (uint32_t)height};
    rn4_append(e->record, (rn4_op){ .code = RN4_IMAGEBLOCK, .imageblock = e->imageblock });
    return e->record->error;
}

static inline rn4_result rn4_sync(rn4_encoder *e, rn4_opcode code, const void *device, void *fence) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (device != e->record->arena->device) return RN4_FOREIGN;
    if (code == RN4_BARRIER ? fence != NULL :
        (!fence || (code != RN4_UPDATE_FENCE && code != RN4_WAIT_FENCE))) return RN4_UNSUPPORTED;
    // In the pinned runtime closing a blit flushes the last copy/fill
    // and orders it before all subsequent passes (blit.rs, encoder.rs).
    // Avoid creating a compute encoder solely to repeat that barrier.
    if (code == RN4_BARRIER && e->blitted && e->pass != RN4_BEGIN) {
        if (e->pass == RN4_BLIT_BEGIN && !rn4_append(e->record, (rn4_op){ .code = RN4_END }))
            return e->record->error;
        e->pass = RN4_END;
        return RN4_OK;
    }
    // The Metal pass spans any number of internal blit/compute transitions.
    // Updating a fence and then waiting for it within that pass can deadlock.
    // Link only updates in the immutable stream, with no extra allocation.
    if (code == RN4_WAIT_FENCE)
        for (const rn4_op *op = e->updates; op; op = op->previous_update)
            if (op->object == fence) return RN4_FENCE_ORDER;
    if (rn4_pass(e, RN4_BEGIN)) return e->record->error;
    const rn4_op *op = rn4_append(e->record, (rn4_op){
        .code = code, .object = fence, .previous_update = e->updates
    });
    if (op && code == RN4_UPDATE_FENCE) e->updates = op;
    return e->record->error;
}
