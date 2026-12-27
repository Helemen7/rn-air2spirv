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
    unsigned rounds = stress ? ROUNDS : 1;
    uint64_t peak = 0;
    for (unsigned r = 0; r < rounds; r++) @autoreleasepool {
        words[0] = 0xa5a51234 ^ r;
        memcpy(input.contents, words, sizeof(words));
        words[3] = 0xfeedface;
        uint32_t cleared[] = {0,0,0,words[3]};
        memcpy(legacy.contents, cleared, 16); memcpy(output.contents, cleared, 16);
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
        old[r] = now() - start;
        CHECK(last.status == MTLCommandBufferStatusCompleted && !memcmp(legacy.contents, words, 16));
        start = now();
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
        modern[r] = now() - start;
        CHECK(!memcmp(output.contents, words, 16));
        if ([a allocatedSize] > peak) peak = [a allocatedSize];
        [a reset];
    }
    [q removeResidencySet:set];
    printf("copy_word: %u legacy and Metal 4 readbacks matched, guard intact, peak pages %llu bytes\n",
           rounds, (unsigned long long)peak);
    if (stress) {
        qsort(old, rounds, sizeof(*old), compare);
        qsort(modern, rounds, sizeof(*modern), compare);
        printf("CPU submit through completion (ns, includes first run) p50/p99 old %llu/%llu Metal 4 %llu/%llu\n",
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

int main(int argc, char **argv) {
    @autoreleasepool {
        if ((argc != 4 && argc != 5) || strcmp(argv[1], "--offscreen") ||
            (argc == 5 && strcmp(argv[4], "--stress"))) {
            fprintf(stderr, "usage: rn_m2v_plugin_test --offscreen ABSOLUTE_PROBE_BUNDLE COPY_WORD_BC [--stress]\n");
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
        NSData *bc = [NSData dataWithContentsOfFile:@(argv[3])];
        CHECK(bc.length);
        dispatch_data_t bytes = dispatch_data_create(bc.bytes, bc.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
        id<MTLLibrary> lib = [dev newLibraryWithData:bytes error:&error];
        id<MTLFunction> fn = [lib newFunctionWithName:@"copy_word"];
        CHECK(fn);
        id<MTLComputePipelineState> pso = [dev newComputePipelineStateWithFunction:fn error:&error];
        if (!pso) NSLog(@"copy_word: %@", error);
        CHECK(pso);
        return run(dev, pso, argc == 5);
    }
}
