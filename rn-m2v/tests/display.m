// Real IOSurface + production command/queue code. Replace only the GPU fence
// operations; this test never loads a Vulkan driver or acquires a display slot.
#import "objects.h"
#include <unistd.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "display:%d: %s\n", __LINE__, #x); abort(); } } while (0)

@interface RedNaviM2VCommandBuffer (SPI)
- (BOOL)commitAndWaitUntilSubmitted;
- (void)commitAndWaitUntilScheduled;
- (void)commitAndWaitUntilCompleted;
@end

@interface TestCommand : RedNaviM2VCommandBuffer
@property(nonatomic) int failAt;
@property(nonatomic) int submits;
@property(nonatomic) int waits;
@property(nonatomic, strong) dispatch_semaphore_t fence;
@end
@implementation TestCommand
- (BOOL)rnSubmit {
    self.submits++;
    if (self.failAt == 1) [self recordFailure:@"submit refused"];
    return self.failAt != 1;
}
- (BOOL)rnAwaitSchedule {
    if (self.failAt == 2) [self recordFailure:@"schedule failed"];
    return self.failAt != 2;
}
- (void)rnAwaitRetirement {
    self.waits++;
    if (self.fence) CHECK(!dispatch_semaphore_wait(self.fence, dispatch_time(DISPATCH_TIME_NOW, 3*NSEC_PER_SEC)));
    if (self.failAt == 3) [self recordFailure:@"GPU lost"];
}
@end

@interface TestDrawable : NSObject
@property(nonatomic) int mode;
@property(nonatomic) double time;
@property(nonatomic,copy) void (^onPresent)(void);
@end
@implementation TestDrawable
- (void)present { CHECK(!self.mode); self.mode = 1; if (self.onPresent) self.onPresent(); }
- (void)presentAtTime:(double)t { CHECK(!self.mode); self.mode = 2; self.time = t; }
- (void)presentAfterMinimumDuration:(double)t { CHECK(!self.mode); self.mode = 3; self.time = t; }
@end

static TestCommand *command(RedNaviM2VQueue *queue) {
    TestCommand *cb = [TestCommand new];
    cb.queue = queue;
    return cb;
}

static void compositorQueueTest(void) {
    static char key;
    static int first, second;
    dispatch_queue_t a = dispatch_queue_create("test.skyLight.serial", DISPATCH_QUEUE_SERIAL);
    dispatch_queue_t b = dispatch_queue_create("test.skyLight.concurrent", DISPATCH_QUEUE_CONCURRENT);
    dispatch_queue_set_specific(a, &key, &first, NULL);
    dispatch_queue_set_specific(b, &key, &second, NULL);
    RedNaviM2VQueue *queue = [RedNaviM2VQueue new];
    dispatch_queue_t fallback = queue.completionQueue;
    queue.completionQueue = a;
    queue.submissionQueue = a;
    CHECK(queue.completionQueue == a);
    TestCommand *c = command(queue);
    c.fence = dispatch_semaphore_create(0);
    id<MTLCommandBuffer> cb = (id)c;
    __block int count = 0;
    [cb addScheduledHandler:^(id<MTLCommandBuffer> buffer) {
        CHECK(dispatch_get_specific(&key) == &first && count++ == 0);
    }];
    [cb addCompletedHandler:^(id<MTLCommandBuffer> buffer) {
        CHECK(dispatch_get_specific(&key) == &first && count++ == 1);
        [buffer waitUntilCompleted];
    }];
    [c commitAndWaitUntilScheduled];
    queue.completionQueue = b; // must not redirect callbacks of the first buffer
    dispatch_semaphore_signal(c.fence);
    [cb waitUntilCompleted];
    CHECK(count == 2);
    dispatch_semaphore_t late = dispatch_semaphore_create(0);
    [cb addCompletedHandler:^(id<MTLCommandBuffer> buffer) {
        CHECK(dispatch_get_specific(&key) == &first);
        dispatch_semaphore_signal(late);
    }];
    CHECK(!dispatch_semaphore_wait(late, dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC)));
    TestCommand *next = command(queue);
    [(id<MTLCommandBuffer>)next addCompletedHandler:^(id<MTLCommandBuffer> buffer) {
        CHECK(dispatch_get_specific(&key) == &second && count++ == 2);
    }];
    [next commitAndWaitUntilCompleted];
    CHECK(count == 3);

    // SkyLight may commit and wait directly on its serial completion target.
    queue.completionQueue = a;
    RedNaviM2VQueue *other = [RedNaviM2VQueue new];
    other.completionQueue = a;
    dispatch_sync(a, ^{
        [command(queue) commitAndWaitUntilCompleted];
        [command(other) commitAndWaitUntilCompleted];
    });
    queue.completionQueue = nil;
    queue.submissionQueue = nil;
    CHECK(queue.completionQueue == fallback);
    TestCommand *reset = command(queue);
    [(id<MTLCommandBuffer>)reset addCompletedHandler:^(id<MTLCommandBuffer> buffer) {
        CHECK(!dispatch_get_specific(&key));
    }];
    [reset commitAndWaitUntilCompleted];
    puts("compositor: dispatch target, callbacks, reentrancy, shared target, reset and in-flight changes passed");
}

static void samplePositionsTest(void) {
    // Exercise Metal's exact-count validation with the production pass encoder.
    // This fixture has no GPU handle, so encoding stops at the Rust boundary.
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.renderTargetWidth = pass.renderTargetHeight = 8;
    const MTLSamplePosition pos[] = {{0.25f, 0.75f}, {0.75f, 0.25f},
                                     {0.25f, 0.25f}, {0.75f, 0.75f}};
    for (NSUInteger count = 0; count <= 4; count += 4) {
        if (count) [pass setSamplePositions:pos count:count];
        id<MTLCommandBuffer> cb = (id)command([RedNaviM2VQueue new]);
        CHECK(![cb renderCommandEncoderWithDescriptor:pass]);
        CHECK([cb.error.localizedDescription isEqualToString:@"command buffer is null"]);
    }
    puts("compositor: default and custom sample positions passed");
}

static CF_RETURNS_RETAINED IOSurfaceRef createTestSurface(void) {
    IOSurfaceRef surface = IOSurfaceCreate((__bridge CFDictionaryRef)@{
        (id)kIOSurfaceWidth:@8, (id)kIOSurfaceHeight:@8,
        (id)kIOSurfaceBytesPerElement:@4, (id)kIOSurfaceBytesPerRow:@64,
        (id)kIOSurfacePixelFormat:@(0x42475241)});
    CHECK(surface);
    return surface;
}

static void surfaceWritesTest(void) {
    IOSurfaceRef a = createTestSurface(), b = createTestSurface();
    IOSurfaceRef alias = IOSurfaceLookup(IOSurfaceGetID(a));
    CHECK(alias && IOSurfaceGetID(alias) == IOSurfaceGetID(a));
    uint32_t seedA = IOSurfaceGetSeed(a), seedB = IOSurfaceGetSeed(b);
    RNM2VFrame *frame = [RNM2VFrame new];
    [frame writeSurface:a store:YES];
    [frame writeSurface:b store:NO];
    CHECK([frame hasOnlyOutput:a]);
    [frame writeSurface:alias store:YES];
    CHECK([frame hasOnlyOutput:alias] && [frame hasOnlyOutput:a] == (alias == a));
    [frame writeSurface:a store:NO];
    CHECK(!frame.hasSurfaceWrites);

    [frame writeSurface:a store:YES];
    [frame writeSurface:b store:YES];
    CHECK(frame.hasSurfaceWrites && ![frame hasOnlyOutput:a] && ![frame hasOnlyOutput:b]);
    [frame writeSurface:alias store:NO];
    CHECK([frame hasOnlyOutput:b]);
    __block unsigned calls = 0;
    [frame installOutputForSurface:b mirrored:YES publish:^BOOL(IOSurfaceRef s, uint32_t seed) {
        CHECK(s == b && seed == seedB + 1);
        ++calls;
        return YES;
    }];
    CHECK(![frame publishAfterCompletion] && calls == 1 && !frame.hasSurfaceWrites);
    CHECK(IOSurfaceGetSeed(a) == seedA && IOSurfaceGetSeed(b) == seedB + 1);
    [frame writeSurface:a store:YES];
    CHECK(!frame.hasSurfaceWrites && [frame publishAfterCompletion] && calls == 1);

    frame = [RNM2VFrame new];
    [frame writeSurface:b store:YES];
    [frame writeSurface:a store:YES];
    [frame writeSurface:alias store:YES];
    CHECK(![frame publishAfterCompletion]);
    CHECK(IOSurfaceGetSeed(a) == seedA + 1 && IOSurfaceGetSeed(b) == seedB + 2);
    frame = [RNM2VFrame new];
    [frame writeSurface:a store:YES];
    [frame writeSurface:b store:YES];
    [frame installOutputForSurface:a mirrored:YES publish:^BOOL(IOSurfaceRef s, uint32_t seed) {
        ++calls;
        return YES;
    }];
    CHECK([frame publishAfterCompletion] && calls == 1);
    CHECK(IOSurfaceGetSeed(a) == seedA + 1 && IOSurfaceGetSeed(b) == seedB + 2);

    frame = [RNM2VFrame new];
    [frame writeSurface:a store:YES];
    CFRelease(a);
    CHECK(![frame publishAfterCompletion] && IOSurfaceGetSeed(alias) == seedA + 2);
    CFRelease(alias);
    CFRelease(b);
}

int main(void) {
    @autoreleasepool {
        alarm(12);
        samplePositionsTest();
        compositorQueueTest();
        surfaceWritesTest();
        IOSurfaceRef surface = createTestSurface();
        uint32_t seed = IOSurfaceGetSeed(surface);
        RedNaviM2VQueue *queue = [RedNaviM2VQueue new];
        TestCommand *c = command(queue);
        c.fence = dispatch_semaphore_create(0);
        [c.frame writeSurface:surface store:YES];
        [c.frame writeSurface:surface store:YES];
        TestDrawable *d = [TestDrawable new], *t = [TestDrawable new], *min = [TestDrawable new];
        __weak id<MTLCommandBuffer> presenting = (id)c;
        d.onPresent = ^{
            [presenting waitUntilScheduled]; // reentrant on the publication lane
            CHECK(IOSurfaceGetSeed(surface) != seed);
        };
        id<MTLCommandBuffer> cb = (id)c;
        [cb presentDrawable:(id)d];
        [cb presentDrawable:(id)t atTime:1.25];
        [cb presentDrawable:(id)min afterMinimumDuration:0.5];
        __block int sequence = 0;
        dispatch_semaphore_t scheduled = dispatch_semaphore_create(0);
        [cb addScheduledHandler:^(id<MTLCommandBuffer> b) {
            CHECK(sequence++ == 0);
            dispatch_semaphore_signal(scheduled);
        }];
        [cb addCompletedHandler:^(id<MTLCommandBuffer> b) {
            [b waitUntilCompleted]; // reentrant: never wait on the callback itself
            CHECK(sequence++ == 1 && d.mode == 1 && b.status == MTLCommandBufferStatusCompleted);
        }];
        dispatch_semaphore_t returned = dispatch_semaphore_create(0);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            [c commitAndWaitUntilScheduled];
            dispatch_semaphore_signal(returned);
        });
        CHECK(!dispatch_semaphore_wait(scheduled, dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC)));
        CHECK(cb.status == MTLCommandBufferStatusScheduled && !d.mode && IOSurfaceGetSeed(surface) == seed);
        CHECK(dispatch_semaphore_wait(returned, dispatch_time(DISPATCH_TIME_NOW, 20*NSEC_PER_MSEC)));
        dispatch_semaphore_signal(c.fence);
        CHECK(!dispatch_semaphore_wait(returned, dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC)));
        CHECK(IOSurfaceGetSeed(surface) == seed + 1 && d.mode == 1);
        CHECK([c commitAndWaitUntilSubmitted] == YES);
        uint32_t published = IOSurfaceGetSeed(surface);
        CHECK(published == seed + 1 && d.mode == 1);
        [c commitAndWaitUntilCompleted];
        [cb commit]; [cb waitUntilCompleted];
        CHECK(IOSurfaceGetSeed(surface) == published && sequence == 2 && c.submits == 1 && c.waits == 1);
        CHECK(t.mode == 2 && t.time == 1.25 && min.mode == 3 && min.time == 0.5);

        for (int failure = 0; failure <= 3; failure++) {
            TestCommand *bad = command(queue);
            bad.failAt = failure;
            TestDrawable *unseen = [TestDrawable new];
            [bad.frame writeSurface:surface store:YES];
            [(id<MTLCommandBuffer>)bad presentDrawable:(id)unseen];
            if (!failure) [bad recordFailure:@"encode failed"];
            CHECK([bad commitAndWaitUntilSubmitted] == NO);
            [bad commitAndWaitUntilCompleted];
            CHECK(bad.error && !unseen.mode && IOSurfaceGetSeed(surface) == published);
            CHECK(bad.submits == (failure != 0) && bad.waits == (failure >= 2));
        }
        TestCommand *discard = command(queue);
        [discard.frame writeSurface:surface store:YES];
        [discard.frame writeSurface:surface store:NO];
        [discard commitAndWaitUntilCompleted];
        CHECK(!discard.error && IOSurfaceGetSeed(surface) == published);
        TestCommand *invalid = command(queue);
        [(id<MTLCommandBuffer>)invalid presentDrawable:(id)min];
        [(id<MTLCommandBuffer>)invalid presentDrawable:(id)min];
        [invalid commitAndWaitUntilCompleted];
        CHECK(invalid.error && !invalid.submits);

        TestCommand *a = command(queue), *b = command(queue);
        id<MTLCommandBuffer> first = (id)a, second = (id)b;
        [first enqueue]; [first enqueue]; [second enqueue];
        CHECK(first.status == MTLCommandBufferStatusEnqueued);
        __block int order = 0;
        [first addCompletedHandler:^(id<MTLCommandBuffer> obj) { CHECK(order++ == 0); }];
        [second addCompletedHandler:^(id<MTLCommandBuffer> obj) { CHECK(order++ == 1); }];
        [second commit]; [first commit]; [second waitUntilCompleted];
        CHECK(order == 2);

        // Verify pipelined submission/retirement overlap: second buffer submits
        // and schedules while the first is still retiring on the GPU, yet
        // completion order and publication remain strictly FIFO.
        TestCommand *p1 = command(queue), *p2 = command(queue);
        p1.fence = dispatch_semaphore_create(0);
        __block int pipeOrder = 0;
        [(id<MTLCommandBuffer>)p1 addCompletedHandler:^(id<MTLCommandBuffer> obj) { (void)obj; CHECK(pipeOrder++ == 0); }];
        [(id<MTLCommandBuffer>)p2 addCompletedHandler:^(id<MTLCommandBuffer> obj) { (void)obj; CHECK(pipeOrder++ == 1); }];
        [(id<MTLCommandBuffer>)p1 commit];
        [(id<MTLCommandBuffer>)p2 commit];
        [(id<MTLCommandBuffer>)p2 waitUntilScheduled];
        CHECK(p1.submits == 1 && p2.submits == 1);
        CHECK(((id<MTLCommandBuffer>)p1).status == MTLCommandBufferStatusScheduled);
        CHECK(((id<MTLCommandBuffer>)p2).status == MTLCommandBufferStatusScheduled);
        CHECK(pipeOrder == 0);
        dispatch_semaphore_signal(p1.fence);
        [(id<MTLCommandBuffer>)p2 waitUntilCompleted];
        CHECK(pipeOrder == 2);
        @autoreleasepool {
            id<MTLCommandBuffer> cancelled = (id)command(queue);
            [cancelled enqueue];
        }
        [command(queue) commitAndWaitUntilCompleted];
        TestCommand *foreign = command(queue);
        [(id<MTLCommandBuffer>)foreign encodeWaitForEvent:(id)[NSObject new] value:3];
        [foreign commitAndWaitUntilCompleted];
        CHECK(foreign.error && !foreign.submits);
        // The frame returns success after running a reentrant presentation.
        // Keep the first error through later failures and retirement.
        TestCommand *reentrant = command(queue);
        __weak TestCommand *duringPresent = reentrant;
        __block NSError *firstError = nil;
        TestDrawable *reporting = [TestDrawable new];
        reporting.onPresent = ^{
            [duringPresent recordFailure:@"failure during presentation"];
            firstError = duringPresent.error;
            [duringPresent recordFailure:@"later failure"];
        };
        [(id<MTLCommandBuffer>)reentrant presentDrawable:(id)reporting];
        [reentrant commitAndWaitUntilCompleted];
        CHECK([firstError.localizedDescription isEqualToString:@"failure during presentation"]);
        CHECK(reentrant.error == firstError && !reentrant.rnCanEncode);
        CHECK(((id<MTLCommandBuffer>)reentrant).status == MTLCommandBufferStatusError);
        TestCommand *thrown = command(queue);
        TestDrawable *broken = [TestDrawable new];
        broken.onPresent = ^{ [NSException raise:@"Test" format:@"presentation failed"]; };
        [(id<MTLCommandBuffer>)thrown presentDrawable:(id)broken];
        [thrown commitAndWaitUntilCompleted];
        CHECK(thrown.error);
        // Exercise repeated retirement and duplicate waits without a device.
        for (unsigned i = 0; i < 512; i++) @autoreleasepool {
            TestCommand *buffer = command(queue);
            TestDrawable *drawable = [TestDrawable new];
            [(id<MTLCommandBuffer>)buffer presentDrawable:(id)drawable];
            CHECK([buffer commitAndWaitUntilSubmitted] == YES);
            [buffer commitAndWaitUntilCompleted];
            CHECK(!buffer.error && buffer.waits == 1 && drawable.mode == 1);
        }
        CFRelease(surface);
        puts("display: real IOSurface seed, GPU fence ordering, three drawable modes, failure suppression, enqueue and callbacks passed");
    }
    return 0;
}
