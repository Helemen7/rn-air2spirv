// SPDX-License-Identifier: LGPL-3.0-or-later
// The include directory selects the production index revision. Run identical
// checks against the preceding sorted index or the current one. No ObjC costs.
#define _POSIX_C_SOURCE 200809L
#include "metal4_resources.h"
#include <stdio.h>
#include <time.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "lookup:%d: %s\n", __LINE__, #x); abort(); } } while (0)
enum { TRIALS = 9, QUERIES = 262144 };
static char cells[4096];

static uint64_t now(void) {
    struct timespec t;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static int compare(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return (x > y) - (x < y);
}

static void measure(unsigned n, bool scatter) {
    uint64_t trials[TRIALS];
    rn4_index index = {0};
    for (unsigned i = 0; i < n; i++) {
        rn4_name b = {4096*(i+1), 4096, cells+i, RN4_BUFFER};
        CHECK(rn4_publish(&index, b) == RN4_OK);
    }
    for (unsigned trial = 0; trial < TRIALS; trial++) {
        uint32_t seed = 0x7600;
        uint64_t start = now();
        for (unsigned j = 0; j < QUERIES; j++) {
            seed = seed * 1664525 + 1013904223;
            unsigned k = (scatter ? seed >> 16 : j%2 + (j>>11)*31) % n;
            uint64_t addr = 4096*(k+1) + 4*((j>>1)%1024);
            const rn4_name *p = rn4_lookup(&index, RN4_BUFFER, addr);
            CHECK(p && p->cookie == cells+k);
        }
        trials[trial] = now() - start;
    }
    qsort(trials, TRIALS, sizeof(*trials), compare);
    printf("%4u buffers %-6s %.2f ns/lookup\n", n, scatter ? "random" : "pairs",
           (double)trials[TRIALS/2] / (double)QUERIES);
    rn4_index_destroy(&index);
}

int main(void) {
    printf("C name index: median of %d trials x %d verified addresses\n", TRIALS, QUERIES);
    measure(32, false); measure(32, true);
    measure(4096, false); measure(4096, true);
    return 0;
}
