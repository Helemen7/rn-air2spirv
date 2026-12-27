// Isolated compositor workload. Neither surface is connected to a display.
#include <time.h>

static int pacingCompare(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static BOOL checkPixel(IOSurfaceRef surface, size_t x, size_t y, uint32_t expected) {
    if (IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL)) return NO;
    const uint8_t *row = (uint8_t *)IOSurfaceGetBaseAddress(surface) + y * IOSurfaceGetBytesPerRow(surface);
    uint32_t pixel = ((const uint32_t *)row)[x];
    if (IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL)) return NO;
    if (pixel != expected)
        fprintf(stderr, "pixel (%zu,%zu) got %08x expected %08x\n", x, y, pixel, expected);
    return pixel == expected;
}

// Copy a moving strip from each of six independent backing surfaces. One
// changes per frame. Check output and ensure source seeds stay untouched.
static BOOL runStrips(id<MTLDevice> device, id<MTLCommandQueue> queue,
                      MTLTextureDescriptor *td, IOSurfaceRef dst, id<MTLTexture> output) {
    enum { count = 6, frames = 80 };
    const NSUInteger w = td.width, h = td.height, rows = h/count;
    id<MTLTexture> inputs[count];
    uint32_t expected[count], seeds[count];
    double times[frames];
    MTLTextureDescriptor *source = [td copy];
    source.usage = MTLTextureUsageShaderRead;
    for (int j = 0; j < count; j++) {
        IOSurfaceRef s = IOSurfaceCreate((__bridge CFDictionaryRef)@{
            (id)kIOSurfaceWidth:@(w), (id)kIOSurfaceHeight:@(h), (id)kIOSurfaceBytesPerElement:@4,
            (id)kIOSurfacePixelFormat:@(0x42475241), (id)kIOSurfaceBytesPerRow:@(4*w)});
        if (!s) return NO;
        inputs[j] = [device newTextureWithDescriptor:source iosurface:s plane:0];
        CFRelease(s);
        if (!inputs[j]) return NO;
    }
    for (int i = 0; i < frames+count; i++) @autoreleasepool {
        int edit = i % count;
        IOSurfaceRef s = inputs[edit].iosurface;
        if (!s || IOSurfaceLock(s, 0, NULL)) return NO;
        expected[edit] = 0xff000000 | (uint32_t)(i+1) * 0x10203;
        for (NSUInteger y = 0; y < h; y++) {
            uint8_t *row = (uint8_t *)IOSurfaceGetBaseAddress(s) + IOSurfaceGetBytesPerRow(s)*y;
            ((uint32_t *)row)[w/2] = expected[edit];
        }
        if (IOSurfaceUnlock(s, 0, &seeds[edit])) return NO;
        if (i < count-1) continue;
        const uint64_t start = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
        if (!blit) return NO;
        for (int j = 0; j < count; j++) {
            [blit copyFromTexture:inputs[j] sourceSlice:0 sourceLevel:0
                     sourceOrigin:MTLOriginMake(0, (i*13+j*71)%(h-rows), 0)
                       sourceSize:MTLSizeMake(w,rows,1) toTexture:output
                 destinationSlice:0 destinationLevel:0 destinationOrigin:MTLOriginMake(0,j*rows,0)];
        }
        [blit endEncoding];
        if (![(id<RNDisplayCommit>)cb commitAndWaitUntilSubmitted]) return NO;
        if (i >= count) times[i-count] = (clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) - start)*1e-6;
        for (int j = 0; j < count; j++) {
            if (IOSurfaceGetSeed(inputs[j].iosurface) != seeds[j] ||
                !checkPixel(dst, w/2, j*rows+rows/2, expected[j])) return NO;
        }
    }
    qsort(times, frames, sizeof(double), pacingCompare);
    printf("offscreen six sources, one CPU edit per frame, %d frames, ms p50/p95 %.3f/%.3f\n",
           frames, times[39], times[75]);
    return YES;
}

static BOOL runSurfacePacing(id<MTLDevice> device, id<MTLCommandQueue> queue,
                             MTLTextureDescriptor *td, IOSurfaceRef src, IOSurfaceRef dst) {
    id<MTLTexture> writer = [device newTextureWithDescriptor:td iosurface:src plane:0];
    id<MTLTexture> reader = [device newTextureWithDescriptor:td iosurface:src plane:0];
    id<MTLTexture> output = [device newTextureWithDescriptor:td iosurface:dst plane:0];
    if (!writer || !reader || !output) return NO;
    const NSUInteger w = td.width, h = td.height;
    enum { warmup = 10, frames = 80 };
    double clear[frames], copy[frames], pair[frames];
    for (int i = -warmup; i < frames; ++i) @autoreleasepool {
        const uint64_t start = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = writer;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        pass.colorAttachments[0].clearColor = MTLClearColorMake(i & 1, 0, !(i & 1), 1);
        id<MTLRenderCommandEncoder> render = [cb renderCommandEncoderWithDescriptor:pass];
        if (!render) return NO;
        [render endEncoding];
        const uint32_t before = IOSurfaceGetSeed(src);
        if (![(id<RNDisplayCommit>)cb commitAndWaitUntilSubmitted] || before == IOSurfaceGetSeed(src)) return NO;
        const uint64_t middle = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        uint32_t expected = i & 1 ? 0xffff0000 : 0xff0000ff;
        if (!checkPixel(src, 0, 0, expected) || !checkPixel(src, w-1, h-1, expected)) return NO;
        cb = [queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
        if (!blit) return NO;
        [blit copyFromTexture:reader toTexture:output];
        [blit endEncoding];
        if (![(id<RNDisplayCommit>)cb commitAndWaitUntilSubmitted]) return NO;
        const uint64_t end = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        if (!checkPixel(dst, w/2, h/2, expected) || !checkPixel(dst, w-1, h-1, expected)) return NO;
        if (i >= 0) {
            clear[i] = (middle - start) * 1e-6;
            copy[i] = (end - middle) * 1e-6;
            pair[i] = (end - start) * 1e-6;
        }
    }
    qsort(clear, frames, sizeof(double), pacingCompare);
    qsort(copy, frames, sizeof(double), pacingCompare);
    qsort(pair, frames, sizeof(double), pacingCompare);
    printf("offscreen %lux%lu, %d pairs, ms p50/p95 clear %.3f/%.3f blit %.3f/%.3f total %.3f/%.3f\n",
           (unsigned long)w, (unsigned long)h, frames, clear[39], clear[75], copy[39], copy[75], pair[39], pair[75]);

    // A writer after encoding, before commit. Retain untouched destination pixels.
    id<MTLCommandBuffer> cb = [queue commandBuffer];
    id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
    if (!blit) return NO;
    [blit copyFromTexture:reader sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0)
               sourceSize:MTLSizeMake(16,16,1) toTexture:output destinationSlice:0 destinationLevel:0
        destinationOrigin:MTLOriginMake(0,0,0)];
    [blit endEncoding];
    if (IOSurfaceLock(src, 0, NULL)) return NO;
    *(uint32_t *)IOSurfaceGetBaseAddress(src) = 0xff71c95a;
    if (IOSurfaceUnlock(src, 0, NULL)) return NO;
    if (IOSurfaceLock(dst, 0, NULL)) return NO;
    ((uint32_t *)IOSurfaceGetBaseAddress(dst))[w-1] = 0xffa50313;
    if (IOSurfaceUnlock(dst, 0, NULL)) return NO;
    if (![(id<RNDisplayCommit>)cb commitAndWaitUntilSubmitted] ||
        !checkPixel(dst, 0, 0, 0xff71c95a) || !checkPixel(dst, w-1, 0, 0xffa50313)) return NO;
    puts("surface pacing: alternating frames, independent reader, external edits and partial store passed");
    return runStrips(device, queue, td, dst, output);
}

// The legacy CPU display consumer can start copying as soon as a scheduling
// wait returns. Observe the unlock seed before touching any host pixels.
static BOOL runHandoff(id<MTLCommandQueue> queue, id<MTLTexture> tex, IOSurfaceRef surface) {
    enum { frames = 80 };
    int early = 0;
    for (int i = 0; i < frames; ++i) @autoreleasepool {
        MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = tex;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        pass.colorAttachments[0].clearColor = MTLClearColorMake(i & 1, 0, !(i & 1), 1);
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        id<MTLRenderCommandEncoder> enc = [cb renderCommandEncoderWithDescriptor:pass];
        if (!enc) return NO;
        [enc endEncoding];
        uint32_t seed = IOSurfaceGetSeed(surface);
        if (i & 2) [(id<RNDisplayCommit>)cb commitAndWaitUntilScheduled];
        else { [cb commit]; [cb waitUntilScheduled]; }
        if (IOSurfaceGetSeed(surface) == seed) {
            early++;
            [cb waitUntilCompleted]; // never read a GPU write in progress
        }
        if (cb.error || IOSurfaceGetSeed(surface) == seed) return NO;
        if (IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL)) return NO;
        uint32_t expected = i & 1 ? 0xffff0000 : 0xff0000ff;
        size_t pitch = IOSurfaceGetBytesPerRow(surface), height = tex.height, width = tex.width;
        const uint8_t *base = IOSurfaceGetBaseAddress(surface);
        BOOL valid = YES;
        for (size_t y = 0; y < height; ++y) {
            const uint32_t *row = (const uint32_t *)(base + pitch*y);
            for (size_t x = 0; x < width; x++) if (row[x] != expected) { valid = NO; break; }
        }
        if (IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL) || !valid) return NO;
        [cb waitUntilCompleted];
        if (cb.error) return NO;
    }
    printf("offscreen scheduling waits returned before IOSurface publication: %d/%d, all completed pixels verified\n", early, frames);
    return early == 0;
}

// Exercise the CoreDisplay fragment shader with both repeated wrappers of a
// single surface and separate surfaces. All sources are sampled, never written.
static BOOL runDrawPass(id<MTLDevice> device, id<MTLCommandQueue> queue,
                        id<MTLRenderPipelineState> pipeline, id<MTLTexture> output,
                        MTLTextureDescriptor *td, MTLTextureUsage usage, BOOL repeat, int layers) {
    enum { maxLayers = 12, frames = 64, warmup = 4 };
    if (layers < 1 || layers > maxLayers || td.height % layers != 0) return NO;
    const NSUInteger w = td.width, h = td.height, rows = h / layers;
    id<MTLTexture> inputs[maxLayers];
    uint32_t expected[maxLayers], seeds[maxLayers];
    MTLTextureDescriptor *source = [td copy];
    source.usage = usage;
    MTLSamplerDescriptor *sd = [MTLSamplerDescriptor new];
    sd.minFilter = sd.magFilter = MTLSamplerMinMagFilterNearest;
    id<MTLSamplerState> sampler = [device newSamplerStateWithDescriptor:sd];
    if (!sampler) return NO;
    for (int j = 0; j < layers; j++) {
        if (repeat && j > 0) {
            inputs[j] = [device newTextureWithDescriptor:source iosurface:inputs[0].iosurface plane:0];
            expected[j] = expected[0];
            seeds[j] = seeds[0];
        } else {
            IOSurfaceRef s = IOSurfaceCreate((__bridge CFDictionaryRef)@{
                (id)kIOSurfaceWidth:@(w), (id)kIOSurfaceHeight:@(h), (id)kIOSurfaceBytesPerElement:@4,
                (id)kIOSurfacePixelFormat:@(0x42475241), (id)kIOSurfaceBytesPerRow:@(4*w)});
            if (!s) return NO;
            if (IOSurfaceLock(s, 0, NULL)) { CFRelease(s); return NO; }
            expected[j] = 0xff201010 + j * 0x102020;
            memset_pattern4(IOSurfaceGetBaseAddress(s), &expected[j], IOSurfaceGetAllocSize(s));
            if (IOSurfaceUnlock(s, 0, &seeds[j])) { CFRelease(s); return NO; }
            inputs[j] = [device newTextureWithDescriptor:source iosurface:s plane:0];
            CFRelease(s);
        }
        if (!inputs[j]) return NO;
    }
    const float verts[] = {-1, -1, 3, -1, -1, 3};
    const float uv[] = {0, 1, 2, 1, 0, -1};
    const float mvp[] = {1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1};
    const uint32_t enabled = 0;
    double wall[frames], schedule[frames], queued[frames], gpu[frames];
    for (int i = -warmup; i < frames; i++) @autoreleasepool {
        uint32_t before = IOSurfaceGetSeed(output.iosurface);
        uint64_t start = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = output;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        id<MTLRenderCommandEncoder> enc = [cb renderCommandEncoderWithDescriptor:pass];
        if (!enc) return NO;
        // Binding before the pipeline is legal, as is replacing a live binding.
        [enc setFragmentTexture:inputs[0] atIndex:0];
        [enc setRenderPipelineState:pipeline];
        [enc setViewport:(MTLViewport){0, 0, w, h, 0, 1}];
        [enc setVertexBytes:verts length:sizeof(verts) atIndex:0];
        [enc setVertexBytes:uv length:sizeof(uv) atIndex:1];
        [enc setVertexBytes:mvp length:sizeof(mvp) atIndex:2];
        [enc setFragmentBytes:&enabled length:sizeof(enabled) atIndex:0];
        [enc setFragmentSamplerState:sampler atIndex:0];
        int phase = (i + warmup) % layers;
        for (int j = 0; j < layers; j++) {
            [enc setScissorRect:(MTLScissorRect){0, j*rows, w, rows}];
            [enc setFragmentTexture:inputs[(phase+j)%layers] atIndex:0];
            [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        }
        [enc endEncoding];
        if (![(id<RNDisplayCommit>)cb commitAndWaitUntilSubmitted]) {
            fprintf(stderr, "CoreDisplay draw failed: %s\n", cb.error.localizedDescription.UTF8String);
            return NO;
        }
        if (i >= 0) {
            wall[i] = (clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) - start)*1e-6;
            schedule[i] = (cb.kernelEndTime - cb.kernelStartTime)*1e3;
            queued[i] = (cb.GPUStartTime - cb.kernelEndTime)*1e3;
            gpu[i] = (cb.GPUEndTime - cb.GPUStartTime)*1e3;
        }
        if (before == IOSurfaceGetSeed(output.iosurface)) return NO;
        for (int j = 0; j < layers; ++j) {
            if (seeds[j] != IOSurfaceGetSeed(inputs[j].iosurface) ||
                !checkPixel(output.iosurface, w/2, rows*j + rows/2, expected[(phase+j)%layers])) return NO;
        }
    }
    printf("GPUPass %d draws, %d sources, usage=%lu, %d frames, ms p50/p95", layers,
           repeat ? 1 : layers, (unsigned long)usage, frames);
    double *times[] = {wall, schedule, queued, gpu};
    const char *names[] = {"wall", "schedule", "queued", "GPU"};
    for (int i = 0; i < 4; ++i) {
        qsort(times[i], frames, sizeof(double), pacingCompare);
        printf(" %s %.3f/%.3f", names[i], times[i][frames/2-1], times[i][frames*95/100]);
    }
    puts("");
    return YES;
}

// Keep earlier imports alive while a different group becomes visible. This
// exercises the budget fallback without using any real window contents.
static BOOL runWorkingSetDraw(id<MTLDevice> device, id<MTLCommandQueue> queue,
                              id<MTLRenderPipelineState> pipeline, id<MTLTexture> output,
                              MTLTextureDescriptor *td, NSDictionary *props, int held) {
    __attribute__((objc_precise_lifetime)) NSMutableArray *pinned = [NSMutableArray array];
    for (int i = 0; i < held; ++i) {
        IOSurfaceRef s = IOSurfaceCreate((__bridge CFDictionaryRef)props);
        if (!s) return NO;
        id<MTLTexture> t = [device newTextureWithDescriptor:td iosurface:s plane:0];
        CFRelease(s);
        if (!t) return NO;
        [pinned addObject:t];
    }
    printf("Working set: %lu retained 1080p surfaces, 12 active, one output\n",
           (unsigned long)pinned.count);
    return runDrawPass(device, queue, pipeline, output, td, td.usage, NO, 12);
}
