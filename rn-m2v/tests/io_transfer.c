#include "io_runtime.h"
#include <sys/mman.h>
#include <time.h>

enum { MiB = 1024 * 1024, BYTES = 16 * MiB, GUARD = 37, PAD = 0xa5 };
static uint8_t *file_data, *output;
static rn_m2v_device device, foreign;
static rn_io_upload upload;
static rn_io_stats stats;
static atomic_bool cancelled;
static const uint8_t *deny;
static int fd;

static bool writable(const void *p, size_t n) {
    return p && n && (!deny || !rn_io_overlap(p,n,deny,1));
}
static rn_io_reader reader = {pread, writable, &cancelled, &stats};

static int execute(rn_io_request *ops, size_t n) {
    stats = (rn_io_stats){0};
    int rc = rn_io_execute(&upload, &reader, ops, n, &(rn_io_progress){0});
    assert(device.pending == 0 && device.commands == 0);
    assert(stats.waits == stats.submits && stats.peak_stage <= 2 * MiB);
    return rc;
}

static void pattern(uint8_t *p, size_t n) {
    uint32_t x = 0x54760;
    for (size_t i = 0; i < n; i++) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        p[i] = (uint8_t)x;
    }
}

static void fixture(void) {
    const char *root = getenv("TMPDIR");
    char path[1024];
    int count = snprintf(path, sizeof(path), "%s/rn-io-XXXXXX", root ? root : "/tmp");
    assert(count > 0 && (size_t)count < sizeof(path));
    assert(rn_io_open(NULL, &fd) && fd == -1);
    assert(rn_io_open("relative", &fd) && fd == -1);
    assert(rn_io_open("/dev/null", &fd) && fd == -1);
    assert(rn_io_open("/", &fd) && fd == -1);
    int writer = mkstemp(path);
    assert(writer >= 0);
    file_data = malloc(BYTES);
    output = malloc(BYTES + GUARD * 2);
    assert(file_data && output);
    pattern(file_data, BYTES);
    for (size_t done = 0; done < BYTES; ) {
        ssize_t n = write(writer, file_data + done, BYTES - done);
        assert(n > 0);
        done += (size_t)n;
    }
    assert(!close(writer));
    assert(!rn_io_open(path, &fd) && fd >= 0 && (fcntl(fd, F_GETFD) & FD_CLOEXEC));
    assert(!unlink(path));
    int missing;
    assert(rn_io_open(path, &missing) == ENOENT && missing == -1);
    assert(!mkfifo(path, 0600));
    assert(rn_io_open(path, &missing) && missing == -1);
    assert(!unlink(path));
    assert(lseek(fd, 77, SEEK_SET) == 77);
    rn_io_upload_init(&upload, &device, 0);
}

static void filled(const uint8_t *p, size_t n) {
    for (size_t i = 0; i < n; i++) assert(p[i] == PAD);
}
static void exact(size_t offset, size_t src, size_t n, size_t total) {
    filled(output, offset);
    assert(!memcmp(output + offset, file_data + src, n));
    filled(output + offset + n, total - offset - n);
}

static int attempt;
static ssize_t fragmented(int f, void *p, size_t n, off_t pos) {
    if (attempt++ == 0) { errno = EINTR; return -1; }
    return pread(f, p, n > 7 ? 7 : n, pos);
}
static ssize_t cut(int f, void *p, size_t n, off_t pos) {
    if (attempt++ == 0) return pread(f, p, n > 5 ? 5 : n, pos);
    return 0;
}
static ssize_t fail(int f, void *p, size_t n, off_t pos) {
    (void)f; (void)p; (void)n; (void)pos;
    errno = EIO;
    return -1;
}
static ssize_t cancel_read(int f, void *p, size_t n, off_t pos) {
    if (++attempt == 2) atomic_store(&cancelled, true);
    return pread(f, p, n, pos);
}

static void raw_bytes(void) {
    rn_io_request op = {.kind=RN_IO_BYTES, .file={&device,fd,35}, .bytes=output+GUARD, .size=122};
    memset(output, PAD, 512);
    reader.read_at = fragmented;
    assert(!execute(&op, 1));
    exact(GUARD, 35, 122, 512);
    assert(stats.reads == 19 && stats.file_bytes == 122 && !stats.peak_stage && !stats.submits);
    reader.read_at = pread;
    memset(output, PAD, 512);
    rn_io_request ops[] = {op, op};
    ops[1].file.offset = BYTES - 121;
    assert(execute(ops, 2) == ENODATA && stats.reads == 0);
    filled(output, 512);
    op.file.offset = BYTES - op.size;
    assert(!execute(&op, 1));
    exact(GUARD, BYTES - 122, 122, 512);
    op.file.offset = INT64_MAX;
    assert(execute(&op, 1) == EOVERFLOW);
    op.file.offset = UINT64_MAX;
    assert(execute(&op, 1) == EOVERFLOW);
    op.file.offset = 0;
    op.bytes = (void *)(UINTPTR_MAX - 10);
    assert(execute(&op, 1) == EFAULT);
    op.bytes = NULL;
    assert(execute(&op, 1) == EFAULT);
    op.size = 0;
    assert(!execute(&op, 1) && !stats.reads);
    op.file.device = &foreign;
    assert(execute(&op, 1) == EBADF);
    op.file.device = &device;
    op.file.fd = -1;
    assert(execute(&op, 1) == EBADF);
    op = ops[0];
    deny = op.bytes;
    assert(execute(&op, 1) == EFAULT && !stats.reads);
    deny = NULL;
    reader.read_at = fail;
    assert(execute(&op, 1) == EIO && !stats.file_bytes);
    reader.read_at = pread;
    assert(lseek(fd, 0, SEEK_CUR) == 77);
}

static ssize_t truncate_after_chunk(int f, void *p, size_t n, off_t pos) {
    if (pos == MiB) assert(!ftruncate(f,MiB+5));
    return pread(f,p,n,pos);
}

static void file_edges(void) {
    FILE *changing = tmpfile();
    assert(changing);
    int f = fileno(changing);
    rn_io_request op = {.kind=RN_IO_BYTES, .file={&device,f,0}, .bytes=output+GUARD, .size=MiB+23};
    assert(pwrite(f,file_data,op.size,0) == (ssize_t)op.size);
    memset(output,PAD,BYTES);
    reader.read_at = truncate_after_chunk;
    assert(execute(&op,1) == ENODATA && stats.reads == 3 && stats.file_bytes == MiB+5);
    reader.read_at = pread;
    exact(GUARD,0,MiB+5,BYTES);
    // Same request now fails preflight, without modifying a byte.
    memset(output,PAD,BYTES);
    assert(execute(&op,1) == ENODATA && !stats.reads);
    filled(output,BYTES);
#ifdef __linux__
    // Logical 4 GiB boundary, only one additional small extent on disk.
    op.file.offset = (UINT64_C(1)<<32) + 73;
    op.size = 71;
    assert(pwrite(f,file_data+479,op.size,(off_t)op.file.offset) == (ssize_t)op.size);
    assert(!execute(&op,1) && stats.reads == 1);
    exact(GUARD,479,op.size,256);
    op.file.offset++;
    assert(execute(&op,1) == ENODATA && !stats.reads);
#endif
    assert(!fclose(changing));

    // Exercise the production range hook across a page boundary. Use an
    // actual protected mapping, with the test hook identifying the first
    // forbidden byte. The macOS host test uses the real Mach VM walk.
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    assert(page && page <= BYTES/3);
    uint8_t *map = mmap(NULL,3*page,PROT_READ,MAP_PRIVATE,fd,0);
    assert(map != MAP_FAILED && !mprotect(map+page,page,PROT_READ|PROT_WRITE));
    memset(map+page,PAD,page);
    deny = map+2*page;
    op = (rn_io_request){.kind=RN_IO_BYTES, .file={&device,fd,211}, .bytes=map+page, .size=page+1};
    assert(execute(&op,1) == EFAULT && !stats.reads);
    filled(map+page,page);
    op.size--;
    assert(!execute(&op,1) && !memcmp(map+page,file_data+211,page));
    assert(!memcmp(map,file_data,page) && !memcmp(map+2*page,file_data+2*page,page));
    deny = NULL;
    assert(!munmap(map,3*page));
}

static rn_io_request buffer_op(rn_m2v_buffer *b, rn_io_storage storage, size_t n) {
    return (rn_io_request){.kind=RN_IO_BUFFER, .file={&device,fd,5}, .offset=GUARD, .size=n,
        .target={.device=&device, .storage=storage, .buffer=b, .length=b->length}};
}

static void buffers(void) {
    rn_m2v_buffer b = {.device=&device, .data=output, .length=BYTES+2*GUARD};
    const size_t size = 5*MiB+123;
    for (int mode = RN_IO_SHARED; mode <= RN_IO_PRIVATE; ++mode) {
        b.gpu_only = mode == RN_IO_PRIVATE;
        b.modified_len = 0;
        rn_io_request op = buffer_op(&b, mode, size);
        memset(output, PAD, b.length);
        assert(!execute(&op, 1));
        exact(GUARD, 5, size, b.length);
        assert(stats.file_bytes == size && stats.reads == 6);
        if (b.gpu_only) {
            assert(stats.peak_stage == 2*MiB && stats.allocations == 2 && !b.modified_len);
            assert(stats.upload_bytes == size && stats.submits == 6);
            assert(!execute(&op, 1) && !stats.allocations);
        } else {
            assert(!stats.peak_stage && !stats.allocations && !stats.submits && !stats.upload_bytes);
            assert(b.modified == GUARD && b.modified_len == size);
        }
        memset(output, PAD, b.length);
        op.offset = b.length - size + 1;
        assert(execute(&op, 1) == ERANGE);
        op.offset = SIZE_MAX;
        assert(execute(&op, 1) == ERANGE);
        op.offset = 0;
        op.size = SIZE_MAX;
        assert(execute(&op, 1) == ERANGE);
        op.size = 32;
        op.target.excluded = true;
        assert(execute(&op, 1) == ENOTSUP);
        op.target.excluded = false;
        op.target.storage = 3;
        assert(execute(&op, 1) == ENOTSUP);
        op.target.storage = mode;
        op.target.device = &foreign;
        assert(execute(&op, 1) == EXDEV);
        op.target.device = &device;
        op.target.buffer = NULL;
        assert(execute(&op, 1) != 0);
        filled(output, b.length);
    }
    b.gpu_only = false;
    rn_io_request op = buffer_op(&b, RN_IO_MANAGED, 33);
    deny = output + GUARD;
    assert(execute(&op, 1) == EFAULT);
    deny = NULL;
    attempt = 0;
    reader.read_at = cut;
    assert(execute(&op, 1) == ENODATA);
    assert(b.modified_len == 5 && b.modified == GUARD);
    exact(GUARD, 5, 5, b.length);
    reader.read_at = pread;
}

static void faults(void) {
    rn_m2v_buffer b = {.device=&device, .data=output, .length=BYTES, .gpu_only=true};
    rn_io_request op = buffer_op(&b, RN_IO_PRIVATE, 3*MiB + 7);
    for (int fault = IO_QUEUE; fault <= IO_WAIT; fault++) {
        rn_io_upload_destroy(&upload);
        io_released(&device);
        rn_io_upload_init(&upload, &device, 0);
        memset(output, PAD, BYTES);
        device.fault = fault;
        assert(execute(&op, 1) != 0);
        filled(output, BYTES);
        device.fault = IO_OK;
        assert(!execute(&op, 1) && !upload.error[0]);
        exact(GUARD, 5, op.size, BYTES);
    }
    attempt = 0;
    reader.read_at = cancel_read;
    memset(output, PAD, BYTES);
    assert(execute(&op, 1) == ECANCELED);
    assert(stats.waits == 1 && stats.reads == 2);
    exact(GUARD, 5, MiB, BYTES);
    assert(execute(&op, 1) == ECANCELED && !stats.reads);
    atomic_store(&cancelled, false);
    reader.read_at = pread;
    rn_io_request small[2] = {op, op};
    small[0].size = small[1].size = 11;
    small[1].offset = GUARD + 11;
    small[1].file.offset = 16;
    memset(output, PAD, 128);
    assert(!execute(small, 2) && stats.submits == 1 && stats.reads == 1);
    exact(GUARD, 5, 22, 128);
    rn_io_request fence[] = {small[0], {.kind=RN_IO_BARRIER}, small[1]};
    assert(!execute(fence, 3) && stats.submits == 2 && stats.reads == 2);
    rn_io_upload_destroy(&upload);
    rn_io_upload_init(&upload, &device, 1);
    small[1].file.offset++; // Non-contiguous reads still respect a one-command limit.
    assert(!execute(small, 2) && stats.submits == 2 && stats.peak_stage == MiB);
}

static void grouping(void) {
    rn_m2v_buffer b = {.device=&device, .data=output, .length=BYTES};
    rn_io_request v[3];
    for (size_t i=0; i<3; ++i) {
        v[i] = buffer_op(&b, RN_IO_SHARED, 107);
        v[i].offset += i*107;
        v[i].file.offset += i*107;
    }
    memset(output, PAD, 512);
    assert(!execute(v, 3) && stats.reads == 1 && v[0].size == 107);
    assert(b.modified == GUARD && b.modified_len == 321);
    exact(GUARD, 5, 321, 512);
    v[2].file.offset++;
    assert(!execute(v, 3) && stats.reads == 2);
    assert(!memcmp(output+GUARD+214,file_data+220,107));
    v[2].file.offset--;
    v[1].offset++;
    assert(!execute(v, 3) && stats.reads == 3);
    v[1].offset--;
    v[1].file.fd = dup(fd);
    assert(v[1].file.fd >= 0 && !execute(v, 3) && stats.reads == 3);
    assert(!close(v[1].file.fd));
    v[1].file.fd = fd;
    memset(output, PAD, 512);
    v[1].target.excluded = true;
    assert(execute(v, 3) == ENOTSUP && !stats.reads);
    v[1].target.excluded = false;
    v[1].target.device = &foreign;
    assert(execute(v, 3) == EXDEV && !stats.reads);
    v[1].target.device = &device;
    v[2].size = SIZE_MAX;
    assert(execute(v, 3) == ERANGE && !stats.reads);
    filled(output, 512);
    rn_io_request one = buffer_op(&b,RN_IO_SHARED,1), next = one;
    one.offset = SIZE_MAX; next.offset = 0; next.file.offset++;
    assert(!rn_io_contiguous(&one,1,&next));
    one.offset = 0; next.offset = 1;
    one.file.offset = UINT64_MAX; next.file.offset = 0;
    assert(!rn_io_contiguous(&one,1,&next));
    one.file.offset = 0; next.file.offset = 1; next.size = SIZE_MAX;
    assert(!rn_io_contiguous(&one,1,&next));
    next.size = 1;
    assert(rn_io_contiguous(&one,1,&next));
    next.kind = RN_IO_BYTES;
    assert(!rn_io_contiguous(&one,1,&next));
}

static void events(void) {
    rn_m2v_event e = {.device=&device};
    rn_m2v_buffer b = {.device=&device, .data=output, .length=BYTES, .gpu_only=true};
    rn_io_request ops[] = {
        buffer_op(&b,RN_IO_PRIVATE,123),
        {.kind=RN_IO_SIGNAL,.event=&e,.target.device=&device,.value=42},
        {.kind=RN_IO_WAIT,.event=&e,.target.device=&device,.value=41},
    };
    device.fault = IO_WAIT;
    assert(execute(ops, 3) == EIO && !e.value && stats.waits == 1);
    device.fault = IO_OK;
    ops[1].target.device = &foreign;
    assert(execute(ops, 3) == EXDEV && !e.value && !stats.reads);
    ops[1].target.device = &device;
    ops[2].event = NULL;
    assert(execute(ops, 3) == EINVAL && !e.value && !stats.reads);
    ops[2].event = &e;
    e.refuse = true;
    assert(execute(ops, 3) == EIO && !e.value && !e.early);
    e.refuse = false;
    assert(!execute(ops, 3) && e.value == 42 && !e.early);
    assert(stats.waits == 1 && !memcmp(output+GUARD, file_data+5, 123));
    ops[1].value = 7;
    assert(!execute(ops+1, 2) && e.value == 42 && !stats.waits);
    ops[2].value = 43;
    // The double returns a failed wait immediately, like a lost device.
    assert(execute(ops+2, 1) == EIO);
    ops[1].value = 99;
    atomic_store(&cancelled,true);
    assert(execute(ops, 3) == ECANCELED && e.value == 42);
    atomic_store(&cancelled,false);
}

typedef struct {
    unsigned taken, returned;
    bool empty, short_buffer, alias;
    rn_io_resource resource;
    rn_m2v_buffer loans[2];
    uint8_t *data;
} allocator;

typedef struct {
    allocator *pool;
    rn_m2v_buffer *buffer;
    bool valid;
} token;

static int take(void *ctx, size_t minimum, rn_io_resource *target, void **held) {
    allocator *a = ctx;
    assert(minimum > 0 && minimum <= RN_IO_CHUNK);
    if (a->empty) return ECANCELED;
    unsigned slot = a->taken++ % 2;
    size_t size = a->resource.length ? a->resource.length : minimum;
    if (a->short_buffer) size = minimum - 1;
    rn_m2v_buffer *b = &a->loans[slot];
    *b = (rn_m2v_buffer){.device=&device,.data=a->data+(a->alias ? 0 : slot*MiB),
                         .length=size,.owned=true,.gpu_only=a->resource.storage == RN_IO_PRIVATE};
    *target = a->resource;
    target->buffer = b;
    target->length = size;
    token *t = malloc(sizeof(*t));
    assert(t);
    *t = (token){a,b,true};
    *held = t;
    return 0;
}
static void give(void *ptr) {
    token *t = ptr;
    assert(t && t->valid && !t->buffer->busy);
    t->valid = false;
    t->pool->returned++;
    free(t);
}

static void scratch(void) {
    rn_io_upload_destroy(&upload);
    io_released(&device);
    pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
    allocator a = {.resource.device=&device, .data=malloc(2*MiB)};
    assert(a.data);
    rn_io_pool pool = {.context=&a,.take=take,.drop=give,.lock=&lock};
    rn_io_upload_init(&upload, &device, 0);
    upload.pool = &pool;
    rn_m2v_buffer b = {.device=&device, .data=output, .length=BYTES, .gpu_only=true};
    rn_io_request ops[] = {buffer_op(&b, RN_IO_PRIVATE, 33),
                           {.kind=RN_IO_BYTES, .bytes=a.data+3, .size=11, .file={&device,fd,0}}};
    a.empty = true;
    assert(execute(ops, 1) == ECANCELED && !stats.reads && !a.returned);
    a.empty = false;
    a.short_buffer = true;
    assert(execute(ops, 1) == EINVAL && !stats.reads && a.returned == 1);
    a.short_buffer = false;
    a.resource.storage = RN_IO_PRIVATE;
    assert(execute(ops, 1) == ENOTSUP && !stats.reads);
    a.resource.storage = RN_IO_SHARED;
    a.resource.device = &foreign;
    assert(execute(ops, 1) == EXDEV && !stats.reads);
    a.resource.device = &device;
    a.alias = true;
    assert(execute(ops, 2) == EINVAL && !stats.reads); // Destination overlap.
    deny = a.data;
    assert(execute(ops, 1) == EFAULT && !stats.reads);
    deny = NULL;
    ops[0].size = 2*MiB;
    assert(execute(ops, 1) == EBUSY && stats.waits == 1 && stats.reads == 1);
    assert(a.taken == a.returned && !upload.allocated);
    a.alias = false;
    for (int fault = IO_COMMAND; fault <= IO_WAIT; fault++) {
        device.fault = fault;
        assert(execute(ops, 1) == EIO && a.taken == a.returned && !upload.allocated);
    }
    device.fault = IO_OK;
    memset(output, PAD, BYTES);
    ops[0].size = 4*MiB + 29;
    assert(!execute(ops, 1) && stats.allocations == 2 && stats.peak_stage == 2*MiB);
    exact(GUARD, 5, ops[0].size, BYTES);
    // Non-aligned, exact-sized loan, then a bigger one on the same lane.
    ops[0].size = 29;
    assert(!execute(ops, 1) && stats.peak_stage == 29);
    rn_io_request mixed[] = {ops[0], {.kind=RN_IO_BARRIER}, buffer_op(&b,RN_IO_PRIVATE,61),
                             {.kind=RN_IO_BARRIER}, buffer_op(&b,RN_IO_PRIVATE,123)};
    assert(!execute(mixed, 5) && stats.allocations == 3 && stats.peak_stage == 184);
    rn_m2v_texture t = {&device,output+GUARD,32,256,1,4,0,0};
    rn_io_request texture = {.kind=RN_IO_TEXTURE, .file={&device,fd,5},
        .target={.device=&device, .storage=RN_IO_PRIVATE, .texture=&t,
                 .shape={{8,8,1},1,1,1,4,RN_IO_2D}},
        .region={{1,1,0},{3,4,1},0,0,13,0}};
    memset(output,PAD,256+2*GUARD);
    assert(!execute(&texture,1) && stats.allocations == 2 && stats.peak_stage == 24);
    assert(stats.waits == 4 && stats.file_bytes == 48 && stats.upload_bytes == 48);
    for (size_t i=0; i<4; ++i) {
        uint8_t *row = t.data+(1+i)*32;
        filled(row,4);
        assert(!memcmp(row+4,file_data+5+i*13,12));
        filled(row+16,16);
    }
    filled(output,GUARD+32);
    filled(t.data+5*32,3*32+GUARD);
    assert(a.taken == a.returned && !upload.allocated && !device.buffers);
    for (unsigned i=0; i<4; ++i) assert(!pool.active[i]);
    rn_io_upload_destroy(&upload);
    io_released(&device);
    assert(!pthread_mutex_destroy(&lock));
    free(a.data);
    rn_io_upload_init(&upload, &device, 0);
}

static void strips(void) {
    rn_m2v_texture t = {&device,output+GUARD,32,256,1,4,1,1}, other = t;
    rn_io_request a[3];
    size_t start = BYTES-(5*20+16);
    uint8_t oracle[256+2*GUARD];
    memset(oracle,PAD,sizeof(oracle));
    memset(output,PAD,sizeof(oracle));
    for (size_t i=0; i<3; ++i)
        a[i] = (rn_io_request){.kind=RN_IO_TEXTURE, .file={&device,fd,start+i*40},
            .target={.device=&device,.storage=RN_IO_PRIVATE,.texture=&t,
                     .shape={{16,16,1},2,2,1,4,RN_IO_2D_ARRAY}},
            .region={{1,1+i*2,0},{4,2,1},1,1,20,0}};
    for (size_t i=0; i<6; ++i)
        memcpy(oracle+GUARD+(1+i)*32+4,file_data+start+i*20,16);
    assert(!execute(a,3) && stats.reads == 1 && stats.submits == 1 && stats.file_bytes == 116);
    assert(a[0].region.size.y == 2 && a[0].run_count == 3 && a[0].run_size == 6);
    assert(!memcmp(output,oracle,sizeof(oracle)));
    rn_io_request separated[] = {a[0],{.kind=RN_IO_BARRIER},a[1],a[2]};
    memset(output,PAD,sizeof(oracle));
    assert(!execute(separated,4) && stats.reads == 2 && stats.submits == 2);
    assert(!memcmp(output,oracle,sizeof(oracle)));

#define DISTINCT(field, value) do { \
        rn_io_request pair[] = {a[0],a[1]}; \
        pair[1].field = (value); \
        rn_io_group(pair,2); \
        assert(pair[0].run_count == 1); \
    } while (0)
    DISTINCT(region.level,0);
    DISTINCT(region.slice,0);
    DISTINCT(region.origin.x,0);
    DISTINCT(region.origin.y,2); // Overlap
    DISTINCT(region.origin.y,4); // Gap
    DISTINCT(region.origin.z,1);
    DISTINCT(region.size.x,3);
    DISTINCT(region.size.y,0);
    DISTINCT(region.size.z,2);
    DISTINCT(region.row_pitch,16);
    DISTINCT(region.image_pitch,40);
    DISTINCT(target.texture,&other);
    DISTINCT(target.storage,RN_IO_MANAGED);
    DISTINCT(target.excluded,true);
    DISTINCT(target.shape.samples,4);
    DISTINCT(file.offset,start+39);
    DISTINCT(file.offset,start+41);
    DISTINCT(file.fd,-1);
    DISTINCT(kind,RN_IO_BARRIER);
#undef DISTINCT
    memset(output,PAD,sizeof(oracle));
    a[2].file.offset++;
    assert(execute(a,3) == ENODATA && !stats.reads);
    a[2].file.offset--;
    a[2].region.size.y = 4;
    assert(execute(a,3) == ERANGE && !stats.reads);
    a[2].region.size.y = 0;
    assert(execute(a,3) == EINVAL && !stats.reads);
    a[0].file.offset = UINT64_MAX-32;
    assert(!rn_io_contiguous_rows(a,2,a+1));
    a[0].region.row_pitch = a[1].region.row_pitch = UINT64_MAX;
    assert(!rn_io_contiguous_rows(a,2,a+1));
    filled(output,sizeof(oracle));
}

static uint64_t random_span(uint64_t *state) {
    uint64_t x = *state;
    x ^= x << 13; x ^= x >> 7; x ^= x << 17;
    return *state = x;
}

static void spans(void) {
    // Independent wide-arithmetic oracle; no big allocations or file reads.
    // Inputs use the whole u32 extent and u64 stride domains.
    uint64_t state = 0x760033;
    unsigned valid = 0, short_pitch = 0, overflow = 0;
    for (unsigned iteration=0; iteration<32768; ++iteration) {
        uint64_t w = 1 + random_span(&state)%UINT32_MAX;
        uint64_t h = iteration%7 ? 1+random_span(&state)%UINT32_MAX : 1;
        uint64_t d = iteration%5 ? 1+random_span(&state)%UINT32_MAX : 1;
        uint64_t texel = UINT64_C(1) << (iteration%5);
        uint64_t row = w*texel;
        uint64_t pitches[] = {row, row-1, 0, UINT64_MAX, random_span(&state),
                              row+1, UINT64_MAX/h, row+random_span(&state)%4096};
        uint64_t pitch = pitches[random_span(&state)%8];
        uint64_t resolved = !pitch && h==1 ? row : pitch;
        __uint128_t image = (__uint128_t)(h-1)*resolved+row;
        uint64_t base = image > UINT64_MAX ? UINT64_MAX : (uint64_t)image;
        uint64_t strides[] = {base, base-1, 0, UINT64_MAX, random_span(&state),
                              base, UINT64_MAX/d, base+random_span(&state)%4096};
        uint64_t step = strides[random_span(&state)%8];
        uint64_t stride = !step && d==1 ? base : step;
        __uint128_t span = (__uint128_t)(d-1)*stride+image;
        rn_io_texture shape = {{w,h,d},1,1,1,texel,RN_IO_3D};
        rn_io_region region = {.size={w,h,d},.row_pitch=pitch,.image_pitch=step};
        rn_io_layout layout;
        int rc = rn_io_texture_layout(shape,region,&layout);
        if (resolved < row || (image <= UINT64_MAX && stride < image)) {
            assert(rc == EINVAL);
            short_pitch++;
        } else if (span > UINT64_MAX) {
            assert(rc == EOVERFLOW);
            overflow++;
        } else {
            assert(!rc && layout.row == row && layout.row_pitch == resolved);
            assert(layout.span == span && layout.image_pitch == stride);
            valid++;
        }
    }
    assert(valid && short_pitch && overflow && valid+short_pitch+overflow == 32768);
}

static void wide_rows(void) {
    // Geometry stress beyond a single staging chunk. This is not a device
    // claim about hardware texture-size limits.
    const size_t row = MiB+12, source_pitch = row+7, pitch = MiB+32;
    rn_m2v_texture t = {&device,output+GUARD,pitch,pitch*6,1,4,0,0};
    rn_io_request op = {.kind=RN_IO_TEXTURE,.file={&device,fd,BYTES-(3*source_pitch+row)},
        .target={.device=&device,.storage=RN_IO_PRIVATE,.texture=&t,
                 .shape={{pitch/4,6,1},1,1,1,4,RN_IO_2D}},
        .region={{2,1,0},{row/4,4,1},0,0,source_pitch,0}};
    memset(output,PAD,BYTES);
    assert(!execute(&op,1) && stats.file_bytes == row*4 && stats.upload_bytes == row*4);
    assert(stats.reads == 8 && stats.peak_stage == 2*MiB);
    filled(output,GUARD+pitch);
    for (size_t y=0; y<4; ++y) {
        uint8_t *line = t.data+(y+1)*pitch;
        filled(line,8);
        assert(!memcmp(line+8,file_data+op.file.offset+y*source_pitch,row));
        filled(line+8+row,pitch-8-row);
    }
    filled(t.data+5*pitch,pitch+GUARD);
}

static void textures(void) {
    // Check every byte of the selected subresource and its surrounding guards.
    // The ABI double independently checks the level, face and slice.
    rn_m2v_texture t = {.device=&device, .data=output+GUARD};
    rn_io_request op = {.kind=RN_IO_TEXTURE, .file={&device,fd,17},
        .target={.device=&device, .storage=RN_IO_PRIVATE, .texture=&t}};
    uint8_t *oracle = malloc(BYTES);
    assert(oracle);
    for (unsigned i = 0; i < 280; ++i) {
        size_t pixel = (size_t)1 << (i % 5);
        unsigned level = i % 3;
        rn_io_dimension dim = (rn_io_dimension)(i % 7);
        bool line = dim == RN_IO_1D || dim == RN_IO_1D_ARRAY;
        bool array = dim == RN_IO_1D_ARRAY || dim == RN_IO_2D_ARRAY || dim == RN_IO_CUBE_ARRAY;
        bool cube = dim == RN_IO_CUBE || dim == RN_IO_CUBE_ARRAY;
        bool volume = dim == RN_IO_3D;
        // Multiplying by 2^level makes the requested subresource 32x24x6
        // before applying the test's shape restrictions.
        size_t width = 32, height = line ? 1 : cube ? 32 : 24, depth = volume ? 6 : 1;
        rn_io_texture shape = {{width << level, line ? 1 : height << level, volume ? depth << level : 1},
                               level+1, array ? 3 : 1, 1, pixel, dim};
        unsigned slice = (unsigned)shape.arrays * (cube ? 6 : 1) - 1;
        size_t ox = 1+i%3, oy = line ? 0 : 3, oz = volume ? 1 : 0;
        size_t w = width-ox-i%9, h = line ? 1 : height-oy-i%4, d = volume ? 4 : 1;
        size_t row = w*pixel;
        size_t pitch = row + (i % 4 == 0 ? 0 : i % 4 == 1 ? pixel : i % 4 == 2 ? 1 : 127);
        size_t image = (h-1)*pitch + row + (i % 3 == 0 ? 0 : i % 3 == 1 ? 2*pixel : 31);
        size_t span = (d-1)*image + (h-1)*pitch + row;
        size_t src = i % 2 ? BYTES - span : 17;
        op.file.offset = src;
        op.target.shape = shape;
        op.target.storage = (rn_io_storage)(i % 3);
        op.region = (rn_io_region){{ox,oy,oz}, {w,h,d}, slice,level,line ? 0 : pitch,volume ? image : 0};
        t.slice = slice;
        t.level = level;
        t.texel = pixel;
        t.pitch = pixel*width+3;
        t.image_pitch = height*t.pitch+5;
        t.depth = depth;
        size_t total = t.image_pitch*depth+2*GUARD;
        memset(output, PAD, total);
        memset(oracle, PAD, total);
        for (size_t z = 0; z < d; ++z)
            for (size_t y = 0; y < h; ++y)
                memcpy(oracle + GUARD + (oz+z)*t.image_pitch + (oy+y)*t.pitch + ox*pixel,
                       file_data + src + z*image + y*pitch, row);
        assert(!execute(&op, 1));
        assert(op.layout.span == span && stats.upload_bytes == row*h*d);
        if (volume && !(pitch%pixel) && !(image%pixel) && image <= row*h + row*h/4)
            assert(stats.reads == 1 && stats.file_bytes == span && stats.submits == 1);
        assert(stats.file_bytes >= stats.upload_bytes && stats.file_bytes <= span);
        assert(!memcmp(oracle, output, total));
        op.file.offset = BYTES - span + 1;
        assert(execute(&op, 1) == ENODATA && !stats.reads);
        assert(!memcmp(oracle, output, total));
    }
    // Dense 3D with padded images and nonzero x/y/z at mip 1. The source
    // ends at the last useful texel and spans two full batches plus a tail.
    t = (rn_m2v_texture){&device,output+GUARD,264,66*264,135,4,0,1};
    op.target.shape = (rn_io_texture){{132,132,270},2,1,1,4,RN_IO_3D};
    op.region = (rn_io_region){{2,3,4},{61,62,130},0,1,256,16384};
    size_t last_image = 61*256 + 61*4;
    op.file.offset = BYTES - (129*16384 + last_image);
    memset(output,PAD,BYTES);
    memset(oracle,PAD,BYTES);
    for (size_t z = 0; z < 130; ++z)
        for (size_t y = 0; y < 62; ++y)
            memcpy(oracle+GUARD+(z+4)*t.image_pitch+(y+3)*t.pitch+8,
                   file_data+op.file.offset+z*16384+y*256,61*4);
    assert(!execute(&op,1) && stats.reads == 3 && stats.submits == 3);
    assert(stats.file_bytes == op.layout.span-2*(16384-last_image));
    assert(stats.upload_bytes == 130*62*61*4 && !memcmp(output,oracle,BYTES));
    free(oracle);
    // A multi-chunk upload with file padding that can be skipped by blit.
    t = (rn_m2v_texture){&device, output+GUARD, 4096, 4096*768, 1, 4, 1, 1};
    op.file.offset = 19;
    op.target.shape = (rn_io_texture){{2048,1536,1},2,2,1,4,RN_IO_2D_ARRAY};
    op.region = (rn_io_region){{4,4,0},{1000,760,1},1,1,4096,0};
    memset(output, PAD, BYTES);
    assert(!execute(&op, 1) && stats.reads == 3 && stats.submits == 3);
    for (unsigned y = 0; y < 768; ++y) {
        uint8_t *line = t.data + y*t.pitch;
        if (y < 4 || y >= 764) { filled(line, t.pitch); continue; }
        filled(line, 16);
        assert(!memcmp(line+16, file_data+19+(y-4)*4096, 4000));
        filled(line+4016, 80);
    }
    filled(output, GUARD);
    filled(t.data+t.image_pitch, GUARD);

#define REJECT_CHANGE(field, value) do { \
        rn_io_request bad = op; bad.field = (value); \
        assert(execute(&bad, 1) && !stats.reads && !stats.submits); \
    } while (0)
    REJECT_CHANGE(region.level, 2);
    REJECT_CHANGE(region.level, UINT64_MAX);
    REJECT_CHANGE(region.slice, 2);
    REJECT_CHANGE(region.origin.x, 25);
    REJECT_CHANGE(region.origin.y, UINT64_MAX);
    REJECT_CHANGE(region.origin.z, 1);
    REJECT_CHANGE(region.size.x, UINT64_MAX);
    REJECT_CHANGE(region.size.y, 0);
    REJECT_CHANGE(region.row_pitch, 3999);
    REJECT_CHANGE(region.row_pitch, UINT64_MAX);
    REJECT_CHANGE(region.image_pitch, 1);
    REJECT_CHANGE(target.device, &foreign);
    REJECT_CHANGE(target.excluded, true);
    REJECT_CHANGE(target.storage, 3);
    REJECT_CHANGE(target.texture, NULL);
    REJECT_CHANGE(target.shape.samples, 2);
    REJECT_CHANGE(target.shape.levels, 0);
    REJECT_CHANGE(target.shape.levels, UINT64_MAX);
    REJECT_CHANGE(target.shape.extent.x, UINT64_MAX);
    REJECT_CHANGE(target.shape.extent.y, 0);
    REJECT_CHANGE(target.shape.texel, 0);
    REJECT_CHANGE(target.shape.texel, 3);
    REJECT_CHANGE(target.shape.dimension, 99);
    REJECT_CHANGE(target.shape.dimension, RN_IO_CUBE_ARRAY);
    op.target.shape = (rn_io_texture){{64,64,8},2,1,1,4,RN_IO_3D};
    op.region = (rn_io_region){{1,2,1},{10,8,3},0,1,48,384};
    REJECT_CHANGE(region.image_pitch, 375);
    REJECT_CHANGE(region.image_pitch, UINT64_MAX);
    REJECT_CHANGE(region.origin.z, 2);
    REJECT_CHANGE(region.slice, 1);
    REJECT_CHANGE(target.shape.arrays, 2);
    op.target.shape = (rn_io_texture){{64,64,1},1,2,1,4,RN_IO_CUBE_ARRAY};
    op.region = (rn_io_region){{1,2,0},{10,8,1},11,0,48,0};
    REJECT_CHANGE(region.slice, 12);
    REJECT_CHANGE(target.shape.arrays, UINT32_MAX);
#undef REJECT_CHANGE
}

int main(void) {
    fixture();
    raw_bytes();
    file_edges();
    buffers();
    faults();
    grouping();
    events();
    scratch();
    strips();
    spans();
    wide_rows();
    textures();
    rn_io_upload_destroy(&upload);
    io_released(&device);
    assert(!close(fd));
    free(output);
    free(file_data);
    puts("I/O file, bytes, buffers, 280 texture layouts, 32768 wide-arithmetic comparisons, scratch, batching and retirement passed");
    return 0;
}
