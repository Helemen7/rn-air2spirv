#import "objects.h"
#include <stdatomic.h>
#ifdef RN_M2V_FX314
#import "fx314.h"
#endif
#ifdef RN_M2V_DCN_TARGETS
#import "target_output.inc"
#endif

#ifdef RN_M2V_DESKTOP
#import "game_pacing.h"
#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
#include "simulator_client.h"
#endif
#include <mach-o/dyld.h>
#include <sys/stat.h>
#import <os/log.h>
#ifdef RN_M2V_DCN_TARGETS
#include <os/lock.h>
#include <time.h>

// Only commands with a real display lease. Record intervals on the same
// monotonic clock across both serial queues. No IDs, addresses or pixels.
typedef struct {
    uint64_t commit, queued, worker, scheduled;
} RNDisplayTimes;
typedef struct {
    uint64_t count, prepare, dispatch, submit, retire, publish, total, peak, over5, over10;
} RNDisplaySpan;
static os_unfair_lock rnSpanLock = OS_UNFAIR_LOCK_INIT;
static RNDisplaySpan rnSpan;
static uint64_t rnTime(void) { return clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW); }

static void rnObserveDisplay(RNDisplayTimes t, uint64_t retired, uint64_t published) {
    uint64_t total = published - t.commit;
    os_unfair_lock_lock(&rnSpanLock);
    rnSpan.count++;
    rnSpan.prepare += t.queued - t.commit;
    rnSpan.dispatch += t.worker - t.queued;
    rnSpan.submit += t.scheduled - t.worker;
    rnSpan.retire += retired - t.scheduled;
    rnSpan.publish += published - retired;
    rnSpan.total += total;
    if (total > rnSpan.peak) rnSpan.peak = total;
    rnSpan.over5 += total > 5000000;
    rnSpan.over10 += total > 10000000;
    os_unfair_lock_unlock(&rnSpanLock);
}

static void rnReportDisplay(os_log_t log) {
    os_unfair_lock_lock(&rnSpanLock);
    RNDisplaySpan s = rnSpan;
    rnSpan = (RNDisplaySpan){0};
    os_unfair_lock_unlock(&rnSpanLock);
    if (!s.count) return;
    uint64_t scale = s.count * 1000;
    os_log(log, "rn-m2v display outputs=%{public}llu mean_us prepare=%{public}llu dispatch=%{public}llu submit_to_scheduled=%{public}llu scheduled_to_retired=%{public}llu publish=%{public}llu total=%{public}llu peak_us=%{public}llu over5ms=%{public}llu over10ms=%{public}llu",
           s.count, s.prepare/scale, s.dispatch/scale, s.submit/scale, s.retire/scale,
           s.publish/scale, s.total/scale, s.peak/1000, s.over5, s.over10);
}
#endif

// The desktop bundle can also be loaded in a video helper. Match the actual
// system executable once, independently of that client's Metal admission.
static void reportPacing(RedNaviM2VQueue *queue, const rn_m2v_command *command) {
    static os_log_t log;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        char executable[PATH_MAX] = {0};
        uint32_t size = sizeof executable;
        struct stat actual, expected;
        if (_NSGetExecutablePath(executable, &size)) return;
        if (!stat(executable, &actual) &&
            !stat("/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer", &expected) &&
            actual.st_dev == expected.st_dev && actual.st_ino == expected.st_ino)
            log = os_log_create("org.rednavi.m2v", "pacing");
#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
        // Only commands from admitted workers reach this point.
        else if (rn_sim_requirement(executable, getuid(), geteuid(), RN_M2V_SIM_UID))
            log = os_log_create("org.rednavi.m2v", "simulator");
#endif
    });
    if (!log || !command) return;
    char summary[768];
    if (rn_m2v_command_desktop_stats([(RedNaviM2VDevice *)queue.device rnHandle], command,
                                     summary, sizeof(summary))) {
        os_log(log, "rn-m2v pacing %{public}s", summary);
#ifdef RN_M2V_DCN_TARGETS
#define RN_DCN_READ(x) atomic_load_explicit(&(x),memory_order_relaxed)
        os_log(log, "rn-m2v dcn totals passes=%{public}llu load=%{public}llu direct=%{public}llu candidates=%{public}llu attempts=%{public}llu copies=%{public}llu copy_errors=%{public}llu ready=%{public}llu pool_denied=%{public}llu joined=%{public}llu",
               RN_DCN_READ(rnPasses), RN_DCN_READ(rnLoads), RN_DCN_READ(rnDirectTries),
               RN_DCN_READ(rnCandidates), RN_DCN_READ(rnSnapshotTries), RN_DCN_READ(rnSnapshotCopies),
               RN_DCN_READ(rnCopyRefusals), RN_DCN_READ(rnSnapshotReady), RN_DCN_READ(rnPoolDenied), RN_DCN_READ(rnJoinedCopies));
#undef RN_DCN_READ
        rnReportDisplay(log);
#endif
    }
}
#endif

static _Thread_local char g_err[512];

@implementation RNM2VEvent {
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (void)dealloc { rn_m2v_event_release(_handle); }
- (uint64_t)globalTraceObjectID { return _traceID; }
@end

static void notifyListener(void *ctx, uint64_t value) {
    @autoreleasepool {
        void (^notify)(uint64_t) = (__bridge id)ctx;
        notify(value);
    }
}
static void dropListener(void *ctx) { @autoreleasepool { (void)CFBridgingRelease(ctx); } }

@implementation RNM2VSharedEvent
- (uint64_t)signaledValue { return rn_m2v_event_value(self.handle); }
- (void)setSignaledValue:(uint64_t)value { rn_m2v_event_signal(self.handle, value); }
- (BOOL)waitUntilSignaledValue:(uint64_t)value timeoutMS:(uint64_t)ms {
    return rn_m2v_event_wait(self.handle, value, ms);
}
- (void)notifyListener:(MTLSharedEventListener *)listener atValue:(uint64_t)value block:(MTLSharedEventNotificationBlock)block {
    if (!listener || !block) return;
    dispatch_queue_t queue = listener.dispatchQueue;
    __weak RNM2VSharedEvent *weakEvent = self;
    void (^notify)(uint64_t) = ^(uint64_t reached) {
        RNM2VSharedEvent *event = weakEvent;
        if (event) dispatch_async(queue, ^{ block(event, reached); });
    };
    if (rn_m2v_event_notify(self.handle, value, (__bridge_retained void *)notify, notifyListener, dropListener))
        NSLog(@"rn-m2v: event listener refused");
}
- (MTLSharedEventHandle *)newSharedEventHandle { return nil; } // no cross-process export
@end

@implementation RNM2VFence {
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (void)dealloc { rn_m2v_fence_release(_handle); }
- (uint64_t)globalTraceObjectID { return _traceID; }
@end

@implementation RedNaviM2VQueue {
    NSMutableSet<RNM2VResidencySet *> *_residency;
    RNM2VCallbacks *_fallback;
    RNM2VCallbacks *_lane;
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) {
        _order = [RNM2VOrder new];
        _fallback = [[RNM2VCallbacks alloc] initWithTarget:nil];
        _lane = _fallback;
        _traceID = rn_next_trace_id();
    }
    return self;
}
- (uint64_t)globalTraceObjectID { return _traceID; }
- (NSUInteger)getGPUPriority { return 2; }
// RenderBox reads both values before preloading resources. RADV uses
// one fixed priority for this queue, including while in the background.
- (NSUInteger)getBackgroundGPUPriority { return [self getGPUPriority]; }
- (void)setStatEnabled:(BOOL)enabled { (void)enabled; }
- (void)setStatLocations:(NSUInteger)locations { (void)locations; }
- (void)setStatOptions:(NSUInteger)options { (void)options; }
- (void)addPerfSampleHandler:(void (^)(id, NSData *, NSUInteger))handler { (void)handler; }
- (int)requestCounters:(NSArray *)counters withIndex:(NSUInteger)index { (void)counters; (void)index; return -1; }
// SkyLight configures the command queue through MTLCommandQueueSPI before
// creating a command buffer. These are dispatch objects, not MTLCommandQueues.
- (void)setCompletionQueue:(dispatch_queue_t)target {
    @synchronized (self) {
        if (_lane.target == target) return;
        _lane = (!target || target == _fallback.target) ? _fallback :
                [[RNM2VCallbacks alloc] initWithTarget:target];
    }
}
- (RNM2VCallbacks *)callbackLane { @synchronized (self) { return _lane; } }
- (BOOL)usesDefaultLane:(RNM2VCallbacks *)lane { return lane == _fallback; }
- (dispatch_queue_t)completionQueue { return self.callbackLane.target; }
- (void)setSubmissionQueue:(dispatch_queue_t)queue { _order.submissionQueue = queue; }
- (dispatch_queue_t)submissionQueue { return _order.submissionQueue; }
// RADV does not expose dynamic per-queue priority changes. Report unsupported
// using the SPI's BOOL return value rather than inventing a successful change.
- (BOOL)setGPUPriority:(NSUInteger)priority { (void)priority; return NO; }
- (BOOL)setBackgroundGPUPriority:(NSUInteger)priority { (void)priority; return NO; }
- (BOOL)setGPUPriority:(NSUInteger)priority offset:(uint16_t)offset {
    (void)offset; return [self setGPUPriority:priority];
}
- (BOOL)setBackgroundGPUPriority:(NSUInteger)priority offset:(uint16_t)offset {
    (void)offset; return [self setBackgroundGPUPriority:priority];
}
- (void)insertDebugCaptureBoundary {}
- (void)addResidencySet:(id<MTLResidencySet>)set {
    if (![set isKindOfClass:RNM2VResidencySet.class] || set.device!=_device)
        [NSException raise:NSInvalidArgumentException format:@"foreign residency set"];
    @synchronized(self) {
        if (!_residency) _residency=[NSMutableSet set];
        [_residency addObject:(RNM2VResidencySet *)set];
    }
}
- (void)addResidencySets:(const id<MTLResidencySet> [])sets count:(NSUInteger)n {
    for (NSUInteger i=0;i<n;i++) [self addResidencySet:sets[i]];
}
- (void)removeResidencySet:(id<MTLResidencySet>)set { @synchronized(self) { [_residency removeObject:(id)set]; } }
- (void)removeResidencySets:(const id<MTLResidencySet> [])sets count:(NSUInteger)n {
    for (NSUInteger i=0;i<n;i++) [self removeResidencySet:sets[i]];
}
- (NSArray *)rnSets { @synchronized(self) { return _residency.allObjects; } }
- (void)dealloc { if (_handle) rn_m2v_queue_release(_handle); }
- (id)commandBuffer {
    rn_m2v_command *cmd = NULL;
    if (rn_m2v_command_new(_handle, &cmd, g_err, sizeof(g_err))) return nil;
    RedNaviM2VCommandBuffer *cb = [RedNaviM2VCommandBuffer new];
    cb.handle = cmd;
    cb.queue = self;
    return cb;
}
- (id)commandBufferWithDescriptor:(MTLCommandBufferDescriptor *)descriptor {
    // Always retain resources; per-encoder error details are not available.
    (void)descriptor;
    return [self commandBuffer];
}
- (id)commandBufferWithUnretainedReferences { return [self commandBuffer]; }
@end

@interface RedNaviM2VCommandBuffer ()
@property (atomic, strong, readwrite) NSError *error;
@end

@implementation RedNaviM2VCommandBuffer {
    // Monotonic. Avoid locking and retaining the atomic NSError on every
    // draw/bind. Commit and the first error both close this gate.
    atomic_bool _encodingClosed;
#ifdef RN_M2V_DCN_TARGETS
    RNM2VOutputLease *_displayOutput;
    RedNaviM2VTexture *_snapshotCandidate;
    BOOL _finalPass;
#ifdef RN_M2V_DESKTOP
    RNDisplayTimes _times;
#endif
#endif
    RNM2VTicket *_ticket;
    RNM2VCallbacks *_callbacks;
    NSMutableArray<MTLCommandBufferHandler> *_scheduledHandlers, *_completedHandlers;
    NSMutableDictionary *_userDictionary;
    NSMutableSet *_held;
    NSMutableSet<RNM2VResidencySet *> *_localSets;
    __weak RNM2VEncoder *_current;
    dispatch_group_t _scheduled, _published, _completed;
    MTLCommandBufferStatus _state;
    BOOL _retired, _waitsForEvent, _hostHandoff;
    BOOL _localHandoff, _hasEvent, _encodedPass;
    RedNaviM2VTexture *_localOutput;
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) {
        atomic_init(&_encodingClosed, false);
        _frame = [RNM2VFrame new];
        _scheduledHandlers = [NSMutableArray new];
        _completedHandlers = [NSMutableArray new];
        _scheduled = dispatch_group_create();
        _published = dispatch_group_create();
        _completed = dispatch_group_create();
        _traceID = rn_next_trace_id();
    }
    return self;
}
- (uint64_t)globalTraceObjectID { return _traceID; }
- (NSMutableDictionary *)userDictionary {
    @synchronized (self) {
        if (!_userDictionary) _userDictionary = [NSMutableDictionary new];
        return _userDictionary;
    }
}
- (MTLCommandBufferErrorOption)errorOptions { return MTLCommandBufferErrorOptionNone; }
- (id)logs { return nil; }
- (void)rnDeclareSet:(RNM2VResidencySet *)set {
    for (id v in set.rnCommitted) {
        NSUInteger access=MTLResourceUsageRead | MTLResourceUsageWrite;
        if ([v isKindOfClass:RedNaviM2VTexture.class]) {
            MTLTextureUsage u=((RedNaviM2VTexture *)v).usage;
            if (u && !(u & MTLTextureUsageShaderWrite)) access=MTLResourceUsageRead;
        }
        rn_declare(self,v,access);
    }
}
- (void)useResidencySet:(id)set {
    if (_committed) return;
    if (![set isKindOfClass:RNM2VResidencySet.class] || [set device]!=_queue.device) {
        [self recordFailure:@"foreign residency set"]; return;
    }
    if (!_localSets) _localSets=[NSMutableSet set];
    [_localSets addObject:set];
    if (_current) [self rnDeclareSet:set];
}
- (void)useResidencySets:(const id [])sets count:(NSUInteger)n {
    for (NSUInteger i=0;i<n;i++) [self useResidencySet:sets[i]];
}
- (void)rnBegin:(RNM2VEncoder *)enc {
    _encodedPass = YES;
    _current=enc;
    for (RNM2VResidencySet *set in _queue.rnSets) [self rnDeclareSet:set];
    for (RNM2VResidencySet *set in _localSets) [self rnDeclareSet:set];
}
- (void)rnEnd:(RNM2VEncoder *)enc { if (_current==enc) _current=nil; }
- (void)setStatEnabled:(BOOL)enabled { (void)enabled; }
- (void)setStatLocations:(NSUInteger)locations { (void)locations; }
- (void)setStatOptions:(NSUInteger)options { (void)options; }
- (id)parallelRenderCommandEncoderWithDescriptor:(MTLRenderPassDescriptor *)descriptor { (void)descriptor; return nil; }
- (id)resourceStateCommandEncoder { return nil; }
- (id)resourceStateCommandEncoderWithDescriptor:(id)descriptor { (void)descriptor; return nil; }
- (id)accelerationStructureCommandEncoder { return nil; }
- (id)accelerationStructureCommandEncoderWithDescriptor:(id)descriptor { (void)descriptor; return nil; }
- (void)dealloc {
#ifdef RN_M2V_DCN_TARGETS
    [_displayOutput cancel];
#endif
    if (_ticket) [_queue.order resolve:_ticket work:nil];
    if (_handle) rn_m2v_command_release(_handle);
}
- (id<MTLCommandQueue>)commandQueue { return (id)_queue; }
- (id<MTLDevice>)device { return _queue.device; }
- (BOOL)retainedReferences { return YES; }
#ifdef RN_M2V_DCN_TARGETS
- (void)rnCheckTargetReader:(RedNaviM2VTexture *)texture {
    if (_snapshotCandidate && texture.iosurface &&
        IOSurfaceGetID(texture.iosurface) == IOSurfaceGetID(_snapshotCandidate.iosurface))
        _snapshotCandidate = nil;
    if (!_displayOutput || _displayOutput.demoted || !texture.iosurface ||
        IOSurfaceGetID(texture.iosurface) != IOSurfaceGetID((__bridge IOSurfaceRef)_displayOutput.surfaceObject)) return;
    if (_displayOutput.original) _displayOutput.otherReader = YES;
    else if (_finalPass) [self recordFailure:@"exclusive display output was bound for another use"];
}
// A standard Metal pass may be followed by another encoder. Make its pixels
// visible through the original texture before any subsequent GPU work. The
// slot remains leased until this command has actually retired.
- (BOOL)rnMaterializeOutput {
    // Another encoder or an event invalidates the previous final-pass proof.
    _snapshotCandidate = nil;
    RNM2VOutputLease *lease = _displayOutput;
    if (!lease.original || lease.demoted) return YES;
    if (_current || self.error || _committed) return NO;
    if (rn_m2v_blit_begin(_handle,g_err,sizeof(g_err))) {
        [self recordFailure:@(g_err)];
        return NO;
    }
    int failed = rn_m2v_blit_copy_texture(_handle,lease.texture,lease.original.handle,g_err,sizeof(g_err));
    rn_m2v_blit_end(_handle);
    if (failed) { [self recordFailure:@(g_err)]; return NO; }
    lease.demoted = YES;
    return YES;
}

// Late path for a stored compositor pass. Never redirect LOAD to an empty
// rotating slot. The original render, its dependencies and the normal
// IOSurface writeback stay intact. Only the GPU copies to the leased slot.
- (void)rnSnapshotFinalOutput {
    RedNaviM2VTexture *tex = _snapshotCandidate;
    _snapshotCandidate = nil;
    if (!tex || _displayOutput || _current || self.error || _localOutput ||
        ![_frame hasOnlyOutput:tex.iosurface]) return;
    RNM2VTargetPool *pool = objc_getAssociatedObject(_queue.device, &targetKey);
    if (!pool) return;
#ifdef RN_M2V_FX314
    if (RNM2VFXActive(_queue.device)) return;
#endif
    RN_DCN_COUNT(rnSnapshotTries);
    RNM2VOutputLease *lease = [pool acquire:tex device:[(RedNaviM2VDevice *)_queue.device rnHandle] native:YES];
    if (!lease) return;
    if (!rn_m2v_command_plan_snapshot(_handle,lease.buffer,tex.handle)) {
        lease.snapshot = YES;
        _displayOutput = lease;
        RN_DCN_COUNT(rnSnapshotCopies);
        RN_DCN_COUNT(rnJoinedCopies);
        return;
    }
    if (rn_m2v_blit_begin(_handle, g_err, sizeof(g_err))) {
        RN_DCN_COUNT(rnCopyRefusals);
        [lease cancel];
        return;
    }
    int failed = rn_m2v_blit_copy_texture_to_buffer(_handle,tex.handle,0,0,0,0,0,
        1920,1080,1,lease.buffer,0,7680,7680*1080,0,g_err,sizeof(g_err));
    rn_m2v_blit_end(_handle);
    // Even a partially encoded copy must keep the slot until retirement.
    // Never publish on failure. Uncertain retirement quarantines the pool.
    lease.demoted = failed != 0;
    lease.snapshot = YES;
    _displayOutput = lease;
    if (failed) RN_DCN_COUNT(rnCopyRefusals);
    else RN_DCN_COUNT(rnSnapshotCopies);
}
#endif
- (void)rnHold:(id)resource {
    if (!resource) return;
#ifdef RN_M2V_DCN_TARGETS
    if (_displayOutput && [resource isKindOfClass:RedNaviM2VTexture.class])
        [self rnCheckTargetReader:resource];
#endif
    @synchronized (self) {
        if (!_held) _held=[NSMutableSet set];
        [_held addObject:resource];
    }
}
- (BOOL)rnCanEncode {
    return !atomic_load_explicit(&_encodingClosed, memory_order_acquire);
}
- (void)rnRecordError:(NSError *)error {
    // Serialize first-error selection with commit. The fast path only reads
    // the gate, so publish the error before closing it.
    @synchronized (self) {
        if (self.error) return;
        self.error = error;
        atomic_store_explicit(&_encodingClosed, true, memory_order_release);
    }
}
- (void)recordFailure:(NSString *)message {
    [self rnRecordError:[NSError errorWithDomain:@"rn-m2v" code:1
        userInfo:@{NSLocalizedDescriptionKey:message ?: @"runtime failure"}]];
}
- (id)computeCommandEncoder {
    return [self computeCommandEncoderWithDispatchType:MTLDispatchTypeSerial];
}
- (id)computeCommandEncoderWithDispatchType:(MTLDispatchType)dispatchType {
#ifdef RN_M2V_DCN_TARGETS
    if (_finalPass) { [self recordFailure:@"compute after final display pass"]; return nil; }
    if (![self rnMaterializeOutput]) return nil;
#endif
    if (self.error || _committed) return nil;
    if (rn_m2v_compute_begin_ex(_handle, (uint32_t)dispatchType, g_err, sizeof(g_err))) {
        [self recordFailure:@(g_err)];
        return nil;
    }
    RedNaviM2VComputeEncoder *enc = [RedNaviM2VComputeEncoder new];
    enc.commands = self;
    enc.dispatchType = dispatchType;
    [self rnBegin:enc];
    return enc;
}
- (id)computeCommandEncoderWithDescriptor:(MTLComputePassDescriptor *)descriptor {
    MTLDispatchType mode = descriptor ? descriptor.dispatchType : MTLDispatchTypeSerial;
    return [self computeCommandEncoderWithDispatchType:mode];
}
#ifdef RN_M2V_DCN_TARGETS
- (id<MTLRenderCommandEncoder>)rnFinalEncoder:(MTLRenderPassDescriptor *)descriptor
                                    contract:(RNM2VOutputContract)contract {
    if (_committed || self.error || _current || _displayOutput) return nil;
    BOOL exclusive = contract.displayOnly && contract.noOtherReaders && contract.unmodifiedOutput;
    return [self rnRender:[descriptor copy] allowTarget:exclusive native:NO];
}
#endif
- (id)renderCommandEncoderWithDescriptor:(MTLRenderPassDescriptor *)desc {
#ifdef RN_M2V_DCN_TARGETS
    return [self rnRender:desc allowTarget:YES native:YES];
}
- (id)rnRender:(MTLRenderPassDescriptor *)desc allowTarget:(BOOL)allowTarget native:(BOOL)native {
    if (_finalPass) { [self recordFailure:@"another pass after exclusive display output"]; return nil; }
    if (![self rnMaterializeOutput]) return nil;
#endif
    if (self.error || _committed) return nil;
    if (!desc) { [self recordFailure:@"missing render pass descriptor"]; return nil; }
    rn_m2v_render_color_pass colors[8];
    memset(colors, 0, sizeof(colors));
    uint32_t colorCount = 0;
    BOOL anyAttachment = NO;
    for (NSUInteger i = 0; i < 8; i++) {
        MTLRenderPassColorAttachmentDescriptor *att = desc.colorAttachments[i];
        id raw = att.texture;
        if (!raw) continue;
        RedNaviM2VTexture *tex = (RedNaviM2VTexture *)raw;
        if (![tex isKindOfClass:RedNaviM2VTexture.class] || tex.device != _queue.device ||
            att.level > UINT32_MAX || att.slice > UINT32_MAX || att.depthPlane > UINT32_MAX) {
            [self recordFailure:@"unsupported render color attachment"]; return nil;
        }
        RedNaviM2VTexture *resTex = nil;
        if (att.resolveTexture) {
            resTex = (RedNaviM2VTexture *)att.resolveTexture;
            if (![resTex isKindOfClass:RedNaviM2VTexture.class] || resTex.device != _queue.device ||
                att.resolveLevel > UINT32_MAX || att.resolveSlice > UINT32_MAX || att.resolveDepthPlane > UINT32_MAX) {
                [self recordFailure:@"unsupported render color resolve attachment"]; return nil;
            }
        }
        rn_hold_texture(self,tex); rn_hold_texture(self,resTex);
        colors[i].texture = tex.handle;
        colors[i].level = (uint32_t)att.level;
        colors[i].slice = (uint32_t)att.slice;
        colors[i].depth_plane = (uint32_t)att.depthPlane;
        colors[i].load_action = (uint32_t)att.loadAction;
        colors[i].store_action = (uint32_t)att.storeAction;
        colors[i].clear_r = att.clearColor.red;
        colors[i].clear_g = att.clearColor.green;
        colors[i].clear_b = att.clearColor.blue;
        colors[i].clear_a = att.clearColor.alpha;
        colors[i].resolve_texture = resTex ? resTex.handle : NULL;
        colors[i].resolve_level = (uint32_t)att.resolveLevel;
        colors[i].resolve_slice = (uint32_t)att.resolveSlice;
        colors[i].resolve_depth_plane = (uint32_t)att.resolveDepthPlane;
        colorCount = (uint32_t)(i + 1);
        anyAttachment = YES;
    }
    rn_m2v_render_depth_pass depth = {0};
    BOOL hasDepth = NO;
    if (desc.depthAttachment.texture) {
        MTLRenderPassDepthAttachmentDescriptor *att = desc.depthAttachment;
        RedNaviM2VTexture *tex = (RedNaviM2VTexture *)att.texture;
        if (![tex isKindOfClass:RedNaviM2VTexture.class] || tex.device != _queue.device ||
            att.level > UINT32_MAX || att.slice > UINT32_MAX) {
            [self recordFailure:@"unsupported render depth attachment"]; return nil;
        }
        RedNaviM2VTexture *resTex = nil;
        if (att.resolveTexture) {
            resTex = (RedNaviM2VTexture *)att.resolveTexture;
            if (![resTex isKindOfClass:RedNaviM2VTexture.class] || resTex.device != _queue.device ||
                att.resolveLevel > UINT32_MAX || att.resolveSlice > UINT32_MAX || att.resolveDepthPlane > UINT32_MAX) {
                [self recordFailure:@"unsupported render depth resolve attachment"]; return nil;
            }
        }
        rn_hold_texture(self,tex); rn_hold_texture(self,resTex);
        depth.texture = tex.handle;
        depth.level = (uint32_t)att.level;
        depth.slice = (uint32_t)att.slice;
        depth.load_action = (uint32_t)att.loadAction;
        depth.store_action = (uint32_t)att.storeAction;
        depth.clear_depth = att.clearDepth;
        depth.resolve_texture = resTex ? resTex.handle : NULL;
        depth.resolve_level = (uint32_t)att.resolveLevel;
        depth.resolve_slice = (uint32_t)att.resolveSlice;
        depth.resolve_depth_plane = (uint32_t)att.resolveDepthPlane;
        depth.resolve_filter = (uint32_t)att.depthResolveFilter;
        hasDepth = YES;
        anyAttachment = YES;
    }
    rn_m2v_render_stencil_pass stencil = {0};
    BOOL hasStencil = NO;
    if (desc.stencilAttachment.texture) {
        MTLRenderPassStencilAttachmentDescriptor *att = desc.stencilAttachment;
        RedNaviM2VTexture *tex = (RedNaviM2VTexture *)att.texture;
        if (![tex isKindOfClass:RedNaviM2VTexture.class] || tex.device != _queue.device ||
            att.level > UINT32_MAX || att.slice > UINT32_MAX) {
            [self recordFailure:@"unsupported render stencil attachment"]; return nil;
        }
        RedNaviM2VTexture *resTex = nil;
        if (att.resolveTexture) {
            resTex = (RedNaviM2VTexture *)att.resolveTexture;
            if (![resTex isKindOfClass:RedNaviM2VTexture.class] || resTex.device != _queue.device ||
                att.resolveLevel > UINT32_MAX || att.resolveSlice > UINT32_MAX || att.resolveDepthPlane > UINT32_MAX) {
                [self recordFailure:@"unsupported render stencil resolve attachment"]; return nil;
            }
        }
        rn_hold_texture(self,tex); rn_hold_texture(self,resTex);
        stencil.texture = tex.handle;
        stencil.level = (uint32_t)att.level;
        stencil.slice = (uint32_t)att.slice;
        stencil.load_action = (uint32_t)att.loadAction;
        stencil.store_action = (uint32_t)att.storeAction;
        stencil.clear_stencil = att.clearStencil;
        stencil.resolve_texture = resTex ? resTex.handle : NULL;
        stencil.resolve_level = (uint32_t)att.resolveLevel;
        stencil.resolve_slice = (uint32_t)att.resolveSlice;
        stencil.resolve_depth_plane = (uint32_t)att.resolveDepthPlane;
        stencil.resolve_filter = (uint32_t)att.stencilResolveFilter;
        hasStencil = YES;
        anyAttachment = YES;
    }
    if (desc.renderTargetWidth > UINT32_MAX || desc.renderTargetHeight > UINT32_MAX ||
        desc.renderTargetArrayLength > UINT32_MAX || desc.defaultRasterSampleCount > UINT32_MAX) {
        [self recordFailure:@"render pass dimensions exceed ABI width"]; return nil;
    }
    rn_m2v_render_pass_info passInfo = {0};
    passInfo.render_target_width = (uint32_t)desc.renderTargetWidth;
    passInfo.render_target_height = (uint32_t)desc.renderTargetHeight;
    passInfo.render_target_array_length = (uint32_t)desc.renderTargetArrayLength;
    passInfo.default_raster_sample_count = (uint32_t)desc.defaultRasterSampleCount;
    if (desc.visibilityResultBuffer) {
        if (![desc.visibilityResultBuffer isKindOfClass:RedNaviM2VBuffer.class] ||
            ((RedNaviM2VBuffer *)desc.visibilityResultBuffer).device != _queue.device) {
            [self recordFailure:@"foreign visibility result buffer"]; return nil;
        }
        passInfo.visibility_result_buffer = rn_hold_buffer(self,(id)desc.visibilityResultBuffer);
    }
    if (!anyAttachment && (!passInfo.render_target_width || !passInfo.render_target_height)) {
        [self recordFailure:@"unsupported render attachments"]; return nil;
    }
    MTLSamplePosition samples[8];
    // Metal validates a nonzero count against the programmed count, even
    // when using the default positions. Query first, then fetch exactly that many.
    NSUInteger count = [desc getSamplePositions:NULL count:0];
    if (count > 8) { [self recordFailure:@"too many custom sample positions"]; return nil; }
    if (count && [desc getSamplePositions:samples count:count] != count) {
        [self recordFailure:@"sample positions changed during encoding"]; return nil;
    }
    float xy[8][2];
    for (NSUInteger i=0;i<count;i++) { xy[i][0]=samples[i].x; xy[i][1]=samples[i].y; }
#ifdef RN_M2V_DCN_TARGETS
    if (allowTarget && !_displayOutput && !_current && !_localOutput) {
        RNM2VTargetPool *pool = objc_getAssociatedObject(_queue.device,&targetKey);
#ifdef RN_M2V_FX314
        if (pool && RNM2VFXActive(_queue.device)) pool = nil;
#endif
        if (pool && native) {
            RN_DCN_COUNT(rnPasses);
            if (desc.colorAttachments[0].loadAction == MTLLoadActionLoad) RN_DCN_COUNT(rnLoads);
        }
        BOOL first = !_frame.hasSurfaceWrites && !_hasEvent && !_encodedPass &&
                     !_localSets.count && !_queue.rnSets.count;
        if (pool && first && rnEligibleTarget(desc,_queue.device,native,NO)) {
            if (native) RN_DCN_COUNT(rnDirectTries);
            RedNaviM2VTexture *texture = (id)desc.colorAttachments[0].texture;
            _displayOutput = [pool acquire:texture device:[(RedNaviM2VDevice *)_queue.device rnHandle]
                                    native:native];
            if (_displayOutput) {
                colors[0].texture = _displayOutput.texture;
                _finalPass = !native;
                if (native && colors[0].load_action == MTLLoadActionDontCare) {
                    colors[0].load_action = MTLLoadActionClear;
                    colors[0].clear_r = colors[0].clear_g = colors[0].clear_b = 0;
                    colors[0].clear_a = 1;
                }
            }
        } else if (pool && native && rnEligibleTarget(desc,_queue.device,YES,YES)) {
            _snapshotCandidate = (id)desc.colorAttachments[0].texture;
            RN_DCN_COUNT(rnCandidates);
        }
    }
#endif
    if (rn_m2v_render_begin_samples(_handle, colorCount ? colors : NULL, colorCount,
                                    hasDepth ? &depth : NULL, hasStencil ? &stencil : NULL,
                                    &passInfo, xy, (uint32_t)count, g_err, sizeof(g_err))) {
#ifdef RN_M2V_DCN_TARGETS
        if (!_displayOutput.demoted) { [_displayOutput cancel]; _displayOutput = nil; _finalPass = NO; }
#endif
        [self recordFailure:@(g_err)];
        return nil;
    }
    RedNaviM2VRenderEncoder *enc = [RedNaviM2VRenderEncoder new];
    enc.commands = self;
    [self rnBegin:enc];
    for (NSUInteger i = 0; i < colorCount; i++) {
        MTLRenderPassColorAttachmentDescriptor *att = desc.colorAttachments[i];
        RedNaviM2VTexture *tex = (RedNaviM2VTexture *)att.texture;
        RedNaviM2VTexture *res = (RedNaviM2VTexture *)att.resolveTexture;
        [enc rnSetColorSurface:tex.iosurface resolveSurface:res.iosurface atIndex:i];
        BOOL storesColor = (att.storeAction == MTLStoreActionStore ||
                            att.storeAction == MTLStoreActionStoreAndMultisampleResolve ||
                            att.storeAction == MTLStoreActionUnknown);
        BOOL storesResolve = (att.storeAction == MTLStoreActionMultisampleResolve ||
                              att.storeAction == MTLStoreActionStoreAndMultisampleResolve ||
                              att.storeAction == MTLStoreActionUnknown);
        if (tex.iosurface) [_frame writeSurface:tex.iosurface store:storesColor];
        if (res.iosurface) [_frame writeSurface:res.iosurface store:storesResolve];
    }
    return enc;
}
- (id)blitCommandEncoder {
#ifdef RN_M2V_DCN_TARGETS
    if (_finalPass) { [self recordFailure:@"blit after final display pass"]; return nil; }
    if (![self rnMaterializeOutput]) return nil;
#endif
    if (self.error || _committed) return nil;
    if (rn_m2v_blit_begin(_handle, g_err, sizeof(g_err))) { [self recordFailure:@(g_err)]; return nil; }
    RedNaviM2VBlitEncoder *enc = [RedNaviM2VBlitEncoder new];
    enc.commands = self;
    return enc;
}
- (id)blitCommandEncoderWithDescriptor:(MTLBlitPassDescriptor *)descriptor {
    (void)descriptor;
    return [self blitCommandEncoder];
}
- (CFTimeInterval)GPUStartTime { return _handle ? rn_m2v_command_gpu_start_time(_handle) : 0.0; }
- (CFTimeInterval)GPUEndTime { return _handle ? rn_m2v_command_gpu_end_time(_handle) : 0.0; }
- (CFTimeInterval)kernelStartTime { return _handle ? rn_m2v_command_kernel_start_time(_handle) : 0.0; }
- (CFTimeInterval)kernelEndTime { return _handle ? rn_m2v_command_kernel_end_time(_handle) : 0.0; }

- (void)pushDebugGroup:(NSString *)name { (void)name; }
- (void)popDebugGroup {}
- (void)rnEncodeEvent:(RNM2VEvent *)event value:(uint64_t)value signal:(BOOL)signal {
    _hasEvent = YES;
    if (_committed || self.error) return;
    if (![event isKindOfClass:RNM2VEvent.class] || event.device != _queue.device) {
        [self recordFailure:@"foreign event"]; return;
    }
#ifdef RN_M2V_DCN_TARGETS
    if (![self rnMaterializeOutput]) return;
#endif
    if (!signal) _waitsForEvent = YES;
    if (rn_m2v_command_event(_handle, event.handle, value, signal, g_err, sizeof(g_err)))
        [self recordFailure:@(g_err)];
}
- (void)encodeSignalEvent:(id<MTLEvent>)event value:(uint64_t)value {
    [self rnEncodeEvent:(id)event value:value signal:YES];
}
- (void)encodeWaitForEvent:(id<MTLEvent>)event value:(uint64_t)value {
    [self rnEncodeEvent:(id)event value:value signal:NO];
}
- (void)enqueue {
    @synchronized (self) {
        if (_committed || _ticket) return;
        _ticket = [_queue.order reserve];
        _state = MTLCommandBufferStatusEnqueued;
    }
}
- (MTLCommandBufferStatus)status {
    @synchronized (self) { return self.error ? MTLCommandBufferStatusError : _state; }
}
- (void)addScheduledHandler:(MTLCommandBufferHandler)handler {
    if (!handler) return;
    @synchronized (self) {
        if (_scheduledHandlers) [_scheduledHandlers addObject:[handler copy]];
        else if (_state >= MTLCommandBufferStatusScheduled) [_callbacks notify:^{ handler((id)self); }];
    }
}
- (void)addCompletedHandler:(MTLCommandBufferHandler)handler {
    if (!handler) return;
    @synchronized (self) {
        if (!_retired) { [_completedHandlers addObject:[handler copy]]; return; }
    }
    // Preserve immediate delivery for already-completed buffers on the
    // default lane; an explicit compositor target must still be respected.
    if ([_queue usesDefaultLane:_callbacks] || [_callbacks insideCallback]) handler((id)self);
    else [_callbacks notify:^{ handler((id)self); }];
}
- (void)rnQueueDrawable:(id<MTLDrawable>)drawable selector:(SEL)sel time:(CFTimeInterval)time {
    @synchronized (self) {
        if (_committed || self.error) return;
        if (![_frame queueDrawable:drawable selector:sel time:time]) {
            [self recordFailure:@"invalid, duplicate or unsupported drawable presentation"];
            return;
        }
    }
#ifdef RN_M2V_DESKTOP
    rn_player_present(drawable, _queue.device, sel);
#endif
}
- (void)presentDrawable:(id<MTLDrawable>)drawable {
    [self rnQueueDrawable:drawable selector:@selector(present) time:0];
}
- (void)presentDrawable:(id<MTLDrawable>)drawable atTime:(CFTimeInterval)time {
    [self rnQueueDrawable:drawable selector:@selector(presentAtTime:) time:time];
}
- (void)presentDrawable:(id<MTLDrawable>)drawable afterMinimumDuration:(CFTimeInterval)duration {
    [self rnQueueDrawable:drawable selector:@selector(presentAfterMinimumDuration:) time:duration];
}

// Keep the three upstream boundaries distinct. A failed scheduling wait still
// needs retirement before imported resources can be released.
- (BOOL)rnSubmit {
#ifdef RN_M2V_FX314
    if (!RNM2VFXSubmit(self)) return NO;
#endif
    if (!rn_m2v_command_commit_async(_handle, g_err, sizeof(g_err))) return YES;
    [self recordFailure:@(g_err)];
    return NO;
}
- (BOOL)rnAwaitSchedule {
    if (!rn_m2v_command_wait_scheduled(_handle, g_err, sizeof(g_err))) return YES;
    [self recordFailure:@(g_err)];
    return NO;
}
- (void)rnAwaitRetirement {
    if (rn_m2v_command_wait(_handle, g_err, sizeof(g_err))) [self recordFailure:@(g_err)];
}
// A request is not a grant. At commit both the Objective-C frame and the
// runtime must identify exactly the same sole output and no other writer.
- (void)rnKeepOutputOnQueue:(id<MTLTexture>)texture {
    @synchronized (self) {
        if (_committed) return;
        RedNaviM2VTexture *tex = (id)texture;
        _localOutput = [tex isKindOfClass:RedNaviM2VTexture.class] && tex.device == _queue.device &&
                       !tex.parentTexture && !tex.iosurfacePlane && tex.iosurface ? tex : nil;
    }
}
- (BOOL)rnOutputUsage:(rn_m2v_output_usage *)usage {
    return self.status == MTLCommandBufferStatusCompleted &&
           !rn_m2v_command_surface_usage(_handle, usage);
}
- (BOOL)rnAdmitLocalOutput {
#ifdef RN_M2V_FX314
    return NO;
#else
    return _localOutput && !self.error && !_current && !_hasEvent &&
           [_frame hasOnlyOutput:_localOutput.iosurface] &&
           !rn_m2v_command_keep_local(_handle, _localOutput.handle);
#endif
}
- (void)rnRetireSubmitted:(BOOL)submitted {
    if (submitted) [self rnAwaitRetirement];
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_DCN_TARGETS)
    uint64_t retired = _times.queued ? rnTime() : 0;
#endif
#ifdef RN_M2V_DCN_TARGETS
    if (_displayOutput) {
        _displayOutput.submitted = submitted && self.error != nil;
        if (self.error || _displayOutput.demoted) [_displayOutput cancel];
        else {
            RNM2VOutputLease *lease = _displayOutput;
            [_frame installOutputForSurface:(__bridge IOSurfaceRef)lease.surfaceObject mirrored:lease.snapshot
                                   publish:^BOOL(IOSurfaceRef s, uint32_t seed) {
                return [lease publish:s seed:seed];
            }];
        }
    }
#endif
    if (self.error || _localHandoff) [_frame discard];
    else {
        @try {
            // A drawable can reenter us while presenting. A successful return
            // must not clear an error recorded by that callback.
            NSError *publication = [_frame publishAfterCompletionForCommand:_handle];
            if (publication) [self rnRecordError:publication];
        }
        @catch (NSException *exception) { [self recordFailure:exception.reason ?: @"drawable presentation failed"]; }
    }
#ifdef RN_M2V_DCN_TARGETS
    if (_displayOutput) { [_displayOutput cancel]; _displayOutput = nil; }
#endif
    NSArray *handlers;
    // Publish coherent pixels before releasing the encoder's potentially
    // large resource set. Destruction can take locks or run user code.
    __attribute__((objc_precise_lifetime)) NSSet *resources;
    @synchronized (self) {
        if (!self.error) _state = MTLCommandBufferStatusCompleted;
        _retired = YES;
        resources = _held;
        _held = nil;
        handlers = _completedHandlers;
        _completedHandlers = nil;
    }
    dispatch_group_leave(_published);
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_DCN_TARGETS)
    if (retired && !self.error) rnObserveDisplay(_times,retired,rnTime());
#endif
    resources = nil;
    [_callbacks notify:^{
        for (MTLCommandBufferHandler handler in handlers) handler((id)self);
        dispatch_group_leave(self->_completed);
    }];
#ifdef RN_M2V_DESKTOP
    if (submitted && !self.error) reportPacing(_queue, _handle);
#endif
}
- (void)rnExecute {
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_DCN_TARGETS)
    if (_times.queued) _times.worker = rnTime();
#endif
    BOOL submitted = !self.error && [self rnSubmit];
    BOOL scheduled = submitted && [self rnAwaitSchedule];
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_DCN_TARGETS)
    if (_times.queued) _times.scheduled = rnTime();
#endif
    @synchronized (self) {
        if (scheduled) {
            _state = MTLCommandBufferStatusScheduled;
            NSArray *handlers = _scheduledHandlers;
            if (handlers.count) [_callbacks notify:^{
                for (MTLCommandBufferHandler handler in handlers) handler((id)self);
            }];
        }
        _scheduledHandlers = nil;
    }
    dispatch_group_leave(_scheduled);
    // Retire on a separate serial queue in exact submission order so the next
    // command buffer on this queue can submit while the GPU retires this one.
    [_queue.order retire:^{ [self rnRetireSubmitted:submitted]; }];
}
- (void)commit {
    @synchronized (self) {
        if (_committed) return;
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_DCN_TARGETS)
        if (_displayOutput || _snapshotCandidate) _times.commit = rnTime();
#endif
        // A malformed host-side buffer without a queue must still terminate.
        if (!_queue) { _queue = [RedNaviM2VQueue new]; [self recordFailure:@"missing queue"]; }
        if (!_ticket) _ticket = [_queue.order reserve];
        _callbacks = _queue.callbackLane;
        // Snapshot before retirement consumes the frame. A queue waiting for
        // an explicit event may need this very caller to signal it.
#ifdef RN_M2V_DCN_TARGETS
        if (_displayOutput && !_displayOutput.demoted && !self.error) {
            BOOL sole = !_current && !_hasEvent && !_localOutput &&
                        [_frame hasOnlyOutput:(__bridge IOSurfaceRef)_displayOutput.surfaceObject];
            if (_displayOutput.original) {
                if (!sole || _displayOutput.otherReader ||
                    rn_m2v_command_export_target(_handle,_displayOutput.buffer,_displayOutput.original.handle)) {
                    if (![self rnMaterializeOutput]) [self recordFailure:@"could not restore display attachment"];
                }
            } else if (!sole) {
                [self recordFailure:@"exclusive display pass acquired another consumer or lost its store"];
            }
        }
        if (_snapshotCandidate) [self rnSnapshotFinalOutput];
#endif
        _localHandoff = [self rnAdmitLocalOutput];
        _hostHandoff = _frame.hasSurfaceWrites && !_waitsForEvent && !_localHandoff;
        atomic_store_explicit(&_encodingClosed, true, memory_order_release);
        _committed = YES;
        _state = MTLCommandBufferStatusCommitted;
        dispatch_group_enter(_scheduled);
        dispatch_group_enter(_published);
        dispatch_group_enter(_completed);
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_DCN_TARGETS)
        if (_displayOutput && !_displayOutput.demoted) _times.queued = rnTime();
#endif
        [_queue.order resolve:_ticket work:^{ [self rnExecute]; }];
        _ticket = nil;
    }
}
- (void)rnWait:(dispatch_group_t)group {
    @synchronized (self) {
        if (!_committed) { [self recordFailure:@"wait before commit"]; return; }
    }
    dispatch_group_wait(group, DISPATCH_TIME_FOREVER);
}
- (void)waitUntilScheduled {
    [self rnWait:_scheduled];
    // A CPU consumer can start copying the shared IOSurface immediately on
    // return. There is no display fence attached to these host pages. Wait
    // for writeback and seed publication, never the client callback queue.
    // A drawable may itself query the command while it is being presented.
    if (_hostHandoff && ![_queue.order insideRetirement]) [self rnWait:_published];
}
- (void)waitUntilCompleted {
    // A completion handler may wait on its own queue; it must never wait for
    // itself, or for a callback queued behind it on the same serial lane.
    RNM2VCallbacks *lane;
    @synchronized (self) { lane = _callbacks; }
    [self rnWait:[lane insideCallback] ? _published : _completed];
}
// CoreDisplay can consume an IOSurface as soon as this SPI returns. Merely
// submitting the command is not sufficient for a GPU-to-host handoff.
- (BOOL)commitAndWaitUntilSubmitted {
    [self commit];
    [self rnWait:_localHandoff ? _scheduled : _published];
    return self.error == nil;
}
- (void)commitAndWaitUntilScheduled { [self commit]; [self waitUntilScheduled]; }
- (void)commitAndWaitUntilCompleted { [self commit]; [self waitUntilCompleted]; }
- (void)commitAndHold { [self commit]; }
@end
