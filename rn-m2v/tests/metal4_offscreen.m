// SPDX-License-Identifier: LGPL-3.0-or-later
// Build only in test-metal4.sh. Explicit invocation requires an approved
// offscreen bundle and a separate recovery path. No desktop or presentation.
#import <Foundation/Foundation.h>
#import "../plugin/metal4_feedback.h"
#include <time.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "metal4_offscreen:%d: %s\n", __LINE__, #x); return 1; } } while (0)
@interface NSObject (RN4Probe)
- (instancetype)initWithAcceleratorPort:(unsigned)port;
@end

static uint64_t now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000 + (uint64_t)t.tv_nsec;
}
static int compare(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return (x > y) - (x < y);
}

static BOOL complete(id<MTL4CommandQueue, RNM2V4QueueFeedback> queue, const id<MTL4CommandBuffer> *batch,
                     NSUInteger n) {
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block NSError *error = nil;
    MTL4CommitFeedbackHandler handler = ^(id<MTL4CommitFeedback> feedback) {
        error = feedback.error;
        dispatch_semaphore_signal(done);
    };
    // Always use the same explicit feedback path in the timing loop. The
    // host test exercises both public commit overloads and unsupported options.
    [queue rnCommit:batch count:n feedback:handler];
    if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_SEC))) {
        fprintf(stderr, "Metal 4 completion timeout\n"); return NO;
    }
    if (error) NSLog(@"Metal 4 completion: %@", error);
    return !error;
}

static int run(id<MTLDevice> dev, id<MTLComputePipelineState> pso, BOOL stress) {
    enum { ROUNDS = 128 };
    uint64_t old[ROUNDS], modern[ROUNDS];
    uint32_t words[] = {0xa5a51234, 0xc0de5678, 0x76000033, 0xfeedface};
    NSError *error = nil;
    id<MTLBuffer> input = [dev newBufferWithLength:16 options:MTLResourceStorageModeShared];
    id<MTLBuffer> legacy = [dev newBufferWithLength:16 options:MTLResourceStorageModeShared];
    id<MTLBuffer> output = [dev newBufferWithLength:16 options:MTLResourceStorageModeShared];
    CHECK(input.contents && output.contents && legacy.contents && input.gpuAddress && output.gpuAddress);
    id<MTLCommandQueue> oldQueue = [dev newCommandQueue];
    id<MTL4CommandQueue, RNM2V4QueueFeedback> q = (id)[dev newMTL4CommandQueue];
    id<MTL4CommandAllocator> a = [dev newCommandAllocator];
    id<MTL4CommandBuffer> batch[] = {[dev newCommandBuffer], [dev newCommandBuffer]};
    MTL4ArgumentTableDescriptor *d = [MTL4ArgumentTableDescriptor new];
    d.maxBufferBindCount = 2;
    d.initializeBindings = YES;
    id<MTL4ArgumentTable> table = [dev newArgumentTableWithDescriptor:d error:&error];
    CHECK(oldQueue && q && a && batch[0] && batch[1] && table && !error);
    CHECK([q conformsToProtocol:@protocol(RNM2V4QueueFeedback)]);
    id<MTLResidencySet> set = [dev newResidencySetWithDescriptor:[MTLResidencySetDescriptor new] error:&error];
    CHECK(set && !error);
    [set addAllocation:input]; [set addAllocation:output]; [set commit];
    [q addResidencySet:set];
    MTLSize one = MTLSizeMake(1,1,1);
    unsigned rounds = stress ? ROUNDS : 1, warm = stress ? 8 : 0;
    uint64_t peak = 0;
    for (unsigned r = 0; r < rounds + warm; r++) @autoreleasepool {
        words[0] = 0xa5a51234 ^ r;
        memcpy(input.contents, words, sizeof(words));
        words[3] = 0xfeedface;
        uint32_t cleared[] = {0,0,0,words[3]};
        memcpy(legacy.contents, cleared, 16); memcpy(output.contents, cleared, 16);
        // Alternate which path goes first. Both read the same inputs and
        // wait for their final output, including all CPU encoding costs.
        for (unsigned arm = 0; arm < 2; arm++) {
            if (!((r + arm) & 1)) {
                uint64_t start = now();
                id<MTLCommandBuffer> last = nil;
                for (unsigned i = 0; i < 2; i++) {
                    id<MTLCommandBuffer> cmd = [oldQueue commandBuffer];
                    id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
                    CHECK(enc);
                    [enc setComputePipelineState:pso];
                    for (unsigned j = i * 2; j < (i ? 3U : 2U); j++) {
                        [enc setBuffer:input offset:4*j atIndex:0];
                        [enc setBuffer:legacy offset:4*j atIndex:1];
                        if (j == 1) [enc dispatchThreads:one threadsPerThreadgroup:one];
                        else [enc dispatchThreadgroups:one threadsPerThreadgroup:one];
                    }
                    [enc endEncoding]; [cmd commit];
                    if (last) {
                        [last waitUntilCompleted];
                        CHECK(last.status == MTLCommandBufferStatusCompleted);
                    }
                    last = cmd;
                }
                [last waitUntilCompleted];
                if (r >= warm) old[r-warm] = now() - start;
                CHECK(last.status == MTLCommandBufferStatusCompleted && !memcmp(legacy.contents, words, 16));
            } else {
                uint64_t start = now();
                for (unsigned i = 0; i < 2; i++) {
                    [batch[i] beginCommandBufferWithAllocator:a];
                    id<MTL4ComputeCommandEncoder> enc = [batch[i] computeCommandEncoder];
                    CHECK(enc);
                    [enc setComputePipelineState:pso];
                    [enc setArgumentTable:table];
                    for (unsigned j = i * 2; j < (i ? 3U : 2U); j++) {
                        [table setAddress:input.gpuAddress + 4*j atIndex:0];
                        [table setAddress:output.gpuAddress + 4*j atIndex:1];
                        if (j == 1) [enc dispatchThreads:one threadsPerThreadgroup:one];
                        else [enc dispatchThreadgroups:one threadsPerThreadgroup:one];
                    }
                    [enc endEncoding]; [batch[i] endCommandBuffer];
                }
                // These writes must not redirect the recorded commands.
                [table setAddress:0 atIndex:0]; [table setAddress:0 atIndex:1];
                CHECK(complete(q, batch, 2));
                if (r >= warm) modern[r-warm] = now() - start;
                CHECK(!memcmp(output.contents, words, 16));
                if ([a allocatedSize] > peak) peak = [a allocatedSize];
                [a reset];
            }
        }
    }
    [q removeResidencySet:set];
    printf("copy_word: %u legacy and Metal 4 readbacks matched, guard intact, peak pages %llu bytes\n",
           rounds, (unsigned long long)peak);
    if (stress) {
        qsort(old, rounds, sizeof(*old), compare);
        qsort(modern, rounds, sizeof(*modern), compare);
        printf("CPU encode through completion (ns, 8 warmup pairs excluded) p50/p99 old %llu/%llu Metal 4 %llu/%llu\n",
            (unsigned long long)old[63], (unsigned long long)old[126],
            (unsigned long long)modern[63], (unsigned long long)modern[126]);
    }

    // Verify actual transitions and data dependencies, including a resumed
    // dispatch that uses the unchanged table to overwrite the zero fill.
    [set addAllocation:legacy]; [set commit];
    uint32_t blank[] = {0, 0, 0, words[3]};
    memcpy(output.contents, blank, 16); memcpy(legacy.contents, blank, 16);
    [batch[0] beginCommandBufferWithAllocator:a];
    [batch[0] useResidencySet:set];
    id<MTL4ComputeCommandEncoder> mixed = [batch[0] computeCommandEncoder];
    CHECK(mixed);
    [table setAddress:input.gpuAddress atIndex:0];
    [table setAddress:output.gpuAddress atIndex:1];
    [mixed setArgumentTable:table]; [mixed setComputePipelineState:pso];
    [mixed dispatchThreadgroups:one threadsPerThreadgroup:one];
    [mixed barrierAfterEncoderStages:MTLStageDispatch beforeEncoderStages:MTLStageBlit
                   visibilityOptions:MTL4VisibilityOptionDevice];
    [mixed copyFromBuffer:output sourceOffset:0 toBuffer:legacy destinationOffset:8 size:4];
    [mixed fillBuffer:legacy range:NSMakeRange(4,4) value:0x33];
    [mixed barrierAfterEncoderStages:MTLStageBlit beforeEncoderStages:MTLStageBlit
                   visibilityOptions:MTL4VisibilityOptionDevice];
    [mixed fillBuffer:output range:NSMakeRange(0,4) value:0];
    [mixed barrierAfterEncoderStages:MTLStageBlit beforeEncoderStages:MTLStageDispatch
                   visibilityOptions:MTL4VisibilityOptionDevice];
    [mixed dispatchThreads:one threadsPerThreadgroup:one];
    [mixed endEncoding]; [batch[0] endCommandBuffer];
    CHECK(complete(q, batch, 1));
    uint32_t copied[] = {0, 0x33333333, words[0], words[3]};
    blank[0] = words[0];
    CHECK(!memcmp(legacy.contents, copied, 16) && !memcmp(output.contents, blank, 16));
    [a reset];
    puts("Dispatch, copy, fill and resumed dispatch readbacks matched");

    // Explicit event dependency between two distinct Metal 4 queues. The
    // second command reads the first one's output through an indirect grid.
    id<MTL4CommandQueue, RNM2V4QueueFeedback> consumer = (id)[dev newMTL4CommandQueue];
    id<MTLEvent> event = [dev newEvent];
    id<MTLBuffer> grid = [dev newBufferWithLength:12 options:MTLResourceStorageModeShared];
    CHECK(consumer && event && grid.contents && grid.gpuAddress && legacy.gpuAddress);
    const uint32_t counts[] = {1,1,1};
    memcpy(grid.contents, counts, 12);
    memset(output.contents, 0, 16); memset(legacy.contents, 0, 16);
    [set addAllocation:grid]; [set commit];
    [batch[0] beginCommandBufferWithAllocator:a];
    [batch[0] useResidencySet:set];
    id<MTL4ComputeCommandEncoder> producer = [batch[0] computeCommandEncoder];
    CHECK(producer);
    [producer setComputePipelineState:pso]; [producer setArgumentTable:table];
    [table setAddress:input.gpuAddress+8 atIndex:0];
    [table setAddress:output.gpuAddress atIndex:1];
    [producer dispatchThreadgroups:one threadsPerThreadgroup:one];
    [producer endEncoding]; [batch[0] endCommandBuffer];
    [q commit:batch count:1];
    [q signalEvent:event value:1];
    [consumer waitForEvent:event value:1];
    [batch[1] beginCommandBufferWithAllocator:a];
    [batch[1] useResidencySet:set];
    id<MTL4ComputeCommandEncoder> reader = [batch[1] computeCommandEncoder];
    CHECK(reader);
    [reader setComputePipelineState:pso]; [reader setArgumentTable:table];
    [table setAddress:output.gpuAddress atIndex:0];
    [table setAddress:legacy.gpuAddress atIndex:1];
    [reader dispatchThreadgroupsWithIndirectBuffer:grid.gpuAddress threadsPerThreadgroup:one];
    [reader endEncoding]; [batch[1] endCommandBuffer];
    CHECK(complete(consumer, &batch[1], 1));
    CHECK(*(uint32_t *)legacy.contents == words[2]);
    puts("Two-queue event and indirect dispatch readback matched");
    return 0;
}

static void afterBlit(id<MTL4ComputeCommandEncoder> enc) {
    [enc barrierAfterEncoderStages:MTLStageBlit beforeEncoderStages:MTLStageBlit
                 visibilityOptions:MTL4VisibilityOptionDevice];
}

static int transfers(id<MTLDevice> dev) {
    MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
        width:4 height:4 mipmapped:YES];
    d.usage = MTLTextureUsageShaderRead;
    d.storageMode = MTLStorageModePrivate;
    id<MTLTexture> src = [dev newTextureWithDescriptor:d], dst = [dev newTextureWithDescriptor:d];
    id<MTLBuffer> upload = [dev newBufferWithLength:80 options:MTLResourceStorageModeShared];
    id<MTLBuffer> read = [dev newBufferWithLength:80 options:MTLResourceStorageModeShared];
    id<MTL4CommandQueue, RNM2V4QueueFeedback> q = (id)[dev newMTL4CommandQueue];
    id<MTL4CommandAllocator> a = [dev newCommandAllocator];
    id<MTL4CommandBuffer> cb = [dev newCommandBuffer];
    CHECK(q && a && cb && src && dst && upload.contents && read.contents);
    const uint32_t solid = 0xffff00ff, guard = 0x7a7a7a7a;
    uint32_t words[20];
    for (unsigned i = 0; i < 20; i++) words[i] = i % 5 ? solid : guard;
    memcpy(upload.contents, words, 80);
    memset(read.contents, 0x7a, 80);
    [cb beginCommandBufferWithAllocator:a];
    id<MTL4ComputeCommandEncoder> e = [cb computeCommandEncoder];
    CHECK(e);
    MTLOrigin zero = MTLOriginMake(0,0,0);
    [e copyFromBuffer:upload sourceOffset:4 sourceBytesPerRow:20 sourceBytesPerImage:0
        sourceSize:MTLSizeMake(4,4,1) toTexture:src destinationSlice:0 destinationLevel:0
        destinationOrigin:zero options:MTLBlitOptionNone];
    afterBlit(e);
    [e generateMipmapsForTexture:src];
    afterBlit(e);
    [e copyFromTexture:src toTexture:dst];
    afterBlit(e);
    // Check base-level subregion, 2x2 mip and final 1x1 mip with padding.
    [e copyFromTexture:dst sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(1,2,0)
        sourceSize:MTLSizeMake(2,2,1) toBuffer:read destinationOffset:4
        destinationBytesPerRow:12 destinationBytesPerImage:0];
    [e copyFromTexture:dst sourceSlice:0 sourceLevel:1 sourceOrigin:zero
        sourceSize:MTLSizeMake(2,2,1) toBuffer:read destinationOffset:32
        destinationBytesPerRow:8 destinationBytesPerImage:0];
    [e copyFromTexture:dst sourceSlice:0 sourceLevel:2 sourceOrigin:zero
        sourceSize:MTLSizeMake(1,1,1) toBuffer:read destinationOffset:76
        destinationBytesPerRow:4 destinationBytesPerImage:0];
    CHECK([e stages] == MTLStageBlit);
    [e endEncoding]; [cb endCommandBuffer];
    CHECK(complete(q, &cb, 1));
    memcpy(words, read.contents, 80);
    for (unsigned i = 0; i < 20; i++) {
        BOOL written = i == 1 || i == 2 || i == 4 || i == 5 || (i >= 8 && i < 12) || i == 19;
        CHECK(words[i] == (written ? solid : guard));
    }
    [a reset];
    puts("RGBA8 upload, mipmaps, texture copy and readback matched, padding intact");
    return 0;
}

static int sample(id<MTLDevice> dev, id<MTLComputePipelineState> pso) {
    NSError *error = nil;
    id<MTL4CommandQueue, RNM2V4QueueFeedback> q = (id)[dev newMTL4CommandQueue];
    id<MTL4CommandAllocator> a = [dev newCommandAllocator];
    id<MTL4CommandBuffer> cb = [dev newCommandBuffer];
    MTL4ArgumentTableDescriptor *d = [MTL4ArgumentTableDescriptor new];
    d.maxBufferBindCount = 1;
    d.maxTextureBindCount = 4;
    d.maxSamplerStateBindCount = 3;
    d.initializeBindings = YES;
    id<MTL4ArgumentTable> table = [dev newArgumentTableWithDescriptor:d error:&error];
    CHECK(q && a && cb && table && !error);
    MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
        width:2 height:1 mipmapped:NO];
    td.storageMode = MTLStorageModeShared;
    td.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> rg = [dev newTextureWithDescriptor:td], bw = [dev newTextureWithDescriptor:td];
    const uint8_t redGreen[] = {255,0,0,255, 0,255,0,255};
    const uint8_t blueWhite[] = {0,0,255,255, 255,255,255,255};
    CHECK(rg.gpuResourceID._impl && bw.gpuResourceID._impl && rg.gpuResourceID._impl != bw.gpuResourceID._impl);
    [rg replaceRegion:MTLRegionMake2D(0,0,2,1) mipmapLevel:0 withBytes:redGreen bytesPerRow:8];
    [bw replaceRegion:MTLRegionMake2D(0,0,2,1) mipmapLevel:0 withBytes:blueWhite bytesPerRow:8];
    MTLSamplerDescriptor *sd = [MTLSamplerDescriptor new];
    sd.minFilter = sd.magFilter = MTLSamplerMinMagFilterNearest;
    sd.normalizedCoordinates = YES;
    sd.supportArgumentBuffers = YES;
    sd.sAddressMode = MTLSamplerAddressModeRepeat;
    id<MTLSamplerState> repeat = [dev newSamplerStateWithDescriptor:sd];
    sd.sAddressMode = MTLSamplerAddressModeClampToEdge;
    id<MTLSamplerState> clamp = [dev newSamplerStateWithDescriptor:sd];
    CHECK(repeat.gpuResourceID._impl && clamp.gpuResourceID._impl &&
        repeat.gpuResourceID._impl != clamp.gpuResourceID._impl);
    __attribute__((objc_precise_lifetime)) id<MTLBuffer> out = [dev newBufferWithLength:64 options:MTLResourceStorageModeShared];
    CHECK(out.contents && out.gpuAddress && !(out.gpuAddress & 15));
    float *actual = out.contents;
    for (unsigned i = 0; i < 16; i++) actual[i] = -42.0f;
    id<MTLResidencySet> set = [dev newResidencySetWithDescriptor:[MTLResidencySetDescriptor new] error:&error];
    CHECK(set && !error);
    [set addAllocation:rg]; [set addAllocation:bw]; [set addAllocation:out]; [set commit];
    [cb beginCommandBufferWithAllocator:a];
    [cb useResidencySet:set];
    id<MTL4ComputeCommandEncoder> e = [cb computeCommandEncoder];
    CHECK(e);
    [e setComputePipelineState:pso]; [e setArgumentTable:table];
    MTLSize one = MTLSizeMake(1,1,1);
    [table setTexture:rg.gpuResourceID atIndex:3];
    [table setSamplerState:repeat.gpuResourceID atIndex:2];
    [table setAddress:out.gpuAddress atIndex:0];
    [e dispatchThreads:one threadsPerThreadgroup:one]; // repeat selects red
    [table setSamplerState:clamp.gpuResourceID atIndex:2];
    [table setAddress:out.gpuAddress + 16 atIndex:0];
    [e dispatchThreads:one threadsPerThreadgroup:one]; // clamp selects green
    [table setTexture:bw.gpuResourceID atIndex:3];
    [table setAddress:out.gpuAddress + 32 atIndex:0];
    [e dispatchThreads:one threadsPerThreadgroup:one]; // clamp on the new image selects white
    [e endEncoding]; [cb endCommandBuffer];
    [table setTexture:(MTLResourceID){0} atIndex:3];
    [table setSamplerState:(MTLResourceID){0} atIndex:2];
    [table setAddress:0 atIndex:0];
    repeat = nil; clamp = nil;
    CHECK(complete(q, &cb, 1));
    const float expected[] = {1,0,0,1, 0,1,0,1, 1,1,1,1, -42,-42,-42,-42};
    for (unsigned i = 0; i < 16; i++) CHECK(actual[i] == expected[i]);
    [a reset];
    puts("sample_rgba: repeat red, clamp green, rebound texture white, guard intact");
    return 0;
}

// Explicit and GPU-selected ranges each run exactly one of three commands.
// Command 0 would change the first guard if either range were ignored.
static int indirect(id<MTLDevice> dev, id<MTLComputePipelineState> pso) {
    CHECK(pso.supportIndirectCommandBuffers);
    id<MTLBuffer> input = [dev newBufferWithLength:16 options:MTLResourceStorageModeShared];
    id<MTLBuffer> output = [dev newBufferWithLength:16 options:MTLResourceStorageModeShared];
    id<MTLBuffer> range = [dev newBufferWithLength:12 options:MTLResourceStorageModeShared];
    CHECK(input.contents && output.contents && range.contents && range.gpuAddress);
    const uint32_t source[] = {9, 0xc0de5678, 0x76000033, 0};
    const uint32_t selected[] = {0xbaadbeef, 2, 1};
    const uint32_t blank[] = {0xdeadbeef, 0, 0, 0xfeedface};
    memcpy(input.contents, source, sizeof(source));
    memcpy(output.contents, blank, sizeof(blank));
    memcpy(range.contents, selected, sizeof(selected));

    MTLIndirectCommandBufferDescriptor *desc = [MTLIndirectCommandBufferDescriptor new];
    desc.commandTypes = MTLIndirectCommandTypeConcurrentDispatch;
    desc.inheritPipelineState = NO;
    desc.inheritBuffers = NO;
    desc.inheritDepthStencilState = desc.inheritDepthBias = desc.inheritDepthClipMode = YES;
    desc.inheritCullMode = desc.inheritFrontFacingWinding = desc.inheritTriangleFillMode = YES;
    desc.maxKernelBufferBindCount = 2;
    id<MTLIndirectCommandBuffer> commands = [dev newIndirectCommandBufferWithDescriptor:desc
        maxCommandCount:3 options:MTLResourceStorageModePrivate];
    CHECK(commands);
    MTLSize one = MTLSizeMake(1,1,1);
    for (NSUInteger i = 0; i < 3; i++) {
        id<MTLIndirectComputeCommand> item = [commands indirectComputeCommandAtIndex:i];
        CHECK(item);
        [item setComputePipelineState:pso];
        [item setKernelBuffer:input offset:4*i atIndex:0];
        [item setKernelBuffer:output offset:4*i atIndex:1];
        [item concurrentDispatchThreadgroups:one threadsPerThreadgroup:one];
    }
    NSError *error = nil;
    id<MTL4CommandQueue, RNM2V4QueueFeedback> q = (id)[dev newMTL4CommandQueue];
    id<MTL4CommandAllocator> a = [dev newCommandAllocator];
    id<MTL4CommandBuffer> cb = [dev newCommandBuffer];
    id<MTLResidencySet> set = [dev newResidencySetWithDescriptor:[MTLResidencySetDescriptor new] error:&error];
    CHECK(q && a && cb && set && !error);
    [set addAllocation:input]; [set addAllocation:output];
    [set addAllocation:range]; [set addAllocation:pso]; [set commit];
    [q addResidencySet:set];
    for (unsigned pass = 0; pass < 2; pass++) {
        [cb beginCommandBufferWithAllocator:a];
        id<MTL4ComputeCommandEncoder> e = [cb computeCommandEncoder];
        CHECK(e);
        if (!pass) [e executeCommandsInBuffer:commands withRange:NSMakeRange(1,1)];
        else [e executeCommandsInBuffer:commands indirectBuffer:range.gpuAddress+4];
        [e endEncoding]; [cb endCommandBuffer];
        CHECK(complete(q, &cb, 1));
        uint32_t expected[] = {blank[0], source[1], pass ? source[2] : 0, blank[3]};
        CHECK(!memcmp(output.contents, expected, sizeof(expected)));
        [a reset];
    }
    puts("ICB: explicit range 1 and GPU range 2 selected, both guards intact");
    return 0;
}

static id<MTLComputePipelineState> kernel(id<MTLDevice> device, NSString *directory, NSString *name, BOOL icb) {
    NSString *path = [directory stringByAppendingPathComponent:[name stringByAppendingPathExtension:@"bc"]];
    NSData *bc = [NSData dataWithContentsOfFile:path];
    if (!bc.length) { NSLog(@"missing fixture %@", path); return nil; }
    dispatch_data_t data = dispatch_data_create(bc.bytes, bc.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    NSError *error = nil;
    id<MTLLibrary> lib = [device newLibraryWithData:data error:&error];
    id<MTLFunction> fn = [lib newFunctionWithName:name];
    id<MTLComputePipelineState> pso = nil;
    if (fn && icb) {
        MTLComputePipelineDescriptor *d = [MTLComputePipelineDescriptor new];
        d.computeFunction = fn;
        d.supportIndirectCommandBuffers = YES;
        pso = [device newComputePipelineStateWithDescriptor:d options:MTLPipelineOptionNone
            reflection:NULL error:&error];
    } else if (fn) pso = [device newComputePipelineStateWithFunction:fn error:&error];
    if (!pso) NSLog(@"%@: %@", name, error);
    return pso;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if ((argc != 4 && argc != 5) || strcmp(argv[1], "--offscreen") ||
            (argc == 5 && strcmp(argv[4], "--stress"))) {
            fprintf(stderr, "usage: rn_m2v_plugin_test --offscreen ABSOLUTE_PROBE_BUNDLE FIXTURE_DIR [--stress]\n");
            return 2;
        }
        NSString *path = @(argv[2]);
        CHECK(path.isAbsolutePath && [path.lastPathComponent isEqual:@"RedNaviM2VDriver.bundle"]);
        NSError *error = nil;
        NSBundle *bundle = [NSBundle bundleWithPath:path];
        CHECK([bundle loadAndReturnError:&error]);
        Class cls = NSClassFromString(@"RedNaviM2VDevice");
        id<MTLDevice> dev = [[cls alloc] initWithAcceleratorPort:0];
        CHECK(dev);
        NSString *directory = @(argv[3]);
        id<MTLComputePipelineState> copy = kernel(dev, directory, @"copy_word", NO);
        CHECK(copy);
        if (run(dev, copy, argc == 5)) return 1;
        id<MTLComputePipelineState> rgba = kernel(dev, directory, @"sample_rgba", NO);
        CHECK(rgba);
        if (sample(dev, rgba)) return 1;
        if (transfers(dev)) return 1;
        id<MTLComputePipelineState> icb = kernel(dev, directory, @"copy_word", YES);
        CHECK(icb);
        return indirect(dev, icb);
    }
}
