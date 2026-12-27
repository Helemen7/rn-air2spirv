// Fixed-size warm-cache comparison, including a manual copy control. The base
// adapter refused Metal I/O and had no successful API throughput to measure.
#include "io_runtime.h"
#include <time.h>

enum { SIZE = 16 * 1024 * 1024, STRIP = 4096, RUNS = 9 };
typedef enum { CONTROL, BYTES, SHARED, SMALL, PRIVATE, TEXTURE, VOLUME, STRIPS } bench;
static const char *names[] = {"copy-control", "loadBytes", "Shared", "Shared-4KiB", "Private", "RGBA8",
                              "RGBA8-3D", "RGBA8-rows"};
static bool writable(const void *p, size_t n) { return p && n; }
static double now(clockid_t clock) {
    struct timespec ts;
    assert(!clock_gettime(clock, &ts));
    return (double)ts.tv_sec + ts.tv_nsec * 1e-9;
}
static int compare(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static void measure(bench which, int fd, const uint8_t *src, uint8_t *out) {
    rn_m2v_device device = {0};
    rn_m2v_buffer b = {.device=&device,.data=out,.length=SIZE,.gpu_only=which == PRIVATE};
    rn_m2v_texture t = {&device,out,8192,SIZE,1,4,0,0};
    rn_io_upload u;
    rn_io_upload_init(&u,&device,0);
    size_t count = which == SMALL || which == STRIPS ? SIZE / STRIP : 1;
    rn_io_request *ops = calloc(count,sizeof(*ops));
    assert(ops);
    for (size_t i=0; i<count; ++i) {
        ops[i] = (rn_io_request){
            .kind=which >= TEXTURE ? RN_IO_TEXTURE : which == BYTES ? RN_IO_BYTES : RN_IO_BUFFER,
            .file={&device,fd,i*STRIP}, .bytes=out, .size=SIZE/count, .offset=i*STRIP,
            .target={.device=&device, .storage=which == PRIVATE ? RN_IO_PRIVATE : RN_IO_SHARED,
                     .buffer=&b, .length=SIZE, .texture=&t,
                     .shape={{2048,2048,1},1,1,1,4,RN_IO_2D}},
            .region={.size={2048,2048,1},.row_pitch=8192}
        };
    }
    if (which == VOLUME) {
        t = (rn_m2v_texture){&device,out,512,65536,256,4,0,0};
        ops->target.shape = (rn_io_texture){{128,128,256},1,1,1,4,RN_IO_3D};
        ops->region = (rn_io_region){.size={128,128,256}, .row_pitch=512, .image_pitch=65536};
    }
    if (which == STRIPS) {
        t = (rn_m2v_texture){&device,out,STRIP,SIZE,1,4,0,0};
        for (size_t i=0; i<count; ++i) {
            ops[i].target.shape = (rn_io_texture){{STRIP/4,count,1},1,1,1,4,RN_IO_2D};
            ops[i].region = (rn_io_region){.origin={0,i,0},.size={STRIP/4,1,1},.row_pitch=STRIP};
        }
    }
    uint8_t *stage = which == CONTROL ? malloc(RN_IO_CHUNK) : NULL;
    rn_io_stats stats;
    rn_io_reader r = {pread,writable,NULL,&stats};
    double times[RUNS], cpu[RUNS];
    size_t copied = 0;
    for (int i=-2; i<RUNS; i++) {
        memset(out,0x55,SIZE);
        stats = (rn_io_stats){0};
        copied = 0;
        double start = now(CLOCK_MONOTONIC), begin = now(CLOCK_PROCESS_CPUTIME_ID);
        if (which == CONTROL) {
            assert(stage);
            for (size_t off=0; off<SIZE; off+=RN_IO_CHUNK) {
                assert(!rn_io_read(&r,fd,off,stage,RN_IO_CHUNK));
                memcpy(out+off,stage,RN_IO_CHUNK);
                copied += RN_IO_CHUNK;
            }
            stats.peak_stage = RN_IO_CHUNK;
        } else {
            assert(!rn_io_execute(&u,&r,ops,count,&(rn_io_progress){0}));
        }
        double cost = now(CLOCK_PROCESS_CPUTIME_ID)-begin, elapsed = now(CLOCK_MONOTONIC)-start;
        if (i >= 0) { times[i] = elapsed; cpu[i] = cost; }
        assert(!memcmp(src,out,SIZE));
        assert(stats.file_bytes == SIZE && stats.peak_stage <= RN_IO_CHUNK*RN_IO_SLOTS);
        assert(stats.reads == (which == STRIPS ? SIZE / STRIP : SIZE / RN_IO_CHUNK));
        if (which == STRIPS) assert(stats.waits == count / RN_IO_BATCH);
        assert(stats.upload_bytes == (which >= PRIVATE ? SIZE : 0));
        if (i>=0) assert(!stats.allocations);
    }
    qsort(times,RUNS,sizeof(double),compare);
    qsort(cpu,RUNS,sizeof(double),compare);
    printf("%-13s %7llu %10zu %10llu %10llu %7llu %7.2f %10.1f\n",names[which],
        (unsigned long long)stats.reads,copied,(unsigned long long)stats.upload_bytes,
        (unsigned long long)stats.peak_stage,(unsigned long long)stats.waits,
        cpu[RUNS/2]*1000.0,16.0/times[RUNS/2]);
    rn_io_upload_destroy(&u);
    io_released(&device);
    free(stage);
    free(ops);
}

int main(void) {
    FILE *f = tmpfile();
    uint8_t *data = malloc(SIZE), *out = malloc(SIZE);
    assert(f && data && out);
    for (size_t i=0; i<SIZE; ++i) data[i]=(uint8_t)(i ^ (i>>8) ^ (i>>17));
    assert(fwrite(data,1,SIZE,f) == SIZE && !fflush(f));
    puts("16 MiB, warm file, median of 9, simulated blit bytes shown separately from adapter copies");
    puts("path            pread   CPU_copy  sim_blit peak_stage   waits  CPU_ms      MiB/s");
    for (int which=CONTROL; which<=STRIPS; which++) measure(which,fileno(f),data,out);
    free(data); free(out);
    assert(!fclose(f));
    return 0;
}
