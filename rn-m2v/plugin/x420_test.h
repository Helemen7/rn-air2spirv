// Offscreen only. Require two actual mirrors, then test reuse, a late CPU edit
// and a write to just one plane. No display ownership or scanout requests.
#import "../tests/x420_fixture.h"
#import "target_output.h"
#include <dlfcn.h>

@protocol RNX420Runtime
- (rn_m2v_device *)rnHandle;
@end

static BOOL checkX420(id<MTLDevice> dev, IOSurfaceRef s) {
    __typeof__(&rn_m2v_target_counters) counters = dlsym(RTLD_DEFAULT, "rn_m2v_target_counters");
    rn_m2v_device *device = [(id<RNX420Runtime>)dev rnHandle];
    if (!counters || !device) return NO;
    id<MTLCommandQueue> q = [dev newCommandQueue];
    id<MTLBuffer> staging = [dev newBufferWithLength:1024 options:MTLResourceStorageModeShared];
    if (!s || !q || !staging.contents) return NO;
    if (IOSurfaceLock(s, 0, NULL)) return NO;
    memset(IOSurfaceGetBaseAddress(s), 0x5a, IOSurfaceGetAllocSize(s));
    if (IOSurfaceUnlock(s, 0, NULL)) return NO;
    id<MTLTexture> planes[2];
    for (int i = 1; i >= 0; --i) {
        MTLTextureDescriptor *d = [MTLTextureDescriptor
            texture2DDescriptorWithPixelFormat:i ? MTLPixelFormatRG16Unorm : MTLPixelFormatR16Unorm
            width:5632 >> i height:3524 >> i mipmapped:NO];
        d.usage = MTLTextureUsageShaderRead;
        planes[i] = [dev newTextureWithDescriptor:d iosurface:s plane:i];
        if (!planes[i]) return NO;
    }
    rn_m2v_target_stats prior;
    if (counters(device, &prior)) return NO;
    for (int frame = 0; frame < 4; frame++) @autoreleasepool {
        id<MTLCommandBuffer> cb = [q commandBuffer];
        id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
        if (!blit) return NO;
        for (int i = 0; i < 2; ++i) {
            id<MTLTexture> t = planes[i];
            for (int last = 0; last < 2; ++last) {
                MTLOrigin origin = MTLOriginMake(last ? t.width-1 : 0, last ? t.height-1 : 0, 0);
                [blit copyFromTexture:t sourceSlice:0 sourceLevel:0 sourceOrigin:origin
                    sourceSize:MTLSizeMake(1,1,1) toBuffer:staging destinationOffset:(i*2+last)*256
                    destinationBytesPerRow:256 destinationBytesPerImage:256];
            }
        }
        [blit endEncoding];
        if (frame == 2) {
            if (IOSurfaceLock(s, 0, NULL)) return NO;
            uint8_t *uv = IOSurfaceGetBaseAddressOfPlane(s, 1);
            memset(uv + 1761 * 11584 + 11260, 0x23, 4);
            if (IOSurfaceUnlock(s, 0, NULL)) return NO;
        }
        uint32_t seed = IOSurfaceGetSeed(s);
        [cb commit]; [cb waitUntilCompleted];
        rn_m2v_output_usage usage = {0};
        if (!seed || cb.error || IOSurfaceGetSeed(s) != seed ||
            ![(id<RNM2VQueueHandoff>)cb rnOutputUsage:&usage]) return NO;
        if (!frame) printf("x420 required=2 mirrored=%llu\n", (unsigned long long)usage.mirrored);
        if (usage.mirrored != 2 || usage.export_bytes) return NO;
        rn_m2v_target_stats after;
        if (counters(device, &after)) return NO;
        uint64_t uploaded = after.managed_bytes - prior.managed_bytes;
        printf("x420 frame=%d managed_bytes=%llu\n", frame, (unsigned long long)uploaded);
        if (frame % 2 ? uploaded != 0 : uploaded < 5632ull * 3524 * 3) return NO;
        prior = after;
        for (int slot = 0; slot < 4; ++slot) {
            uint8_t want = frame >= 2 && slot == 3 ? 0x23 : 0x5a;
            const uint8_t *got = (uint8_t *)staging.contents + slot * 256;
            for (int j = 0; j < (slot < 2 ? 2 : 4); ++j) if (got[j] != want) return NO;
        }
    }
    memset(staging.contents, 0x7c, 2);
    id<MTLCommandBuffer> cb = [q commandBuffer];
    id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
    [blit copyFromBuffer:staging sourceOffset:0 sourceBytesPerRow:256 sourceBytesPerImage:256
        sourceSize:MTLSizeMake(1,1,1) toTexture:planes[0] destinationSlice:0 destinationLevel:0
        destinationOrigin:MTLOriginMake(0,0,0)];
    [blit endEncoding];
    [cb commit]; [cb waitUntilCompleted];
    rn_m2v_output_usage usage = {0};
    if (cb.error || ![(id<RNM2VQueueHandoff>)cb rnOutputUsage:&usage] ||
        usage.mirrored != 1 || usage.export_bytes != 3523 * 11584 + 11264) return NO;
    if (IOSurfaceLock(s, kIOSurfaceLockReadOnly, NULL)) return NO;
    const uint8_t *y = IOSurfaceGetBaseAddressOfPlane(s,0), *uv = IOSurfaceGetBaseAddressOfPlane(s,1);
    BOOL good = y[0] == 0x7c && y[1] == 0x7c && y[2] == 0x5a &&
        y[3523*11584+11264] == 0x5a && uv[0] == 0x5a && uv[1761*11584+11260] == 0x23;
    return !IOSurfaceUnlock(s, kIOSurfaceLockReadOnly, NULL) && good;
}

// Keep the same target IOSurface alive across the pressure burst. Holding
// only its cache entry after retirement exercises promotion on a cache hit.
static BOOL checkX420Recovery(id<MTLDevice> dev, IOSurfaceRef target) {
    if (!target || IOSurfaceLock(target, 0, NULL)) return NO;
    memset(IOSurfaceGetBaseAddress(target), 0x6b, IOSurfaceGetAllocSize(target));
    if (IOSurfaceUnlock(target, 0, NULL)) return NO;
    @autoreleasepool {
        MTLTextureDescriptor *d = [MTLTextureDescriptor
            texture2DDescriptorWithPixelFormat:MTLPixelFormatR16Unorm
            width:5632 height:3524 mipmapped:NO];
        d.usage = MTLTextureUsageShaderRead;
        __attribute__((objc_precise_lifetime)) NSMutableArray *held = [NSMutableArray array];
        for (unsigned i = 0; i < 8; i++) {
            IOSurfaceRef other = rn_x420_fixture();
            if (!other) return NO;
            id tex = [dev newTextureWithDescriptor:d iosurface:other plane:0];
            CFRelease(other);
            if (!tex) return NO;
            [held addObject:tex];
        }
        id<MTLTexture> texture = [dev newTextureWithDescriptor:d iosurface:target plane:0];
        id<MTLCommandQueue> queue = [dev newCommandQueue];
        id<MTLBuffer> result = [dev newBufferWithLength:256 options:MTLResourceStorageModeShared];
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
        if (!texture || !result.contents || !blit) return NO;
        [blit copyFromTexture:texture sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0)
                   sourceSize:MTLSizeMake(1,1,1) toBuffer:result destinationOffset:0
       destinationBytesPerRow:256 destinationBytesPerImage:256];
        [blit endEncoding];
        [cb commit];
        [cb waitUntilCompleted];
        rn_m2v_output_usage usage = {0};
        if (cb.error || ![(id<RNM2VQueueHandoff>)cb rnOutputUsage:&usage] ||
            memcmp(result.contents, "\x6b\x6b", 2)) return NO;
        printf("x420 under pressure held=%lu mirrored=%llu pixel=ok\n",
               (unsigned long)held.count, (unsigned long long)usage.mirrored);
        if (usage.mirrored != 0) return NO;
    }
    return checkX420(dev, target);
}
