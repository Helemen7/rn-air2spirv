// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#include "metal4_resources.h"

// A queue lock serializes these calls. Consecutive waits precede exactly the
// same future work. The pinned Event and SharedEvent timelines never decrease.
// No event value is sampled on the CPU. A signal is always a flush boundary.
enum { RN4_MAX_WAITS = 32 };
typedef struct { void *event; uint64_t value; } rn4_wait;
typedef struct {
    const void *device;
    rn4_refs refs;
    size_t count;
    rn4_wait items[RN4_MAX_WAITS];
} rn4_waits;

static inline rn4_result rn4_wait_add(rn4_waits *waits, const void *device, void *event, uint64_t value) {
    if (!event || !device || device != waits->device) return RN4_FOREIGN;
    for (size_t i = 0; i < waits->count; i++) {
        rn4_wait *entry = &waits->items[i];
        if (entry->event == event) {
            if (value > entry->value) entry->value = value;
            return RN4_OK;
        }
    }
    if (waits->count == RN4_MAX_WAITS) return RN4_CAPACITY;
    waits->refs.retain(event);
    waits->items[waits->count++] = (rn4_wait){event, value};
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

static inline void rn4_wait_clear(rn4_waits *waits) {
    while (waits->count) {
        rn4_wait *entry = &waits->items[--waits->count];
        void *event = entry->event;
        *entry = (rn4_wait){0};
        waits->refs.release(event);
    }
}
