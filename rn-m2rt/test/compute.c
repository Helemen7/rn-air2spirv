// SPDX-License-Identifier: LGPL-3.0-or-later
// Compute, blits and events through rn_m2rt. compute <metallib> [loader [driver]]
#include "../include/rn_m2rt.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>
static int bad;
#define CHECK(c, ...) do { if (!(c)) { bad++; printf("FAIL line %d: ", __LINE__); printf(__VA_ARGS__); printf(" [%s]\n", rn_rt_error()); } } while (0)
#define N 4096u
static int handled;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
static void on_done(void *c) { pthread_mutex_lock(&lock); *(int *)c += 1; pthread_cond_signal(&cond); pthread_mutex_unlock(&lock); }

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    setvbuf(stdout, NULL, _IOLBF, 0);
    FILE *f = fopen(argv[1], "rb");
    if (!f) { perror(argv[1]); return 2; }
    static char lib[1 << 20];
    size_t n = fread(lib, 1, sizeof lib, f);
    fclose(f);
    rn_rt_device *d = rn_rt_device_new(argc > 2 ? argv[2] : NULL, argc > 3 ? argv[3] : NULL, NULL);
    if (!d) { printf("no device: %s\n", rn_rt_error()); return 2; }
    printf("device: %s\n", rn_rt_device_name(d));
    void *vi, *vp, *vd; uint32_t family;
    rn_rt_device_vulkan(d, &vi, &vp, &vd, &family);
    CHECK(vi && vp && vd, "raw handles");
    rn_rt_library *l = rn_rt_library_new(lib, n);
    if (!l) { printf("library: %s\n", rn_rt_error()); return 2; }
    for (uint32_t i = 0; i < rn_rt_library_count(l); i++) { char name[64]; rn_rt_library_name(l, i, name, sizeof name); printf("function %u: %s\n", i, name); }
    CHECK(!rn_rt_library_new("not a library", 13), "garbage accepted as a library");

    uint32_t factor = 3; uint8_t yes = 1;
    rn_rt_constant k[] = {{0, NULL, 0, &factor, 4}, {-1, "negate", 0, &yes, 1}};
    rn_rt_compute_pipeline *scale = rn_rt_compute_pipeline_new(d, l, "scale", k, 1, NULL), *neg = rn_rt_compute_pipeline_new(d, l, "scale", k, 2, NULL);
    rn_rt_compute_pipeline *sum = rn_rt_compute_pipeline_new(d, l, "sum_groups", NULL, 0, NULL), *ptr = rn_rt_compute_pipeline_new(d, l, "through_pointer", NULL, 0, NULL);
    CHECK(scale && neg && sum && ptr, "pipelines");
    if (bad) return 1;
    CHECK(!rn_rt_compute_pipeline_new(d, l, "missing", NULL, 0, NULL), "a function that does not exist");
    uint32_t max, width, mem;
    rn_rt_compute_pipeline_limits(sum, &max, &width, &mem);
    printf("limits: %u threads, width %u, static memory %u\n", max, width, mem);

    rn_rt_queue *q = rn_rt_queue_new(d, 0);
    for (uint32_t storage = 0; storage < 3; storage++) {
        int32_t *in = malloc(N * 4);
        for (uint32_t i = 0; i < N; i++) in[i] = (int)i - 100;
        rn_rt_buffer *src = rn_rt_buffer_new(d, N * 4, storage == 2 ? 0 : storage, in), *a = rn_rt_buffer_new(d, N * 4, storage, NULL);
        rn_rt_buffer *b = rn_rt_buffer_new(d, N * 4, storage, NULL), *back = rn_rt_buffer_new(d, N * 4 + 64, 0, NULL);
        CHECK(src && a && b && back, "buffers, storage %u", storage);
        if (bad) return 1;
        CHECK(!!rn_rt_buffer_contents(a) == (storage != 2), "contents, storage %u", storage);
        if (storage == 1) { ((int *)rn_rt_buffer_contents(src))[7] = 5000; in[7] = 5000; CHECK(rn_rt_buffer_did_modify(src, 28, 4), "didModifyRange"); }
        rn_rt_command_buffer *c = rn_rt_command_buffer_new(q);
        rn_rt_compute_encoder *e = rn_rt_compute_begin(c, 0);
        int add = 11;
        CHECK(rn_rt_compute_set_pipeline(e, scale) && rn_rt_compute_set_buffer(e, src, 0, 0) && rn_rt_compute_set_buffer(e, a, 0, 1) && rn_rt_compute_set_bytes(e, &add, 4, 2), "bind");
        CHECK(rn_rt_compute_dispatch_threads(e, (uint32_t[]){N, 1, 1}, (uint32_t[]){64, 1, 1}), "dispatch 1");
        // The second reads what the first wrote: a serial encoder orders them.
        CHECK(rn_rt_compute_set_pipeline(e, neg) && rn_rt_compute_set_buffer(e, a, 0, 0) && rn_rt_compute_set_buffer(e, b, 0, 1), "bind 2");
        CHECK(rn_rt_compute_dispatch_threadgroups(e, (uint32_t[]){N / 64, 1, 1}, (uint32_t[]){64, 1, 1}), "dispatch 2");
        rn_rt_compute_end(e);
        rn_rt_blit_encoder *t = rn_rt_blit_begin(c);
        CHECK(rn_rt_blit_copy_buffer(t, b, 0, back, 0, N * 4) && rn_rt_blit_fill_buffer(t, back, N * 4, 64, 0xa5), "blit");
        if (storage == 1) CHECK(rn_rt_blit_synchronize_buffer(t, b), "synchronize");
        rn_rt_blit_end(t);
        CHECK(rn_rt_command_buffer_on_completed(c, on_done, &handled), "handler");
        CHECK(rn_rt_command_buffer_commit(c) && rn_rt_command_buffer_wait_completed(c), "commit");
        CHECK(rn_rt_command_buffer_status(c) == 4 && !rn_rt_command_buffer_error(c), "status %u", rn_rt_command_buffer_status(c));
        const int32_t *got = rn_rt_buffer_contents(back), *own = rn_rt_buffer_contents(b);
        uint32_t wrong = 0, wrong_own = 0;
        for (uint32_t i = 0; i < N; i++) { int32_t want = -((in[i] * 3 + 11) * 3 + 11); wrong += got[i] != want; if (own) wrong_own += own[i] != want; }
        CHECK(!wrong && !wrong_own, "storage %u: %u wrong copied, %u wrong in place", storage, wrong, wrong_own);
        CHECK(((uint8_t *)got)[N * 4] == 0xa5 && ((uint8_t *)got)[N * 4 + 63] == 0xa5, "fill");
        uint64_t t0, t1, g0, g1;
        rn_rt_command_buffer_times(c, &t0, &t1, &g0, &g1);
        CHECK(g1 >= g0 && g0, "times");
        rn_rt_buffer_free(src); rn_rt_buffer_free(a); rn_rt_buffer_free(b); rn_rt_buffer_free(back); rn_rt_command_buffer_free(c);
        free(in);
    }
    pthread_mutex_lock(&lock);
    while (handled < 3) pthread_cond_wait(&cond, &lock);
    pthread_mutex_unlock(&lock);
    CHECK(handled == 3, "completed handlers %d", handled);

    // Threadgroup memory, an indirect dispatch, atomics, an event the CPU signals.
    rn_rt_buffer *in = rn_rt_buffer_new(d, N * 4, 0, NULL), *out = rn_rt_buffer_new(d, N / 64 * 4, 0, NULL), *total = rn_rt_buffer_new(d, 4, 0, NULL);
    uint32_t want = 0, *p = rn_rt_buffer_contents(in), groups[3] = {N / 64, 1, 1};
    for (uint32_t i = 0; i < N; i++) want += p[i] = i * 7;
    rn_rt_buffer *args = rn_rt_buffer_new(d, 12, 0, groups);
    struct { uint64_t data; uint32_t n, pad; } table = {rn_rt_buffer_gpu_address(in), N, 0};
    rn_rt_buffer *ab = rn_rt_buffer_new(d, sizeof table, 0, &table);
    rn_rt_event *ev = rn_rt_event_new(d);
    CHECK(ev && ab && args, "objects");
    rn_rt_command_buffer *c = rn_rt_command_buffer_new(q);
    CHECK(rn_rt_command_buffer_wait_event(c, ev, 1), "wait for event");
    rn_rt_compute_encoder *e = rn_rt_compute_begin(c, 1);
    CHECK(rn_rt_compute_set_pipeline(e, sum) && rn_rt_compute_set_buffer(e, in, 0, 0) && rn_rt_compute_set_buffer(e, out, 0, 1) && rn_rt_compute_set_buffer(e, total, 0, 2) && rn_rt_compute_set_threadgroup_memory(e, 16, 0), "bind 3");
    CHECK(rn_rt_compute_dispatch_indirect(e, args, 0, (uint32_t[]){64, 1, 1}), "indirect");
    rn_rt_compute_barrier(e);
    CHECK(rn_rt_compute_set_pipeline(e, ptr) && rn_rt_compute_set_buffer(e, ab, 0, 0) && rn_rt_compute_use_buffer(e, in, 3), "bind 4");
    CHECK(rn_rt_compute_dispatch_threads(e, (uint32_t[]){N, 1, 1}, (uint32_t[]){64, 1, 1}), "dispatch 4");
    rn_rt_compute_end(e);
    CHECK(rn_rt_command_buffer_signal(c, ev, 2), "signal");
    CHECK(rn_rt_command_buffer_commit(c), "commit 2");
    CHECK(rn_rt_event_wait(ev, 2, 50) == 0, "the job ran before its event");
    rn_rt_event_set(ev, 1);
    CHECK(rn_rt_event_wait(ev, 2, 10000) == 1 && rn_rt_event_value(ev) == 2, "event value %llu", (unsigned long long)rn_rt_event_value(ev));
    CHECK(rn_rt_command_buffer_wait_completed(c), "wait 2");
    CHECK(*(uint32_t *)rn_rt_buffer_contents(total) == want, "sum %u, not %u", *(uint32_t *)rn_rt_buffer_contents(total), want);
    uint32_t wrong = 0;
    for (uint32_t i = 0; i < N; i++) wrong += p[i] != (i * 7 ^ 0xff);
    CHECK(!wrong, "through a pointer: %u wrong", wrong);
    // Objects go in any order, the device first among them.
    rn_rt_queue_free(q);
    rn_rt_device_free(d);
    rn_rt_command_buffer_free(c); rn_rt_event_free(ev);
    rn_rt_buffer_free(in); rn_rt_buffer_free(out); rn_rt_buffer_free(total); rn_rt_buffer_free(args); rn_rt_buffer_free(ab);
    rn_rt_compute_pipeline_free(scale); rn_rt_compute_pipeline_free(neg); rn_rt_compute_pipeline_free(sum); rn_rt_compute_pipeline_free(ptr);
    rn_rt_library_free(l);
    printf(bad ? "%d failed\n" : "all passed\n", bad);
    return bad != 0;
}
