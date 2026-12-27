// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared by the Objective-C adapter and the no-device tests. One writer per
// allocator. Each recording is externally serialized, as are claims across
// queues of the same device. Retirements may race another recording or reset.
#pragma once

#include "metal4_resources.h"
#include <pthread.h>
#include <stdatomic.h>

typedef enum {
    RN4_BEGIN, RN4_PIPELINE, RN4_BIND_BUFFER, RN4_BIND_TEXTURE, RN4_BIND_SAMPLER,
    RN4_GROUPS, RN4_THREADS, RN4_INDIRECT, RN4_MEMORY, RN4_BARRIER,
    RN4_UPDATE_FENCE, RN4_WAIT_FENCE, RN4_END
} rn4_opcode;

typedef struct {
    rn4_opcode code;
    uint32_t index;
    void *object;
    union {
        struct { uint64_t offset, stride; } bind;
        struct { uint32_t grid[3], group[3]; } direct;
        struct { uint64_t offset; uint32_t group[3]; } indirect;
        uint32_t bytes;
    };
} rn4_op;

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
    const rn4_op *bound[RN4_SLOTS];
    bool dispatched;
} rn4_encoder;

static inline rn4_result rn4_compute_begin(rn4_encoder *e, rn4_record *r) {
    if (r->phase != RN4_OPEN) return RN4_STATE;
    if (!rn4_append(r, (rn4_op){ .code = RN4_BEGIN })) return r->error;
    r->phase = RN4_ENCODING;
    *e = (rn4_encoder){ .record = r };
    return RN4_OK;
}

static inline rn4_result rn4_check(const rn4_encoder *e) {
    if (!e->record || e->record->phase != RN4_ENCODING) return RN4_STATE;
    return e->record->error;
}

static inline rn4_result rn4_compute_end(rn4_encoder *e) {
    rn4_record *r = e->record;
    if (!r || r->phase != RN4_ENCODING) return RN4_STATE;
    rn4_append(r, (rn4_op){ .code = RN4_END });
    r->phase = RN4_OPEN;
    e->record = NULL;
    return r->error;
}

static inline rn4_result rn4_pipeline(rn4_encoder *e, const void *device, void *object, uint64_t max_threads) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (device != e->record->arena->device || !object) return RN4_FOREIGN;
    if (!max_threads || max_threads > UINT32_MAX) return RN4_RANGE;
    if (e->pipeline != object) {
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
            if (!old || b.object != old->object || b.offset != old->bind.offset ||
                b.stride != old->bind.stride) {
                rn4_op op = { .code = kind == RN4_BUFFER ? RN4_BIND_BUFFER :
                                      kind == RN4_TEXTURE ? RN4_BIND_TEXTURE : RN4_BIND_SAMPLER,
                              .object = b.object, .index = i, .bind = { b.offset, b.stride } };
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

static inline rn4_result rn4_threadgroup_memory(rn4_encoder *e, uint64_t index, uint64_t bytes,
                                                uint64_t limit) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (index >= RN4_BUFFERS || bytes > UINT32_MAX || bytes > limit || (bytes & 15)) return RN4_RANGE;
    rn4_append(e->record, (rn4_op){ .code = RN4_MEMORY, .index = (uint32_t)index, .bytes = (uint32_t)bytes });
    return e->record->error;
}

static inline rn4_result rn4_sync(rn4_encoder *e, rn4_opcode code, const void *device, void *fence) {
    rn4_result check = rn4_check(e);
    if (check) return check;
    if (device != e->record->arena->device) return RN4_FOREIGN;
    if (code == RN4_BARRIER ? fence != NULL :
        (!fence || (code != RN4_UPDATE_FENCE && code != RN4_WAIT_FENCE))) return RN4_UNSUPPORTED;
    rn4_append(e->record, (rn4_op){ .code = code, .object = fence });
    return e->record->error;
}
