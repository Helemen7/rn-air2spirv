// SPDX-License-Identifier: LGPL-3.0-or-later
// Differential checks use independent expected state. Seed is fixed.
#include "../plugin/metal4_commands.h"
#include <sched.h>
#include <stdio.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "stress:%d: %s\n", __LINE__, #x); abort(); } } while (0)
#define OK(x) CHECK((x) == RN4_OK)

static uint32_t seed = 0x760033;
static unsigned roll(unsigned n) {
    seed ^= seed << 13;
    seed ^= seed >> 17;
    seed ^= seed << 5;
    return seed % n;
}
static char device;
static atomic_int balance;
static void retain(void *p) { CHECK(p); atomic_fetch_add(&balance, 1); }
static void release(void *p) { CHECK(p); CHECK(atomic_fetch_sub(&balance, 1) > 0); }
static const rn4_refs refs = {retain, release};
static const rn4_size one = {1, 1, 1};

static void intervals(void) {
    enum { N = 128 };
    rn4_index catalog = {0};
    rn4_name intervals[N] = {0};
    for (int step = 0; step < 40000; step++) {
        unsigned i = roll(N);
        if (intervals[i].cookie) {
            rn4_unpublish(&catalog, intervals[i]);
            intervals[i].cookie = NULL;
        } else {
            rn4_kind kind = roll(2) ? RN4_BUFFER : (rn4_kind)roll(3);
            uint64_t length = kind == RN4_BUFFER ? 1 + roll(32) : 1;
            intervals[i] = (rn4_name){1 + roll(512), length, &intervals[i], kind};
            OK(rn4_publish(&catalog, intervals[i]));
        }
        unsigned counts[RN4_KINDS] = {0};
        for (unsigned j = 0; j < N; j++)
            if (intervals[j].cookie) counts[intervals[j].kind]++;
        for (unsigned k = 0; k < RN4_KINDS; k++) CHECK(counts[k] == catalog.by_kind[k]);
        for (unsigned probe = 0; probe < 6; probe++) {
            rn4_kind kind = probe < 4 ? RN4_BUFFER : (rn4_kind)(probe - 3);
            uint64_t value = roll(550);
            unsigned matches = 0;
            void *expected = NULL;
            for (unsigned j = 0; j < N; j++) {
                rn4_name m = intervals[j];
                if (m.cookie && m.kind == kind && value >= m.base && value - m.base < m.length) {
                    matches++;
                    expected = m.cookie;
                }
            }
            const rn4_name *found = rn4_lookup(&catalog, kind, value);
            CHECK(matches == 1 ? found && found->cookie == expected : !found);
        }
    }
    rn4_index_destroy(&catalog);
}

enum { STEPS = 96, TABLES = 3 };
typedef struct { rn4_binding slot[RN4_SLOTS]; } model;
typedef struct {
    model actual;
    const model *expected;
    unsigned next, fills;
    rn4_opcode pass;
    bool pipeline;
} trace;
static bool verify(void *context, const rn4_op *op) {
    trace *t = context;
    unsigned bit = op->index;
    switch (op->code) {
        case RN4_BLIT_BEGIN: case RN4_BEGIN:
            CHECK(t->pass == RN4_END);
            t->pass = op->code;
            t->actual = (model){0};
            t->pipeline = false;
            return true;
        case RN4_PIPELINE:
            CHECK(t->pass == RN4_BEGIN);
            t->pipeline = true;
            return true;
        case RN4_BARRIER: CHECK(t->pass == RN4_BEGIN); return true;
        case RN4_END:
            CHECK(t->pass != RN4_END);
            t->pass = RN4_END;
            return true;
        case RN4_FILL:
            CHECK(t->pass == RN4_BLIT_BEGIN && op->length == 4 && op->fill.value == t->next);
            t->fills++;
            return true;
        case RN4_BIND_BUFFER: break;
        case RN4_BUFFER_OFFSET:
            CHECK(bit < RN4_BUFFERS && !op->object && t->actual.slot[bit].object);
            CHECK(t->actual.slot[bit].object == op->bind.object);
            t->actual.slot[bit].offset = op->bind.offset;
            t->actual.slot[bit].stride = op->bind.stride;
            return true;
        case RN4_BIND_TEXTURE: bit += 31; break;
        case RN4_BIND_SAMPLER: bit += 31 + 128; break;
        case RN4_GROUPS: case RN4_THREADS:
            CHECK(t->pass == RN4_BEGIN && t->pipeline && t->next < STEPS);
            for (unsigned i = 0; i < RN4_SLOTS; i++) {
                rn4_binding a = t->actual.slot[i], b = t->expected[t->next].slot[i];
                CHECK(a.object == b.object && a.offset == b.offset && a.stride == b.stride);
            }
            t->next++;
            return true;
        default: return false;
    }
    CHECK(t->pass == RN4_BEGIN && bit < RN4_SLOTS);
    t->actual.slot[bit] = (rn4_binding){op->object, op->bind.offset, op->bind.stride};
    return true;
}

static void differential(void) {
    static const unsigned capacity[TABLES][3] = { {31,128,16}, {2,3,1}, {21,48,8} };
    static char objects[32];
    rn4_arena arena;
    rn4_table tables[TABLES];
    model states[TABLES] = {0};
    model *expected = calloc(STEPS, sizeof(*expected));
    CHECK(expected);
    OK(rn4_arena_init(&arena, &device, refs, RN4_DEFAULT_LIMIT));
    for (unsigned i = 0; i < TABLES; i++)
        OK(rn4_table_init(&tables[i], &device, refs, 1+i, capacity[i][0], capacity[i][1], capacity[i][2], true));
    tables[1].version = UINT64_MAX-1; // include a rollover without a full 64-bit run
    for (unsigned round = 0; round < 256; round++) {
        rn4_record record = {0};
        rn4_encoder encoder = {0};
        OK(rn4_begin(&record, &arena, &device));
        OK(rn4_compute_begin(&encoder, &record));
        OK(rn4_pipeline(&encoder, &device, objects, 64));
        unsigned selected = 0, fills = 0;
        rn4_resource scratch = { &device, &device, RN4_BUFFER, 0, 4 };
        for (unsigned j = 0; j < STEPS; j++) {
            unsigned k = roll(TABLES), kind = roll(3);
            unsigned index = roll(capacity[k][kind]);
            unsigned slot = index + (kind == 0 ? 0 : kind == 1 ? 31 : 159);
            unsigned id = roll(32);
            bool clear = id == 0;
            uint64_t offset = kind == 0 && !clear ? 4 * roll(64) : 0;
            uint64_t stride = kind == 0 && !clear ? 4 * roll(20) : 0;
            rn4_resource resource = {objects + id, &device, (rn4_kind)kind, (id+1) * 1024, 256};
            OK(rn4_set(&tables[k], (rn4_kind)kind, index, clear ? 0 : resource.base + offset,
                       stride != 0, stride, &resource));
            states[k].slot[slot] = (rn4_binding){clear ? NULL : resource.object, offset, stride};
            if (roll(3) == 0) selected = roll(TABLES+1);
            const rn4_table *table = selected == TABLES ? NULL : &tables[selected];
            // Exercise pass changes with either the same table or a new
            // one. A barrier can close the blit before compute resumes.
            if (roll(5) == 0) {
                OK(rn4_fill(&encoder, &scratch, 0, 4, (uint8_t)j));
                fills++;
            }
            if (roll(3) == 0) OK(rn4_sync(&encoder, RN4_BARRIER, &device, NULL));
            OK(rn4_dispatch(&encoder, table, roll(2) != 0, one, one));
            expected[j] = selected == TABLES ? (model){0} : states[selected];
        }
        OK(rn4_compute_end(&encoder));
        OK(rn4_seal(&record));
        OK(rn4_claim((rn4_record *[]){&record}, 1, &device));
        trace log = { .expected = expected, .pass = RN4_END };
        OK(rn4_replay(&record, verify, &log));
        CHECK(log.next == STEPS && log.pass == RN4_END && log.fills == fills);
        OK(rn4_finish(&record, true));
        OK(rn4_reset(&arena));
    }
    CHECK(!tables[1].version);
    for (unsigned i = 0; i < TABLES; i++) rn4_table_destroy(&tables[i]);
    OK(rn4_arena_destroy(&arena));
    free(expected);
    CHECK(balance == 0);
}

enum { RECORDS = 4096 };
typedef struct {
    rn4_record records[RECORDS];
    atomic_uint published;
    rn4_arena allocator;
} ring;

static bool count_dispatch(void *ctx, const rn4_op *op) {
    if (op->code == RN4_THREADS) (*(unsigned *)ctx)++;
    return true;
}
static void *retire(void *arg) {
    ring *q = arg;
    for (unsigned i = 0; i < RECORDS; i++) {
        while (atomic_load_explicit(&q->published, memory_order_acquire) <= i) sched_yield();
        unsigned count = 0;
        OK(rn4_replay(&q->records[i], count_dispatch, &count));
        CHECK(count == 1 + i % 31);
        CHECK(rn4_reset(&q->allocator) == RN4_BUSY);
        OK(rn4_finish(&q->records[i], true));
    }
    return NULL;
}
static void concurrent_retirement(void) {
    ring *q = calloc(1, sizeof(*q));
    CHECK(q);
    atomic_init(&q->published, 0);
    OK(rn4_arena_init(&q->allocator, &device, refs, RN4_DEFAULT_LIMIT));
    for (unsigned round = 0; round < 4; round++) {
        pthread_t thread;
        atomic_store(&q->published, 0);
        CHECK(!pthread_create(&thread, NULL, retire, q));
        for (unsigned i = 0; i < RECORDS; i++) {
            rn4_record *r = &q->records[i];
            rn4_encoder e = {0};
            OK(rn4_begin(r, &q->allocator, &device));
            OK(rn4_compute_begin(&e, r));
            OK(rn4_pipeline(&e, &device, q, 32));
            for (unsigned j = 0; j <= i % 31; j++) OK(rn4_dispatch(&e, NULL, true, one, one));
            OK(rn4_compute_end(&e));
            OK(rn4_seal(r));
            OK(rn4_claim(&r, 1, &device));
            atomic_store_explicit(&q->published, i+1, memory_order_release);
        }
        CHECK(!pthread_join(thread, NULL));
        CHECK(q->allocator.allocated <= q->allocator.limit && !balance);
        OK(rn4_reset(&q->allocator));
    }
    OK(rn4_arena_destroy(&q->allocator));
    free(q);
}
int main(void) {
    intervals(); differential(); concurrent_retirement();
    puts("Metal 4 stress: 40000 mutations, 240000 typed lookups, 24576 dispatch comparisons, 16384 concurrent retirements passed");
    return 0;
}
