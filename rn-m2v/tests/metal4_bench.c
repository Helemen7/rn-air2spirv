// SPDX-License-Identifier: LGPL-3.0-or-later
// Compare equivalent CPU command streams. This models an explicit-bind
// Metal 2/3 client using the same portable sink, not driver or GPU timing.
#define _POSIX_C_SOURCE 200809L
#include "../plugin/metal4_commands.h"
#include <inttypes.h>
#include <stdio.h>
#include <time.h>

enum { BATCH = 8, DRAWS = 64, ROUNDS = 2000, WARM = 32, TRIALS = 9 };
enum mode { EXPLICIT, BATCHED, CACHED };
#define REQUIRE(ok) do { if (!(ok)) { fprintf(stderr,"bench:%d: %s\n",__LINE__,#ok); abort(); } } while (0)

static uint64_t now(void) {
    struct timespec ts;
    REQUIRE(clock_gettime(CLOCK_MONOTONIC, &ts) == 0);
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}
static int compare(const void *left, const void *right) {
    uint64_t a = *(const uint64_t *)left, b = *(const uint64_t *)right;
    return (a > b) - (a < b);
}
static char device;
static int owners[6] = {1, 1, 1, 1, 1, 1};
static void hold(void *p) { ++*(int *)p; }
static void drop(void *p) { REQUIRE(--*(int *)p > 0); }
static const rn4_refs refs = { hold, drop };
static const rn4_size one = {1, 1, 1};
typedef struct {
    uint64_t allocations, peak, binds, claims, dispatches;
    void *bindings[4];
} metrics;

static bool check_op(void *context, const rn4_op *op) {
    metrics *m = context;
    switch (op->code) {
        case RN4_BEGIN: memset(m->bindings, 0, sizeof(m->bindings)); break;
        case RN4_BIND_BUFFER: m->bindings[op->index] = op->object; m->binds++; break;
        case RN4_BIND_TEXTURE: m->bindings[2] = op->object; m->binds++; break;
        case RN4_BIND_SAMPLER: m->bindings[3] = op->object; m->binds++; break;
        case RN4_GROUPS:
            REQUIRE(m->bindings[0] == owners && m->bindings[1] == owners + 1 + ((m->dispatches / 16) & 1));
            REQUIRE(m->bindings[2] == owners + 3 && m->bindings[3] == owners + 4);
            m->dispatches++;
            break;
        case RN4_END: case RN4_PIPELINE: break;
        default: return false;
    }
    return true;
}

static void encode(rn4_record *r, rn4_arena *a, rn4_table *table, enum mode mode) {
    rn4_encoder e = {0};
    REQUIRE(!rn4_begin(r, a, &device) && !rn4_compute_begin(&e, r));
    REQUIRE(!rn4_pipeline(&e, &device, owners+5, 32));
    for (unsigned j = 0; j < DRAWS; j++) {
        unsigned output = 1 + ((j / 16) & 1);
        if (mode != CACHED) {
            // Explicit Metal 2/3-style setters at every dispatch. Use the
            // same object ownership, page layout and replay costs in all arms.
            REQUIRE(rn4_append(r, (rn4_op){ .code = RN4_BIND_BUFFER, .object = owners }));
            REQUIRE(rn4_append(r, (rn4_op){ .code = RN4_BIND_BUFFER, .index = 1, .object = owners+output }));
            REQUIRE(rn4_append(r, (rn4_op){ .code = RN4_BIND_TEXTURE, .object = owners+3 }));
            REQUIRE(rn4_append(r, (rn4_op){ .code = RN4_BIND_SAMPLER, .object = owners+4 }));
        } else if (j % 16 == 0) {
            rn4_resource dest = { owners+output, &device, RN4_BUFFER, 1024 * output, 256 };
            REQUIRE(!rn4_set(table, RN4_BUFFER, 1, dest.base, false, 0, &dest));
        }
        REQUIRE(!rn4_dispatch(&e, mode == CACHED ? table : NULL, false, one, one));
    }
    REQUIRE(!rn4_compute_end(&e) && !rn4_seal(r));
}

typedef struct {
    uint64_t allocations, binds, claims, peak;
    uint64_t p50[TRIALS], p95[TRIALS], p99[TRIALS];
} summary;
static void measure(enum mode mode, summary *out, unsigned trial) {
    rn4_arena arenas[BATCH];
    rn4_table table = {0};
    metrics m = {0};
    uint64_t samples[ROUNDS];
    if (mode != EXPLICIT) REQUIRE(!rn4_arena_init(arenas, &device, refs, RN4_DEFAULT_LIMIT));
    if (mode == CACHED) {
        REQUIRE(!rn4_table_init(&table, &device, refs, 1, 2, 1, 1, false));
        const rn4_resource initial[] = {
            {owners, &device, RN4_BUFFER, 0x4000, 256},
            {owners+3, &device, RN4_TEXTURE, 0x1234, 1},
            {owners+4, &device, RN4_SAMPLER, 0x5678, 1}
        };
        for (unsigned k = 0; k < RN4_KINDS; k++)
            REQUIRE(!rn4_set(&table, initial[k].kind, 0, initial[k].base, false, 0, &initial[k]));
    }
    for (int round = -WARM; round < ROUNDS; round++) {
        if (round == 0) m = (metrics){0};
        uint64_t start = now();
        rn4_record records[BATCH] = {0}, *batch[BATCH];
        uint64_t reserved = 0;
        for (unsigned k = 0; k < BATCH; k++) {
            rn4_arena *a = mode == EXPLICIT ? &arenas[k] : arenas;
            if (mode == EXPLICIT) REQUIRE(!rn4_arena_init(a, &device, refs, RN4_DEFAULT_LIMIT));
            batch[k] = &records[k];
            size_t previous = a->allocations;
            encode(batch[k], a, &table, mode);
            m.allocations += a->allocations - previous;
            if (mode == EXPLICIT || k == BATCH - 1) reserved += a->allocated;
        }
        if (reserved > m.peak) m.peak = reserved;
        for (unsigned k = 0; k < BATCH;) {
            unsigned n = mode == EXPLICIT ? 1 : BATCH;
            REQUIRE(!rn4_claim(&batch[k], n, &device));
            for (unsigned j = 0; j < n; j++) REQUIRE(!rn4_replay(batch[k+j], check_op, &m));
            m.claims++;
            k += n;
        }
        for (unsigned k = 0; k < BATCH; k++) {
            REQUIRE(!rn4_finish(batch[k], true));
            if (mode == EXPLICIT) REQUIRE(!rn4_arena_destroy(&arenas[k]));
        }
        if (mode != EXPLICIT) REQUIRE(!rn4_reset(arenas));
        if (round >= 0) samples[round] = now() - start;
    }
    if (mode != EXPLICIT) REQUIRE(!rn4_arena_destroy(arenas));
    rn4_table_destroy(&table);
    for (unsigned i = 0; i < 6; i++) REQUIRE(owners[i] == 1);
    REQUIRE(m.binds == ROUNDS * BATCH * (mode == CACHED ? 7 : 4 * DRAWS));
    REQUIRE(m.dispatches == ROUNDS * BATCH * DRAWS);
    REQUIRE(m.claims == ROUNDS * (mode == EXPLICIT ? BATCH : 1));
    REQUIRE(mode == EXPLICIT ? m.allocations > 0 : m.allocations == 0);
    qsort(samples, ROUNDS, sizeof(*samples), compare);
    if (!trial) {
        out->allocations = m.allocations;
        out->binds = m.binds;
        out->claims = m.claims / ROUNDS;
        out->peak = m.peak;
    }
    REQUIRE(out->allocations == m.allocations && out->binds == m.binds);
    REQUIRE(out->claims == m.claims / ROUNDS && out->peak == m.peak);
    out->p50[trial] = samples[ROUNDS/2-1];
    out->p95[trial] = samples[ROUNDS*95/100-1];
    out->p99[trial] = samples[ROUNDS*99/100-1];
}

static void report(const char *name, summary *s) {
    qsort(s->p50, TRIALS, sizeof(*s->p50), compare);
    qsort(s->p95, TRIALS, sizeof(*s->p95), compare);
    qsort(s->p99, TRIALS, sizeof(*s->p99), compare);
    printf("%-10s %9" PRIu64 " %9" PRIu64 " %5" PRIu64 " %8" PRIu64
           " %9" PRIu64 " %9" PRIu64 " %9" PRIu64 " [%" PRIu64 ",%" PRIu64 "]\n",
           name, s->allocations, s->binds, s->claims, s->peak,
           s->p50[TRIALS/2], s->p95[TRIALS/2], s->p99[TRIALS/2], s->p99[0], s->p99[TRIALS-1]);
}

enum { STREAM_STEPS = 4096 };
typedef struct {
    unsigned full, moves, dispatches;
    void *buffer;
    uint64_t offset;
} stream;

static bool check_stream(void *ctx, const rn4_op *op) {
    stream *s = ctx;
    switch (op->code) {
        case RN4_BEGIN: s->buffer = NULL; break;
        case RN4_BIND_BUFFER:
            s->buffer = op->object;
            s->offset = op->bind.offset;
            s->full++;
            break;
        case RN4_BUFFER_OFFSET:
            REQUIRE(!op->object && s->buffer && op->bind.object == s->buffer);
            s->offset = op->bind.offset;
            s->moves++;
            break;
        case RN4_THREADS:
            REQUIRE(s->buffer == owners && s->offset == 4 * s->dispatches);
            s->dispatches++;
            break;
        case RN4_PIPELINE: case RN4_END: break;
        default: return false;
    }
    return true;
}

// One rolling buffer. Change the offset on every dispatch, then drop the
// table before replay and measure the remaining command-owned references.
static void streaming(bool explicit) {
    rn4_arena a;
    rn4_record record = {0}, *r = &record;
    rn4_table table;
    rn4_encoder e = {0};
    rn4_resource input = {owners, &device, RN4_BUFFER, 0x1000, 4 * STREAM_STEPS};
    REQUIRE(!rn4_arena_init(&a, &device, refs, RN4_DEFAULT_LIMIT));
    REQUIRE(!rn4_table_init(&table, &device, refs, 2, 1, 0, 0, false));
    REQUIRE(!rn4_begin(r, &a, &device) && !rn4_compute_begin(&e, r));
    REQUIRE(!rn4_pipeline(&e, &device, owners+5, 32));
    for (unsigned i = 0; i < STREAM_STEPS; i++) {
        uint64_t offset = 4 * i;
        if (explicit) {
            REQUIRE(rn4_append(r, (rn4_op){ .code = RN4_BIND_BUFFER, .object = owners, .bind.offset = offset }));
        } else {
            REQUIRE(!rn4_set(&table, RN4_BUFFER, 0, input.base + offset, false, 0, &input));
        }
        REQUIRE(!rn4_dispatch(&e, explicit ? NULL : &table, true, one, one));
    }
    REQUIRE(!rn4_compute_end(&e) && !rn4_seal(r));
    rn4_table_destroy(&table);
    REQUIRE(!rn4_claim(&r, 1, &device));
    stream s = {0};
    REQUIRE(!rn4_replay(r, check_stream, &s));
    REQUIRE(s.dispatches == STREAM_STEPS && s.full + s.moves == STREAM_STEPS);
    REQUIRE(s.full == (explicit ? STREAM_STEPS : 1) && owners[0] - 1 == (int)s.full);
    printf("stream %-8s dispatch=%u full=%u offset=%u commandBufferRefs=%d\n",
           explicit ? "explicit" : "table", s.dispatches, s.full, s.moves, owners[0] - 1);
    REQUIRE(!rn4_finish(r, true));
    REQUIRE(owners[0] == 1 && owners[5] == 1);
    REQUIRE(!rn4_arena_destroy(&a));
}

int main(void) {
    printf("CPU model only: %d measured batches x %d records x %d dispatches, %d warmup batches\n",
           ROUNDS, BATCH, DRAWS, WARM);
    printf("Counts per trial. Median percentiles over %d trials with rotating order.\n", TRIALS);
    summary results[3] = {0};
    for (unsigned trial = 0; trial < TRIALS; trial++) {
        for (unsigned j = 0; j < 3; j++) {
            enum mode mode = (enum mode)((j + trial) % 3);
            measure(mode, &results[mode], trial);
        }
    }
    puts("mode       pageAlloc     binds  /batch peakPageB    p50_ns    p95_ns    p99_ns p99_range_ns");
    report("explicit", results+EXPLICIT);
    report("batch", results+BATCHED);
    report("batch+diff", results+CACHED);
    streaming(true); streaming(false);
    return 0;
}
