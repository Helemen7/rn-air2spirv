// POSIX file and region validation shared by the adapter and CPU-only tests.
// All functions return 0 or an errno value. A command owns its open descriptors
// via the Metal handles, never via a saved path or a shared seek position.
#pragma once
#include "rn_m2v.h"
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <sys/stat.h>
#include <unistd.h>
#ifdef __APPLE__
#include <sys/mount.h>
#endif

_Static_assert(sizeof(off_t) >= 8 && sizeof(size_t) == 8, "Metal I/O requires 64-bit offsets");

enum { RN_IO_CHUNK = 1024 * 1024 };
typedef struct {
    uint64_t reads, file_bytes, upload_bytes, submits, waits, peak_stage, allocations;
} rn_io_stats;

typedef struct {
    // The hooks let host tests exercise the production EINTR/short-read path.
    ssize_t (*read_at)(int, void *, size_t, off_t);
    bool (*writable)(const void *, size_t);
    const atomic_bool *cancel;
    rn_io_stats *stats;
} rn_io_reader;

static inline bool rn_io_cancelled(const rn_io_reader *r) {
    return r->cancel && atomic_load_explicit(r->cancel, memory_order_relaxed);
}

static inline int rn_io_file_size(int fd, uint64_t *out) {
    struct stat st;
    if (fstat(fd, &st)) return errno ? errno : EIO;
    if (!S_ISREG(st.st_mode) || st.st_size < 0) return EINVAL;
    *out = (uint64_t)st.st_size;
    return 0;
}

static inline int rn_io_open(const char *path, int *out) {
    *out = -1;
    if (!path || path[0] != '/') return EINVAL;
    struct stat st;
    if (stat(path, &st)) return errno ? errno : EIO;
    if (!S_ISREG(st.st_mode)) return EINVAL;
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NONBLOCK | O_NOCTTY);
    if (fd < 0) return errno ? errno : EIO;
    // Check the opened object too, in case the name changed between calls.
    uint64_t length = 0;
    int rc = rn_io_file_size(fd, &length);
#ifdef __APPLE__
    struct statfs fs;
    if (!rc && fstatfs(fd, &fs)) rc = errno;
    if (!rc && !(fs.f_flags & MNT_LOCAL)) rc = ENOTSUP;
#endif
    if (rc) close(fd);
    else *out = fd;
    return rc;
}

static inline int rn_io_file_range(int fd, uint64_t offset, uint64_t span) {
    if (offset > INT64_MAX || span > INT64_MAX - offset) return EOVERFLOW;
    uint64_t length = 0;
    int rc = rn_io_file_size(fd, &length);
    if (rc) return rc;
    return offset + span <= length ? 0 : ENODATA;
}

static inline int rn_io_read(const rn_io_reader *r, int fd, uint64_t offset, void *dst, size_t size) {
    if (!dst || size > UINTPTR_MAX - (uintptr_t)dst) return EFAULT;
    if (offset > INT64_MAX || size > INT64_MAX - offset) return EOVERFLOW;
    uint8_t *bytes = dst;
    while (size) {
        if (rn_io_cancelled(r)) return ECANCELED;
        size_t step = size < RN_IO_CHUNK ? size : RN_IO_CHUNK;
        r->stats->reads++;
        ssize_t n = r->read_at(fd, bytes, step, (off_t)offset);
        if (n < 0) {
            if (errno == EINTR) continue;
            return errno ? errno : EIO;
        }
        if (!n) return ENODATA; // Truncated after preflight.
        if ((size_t)n > step) return EIO;
        r->stats->file_bytes += (size_t)n;
        size -= (size_t)n;
        offset += (size_t)n;
        bytes += n;
    }
    return 0;
}

typedef struct { uint64_t x, y, z; } rn_io_xyz;
typedef enum {
    RN_IO_1D, RN_IO_1D_ARRAY, RN_IO_2D, RN_IO_2D_ARRAY, RN_IO_3D, RN_IO_CUBE, RN_IO_CUBE_ARRAY
} rn_io_dimension;

typedef struct {
    rn_io_xyz extent;
    uint64_t levels, arrays, samples, texel;
    rn_io_dimension dimension;
} rn_io_texture;

typedef struct {
    rn_io_xyz origin, size;
    uint64_t slice, level, row_pitch, image_pitch;
} rn_io_region;

typedef struct { uint64_t row, row_pitch, image_pitch, span; } rn_io_layout;

static inline uint64_t rn_io_mip(uint64_t extent, uint64_t level) {
    uint64_t n = extent >> level;
    return n ? n : 1;
}

static inline bool rn_io_fits(uint64_t limit, uint64_t start, uint64_t len) {
    return start <= limit && len <= limit - start;
}

// Span ends at the last useful byte, not at the end of trailing stride padding.
static inline int rn_io_span(uint64_t count, uint64_t pitch, uint64_t last, uint64_t *out) {
    if (!count || pitch < last || !last) return EINVAL;
    if (count - 1 > (UINT64_MAX - last) / pitch) return EOVERFLOW;
    *out = (count - 1) * pitch + last;
    return 0;
}

static inline int rn_io_texture_layout(rn_io_texture t, rn_io_region region, rn_io_layout *out) {
    rn_io_xyz e = t.extent, p = region.origin, n = region.size;
    if (t.samples != 1 || !t.texel || t.texel > 16 || (t.texel & (t.texel - 1))) return ENOTSUP;
    if (!e.x || !e.y || !e.z || !t.arrays || !n.x || !n.y || !n.z) return EINVAL;
    if ((e.x | e.y | e.z | t.arrays | region.slice) > UINT32_MAX) return EOVERFLOW;
    uint64_t slices = t.arrays;
    switch (t.dimension) {
    case RN_IO_1D:
    case RN_IO_1D_ARRAY:
        if (e.y != 1 || e.z != 1 || (t.dimension == RN_IO_1D && slices != 1)) return EINVAL;
        break;
    case RN_IO_2D:
    case RN_IO_2D_ARRAY:
        if (e.z != 1 || (t.dimension == RN_IO_2D && slices != 1)) return EINVAL;
        break;
    case RN_IO_3D:
        if (slices != 1) return EINVAL;
        break;
    case RN_IO_CUBE:
    case RN_IO_CUBE_ARRAY:
        if (e.x != e.y || e.z != 1 || (t.dimension == RN_IO_CUBE && slices != 1)) return EINVAL;
        if (slices > UINT32_MAX / 6) return EOVERFLOW;
        slices *= 6;
        break;
    default:
        return ENOTSUP;
    }
    uint64_t l = region.level;
    if (region.slice >= slices || l >= t.levels || t.levels > 32 ||
        !((e.x | e.y | e.z) >> (t.levels - 1))) return EINVAL;
    if (!rn_io_fits(rn_io_mip(e.x, l), p.x, n.x) ||
        !rn_io_fits(rn_io_mip(e.y, l), p.y, n.y) ||
        !rn_io_fits(rn_io_mip(e.z, l), p.z, n.z)) return ERANGE;

    uint64_t row = n.x * t.texel, pitch = region.row_pitch, image, span;
    if (!pitch && n.y == 1) pitch = row;
    int rc = rn_io_span(n.y, pitch, row, &image);
    if (rc) return rc;
    uint64_t stride = region.image_pitch;
    if (!stride && n.z == 1) stride = image;
    rc = rn_io_span(n.z, stride, image, &span);
    if (!rc) *out = (rn_io_layout){row, pitch, stride, span};
    return rc;
}

typedef enum { RN_IO_BYTES, RN_IO_BUFFER, RN_IO_TEXTURE, RN_IO_BARRIER, RN_IO_SIGNAL, RN_IO_WAIT } rn_io_kind;
typedef enum { RN_IO_SHARED, RN_IO_MANAGED, RN_IO_PRIVATE } rn_io_storage;
typedef struct {
    rn_m2v_device *device;
    int fd;
    uint64_t offset;
} rn_io_source;

typedef struct {
    rn_m2v_device *device;
    rn_io_storage storage;
    bool excluded; // Protected, sparse, aliasable or external resources.
    rn_m2v_buffer *buffer;
    size_t length;
    rn_m2v_texture *texture;
    rn_io_texture shape;
} rn_io_resource;

typedef struct rn_io_request {
    rn_io_kind kind;
    rn_io_source file;
    rn_io_resource target;
    void *bytes;
    size_t offset, size;
    rn_io_region region;
    rn_m2v_event *event;
    uint64_t value;
    // Scratch values populated only by preflight. run_size counts bytes for
    // bytes/buffer operations and adjacent rows for texture operations.
    size_t run_count, run_size;
    rn_io_layout layout;
    uint8_t *mapped;
} rn_io_request;
