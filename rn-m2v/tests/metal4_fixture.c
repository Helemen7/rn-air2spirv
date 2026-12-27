// SPDX-License-Identifier: LGPL-3.0-or-later
// Execute the repository's copy_word.ll as native CPU code behind the same
// recorder. Only local object storage is dereferenced. The synthetic GPU
// names have no relation to the process address space.
#include "../plugin/metal4_commands.h"
#include <stdio.h>

#ifdef RN4_C_REFERENCE
#define RN4_KERNEL "C reference"
static void copy_word(const uint32_t *in, uint32_t *out) { *out = *in; }
#else
#define RN4_KERNEL "copy_word.ll native"
extern void copy_word(const uint32_t *, uint32_t *);
#endif
#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "fixture:%d: %s\n", __LINE__, #expr); abort(); } } while (0)
typedef struct { uint32_t words[4]; unsigned refs; } storage;
static void retain(void *p) { ((storage *)p)->refs++; }
static void release(void *p) { CHECK(((storage *)p)->refs); ((storage *)p)->refs--; }

typedef struct {
    storage *bound[2];
    uint32_t *slot[2];
    unsigned dispatches;
} cpu;
static bool run(void *ctx, const rn4_op *op) {
    cpu *machine = ctx;
    switch (op->code) {
        case RN4_BEGIN:
            machine->slot[0] = machine->slot[1] = NULL;
            machine->bound[0] = machine->bound[1] = NULL;
            break;
        case RN4_BLIT_BEGIN: break;
        case RN4_COPY: {
            storage *src = op->object, *dst = op->copy.dest;
            CHECK(src->refs && dst->refs && op->length == 4 && !op->copy.from && op->copy.to == 8);
            memcpy(&dst->words[2], &src->words[0], 4);
            break;
        }
        case RN4_FILL: {
            storage *dst = op->object;
            CHECK(dst->refs && op->length == 4 && op->fill.offset == 4);
            memset(&dst->words[1], op->fill.value, 4);
            break;
        }
        case RN4_BUFFER_OFFSET: case RN4_BIND_BUFFER: {
            CHECK(op->index < 2);
            if (op->code == RN4_BIND_BUFFER) machine->bound[op->index] = op->object;
            storage *buffer = machine->bound[op->index];
            CHECK(buffer && buffer->refs && !(op->bind.offset % 4) && op->bind.offset < 16);
            machine->slot[op->index] = &buffer->words[op->bind.offset / 4];
            break;
        }
        case RN4_EXECUTE: case RN4_EXECUTE_RANGE: {
            // Test ICB: three one-word copies, each record selects its
            // destination. The source comes from the inherited table.
            storage *commands = op->object;
            CHECK(commands && commands->refs && machine->slot[0] && machine->bound[1]);
            CHECK(machine->slot[1] == machine->bound[1]->words);
            unsigned first = op->icb.first, count = op->icb.count;
            if (op->code == RN4_EXECUTE_RANGE) {
                storage *range = op->icb.range;
                CHECK(range && range->refs && op->icb.offset == 4);
                first = range->words[1];
                count = range->words[2];
            }
            CHECK(count && count <= 3 && first <= 3 - count);
            for (unsigned i = first; i < first + count; i++) {
                CHECK(commands->words[i] < 3);
                copy_word(machine->slot[0], machine->slot[1] + commands->words[i]);
                machine->dispatches++;
            }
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

static void indirect_fixture(void) {
    char device;
    rn4_refs refs = { retain, release };
    storage program = {{0, 1, 2, 0}, 0}, span = {{UINT32_MAX, 0, 1, 0}, 0};
    storage source = {{0xa5a51234, 0xc0de5678, 0x76000033, 0}, 0}, pipeline = {0};
    storage dest = {{0xdeadbeef, 0, 0, 0xfeedface}, 0};
    rn4_resource src = { &source, &device, RN4_BUFFER, 0x2000, 16 };
    rn4_resource dst = { &dest, &device, RN4_BUFFER, 0x3000, 16 };
    rn4_resource range = { &span, &device, RN4_BUFFER, 0x4000, 12 };
    rn4_icb commands = { &program, &device, 3 };
    rn4_arena arena;
    rn4_table table;
    rn4_record record = {0}, *batch[] = {&record};
    rn4_encoder encoder;
    CHECK(!rn4_arena_init(&arena, &device, refs, RN4_DEFAULT_LIMIT));
    CHECK(!rn4_table_init(&table, &device, refs, 2, 2, 0, 0, false));
    CHECK(!rn4_begin(&record, &arena, &device));
    CHECK(!rn4_compute_begin(&encoder, &record));
    CHECK(!rn4_pipeline(&encoder, &device, &pipeline, 64));
    CHECK(!rn4_set(&table, RN4_BUFFER, 0, src.base + 4, false, 0, &src));
    CHECK(!rn4_set(&table, RN4_BUFFER, 1, dst.base, false, 0, &dst));
    CHECK(!rn4_execute(&encoder, &table, commands, 1, 1, false, NULL, 0));
    CHECK(!rn4_set(&table, RN4_BUFFER, 0, src.base + 8, false, 0, &src));
    CHECK(!rn4_execute(&encoder, &table, commands, 0, 0, true, &range, range.base + 4));
    CHECK(!rn4_compute_end(&encoder));
    CHECK(!rn4_seal(&record));
    rn4_table_destroy(&table);
    // The bindings were captured at execute. The contents of the range
    // buffer are consumed later by the backend, never by the recorder.
    span.words[1] = 2;
    CHECK(!rn4_claim(batch, 1, &device));
    cpu machine = {0};
    CHECK(!rn4_replay(&record, run, &machine));
    CHECK(!rn4_finish(&record, true));
    CHECK(!rn4_arena_destroy(&arena));
    CHECK(!program.refs && !span.refs && !source.refs && !dest.refs && !pipeline.refs);
    const uint32_t expected[] = {0xdeadbeef, 0xc0de5678, 0x76000033, 0xfeedface};
    CHECK(machine.dispatches == 2 && !memcmp(dest.words, expected, sizeof(expected)));
    puts(RN4_KERNEL " ICB CPU model: late range read, two snapshots, both guards intact");
}

int main(void) {
    indirect_fixture();
    char device;
    rn4_refs refs = { retain, release };
    storage input = {{0xa5a51234, 0xc0de5678, 0x76000033, 0}, 0}, output = {{0,0,0,0xfeedface}, 0};
    storage pipeline = {0}, scratch = {0};
    rn4_resource tmp = { &scratch, &device, RN4_BUFFER, 0, 16 };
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
            if (j == 1) {
                CHECK(!rn4_copy(&encoder, &dst, 0, &tmp, 8, 4));
                CHECK(!rn4_fill(&encoder, &tmp, 4, 4, 0x33));
                CHECK(!rn4_fill(&encoder, &dst, 4, 4, 0));
                CHECK(!rn4_dispatch(&encoder, &table, true, one, one));
            }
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
    CHECK(machine.dispatches == 4 && !memcmp(input.words, output.words, 12) && output.words[3] == 0xfeedface);
    CHECK(scratch.words[2] == input.words[0] && scratch.words[1] == 0x33333333);
    CHECK(!input.refs && !output.refs && !pipeline.refs && !scratch.refs);
    puts(RN4_KERNEL " CPU replay: a5a51234 c0de5678 76000033, guard feedface intact");
    return 0;
}
