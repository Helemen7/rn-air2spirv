#pragma once
#import <IOSurface/IOSurface.h>
#include <stdbool.h>
#import "rn_m2v.h"

// Called under the caller's read lock. Plane bases can follow extended pixels
// and need not be page aligned. Only the common root is imported into Vulkan.
static inline bool rn_x420_layout(IOSurfaceRef surface, void *root, rn_m2v_x420_layout *out) {
    if (!surface || !root || !out || IOSurfaceGetPlaneCount(surface) != 2 ||
        IOSurfaceGetPixelFormat(surface) != 0x78343230) return false;
    size_t w = IOSurfaceGetWidth(surface), h = IOSurfaceGetHeight(surface);
    if (!w || !h || w > UINT32_MAX || h > UINT32_MAX || ((w | h) & 1)) return false;
    rn_m2v_x420_layout layout = {.width = (uint32_t)w, .height = (uint32_t)h};
    for (size_t i = 0; i < 2; i++) {
        uintptr_t address = (uintptr_t)IOSurfaceGetBaseAddressOfPlane(surface, i);
        if (address < (uintptr_t)root || IOSurfaceGetWidthOfPlane(surface, i) != (w >> i) ||
            IOSurfaceGetHeightOfPlane(surface, i) != (h >> i) ||
            IOSurfaceGetBytesPerElementOfPlane(surface, i) != (2u << i)) return false;
        layout.offsets[i] = address - (uintptr_t)root;
        layout.pitches[i] = IOSurfaceGetBytesPerRowOfPlane(surface, i);
        uint64_t len = IOSurfaceGetAllocSize(surface);
        if (layout.offsets[i] >= len || layout.pitches[i] < w * 2 ||
            w * 2 > len - layout.offsets[i] ||
            (h >> i) - 1 > (len - layout.offsets[i] - w * 2) / layout.pitches[i]) return false;
    }
    *out = layout;
    return true;
}
