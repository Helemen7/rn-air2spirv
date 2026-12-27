// SPDX-License-Identifier: LGPL-3.0-or-later
// Metal 4 scalar names are never host pointers. Only a live, typed publication
// on the table's device may supply an object. The bridge serializes each index.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef enum {
    RN4_OK, RN4_RANGE, RN4_ALIGNMENT, RN4_FOREIGN, RN4_STALE, RN4_UNSUPPORTED,
    RN4_STATE, RN4_BUSY, RN4_CAPACITY, RN4_DUPLICATE, RN4_BACKEND
} rn4_result;

static inline const char *rn4_reason(rn4_result result) {
    switch (result) {
        case RN4_OK: return "success";
        case RN4_RANGE: return "index, size or GPU address outside supported range";
        case RN4_ALIGNMENT: return "unaligned GPU address or offset";
        case RN4_FOREIGN: return "wrong device or resource type";
        case RN4_STALE: return "unknown, expired or ambiguous GPU name";
        case RN4_UNSUPPORTED: return "unsupported Metal 4 operation";
        case RN4_STATE: return "invalid command state";
        case RN4_BUSY: return "allocator still in use";
        case RN4_CAPACITY: return "command memory or resource limit reached";
        case RN4_DUPLICATE: return "duplicate command buffer";
        case RN4_BACKEND: return "backend refused command";
    }
    return "unknown Metal 4 error";
}

enum { RN4_BUFFERS = 31, RN4_TEXTURES = 128, RN4_SAMPLERS = 16,
       RN4_SLOTS = RN4_BUFFERS + RN4_TEXTURES + RN4_SAMPLERS,
       RN4_WORDS = (RN4_SLOTS + 63) / 64, RN4_MAX_NAMES = 65536 };
typedef enum { RN4_BUFFER, RN4_TEXTURE, RN4_SAMPLER, RN4_KINDS } rn4_kind;

// The cookie is a zeroing-weak cell owned by the publisher. Removing the cell
// and resolving it use the same lock, including during object destruction.
typedef struct {
    uint64_t base, length;
    void *cookie;
    rn4_kind kind;
} rn4_name;

typedef struct {
    rn4_name *items;
    size_t count, capacity;
} rn4_index;

static inline void rn4_index_destroy(rn4_index *index) {
    free(index->items);
    *index = (rn4_index){0};
}

static inline size_t rn4_lower_bound(const rn4_index *index, rn4_kind kind, uint64_t base) {
    size_t lo = 0, hi = index->count;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        const rn4_name *p = &index->items[mid];
        if (p->kind < kind || (p->kind == kind && p->base < base)) lo = mid + 1;
        else hi = mid;
    }
    return lo;
}

static inline rn4_result rn4_publish(rn4_index *index, rn4_name name) {
    if ((unsigned)name.kind >= RN4_KINDS || !name.cookie || !name.base || !name.length ||
        name.length - 1 > UINT64_MAX - name.base ||
        (name.kind != RN4_BUFFER && name.length != 1)) return RN4_RANGE;
    size_t at = rn4_lower_bound(index, name.kind, name.base);
    // No guessed winner for overlapping placements. The bridge disables
    // resolution on an index it could not populate without ambiguity.
    if (at && index->items[at - 1].kind == name.kind &&
        name.base - index->items[at - 1].base < index->items[at - 1].length) return RN4_DUPLICATE;
    if (at < index->count && index->items[at].kind == name.kind &&
        index->items[at].base - name.base < name.length) return RN4_DUPLICATE;
    if (index->count == index->capacity) {
        if (index->capacity == RN4_MAX_NAMES) return RN4_CAPACITY;
        size_t n = index->capacity ? index->capacity * 2 : 16;
        rn4_name *p = realloc(index->items, n * sizeof(*p));
        if (!p) return RN4_CAPACITY;
        index->items = p;
        index->capacity = n;
    }
    memmove(index->items + at + 1, index->items + at, (index->count - at) * sizeof(name));
    index->items[at] = name;
    index->count++;
    return RN4_OK;
}

static inline void rn4_unpublish(rn4_index *index, rn4_name name) {
    size_t at = rn4_lower_bound(index, name.kind, name.base);
    if (at == index->count) return;
    rn4_name *item = index->items + at;
    if (item->kind != name.kind || item->base != name.base || item->cookie != name.cookie) return;
    index->count--;
    memmove(item, item + 1, (index->count - at) * sizeof(*item));
}

static inline const rn4_name *rn4_lookup(const rn4_index *index, rn4_kind kind, uint64_t value) {
    if (!value) return NULL;
    size_t at = rn4_lower_bound(index, kind, value);
    if (at < index->count && index->items[at].kind == kind && index->items[at].base == value)
        return index->items + at;
    if (!at) return NULL;
    const rn4_name *p = index->items + at - 1;
    return p->kind == kind && value - p->base < p->length ? p : NULL;
}

typedef struct {
    void (*retain)(void *);
    void (*release)(void *);
} rn4_refs;

typedef struct {
    void *object;
    const void *device;
    rn4_kind kind;
    uint64_t base, length;
} rn4_resource;

typedef struct {
    void *object;
    uint64_t offset, stride;
} rn4_binding;

static inline rn4_result rn4_resolve(const void *device, rn4_kind kind, uint64_t value,
                                     uint64_t bytes, const rn4_resource *resource,
                                     rn4_binding *out) {
    if (!value || !resource || !resource->object || !resource->base) return RN4_STALE;
    if (!device || resource->device != device || resource->kind != kind) return RN4_FOREIGN;
    if (kind == RN4_BUFFER) {
        if (!bytes || !resource->length || resource->length - 1 > UINT64_MAX - resource->base ||
            value < resource->base || bytes > resource->length ||
            value - resource->base > resource->length - bytes) return RN4_RANGE;
        if ((value | resource->base) & 3) return RN4_ALIGNMENT;
    } else if (value != resource->base || (kind != RN4_TEXTURE && kind != RN4_SAMPLER)) {
        return RN4_STALE;
    }
    *out = (rn4_binding){ resource->object, value - resource->base, 0 };
    return RN4_OK;
}

typedef struct {
    const void *device;
    rn4_refs refs;
    uint64_t serial, version;
    uint64_t active[RN4_WORDS];
    uint16_t counts[RN4_KINDS];
    bool strides;
    rn4_binding *slots[RN4_KINDS];
} rn4_table;

// The serial distinguishes two different tables even if malloc reused an
// address. Version zero is reserved for a permanently uncached table.
static inline rn4_result rn4_table_init(rn4_table *t, const void *device, rn4_refs refs,
                                        uint64_t serial, uint64_t buffers, uint64_t textures,
                                        uint64_t samplers, bool strides) {
    if (!device || !refs.retain || !refs.release || !serial) return RN4_STATE;
    if (buffers > RN4_BUFFERS || textures > RN4_TEXTURES || samplers > RN4_SAMPLERS) return RN4_RANGE;
    size_t count = (size_t)(buffers + textures + samplers);
    rn4_binding *slots = count ? calloc(count, sizeof(*slots)) : NULL;
    if (count && !slots) return RN4_CAPACITY;
    *t = (rn4_table){
        .device = device, .refs = refs, .serial = serial, .version = 1,
        .counts = { (uint16_t)buffers, (uint16_t)textures, (uint16_t)samplers },
        .strides = strides, .slots = { slots, slots ? slots + buffers : NULL,
                                       slots ? slots + buffers + textures : NULL }
    };
    return RN4_OK;
}

static inline void rn4_table_destroy(rn4_table *t) {
    for (unsigned k = 0; k < RN4_KINDS; k++)
        for (unsigned i = 0; i < t->counts[k]; i++)
            if (t->slots[k][i].object) t->refs.release(t->slots[k][i].object);
    free(t->slots[0]);
    *t = (rn4_table){0};
}

static inline unsigned rn4_slot(rn4_kind kind, unsigned index) {
    return index + (kind == RN4_BUFFER ? 0 : kind == RN4_TEXTURE ? RN4_BUFFERS : RN4_BUFFERS + RN4_TEXTURES);
}

// A failed setter never erases a valid slot. Zero is the explicit unbind.
// Keep the object behind a successful lookup, never re-resolve a number at
// replay time (slot reuse, rebind and release must not redirect a dispatch).
static inline rn4_result rn4_set(rn4_table *t, rn4_kind kind, uint64_t index, uint64_t value,
                                 bool with_stride, uint64_t stride, const rn4_resource *resource) {
    if ((unsigned)kind >= RN4_KINDS || index >= t->counts[kind]) return RN4_RANGE;
    if (with_stride && (!t->strides || kind != RN4_BUFFER)) return RN4_UNSUPPORTED;
    if ((!with_stride && stride) || (stride > UINT32_MAX && stride != UINT64_MAX)) return RN4_RANGE;
    rn4_binding next = {0};
    if (value) {
        rn4_result r = rn4_resolve(t->device, kind, value, 4, resource, &next);
        if (r != RN4_OK) return r;
        next.stride = stride;
    }
    rn4_binding *slot = &t->slots[kind][index];
    if (slot->object == next.object && slot->offset == next.offset && slot->stride == next.stride)
        return RN4_OK;
    void *old = slot->object;
    if (next.object && next.object != old) t->refs.retain(next.object);
    *slot = next;
    unsigned bit = rn4_slot(kind, (unsigned)index);
    uint64_t mask = UINT64_C(1) << (bit % 64);
    if (next.object) t->active[bit / 64] |= mask;
    else t->active[bit / 64] &= ~mask;
    if (t->version) t->version++;
    if (old && next.object != old) t->refs.release(old);
    return RN4_OK;
}
