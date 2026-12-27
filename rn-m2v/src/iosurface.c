#include <CoreFoundation/CoreFoundation.h>
#include <IOSurface/IOSurface.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    IOSurfaceRef surface;
} rn_surface;

static CFNumberRef num_i32(int32_t value) {
    return CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &value);
}

void *rn_surface_create(int32_t width, int32_t height, int32_t bytes_per_row,
                        int32_t alloc_size) {
    CFMutableDictionaryRef props =
        CFDictionaryCreateMutable(kCFAllocatorDefault, 0, &kCFTypeDictionaryKeyCallBacks,
                                  &kCFTypeDictionaryValueCallBacks);
    if (!props) {
        return NULL;
    }
    CFNumberRef w = num_i32(width);
    CFNumberRef h = num_i32(height);
    CFNumberRef bpr = num_i32(bytes_per_row);
    CFNumberRef bpe = num_i32(4);
    CFNumberRef alloc = num_i32(alloc_size);
    CFDictionarySetValue(props, kIOSurfaceWidth, w);
    CFDictionarySetValue(props, kIOSurfaceHeight, h);
    CFDictionarySetValue(props, kIOSurfaceBytesPerRow, bpr);
    CFDictionarySetValue(props, kIOSurfaceBytesPerElement, bpe);
    CFDictionarySetValue(props, kIOSurfaceAllocSize, alloc);
    IOSurfaceRef surface = IOSurfaceCreate(props);
    CFRelease(w);
    CFRelease(h);
    CFRelease(bpr);
    CFRelease(bpe);
    CFRelease(alloc);
    CFRelease(props);
    if (!surface) {
        return NULL;
    }
    rn_surface *held = calloc(1, sizeof(*held));
    if (!held) {
        CFRelease(surface);
        return NULL;
    }
    held->surface = surface;
    return held;
}

void rn_surface_destroy(void *held) {
    rn_surface *surface = held;
    if (!surface) {
        return;
    }
    if (surface->surface) {
        CFRelease(surface->surface);
    }
    free(surface);
}

void *rn_surface_base(void *held) {
    return IOSurfaceGetBaseAddress(((rn_surface *)held)->surface);
}

uint64_t rn_surface_alloc_size(void *held) {
    return IOSurfaceGetAllocSize(((rn_surface *)held)->surface);
}

uint64_t rn_surface_bytes_per_row(void *held) {
    return IOSurfaceGetBytesPerRow(((rn_surface *)held)->surface);
}

uint32_t rn_surface_seed(void *held) {
    return IOSurfaceGetSeed(((rn_surface *)held)->surface);
}

int rn_surface_lock(void *held, int write, uint32_t *seed) {
    IOSurfaceLockOptions options = write ? 0 : kIOSurfaceLockReadOnly;
    return IOSurfaceLock(((rn_surface *)held)->surface, options, seed);
}

int rn_surface_unlock(void *held, int write, uint32_t *seed) {
    IOSurfaceLockOptions options = write ? 0 : kIOSurfaceLockReadOnly;
    return IOSurfaceUnlock(((rn_surface *)held)->surface, options, seed);
}
