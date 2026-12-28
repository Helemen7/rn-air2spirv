// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#include "metal4_resources.h"

// A queue lock serializes these calls. Consecutive waits precede exactly the
// same future work. The pinned Event and SharedEvent timelines never decrease.
// No event value is sampled on the CPU. Every signal also carries the waits.
enum { RN4_MAX_WAITS = 32 };
typedef struct { void *event; uint64_t value, revision; } rn4_wait;
typedef struct {
    const void *device;
    rn4_refs refs;
    size_t count;
    uint64_t revision;
    rn4_wait items[RN4_MAX_WAITS];
} rn4_waits;

static inline rn4_result rn4_wait_add(rn4_waits *waits, const void *device, void *event, uint64_t value) {
    if (!event || !device || device != waits->device) return RN4_FOREIGN;
    for (size_t i = 0; i < waits->count; i++) {
        rn4_wait *entry = &waits->items[i];
        if (entry->event == event) {
            if (value <= entry->value) return RN4_OK;
            if (waits->revision == UINT64_MAX) return RN4_CAPACITY;
            entry->value = value;
            entry->revision = ++waits->revision;
            return RN4_OK;
        }
    }
    if (waits->count == RN4_MAX_WAITS || waits->revision == UINT64_MAX) return RN4_CAPACITY;
    waits->refs.retain(event);
    waits->items[waits->count++] = (rn4_wait){event, value, ++waits->revision};
    return RN4_OK;
}

typedef bool (*rn4_emit_wait)(void *, void *, uint64_t);

// Encoding and consuming are separate: a later dispatch can still fail.
// The next accepted commit must then inherit the entire wait prefix.
static inline rn4_result rn4_wait_encode(const rn4_waits *waits, rn4_emit_wait emit, void *context) {
    for (size_t i = 0; i < waits->count; i++) {
        const rn4_wait *entry = &waits->items[i];
        if (!emit(context, entry->event, entry->value)) return RN4_BACKEND;
    }
    return RN4_OK;
}

// Until a scheduled handler confirms that the queue accepted the prefix,
// another batch must carry it too: commit alone can still fail to schedule.
// Keep newer waits, including a raised value on an existing event. Return
// the removed references to release after leaving the queue lock.
static inline size_t rn4_wait_scheduled(rn4_waits *waits, uint64_t through,
                                         void *removed[RN4_MAX_WAITS]) {
    size_t left = 0, n = 0;
    for (size_t i = 0; i < waits->count; i++) {
        rn4_wait entry = waits->items[i];
        if (entry.revision <= through) removed[n++] = entry.event;
        else waits->items[left++] = entry;
    }
    if (n) memset(waits->items + left, 0, n * sizeof(*waits->items));
    waits->count = left;
    return n;
}

static inline void rn4_wait_clear(rn4_waits *waits) {
    while (waits->count) {
        rn4_wait *entry = &waits->items[--waits->count];
        void *event = entry->event;
        *entry = (rn4_wait){0};
        waits->refs.release(event);
    }
}
