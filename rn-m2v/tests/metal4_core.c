// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the actual recorder with object lifetimes and a strict command sink.
// No shader execution, Metal framework, loader, device, or GPU address access.
#include "../plugin/metal4_blit.h"
#include "../plugin/metal4_waits.h"
#include <stdio.h>

#define CHECK(test) do { if (!(test)) { fprintf(stderr, "metal4:%d: %s\n", __LINE__, #test); abort(); } } while (0)
#define OK(expr) CHECK((expr) == RN4_OK)

static char device, foreign;
static const rn4_size one = {1, 1, 1};
typedef struct { atomic_int count; } object;
static void hold(void *p) { CHECK(atomic_fetch_add(&((object *)p)->count, 1) > 0); }
static void drop(void *p) { CHECK(atomic_fetch_sub(&((object *)p)->count, 1) > 0); }
static const rn4_refs refs = { hold, drop };

static void names(void) {
    rn4_index index = {0};
    char cells[1001];
    rn4_name name = { UINT64_MAX, 2, cells, RN4_BUFFER };
    CHECK(rn4_publish(&index, name) == RN4_RANGE);
    name.length = 1;
    OK(rn4_publish(&index, name));
    CHECK(rn4_lookup(&index, RN4_BUFFER, UINT64_MAX)->cookie == cells);
    rn4_unpublish(&index, name);
    for (unsigned n = 0; n < 1000; n++) {
        unsigned i = (n * 137) % 1000;
        OK(rn4_publish(&index, (rn4_name){ 16 * i + 16, 12, &cells[i], RN4_BUFFER }));
    }
    OK(rn4_publish(&index, (rn4_name){ 16, 1, cells + 2, RN4_TEXTURE }));
    OK(rn4_publish(&index, (rn4_name){ 16, 1, cells + 3, RN4_SAMPLER }));
    CHECK(!rn4_lookup(&index, RN4_BUFFER, 0));
    CHECK(!rn4_lookup(&index, RN4_BUFFER, 15));
    CHECK(!rn4_lookup(&index, RN4_SAMPLER, 17));
    CHECK(rn4_lookup(&index, RN4_TEXTURE, 16)->cookie == cells + 2);
    CHECK(rn4_lookup(&index, RN4_SAMPLER, 16)->cookie == cells + 3);
    rn4_name overlap = { 26, 8, cells+1, RN4_BUFFER };
    rn4_name duplicate = { 16, 4, cells+2, RN4_BUFFER };
    OK(rn4_publish(&index, overlap));
    OK(rn4_publish(&index, duplicate));
    CHECK(!rn4_lookup(&index, RN4_BUFFER, 16));
    CHECK(!rn4_lookup(&index, RN4_BUFFER, 19));
    CHECK(rn4_lookup(&index, RN4_BUFFER, 20)->cookie == cells);
    CHECK(!rn4_lookup(&index, RN4_BUFFER, 26));
    CHECK(rn4_lookup(&index, RN4_BUFFER, 29)->cookie == cells + 1);
    CHECK(!rn4_lookup(&index, RN4_BUFFER, 32));
    rn4_unpublish(&index, duplicate);
    rn4_unpublish(&index, overlap);
    CHECK(rn4_lookup(&index, RN4_BUFFER, 26)->cookie == cells);
    CHECK(!rn4_lookup(&index, RN4_BUFFER, 29));
    for (unsigned i = 0; i < 1000; i++) {
        uint64_t base = 16 * i + 16;
        CHECK(rn4_lookup(&index, RN4_BUFFER, base + 11)->cookie == &cells[i]);
        CHECK(!rn4_lookup(&index, RN4_BUFFER, base + 12));
        rn4_name old = *rn4_lookup(&index, RN4_BUFFER, base);
        rn4_unpublish(&index, old);
        CHECK(!rn4_lookup(&index, RN4_BUFFER, base));
        OK(rn4_publish(&index, (rn4_name){ base, 4, &cells[i+1], RN4_BUFFER }));
        rn4_unpublish(&index, old); // delayed destruction must not remove its successor
        CHECK(rn4_lookup(&index, RN4_BUFFER, base)->cookie == &cells[i+1]);
    }
    rn4_index_destroy(&index);
}

static void name_reuse(void) {
    rn4_index catalog = {0};
    char cells[6];
    rn4_name input = { 0x1000, 4096, cells, RN4_BUFFER };
    rn4_name output = { 0x2000, 4096, cells+1, RN4_BUFFER };
    rn4_name overlap = { 0x1ff8, 16, cells+2, RN4_BUFFER };
    OK(rn4_publish(&catalog, output));
    OK(rn4_publish(&catalog, input));
    for (unsigned off = 0; off < 4096; off += 4) {
        CHECK(rn4_lookup(&catalog, RN4_BUFFER, input.base + off)->cookie == cells);
        CHECK(rn4_lookup(&catalog, RN4_BUFFER, output.base + off)->cookie == cells+1);
    }
    CHECK(catalog.recent[0] && catalog.recent[1]);
    OK(rn4_publish(&catalog, overlap));
    CHECK(!catalog.recent[0] && !catalog.recent[1]);
    // Unique hits near the start/end still may not cache either whole
    // interval: the last and first words of the two ranges now overlap.
    CHECK(rn4_lookup(&catalog, RN4_BUFFER, input.base)->cookie == cells);
    CHECK(rn4_lookup(&catalog, RN4_BUFFER, 0x2fff)->cookie == cells+1);
    CHECK(!rn4_lookup(&catalog, RN4_BUFFER, 0x1ffc));
    CHECK(!rn4_lookup(&catalog, RN4_BUFFER, 0x2000));
    CHECK(!catalog.recent[0] && !catalog.recent[1]);
    rn4_unpublish(&catalog, overlap);
    CHECK(rn4_lookup(&catalog, RN4_BUFFER, 0x2000)->cookie == cells+1);
    rn4_unpublish(&catalog, output);
    CHECK(!rn4_lookup(&catalog, RN4_BUFFER, 0x2000));
    output.cookie = cells+3;
    OK(rn4_publish(&catalog, output));
    CHECK(rn4_lookup(&catalog, RN4_BUFFER, 0x2000)->cookie == cells+3);
    OK(rn4_publish(&catalog, (rn4_name){0x2000, 1, cells+4, RN4_TEXTURE}));
    OK(rn4_publish(&catalog, (rn4_name){0x2000, 1, cells+5, RN4_SAMPLER}));
    CHECK(rn4_lookup(&catalog, RN4_BUFFER, 0x2000)->cookie == cells+3);
    CHECK(rn4_lookup(&catalog, RN4_TEXTURE, 0x2000)->cookie == cells+4);
    CHECK(rn4_lookup(&catalog, RN4_SAMPLER, 0x2000)->cookie == cells+5);
    CHECK(!rn4_lookup(&catalog, RN4_KINDS, 0x2000));
    rn4_index_destroy(&catalog);
}

static void slots(void) {
    rn4_table t = {0};
    CHECK(rn4_table_init(&t, &device, refs, 1, 32, 0, 0, false) == RN4_RANGE);
    CHECK(rn4_table_init(&t, &device, refs, 1, 0, 129, 0, false) == RN4_RANGE);
    CHECK(rn4_table_init(&t, &device, refs, 1, 0, 0, UINT64_MAX, false) == RN4_RANGE);
    OK(rn4_table_init(&t, &device, refs, 1, 0, 0, 0, false));
    CHECK(rn4_set(&t, RN4_BUFFER, 0, 0, false, 0, NULL) == RN4_RANGE);
    rn4_table_destroy(&t);
    OK(rn4_table_init(&t, &device, refs, 2, 31, 128, 16, false));
    object buf = {1}, tex = {1}, samp = {1};
    rn4_resource b = { &buf, &device, RN4_BUFFER, 0x1000, 32 };
    rn4_resource x = { &tex, &device, RN4_TEXTURE, UINT64_MAX, 1 };
    rn4_resource s = { &samp, &device, RN4_SAMPLER, 0x9911, 1 };
    CHECK(rn4_set(&t, RN4_BUFFER, 30, 0x1000, true, 8, &b) == RN4_UNSUPPORTED);
    CHECK(rn4_set(&t, RN4_TEXTURE, 127, 1, false, 0, &s) == RN4_FOREIGN);
    CHECK(rn4_set(&t, RN4_SAMPLER, 16, 0, false, 0, NULL) == RN4_RANGE);
    CHECK(rn4_set(&t, RN4_TEXTURE, 128, 0, false, 0, NULL) == RN4_RANGE);
    CHECK(rn4_set(&t, RN4_BUFFER, UINT64_MAX, 0, false, 0, NULL) == RN4_RANGE);
    CHECK(rn4_set(&t, RN4_SAMPLER, 0, 1, false, 0, &s) == RN4_STALE);
    OK(rn4_set(&t, RN4_TEXTURE, 127, UINT64_MAX, false, 0, &x));
    OK(rn4_set(&t, RN4_SAMPLER, 15, 0x9911, false, 0, &s));
    OK(rn4_set(&t, RN4_BUFFER, 30, 0x101c, false, 0, &b));
    uint64_t version = t.version;
    OK(rn4_set(&t, RN4_BUFFER, 30, 0x101c, false, 0, &b));
    CHECK(rn4_set(&t, RN4_BUFFER, 30, 0x1001, false, 0, &b) == RN4_ALIGNMENT);
    CHECK(rn4_set(&t, RN4_BUFFER, 30, 0x1020, false, 0, &b) == RN4_RANGE);
    CHECK(rn4_set(&t, RN4_BUFFER, 30, 0xffc, false, 0, &b) == RN4_RANGE);
    CHECK(rn4_set(&t, RN4_BUFFER, 30, 0x1004, false, 0, NULL) == RN4_STALE);
    b.device = &foreign;
    CHECK(rn4_set(&t, RN4_BUFFER, 30, 0x1004, false, 0, &b) == RN4_FOREIGN);
    b.device = &device;
    b.base = UINT64_MAX - 3;
    CHECK(rn4_set(&t, RN4_BUFFER, 30, b.base, false, 0, &b) == RN4_RANGE);
    CHECK(t.version == version && t.slots[RN4_BUFFER][30].offset == 28);
    CHECK(buf.count == 2 && tex.count == 2 && samp.count == 2);
    void *displaced = &buf;
    CHECK(rn4_replace(&t, RN4_BUFFER, 31, 0, false, 0, NULL, &displaced) == RN4_RANGE);
    CHECK(!displaced && t.slots[RN4_BUFFER][30].object == &buf);
    OK(rn4_replace(&t, RN4_BUFFER, 30, 0, false, 0, NULL, &displaced));
    CHECK(!t.slots[RN4_BUFFER][30].object && buf.count == 2 && displaced == &buf);
    t.refs.release(displaced);
    CHECK(buf.count == 1);
    rn4_table_destroy(&t);
    CHECK(tex.count == 1 && samp.count == 1);
}

typedef struct {
    rn4_op ops[256];
    size_t count, refuse;
} sink;
static bool emit(void *context, const rn4_op *op) {
    sink *s = context;
    CHECK(s->count < 256);
    if (s->refuse && s->count + 1 == s->refuse) return false;
    if (op->object) CHECK(((object *)op->object)->count > 0);
    object *extra = rn4_second_object(op);
    if (extra) CHECK(extra->count > 0);
    s->ops[s->count++] = *op;
    return true;
}

static void snapshots(void) {
    rn4_arena a;
    rn4_record r = {0};
    rn4_encoder e = {0};
    rn4_table t, small;
    object buf = {1}, next = {1}, tex = {1}, sampler = {1}, pipeline = {1}, fence = {1};
    rn4_resource b = { &buf, &device, RN4_BUFFER, 0x1000, 64 };
    rn4_resource x = { &tex, &device, RN4_TEXTURE, 0x8765, 1 };
    rn4_resource s = { &sampler, &device, RN4_SAMPLER, 0x4321, 1 };
    OK(rn4_arena_init(&a, &device, refs, RN4_DEFAULT_LIMIT));
    OK(rn4_table_init(&t, &device, refs, 1, 2, 128, 16, true));
    OK(rn4_table_init(&small, &device, refs, 2, 1, 0, 0, true));
    OK(rn4_begin(&r, &a, &device));
    OK(rn4_compute_begin(&e, &r));
    CHECK(rn4_dispatch(&e, &t, false, one, one) == RN4_STATE);
    CHECK(rn4_pipeline(&e, &foreign, &pipeline, 256) == RN4_FOREIGN);
    OK(rn4_pipeline(&e, &device, &pipeline, 256));
    OK(rn4_pipeline(&e, &device, &pipeline, 256));
    CHECK(rn4_dispatch(&e, &t, false, one, (rn4_size){256, 2, 1}) == RN4_RANGE);
    CHECK(rn4_dispatch(&e, &t, true, (rn4_size){1, 1, UINT64_MAX}, one) == RN4_RANGE);
    CHECK(rn4_dispatch(&e, &t, false, (rn4_size){1, UINT32_MAX, 1}, (rn4_size){1, 2, 1}) == RN4_RANGE);
    CHECK(rn4_dispatch(&e, &t, false, one, (rn4_size){0, 1, 1}) == RN4_RANGE);
    CHECK(rn4_set(&t, RN4_BUFFER, 0, b.base, true, UINT64_MAX-1, &b) == RN4_RANGE);
    OK(rn4_set(&t, RN4_BUFFER, 0, b.base + 4, true, 16, &b));
    OK(rn4_set(&t, RN4_TEXTURE, 127, x.base, false, 0, &x));
    OK(rn4_set(&t, RN4_SAMPLER, 15, s.base, false, 0, &s));
    OK(rn4_dispatch(&e, &t, false, one, one));
    OK(rn4_dispatch(&e, &t, true, (rn4_size){17, 2, 1}, (rn4_size){4, 1, 1}));
    // A plain bind clears an earlier stride. The previous command must keep it.
    OK(rn4_set(&t, RN4_BUFFER, 0, b.base + 4, false, 0, &b));
    OK(rn4_dispatch(&e, &t, true, one, one));
    OK(rn4_set(&small, RN4_BUFFER, 0, b.base + 4, false, 0, &b));
    OK(rn4_dispatch(&e, &small, true, one, one));
    CHECK(rn4_dispatch_indirect(&e, &small, &b, 0x1038, one) == RN4_RANGE);
    CHECK(rn4_dispatch_indirect(&e, &small, &b, 0x1002, one) == RN4_ALIGNMENT);
    OK(rn4_dispatch_indirect(&e, &small, &b, 0x1034, one));
    b.object = &next;
    OK(rn4_set(&small, RN4_BUFFER, 0, b.base + 4, false, 0, &b));
    OK(rn4_dispatch(&e, &small, false, one, one));
    OK(rn4_dispatch(&e, NULL, true, one, one));
    CHECK(rn4_threadgroup_memory(&e, 0, 7, 4096) == RN4_RANGE);
    OK(rn4_threadgroup_memory(&e, 0, 32, 4096));
    CHECK(rn4_sync(&e, RN4_WAIT_FENCE, &foreign, &fence) == RN4_FOREIGN);
    OK(rn4_sync(&e, RN4_UPDATE_FENCE, &device, &fence));
    CHECK(rn4_sync(&e, RN4_WAIT_FENCE, &device, &fence) == RN4_FENCE_ORDER);
    OK(rn4_compute_end(&e));
    OK(rn4_compute_begin(&e, &r));
    OK(rn4_sync(&e, RN4_WAIT_FENCE, &device, &fence));
    OK(rn4_sync(&e, RN4_UPDATE_FENCE, &device, &fence));
    OK(rn4_sync(&e, RN4_BARRIER, &device, NULL));
    OK(rn4_compute_end(&e));
    CHECK(rn4_compute_end(&e) == RN4_STATE);
    OK(rn4_seal(&r));
    rn4_record *batch[] = { &r };
    OK(rn4_claim(batch, 1, &device));
    rn4_table_destroy(&t);
    rn4_table_destroy(&small);
    drop(&buf); drop(&tex); drop(&sampler); drop(&pipeline); drop(&next); drop(&fence);
    sink out = {0};
    OK(rn4_replay(&r, emit, &out));
    const rn4_opcode expected[] = { RN4_BEGIN, RN4_PIPELINE, RN4_BIND_BUFFER, RN4_BIND_TEXTURE,
        RN4_BIND_SAMPLER, RN4_GROUPS, RN4_THREADS, RN4_BUFFER_OFFSET, RN4_THREADS, RN4_BIND_TEXTURE,
        RN4_BIND_SAMPLER, RN4_THREADS, RN4_INDIRECT, RN4_BIND_BUFFER, RN4_GROUPS, RN4_BIND_BUFFER,
        RN4_THREADS, RN4_MEMORY, RN4_UPDATE_FENCE, RN4_END, RN4_BEGIN, RN4_WAIT_FENCE,
        RN4_UPDATE_FENCE, RN4_BARRIER, RN4_END };
    CHECK(out.count == sizeof(expected)/sizeof(*expected));
    for (size_t i = 0; i < out.count; i++) CHECK(out.ops[i].code == expected[i]);
    CHECK(out.ops[2].object == &buf && out.ops[2].bind.offset == 4 && out.ops[2].bind.stride == 16);
    CHECK(out.ops[3].index == 127 && out.ops[4].index == 15);
    CHECK(out.ops[6].direct.grid[0] == 17 && out.ops[6].direct.group[0] == 4);
    CHECK(!out.ops[7].object && out.ops[7].bind.object == &buf && out.ops[7].bind.offset == 4);
    CHECK(!out.ops[7].bind.stride && !out.ops[9].object && !out.ops[10].object);
    CHECK(out.ops[12].indirect.offset == 52 && out.ops[13].object == &next && !out.ops[15].object);
    OK(rn4_finish(&r, true));
    CHECK(!buf.count && !next.count && !tex.count && !sampler.count && !pipeline.count && !fence.count);
    OK(rn4_arena_destroy(&a));
}

static void execute_ranges(void) {
    rn4_arena a;
    rn4_record r = {0};
    rn4_table t;
    rn4_encoder e;
    object icb = {1}, words = {1}, values = {1}, pipeline = {1};
    rn4_resource bound = { &values, &device, RN4_BUFFER, 0x1000, 32 };
    rn4_resource range = { &words, &device, RN4_BUFFER, 0x9000, 12 };
    rn4_icb commands = { &icb, &device, 16 };
    OK(rn4_arena_init(&a, &device, refs, RN4_DEFAULT_LIMIT));
    OK(rn4_table_init(&t, &device, refs, 7, 1, 0, 0, false));
    OK(rn4_set(&t, RN4_BUFFER, 0, bound.base, false, 0, &bound));
    OK(rn4_begin(&r, &a, &device));
    OK(rn4_compute_begin(&e, &r));
    commands.device = &foreign;
    CHECK(rn4_execute(&e, &t, commands, 4, 12, false, NULL, 0) == RN4_FOREIGN);
    commands.device = &device;
    commands.size = UINT64_MAX;
    CHECK(rn4_execute(&e, &t, commands, 4, 12, false, NULL, 0) == RN4_RANGE);
    commands.size = 16;
    CHECK(rn4_execute(&e, &t, commands, UINT64_MAX, 1, false, NULL, 0) == RN4_RANGE);
    CHECK(rn4_execute(&e, &t, commands, 0, UINT64_MAX, false, NULL, 0) == RN4_RANGE);
    CHECK(rn4_execute(&e, &t, commands, 5, 12, false, NULL, 0) == RN4_RANGE);
    CHECK(rn4_execute(&e, &t, commands, 0, 0, false, NULL, 0) == RN4_RANGE);
    CHECK(rn4_execute(&e, &t, commands, 0, 0, true, NULL, 1) == RN4_STALE);
    CHECK(rn4_execute(&e, &t, commands, 0, 0, true, &range, range.base+2) == RN4_ALIGNMENT);
    CHECK(rn4_execute(&e, &t, commands, 0, 0, true, &range, range.base+8) == RN4_RANGE);
    CHECK(rn4_execute(&e, &t, commands, 0, 1, true, &range, range.base) == RN4_RANGE);
    range.device = &foreign;
    CHECK(rn4_execute(&e, &t, commands, 0, 0, true, &range, range.base) == RN4_FOREIGN);
    range.device = &device;
    CHECK(!r.count && !e.dispatched && !a.allocated);
    // A noninheriting ICB can supply its own PSOs. No fake PSO required.
    OK(rn4_execute(&e, &t, commands, 4, 12, false, NULL, 0));
    OK(rn4_pipeline(&e, &device, &pipeline, 32));
    OK(rn4_set(&t, RN4_BUFFER, 0, bound.base+4, false, 0, &bound));
    OK(rn4_execute(&e, &t, commands, 0, 0, true, &range, range.base+4));
    OK(rn4_dispatch(&e, &t, true, one, one));
    CHECK(e.dispatched && !e.blitted);
    OK(rn4_compute_end(&e));
    OK(rn4_seal(&r));
    rn4_table_destroy(&t);
    drop(&values); drop(&icb); drop(&words); drop(&pipeline);
    CHECK(values.count == 1 && icb.count == 2 && words.count == 1);
    OK(rn4_claim((rn4_record *[]){&r}, 1, &device));
    sink out = {0};
    OK(rn4_replay(&r, emit, &out));
    CHECK(out.count == 8 && out.ops[1].code == RN4_BIND_BUFFER);
    CHECK(out.ops[2].code == RN4_EXECUTE && out.ops[2].object == &icb);
    CHECK(out.ops[2].icb.first == 4 && out.ops[2].icb.count == 12);
    CHECK(out.ops[4].code == RN4_BUFFER_OFFSET && out.ops[4].bind.offset == 4);
    CHECK(out.ops[5].code == RN4_EXECUTE_RANGE && out.ops[5].object == &icb);
    CHECK(out.ops[5].icb.range == &words && out.ops[5].icb.offset == 4);
    CHECK(out.ops[6].code == RN4_THREADS && out.ops[7].code == RN4_END);
    OK(rn4_finish(&r, true));
    CHECK(!icb.count && !values.count && !words.count && !pipeline.count);
    OK(rn4_arena_destroy(&a));
    puts("Metal 4 ICB: explicit and indirect ranges, execute snapshots and retirement passed");
}

static void fence_order(void) {
    object buffer = {1}, first = {1}, other = {1};
    rn4_resource resource = {&buffer, &device, RN4_BUFFER, 0x1000, 8};
    rn4_arena arena;
    rn4_record r = {0};
    rn4_encoder e = {0};
    OK(rn4_arena_init(&arena, &device, refs, RN4_DEFAULT_LIMIT));
    OK(rn4_begin(&r, &arena, &device));
    OK(rn4_compute_begin(&e, &r));
    OK(rn4_sync(&e, RN4_UPDATE_FENCE, &device, &first));
    OK(rn4_sync(&e, RN4_WAIT_FENCE, &device, &other));
    for (unsigned n = 0; n < RN4_PAGE_OPS; n++) OK(rn4_sync(&e, RN4_UPDATE_FENCE, &device, &other));
    OK(rn4_fill(&e, &resource, 0, 4, 123));
    size_t before = r.count;
    CHECK(rn4_sync(&e, RN4_WAIT_FENCE, &device, &other) == RN4_FENCE_ORDER);
    CHECK(rn4_sync(&e, RN4_WAIT_FENCE, &device, &first) == RN4_FENCE_ORDER);
    CHECK(r.count == before);
    OK(rn4_finish(&r, false));
    CHECK(first.count == 1 && other.count == 1 && buffer.count == 1);
    OK(rn4_arena_destroy(&arena));
}

static void mixed_passes(void) {
    rn4_arena a;
    rn4_record r = {0};
    rn4_encoder e = {0};
    rn4_table table;
    object pipeline = {1}, supply = {1}, result = {1};
    rn4_resource in = {&supply, &device, RN4_BUFFER, 0x1000, 64};
    rn4_resource out = {&result, &device, RN4_BUFFER, 0x2000, 64};
    OK(rn4_arena_init(&a, &device, refs, RN4_DEFAULT_LIMIT));
    OK(rn4_table_init(&table, &device, refs, 1, 1, 0, 0, false));
    OK(rn4_set(&table, RN4_BUFFER, 0, in.base, false, 0, &in));
    OK(rn4_begin(&r, &a, &device));
    OK(rn4_compute_begin(&e, &r));
    CHECK(rn4_copy(&e, &in, 2, &in, 6, 8) == RN4_RANGE);
    CHECK(rn4_copy(&e, &in, UINT64_MAX, &out, 0, 1) == RN4_RANGE);
    CHECK(rn4_copy(&e, &in, 0, &out, 0, UINT64_MAX) == RN4_RANGE);
    CHECK(rn4_copy(&e, &in, 0, &out, 63, 2) == RN4_RANGE);
    CHECK(rn4_fill(&e, &out, UINT64_MAX, 4, 0) == RN4_RANGE);
    CHECK(rn4_fill(&e, &out, 0, 0, 42) == RN4_RANGE);
    out.device = &foreign;
    CHECK(rn4_fill(&e, &out, 1, 1, 0) == RN4_FOREIGN);
    CHECK(rn4_copy(&e, &in, 1, &out, 2, 4) == RN4_FOREIGN);
    out.device = &device;
    CHECK(!r.count && !e.dispatched && !e.blitted);
    OK(rn4_fill(&e, &out, 0, 64, 0xa5));
    CHECK(e.blitted && !e.dispatched);
    OK(rn4_pipeline(&e, &device, &pipeline, 64));
    CHECK(rn4_imageblock_size(&e, 0, 1) == RN4_RANGE);
    CHECK(rn4_imageblock_size(&e, 4, 7) == RN4_RANGE);
    CHECK(rn4_imageblock_size(&e, 64, 32) == RN4_RANGE);
    CHECK(rn4_imageblock_size(&e, UINT64_MAX, UINT64_MAX) == RN4_RANGE);
    OK(rn4_imageblock_size(&e, 32, 32));
    OK(rn4_imageblock_size(&e, 32, 32));
    OK(rn4_threadgroup_memory(&e, 2, 128, 1024));
    OK(rn4_dispatch(&e, &table, false, one, one));
    OK(rn4_copy(&e, &in, 12, &out, 4, 4));
    OK(rn4_fill(&e, &out, 8, 4, 0xcc));
    OK(rn4_copy(&e, &out, 4, &out, 8, 4));
    OK(rn4_sync(&e, RN4_BARRIER, &device, NULL));
    OK(rn4_sync(&e, RN4_BARRIER, &device, NULL));
    OK(rn4_dispatch(&e, &table, true, one, one));
    CHECK(e.blitted && e.dispatched);
    OK(rn4_compute_end(&e));
    OK(rn4_seal(&r));
    rn4_table_destroy(&table);
    OK(rn4_claim((rn4_record *[]){&r}, 1, &device));
    drop(&supply); drop(&result); drop(&pipeline);
    sink output = {0};
    OK(rn4_replay(&r, emit, &output));
    const rn4_opcode expected[] = { RN4_BLIT_BEGIN, RN4_FILL, RN4_END,
        RN4_BEGIN, RN4_PIPELINE, RN4_IMAGEBLOCK, RN4_MEMORY, RN4_BIND_BUFFER, RN4_GROUPS, RN4_END,
        RN4_BLIT_BEGIN, RN4_COPY, RN4_FILL, RN4_COPY, RN4_END,
        RN4_BEGIN, RN4_PIPELINE, RN4_IMAGEBLOCK, RN4_MEMORY, RN4_BIND_BUFFER, RN4_THREADS, RN4_END };
    CHECK(output.count == sizeof(expected)/sizeof(*expected));
    for (size_t i = 0; i < output.count; i++) CHECK(output.ops[i].code == expected[i]);
    CHECK(output.ops[11].copy.dest == &result && output.ops[11].copy.to == 4 && output.ops[11].length == 4);
    CHECK(output.ops[12].fill.value == 0xcc && output.ops[18].bytes == 128 && output.ops[18].index == 2);
    CHECK(output.ops[17].imageblock.width == 32 && output.ops[17].imageblock.height == 32);
    CHECK(output.ops[19].object == &supply && result.count > 0);
    OK(rn4_finish(&r, true));
    CHECK(!pipeline.count && !supply.count && !result.count);
    OK(rn4_arena_destroy(&a));
}

static void texture_transfers(void) {
    object source = {1}, dest = {1}, buffer = {1};
    rn4_image src = {&source, &device, 4, 4, 3, 70, 4}, dst = {&dest, &device, 4, 4, 3, 70, 4};
    rn4_resource b = {&buffer, &device, RN4_BUFFER, 0, 80};
    rn4_place base = {0}, part = {0,0,{1,2,0}}, mip = {.level = 1};
    rn4_size all = {4,4,1}, section = {2,2,1};
    rn4_arena a;
    rn4_record r = {0};
    rn4_encoder e = {0};
    OK(rn4_arena_init(&a, &device, refs, RN4_DEFAULT_LIMIT));
    OK(rn4_begin(&r, &a, &device));
    OK(rn4_compute_begin(&e, &r));
    CHECK(rn4_linear(&e, RN4_UPLOAD, &b, 8, 20, 0, &src, base, all, 0) == RN4_RANGE);
    CHECK(rn4_linear(&e, RN4_UPLOAD, &b, 0, 12, 0, &src, base, all, 0) == RN4_RANGE);
    CHECK(rn4_linear(&e, RN4_UPLOAD, &b, 1, 16, 0, &src, base, all, 0) == RN4_ALIGNMENT);
    CHECK(rn4_linear(&e, RN4_UPLOAD, &b, 0, 17, 0, &src, base, all, 0) == RN4_ALIGNMENT);
    CHECK(rn4_linear(&e, RN4_DOWNLOAD, &b, 0, 16, 63, &src, base, all, 0) == RN4_RANGE);
    CHECK(rn4_linear(&e, RN4_DOWNLOAD, &b, 0, 16, 0, &src, base, all, 1) == RN4_UNSUPPORTED);
    CHECK(rn4_linear(&e, RN4_DOWNLOAD, &b, 0, UINT64_MAX, 0, &src, base, all, 0) == RN4_RANGE);
    CHECK(rn4_linear(&e, RN4_UPLOAD, &b, UINT64_MAX, 16, 0, &src, base, all, 0) == RN4_RANGE);
    CHECK(rn4_linear(&e, RN4_UPLOAD, &b, 0, 16, 0, &src, mip, all, 0) == RN4_RANGE);
    CHECK(rn4_image_copy(&e, &src, base, &src, base, NULL, 1, 3, true) == RN4_UNSUPPORTED);
    CHECK(rn4_image_copy(&e, &src, base, &dst, part, &all, 1, 1, false) == RN4_RANGE);
    CHECK(rn4_image_copy(&e, &src, base, &dst, base, NULL, 1, UINT64_MAX, false) == RN4_RANGE);
    CHECK(rn4_image_copy(&e, &src, base, &dst, mip, NULL, 1, 1, false) == RN4_RANGE);
    CHECK(rn4_image_copy(&e, &src, base, &dst, base, NULL, 2, 1, false) == RN4_RANGE);
    CHECK(rn4_image_copy(&e, &src, base, &dst, base, NULL, 1, 1, true) == RN4_RANGE);
    rn4_place bad[] = { {.level = UINT64_MAX}, {.slice = 1}, {.origin = {0,0,1}},
                        {.origin = {UINT64_MAX,0,0}}, {.origin = {0,UINT64_MAX,0}} };
    for (unsigned i = 0; i < sizeof(bad)/sizeof(*bad); i++) {
        CHECK(rn4_image_copy(&e, &src, bad[i], &dst, base, &section, 1, 1, false) == RN4_RANGE);
        CHECK(rn4_linear(&e, RN4_DOWNLOAD, &b, 0, 8, 0, &src, bad[i], section, 0) == RN4_RANGE);
    }
    dst.device = &foreign;
    CHECK(rn4_image_copy(&e, &src, base, &dst, base, NULL, 1, 3, true) == RN4_FOREIGN);
    CHECK(rn4_mipmap(&e, &dst) == RN4_FOREIGN);
    dst.device = &device;
    dst.format++;
    CHECK(rn4_image_copy(&e, &src, base, &dst, base, NULL, 1, 3, true) == RN4_UNSUPPORTED);
    dst.format--;
    dst.levels = 1;
    CHECK(rn4_mipmap(&e, &dst) == RN4_RANGE);
    dst.levels = 4;
    CHECK(rn4_mipmap(&e, &dst) == RN4_RANGE);
    dst.levels = 3;
    dst.texel = 0;
    CHECK(rn4_mipmap(&e, &dst) == RN4_UNSUPPORTED);
    dst.texel = 4;
    CHECK(!r.count && !e.blitted && a.allocated == 0);
    // The public barriers must separate transfers but should never need
    // an empty compute pass. Compare this stream with the unbroken one.
    OK(rn4_linear(&e, RN4_UPLOAD, &b, 4, 20, 0, &src, base, all, 0));
    OK(rn4_sync(&e, RN4_BARRIER, &device, NULL));
    OK(rn4_mipmap(&e, &src));
    OK(rn4_sync(&e, RN4_BARRIER, &device, NULL));
    OK(rn4_image_copy(&e, &src, base, &dst, base, NULL, 1, 3, true));
    OK(rn4_sync(&e, RN4_BARRIER, &device, NULL));
    OK(rn4_linear(&e, RN4_DOWNLOAD, &b, 0, 16, 0, &dst, base, all, 0));
    OK(rn4_compute_end(&e));
    OK(rn4_seal(&r));
    OK(rn4_claim((rn4_record *[]){&r}, 1, &device));
    sink separated = {0};
    OK(rn4_replay(&r, emit, &separated));
    const rn4_opcode transfers[] = { RN4_UPLOAD, RN4_MIPMAP, RN4_IMAGE_COPY, RN4_DOWNLOAD };
    CHECK(separated.count == 12);
    for (unsigned i = 0; i < 4; i++) {
        CHECK(separated.ops[3*i].code == RN4_BLIT_BEGIN);
        CHECK(separated.ops[3*i+1].code == transfers[i]);
        CHECK(separated.ops[3*i+2].code == RN4_END);
    }
    OK(rn4_finish(&r, true));
    CHECK(buffer.count == 1 && source.count == 1 && dest.count == 1);
    OK(rn4_reset(&a));
    OK(rn4_begin(&r, &a, &device));
    OK(rn4_compute_begin(&e, &r));
    // Offset 4 + three 20-byte rows + the last 16 payload bytes = exactly 80.
    OK(rn4_linear(&e, RN4_UPLOAD, &b, 4, 20, 80, &src, base, all, 0));
    OK(rn4_mipmap(&e, &src));
    OK(rn4_image_copy(&e, &src, base, &dst, base, NULL, 1, 3, true));
    OK(rn4_image_copy(&e, &src, mip, &dst, mip, NULL, 1, 2, false));
    OK(rn4_image_copy(&e, &src, part, &dst, mip, &section, 1, 1, false));
    OK(rn4_linear(&e, RN4_DOWNLOAD, &b, 64, 8, 0, &dst, mip, section, 0));
    OK(rn4_compute_end(&e));
    OK(rn4_seal(&r));
    OK(rn4_claim((rn4_record *[]){&r}, 1, &device));
    drop(&buffer); drop(&source); drop(&dest);
    CHECK(buffer.count == 2 && source.count == 5 && dest.count == 4);
    sink s = {0};
    OK(rn4_replay(&r, emit, &s));
    CHECK(s.count == 8 && s.ops[0].code == RN4_BLIT_BEGIN && s.ops[7].code == RN4_END);
    CHECK(s.ops[1].code == RN4_UPLOAD && s.ops[1].linear.row == 20 && s.ops[1].linear.offset == 4);
    CHECK(s.ops[2].code == RN4_MIPMAP && s.ops[2].object == &source);
    CHECK(s.ops[3].code == RN4_IMAGE_COPY && s.ops[3].whole && s.ops[3].region.dest == &dest);
    CHECK(s.ops[4].region.levels == 2 && s.ops[4].region.src == 1 && !s.ops[4].whole);
    CHECK(s.ops[5].region.x == 1 && s.ops[5].region.y == 2 && s.ops[5].region.dst == 1);
    CHECK(s.ops[6].code == RN4_DOWNLOAD && s.ops[6].linear.texture == &dest && s.ops[6].index == 1);
    OK(rn4_finish(&r, true));
    CHECK(!buffer.count && !source.count && !dest.count);
    OK(rn4_arena_destroy(&a));
}

static void make_record(rn4_record *r, rn4_arena *a, object *p, unsigned n) {
    rn4_encoder e = {0};
    OK(rn4_begin(r, a, a->device));
    OK(rn4_compute_begin(&e, r));
    OK(rn4_pipeline(&e, a->device, p, 64));
    for (unsigned i = 0; i < n; i++) OK(rn4_dispatch(&e, NULL, false, one, one));
    OK(rn4_compute_end(&e));
    OK(rn4_seal(r));
}

static void lifecycle(void) {
    rn4_arena a, other;
    object p = {1};
    rn4_record r = {0}, r2 = {0}, r3 = {0};
    rn4_record *batch[] = { &r, &r2 };
    rn4_encoder e = {0};
    CHECK(rn4_arena_init(&a, &device, refs, sizeof(rn4_page) - 1) == RN4_RANGE);
    OK(rn4_arena_init(&a, &device, refs, sizeof(rn4_page) * 2));
    OK(rn4_arena_init(&other, &foreign, refs, RN4_DEFAULT_LIMIT));
    CHECK(rn4_begin(&r, &a, &foreign) == RN4_FOREIGN);
    CHECK(rn4_seal(&r) == RN4_STATE);
    OK(rn4_begin(&r, &a, &device));
    CHECK(rn4_begin(&r2, &a, &device) == RN4_BUSY);
    CHECK(rn4_reset(&a) == RN4_BUSY);
    CHECK(rn4_claim(batch, 1, &device) == RN4_STATE);
    OK(rn4_compute_begin(&e, &r));
    CHECK(rn4_compute_begin(&e, &r) == RN4_STATE);
    CHECK(rn4_seal(&r) == RN4_STATE);
    OK(rn4_finish(&r, false));
    OK(rn4_reset(&a));
    make_record(&r, &a, &p, 60);
    CHECK(rn4_reset(&a) == RN4_BUSY);
    CHECK(rn4_claim(batch, 2, &device) == RN4_STATE);
    CHECK(r.phase == RN4_SEALED);
    make_record(&r2, &a, &p, 2);
    make_record(&r3, &other, &p, 2);
    CHECK(rn4_claim(NULL, 1, &device) == RN4_RANGE);
    CHECK(rn4_claim(batch, 0, &device) == RN4_RANGE);
    CHECK(rn4_claim(batch, SIZE_MAX, &device) == RN4_RANGE);
    CHECK(rn4_claim((rn4_record *[]){&r, &r}, 2, &device) == RN4_DUPLICATE);
    CHECK(rn4_claim((rn4_record *[]){&r, &r3}, 2, &device) == RN4_FOREIGN);
    CHECK(r.phase == RN4_SEALED && r3.phase == RN4_SEALED);
    OK(rn4_finish(&r3, false));
    OK(rn4_claim(batch, 2, &device));
    CHECK(rn4_claim(batch, 2, &device) == RN4_STATE);
    CHECK(rn4_finish(&r, false) == RN4_STATE && rn4_reset(&a) == RN4_BUSY);
    sink out = { .refuse = 66 };
    OK(rn4_replay(&r, emit, &out));
    CHECK(out.count == 63);
    CHECK(rn4_replay(&r2, emit, &out) == RN4_BACKEND && out.count == 65);
    // An unsuccessful batch also owns its objects up to the error callback.
    OK(rn4_finish(&r, true));
    CHECK(rn4_reset(&a) == RN4_BUSY && p.count == 2);
    make_record(&r3, &a, &p, 3);
    OK(rn4_finish(&r2, true));
    CHECK(rn4_finish(&r2, true) == RN4_STATE);
    CHECK(rn4_arena_destroy(&a) == RN4_BUSY);
    OK(rn4_finish(&r3, false));
    OK(rn4_reset(&a));
    CHECK(p.count == 1 && a.allocations == 2 && a.allocated == 2 * sizeof(rn4_page));
    OK(rn4_begin(&r, &a, &device));
    OK(rn4_compute_begin(&e, &r));
    OK(rn4_pipeline(&e, &device, &p, 32));
    for (unsigned n = 0; n < 2 * RN4_PAGE_OPS - 2; n++)
        OK(rn4_dispatch(&e, NULL, true, one, one));
    CHECK(rn4_dispatch(&e, NULL, true, one, one) == RN4_CAPACITY);
    CHECK(rn4_compute_end(&e) == RN4_CAPACITY && rn4_seal(&r) == RN4_CAPACITY);
    CHECK(rn4_claim(batch, 1, &device) == RN4_STATE);
    OK(rn4_finish(&r, false));
    OK(rn4_reset(&a));
    for (unsigned n = 0; n < 5000; n++) {
        make_record(&r, &a, &p, n % 121);
        OK(rn4_claim(batch, 1, &device));
        OK(rn4_finish(&r, true));
        OK(rn4_reset(&a));
    }
    CHECK(p.count == 1 && a.allocations == 2 && a.allocated == a.limit);
    OK(rn4_arena_destroy(&a));
    OK(rn4_arena_destroy(&other));
}

static void default_limits(void) {
    // Exercise the actual production ceilings, not just tiny test arenas.
    rn4_index catalog = {0};
    static char cells[RN4_MAX_NAMES+1];
    for (unsigned i = 1; i <= RN4_MAX_NAMES; i++)
        OK(rn4_publish(&catalog, (rn4_name){ i, 1, cells + i, RN4_TEXTURE }));
    rn4_name extra = { RN4_MAX_NAMES+1, 1, cells, RN4_TEXTURE };
    CHECK(rn4_publish(&catalog, extra) == RN4_CAPACITY);
    CHECK(rn4_lookup(&catalog, RN4_TEXTURE, RN4_MAX_NAMES)->cookie == cells + RN4_MAX_NAMES);
    rn4_unpublish(&catalog, (rn4_name){ 1, 1, cells + 1, RN4_TEXTURE });
    OK(rn4_publish(&catalog, extra));
    CHECK(!rn4_lookup(&catalog, RN4_TEXTURE, 1));
    CHECK(rn4_lookup(&catalog, RN4_TEXTURE, extra.base)->cookie == cells);
    rn4_index_destroy(&catalog);

    rn4_arena a;
    rn4_record records[RN4_MAX_BATCH] = {0}, *batch[RN4_MAX_BATCH+1];
    rn4_encoder e;
    object p = {1};
    OK(rn4_arena_init(&a, &device, refs, RN4_DEFAULT_LIMIT));
    const size_t pages = RN4_DEFAULT_LIMIT / sizeof(rn4_page);
    OK(rn4_begin(records, &a, &device));
    OK(rn4_compute_begin(&e, records));
    OK(rn4_pipeline(&e, &device, &p, 32));
    for (size_t i = 2; i < pages * RN4_PAGE_OPS; i++)
        OK(rn4_dispatch(&e, NULL, true, one, one));
    CHECK(rn4_compute_end(&e) == RN4_CAPACITY); // even the final END did not fit
    CHECK(a.allocations == pages && a.allocated == pages * sizeof(rn4_page));
    CHECK(a.allocated <= RN4_DEFAULT_LIMIT && rn4_seal(records) == RN4_CAPACITY);
    OK(rn4_finish(records, false));
    OK(rn4_reset(&a));
    for (unsigned i = 0; i < RN4_MAX_BATCH; i++) {
        batch[i] = records+i;
        make_record(batch[i], &a, &p, i+1);
    }
    batch[RN4_MAX_BATCH] = records;
    CHECK(rn4_claim(batch, RN4_MAX_BATCH+1, &device) == RN4_RANGE);
    batch[RN4_MAX_BATCH-1] = records;
    CHECK(rn4_claim(batch, RN4_MAX_BATCH, &device) == RN4_DUPLICATE);
    batch[RN4_MAX_BATCH-1] = records + RN4_MAX_BATCH-1;
    OK(rn4_claim(batch, RN4_MAX_BATCH, &device));
    for (unsigned i = RN4_MAX_BATCH; i; i--) {
        CHECK(rn4_reset(&a) == RN4_BUSY);
        OK(rn4_finish(batch[i-1], true));
    }
    OK(rn4_reset(&a));
    CHECK(a.allocations == pages && p.count == 1);
    printf("Metal 4 limits: %u live names, %u records, %zu / %u page bytes, full reset passed\n",
           RN4_MAX_NAMES, RN4_MAX_BATCH, (size_t)a.allocated, RN4_DEFAULT_LIMIT);
    OK(rn4_arena_destroy(&a));
}

typedef struct { rn4_wait seen[RN4_MAX_WAITS]; unsigned n, refuse; } wait_sink;
static bool enqueue_wait(void *ctx, void *event, uint64_t value) {
    wait_sink *w = ctx;
    if (w->refuse && w->n + 1 == w->refuse) return false;
    CHECK(w->n < RN4_MAX_WAITS);
    w->seen[w->n++] = (rn4_wait){event, value, 0};
    return true;
}

static void dependencies(void) {
    object event[RN4_MAX_WAITS+1];
    for (unsigned i = 0; i <= RN4_MAX_WAITS; i++) atomic_init(&event[i].count, 1);
    rn4_waits waits = { .device = &device, .refs = refs };
    CHECK(rn4_wait_add(&waits, &foreign, event, 7) == RN4_FOREIGN);
    CHECK(rn4_wait_add(&waits, &device, NULL, 0) == RN4_FOREIGN);
    for (uint64_t i = 0; i < 1024; i++) OK(rn4_wait_add(&waits, &device, event, i));
    OK(rn4_wait_add(&waits, &device, event + 1, UINT64_MAX));
    OK(rn4_wait_add(&waits, &device, event, 2));
    CHECK(waits.count == 2 && event[0].count == 2 && event[1].count == 2);
    wait_sink log = { .refuse = 2 };
    CHECK(rn4_wait_encode(&waits, enqueue_wait, &log) == RN4_BACKEND);
    CHECK(waits.count == 2 && log.n == 1 && log.seen[0].value == 1023);
    log = (wait_sink){0};
    OK(rn4_wait_encode(&waits, enqueue_wait, &log));
    CHECK(log.n == 2 && log.seen[0].event == event && log.seen[1].event == event+1);
    CHECK(log.seen[1].value == UINT64_MAX);
    // Submit a second command before any schedule confirmation. It must
    // still have the prefix even if the first one never schedules.
    uint64_t first = waits.revision;
    log = (wait_sink){0};
    OK(rn4_wait_encode(&waits, enqueue_wait, &log));
    CHECK(log.n == 2 && log.seen[0].value == 1023);
    OK(rn4_wait_add(&waits, &device, event, 2048));
    OK(rn4_wait_add(&waits, &device, event+2, 1));
    uint64_t second = waits.revision;
    void *removed[RN4_MAX_WAITS];
    CHECK(rn4_wait_scheduled(&waits, first, removed) == 1 && removed[0] == event+1);
    drop(removed[0]);
    CHECK(waits.count == 2 && waits.items[0].event == event && waits.items[0].value == 2048);
    CHECK(waits.items[1].event == event+2);
    CHECK(!rn4_wait_scheduled(&waits, first, removed));
    CHECK(rn4_wait_scheduled(&waits, second, removed) == 2 && !waits.count);
    drop(removed[0]); drop(removed[1]);
    CHECK(event[0].count == 1 && event[1].count == 1 && event[2].count == 1);
    for (unsigned i = 0; i < RN4_MAX_WAITS; i++) OK(rn4_wait_add(&waits, &device, event+i, i));
    CHECK(rn4_wait_add(&waits, &device, event+RN4_MAX_WAITS, 1) == RN4_CAPACITY);
    OK(rn4_wait_add(&waits, &device, event+1, 100));
    CHECK(waits.count == RN4_MAX_WAITS && waits.items[1].value == 100);
    CHECK(!rn4_wait_scheduled(&waits, second, removed)); // stale callback after reuse
    CHECK(rn4_wait_scheduled(&waits, waits.revision, removed) == RN4_MAX_WAITS);
    for (size_t i = 0; i < RN4_MAX_WAITS; i++) drop(removed[i]);
    waits.revision = UINT64_MAX-1;
    OK(rn4_wait_add(&waits, &device, event+RN4_MAX_WAITS, 1));
    CHECK(rn4_wait_add(&waits, &device, event+RN4_MAX_WAITS, 2) == RN4_CAPACITY);
    CHECK(waits.count == 1 && waits.items[0].value == 1);
    rn4_wait_clear(&waits);
    for (unsigned i = 0; i <= RN4_MAX_WAITS; i++) CHECK(event[i].count == 1);
    puts("Metal 4 queue: 1026 consecutive waits -> 2 dependencies, refusal, retry and delayed scheduling passed");
}

int main(void) {
    names(); name_reuse(); slots(); snapshots(); execute_ranges(); fence_order(); mixed_passes(); texture_transfers(); lifecycle();
    default_limits(); dependencies();
    puts("Metal 4 portable: live names, table snapshots, ordered replay, limits and 5000 resets passed");
    return 0;
}
