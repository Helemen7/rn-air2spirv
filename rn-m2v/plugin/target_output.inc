// Included by commands.m. The desktop calls the narrow typed transport,
// never opens a service, chooses a physical address or maps a scanout slot.
#import "target_output.h"
#import "rn_target_transport.h"
#import <objc/runtime.h>
#include <stdatomic.h>

static char targetKey;

// Counts only. Never record IOSurface identities, image data or addresses.
static _Atomic unsigned long long rnPasses, rnLoads, rnCandidates, rnSnapshotTries,
    rnSnapshotCopies, rnJoinedCopies, rnCopyRefusals, rnSnapshotReady, rnPoolDenied, rnDirectTries;
#define RN_DCN_COUNT(counter) ((void)atomic_fetch_add_explicit(&(counter),1,memory_order_relaxed))

// A snapshot never substitutes an attachment. It reads the final stored
// image, including all pixels retained by LOAD, after the pass has ended.
static BOOL rnEligibleTarget(MTLRenderPassDescriptor *desc, id device, BOOL native, BOOL snapshot) {
    if (!desc || desc.depthAttachment.texture || desc.stencilAttachment.texture ||
        desc.visibilityResultBuffer || (desc.renderTargetWidth && (!native || desc.renderTargetWidth != 1920)) ||
        (desc.renderTargetHeight && (!native || desc.renderTargetHeight != 1080)) ||
        desc.renderTargetArrayLength > 1 || desc.rasterizationRateMap ||
        [desc getSamplePositions:NULL count:0]) return NO;
    for (unsigned i = 1; i < 8; ++i)
        if (desc.colorAttachments[i].texture || desc.colorAttachments[i].resolveTexture) return NO;
    MTLRenderPassColorAttachmentDescriptor *att = desc.colorAttachments[0];
    RedNaviM2VTexture *tex = (id)att.texture;
    if (![tex isKindOfClass:RedNaviM2VTexture.class] || tex.device != device ||
        !tex.handle || tex.parentTexture || tex.buffer || tex.heap || tex.iosurfacePlane ||
        att.resolveTexture || att.level || att.slice || att.depthPlane ||
        (att.loadAction != MTLLoadActionClear && !(native && att.loadAction == MTLLoadActionDontCare) &&
         !(snapshot && att.loadAction == MTLLoadActionLoad)) || att.storeAction != MTLStoreActionStore ||
        att.storeActionOptions || tex.pixelFormat != MTLPixelFormatBGRA8Unorm ||
        tex.textureType != MTLTextureType2D || tex.sampleCount != 1 || tex.depth != 1 ||
        tex.mipmapLevelCount != 1 || tex.arrayLength != 1 || tex.width != 1920 || tex.height != 1080 ||
        (!(tex.usage & MTLTextureUsageRenderTarget) && (!native || tex.usage)) || (tex.usage & MTLTextureUsageShaderWrite))
        return NO;
    MTLTextureSwizzleChannels sw = tex.swizzle, identity = MTLTextureSwizzleChannelsDefault;
    IOSurfaceRef s = tex.iosurface;
    return !memcmp(&sw, &identity, sizeof(sw)) && s && IOSurfaceGetID(s) &&
        !IOSurfaceGetPlaneCount(s) && IOSurfaceGetPixelFormat(s) == 0x42475241 &&
        IOSurfaceGetWidth(s) == 1920 && IOSurfaceGetHeight(s) == 1080 &&
        IOSurfaceGetBytesPerElement(s) == 4 && IOSurfaceGetBytesPerRow(s) == 7680 &&
        IOSurfaceGetAllocSize(s) >= 7680 * 1080;
}

@class RNM2VTargetPool;
@interface RNM2VOutputLease : NSObject
@property(nonatomic,strong) RNM2VTargetPool *pool;
@property(nonatomic,strong) id surfaceObject;
@property(nonatomic) struct rn_target_ticket ticket;
@property(nonatomic) rn_m2v_texture *texture;
@property(nonatomic) BOOL submitted;
// Only standard Metal passes keep a host image and may grow a later pass.
@property(nonatomic,strong) RedNaviM2VTexture *original;
@property(nonatomic) rn_m2v_buffer *buffer;
@property(nonatomic) BOOL demoted, otherReader, snapshot;
- (BOOL)publish:(IOSurfaceRef)surface seed:(uint32_t)seed;
- (void)cancel;
@end

@interface RNM2VTargetPool : NSObject {
    struct rn_target_link *_link;
    rn_m2v_texture *_textures[RN_TARGET_MAX_SLOTS];
    rn_m2v_buffer *_buffers[RN_TARGET_MAX_SLOTS];
    uint64_t _va[RN_TARGET_MAX_SLOTS];
    unsigned _count;
    rn_m2v_buffer *_staging;
    rn_m2v_queue *_repair;
    BOOL _quarantined;
}
- (RNM2VOutputLease *)acquire:(RedNaviM2VTexture *)texture device:(rn_m2v_device *)device native:(BOOL)native;
- (void)cancel:(struct rn_target_ticket)ticket uncertain:(BOOL)uncertain;
- (BOOL)finish:(struct rn_target_ticket)ticket surface:(IOSurfaceRef)surface seed:(uint32_t)seed native:(BOOL)native snapshot:(BOOL)snapshot;
@end

void RNM2VEnableTargets(id device) {
    objc_setAssociatedObject(device, &targetKey, [RNM2VTargetPool new], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
}

@implementation RNM2VTargetPool
- (void)dealloc {
    // IOServiceClose restores the display before releasing the BO pins.
    rn_target_close(_link);
    for (unsigned i=0;i<RN_TARGET_MAX_SLOTS;i++) {
        rn_m2v_texture_release(_textures[i]);
        rn_m2v_buffer_release(_buffers[i]);
    }
    rn_m2v_buffer_release(_staging);
    rn_m2v_queue_release(_repair);
}
- (BOOL)prepare:(rn_m2v_device *)device native:(BOOL)native {
    if (!device || _quarantined) return NO;
    char error[256] = {};
    if (!_link) {
        _link = rn_target_open();
        if (!_link) return NO;
        _quarantined = YES;
        _count = native ? rn_target_native_count(_link) : 3;
        if (_count != 3 && _count != RN_TARGET_MAX_SLOTS) return NO;
        for (unsigned i=0;i<_count;i++) {
            if (!rn_m2v_target_new(device,1920,1080,7680,&_buffers[i],&_textures[i],error,sizeof(error)))
                _va[i] = rn_m2v_buffer_gpu_address(_buffers[i]);
            if (_va[i]) continue;
            if (i < 3) return NO;
            // Extra slots are optional. Never renegotiate after first use.
            for (unsigned j=3;j<=i;j++) {
                rn_m2v_texture_release(_textures[j]); _textures[j] = NULL;
                rn_m2v_buffer_release(_buffers[j]); _buffers[j] = NULL;
                _va[j] = 0;
            }
            _count = 3;
            break;
        }
    }
    if (!native && _count != 3) return NO;
    // Only exclusive, hostless passes need a separate recovery queue.
    if (!native && !_repair) {
        _quarantined = YES;
        if (rn_m2v_queue_new(device,&_repair,error,sizeof(error)) ||
            rn_m2v_buffer_new(device,7680*1080,&_staging,error,sizeof(error)) ||
            !rn_m2v_buffer_contents(_staging)) return NO;
    }
    _quarantined = NO;
    return YES;
}
- (RNM2VOutputLease *)acquire:(RedNaviM2VTexture *)texture device:(rn_m2v_device *)device native:(BOOL)native {
    @synchronized (self) {
        if (![self prepare:device native:native]) { RN_DCN_COUNT(rnPoolDenied); return nil; }
        IOSurfaceRef surface = texture.iosurface;
        RNM2VOutputLease *output = [RNM2VOutputLease new];
        output.surfaceObject = (__bridge id)surface;
        struct rn_target_ticket ticket = {};
        int granted = _count > 3 ? rn_target_begin_wide(_link,IOSurfaceGetID(surface),_va,&ticket)
                    : native ? rn_target_begin_native(_link,IOSurfaceGetID(surface),_va,&ticket)
                             : rn_target_begin(_link,IOSurfaceGetID(surface),_va,&ticket);
        if (!granted || ticket.slot >= _count) return nil;
        if (native) {
            output.original = texture;
            output.buffer = _buffers[ticket.slot];
        }
        output.pool = self;
        output.ticket = ticket;
        output.texture = _textures[ticket.slot];
        return output;
    }
}
- (void)cancel:(struct rn_target_ticket)ticket uncertain:(BOOL)uncertain {
    @synchronized (self) {
        // An unconfirmed GPU writer must never relinquish its backing.
        if (uncertain || !rn_target_finish(_link,ticket,0,0)) _quarantined = YES;
    }
}
- (BOOL)finish:(struct rn_target_ticket)ticket surface:(IOSurfaceRef)s seed:(uint32_t)seed native:(BOOL)native snapshot:(BOOL)snapshot {
    @synchronized (self) {
        if (!_quarantined && rn_target_finish(_link,ticket,seed,1)) {
            if (snapshot) RN_DCN_COUNT(rnSnapshotReady);
            return YES;
        }
        if (native) {
            // The GPU has already refreshed the complete host image.
            // An unacknowledged release cannot make the pool reusable.
            [self cancel:ticket uncertain:NO];
            return YES;
        }
        // Mode, owner or generation changed at retirement. No new acquisition
        // can reuse this buffer while a complete host image is reconstructed.
        char error[256] = {};
        rn_m2v_command *copy = NULL;
        BOOL ok = !rn_m2v_command_new(_repair,&copy,error,sizeof(error)) &&
                  !rn_m2v_blit_begin(copy,error,sizeof(error));
        if (ok) {
            ok = !rn_m2v_blit_copy_buffer_to_buffer(copy,_buffers[ticket.slot],0,_staging,0,
                                                     7680*1080,error,sizeof(error));
            rn_m2v_blit_end(copy);
            if (ok) ok = !rn_m2v_command_commit(copy,error,sizeof(error));
        }
        if (copy) rn_m2v_command_release(copy);
        if (ok && !IOSurfaceLock(s,0,NULL)) {
            void *dst = IOSurfaceGetBaseAddress(s);
            if (dst) memcpy(dst,rn_m2v_buffer_contents(_staging),7680*1080);
            ok = !IOSurfaceUnlock(s,0,NULL) && dst;
        } else ok = NO;
        // On a failed repair the unlock still describes hostless bytes.
        // Preserve that guard even if the first READY never reached P4.
        rn_target_finish(_link,ticket,ok ? 0 : seed,0);
        // A failed transport is never retried using an unconfirmed slot.
        _quarantined = YES;
        return ok;
    }
}
@end

@implementation RNM2VOutputLease
- (BOOL)publish:(IOSurfaceRef)surface seed:(uint32_t)seed {
    if (!_ticket.token || surface != (__bridge IOSurfaceRef)_surfaceObject) return NO;
    BOOL ok = [_pool finish:_ticket surface:surface seed:seed native:(_original != nil) snapshot:_snapshot];
    _ticket.token = 0;
    return ok;
}
- (void)cancel {
    if (_ticket.token) [_pool cancel:_ticket uncertain:_submitted];
    _ticket.token = 0;
}
- (void)dealloc { [self cancel]; }
@end
