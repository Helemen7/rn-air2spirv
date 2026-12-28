#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <IOSurface/IOSurface.h>
#import <IOKit/IOKitLib.h>
#import <objc/runtime.h>
#import <objc/message.h>
#include <string.h>
#include <sys/mman.h>

@protocol RNDisplayCommit
- (BOOL)commitAndWaitUntilSubmitted;
- (void)commitAndWaitUntilScheduled;
- (id)newTextureWithBytesNoCopy:(void *)pointer length:(NSUInteger)length descriptor:(MTLTextureDescriptor *)desc deallocator:(void (^)(void *, NSUInteger))deallocator;
@end

#include "surface_pacing.h"
#include "surface_output_test.h"
#include "x420_test.h"

static int fail(NSString *msg) {
    fprintf(stderr, "%s\n", msg.UTF8String);
    return 1;
}

static id load_library(id device, NSString *path, NSError **error) {
    NSData *bytes = [NSData dataWithContentsOfFile:path];
    if (!bytes) return nil;
    dispatch_data_t data = dispatch_data_create(bytes.bytes, bytes.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    return [device newLibraryWithData:data error:error];
}

// The ABI microbenchmark omits the runtime. Exercise the actual translator
// with a tiny offscreen target, timing recording separately from submission.
static BOOL checkEncode(id<MTLDevice> device, id<MTLRenderPipelineState> pso) {
    id<MTLCommandQueue> queue = [device newCommandQueue];
    MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
        width:32 height:32 mipmapped:NO];
    td.usage = MTLTextureUsageRenderTarget;
    td.storageMode = MTLStorageModeShared;
    id<MTLTexture> tex = [device newTextureWithDescriptor:td];
    if (!queue || !tex) return NO;
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture = tex;
    pass.colorAttachments[0].loadAction = MTLLoadActionClear;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    float verts[6] = {-1, -1, 3, -1, -1, 3};
    float uvs[6] = {0, 1, 2, 1, 0, -1};
    float mvp[16] = {1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1};
    for (int i = -16; i < 128; i++) @autoreleasepool {
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        id<MTLRenderCommandEncoder> enc = [cb renderCommandEncoderWithDescriptor:pass];
        if (!enc) return NO;
        [enc setRenderPipelineState:pso];
        [enc setViewport:(MTLViewport){0, 0, 32, 32, 0, 1}];
        [enc setVertexBytes:verts length:sizeof(verts) atIndex:0];
        [enc setVertexBytes:uvs length:sizeof(uvs) atIndex:1];
        float fill[4] = {1, i % 2 ? 1.f : 0.f, 0, 1};
        [enc setFragmentBytes:fill length:sizeof(fill) atIndex:0];
        uint64_t t = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        [enc setVertexBytes:mvp length:sizeof(mvp) atIndex:2];
        for (int j = 0; j < 256; j++)
            [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        uint64_t end = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        [enc endEncoding];
        [cb commit];
        [cb waitUntilCompleted];
        uint64_t done = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        if (cb.status != MTLCommandBufferStatusCompleted) return NO;
        uint8_t pixel[4] = {0};
        [tex getBytes:pixel bytesPerRow:4 fromRegion:MTLRegionMake2D(16, 16, 1, 1) mipmapLevel:0];
        if (pixel[0] || pixel[1] != (i % 2 ? 255 : 0) || pixel[2] != 255 || pixel[3] != 255) {
            fprintf(stderr, "unexpected pixel %u,%u,%u,%u\n", pixel[0], pixel[1], pixel[2], pixel[3]);
            return NO;
        }
        if (i >= 0) printf("frame=%d encode_ns=%llu through_wait_ns=%llu\n", i,
            (unsigned long long)(end - t), (unsigned long long)(done - t));
    }
    return YES;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 2) return fail(@"usage: rn_m2v_ws_compositor BUNDLE [--x420|--x420-recovery|--encode|--p0|--pacing|--handoff|--draw|--pressure|--overflow]");
        setenv("RN_METAL_REQUEST", "1", 1);
        NSBundle *bundle = [NSBundle bundleWithPath:@(argv[1])];
        NSError *error = nil;
        if (![bundle loadAndReturnError:&error]) return fail(error.localizedDescription);
        Class cls = NSClassFromString(@"RedNaviMTLDevice");
        if (!cls) return fail(@"RedNaviMTLDevice missing");

        io_service_t service = 0;
        io_iterator_t it;
        if (IORegistryCreateIterator(kIOMainPortDefault, kIOServicePlane, kIORegistryIterateRecursively, &it) == KERN_SUCCESS) {
            io_object_t obj;
            while (!service && (obj = IOIteratorNext(it))) {
                if (IOObjectConformsTo(obj, "IOAccelerator")) service = obj;
                else IOObjectRelease(obj);
            }
        }
        id raw = ((id (*)(id, SEL))objc_msgSend)((id)cls, sel_registerName("alloc"));
        id device = ((id (*)(id, SEL, unsigned))objc_msgSend)(raw, sel_registerName("initWithAcceleratorPort:"), service);
        if (service) IOObjectRelease(service);
        if (!device) return fail(@"initWithAcceleratorPort failed");

        BOOL recovery = argc == 3 && !strcmp(argv[2], "--x420-recovery");
        if (recovery || (argc == 3 && !strcmp(argv[2], "--x420"))) {
            IOSurfaceRef s = rn_x420_fixture();
            BOOL ok = s && (recovery ? checkX420Recovery(device, s) : checkX420(device, s));
            if (s) CFRelease(s);
            if (!ok) return fail(@"x420 plane mirror, refresh or publication failed");
            puts("x420 two-plane reads, late edit and isolated luma write passed");
            return 0;
        }

        id core = load_library(device, @"/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib", &error);
        if (!core) return fail(error.localizedDescription ?: @"CoreDisplay metallib refused");
        id quartz = load_library(device, @"/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib", &error);
        if (!quartz) return fail(error.localizedDescription ?: @"QuartzCore metallib refused");
        printf("libraries: CoreDisplay %lu QuartzCore %lu\n",
               (unsigned long)[core functionNames].count, (unsigned long)[quartz functionNames].count);

        id<MTLFunction> vertex = [core newFunctionWithName:@"ViewportToNDC"];
        id<MTLFunction> fragment = [core newFunctionWithName:@"ColorFill"];
        MTLRenderPipelineDescriptor *pd = [MTLRenderPipelineDescriptor new];
        pd.vertexFunction = vertex;
        pd.fragmentFunction = fragment;
        pd.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
        id pso = [device newRenderPipelineStateWithDescriptor:pd error:&error];
        if (!pso) return fail(error.localizedDescription ?: @"ViewportToNDC+ColorFill refused");
        printf("ViewportToNDC+ColorFill: compiled\n");

        if (argc == 3 && !strcmp(argv[2], "--encode"))
            return checkEncode(device, pso) ? 0 : fail(@"offscreen encoder test failed");

        MTLFunctionConstantValues *gpuConstants = [MTLFunctionConstantValues new];
        uint32_t available = 0, optional = 0;
        [gpuConstants setConstantValue:&available type:MTLDataTypeUInt atIndex:0];
        [gpuConstants setConstantValue:&optional type:MTLDataTypeUInt atIndex:1];
        id<MTLFunction> gpuVertex = [core newFunctionWithName:@"ViewportToNDC"];
        id<MTLFunction> gpuFragment = [core newFunctionWithName:@"GPUPass" constantValues:gpuConstants error:&error];
        if (!gpuFragment) return fail(error.localizedDescription ?: @"GPUPass specialization failed");
        MTLRenderPipelineDescriptor *gp = [MTLRenderPipelineDescriptor new];
        gp.vertexFunction = gpuVertex;
        gp.fragmentFunction = gpuFragment;
        gp.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
        id gpso = [device newRenderPipelineStateWithDescriptor:gp error:&error];
        if (!gpso) return fail(error.localizedDescription ?: @"ViewportToNDC+GPUPass refused");
        printf("ViewportToNDC+GPUPass: compiled with constants\n");

        id<MTLFunction> fv = [quartz newFunctionWithName:@"fixed_vert_lph_spc"];
        id<MTLFunction> ff = [quartz newFunctionWithName:@"fixed_frag_lph_cph"];
        if (!fv || !ff) return fail(@"QuartzCore compositor functions missing");
        MTLRenderPipelineDescriptor *qd = [MTLRenderPipelineDescriptor new];
        qd.vertexFunction = fv;
        qd.fragmentFunction = ff;
        qd.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
        MTLVertexDescriptor *vd = [MTLVertexDescriptor vertexDescriptor];
        vd.attributes[0].format = MTLVertexFormatFloat4;
        vd.attributes[0].offset = 0;
        vd.attributes[0].bufferIndex = 0;
        vd.attributes[1].format = MTLVertexFormatFloat2;
        vd.attributes[1].offset = 16;
        vd.attributes[1].bufferIndex = 0;
        vd.attributes[2].format = MTLVertexFormatFloat2;
        vd.attributes[2].offset = 24;
        vd.attributes[2].bufferIndex = 0;
        vd.attributes[3].format = MTLVertexFormatHalf4;
        vd.attributes[3].offset = 32;
        vd.attributes[3].bufferIndex = 0;
        vd.attributes[4].format = MTLVertexFormatFloat;
        vd.attributes[4].offset = 40;
        vd.attributes[4].bufferIndex = 0;
        vd.layouts[0].stride = 44;
        vd.layouts[0].stepFunction = MTLVertexStepFunctionPerVertex;
        qd.vertexDescriptor = vd;
        id qpso = [device newRenderPipelineStateWithDescriptor:qd error:&error];
        if (!qpso) {
            return fail(error.localizedDescription ?: @"QuartzCore pipeline refused");
        } else {
            printf("fixed_vert_lph_spc+fixed_frag_lph_cph: compiled\n");
        }

        NSDictionary *props = @{
            (id)kIOSurfaceWidth: @1920,
            (id)kIOSurfaceHeight: @1080,
            (id)kIOSurfaceBytesPerRow: @7680,
            (id)kIOSurfaceBytesPerElement: @4,
            (id)kIOSurfacePixelFormat: @(0x42475241),
            (id)kIOSurfaceAllocSize: @(7680 * 1080),
        };
        IOSurfaceRef surface = IOSurfaceCreate((__bridge CFDictionaryRef)props);
        if (!surface) return fail(@"IOSurfaceCreate failed");
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm width:1920 height:1080 mipmapped:NO];
        td.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
        id<MTLTexture> tex = [device newTextureWithDescriptor:td iosurface:surface plane:0];
        if (!tex) { CFRelease(surface); return fail(@"1920x1080 IOSurface texture failed"); }
        printf("iosurface texture: %lux%lu format=%lu\n", (unsigned long)tex.width, (unsigned long)tex.height, (unsigned long)tex.pixelFormat);

        id<MTLCommandQueue> queue = [device newCommandQueue];
        if (argc == 3 && (!strcmp(argv[2], "--pressure") || !strcmp(argv[2], "--overflow"))) {
            BOOL ok = runWorkingSetDraw(device, queue, gpso, tex, td, props,
                                        !strcmp(argv[2], "--pressure") ? 32 : 66);
            CFRelease(surface);
            return ok ? 0 : fail(@"working set pixel or publication failure");
        }
        if (argc == 3 && !strcmp(argv[2], "--draw")) {
            BOOL ok = runDrawPass(device, queue, gpso, tex, td, MTLTextureUsageShaderRead, NO, 6) &&
                      runDrawPass(device, queue, gpso, tex, td, MTLTextureUsageUnknown, YES, 6) &&
                      runDrawPass(device, queue, gpso, tex, td, MTLTextureUsageUnknown, NO, 6);
            CFRelease(surface);
            return ok ? 0 : fail(@"CoreDisplay draw verification failed");
        }
        if (argc == 3 && !strcmp(argv[2], "--handoff")) {
            BOOL ok = runHandoff(queue, tex, surface);
            CFRelease(surface);
            return ok ? 0 : 1;
        }
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = tex;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        pass.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0, 1);
        id<MTLRenderCommandEncoder> enc = [cb renderCommandEncoderWithDescriptor:pass];
        if (!enc) { CFRelease(surface); return fail(@"render encoder failed"); }
        [enc setRenderPipelineState:pso];
        [enc setViewport:(MTLViewport){0, 0, 1920, 1080, 0, 1}];
        float verts[6] = {-1.f, -1.f, 3.f, -1.f, -1.f, 3.f};
        float uvs[6] = {0.f, 1.f, 2.f, 1.f, 0.f, -1.f};
        float mvp[16] = {1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1};
        float fill[4] = {0.25f, 0.50f, 0.75f, 1.0f};
        [enc setVertexBytes:verts length:sizeof(verts) atIndex:0];
        [enc setVertexBytes:uvs length:sizeof(uvs) atIndex:1];
        [enc setVertexBytes:mvp length:sizeof(mvp) atIndex:2];
        [enc setFragmentBytes:fill length:sizeof(fill) atIndex:0];
        [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        [enc endEncoding];
        const uint32_t before = IOSurfaceGetSeed(surface);
        [(id<RNDisplayCommit>)cb commitAndWaitUntilSubmitted];
        const uint32_t published = IOSurfaceGetSeed(surface);
        [cb waitUntilCompleted];
        if (cb.status != MTLCommandBufferStatusCompleted) {
            CFRelease(surface);
            return fail(cb.error.localizedDescription ?: @"command buffer did not complete");
        }
        if (published == before || published != IOSurfaceGetSeed(surface)) {
            CFRelease(surface);
            return fail(@"missing or repeated IOSurface publication");
        }

        uint8_t pixel[4] = {0};
        [tex getBytes:pixel bytesPerRow:4 fromRegion:MTLRegionMake2D(960, 540, 1, 1) mipmapLevel:0];
        printf("iosurface 1920x1080 center: [%u, %u, %u, %u]\n", pixel[0], pixel[1], pixel[2], pixel[3]);
        IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL);
        uint8_t *base = IOSurfaceGetBaseAddress(surface);
        uint8_t host[4];
        memcpy(host, base + 540 * 7680 + 960 * 4, 4);
        IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL);
        printf("iosurface host center: [%u, %u, %u, %u]\n", host[0], host[1], host[2], host[3]);

        if (argc == 3 && !strcmp(argv[2], "--p0")) {
            IOSurfaceRef output = IOSurfaceCreate((__bridge CFDictionaryRef)props);
            BOOL ok = output && runSurfaceOutput(device, queue, pso, td, tex, output);
            if (output) CFRelease(output);
            CFRelease(surface);
            return ok ? 0 : fail(@"P0 offscreen export or handoff failed");
        }
        if (argc == 3 && !strcmp(argv[2], "--pacing")) {
            IOSurfaceRef output = IOSurfaceCreate((__bridge CFDictionaryRef)props);
            BOOL ok = output && runSurfacePacing(device, queue, td, surface, output);
            if (output) CFRelease(output);
            CFRelease(surface);
            return ok ? 0 : fail(@"surface pacing verification failed");
        }

        // Exercise 0.0.42 IOSurface host-import cache across repeated wrappers
        // over the same live surface (concurrent and sequential reuse).
        @autoreleasepool {
            id<MTLTexture> tex2 = [device newTextureWithDescriptor:td iosurface:surface plane:0];
            if (!tex2) { CFRelease(surface); return fail(@"cached concurrent iosurface wrapper failed"); }
            (void)tex2;
        }
        tex = nil;
        @autoreleasepool {
            id<MTLTexture> tex3 = [device newTextureWithDescriptor:td iosurface:surface plane:0];
            if (!tex3) { CFRelease(surface); return fail(@"cached sequential iosurface wrapper failed"); }
            uint8_t reused[4] = {0};
            [tex3 getBytes:reused bytesPerRow:4 fromRegion:MTLRegionMake2D(960, 540, 1, 1) mipmapLevel:0];
            if (memcmp(reused, host, sizeof(reused)) != 0) {
                CFRelease(surface);
                return fail(@"cached iosurface wrapper pixel mismatch");
            }
        }
        CFRelease(surface);

        // Exercise 0.0.42 read-only shared memory fallback for NoCopy buffer & texture
        // (mirrors CoreAnimation r--/r-- SM=SHM uploads in WindowServer).
        size_t pg = (size_t)sysconf(_SC_PAGESIZE);
        uint8_t *roBuf = mmap(NULL, pg, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
        if (roBuf == MAP_FAILED) return fail(@"mmap roBuf failed");
        for (size_t i = 0; i < 64; i++) roBuf[i] = (uint8_t)(0x40 + i);
        if (mprotect(roBuf, pg, PROT_READ) != 0) { munmap(roBuf, pg); return fail(@"mprotect roBuf failed"); }
        __block int bufDeallocs = 0;
        @autoreleasepool {
            id<MTLBuffer> b = [device newBufferWithBytesNoCopy:roBuf length:pg options:MTLResourceStorageModeShared deallocator:^(void *p, NSUInteger l) {
                if (p == roBuf && l == pg) bufDeallocs++;
            }];
            if (!b || !b.contents || memcmp(b.contents, roBuf, 64) != 0) {
                munmap(roBuf, pg);
                return fail(@"read-only newBufferWithBytesNoCopy fallback failed");
            }
        }
        if (bufDeallocs != 1) { munmap(roBuf, pg); return fail(@"read-only buffer deallocator count mismatch"); }
        __block int texDeallocs = 0;
        @autoreleasepool {
            MTLTextureDescriptor *roTd = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm width:4 height:4 mipmapped:NO];
            roTd.usage = MTLTextureUsageShaderRead;
            id<MTLTexture> rt = [(id<RNDisplayCommit>)device newTextureWithBytesNoCopy:roBuf length:64 descriptor:roTd deallocator:^(void *p, NSUInteger l) {
                if (p == roBuf && l == 64) texDeallocs++;
            }];
            if (!rt) { munmap(roBuf, pg); return fail(@"read-only newTextureWithBytesNoCopy fallback failed"); }
            uint8_t got[64] = {0};
            [rt getBytes:got bytesPerRow:16 fromRegion:MTLRegionMake2D(0, 0, 4, 4) mipmapLevel:0];
            if (memcmp(got, roBuf, 64) != 0) { munmap(roBuf, pg); return fail(@"read-only texture pixel mismatch"); }
        }
        munmap(roBuf, pg);
        if (texDeallocs != 1) return fail(@"read-only texture deallocator count mismatch");

        // Exercise MTLStorageModePrivate buffer in VRAM (contents must be NULL).
        id<MTLBuffer> privBuf = [device newBufferWithLength:4096 options:MTLResourceStorageModePrivate];
        if (!privBuf || privBuf.contents != NULL || privBuf.gpuAddress == 0) {
            return fail(@"MTLStorageModePrivate buffer check failed");
        }
        printf("0.0.42 checks: iosurface cache, read-only NoCopy buffer/texture, private VRAM buffer passed\n");

        // ColorFill is RGBA (0.25,0.5,0.75,1); the destination is BGRA.
        if (!memcmp(pixel, host, sizeof(pixel)) && pixel[3] == 255 &&
            abs((int)pixel[0] - 191) <= 1 && abs((int)pixel[1] - 128) <= 1 && abs((int)pixel[2] - 64) <= 1) {
            printf("ws compositor probe passed\n");
            return 0;
        }
        return fail(@"BGRA mismatch between expected output, readback or IOSurface");
    }
}
