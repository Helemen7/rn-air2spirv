#import "display.h"
#include <math.h>

static NSError *publicationError(NSString *message, NSInteger code) {
    return [NSError errorWithDomain:@"rn-m2v.display" code:code
                           userInfo:@{NSLocalizedDescriptionKey:message}];
}

@implementation RNM2VFrame {
    // Keep a sole output strongly held inline. Only multiple distinct
    // IOSurface IDs need the dictionary.
    id _singleWrite;
    IOSurfaceID _singleID;
    NSMutableDictionary<NSNumber *, id> *_writes;
    NSMutableArray<dispatch_block_t> *_presentations;
    NSHashTable *_drawables;
    BOOL _consumed;
    id _output;
    BOOL _mirrored;
    BOOL (^_publishOutput)(IOSurfaceRef, uint32_t);
}

- (BOOL)hasSurfaceWrites { return _singleWrite || _writes; }

- (void)writeSurface:(IOSurfaceRef)surface store:(BOOL)store {
    if (!surface || _consumed) return;
    // Hold the underlying IOSurface, not the encoder, descriptor or a borrowed
    // texture pointer. Different texture views may refer to the same surface.
    IOSurfaceID key = IOSurfaceGetID(surface);
    if (!_writes) {
        if (!_singleWrite || key == _singleID) {
            _singleID = key;
            _singleWrite = store ? (__bridge id)surface : nil;
            return;
        }
        if (!store) return;
        _writes = [NSMutableDictionary new];
        _writes[@(_singleID)] = _singleWrite;
        _singleWrite = nil;
    }
    if (store) {
        _writes[@(key)] = (__bridge id)surface;
    } else {
        [_writes removeObjectForKey:@(key)];
        if (_writes.count == 1) {
            NSNumber *last = _writes.keyEnumerator.nextObject;
            _singleID = last.unsignedIntValue;
            _singleWrite = _writes[last];
            _writes = nil;
        }
    }
}

- (BOOL)queueDrawable:(id<MTLDrawable>)drawable selector:(SEL)selector time:(CFTimeInterval)time {
    if (_consumed || !drawable || !isfinite(time) || time < 0 ||
        ![drawable respondsToSelector:selector] || [_drawables containsObject:drawable]) return NO;
    dispatch_block_t present;
    if (selector == @selector(present)) present = ^{ [drawable present]; };
    else if (selector == @selector(presentAtTime:)) present = ^{ [drawable presentAtTime:time]; };
    else if (selector == @selector(presentAfterMinimumDuration:)) present = ^{ [drawable presentAfterMinimumDuration:time]; };
    else return NO;
    if (!_presentations) {
        _presentations = [NSMutableArray new];
        _drawables = [NSHashTable hashTableWithOptions:NSPointerFunctionsObjectPointerPersonality];
    }
    [_drawables addObject:drawable];
    [_presentations addObject:present];
    return YES;
}

- (BOOL)hasOnlyOutput:(IOSurfaceRef)surface {
    return !_consumed && surface && !_presentations.count && !_output && _singleWrite == (__bridge id)surface;
}

- (void)installOutputForSurface:(IOSurfaceRef)surface mirrored:(BOOL)mirrored publish:(BOOL (^)(IOSurfaceRef, uint32_t))publish {
    _output = (__bridge id)surface;
    _mirrored = mirrored;
    _publishOutput = [publish copy];
}

- (void)discard {
    _output = nil;
    _mirrored = NO;
    _publishOutput = nil;
    _consumed = YES;
    _singleWrite = nil;
    _writes = nil;
    _presentations = nil;
    _drawables = nil;
}

- (NSError *)publishAfterCompletion {
    return [self publishAfterCompletionForCommand:NULL];
}

- (NSError *)publishAfterCompletionForCommand:(const rn_m2v_command *)command {
    if (_consumed) return publicationError(@"frame already retired", 1);
    id output = _output;
    BOOL mirrored = _mirrored;
    BOOL (^publish)(IOSurfaceRef, uint32_t) = _publishOutput;
    __attribute__((objc_precise_lifetime)) id single = _singleWrite;
    NSDictionary *writes = _writes;
    NSArray *presentations = _presentations;
    [self discard];
    if (output && (!publish || single != output || presentations.count))
        return publicationError(@"exclusive output has another consumer or lost its store", 2);
    // The upstream runtime has already copied a non-linear image back into
    // the imported pages. Publish a write unlock *after* the fence, never at
    // import, encode, or wait. No user-space DCN mapping or plane selection.
    NSEnumerator *more = writes.objectEnumerator;
    for (id object = single ?: more.nextObject; object; object = more.nextObject) {
        IOSurfaceRef surface = (__bridge IOSurfaceRef)object;
        // A write lock already returns the incremented seed on Tahoe.
        const uint32_t before = IOSurfaceGetSeed(surface);
        uint32_t after = 0;
        IOReturn rc = IOSurfaceLock(surface, 0, NULL);
        if (rc != kIOReturnSuccess) return publicationError(@"IOSurface publication lock failed", rc);
        rc = IOSurfaceUnlock(surface, 0, &after);
        if (rc != kIOReturnSuccess) return publicationError(@"IOSurface publication unlock failed", rc);
        if (output) {
            if (!publish(surface, after)) return publicationError(@"display handoff and full recovery failed", 3);
            // Snapshots also completed the normal host export. Advance its
            // seed exactly once so the following LOAD sees this generation.
            if (!mirrored) continue;
        }
        if (command) rn_m2v_command_surface_published(command, IOSurfaceGetID(surface), before, after);
    }
    for (dispatch_block_t present in presentations) present();
    return nil;
}
@end

@interface RNM2VTicket : NSObject
@property(nonatomic, copy) dispatch_block_t work;
@end
@implementation RNM2VTicket
@end

@implementation RNM2VCallbacks {
    dispatch_queue_t _delivery;
    char _key;
}
- (instancetype)initWithTarget:(dispatch_queue_t)target {
    if ((self = [super init])) {
        // Never retarget a running queue. A serial child also preserves handler
        // order when the compositor supplies a concurrent target.
        _delivery = dispatch_queue_create_with_target("org.rednavi.m2v.callbacks",
                                                       DISPATCH_QUEUE_SERIAL, target);
        _target = target ?: _delivery;
        // Use a distinct key per lane: multiple Metal queues may share a target.
        // The target itself may synchronously wait for our frame publication.
        dispatch_queue_set_specific(_target, &_key, &_key, NULL);
        if (_target != _delivery) dispatch_queue_set_specific(_delivery, &_key, &_key, NULL);
    }
    return self;
}
- (void)dealloc {
    if (_target) dispatch_queue_set_specific(_target, &_key, NULL, NULL);
}
- (void)notify:(dispatch_block_t)callback {
    dispatch_async(_delivery, ^{ @autoreleasepool { callback(); } });
}
- (BOOL)insideCallback {
    return dispatch_get_specific(&_key) == &_key ||
           (_target == dispatch_get_main_queue() && [NSThread isMainThread]);
}
@end

@implementation RNM2VOrder {
    NSMutableArray<RNM2VTicket *> *_tickets;
    dispatch_queue_t _worker;
    dispatch_queue_t _retireWorker;
}
- (instancetype)init {
    if ((self = [super init])) {
        _tickets = [NSMutableArray new];
        _worker = dispatch_queue_create("org.rednavi.m2v.ordered-frames", DISPATCH_QUEUE_SERIAL);
        _retireWorker = dispatch_queue_create("org.rednavi.m2v.retire-frames", DISPATCH_QUEUE_SERIAL);
        dispatch_queue_set_specific(_retireWorker, (__bridge void *)self, (__bridge void *)self, NULL);
    }
    return self;
}
- (RNM2VTicket *)reserve {
    RNM2VTicket *ticket = [RNM2VTicket new];
    @synchronized (self) { [_tickets addObject:ticket]; }
    return ticket;
}
- (void)resolve:(RNM2VTicket *)ticket work:(dispatch_block_t)work {
    @synchronized (self) {
        if (!ticket || ticket.work || ![_tickets containsObject:ticket]) return;
        ticket.work = work ?: ^{}; // cancelled before commit: unblock later buffers
        while (_tickets.firstObject.work) {
            dispatch_block_t next = _tickets.firstObject.work;
            [_tickets removeObjectAtIndex:0];
            // Submission is a scheduling hint. Inherit explicit QoS but do not
            // block GPU progress behind a caller waiting on its own serial queue.
            dispatch_queue_t hint = self.submissionQueue;
            int relative = 0;
            qos_class_t qos = hint ? dispatch_queue_get_qos_class(hint, &relative) : QOS_CLASS_UNSPECIFIED;
            dispatch_block_t run = ^{ @autoreleasepool { next(); } };
            if (qos != QOS_CLASS_UNSPECIFIED)
                run = dispatch_block_create_with_qos_class(0, qos, relative, run);
            dispatch_async(_worker, run);
        }
    }
}
- (BOOL)insideRetirement {
    return dispatch_get_specific((__bridge void *)self) == (__bridge void *)self;
}
- (void)retire:(dispatch_block_t)work {
    if (!work) return;
    dispatch_async(_retireWorker, ^{ @autoreleasepool { work(); } });
}
@end
