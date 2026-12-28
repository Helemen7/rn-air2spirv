// SPDX-License-Identifier: LGPL-3.0-or-later
// Command buffers are reusable envelopes. A submission owns a distinct
// recording so a new begin never redirects, or frees, GPU work in flight.
@interface RNM2V4Recording : NSObject {
@public
    RNM2V4Allocator *allocator;
    rn4_record record;
    NSArray<RNM2VResidencySet *> *sets;
}
@end
@implementation RNM2V4Recording
- (void)dealloc {
    if (record.phase != RN4_IDLE) rn4_finish(&record, false);
}
@end

static NSArray *rn4_sets(id device, NSArray *previous, const id<MTLResidencySet> *sets,
                         NSUInteger count, BOOL remove) {
    if (count > RN4_MAX_SETS || (count && !sets)) {
        rn_invalid(@"invalid Metal 4 residency set array");
        return previous;
    }
    NSMutableArray *next = previous ? [previous mutableCopy] : [NSMutableArray array];
    for (NSUInteger i = 0; i < count; i++) {
        id<MTLResidencySet> set = sets[i];
        if (![set isKindOfClass:RNM2VResidencySet.class] || set.device != device) {
            rn_invalid(@"foreign Metal 4 residency set");
            return previous;
        }
        if (remove) [next removeObjectIdenticalTo:set];
        else if ([next indexOfObjectIdenticalTo:set] == NSNotFound) [next addObject:set];
    }
    if (next.count > RN4_MAX_SETS) {
        rn_invalid(@"more than 32 Metal 4 residency sets");
        return previous;
    }
    return [next copy];
}

@interface RNM2V4CommandBuffer : NSObject <MTL4CommandBuffer> {
@public
    RNM2V4Recording *current;
}
@property(readonly) id<MTLDevice> device;
@property(atomic, copy) NSString *label;
- (instancetype)initWithDevice:(id)device;
- (void)rnCancel;
@end

@interface RNM2V4ComputeEncoder : NSObject <MTL4ComputeCommandEncoder>
@property(atomic, copy) NSString *label;
- (instancetype)initWithBuffer:(RNM2V4CommandBuffer *)buffer;
@end

@implementation RNM2V4CommandBuffer
- (instancetype)initWithDevice:(id)device {
    if ((self = [super init])) _device = device;
    return self;
}
- (void)beginCommandBufferWithAllocator:(id<MTL4CommandAllocator>)allocator {
    [self rnBegin:allocator options:nil];
}
- (void)beginCommandBufferWithAllocator:(id<MTL4CommandAllocator>)allocator
                               options:(MTL4CommandBufferOptions *)options {
    [self rnBegin:allocator options:options];
}
- (void)rnBegin:(id<MTL4CommandAllocator>)allocator options:(MTL4CommandBufferOptions *)options {
    if (![allocator isKindOfClass:RNM2V4Allocator.class] || allocator.device != _device) {
        rn_invalid(@"foreign Metal 4 command allocator"); return;
    }
    if (options && (![options isKindOfClass:MTL4CommandBufferOptions.class] || options.logState)) {
        rn_invalid(@"unsupported Metal 4 command buffer options or log state"); return;
    }
    @synchronized (_device) {
        if (current) { rn4_require(RN4_STATE); return; }
        RNM2V4Recording *next = [RNM2V4Recording new];
        next->allocator = (RNM2V4Allocator *)allocator;
        rn4_require(rn4_begin(&next->record, &next->allocator->arena, (__bridge const void *)_device));
        current = next;
    }
}
- (void)rnCancel {
    RNM2V4Recording *failed;
    @synchronized (_device) { failed = current; current = nil; }
    // Releasing a no-copy buffer can run client code. Hold no device lock.
    if (failed) rn4_finish(&failed->record, false);
}
- (id<MTL4ComputeCommandEncoder>)computeCommandEncoder {
    if (!current || current->record.phase != RN4_OPEN) { rn4_require(RN4_STATE); return nil; }
    RNM2V4ComputeEncoder *encoder = [[RNM2V4ComputeEncoder alloc] initWithBuffer:self];
    if (!encoder) [self rnCancel];
    return encoder;
}
- (void)endCommandBuffer {
    @synchronized (_device) {
        if (!current) { rn4_require(RN4_STATE); return; }
        rn4_require(rn4_seal(&current->record));
    }
}
- (void)useResidencySet:(id<MTLResidencySet>)set {
    [self useResidencySets:&set count:1];
}
- (void)useResidencySets:(const id<MTLResidencySet> [])sets count:(NSUInteger)n {
    if (!current || (current->record.phase != RN4_OPEN && current->record.phase != RN4_ENCODING)) {
        rn4_require(RN4_STATE); return;
    }
    current->sets = rn4_sets(_device, current->sets, sets, n, NO);
}
- (id<MTL4RenderCommandEncoder>)renderCommandEncoderWithDescriptor:(MTL4RenderPassDescriptor *)d {
    return nil;
}
- (id<MTL4RenderCommandEncoder>)renderCommandEncoderWithDescriptor:(MTL4RenderPassDescriptor *)d
                                                         options:(MTL4RenderEncoderOptions)options {
    return nil;
}
- (id<MTL4MachineLearningCommandEncoder>)machineLearningCommandEncoder { return nil; }
- (void)rnUnsupportedCommand:(SEL)selector {
    // An outstanding encoder still owns a pointer into current. Poison it
    // until it ends or is abandoned. With no encoder, discard the prefix now.
    if (current && current->record.phase == RN4_ENCODING) current->record.error = RN4_UNSUPPORTED;
    else if (current && current->record.phase == RN4_OPEN) [self rnCancel];
    rn_invalid([NSString stringWithFormat:@"unsupported Metal 4 command %@", NSStringFromSelector(selector)]);
}
- (void)writeTimestampIntoHeap:(id<MTL4CounterHeap>)heap atIndex:(NSUInteger)i {
    [self rnUnsupportedCommand:_cmd];
}
- (void)resolveCounterHeap:(id<MTL4CounterHeap>)heap withRange:(NSRange)range
                intoBuffer:(MTL4BufferRange)buffer waitFence:(id<MTLFence>)wait updateFence:(id<MTLFence>)update {
    [self rnUnsupportedCommand:_cmd];
}
- (void)pushDebugGroup:(NSString *)name { (void)name; }
- (void)popDebugGroup {}
@end

static rn4_size rn4_dimensions(MTLSize size) {
    return (rn4_size){size.width, size.height, size.depth};
}
static BOOL rn4_compute_stages(MTLStages stages) {
    return stages == MTLStageAll || (stages && !(stages & ~(MTLStageDispatch | MTLStageBlit)));
}

static rn4_resource rn4_direct_buffer(id<MTLBuffer> buffer, id device) {
    if (!rn4_live(buffer, device, RN4_BUFFER)) return (rn4_resource){0};
    return (rn4_resource){(__bridge void *)buffer, (__bridge const void *)device, RN4_BUFFER, 0, buffer.length};
}

static rn4_icb rn4_indirect_commands(id<MTLIndirectCommandBuffer> commands, id device) {
    if (![commands isKindOfClass:RNM2VIndirectBuffer.class] || commands.device != device ||
        !((RNM2VIndirectBuffer *)commands).handle) return (rn4_icb){0};
    return (rn4_icb){(__bridge void *)commands, (__bridge const void *)device, commands.size};
}

static rn4_place rn4_location(NSUInteger level, NSUInteger slice, MTLOrigin origin) {
    return (rn4_place){ level, slice, {origin.x, origin.y, origin.z} };
}

static rn4_image rn4_direct_image(id<MTLTexture> texture, id device) {
    if (!rn4_live(texture, device, RN4_TEXTURE)) return (rn4_image){0};
    rn4_image image = { (__bridge void *)texture, (__bridge const void *)device,
                        texture.width, texture.height, texture.mipmapLevelCount, texture.pixelFormat, 0 };
    // Only linear, uncompressed color texels with an unambiguous byte size.
    if (texture.textureType != MTLTextureType2D || texture.depth != 1 || texture.arrayLength != 1 ||
        texture.sampleCount != 1) return image;
    switch (texture.pixelFormat) {
        case MTLPixelFormatR8Unorm: case MTLPixelFormatRG8Unorm:
        case MTLPixelFormatRGBA8Unorm: case MTLPixelFormatRGBA8Unorm_sRGB:
        case MTLPixelFormatBGRA8Unorm: case MTLPixelFormatBGRA8Unorm_sRGB:
        case MTLPixelFormatRGBA16Float:
            image.texel = rn_row_bytes(texture.pixelFormat, 1);
            break;
        default: break;
    }
    return image;
}

@implementation RNM2V4ComputeEncoder {
    RNM2V4CommandBuffer *_owner;
    RNM2V4Table *_table;
    rn4_encoder _encoder;
}
- (instancetype)initWithBuffer:(RNM2V4CommandBuffer *)buffer {
    if ((self = [super init])) {
        if (rn4_compute_begin(&_encoder, &buffer->current->record)) return nil;
        _owner = buffer;
    }
    return self;
}
- (void)dealloc { if (_owner) [_owner rnCancel]; }
- (id<MTL4CommandBuffer>)commandBuffer { return _owner; }
- (MTLStages)stages {
    return (_encoder.dispatched ? MTLStageDispatch : 0) | (_encoder.blitted ? MTLStageBlit : 0);
}
- (void)rnAbort {
    // A rejected void call must never leave a committable prefix.
    RNM2V4CommandBuffer *failed = _owner;
    _owner = nil;
    _encoder.record = NULL;
    _table = nil;
    [failed rnCancel];
}
- (void)rnUnsupported:(SEL)selector {
    [self rnAbort];
    rn_invalid([NSString stringWithFormat:@"unsupported Metal 4 encoder command %@", NSStringFromSelector(selector)]);
}
- (void)rnCheck:(rn4_result)result {
    if (!result) return;
    [self rnAbort];
    rn4_require(result);
}
- (void)setComputePipelineState:(id<MTLComputePipelineState>)state {
    if (![state isKindOfClass:RedNaviM2VComputeState.class] || state.device != _owner.device ||
        !((RedNaviM2VComputeState *)state).handle) { [self rnCheck:RN4_FOREIGN]; return; }
    [self rnCheck:rn4_pipeline(&_encoder, (__bridge const void *)state.device,
                                (__bridge void *)state, state.maxTotalThreadsPerThreadgroup)];
}
- (void)setArgumentTable:(id<MTL4ArgumentTable>)table {
    [self rnCheck:rn4_check(&_encoder)];
    if (table && (![table isKindOfClass:RNM2V4Table.class] || table.device != _owner.device)) {
        [self rnCheck:RN4_FOREIGN]; return;
    }
    _table = (RNM2V4Table *)table;
}
- (void)rnDispatch:(MTLSize)grid group:(MTLSize)group threads:(BOOL)threads {
    rn4_result result;
    @synchronized (_table) {
        result = rn4_dispatch(&_encoder, _table ? &_table->slots : NULL, threads,
                              rn4_dimensions(grid), rn4_dimensions(group));
    }
    [self rnCheck:result];
}
- (void)dispatchThreadgroups:(MTLSize)grid threadsPerThreadgroup:(MTLSize)group {
    [self rnDispatch:grid group:group threads:NO];
}
- (void)dispatchThreads:(MTLSize)grid threadsPerThreadgroup:(MTLSize)group {
    [self rnDispatch:grid group:group threads:YES];
}
- (void)dispatchThreadgroupsWithIndirectBuffer:(MTLGPUAddress)address threadsPerThreadgroup:(MTLSize)group {
    rn4_resource resource = {0};
    __attribute__((objc_precise_lifetime)) id live = rn4_find(_owner.device, RN4_BUFFER, address, &resource);
    rn4_result result;
    @synchronized (_table) {
        result = rn4_dispatch_indirect(&_encoder, _table ? &_table->slots : NULL,
                                      live ? &resource : NULL, address, rn4_dimensions(group));
    }
    [self rnCheck:result];
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)commands withRange:(NSRange)range {
    rn4_icb icb = rn4_indirect_commands(commands, _owner.device);
    rn4_result result;
    @synchronized (_table) {
        result = rn4_execute(&_encoder, _table ? &_table->slots : NULL, icb,
                             range.location, range.length, false, NULL, 0);
    }
    [self rnCheck:result];
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)commands indirectBuffer:(MTLGPUAddress)address {
    rn4_icb icb = rn4_indirect_commands(commands, _owner.device);
    rn4_resource resource = {0};
    __attribute__((objc_precise_lifetime)) id live = rn4_find(_owner.device, RN4_BUFFER, address, &resource);
    rn4_result result;
    @synchronized (_table) {
        result = rn4_execute(&_encoder, _table ? &_table->slots : NULL, icb,
                             0, 0, true, live ? &resource : NULL, address);
    }
    [self rnCheck:result];
}
- (void)copyFromBuffer:(id<MTLBuffer>)src sourceOffset:(NSUInteger)from
              toBuffer:(id<MTLBuffer>)dst destinationOffset:(NSUInteger)to size:(NSUInteger)n {
    rn4_resource source = rn4_direct_buffer(src, _owner.device);
    rn4_resource dest = rn4_direct_buffer(dst, _owner.device);
    [self rnCheck:rn4_copy(&_encoder, &source, from, &dest, to, n)];
}
- (void)fillBuffer:(id<MTLBuffer>)buffer range:(NSRange)range value:(uint8_t)value {
    rn4_resource dest = rn4_direct_buffer(buffer, _owner.device);
    [self rnCheck:rn4_fill(&_encoder, &dest, range.location, range.length, value)];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset
    sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage
    sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    destinationOrigin:(MTLOrigin)destinationOrigin {
    [self copyFromBuffer:sourceBuffer sourceOffset:sourceOffset sourceBytesPerRow:sourceBytesPerRow
       sourceBytesPerImage:sourceBytesPerImage sourceSize:sourceSize toTexture:destinationTexture
          destinationSlice:destinationSlice destinationLevel:destinationLevel destinationOrigin:destinationOrigin
                   options:MTLBlitOptionNone];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset
    sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage
    sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    destinationOrigin:(MTLOrigin)destinationOrigin options:(MTLBlitOption)options {
    rn4_resource buffer = rn4_direct_buffer(sourceBuffer, _owner.device);
    rn4_image texture = rn4_direct_image(destinationTexture, _owner.device);
    rn4_place to = rn4_location(destinationLevel, destinationSlice, destinationOrigin);
    [self rnCheck:rn4_linear(&_encoder, RN4_UPLOAD, &buffer, sourceOffset, sourceBytesPerRow,
                             sourceBytesPerImage, &texture, to, rn4_dimensions(sourceSize), options)];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture toTexture:(id<MTLTexture>)destinationTexture {
    rn4_image source = rn4_direct_image(sourceTexture, _owner.device);
    rn4_image dest = rn4_direct_image(destinationTexture, _owner.device);
    rn4_place base = {0};
    [self rnCheck:rn4_image_copy(&_encoder, &source, base, &dest, base, NULL, 1, source.levels, true)];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    sliceCount:(NSUInteger)sliceCount levelCount:(NSUInteger)levelCount {
    rn4_image source = rn4_direct_image(sourceTexture, _owner.device);
    rn4_image dest = rn4_direct_image(destinationTexture, _owner.device);
    rn4_place from = rn4_location(sourceLevel, sourceSlice, MTLOriginMake(0, 0, 0));
    rn4_place to = rn4_location(destinationLevel, destinationSlice, MTLOriginMake(0, 0, 0));
    [self rnCheck:rn4_image_copy(&_encoder, &source, from, &dest, to, NULL, sliceCount, levelCount, false)];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toTexture:(id<MTLTexture>)destinationTexture destinationSlice:(NSUInteger)destinationSlice
    destinationLevel:(NSUInteger)destinationLevel destinationOrigin:(MTLOrigin)destinationOrigin {
    rn4_image source = rn4_direct_image(sourceTexture, _owner.device);
    rn4_image dest = rn4_direct_image(destinationTexture, _owner.device);
    rn4_size size = rn4_dimensions(sourceSize);
    rn4_place from = rn4_location(sourceLevel, sourceSlice, sourceOrigin);
    rn4_place to = rn4_location(destinationLevel, destinationSlice, destinationOrigin);
    [self rnCheck:rn4_image_copy(&_encoder, &source, from, &dest, to, &size, 1, 1, false)];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset
    destinationBytesPerRow:(NSUInteger)destinationBytesPerRow
    destinationBytesPerImage:(NSUInteger)destinationBytesPerImage {
    [self copyFromTexture:sourceTexture sourceSlice:sourceSlice sourceLevel:sourceLevel
             sourceOrigin:sourceOrigin sourceSize:sourceSize toBuffer:destinationBuffer
        destinationOffset:destinationOffset destinationBytesPerRow:destinationBytesPerRow
    destinationBytesPerImage:destinationBytesPerImage options:MTLBlitOptionNone];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset
    destinationBytesPerRow:(NSUInteger)destinationBytesPerRow
    destinationBytesPerImage:(NSUInteger)destinationBytesPerImage options:(MTLBlitOption)options {
    rn4_resource buffer = rn4_direct_buffer(destinationBuffer, _owner.device);
    rn4_image texture = rn4_direct_image(sourceTexture, _owner.device);
    rn4_place from = rn4_location(sourceLevel, sourceSlice, sourceOrigin);
    [self rnCheck:rn4_linear(&_encoder, RN4_DOWNLOAD, &buffer, destinationOffset, destinationBytesPerRow,
                             destinationBytesPerImage, &texture, from, rn4_dimensions(sourceSize), options)];
}
- (void)generateMipmapsForTexture:(id<MTLTexture>)texture {
    rn4_image image = rn4_direct_image(texture, _owner.device);
    [self rnCheck:rn4_mipmap(&_encoder, &image)];
}
- (void)setThreadgroupMemoryLength:(NSUInteger)length atIndex:(NSUInteger)index {
    [self rnCheck:rn4_threadgroup_memory(&_encoder, index, length, _owner.device.maxThreadgroupMemoryLength)];
}
- (void)setImageblockWidth:(NSUInteger)width height:(NSUInteger)height {
    [self rnCheck:rn4_imageblock_size(&_encoder, width, height)];
}
- (void)rnBarrier:(MTLStages)after before:(MTLStages)before visibility:(MTL4VisibilityOptions)visibility {
    if (!rn4_compute_stages(after) || !rn4_compute_stages(before) ||
        (visibility & ~MTL4VisibilityOptionDevice)) { [self rnCheck:RN4_UNSUPPORTED]; return; }
    [self rnCheck:rn4_sync(&_encoder, RN4_BARRIER, (__bridge const void *)_owner.device, NULL)];
}
- (void)barrierAfterEncoderStages:(MTLStages)after beforeEncoderStages:(MTLStages)before
                visibilityOptions:(MTL4VisibilityOptions)visibility {
    [self rnBarrier:after before:before visibility:visibility];
}
- (void)barrierAfterQueueStages:(MTLStages)after beforeStages:(MTLStages)before
              visibilityOptions:(MTL4VisibilityOptions)visibility {
    [self rnBarrier:after before:before visibility:visibility];
}
- (void)barrierAfterStages:(MTLStages)after beforeQueueStages:(MTLStages)before
          visibilityOptions:(MTL4VisibilityOptions)visibility {
    [self rnBarrier:after before:before visibility:visibility];
}
- (void)rnFence:(id<MTLFence>)fence stages:(MTLStages)stages code:(rn4_opcode)code {
    if (!rn4_compute_stages(stages)) { [self rnCheck:RN4_UNSUPPORTED]; return; }
    if (![fence isKindOfClass:RNM2VFence.class] || !((RNM2VFence *)fence).handle) {
        [self rnCheck:RN4_FOREIGN]; return;
    }
    [self rnCheck:rn4_sync(&_encoder, code, (__bridge const void *)fence.device, (__bridge void *)fence)];
}
- (void)updateFence:(id<MTLFence>)fence afterEncoderStages:(MTLStages)stages {
    [self rnFence:fence stages:stages code:RN4_UPDATE_FENCE];
}
- (void)waitForFence:(id<MTLFence>)fence beforeEncoderStages:(MTLStages)stages {
    [self rnFence:fence stages:stages code:RN4_WAIT_FENCE];
}
- (void)insertDebugSignpost:(NSString *)name { (void)name; }
- (void)pushDebugGroup:(NSString *)name { (void)name; }
- (void)popDebugGroup {}
- (void)endEncoding {
    [self rnCheck:rn4_compute_end(&_encoder)];
    _owner = nil;
    _table = nil;
}
#include "metal4_unsupported.inc"
@end
