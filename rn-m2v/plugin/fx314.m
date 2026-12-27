// SPDX-License-Identifier: BSD-3-Clause
// Optional adapter for standard MetalFX commands. No direct display targets.
#import "objects.h"
#import "fx314.h"
#import "RNFXVulkan.h"
#import <objc/runtime.h>
#include <mach-o/dyld.h>
#include <sys/stat.h>
#include <unistd.h>

// Called at class registration and again at service admission. The executable
// must be the actual app, not a child inheriting the environment.
BOOL RNM2VFXClient(void) {
    if (!RNFXRequestedRoutes()) return NO;
    struct stat st;
    if (!lstat("/Users/Shared/rednavi-off", &st) || errno != ENOENT) return NO;
    char path[PATH_MAX], absolute[PATH_MAX];
    uint32_t capacity = sizeof(path);
    if (_NSGetExecutablePath(path, &capacity) || !realpath(path, absolute) ||
        !strncmp(absolute, "/System/", 8) || !strstr(absolute, ".app/Contents/MacOS/")) return NO;
    @autoreleasepool {
        NSString *name = @(absolute).lastPathComponent;
        if ([name isEqualToString:@"WindowServer"] || [name isEqualToString:@"loginwindow"]) return NO;
        for (NSString *file in @[@"rednavi-deny", @"rednavi-on"]) {
            NSString *key = [file isEqualToString:@"rednavi-on"] ? [@"!" stringByAppendingString:name] : name;
            NSString *list = [@"/Users/Shared" stringByAppendingPathComponent:file];
            if (lstat(list.fileSystemRepresentation, &st)) {
                if (errno == ENOENT) continue;
                return NO;
            }
            NSString *contents = [NSString stringWithContentsOfFile:list encoding:NSUTF8StringEncoding error:NULL];
            if (!contents) return NO;
            for (NSString *line in [contents componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet]) {
                NSString *entry = [[line componentsSeparatedByString:@"#"].firstObject
                    stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
                if ([entry isEqualToString:key]) return NO;
            }
        }
    }
    return YES;
}

// Reserve room for two splits per live game buffer on the same runtime
// queue. Otherwise even the first effect could wait on the uncommitted
// prefix forever when maxCommandBufferCount is one. Return the public slot
// at retirement, including on failure, or when an uncommitted buffer drops.
enum { maxEffects = 2 };
BOOL RNM2VFXActive(id device) { return RNFXHasVulkan(device); }
@interface RNM2VFXSlot : NSObject
@property(nonatomic, strong) dispatch_semaphore_t slots;
@end
@implementation RNM2VFXSlot
- (void)dealloc { if (_slots) dispatch_semaphore_signal(_slots); }
@end

@interface RNM2VFXQueue : RedNaviM2VQueue
@property(nonatomic, strong) dispatch_semaphore_t slots;
@end
@interface RedNaviM2VQueue (FX)
- (id)commandBuffer;
@end
@implementation RNM2VFXQueue
- (id)commandBuffer {
    dispatch_semaphore_wait(_slots, DISPATCH_TIME_FOREVER);
    RNM2VFXSlot *slot = [RNM2VFXSlot new];
    slot.slots = _slots;
    RedNaviM2VCommandBuffer *cb = [super commandBuffer];
    [cb rnHold:slot];
    return cb;
}
@end

id RNM2VFXNewQueue(id device, NSUInteger count) {
    if (!count || count > UINT32_MAX / (maxEffects + 1)) return nil;
    rn_m2v_queue *handle = NULL;
    char error[512] = {0};
    if (rn_m2v_queue_with_limit([device rnHandle], (uint32_t)count * (maxEffects + 1),
                                &handle, error, sizeof(error))) return nil;
    RNM2VFXQueue *q = [RNM2VFXQueue new];
    q.handle = handle;
    q.device = device;
    q.maxCommandBufferCount = count;
    q.slots = dispatch_semaphore_create((long)count);
    return q;
}

// Split only the underlying runtime handle. The public command buffer keeps
// its existing ticket, completion lane, drawable list and one final publish.
@interface RNM2VFXSegment : NSObject {
@public
    rn_m2v_command *prefix;
    RNFXTransfer transfers[5];
    id<MTLBuffer> buffers[5];
    NSUInteger count;
    BOOL (^work)(void);
}
- (BOOL)run:(RedNaviM2VCommandBuffer *)commands;
@end
@implementation RNM2VFXSegment
- (void)dealloc { if (prefix) rn_m2v_command_release(prefix); }
- (BOOL)run:(RedNaviM2VCommandBuffer *)commands {
    char error[512] = {0};
    if (rn_m2v_command_commit(prefix, error, sizeof(error))) {
        [commands recordFailure:@(error)];
        return NO;
    }
    for (NSUInteger i=1; i<count; ++i)
        memcpy(transfers[i].bytes, buffers[i].contents, transfers[i].length);
    if (!work()) {
        [commands recordFailure:@"FSR 3.1.4 Vulkan submission failed"];
        return NO;
    }
    memcpy(buffers[0].contents, transfers[0].bytes, transfers[0].length);
    return YES;
}
@end

static char segmentsKey;
static BOOL encode(RedNaviM2VCommandBuffer *cb, const RNFXTransfer *t, NSUInteger count, BOOL (^work)(void)) {
    if (![cb isKindOfClass:RedNaviM2VCommandBuffer.class] || cb.committed || cb.error || !cb.handle ||
        cb.frame.hasSurfaceWrites || !work || count < 4 || count > 5) return NO;
    NSMutableArray *segments = objc_getAssociatedObject(cb, &segmentsKey);
    if (![cb.queue isKindOfClass:RNM2VFXQueue.class] || segments.count >= maxEffects) return NO;
    RNM2VFXSegment *segment = [RNM2VFXSegment new];
    segment->count = count;
    segment->work = [work copy];
    id<MTLDevice> device = cb.queue.device;
    for (NSUInteger i=0; i<count; ++i) {
        RedNaviM2VTexture *texture = (id)t[i].texture;
        if (![texture isKindOfClass:RedNaviM2VTexture.class] || texture.device != device ||
            !texture.handle || texture.parentTexture || texture.iosurface || texture.heap || texture.buffer ||
            texture.isFramebufferOnly || !t[i].bytes || !t[i].stride || t[i].length != t[i].stride * texture.height) return NO;
        id<MTLBuffer> buffer = [device newBufferWithLength:t[i].length options:MTLResourceStorageModeShared];
        if (!buffer.contents) return NO;
        [cb rnHold:buffer];
        segment->buffers[i] = buffer;
        segment->transfers[i] = t[i];
    }
    id<MTLCommandBuffer> commands = (id)cb;
    id<MTLBlitCommandEncoder> inputs = [commands blitCommandEncoder];
    if (!inputs) return NO;
    for (NSUInteger i=1; i<count; ++i) {
        [inputs copyFromTexture:t[i].texture sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0)
                    sourceSize:MTLSizeMake(t[i].texture.width, t[i].texture.height, 1)
                      toBuffer:segment->buffers[i] destinationOffset:0
        destinationBytesPerRow:t[i].stride destinationBytesPerImage:t[i].length];
    }
    [inputs endEncoding];
    if (cb.error) return NO;
    char error[512] = {0};
    rn_m2v_command *suffix = NULL;
    if (rn_m2v_command_new(cb.queue.handle, &suffix, error, sizeof(error))) {
        [cb recordFailure:@(error)];
        return NO;
    }
    if (!segments) {
        segments = [NSMutableArray new];
        objc_setAssociatedObject(cb, &segmentsKey, segments, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    segment->prefix = cb.handle;
    cb.handle = suffix;
    [segments addObject:segment];
    id<MTLBlitCommandEncoder> output = [commands blitCommandEncoder];
    if (!output) return NO;
    [output copyFromBuffer:segment->buffers[0] sourceOffset:0 sourceBytesPerRow:t[0].stride
       sourceBytesPerImage:t[0].length sourceSize:MTLSizeMake(t[0].texture.width, t[0].texture.height, 1)
                 toTexture:t[0].texture destinationSlice:0 destinationLevel:0 destinationOrigin:MTLOriginMake(0,0,0)];
    [output endEncoding];
    return !cb.error;
}

BOOL RNM2VFXSubmit(id commands) {
    NSArray *segments = objc_getAssociatedObject(commands, &segmentsKey);
    if (!segments) return YES;
    for (RNM2VFXSegment *segment in segments) if (![segment run:commands]) return NO;
    objc_setAssociatedObject(commands, &segmentsKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    return YES;
}

BOOL RNM2VFXAttach(id device, id owner) {
    RNFXVKDevice api = {0};
    if (!rn_m2v_fx_device([owner rnHandle], &api)) return NO;
    // Hold the separate owner, not the public device, until the last Vulkan
    // object is destroyed (associated objects can be released in any order).
    BOOL attached = RNFXAttachVulkan(device, &api,
        ^BOOL(id commands, const RNFXTransfer *t, NSUInteger n, BOOL (^work)(void)) {
            if (![owner rnHandle] || !encode(commands, t, n, work)) {
                if ([commands isKindOfClass:RedNaviM2VCommandBuffer.class])
                    [commands recordFailure:@"Unsupported FSR 3.1.4 command or transfer"];
                return NO;
            }
            return YES;
        });
    if (!attached) return NO;
    RNFXRoutes routes = RNFXRequestedRoutes() & (RNFXStandard | RNFXInterpolation);
    return RNFXInstallRoutes(object_getClass(device), routes, ^BOOL(id<MTLDevice> candidate) {
        return RNFXHasVulkan(candidate);
    });
}
