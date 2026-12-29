#pragma once
#import "rn_m2v.h"
#import "display.h"

extern uint64_t rn_next_trace_id(void);
@class RedNaviM2VCommandBuffer;

@interface RedNaviM2VDevice : NSObject
@property (nonatomic, readonly) rn_m2v_device *rnHandle;
@end

@interface RedNaviM2VBuffer : NSObject
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) id device;
@property (nonatomic) rn_m2v_buffer *handle;
- (rn_m2v_buffer *)rnBufferForCommand:(RedNaviM2VCommandBuffer *)command;
@property (nonatomic) NSUInteger length;
@property (nonatomic) MTLStorageMode storageMode;
@property (nonatomic) MTLCPUCacheMode cpuCacheMode;
@property (nonatomic) MTLHazardTrackingMode hazardTrackingMode;
@property (nonatomic) IOSurfaceRef iosurface;
@property (nonatomic) NSUInteger protectionOptions;
@property (nonatomic, strong) id heap;
@property (nonatomic) NSUInteger heapOffset;
@property (nonatomic, strong) id deallocGuard;
@end

@interface RedNaviM2VLibrary : NSObject <MTLLibrary>
@property (atomic, copy) NSString *label;
// SimMetalHost sets this before looking up functions in guest metallibs.
// The AIR-to-SPIR-V path consumes the input AIR without retargeting it.
@property (atomic, copy) NSString *overrideTriple;
@property (nonatomic) rn_m2v_library *handle;
@property (nonatomic, strong) dispatch_data_t stitchData;
@property (nonatomic, strong) id<MTLLibrary> compilerLibrary;
@property (nonatomic, strong) id<MTLDevice> device;
@end

@interface RedNaviM2VFunction : NSObject <MTLFunction>
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) RedNaviM2VLibrary *library;
@property (nonatomic, copy) MTLFunctionConstantValues *stitchConstants;
@property (nonatomic, copy) MTLFunctionDescriptor *stitchDescriptor;
@property (nonatomic, copy) NSString *functionName;
@property (nonatomic, copy) NSString *specializedName;
@property (nonatomic) MTLFunctionType functionType;
@property (nonatomic) BOOL specialized;
@property (nonatomic) MTLFunctionOptions options;
@property (nonatomic, copy) NSArray<NSValue *> *constants;
@end

@interface RedNaviM2VComputeState : NSObject
@property (nonatomic, copy) NSDictionary<NSNumber *,NSArray *> *linked;
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) id device;
@property (nonatomic) rn_m2v_compute *handle;
@end

@interface RedNaviM2VRenderState : NSObject
@property (nonatomic, copy) NSDictionary<NSNumber *,NSArray *> *linked;
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) id device;
@property (nonatomic) rn_m2v_render *handle;
@end

@interface RedNaviM2VDepthStencilState : NSObject
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) id<MTLDevice> device;
@property (nonatomic) rn_m2v_depth_stencil *handle;
@end

@interface RedNaviM2VTexture : NSObject
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) id device;
@property (nonatomic) rn_m2v_texture *handle;
- (rn_m2v_texture *)rnTextureForCommand:(RedNaviM2VCommandBuffer *)command;
@property (nonatomic) MTLTextureType textureType;
@property (nonatomic) NSUInteger width;
@property (nonatomic) NSUInteger height;
@property (nonatomic) NSUInteger depth;
@property (nonatomic) NSUInteger mipmapLevelCount;
@property (nonatomic) NSUInteger arrayLength;
@property (nonatomic) NSUInteger sampleCount;
@property (nonatomic) MTLPixelFormat pixelFormat;
@property (nonatomic) MTLTextureUsage usage;
@property (nonatomic) MTLStorageMode storageMode;
@property (nonatomic) NSUInteger protectionOptions;
@property (nonatomic) IOSurfaceRef iosurface;
@property (nonatomic) NSUInteger iosurfacePlane;
@property (nonatomic, strong) id parentTexture;
@property (nonatomic) NSUInteger parentRelativeLevel;
@property (nonatomic) NSUInteger parentRelativeSlice;
@property (nonatomic, strong) id buffer;
@property (nonatomic) NSUInteger bufferOffset;
@property (nonatomic) NSUInteger bufferBytesPerRow;
@property (nonatomic, strong) id heap;
@property (nonatomic) NSUInteger heapOffset;
@property (nonatomic, getter=isFramebufferOnly) BOOL framebufferOnly;
@property (nonatomic) BOOL allowGPUOptimizedContents;
@property (nonatomic) MTLTextureSwizzleChannels swizzle;
@property (nonatomic, strong) id deallocGuard;
@end

@interface RedNaviM2VSampler : NSObject
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) id device;
@property (nonatomic) rn_m2v_sampler *handle;
@end

@interface RNM2VEvent : NSObject <MTLEvent>
@property(nonatomic, strong) id<MTLDevice> device;
@property(atomic, copy) NSString *label;
@property(nonatomic) rn_m2v_event *handle;
@end
@interface RNM2VSharedEvent : RNM2VEvent <MTLSharedEvent>
@end

@interface RNM2VFence : NSObject <MTLFence>
@property(nonatomic, strong) id<MTLDevice> device;
@property(atomic, copy) NSString *label;
@property(nonatomic) rn_m2v_fence *handle;
@end

@interface RedNaviM2VQueue : NSObject
@property (nonatomic, readonly) RNM2VOrder *order;
@property (atomic, strong) dispatch_queue_t completionQueue;
@property (atomic, strong) dispatch_queue_t submissionQueue;
@property (nonatomic) NSUInteger maxCommandBufferCount;
- (RNM2VCallbacks *)callbackLane;
@property (atomic, copy) NSString *label;
@property (nonatomic) rn_m2v_queue *handle;
@property (nonatomic, strong) id device;
@end

@interface RedNaviM2VCommandBuffer : NSObject
@property (nonatomic) rn_m2v_command *handle;
@property (nonatomic, strong) RedNaviM2VQueue *queue;
@property (atomic, strong, readonly) NSError *error;
@property (atomic, copy) NSString *label;
@property (atomic) NSUInteger protectionOptions;
@property (nonatomic, readonly) RNM2VFrame *frame;
@property (nonatomic, readonly) BOOL committed;
- (BOOL)rnCanEncode;
- (void)rnHold:(id)resource;
#ifdef RN_M2V_DCN_TARGETS
- (void)rnCheckTargetReader:(RedNaviM2VTexture *)texture;
#endif
- (void)rnEnd:(id)enc;
- (void)useResidencySet:(id)set;
- (void)useResidencySets:(const id [])sets count:(NSUInteger)count;
- (void)recordFailure:(NSString *)message;
@end

@interface RNM2VEncoder : NSObject {
    @protected RedNaviM2VCommandBuffer *_commands;
    @protected uint64_t _traceID;
}
@property(nonatomic, copy) NSString *label;
@property(nonatomic, strong) RedNaviM2VCommandBuffer *commands;
- (id)commandBuffer;
- (uint64_t)globalTraceObjectID;
@end

@interface RedNaviM2VComputeEncoder : RNM2VEncoder
@property (nonatomic) MTLDispatchType dispatchType;
@end

@interface RedNaviM2VRenderEncoder : RNM2VEncoder
- (void)rnSetColorSurface:(IOSurfaceRef)surface resolveSurface:(IOSurfaceRef)resolveSurface atIndex:(NSUInteger)index;
@end

@interface RedNaviM2VBlitEncoder : RNM2VEncoder
@end

@interface RNM2VResidencySet : NSObject <MTLResidencySet>
@property(nonatomic,strong) id<MTLDevice> device;
@property(nonatomic,strong) NSString *label;
- (NSArray *)rnCommitted;
@end
extern void rn_declare(RedNaviM2VCommandBuffer *, id, NSUInteger);
@interface RedNaviM2VHeap : NSObject
@property(nonatomic) rn_m2v_heap *handle;
- (NSArray *)rnResources;
@property (atomic, copy) NSString *label;
@property (nonatomic, strong) id device;
@property (nonatomic) NSUInteger size;
@property (nonatomic) NSUInteger protectionOptions;
@property (nonatomic) MTLStorageMode storageMode;
@property (nonatomic) MTLCPUCacheMode cpuCacheMode;
@property (nonatomic) MTLHazardTrackingMode hazardTrackingMode;
@property (nonatomic) MTLHeapType type;
@end


// Check the backing ivars on the resource itself to avoid retaining and
// releasing each owner via property getters on every bind.
// Heap slots cannot be recycled while an encoded reference is in flight.
// A texture view may retain a placed buffer or another placed texture.
static inline rn_m2v_buffer *rn_hold_buffer(RedNaviM2VCommandBuffer *cmd, RedNaviM2VBuffer *b) {
    return [b rnBufferForCommand:cmd];
}
static inline rn_m2v_texture *rn_hold_texture(RedNaviM2VCommandBuffer *cmd, RedNaviM2VTexture *t) {
    return [t rnTextureForCommand:cmd];
}
