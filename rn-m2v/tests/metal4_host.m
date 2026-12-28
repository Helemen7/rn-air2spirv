// SPDX-License-Identifier: LGPL-3.0-or-later
// Real macOS frameworks and adapter, with a recording sink instead of an
// accelerator. Include the adapter so its private publication helpers stay
// private. Only this test executable has these subclasses.
#import "../plugin/plugin.m"

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "metal4_host:%d: %s\n", __LINE__, #x); abort(); } } while (0)
#define INVALID(call) do { BOOL caught = NO; @try { call; } @catch (NSException *exception) { \
    caught = [exception.name isEqual:NSInvalidArgumentException]; } CHECK(caught); } while (0)

static void awaitSignal(dispatch_semaphore_t semaphore) {
    CHECK(dispatch_semaphore_wait(semaphore, dispatch_time(DISPATCH_TIME_NOW, 5*NSEC_PER_SEC)) == 0);
}

// Non-null identity tokens are checked only by the bridge. They are not
// stored in the base classes' owning ivars or passed to Rust.
static char token;
@interface HostLifetime : NSObject
@property(nonatomic, strong) dispatch_semaphore_t released;
@end
@implementation HostLifetime
- (void)dealloc { dispatch_semaphore_signal(_released); }
@end
@interface HostBuffer : RedNaviM2VBuffer
@property(nonatomic) uint64_t base;
- (uint64_t)gpuAddress;
@end
@implementation HostBuffer
- (rn_m2v_buffer *)handle { return (void *)&token; }
- (uint64_t)gpuAddress { return rn4_export(self, RN4_BUFFER, _base); }
@end
@interface HostTexture : RedNaviM2VTexture
- (MTLResourceID)gpuResourceID;
@end
@implementation HostTexture
- (rn_m2v_texture *)handle { return (void *)&token; }
- (MTLResourceID)gpuResourceID {
    return (MTLResourceID){rn4_export(self, RN4_TEXTURE, 0x8888)};
}
@end
@interface HostSampler : RedNaviM2VSampler
- (MTLResourceID)gpuResourceID;
@end
@implementation HostSampler
- (rn_m2v_sampler *)handle { return (void *)&token; }
- (MTLResourceID)gpuResourceID {
    return (MTLResourceID){rn4_export(self, RN4_SAMPLER, 0x9999)};
}
@end
@interface HostState : RedNaviM2VComputeState
@end
@implementation HostState
- (rn_m2v_compute *)handle { return (void *)&token; }
- (NSUInteger)maxTotalThreadsPerThreadgroup { return 64; }
- (NSUInteger)allocatedSize { return 1; }
@end
@interface HostICB : RNM2VIndirectBuffer
@end
@implementation HostICB
- (rn_m2v_icb *)handle { return (void *)&token; }
@end
@interface HostFence : RNM2VFence
@end
@implementation HostFence
- (rn_m2v_fence *)handle { return (void *)&token; }
@end
@interface HostEvent : RNM2VEvent
@end
@implementation HostEvent
- (rn_m2v_event *)handle { return (void *)&token; }
@end

@interface HostSet : RNM2VResidencySet
@property(nonatomic) NSUInteger reads;
@end
@implementation HostSet
- (NSArray *)rnCommitted { _reads++; return [super rnCommitted]; }
@end

@interface HostTrace : NSObject
@property(nonatomic, strong) NSMutableArray *ops;
@property(nonatomic, strong) dispatch_semaphore_t gate;
@property(nonatomic) NSUInteger failDispatch;
@property(nonatomic) NSUInteger dispatches;
@property(nonatomic, strong) dispatch_semaphore_t scheduleGate;
@property(nonatomic) BOOL failSchedule;
@property(nonatomic) BOOL failAllocation;
@property(nonatomic) NSUInteger made;
@property(nonatomic) NSUInteger submitted;
@property(nonatomic) NSUInteger retired;
@property(nonatomic) NSUInteger declarations;
@end
@implementation HostTrace
- (instancetype)init { if ((self = [super init])) _ops = [NSMutableArray array]; return self; }
@end

@interface HostCommand : RedNaviM2VCommandBuffer
@property(nonatomic, strong) HostTrace *trace;
@property(nonatomic, strong) dispatch_semaphore_t gate;
@property(nonatomic, strong) dispatch_semaphore_t scheduleGate;
@property(nonatomic) BOOL failSchedule;
@end
@interface HostSink : NSObject
@property(nonatomic, strong) HostCommand *command;
@end

@implementation HostSink
- (void)setComputePipelineState:(id)state { CHECK(state); [_command.trace.ops addObject:@"pso"]; }
- (void)setBuffer:(id)buffer offset:(NSUInteger)offset atIndex:(NSUInteger)i {
    [_command.trace.ops addObject:buffer ? @(offset) : @"clear"];
}
- (void)setBuffer:(id)buffer offset:(NSUInteger)offset attributeStride:(NSUInteger)stride atIndex:(NSUInteger)i {
    [_command.trace.ops addObject:@(stride)];
    [self setBuffer:buffer offset:offset atIndex:i];
}
- (void)setBufferOffset:(NSUInteger)offset atIndex:(NSUInteger)i {
    [_command.trace.ops addObject:@"offset"];
    [_command.trace.ops addObject:@(offset)];
}
- (void)setBufferOffset:(NSUInteger)offset attributeStride:(NSUInteger)stride atIndex:(NSUInteger)i {
    [_command.trace.ops addObject:@(stride)];
    [self setBufferOffset:offset atIndex:i];
}
- (void)setTexture:(id)texture atIndex:(NSUInteger)i {
    [_command.trace.ops addObject:texture ? @"texture" : @"clear-texture"];
}
- (void)setSamplerState:(id)sampler atIndex:(NSUInteger)i {
    [_command.trace.ops addObject:sampler ? @"sampler" : @"clear-sampler"];
}
- (void)rnDispatch:(NSString *)kind {
    HostTrace *trace = _command.trace;
    [trace.ops addObject:kind];
    trace.dispatches++;
    if (trace.dispatches == trace.failDispatch) [_command recordFailure:@"injected replay error"];
}
- (void)dispatchThreads:(MTLSize)grid threadsPerThreadgroup:(MTLSize)group { [self rnDispatch:@"threads"]; }
- (void)dispatchThreadgroups:(MTLSize)grid threadsPerThreadgroup:(MTLSize)group { [self rnDispatch:@"groups"]; }
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)commands withRange:(NSRange)range {
    CHECK(commands && range.location == 1 && range.length == 2);
    [_command.trace.ops addObject:@"icb"];
}
- (void)copyFromBuffer:(id<MTLBuffer>)src sourceOffset:(NSUInteger)from
              toBuffer:(id<MTLBuffer>)dst destinationOffset:(NSUInteger)to size:(NSUInteger)n {
    CHECK(src && dst && src != dst && !from && to == 8 && n == 4);
    [_command.trace.ops addObject:@"copy"];
}
- (void)fillBuffer:(id<MTLBuffer>)dst range:(NSRange)range value:(uint8_t)value {
    CHECK(dst && range.location == 4 && range.length == 4 && value == 0x33);
    [_command.trace.ops addObject:@"fill"];
}
- (void)copyFromBuffer:(id<MTLBuffer>)src sourceOffset:(NSUInteger)offset
     sourceBytesPerRow:(NSUInteger)row sourceBytesPerImage:(NSUInteger)image sourceSize:(MTLSize)size
             toTexture:(id<MTLTexture>)dst destinationSlice:(NSUInteger)slice
      destinationLevel:(NSUInteger)level destinationOrigin:(MTLOrigin)origin {
    CHECK(src && dst && offset == 4 && row == 20 && !image && !level && !slice &&
        !origin.x && !origin.y && !origin.z && size.width == 4 && size.height == 4 && size.depth == 1);
    [_command.trace.ops addObject:@"upload"];
}
- (void)generateMipmapsForTexture:(id<MTLTexture>)t {
    CHECK(t && t.mipmapLevelCount == 3);
    [_command.trace.ops addObject:@"mipmap"];
}
- (void)copyFromTexture:(id<MTLTexture>)src toTexture:(id<MTLTexture>)dst {
    CHECK(src && dst && src != dst);
    [_command.trace.ops addObject:@"image"];
}
- (void)copyFromTexture:(id<MTLTexture>)src sourceSlice:(NSUInteger)slice
            sourceLevel:(NSUInteger)level sourceOrigin:(MTLOrigin)origin sourceSize:(MTLSize)size
               toBuffer:(id<MTLBuffer>)dst destinationOffset:(NSUInteger)offset
  destinationBytesPerRow:(NSUInteger)row destinationBytesPerImage:(NSUInteger)image {
    CHECK(src && dst && offset == 64 && row == 8 && !image && level == 1 && !slice &&
        !origin.x && !origin.y && !origin.z && size.width == 2 && size.height == 2 && size.depth == 1);
    [_command.trace.ops addObject:@"download"];
}
- (void)updateFence:(id<MTLFence>)fence { CHECK(fence); [_command.trace.ops addObject:@"update"]; }
- (void)waitForFence:(id<MTLFence>)fence { CHECK(fence); [_command.trace.ops addObject:@"wait"]; }
- (void)setThreadgroupMemoryLength:(NSUInteger)bytes atIndex:(NSUInteger)index {
    CHECK(bytes == 128 && index == 2);
    [_command.trace.ops addObject:@"memory"];
}
- (void)setImageblockWidth:(NSUInteger)w height:(NSUInteger)h {
    CHECK(w == 16 && h == 8);
    [_command.trace.ops addObject:@"imageblock"];
}
- (void)memoryBarrierWithScope:(MTLBarrierScope)scope { [_command.trace.ops addObject:@"barrier"]; }
- (void)endEncoding { [_command.trace.ops addObject:@"end"]; }
@end

@implementation HostCommand
- (id)computeCommandEncoder {
    HostSink *sink = [HostSink new];
    sink.command = self;
    [_trace.ops addObject:@"begin"];
    return sink;
}
- (id)blitCommandEncoder {
    HostSink *sink = [HostSink new];
    sink.command = self;
    [_trace.ops addObject:@"blit"];
    return sink;
}
- (void)rnHold:(id)object {
    if ([object isKindOfClass:HostState.class]) _trace.declarations++;
    [super rnHold:object];
}
- (void)encodeSignalEvent:(id<MTLEvent>)event value:(uint64_t)value { [_trace.ops addObject:@(value)]; }
- (void)encodeWaitForEvent:(id<MTLEvent>)event value:(uint64_t)value { [_trace.ops addObject:@(value)]; }
- (BOOL)rnSubmit { _trace.submitted++; return YES; }
- (BOOL)rnAwaitSchedule {
    if (_scheduleGate) awaitSignal(_scheduleGate);
    if (_failSchedule) [self recordFailure:@"injected schedule failure"];
    return !_failSchedule;
}
- (void)rnAwaitRetirement {
    if (_gate) awaitSignal(_gate);
    _trace.retired++;
}
@end

@interface HostQueue : RedNaviM2VQueue
@property(nonatomic, strong) HostTrace *trace;
@end
@implementation HostQueue
- (rn_m2v_queue *)handle { return (void *)&token; }
- (id)commandBuffer {
    if (_trace.failAllocation) return nil;
    HostCommand *command = [HostCommand new];
    command.queue = self;
    command.trace = _trace;
    command.gate = _trace.gate;
    command.scheduleGate = _trace.scheduleGate;
    command.failSchedule = _trace.failSchedule;
    _trace.made++;
    return command;
}
@end

@interface HostDevice : RedNaviM2VDevice
@property(nonatomic, strong) HostTrace *trace;
@end
@implementation HostDevice
- (NSUInteger)maxThreadgroupMemoryLength { return 4096; }
- (rn_m2v_device *)rnHandle { return (void *)&token; }
- (id)newCommandQueue {
    HostQueue *queue = [HostQueue new];
    queue.device = self;
    queue.trace = _trace;
    return queue;
}
@end

static const char *abi(const char *type) {
    while (*type && strchr("rnNoORV", *type)) type++;
    if (*type == '@' && type[1] != '?') return "@";
    return type;
}
static void checkTypes(Method m, const char *types) {
    CHECK(m && types);
    NSMethodSignature *a = [NSMethodSignature signatureWithObjCTypes:types];
    NSMethodSignature *b = [NSMethodSignature signatureWithObjCTypes:method_getTypeEncoding(m)];
    CHECK(a && b && a.numberOfArguments == b.numberOfArguments);
    CHECK(!strcmp(abi(a.methodReturnType), abi(b.methodReturnType)));
    for (NSUInteger j = 2; j < a.numberOfArguments; j++)
        CHECK(!strcmp(abi([a getArgumentTypeAtIndex:j]), abi([b getArgumentTypeAtIndex:j])));
}
static void checkABI(Class cls, Protocol *protocol) {
    CHECK(class_conformsToProtocol(cls, protocol));
    for (int required = 0; required <= 1; required++) {
        unsigned count = 0;
        struct objc_method_description *methods =
            protocol_copyMethodDescriptionList(protocol, required, YES, &count);
        for (unsigned i = 0; i < count; i++) {
            Method m = class_getInstanceMethod(cls, methods[i].name);
            if (!m && !required) continue;
            checkTypes(m, methods[i].types);
        }
        free(methods);
    }
}

static void metadata(BOOL registered) {
    checkABI(RNM2V4Allocator.class, @protocol(MTL4CommandAllocator));
    checkABI(RNM2V4Table.class, @protocol(MTL4ArgumentTable));
    checkABI(RNM2V4Queue.class, @protocol(MTL4CommandQueue));
    checkABI(RNM2V4CommandBuffer.class, @protocol(MTL4CommandBuffer));
    checkABI(RNM2V4ComputeEncoder.class, @protocol(MTL4CommandEncoder));
    checkABI(RNM2V4ComputeEncoder.class, @protocol(MTL4ComputeCommandEncoder));
    checkABI(RNM2V4Feedback.class, @protocol(MTL4CommitFeedback));
    Class accel = NSClassFromString(@"RedNaviMTLDevice");
    CHECK((accel != Nil) == registered);
    SEL factories[] = { @selector(newCommandAllocator), @selector(newCommandBuffer),
        @selector(newMTL4CommandQueue), @selector(newCommandAllocatorWithDescriptor:error:),
        @selector(newArgumentTableWithDescriptor:error:), @selector(newMTL4CommandQueueWithDescriptor:error:) };
    for (unsigned i = 0; i < sizeof(factories)/sizeof(*factories); i++) {
        SEL sel = factories[i];
        struct objc_method_description desc = protocol_getMethodDescription(@protocol(MTLDevice), sel, YES, YES);
        if (!desc.types) desc = protocol_getMethodDescription(@protocol(MTLDevice), sel, NO, YES);
        Method source = class_getInstanceMethod(RedNaviM2VDevice.class, sel);
        checkTypes(source, desc.types);
        if (registered) {
            Method installed = class_getInstanceMethod(accel, sel);
            checkTypes(installed, desc.types);
            CHECK(method_getImplementation(source) == method_getImplementation(installed));
            CHECK(!strcmp(method_getTypeEncoding(source), method_getTypeEncoding(installed)));
        }
    }
    id<MTLDevice> denied = (id)[RedNaviM2VDevice new];
    CHECK(![denied newCommandAllocator] && ![denied newMTL4CommandQueue] && ![denied newCommandBuffer]);
}

static void encode(id<MTL4CommandBuffer> cb, id<MTL4CommandAllocator> a, HostState *state,
                   id<MTL4ArgumentTable> table) {
    [cb beginCommandBufferWithAllocator:a];
    id<MTL4ComputeCommandEncoder> e = [cb computeCommandEncoder];
    CHECK(e && e.commandBuffer == cb);
    [e setComputePipelineState:(id)state];
    [e setArgumentTable:table];
    [e dispatchThreads:MTLSizeMake(1,1,1) threadsPerThreadgroup:MTLSizeMake(1,1,1)];
    [e endEncoding];
    [cb endCommandBuffer];
}

static void runHost(void) {
    HostDevice *fixture = [HostDevice new];
    HostTrace *trace = [HostTrace new];
    fixture.trace = trace;
    id<MTLDevice> device = (id)fixture, other = (id)[HostDevice new];
    NSError *error = nil;
    MTL4CommandAllocatorDescriptor *ad = [MTL4CommandAllocatorDescriptor new];
    ad.label = @"allocator";
    id<MTL4CommandAllocator> a = [device newCommandAllocatorWithDescriptor:ad error:&error];
    ad.label = @"changed";
    CHECK(a && !error && a.device == device && [a.label isEqual:@"allocator"] && ![a allocatedSize]);
    id<MTL4CommandBuffer> b = [device newCommandBuffer], c = [device newCommandBuffer];
    CHECK(b.device == device && c.device == device);
    MTL4CommandQueueDescriptor *qd = [MTL4CommandQueueDescriptor new];
    static char key;
    dispatch_queue_t target = dispatch_queue_create("metal4.host.feedback", DISPATCH_QUEUE_SERIAL);
    dispatch_queue_set_specific(target, &key, &key, NULL);
    qd.feedbackQueue = target;
    qd.label = @"compute";
    id<MTL4CommandQueue, RNM2V4QueueFeedback> q = (id)[device newMTL4CommandQueueWithDescriptor:qd error:&error];
    // The SDK declares feedbackQueue as assign. On macOS 26.7.4 the
    // descriptor nevertheless releases a non-null value in -dealloc.
    // Clear our borrowed pointer, then test the queue's own lifetime.
    qd.feedbackQueue = nil;
    qd = nil;
    target = nil;
    CHECK(q && !error && q.device == device && [q.label isEqual:@"compute"]);
    CHECK([device newMTL4CommandQueue] && [device newCommandAllocator]);
    MTL4ArgumentTableDescriptor *d = [MTL4ArgumentTableDescriptor new];
    d.maxBufferBindCount = 2;
    d.maxTextureBindCount = 1;
    d.maxSamplerStateBindCount = 1;
    d.supportAttributeStrides = YES;
    d.initializeBindings = YES;
    d.label = @"table";
    id<MTL4ArgumentTable> table = [device newArgumentTableWithDescriptor:d error:&error];
    CHECK(table && table.device == device && !error && [table.label isEqual:@"table"]);
    d.maxBufferBindCount = 1;
    id<MTL4ArgumentTable> wrong = [other newArgumentTableWithDescriptor:d error:&error];
    HostState *state = [HostState new];
    state.device = device;
    HostBuffer *buffer = [HostBuffer new];
    buffer.base = 0x10000;
    buffer.length = 64;
    buffer.device = device;
    HostTexture *tex = [HostTexture new];
    tex.device = device;
    HostSampler *sampler = [HostSampler new];
    sampler.device = device;
    tex.framebufferOnly = YES;
    INVALID([table setTexture:tex.gpuResourceID atIndex:0]);
    tex.framebufferOnly = NO; tex.storageMode = MTLStorageModeMemoryless;
    INVALID([table setTexture:tex.gpuResourceID atIndex:0]);
    tex.storageMode = MTLStorageModeShared;
    [table setTexture:tex.gpuResourceID atIndex:0];
    [table setSamplerState:sampler.gpuResourceID atIndex:0];
    [table setAddress:buffer.gpuAddress attributeStride:16 atIndex:1];
    INVALID([table setAddress:buffer.gpuAddress+2 atIndex:1]);
    INVALID([table setAddress:buffer.gpuAddress+64 atIndex:1]);
    INVALID([table setAddress:0 atIndex:2]);
    INVALID([table setTexture:sampler.gpuResourceID atIndex:0]);
    INVALID([table setSamplerState:tex.gpuResourceID atIndex:0]);
    INVALID([table setResource:tex.gpuResourceID atBufferIndex:0]);
    INVALID([wrong setAddress:buffer.gpuAddress atIndex:0]);
    INVALID([wrong setTexture:tex.gpuResourceID atIndex:0]);
    uint64_t stale = 0;
    @autoreleasepool {
        HostBuffer *tmp = [HostBuffer new];
        tmp.base = 0x20000; tmp.length = 64; tmp.device = device;
        stale = tmp.gpuAddress;
    }
    INVALID([table setAddress:stale atIndex:0]);

    id<MTL4CommandBuffer> batch[] = {b,c};
    INVALID([q commit:batch count:2]);
    INVALID([b beginCommandBufferWithAllocator:[other newCommandAllocator]]);
    [b beginCommandBufferWithAllocator:a];
    INVALID([c beginCommandBufferWithAllocator:a]);
    id<MTL4ComputeCommandEncoder> failed = [b computeCommandEncoder];
    INVALID([failed setArgumentTable:wrong]); // cancelled, allocator available
    [a reset];
    [b beginCommandBufferWithAllocator:a options:[MTL4CommandBufferOptions new]];
    id<MTL4ComputeCommandEncoder> enc = [b computeCommandEncoder];
    INVALID([b endCommandBuffer]);
    [enc setComputePipelineState:(id)state];
    [enc setArgumentTable:table];
    [table setAddress:buffer.gpuAddress+4 attributeStride:16 atIndex:1];
    MTLSize one = MTLSizeMake(1,1,1);
    [enc dispatchThreadgroups:one threadsPerThreadgroup:one];
    [enc barrierAfterEncoderStages:MTLStageDispatch beforeEncoderStages:MTLStageDispatch
                 visibilityOptions:MTL4VisibilityOptionDevice];
    [table setAddress:buffer.gpuAddress+8 atIndex:1];
    [table setTexture:(MTLResourceID){0} atIndex:0];
    [table setSamplerState:(MTLResourceID){0} atIndex:0];
    [enc dispatchThreads:one threadsPerThreadgroup:one];
    CHECK([enc stages] == MTLStageDispatch);
    [enc endEncoding];
    INVALID([enc endEncoding]);
    [b endCommandBuffer];
    INVALID([a reset]);
    INVALID([q commit:batch count:2]); // c is still idle
    id<MTL4CommandBuffer> dup[] = {b,b};
    INVALID([q commit:dup count:2]);
    id<MTL4CommandBuffer> mixed[] = {b,[other newCommandBuffer]};
    INVALID([q commit:mixed count:2]);
    encode(c, a, state, table);
    [table setAddress:0 atIndex:1];
    __weak HostBuffer *kept = buffer;
    buffer = nil;
    CHECK(kept && trace.made == 0);
    trace.gate = dispatch_semaphore_create(0);
    dispatch_semaphore_t gate = trace.gate, done = dispatch_semaphore_create(0);
    __block NSUInteger callbacks = 0;
    [q rnCommit:batch count:2 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(dispatch_get_specific(&key) == &key && !f.error && callbacks++ == 0);
        dispatch_semaphore_signal(done);
    }];
    trace.gate = nil;
    CHECK(trace.made == 1 && [a allocatedSize] > 0);
    INVALID([q commit:batch count:2]);
    INVALID([a reset]);
    NSArray *expected = @[@"begin", @"pso", @16, @4, @"texture", @"sampler", @"groups",
        @"barrier", @"offset", @8, @"clear-texture", @"clear-sampler", @"threads", @"end",
        @"begin", @"pso", @8, @"threads", @"end"];
    CHECK([trace.ops isEqual:expected]);

    // Re-record b while its first submission is still waiting to retire.
    [b beginCommandBufferWithAllocator:a];
    id<MTLResidencySet> set = [device newResidencySetWithDescriptor:[MTLResidencySetDescriptor new] error:&error];
    [set addAllocation:(id)state];
    [set commit];
    [set removeAllAllocations]; // pending removal does not alter the committed list
    [b useResidencySet:set];
    [q addResidencySet:set];
    id<MTL4ComputeCommandEncoder> second = [b computeCommandEncoder];
    [second setComputePipelineState:(id)state];
    [second dispatchThreads:one threadsPerThreadgroup:one];
    [second endEncoding];
    [b endCommandBuffer];
    [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error && callbacks++ == 1);
        [a reset];
        dispatch_semaphore_signal(done);
    }];
    [q removeResidencySet:set];
    [set commit];
    CHECK(kept && trace.declarations == 1);
    dispatch_semaphore_signal(gate);
    awaitSignal(done); awaitSignal(done);
    CHECK(trace.submitted == 2 && trace.retired == 2 && callbacks == 2);

    // A failure in the second recording never submits the first one. Failed
    // scheduling, in contrast, must still wait for the submitted command.
    for (unsigned failure = 1; failure <= 3; failure++) {
        encode(b, a, state, table); encode(c, a, state, table);
        trace.failDispatch = failure == 1 ? trace.dispatches + 2 : 0;
        trace.failSchedule = failure == 2;
        trace.failAllocation = failure == 3;
        NSUInteger before = trace.submitted;
        [q rnCommit:batch count:2 feedback:^(id<MTL4CommitFeedback> f) {
            CHECK(f.error && [f.error.domain isEqual:MTL4CommandQueueErrorDomain]);
            [a reset];
            dispatch_semaphore_signal(done);
        }];
        awaitSignal(done);
        CHECK(trace.submitted == before + (failure == 2) && trace.retired == trace.submitted);
    }
    trace.failAllocation = NO;

    HostEvent *event = [HostEvent new];
    event.device = other;
    INVALID([q waitForEvent:event value:3]);
    event.device = device;
    [trace.ops removeAllObjects];
    NSUInteger commands = trace.made;
    [q signalEvent:event value:3];
    [q waitForEvent:event value:1];
    [q waitForEvent:event value:3];
    [q waitForEvent:event value:2];
    CHECK(trace.made == commands + 1);
    encode(b, a, state, table);
    trace.failDispatch = trace.dispatches + 1;
    [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(f.error);
        dispatch_semaphore_signal(done);
    }];
    awaitSignal(done);
    CHECK([trace.ops[1] isEqual:@3] && [trace.ops[2] isEqual:@"begin"]);
    [trace.ops removeAllObjects];
    trace.failDispatch = 0;
    encode(b, a, state, table);
    [q commit:batch count:1];
    CHECK([trace.ops[0] isEqual:@3] && [trace.ops[1] isEqual:@"begin"]);
    // Observe an ordered completion before testing a new, lower wait.
    encode(b, a, state, table);
    [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error);
        dispatch_semaphore_signal(done);
    }];
    awaitSignal(done);
    [trace.ops removeAllObjects];
    [q waitForEvent:event value:2];
    [q signalEvent:event value:4];
    CHECK([trace.ops isEqual:(@[@2, @4])]);
    encode(b, a, state, table);
    MTL4CommitOptions *options = [MTL4CommitOptions new];
    [options addFeedbackHandler:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error && callbacks++ == 2);
        dispatch_semaphore_signal(done);
    }];
    [options addFeedbackHandler:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error && callbacks++ == 3);
        dispatch_semaphore_signal(done);
    }];
    if (rn4_handlers(options)) {
        [q commit:batch count:1 options:options];
        awaitSignal(done); awaitSignal(done);
        CHECK(callbacks == 4);
    } else {
        INVALID([q commit:batch count:1 options:options]);
        [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
            CHECK(!f.error && callbacks++ == 2);
            dispatch_semaphore_signal(done);
        }];
        awaitSignal(done);
        puts("Metal 4 options accessor unavailable: explicit feedback extension tested");
    }
    [a reset];
    CHECK(trace.declarations == 1);

    // Drain the caller's autoreleases before retirement. The recording
    // alone must keep the buffer alive after clearing its last table slot.
    dispatch_semaphore_t released = dispatch_semaphore_create(0);
    dispatch_semaphore_t waitForRelease = dispatch_semaphore_create(0);
    uint64_t captured = 0;
    @autoreleasepool {
        HostBuffer *value = [HostBuffer new];
        value.base = 0x50000; value.length = 32; value.device = device;
        HostLifetime *lifetime = [HostLifetime new];
        lifetime.released = released;
        value.deallocGuard = lifetime;
        captured = value.gpuAddress;
        [table setAddress:captured atIndex:0];
        encode(b, a, state, table);
        [table setAddress:0 atIndex:0];
        trace.gate = waitForRelease;
        [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
            CHECK(!f.error);
            dispatch_semaphore_signal(done);
        }];
        trace.gate = nil;
    }
    CHECK(dispatch_semaphore_wait(released, DISPATCH_TIME_NOW) != 0);
    INVALID([a reset]);
    dispatch_semaphore_signal(waitForRelease);
    awaitSignal(done); awaitSignal(released);
    INVALID([table setAddress:captured atIndex:0]);
    [a reset];

    // Two queues must never submit the same sealed recording twice.
    id<MTL4CommandQueue, RNM2V4QueueFeedback> rival = (id)[device newMTL4CommandQueue];
    for (unsigned round = 0; round < 32; round++) {
        encode(b, a, state, table);
        NSUInteger before = trace.made;
        __block unsigned won = 0, refused = 0;
        dispatch_group_t group = dispatch_group_create();
        for (unsigned i = 0; i < 2; i++) {
            id<MTL4CommandQueue, RNM2V4QueueFeedback> contender = i ? q : rival;
            dispatch_group_async(group, dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
                @autoreleasepool {
                    id<MTL4CommandBuffer> list[] = {b};
                    @try {
                        [contender rnCommit:list count:1 feedback:^(id<MTL4CommitFeedback> f) {
                            CHECK(!f.error);
                            dispatch_semaphore_signal(done);
                        }];
                        @synchronized (trace) { won++; }
                    } @catch (NSException *exception) {
                        CHECK([exception.name isEqual:NSInvalidArgumentException]);
                        @synchronized (trace) { refused++; }
                    }
                }
            });
        }
        CHECK(!dispatch_group_wait(group, dispatch_time(DISPATCH_TIME_NOW, 5*NSEC_PER_SEC)));
        awaitSignal(done);
        CHECK(won == 1 && refused == 1 && trace.made == before+1);
        [a reset];
    }

    // A wait must survive until the backend confirms scheduling. Force
    // the first schedule to fail *after* the next command is encoded.
    dispatch_semaphore_t schedulePermit = dispatch_semaphore_create(0);
    [trace.ops removeAllObjects];
    [rival waitForEvent:event value:5];
    trace.scheduleGate = schedulePermit;
    trace.failSchedule = YES;
    for (unsigned i = 0; i < 2; i++) {
        encode(b, a, state, table);
        [rival rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
            CHECK(f.error); // second callback also carries the prior wait failure
            dispatch_semaphore_signal(done);
        }];
        trace.scheduleGate = nil;
        trace.failSchedule = NO;
    }
    CHECK([trace.ops isEqual:(@[@5, @"begin", @"pso", @"threads", @"end",
                                 @5, @"begin", @"pso", @"threads", @"end"])]);
    dispatch_semaphore_signal(schedulePermit);
    awaitSignal(done); awaitSignal(done);
    INVALID([rival waitForEvent:event value:6]);
    [a reset];

    // A Metal 4 encoder can mix transfers with compute. The second dispatch
    // does not reselect the pipeline or the table.
    HostBuffer *src = [HostBuffer new], *dst = [HostBuffer new];
    src.device = dst.device = device;
    src.base = 0x30000; dst.base = 0x40000; src.length = dst.length = 16;
    [table setAddress:src.gpuAddress atIndex:0];
    [trace.ops removeAllObjects];
    [b beginCommandBufferWithAllocator:a];
    id<MTL4ComputeCommandEncoder> sequence = [b computeCommandEncoder];
    [sequence setComputePipelineState:(id)state];
    [sequence setArgumentTable:table];
    [sequence setImageblockWidth:16 height:8];
    [sequence setThreadgroupMemoryLength:128 atIndex:2];
    [sequence dispatchThreads:one threadsPerThreadgroup:one];
    [sequence barrierAfterEncoderStages:MTLStageDispatch beforeEncoderStages:MTLStageBlit
                      visibilityOptions:MTL4VisibilityOptionDevice];
    [sequence copyFromBuffer:(id)src sourceOffset:0 toBuffer:(id)dst destinationOffset:8 size:4];
    [sequence fillBuffer:(id)dst range:NSMakeRange(4,4) value:0x33];
    [sequence barrierAfterEncoderStages:MTLStageBlit beforeEncoderStages:MTLStageDispatch
                      visibilityOptions:MTL4VisibilityOptionDevice];
    [sequence dispatchThreadgroups:one threadsPerThreadgroup:one];
    CHECK([sequence stages] == (MTLStageDispatch | MTLStageBlit));
    [sequence endEncoding]; [b endCommandBuffer];
    [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error);
        dispatch_semaphore_signal(done);
    }];
    awaitSignal(done);
    CHECK([trace.ops isEqual:(@[@"begin", @"pso", @"imageblock", @"memory", @0, @"threads", @"barrier", @"end",
        @"blit", @"copy", @"fill", @"end", @"begin", @"pso", @"imageblock", @"memory", @0, @"groups", @"end"])]);
    [a reset];
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    [sequence fillBuffer:(id)dst range:NSMakeRange(4,4) value:0x33];
    INVALID([sequence dispatchThreadsWithIndirectBuffer:src.gpuAddress]);
    INVALID([b endCommandBuffer]);
    INVALID([q commit:batch count:1]);
    [a reset];

    HostFence *fence = [HostFence new]; fence.device = device;
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    [sequence updateFence:fence afterEncoderStages:MTLStageDispatch];
    INVALID([sequence waitForFence:fence beforeEncoderStages:MTLStageDispatch]);
    INVALID([b endCommandBuffer]);
    [a reset];
    [trace.ops removeAllObjects];
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    [sequence updateFence:fence afterEncoderStages:MTLStageDispatch];
    [sequence endEncoding];
    sequence = [b computeCommandEncoder];
    [sequence waitForFence:fence beforeEncoderStages:MTLStageDispatch];
    [sequence endEncoding];
    [b endCommandBuffer];
    [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error);
        dispatch_semaphore_signal(done);
    }];
    awaitSignal(done);
    CHECK([trace.ops isEqual:(@[@"begin", @"update", @"end", @"begin", @"wait", @"end"])]);
    [a reset];

    // Commit-time set union. Each list is read once. Local additions must
    // not affect a sibling that only uses the queue's residency.
    HostSet *shared = [HostSet new], *local = [HostSet new];
    shared.device = local.device = device;
    HostState *extra = [HostState new]; extra.device = device;
    [shared addAllocation:(id)state]; [shared commit];
    [local addAllocation:(id)state]; [local addAllocation:(id)extra]; [local commit];
    [q addResidencySet:shared];
    [b beginCommandBufferWithAllocator:a];
    id<MTLResidencySet> sets[] = {shared, local, shared};
    [b useResidencySets:sets count:3];
    sequence = [b computeCommandEncoder];
    [sequence setComputePipelineState:(id)state];
    [sequence dispatchThreads:one threadsPerThreadgroup:one];
    [sequence endEncoding]; [b endCommandBuffer];
    encode(c, a, state, table);
    NSUInteger declarations = trace.declarations;
    [q rnCommit:batch count:2 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error);
        dispatch_semaphore_signal(done);
    }];
    awaitSignal(done);
    CHECK(shared.reads == 1 && local.reads == 1 && trace.declarations == declarations + 3);
    [q removeResidencySet:shared];
    [a reset];

    // An incomplete indirect argument or a nonresident one must never
    // reach the driver or submit a prefix.
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    [sequence setComputePipelineState:(id)state];
    INVALID([sequence dispatchThreadgroupsWithIndirectBuffer:src.gpuAddress+8 threadsPerThreadgroup:one]);
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    [sequence setComputePipelineState:(id)state];
    [sequence dispatchThreadgroupsWithIndirectBuffer:src.gpuAddress threadsPerThreadgroup:one];
    [sequence endEncoding]; [b endCommandBuffer];
    NSUInteger submitted = trace.submitted;
    [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK([f.error.localizedDescription containsString:@"not resident"]);
        dispatch_semaphore_signal(done);
    }];
    awaitSignal(done);
    CHECK(trace.submitted == submitted);
    [a reset];

    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    [sequence setComputePipelineState:(id)state];
    [sequence dispatchThreads:one threadsPerThreadgroup:one];
    INVALID([b writeTimestampIntoHeap:(id)state atIndex:0]);
    INVALID([sequence endEncoding]);
    INVALID([q commit:batch count:1]);
    [a reset];
    [b beginCommandBufferWithAllocator:a];
    INVALID([b writeTimestampIntoHeap:(id)state atIndex:0]);
    INVALID([b endCommandBuffer]);
    [a reset];

    // A referenced PSO must be resident. The eight-byte indirect range
    // also needs committed residency; the CPU sink never maps that address.
    HostICB *commandsICB = [HostICB new];
    commandsICB.device = device;
    commandsICB.size = 3;
    commandsICB.states[@1] = state;
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    INVALID([sequence executeCommandsInBuffer:commandsICB withRange:NSMakeRange(2,2)]);
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    INVALID([sequence executeCommandsInBuffer:commandsICB indirectBuffer:src.gpuAddress+12]);
    [a reset];
    for (unsigned mode = 0; mode < 3; mode++) {
        [trace.ops removeAllObjects];
        [b beginCommandBufferWithAllocator:a];
        if (mode) [b useResidencySet:shared];
        sequence = [b computeCommandEncoder];
        [sequence setArgumentTable:table];
        [table setAddress:src.gpuAddress atIndex:0];
        [sequence executeCommandsInBuffer:commandsICB withRange:NSMakeRange(1,2)];
        [table setAddress:src.gpuAddress+4 atIndex:0];
        if (mode == 1)
            [sequence executeCommandsInBuffer:commandsICB indirectBuffer:src.gpuAddress+8];
        else [sequence executeCommandsInBuffer:commandsICB withRange:NSMakeRange(1,2)];
        [sequence endEncoding]; [b endCommandBuffer];
        NSUInteger before = trace.submitted;
        [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
            if (!mode) CHECK([f.error.localizedDescription containsString:@"pipeline is not resident"]);
            else if (mode == 1) CHECK([f.error.localizedDescription containsString:@"range buffer is not resident"]);
            else CHECK(!f.error);
            dispatch_semaphore_signal(done);
        }];
        awaitSignal(done);
        CHECK(trace.submitted == before + (mode == 2));
        if (mode == 2)
            CHECK([trace.ops isEqual:(@[@"begin", @0, @"icb", @"offset", @4, @"icb", @"end"])]);
        [a reset];
    }

    // Direct texture transfers reuse the native blit encoder. Invalid format
    // and cross-device sources cancel the whole logical command first.
    HostTexture *ts = [HostTexture new], *td = [HostTexture new];
    for (HostTexture *t in @[ts,td]) {
        t.device = device; t.width = t.height = 4; t.depth = t.sampleCount = t.arrayLength = 1;
        t.textureType = MTLTextureType2D; t.mipmapLevelCount = 3;
        t.pixelFormat = MTLPixelFormatRGBA8Unorm;
    }
    HostBuffer *pixels = [HostBuffer new];
    pixels.length = 80; pixels.device = device;
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    ts.device = other;
    INVALID([sequence copyFromTexture:(id)ts toTexture:(id)td]);
    ts.device = device; ts.pixelFormat = MTLPixelFormatBC1_RGBA;
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    INVALID([sequence generateMipmapsForTexture:(id)ts]);
    ts.pixelFormat = MTLPixelFormatRGBA8Unorm;
    [trace.ops removeAllObjects];
    [b beginCommandBufferWithAllocator:a];
    sequence = [b computeCommandEncoder];
    MTLOrigin zero = MTLOriginMake(0,0,0);
    [sequence copyFromBuffer:(id)pixels sourceOffset:4 sourceBytesPerRow:20 sourceBytesPerImage:80
       sourceSize:MTLSizeMake(4,4,1) toTexture:(id)ts destinationSlice:0 destinationLevel:0 destinationOrigin:zero];
    [sequence generateMipmapsForTexture:(id)ts];
    [sequence copyFromTexture:(id)ts toTexture:(id)td];
    [sequence copyFromTexture:(id)td sourceSlice:0 sourceLevel:1 sourceOrigin:zero sourceSize:MTLSizeMake(2,2,1)
        toBuffer:(id)pixels destinationOffset:64 destinationBytesPerRow:8 destinationBytesPerImage:0
        options:MTLBlitOptionNone];
    CHECK([sequence stages] == MTLStageBlit);
    [sequence endEncoding]; [b endCommandBuffer];
    [q rnCommit:batch count:1 feedback:^(id<MTL4CommitFeedback> f) {
        CHECK(!f.error);
        dispatch_semaphore_signal(done);
    }];
    awaitSignal(done);
    CHECK([trace.ops isEqual:(@[@"blit", @"upload", @"mipmap", @"image", @"download", @"end"])]);
    [a reset];
}

int main(int argc, char **argv) {
    @autoreleasepool {
        CHECK(argc == 2);
        metadata(!strcmp(argv[1], "registered"));
        runHost();
        puts("Metal 4 macOS host: ABI, snapshots, queue order and retirement passed (test sink, no GPU)");
    }
    return 0;
}
