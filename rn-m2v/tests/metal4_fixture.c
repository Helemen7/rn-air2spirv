// SPDX-License-Identifier: LGPL-3.0-or-later
// Execute the repository's copy_word.ll as native CPU code behind the same
// recorder. Only local object storage is dereferenced. The synthetic GPU
// names have no relation to the process address space.
#include "../plugin/metal4_commands.h"
#include <stdio.h>

extern void copy_word(const uint32_t *, uint32_t *);
#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "fixture:%d: %s\n", __LINE__, #expr); abort(); } } while (0)
typedef struct { uint32_t words[4]; unsigned refs; } storage;
static void retain(void *p) { ((storage *)p)->refs++; }
static void release(void *p) { CHECK(((storage *)p)->refs); ((storage *)p)->refs--; }

typedef struct {
    uint32_t *slot[2];
    unsigned dispatches;
} cpu;
static bool run(void *ctx, const rn4_op *op) {
    cpu *machine = ctx;
    switch (op->code) {
        case RN4_BEGIN: machine->slot[0] = machine->slot[1] = NULL; break;
        case RN4_BIND_BUFFER: {
            storage *buffer = op->object;
            CHECK(buffer && buffer->refs && op->index < 2 && !(op->bind.offset % 4) && op->bind.offset < 16);
            machine->slot[op->index] = &buffer->words[op->bind.offset / 4];
            break;
        }
        case RN4_GROUPS: case RN4_THREADS:
            CHECK(machine->slot[0] && machine->slot[1]);
            copy_word(machine->slot[0], machine->slot[1]);
            machine->dispatches++;
            break;
        case RN4_PIPELINE: case RN4_END: break;
        default: return false;
    }
    return true;
}

int main(void) {
    char device;
    rn4_refs refs = { retain, release };
    storage input = {{0xa5a51234, 0xc0de5678, 0x76000033, 0}, 0}, output = {{0,0,0,0xfeedface}, 0};
    storage pipeline = {0};
    rn4_resource src = { &input, &device, RN4_BUFFER, UINT64_C(0xf000000000000100), 16 };
    rn4_resource dst = { &output, &device, RN4_BUFFER, UINT64_C(0xa000000000000200), 16 };
    rn4_arena arena;
    rn4_table table;
    rn4_record b[2] = {0}, *batch[] = {b, b+1};
    CHECK(!rn4_arena_init(&arena, &device, refs, RN4_DEFAULT_LIMIT));
    CHECK(!rn4_table_init(&table, &device, refs, 1, 2, 0, 0, false));
    const rn4_size one = {1,1,1};
    for (unsigned i = 0; i < 2; i++) {
        rn4_encoder encoder = {0};
        CHECK(!rn4_begin(&b[i], &arena, &device));
        CHECK(!rn4_compute_begin(&encoder, &b[i]));
        CHECK(!rn4_pipeline(&encoder, &device, &pipeline, 64));
        for (unsigned j = i * 2; j < (i ? 3U : 2U); j++) {
            CHECK(!rn4_set(&table, RN4_BUFFER, 0, src.base + 4 * j, false, 0, &src));
            CHECK(!rn4_set(&table, RN4_BUFFER, 1, dst.base + 4 * j, false, 0, &dst));
            CHECK(!rn4_dispatch(&encoder, &table, j == 1, one, one));
        }
        CHECK(!rn4_compute_end(&encoder));
        CHECK(!rn4_seal(&b[i]));
    }
    rn4_table_destroy(&table);
    CHECK(!rn4_claim(batch, 2, &device));
    cpu machine = {0};
    for (unsigned i = 0; i < 2; i++) CHECK(!rn4_replay(&b[i], run, &machine));
    for (unsigned i = 0; i < 2; i++) CHECK(!rn4_finish(&b[i], true));
    CHECK(!rn4_arena_destroy(&arena));
    CHECK(machine.dispatches == 3 && !memcmp(input.words, output.words, 12) && output.words[3] == 0xfeedface);
    CHECK(!input.refs && !output.refs && !pipeline.refs);
    puts("copy_word.ll native CPU replay: a5a51234 c0de5678 76000033, guard feedface intact");
    return 0;
}
