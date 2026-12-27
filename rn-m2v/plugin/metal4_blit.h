// SPDX-License-Identifier: LGPL-3.0-or-later
// Direct single-sample 2D transfers. Metadata is copied from a live texture.
// No pixel data, command buffers, host texture maps or extra pages per region.
#pragma once
#include "metal4_commands.h"

typedef struct {
    void *object;
    const void *device;
    uint64_t width, height, levels, format, texel;
} rn4_image;

typedef struct {
    uint64_t level, slice;
    rn4_size origin;
} rn4_place;

static inline rn4_result rn4_image_check(const rn4_encoder *e, const rn4_image *t) {
    if (!t || !t->object || t->device != e->record->arena->device) return RN4_FOREIGN;
    if (!t->format || !t->texel || t->texel > 16 || (t->texel & (t->texel - 1))) return RN4_UNSUPPORTED;
    if (!t->width || !t->height || t->width > UINT16_MAX || t->height > UINT16_MAX ||
        !t->levels || t->levels > 16 || !((t->width | t->height) >> (t->levels - 1))) return RN4_RANGE;
    return RN4_OK;
}

static inline rn4_size rn4_level(const rn4_image *t, uint64_t level) {
    uint64_t w = t->width >> level, h = t->height >> level;
    return (rn4_size){w ? w : 1, h ? h : 1, 1};
}

static inline rn4_result rn4_inside(const rn4_image *t, rn4_place p, rn4_size size) {
    if (p.level >= t->levels || p.slice || p.origin.z || size.z != 1 || !size.x || !size.y)
        return RN4_RANGE;
    rn4_size extent = rn4_level(t, p.level);
    if (size.x > extent.x || size.y > extent.y ||
        p.origin.x > extent.x - size.x || p.origin.y > extent.y - size.y) return RN4_RANGE;
    return RN4_OK;
}

static inline rn4_result rn4_transfer(rn4_encoder *e, rn4_op op) {
    if (rn4_pass(e, RN4_BLIT_BEGIN)) return e->record->error;
    if (!rn4_append(e->record, op)) return e->record->error;
    e->blitted = true;
    return RN4_OK;
}

// The adapter's buffers are <= 1 GiB. Refuse wider layouts instead of
// truncating them. bytesPerImage is immaterial for depth one and slice zero.
static inline rn4_result rn4_linear(rn4_encoder *e, rn4_opcode code, const rn4_resource *buffer,
                                    uint64_t offset, uint64_t row, uint64_t image, const rn4_image *t,
                                    rn4_place place, rn4_size size, uint64_t options) {
    rn4_result result = rn4_check(e);
    if (result) return result;
    if (options || (code != RN4_UPLOAD && code != RN4_DOWNLOAD)) return RN4_UNSUPPORTED;
    result = rn4_image_check(e, t);
    if (!result) result = rn4_inside(t, place, size);
    if (result) return result;
    uint64_t tail = size.x * t->texel;
    if (offset > UINT32_MAX || row > UINT32_MAX || row < tail ||
        (image && image != row * size.y)) return RN4_RANGE;
    if (offset % t->texel || row % t->texel) return RN4_ALIGNMENT;
    // 32-bit row times at most 65535 rows. Padding after the final row
    // is not read or overwritten, so it need not be inside the buffer.
    result = rn4_span(e, buffer, offset, (size.y - 1) * row + tail);
    if (result) return result;
    return rn4_transfer(e, (rn4_op){
        .code = code, .object = buffer->object, .index = (uint32_t)place.level,
        .linear = {t->object, (uint32_t)offset, (uint32_t)row, (uint16_t)place.origin.x,
                   (uint16_t)place.origin.y, (uint16_t)size.x, (uint16_t)size.y}
    });
}

// A NULL size means complete levels. Require equal extents, including the
// number of levels on a whole-texture copy. Never silently clip a destination.
static inline rn4_result rn4_image_copy(rn4_encoder *e, const rn4_image *src, rn4_place from,
                                        const rn4_image *dst, rn4_place to, const rn4_size *size,
                                        uint64_t slices, uint64_t levels, bool whole) {
    rn4_result result = rn4_check(e);
    if (!result) result = rn4_image_check(e, src);
    if (!result) result = rn4_image_check(e, dst);
    if (result) return result;
    if (src->object == dst->object || src->format != dst->format || src->texel != dst->texel)
        return RN4_UNSUPPORTED;
    if (whole && (size || from.level || to.level || levels != src->levels || levels != dst->levels))
        return RN4_RANGE;
    if (slices != 1 || !levels || levels > src->levels || levels > dst->levels ||
        from.level > src->levels - levels || to.level > dst->levels - levels ||
        (size && levels != 1)) return RN4_RANGE;
    rn4_size extent = size ? *size : rn4_level(src, from.level);
    if (!size) {
        rn4_size end = rn4_level(dst, to.level);
        if (extent.x != end.x || extent.y != end.y) return RN4_RANGE;
    }
    result = rn4_inside(src, from, extent);
    if (!result) result = rn4_inside(dst, to, extent);
    if (result) return result;
    return rn4_transfer(e, (rn4_op){
        .code = RN4_IMAGE_COPY, .object = src->object, .whole = whole,
        .region = {dst->object, (uint16_t)from.origin.x, (uint16_t)from.origin.y,
                   (uint16_t)extent.x, (uint16_t)extent.y, (uint16_t)to.origin.x,
                   (uint16_t)to.origin.y, (uint8_t)from.level, (uint8_t)to.level, (uint8_t)levels}
    });
}

static inline rn4_result rn4_mipmap(rn4_encoder *e, const rn4_image *texture) {
    rn4_result result = rn4_check(e);
    if (!result) result = rn4_image_check(e, texture);
    if (result) return result;
    if (texture->levels < 2) return RN4_RANGE;
    return rn4_transfer(e, (rn4_op){ .code = RN4_MIPMAP, .object = texture->object });
}
