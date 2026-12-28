// Link the production Metal frontend into a standalone test. Only the test
// device can select a private scanout candidate. No injected desktop methods.
#import "scanout_device.h"
#import "objects.h"

@interface RNScanoutDevice : RedNaviM2VDevice <RNScanoutTestDevice>
@property(nonatomic) rn_m2v_device *testDevice;
@end

@implementation RNScanoutDevice
// This standalone fixture has no platform capability table. Its test
// surface is packed BGRA, not a hardware video conversion surface.
- (BOOL)supportsYCBCRFormats { return NO; }
- (BOOL)supportsYCBCRFormats12 { return NO; }
- (BOOL)supportsYCBCRFormatsPQ { return NO; }
- (BOOL)supportsYCBCRFormatsXR { return NO; }
- (BOOL)supportsYCBCRPackedFormats12 { return NO; }
- (BOOL)supportsYCBCRPackedFormatsPQ { return NO; }
- (BOOL)supportsYCBCRPackedFormatsXR { return NO; }
- (BOOL)supportsLossyCompression { return NO; }
- (BOOL)supportsSIMDGroup { return NO; }
- (BOOL)supportsSIMDShuffleAndFill { return NO; }
- (BOOL)supportsSIMDReduction { return NO; }
- (NSUInteger)iosurfaceReadOnlyTextureAlignmentBytes {
    return [(id<MTLDevice>)self minimumLinearTextureAlignmentForPixelFormat:MTLPixelFormatBGRA8Unorm];
}
- (NSUInteger)iosurfaceTextureAlignmentBytes { return self.iosurfaceReadOnlyTextureAlignmentBytes; }
- (rn_m2v_device *)rnHandle { return _testDevice; }
- (void)dealloc { rn_m2v_close(_testDevice); }
- (BOOL)sampleAfterIdle:(rn_m2v_target_stats *)out {
    return rn_m2v_wait_idle(_testDevice) && !rn_m2v_target_counters(_testDevice, out);
}
- (id<MTLTexture>)newLinearTarget:(uint32_t)width height:(uint32_t)height pitch:(uint64_t)pitch {
    char error[512] = {0};
    rn_m2v_buffer *buffer = NULL;
    rn_m2v_texture *texture = NULL;
    if (rn_m2v_target_new(_testDevice, width, height, pitch, &buffer, &texture, error, sizeof(error))) {
        fprintf(stderr, "in-place target declined (%s)\n", error);
        return nil;
    }
    RedNaviM2VBuffer *backing = [RedNaviM2VBuffer new];
    backing.device = self;
    backing.handle = buffer;
    backing.length = pitch * height;
    backing.storageMode = MTLStorageModePrivate;
    RedNaviM2VTexture *out = [RedNaviM2VTexture new];
    out.device = self;
    out.handle = texture;
    out.textureType = MTLTextureType2D;
    out.width = width;
    out.height = height;
    out.depth = out.mipmapLevelCount = out.sampleCount = out.arrayLength = 1;
    out.pixelFormat = MTLPixelFormatBGRA8Unorm;
    out.usage = MTLTextureUsageRenderTarget;
    out.storageMode = MTLStorageModePrivate;
    out.framebufferOnly = YES;
    out.allowGPUOptimizedContents = NO;
    out.swizzle = MTLTextureSwizzleChannelsDefault;
    out.buffer = backing;
    out.bufferBytesPerRow = pitch;
    return (id)out;
}
@end

id<MTLDevice, RNScanoutTestDevice> rn_open_test_device(const char *loader, const char *icd) {
    char error[512] = {0};
    rn_m2v_device *device = NULL;
    if (rn_m2v_open(loader, icd, NULL, &device, error, sizeof(error))) {
        fprintf(stderr, "offscreen device failed (%s)\n", error);
        return nil;
    }
    rn_m2v_compositor_mirrors(device);
    RNScanoutDevice *out = [RNScanoutDevice new];
    out.testDevice = device;
    return (id)out;
}
