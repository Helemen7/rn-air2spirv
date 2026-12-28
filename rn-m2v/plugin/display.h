#pragma once
#import "rn_m2v.h"
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <IOSurface/IOSurface.h>

// A surface is a shared resource, not a license to choose a scanout slot.
// Accel2 consumes the selected surface and its unlock seed via the display pipe.
@interface RNM2VFrame : NSObject
@property(nonatomic, readonly) BOOL hasSurfaceWrites;
- (void)writeSurface:(IOSurfaceRef)surface store:(BOOL)store;
- (BOOL)queueDrawable:(id<MTLDrawable>)drawable selector:(SEL)selector time:(CFTimeInterval)time;
- (NSError *)publishAfterCompletion;
- (NSError *)publishAfterCompletionForCommand:(const rn_m2v_command *)command;
- (BOOL)hasOnlyOutput:(IOSurfaceRef)surface;
- (void)installOutputForSurface:(IOSurfaceRef)surface mirrored:(BOOL)mirrored publish:(BOOL (^)(IOSurfaceRef, uint32_t))publish;
- (void)discard;
@end

// A command snapshots one delivery lane at commit. Changing the queue later
// cannot redirect callbacks or invalidate the command's reentrant wait check.
@interface RNM2VCallbacks : NSObject
@property(nonatomic, readonly) dispatch_queue_t target;
- (instancetype)initWithTarget:(dispatch_queue_t)target;
- (void)notify:(dispatch_block_t)callback;
- (BOOL)insideCallback;
@end

// A reservation is not a GPU submission. Commit can arrive out of enqueue order.
@class RNM2VTicket;
@interface RNM2VOrder : NSObject
- (RNM2VTicket *)reserve;
@property (atomic, strong) dispatch_queue_t submissionQueue;
- (void)resolve:(RNM2VTicket *)ticket work:(dispatch_block_t)work;
- (void)retire:(dispatch_block_t)work;
- (BOOL)insideRetirement;
@end
