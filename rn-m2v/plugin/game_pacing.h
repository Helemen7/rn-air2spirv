// SPDX-License-Identifier: BSD-3-Clause
#pragma once
#import <Foundation/Foundation.h>
#import <QuartzCore/CAMetalLayer.h>
#import <objc/runtime.h>
#import <os/log.h>
#import "game_client.h"
#include <math.h>
#include <time.h>

// Only the desktop entry point can grant these options, after native player
// admission. Do not change scheduling, IOSurface publication or GPU fences.
typedef struct {
    uint64_t start;
    double last;
    unsigned callbacks, shown, late;
} RNPlayerInterval;

static inline void rn_player_sample(RNPlayerInterval *s, double shown) {
    ++s->callbacks;
    if (!isfinite(shown) || shown <= s->last) return;
    if (s->last > 0 && shown - s->last >= 0.025) ++s->late;
    ++s->shown;
    s->last = shown;
}

// One state per CAMetalLayer. Only the main queue mutates the layer. The
// first timed request disarms the override for the lifetime of this layer.
__attribute__((visibility("hidden")))
@interface RNM2VPlayerPacing : NSObject
- (void)prepare:(CAMetalLayer *)layer timed:(BOOL)timed;
- (void)sample:(double)time;
@end

@implementation RNM2VPlayerPacing {
    BOOL _configured, _changed, _timed;
    RNPlayerInterval _stats;
}
- (void)prepare:(CAMetalLayer *)layer timed:(BOOL)timed {
    @synchronized (self) {
        if (_timed || (_configured && !timed)) return;
        _timed = timed;
        _configured = YES;
    }
    void (^configure)(void) = ^{
        @synchronized (self) {
            if (self->_timed) {
                if (self->_changed && !layer.displaySyncEnabled) layer.displaySyncEnabled = YES;
                self->_changed = NO;
                return;
            }
            if (!layer.presentsWithTransaction && layer.displaySyncEnabled) {
                layer.displaySyncEnabled = NO;
                self->_changed = YES;
                os_log(OS_LOG_DEFAULT, "rn-m2v player immediate presentation active, buffers=%lu",
                       (unsigned long)layer.maximumDrawableCount);
            }
        }
    };
    if ([NSThread isMainThread]) configure();
    else dispatch_async(dispatch_get_main_queue(), configure);
}
- (void)sample:(double)time {
    @synchronized (self) {
        uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        if (!_stats.start) _stats.start = now;
        rn_player_sample(&_stats, time);
        if (now - _stats.start < 6000000000ull) return;
        os_log(OS_LOG_DEFAULT, "rn-m2v player span_ms=%llu callbacks=%u advancing=%u ge25ms=%u",
               (unsigned long long)((now - _stats.start) / 1000000), _stats.callbacks, _stats.shown, _stats.late);
        _stats = (RNPlayerInterval){ .start=now, .last=_stats.last };
    }
}
@end

static inline void rn_player_present(id<MTLDrawable> drawable, id device, SEL selector) {
    unsigned options = rn_player_options();
    if (!options || ![drawable respondsToSelector:@selector(layer)]) return;
    CAMetalLayer *layer = [(id<CAMetalDrawable>)drawable layer];
    if (![layer isKindOfClass:NSClassFromString(@"CAMetalLayer")] || layer.device != device) return;
    static char key;
    RNM2VPlayerPacing *state = objc_getAssociatedObject(layer, &key);
    if (!state) {
        @synchronized (layer) {
            state = objc_getAssociatedObject(layer, &key);
            if (!state) {
                state = [RNM2VPlayerPacing new];
                objc_setAssociatedObject(layer, &key, state, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            }
        }
    }
    if (options & RNPlayerImmediate) [state prepare:layer timed:selector != @selector(present)];
    if ((options & RNPlayerMeasure) && [drawable respondsToSelector:@selector(addPresentedHandler:)]) {
        [drawable addPresentedHandler:^(id<MTLDrawable> shown) {
            [state sample:shown.presentedTime];
        }];
    }
}
