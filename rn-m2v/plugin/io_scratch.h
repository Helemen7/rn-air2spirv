// Optional MTLIOScratchBufferAllocator. Track loans across both execution
// lanes. Acquire and return application storage outside all queue locks.
#pragma once
#include "io_transfer.h"
#include <pthread.h>

typedef struct {
    void *token;
    uint8_t *mapping;
    size_t capacity;
} rn_io_loan;

typedef struct {
    void *context;
    int (*take)(void *, size_t, rn_io_resource *, void **);
    void (*drop)(void *);
    pthread_mutex_t *lock;
    rn_io_loan *active[4]; // at most two slots per lane
} rn_io_pool;

static inline bool rn_io_overlap(const void *a, size_t len, const void *b, size_t size) {
    uintptr_t x = (uintptr_t)a, y = (uintptr_t)b;
    return len && size && (x <= y ? y - x < len : x - y < size);
}

static inline int rn_io_register(rn_io_pool *pool, rn_io_loan *loan) {
    rn_io_loan **free_slot = NULL;
    int rc = 0;
    pthread_mutex_lock(pool->lock);
    for (size_t i = 0; i < sizeof(pool->active)/sizeof(pool->active[0]); i++) {
        rn_io_loan *live = pool->active[i];
        if (!live) free_slot = &pool->active[i];
        else if (rn_io_overlap(loan->mapping, loan->capacity, live->mapping, live->capacity)) {
            rc = EBUSY;
            break;
        }
    }
    if (!free_slot) rc = EBUSY;
    if (!rc) *free_slot = loan;
    pthread_mutex_unlock(pool->lock);
    return rc;
}

static inline void rn_io_return(rn_io_pool *pool, rn_io_loan *loan) {
    pthread_mutex_lock(pool->lock);
    for (size_t i = 0; i < sizeof(pool->active)/sizeof(pool->active[0]); i++)
        if (pool->active[i] == loan) pool->active[i] = NULL;
    pthread_mutex_unlock(pool->lock);
    pool->drop(loan->token);
    *loan = (rn_io_loan){0};
}

static inline int rn_io_borrow(rn_io_pool *pool, rn_m2v_device *device, const rn_io_reader *r,
                               const rn_io_request *ops, size_t n, size_t minimum,
                               rn_io_loan *loan, rn_m2v_buffer **buffer) {
    rn_io_resource b = {0};
    void *token = NULL;
    int rc = pool->take(pool->context, minimum, &b, &token);
    if (!rc && (!token || !b.buffer || b.length < minimum)) rc = EINVAL;
    if (!rc && b.device != device) rc = EXDEV;
    if (!rc && (b.excluded || b.storage != RN_IO_SHARED)) rc = ENOTSUP;
    if (!rc) {
        uint8_t *p = rn_m2v_buffer_contents(b.buffer);
        size_t cap = b.length < RN_IO_CHUNK ? b.length : RN_IO_CHUNK;
        if (!p || cap > UINTPTR_MAX - (uintptr_t)p || !r->writable(p, cap)) rc = EFAULT;
        for (size_t i = 0; i < n && !rc; i += ops[i].run_count) {
            const rn_io_request *op = &ops[i];
            if ((op->kind == RN_IO_BUFFER && b.buffer == op->target.buffer) ||
                (op->mapped && rn_io_overlap(p, cap, op->mapped, op->run_size))) rc = EINVAL;
        }
        if (!rc) {
            *loan = (rn_io_loan){token, p, cap};
            rc = rn_io_register(pool, loan);
        }
    }
    if (rc) {
        if (token) pool->drop(token);
        *loan = (rn_io_loan){0};
    } else {
        *buffer = b.buffer;
    }
    return rc;
}
