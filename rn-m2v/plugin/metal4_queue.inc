// SPDX-License-Identifier: LGPL-3.0-or-later
#import "metal4_feedback.h"
#include "metal4_waits.h"

// Lower a whole Metal 4 commit into one existing runtime command. This keeps
// native submission, event ordering, IOSurface publication and retirement in
// commands.m. A replay error poisons the command before any GPU submission.
@interface RNM2V4Replay : NSObject {
@public
    RedNaviM2VCommandBuffer *command;
    id<MTLComputeCommandEncoder> encoder;
    id<MTLBlitCommandEncoder> blit;
    NSOrderedSet *resident;
}
@end

static MTLSize rn4_size_value(const uint32_t *v) { return MTLSizeMake(v[0], v[1], v[2]); }

static bool rn4_resident_buffer(RNM2V4Replay *replay, RedNaviM2VBuffer *buffer) {
    if (!rn4_live(buffer, replay->command.queue.device, RN4_BUFFER)) return false;
    return [replay->resident containsObject:buffer] ||
           (buffer.heap && [replay->resident containsObject:buffer.heap]);
}

static bool rn4_lower(void *context, const rn4_op *op) {
    RNM2V4Replay *replay = (__bridge RNM2V4Replay *)context;
    RedNaviM2VCommandBuffer *cmd = replay->command;
    id<MTLComputeCommandEncoder> enc = replay->encoder;
    id device = cmd.queue.device;
    id object = (__bridge id)op->object;
    if (cmd.error) return false;
    // The compute opcodes precede RN4_BLIT_BEGIN. All transfers follow it.
    if (op->code > RN4_BEGIN && op->code < RN4_BLIT_BEGIN && !enc) return false;
    if (op->code > RN4_BLIT_BEGIN && op->code < RN4_END && !replay->blit) return false;
    switch (op->code) {
        case RN4_BLIT_BEGIN:
            if (enc || replay->blit) return false;
            replay->blit = [(id<MTLCommandBuffer>)cmd blitCommandEncoder];
            if (!replay->blit) return false;
            break;
        case RN4_COPY: {
            id destination = (__bridge id)op->copy.dest;
            if (!rn4_live(object, device, RN4_BUFFER) ||
                !rn4_live(destination, device, RN4_BUFFER)) return false;
            [replay->blit copyFromBuffer:object sourceOffset:op->copy.from toBuffer:destination
                       destinationOffset:op->copy.to size:op->length];
            break;
        }
        case RN4_FILL:
            if (!rn4_live(object, device, RN4_BUFFER)) return false;
            [replay->blit fillBuffer:object range:NSMakeRange(op->fill.offset, op->length)
                               value:op->fill.value];
            break;
        case RN4_UPLOAD: case RN4_DOWNLOAD: {
            id texture = (__bridge id)op->linear.texture;
            if (!rn4_live(object, device, RN4_BUFFER) || !rn4_live(texture, device, RN4_TEXTURE))
                return false;
            MTLOrigin origin = MTLOriginMake(op->linear.x, op->linear.y, 0);
            MTLSize size = MTLSizeMake(op->linear.width, op->linear.height, 1);
            if (op->code == RN4_UPLOAD)
                [replay->blit copyFromBuffer:object sourceOffset:op->linear.offset
                    sourceBytesPerRow:op->linear.row sourceBytesPerImage:0 sourceSize:size
                    toTexture:texture destinationSlice:0 destinationLevel:op->index destinationOrigin:origin];
            else
                [replay->blit copyFromTexture:texture sourceSlice:0 sourceLevel:op->index
                    sourceOrigin:origin sourceSize:size toBuffer:object destinationOffset:op->linear.offset
                    destinationBytesPerRow:op->linear.row destinationBytesPerImage:0];
            break;
        }
        case RN4_IMAGE_COPY: {
            id dest = (__bridge id)op->region.dest;
            if (!rn4_live(object, device, RN4_TEXTURE) || !rn4_live(dest, device, RN4_TEXTURE)) return false;
            if (op->whole)
                [replay->blit copyFromTexture:object toTexture:dest];
            else if (op->region.levels > 1)
                [replay->blit copyFromTexture:object sourceSlice:0 sourceLevel:op->region.src
                    toTexture:dest destinationSlice:0 destinationLevel:op->region.dst
                    sliceCount:1 levelCount:op->region.levels];
            else
                [replay->blit copyFromTexture:object sourceSlice:0 sourceLevel:op->region.src
                    sourceOrigin:MTLOriginMake(op->region.x, op->region.y, 0)
                    sourceSize:MTLSizeMake(op->region.width, op->region.height, 1)
                    toTexture:dest destinationSlice:0 destinationLevel:op->region.dst
                    destinationOrigin:MTLOriginMake(op->region.dx, op->region.dy, 0)];
            break;
        }
        case RN4_MIPMAP:
            if (!rn4_live(object, device, RN4_TEXTURE)) return false;
            [replay->blit generateMipmapsForTexture:object];
            break;
        case RN4_BEGIN:
            if (enc || replay->blit) return false;
            replay->encoder = [(id<MTLCommandBuffer>)cmd computeCommandEncoder];
            if (!replay->encoder) return false;
            for (id allocation in replay->resident) {
                MTLResourceUsage usage = MTLResourceUsageRead | MTLResourceUsageWrite;
                if ([allocation isKindOfClass:RedNaviM2VTexture.class]) {
                    MTLTextureUsage u = ((RedNaviM2VTexture *)allocation).usage;
                    if (u && !(u & MTLTextureUsageShaderWrite)) usage = MTLResourceUsageRead;
                }
                rn_declare(cmd, allocation, usage);
                if (cmd.error) return false;
            }
            break;
        case RN4_PIPELINE:
            [enc setComputePipelineState:object];
            break;
        case RN4_BIND_BUFFER:
            if (object && !rn4_live(object, device, RN4_BUFFER)) return false;
            if (op->bind.stride)
                [enc setBuffer:object offset:op->bind.offset attributeStride:op->bind.stride atIndex:op->index];
            else [enc setBuffer:object offset:op->bind.offset atIndex:op->index];
            break;
        case RN4_BUFFER_OFFSET:
            if (op->bind.stride)
                [enc setBufferOffset:op->bind.offset attributeStride:op->bind.stride atIndex:op->index];
            else [enc setBufferOffset:op->bind.offset atIndex:op->index];
            break;
        case RN4_BIND_TEXTURE:
            if (object && !rn4_live(object, device, RN4_TEXTURE)) return false;
            [enc setTexture:object atIndex:op->index];
            break;
        case RN4_BIND_SAMPLER:
            if (object && !rn4_live(object, device, RN4_SAMPLER)) return false;
            [enc setSamplerState:object atIndex:op->index];
            break;
        case RN4_GROUPS:
            [enc dispatchThreadgroups:rn4_size_value(op->direct.grid)
                threadsPerThreadgroup:rn4_size_value(op->direct.group)];
            break;
        case RN4_THREADS:
            [enc dispatchThreads:rn4_size_value(op->direct.grid)
                threadsPerThreadgroup:rn4_size_value(op->direct.group)];
            break;
        case RN4_INDIRECT: {
            RedNaviM2VBuffer *buffer = object;
            if (!rn4_resident_buffer(replay, buffer)) {
                [cmd recordFailure:@"Metal 4 indirect dispatch buffer is not resident"];
                return false;
            }
            [enc dispatchThreadgroupsWithIndirectBuffer:(id)buffer indirectBufferOffset:op->indirect.offset
                                 threadsPerThreadgroup:rn4_size_value(op->indirect.group)];
            break;
        }
        case RN4_EXECUTE: case RN4_EXECUTE_RANGE: {
            RNM2VIndirectBuffer *icb = object;
            if (!rn4_indirect_commands(icb, device).object) return false;
            RedNaviM2VBuffer *range = (__bridge id)op->icb.range;
            if (range && !rn4_resident_buffer(replay, range)) {
                [cmd recordFailure:@"Metal 4 command range buffer is not resident"];
                return false;
            }
            // The adapter tracks CPU-bound pipeline wrappers in states.
            // Hold the same lock as indirect.inc through native capture.
            // GPU-written references still require caller-supplied residency.
            @synchronized (icb) {
                for (NSNumber *slot in icb.states) {
                    id state = icb.states[slot];
                    if (![state isKindOfClass:RedNaviM2VComputeState.class] ||
                        ![replay->resident containsObject:state]) {
                        [cmd recordFailure:@"Metal 4 indirect compute pipeline is not resident"];
                        return false;
                    }
                }
                if (range)
                    [enc executeCommandsInBuffer:icb indirectBuffer:(id)range indirectBufferOffset:op->icb.offset];
                else [enc executeCommandsInBuffer:icb withRange:NSMakeRange(op->icb.first, op->icb.count)];
            }
            break;
        }
        case RN4_MEMORY:
            [enc setThreadgroupMemoryLength:op->bytes atIndex:op->index];
            break;
        case RN4_IMAGEBLOCK:
            [enc setImageblockWidth:op->imageblock.width height:op->imageblock.height];
            break;
        case RN4_BARRIER:
            // The pinned runtime already orders encoders. Strengthen an
            // intra-pass dispatch barrier to the runtime's global barrier.
            [enc memoryBarrierWithScope:MTLBarrierScopeBuffers | MTLBarrierScopeTextures];
            break;
        case RN4_UPDATE_FENCE: [enc updateFence:object]; break;
        case RN4_WAIT_FENCE: [enc waitForFence:object]; break;
        case RN4_END:
            if (replay->blit) {
                [replay->blit endEncoding];
                replay->blit = nil;
            } else if (enc) {
                [enc endEncoding];
                replay->encoder = nil;
            } else return false;
            break;
    }
    return !cmd.error;
}

@implementation RNM2V4Replay
- (void)encode:(NSArray<RNM2V4Recording *> *)records queueSets:(NSArray *)queueSets {
    // Read each committed list once per batch, even if used by both queue
    // and command buffer. Pending additions are never indirect declarations.
    NSMapTable *snapshots = nil;
    NSMutableOrderedSet *common = nil;
    if (queueSets.count) {
        snapshots = [NSMapTable strongToStrongObjectsMapTable];
        common = [NSMutableOrderedSet orderedSet];
        for (RNM2VResidencySet *set in queueSets) {
            NSArray *objects = set.rnCommitted;
            [snapshots setObject:objects forKey:set];
            [common addObjectsFromArray:objects];
        }
    }
    for (RNM2V4Recording *r in records) {
        if (!r->sets.count) continue;
        if (!snapshots) snapshots = [NSMapTable strongToStrongObjectsMapTable];
        for (RNM2VResidencySet *set in r->sets)
            if (![snapshots objectForKey:set]) [snapshots setObject:set.rnCommitted forKey:set];
    }
    for (RNM2V4Recording *r in records) {
        // The common queue-only case shares one ordered set across the batch.
        // Only records contributing a local set need their own union.
        NSMutableOrderedSet *local = nil;
        for (RNM2VResidencySet *set in r->sets) {
            if ([queueSets containsObject:set]) continue;
            NSArray *objects = [snapshots objectForKey:set];
            if (!objects.count) continue;
            if (!local) local = common ? [common mutableCopy] : [NSMutableOrderedSet orderedSet];
            [local addObjectsFromArray:objects];
        }
        resident = local ?: common;
        if (rn4_replay(&r->record, rn4_lower, (__bridge void *)self) || encoder || blit) {
            [command recordFailure:@"Metal 4 command rejected during compute replay"];
            [encoder endEncoding];
            [blit endEncoding];
            encoder = nil;
            blit = nil;
            return;
        }
    }
}
@end

@interface RNM2V4Feedback : NSObject <MTL4CommitFeedback>
@property(nonatomic, strong) NSError *error;
@property(nonatomic) CFTimeInterval GPUStartTime;
@property(nonatomic) CFTimeInterval GPUEndTime;
@end
@implementation RNM2V4Feedback
@end

// Public MTL4CommitOptions has an add method but no public enumeration API.
// Only use an object-returning accessor when provided by the platform. Never
// inspect ivars, patch the framework, or silently discard a registered block.
@protocol RNM2V4ReadableOptions <NSObject>
- (NSArray *)feedbackHandlers;
@end
static NSArray *rn4_handlers(MTL4CommitOptions *options) {
    if (!options) return @[];
    SEL getter = @selector(feedbackHandlers);
    if (![options isKindOfClass:MTL4CommitOptions.class] || ![options respondsToSelector:getter]) return nil;
    NSMethodSignature *signature = [options methodSignatureForSelector:getter];
    if (signature.numberOfArguments != 2 || signature.methodReturnType[0] != '@') return nil;
    NSArray *source = [(id<RNM2V4ReadableOptions>)options feedbackHandlers];
    if (![source isKindOfClass:NSArray.class]) return nil;
    NSMutableArray *result = [NSMutableArray arrayWithCapacity:source.count];
    Class block = NSClassFromString(@"NSBlock");
    for (id handler in source) {
        if (!block || ![handler isKindOfClass:block]) return nil;
        [result addObject:[handler copy]];
    }
    return [result copy];
}

static NSArray *rn4_take(id device, const id<MTL4CommandBuffer> *buffers, NSUInteger count) {
    if (!buffers || !count || count > RN4_MAX_BATCH) { rn4_require(RN4_RANGE); return nil; }
    @synchronized (device) {
        rn4_record *records[RN4_MAX_BATCH];
        NSMutableArray *batch = [NSMutableArray arrayWithCapacity:count];
        for (NSUInteger i = 0; i < count; i++) {
            RNM2V4CommandBuffer *buffer = (RNM2V4CommandBuffer *)buffers[i];
            if (![buffer isKindOfClass:RNM2V4CommandBuffer.class] || buffer.device != device) {
                rn4_require(RN4_FOREIGN); return nil;
            }
            if (!buffer->current) { rn4_require(RN4_STATE); return nil; }
            [batch addObject:buffer->current];
            records[i] = &buffer->current->record;
        }
        rn4_require(rn4_claim(records, count, (__bridge const void *)device));
        for (NSUInteger i = 0; i < count; i++) ((RNM2V4CommandBuffer *)buffers[i])->current = nil;
        return batch;
    }
}

static bool rn4_lower_wait(void *context, void *object, uint64_t value) {
    RedNaviM2VCommandBuffer *cmd = (__bridge RedNaviM2VCommandBuffer *)context;
    id<MTLEvent> event = (__bridge id<MTLEvent>)object;
    [cmd rnHold:event];
    [(id<MTLCommandBuffer>)cmd encodeWaitForEvent:event value:value];
    return !cmd.error;
}

@interface RNM2V4Queue : NSObject <MTL4CommandQueue, RNM2V4QueueFeedback>
@property(readonly) id<MTLDevice> device;
@property(readonly) NSString *label;
@property(atomic, strong) NSError *rnEventError;
- (instancetype)initWithQueue:(RedNaviM2VQueue *)queue descriptor:(MTL4CommandQueueDescriptor *)desc;
@end

@implementation RNM2V4Queue {
    RedNaviM2VQueue *_native;
    RNM2VCallbacks *_feedback;
    NSArray *_sets;
    rn4_waits _waits;
}
- (void)dealloc { rn4_wait_clear(&_waits); }
- (instancetype)initWithQueue:(RedNaviM2VQueue *)queue descriptor:(MTL4CommandQueueDescriptor *)desc {
    if ((self = [super init])) {
        _native = queue;
        _device = queue.device;
        _waits = (rn4_waits){ .device = (__bridge const void *)_device, .refs = rn4_objects };
        _label = [desc.label copy];
        _feedback = [[RNM2VCallbacks alloc] initWithTarget:desc.feedbackQueue];
    }
    return self;
}
- (void)addResidencySets:(const id<MTLResidencySet> [])sets count:(NSUInteger)n {
    @synchronized (self) { _sets = rn4_sets(_device, _sets, sets, n, NO); }
}
- (void)addResidencySet:(id<MTLResidencySet>)set { [self addResidencySets:&set count:1]; }
- (void)removeResidencySets:(const id<MTLResidencySet> [])sets count:(NSUInteger)n {
    @synchronized (self) { _sets = rn4_sets(_device, _sets, sets, n, YES); }
}
- (void)removeResidencySet:(id<MTLResidencySet>)set { [self removeResidencySets:&set count:1]; }

- (void)rnTrackWaits:(id<MTLCommandBuffer>)cmd {
    uint64_t through = _waits.revision;
    [cmd addScheduledHandler:^(id<MTLCommandBuffer> scheduled) {
        void *removed[RN4_MAX_WAITS];
        size_t count;
        @synchronized (self) { count = rn4_wait_scheduled(&self->_waits, through, removed); }
        for (size_t i = 0; i < count; i++) rn4_drop_object(removed[i]);
    }];
}

- (void)rnSubmit:(const id<MTL4CommandBuffer> [])buffers count:(NSUInteger)count handlers:(NSArray *)handlers {
    if (!handlers) { rn_invalid(@"Metal 4 commit options have no readable feedback handlers"); return; }
    @synchronized (self) {
        NSArray<RNM2V4Recording *> *batch = rn4_take(_device, buffers, count);
        RedNaviM2VCommandBuffer *native = (id)[(id<MTLCommandQueue>)_native commandBuffer];
        if (!native) {
            // A failed allocation still takes the existing ordered error lane.
            native = [RedNaviM2VCommandBuffer new];
            native.queue = _native;
            [native recordFailure:@"Metal 4 backend command allocation failed"];
        } else if (self.rnEventError) {
            [native recordFailure:@"prior Metal 4 event failed"];
        } else {
            RNM2V4Replay *replay = [RNM2V4Replay new];
            replay->command = native;
            @try {
                if (!rn4_wait_encode(&_waits, rn4_lower_wait, (__bridge void *)native))
                    [replay encode:batch queueSets:_sets];
            } @catch (NSException *exception) {
                [native recordFailure:exception.reason ?: @"Metal 4 reference rejected"];
            }
        }
        BOOL consumesWaits = _waits.count && !native.error;
        id<MTLCommandBuffer> cmd = (id)native;
        if (consumesWaits) [self rnTrackWaits:cmd];
        [cmd addCompletedHandler:^(id<MTLCommandBuffer> done) {
            if (consumesWaits && done.error) self.rnEventError = done.error;
            // commands.m calls this after retirement/publication, even on
            // schedule failure. Reclaim before user callbacks can reset.
            for (RNM2V4Recording *r in batch) rn4_finish(&r->record, true);
            NSError *error = done.error ?: self.rnEventError;
            if (!handlers.count) {
                if (error) os_log_error(rn_log(), "Metal 4 commit failed: %{public}@", error);
                return;
            }
            RNM2V4Feedback *result = [RNM2V4Feedback new];
            if (error) result.error = [NSError errorWithDomain:MTL4CommandQueueErrorDomain
                code:MTL4CommandQueueErrorInternal userInfo:@{NSUnderlyingErrorKey:error,
                NSLocalizedDescriptionKey:error.localizedDescription ?: @"Metal 4 backend failure"}];
            result.GPUStartTime = done.GPUStartTime;
            result.GPUEndTime = done.GPUEndTime;
            [self->_feedback notify:^{
                for (MTL4CommitFeedbackHandler handler in handlers) handler(result);
            }];
        }];
        [cmd commit];
    }
}
- (void)commit:(const id<MTL4CommandBuffer> [])buffers count:(NSUInteger)count {
    [self rnSubmit:buffers count:count handlers:@[]];
}
- (void)commit:(const id<MTL4CommandBuffer> [])buffers count:(NSUInteger)count options:(MTL4CommitOptions *)options {
    [self rnSubmit:buffers count:count handlers:rn4_handlers(options)];
}
- (void)rnCommit:(const id<MTL4CommandBuffer> [])buffers count:(NSUInteger)count
        feedback:(MTL4CommitFeedbackHandler)handler {
    [self rnSubmit:buffers count:count handlers:handler ? @[[handler copy]] : @[]];
}

// Signals must be submitted even without a subsequent compute batch.
- (void)rnFlushWaitsAndSignal:(id<MTLEvent>)event value:(uint64_t)value {
    id<MTLCommandBuffer> cmd = [(id<MTLCommandQueue>)_native commandBuffer];
    if (!cmd) { rn_invalid(@"Metal 4 event command allocation failed"); return; }
    if (rn4_wait_encode(&_waits, rn4_lower_wait, (__bridge void *)cmd)) {
        rn_invalid(cmd.error.localizedDescription); return;
    }
    [(RedNaviM2VCommandBuffer *)cmd rnHold:event];
    [cmd encodeSignalEvent:event value:value];
    if (cmd.error) { rn_invalid(cmd.error.localizedDescription); return; }
    if (_waits.count) [self rnTrackWaits:cmd];
    [cmd addCompletedHandler:^(id<MTLCommandBuffer> done) {
        if (done.error) {
            self.rnEventError = done.error;
            os_log_error(rn_log(), "Metal 4 queue event failed: %{public}@", done.error);
        }
    }];
    [cmd commit];
}
- (void)rnEvent:(id<MTLEvent>)event value:(uint64_t)value signal:(BOOL)signal {
    if (![event isKindOfClass:RNM2VEvent.class] || event.device != _device || !((RNM2VEvent *)event).handle) {
        rn_invalid(@"foreign Metal 4 event"); return;
    }
    @synchronized (self) {
        if (self.rnEventError) { rn_invalid(@"prior Metal 4 event failed"); return; }
        if (signal) { [self rnFlushWaitsAndSignal:event value:value]; return; }
        const void *device = (__bridge const void *)event.device;
        rn4_result rc = rn4_wait_add(&_waits, device, (__bridge void *)event, value);
        if (rc == RN4_CAPACITY) {
            rn_invalid(@"Metal 4 pending event wait limit exceeded");
            return;
        }
        rn4_require(rc);
    }
}
- (void)signalEvent:(id<MTLEvent>)event value:(uint64_t)value { [self rnEvent:event value:value signal:YES]; }
- (void)waitForEvent:(id<MTLEvent>)event value:(uint64_t)value { [self rnEvent:event value:value signal:NO]; }
- (void)signalDrawable:(id<MTLDrawable>)drawable { rn_invalid(@"Metal 4 drawable signaling is unavailable"); }
- (void)waitForDrawable:(id<MTLDrawable>)drawable { rn_invalid(@"Metal 4 drawable waits are unavailable"); }
- (void)copyBufferMappingsFromBuffer:(id<MTLBuffer>)src toBuffer:(id<MTLBuffer>)dst
    operations:(const MTL4CopySparseBufferMappingOperation [])ops count:(NSUInteger)n {
    rn_invalid(@"Metal 4 sparse buffer copy is unavailable");
}
- (void)copyTextureMappingsFromTexture:(id<MTLTexture>)src toTexture:(id<MTLTexture>)dst
    operations:(const MTL4CopySparseTextureMappingOperation [])ops count:(NSUInteger)n {
    rn_invalid(@"Metal 4 sparse texture copy is unavailable");
}
- (void)updateBufferMappings:(id<MTLBuffer>)buffer heap:(id<MTLHeap>)heap
    operations:(const MTL4UpdateSparseBufferMappingOperation [])ops count:(NSUInteger)n {
    rn_invalid(@"Metal 4 sparse buffer mapping is unavailable");
}
- (void)updateTextureMappings:(id<MTLTexture>)texture heap:(id<MTLHeap>)heap
    operations:(const MTL4UpdateSparseTextureMappingOperation [])ops count:(NSUInteger)n {
    rn_invalid(@"Metal 4 sparse texture mapping is unavailable");
}
@end
