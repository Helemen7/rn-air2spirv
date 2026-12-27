// SPDX-License-Identifier: LGPL-3.0-or-later
// These methods share the compute protocol. Do not skip work or allow
// an earlier dispatch to be submitted after a refused operation.
- (void)dispatchThreadsWithIndirectBuffer:(MTLGPUAddress)indirectBuffer {
    [self rnUnsupported:_cmd];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset
    sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage
    sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    destinationOrigin:(MTLOrigin)destinationOrigin {
    [self rnUnsupported:_cmd];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset
    sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage
    sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    destinationOrigin:(MTLOrigin)destinationOrigin options:(MTLBlitOption)options {
    [self rnUnsupported:_cmd];
}
- (void)copyFromTensor:(id<MTLTensor>)sourceTensor sourceOrigin:(MTLTensorExtents *)sourceOrigin
    sourceDimensions:(MTLTensorExtents *)sourceDimensions toTensor:(id<MTLTensor>)destinationTensor
    destinationOrigin:(MTLTensorExtents *)destinationOrigin
    destinationDimensions:(MTLTensorExtents *)destinationDimensions {
    [self rnUnsupported:_cmd];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture toTexture:(id<MTLTexture>)destinationTexture {
    [self rnUnsupported:_cmd];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    sliceCount:(NSUInteger)sliceCount levelCount:(NSUInteger)levelCount {
    [self rnUnsupported:_cmd];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toTexture:(id<MTLTexture>)destinationTexture destinationSlice:(NSUInteger)destinationSlice
    destinationLevel:(NSUInteger)destinationLevel destinationOrigin:(MTLOrigin)destinationOrigin {
    [self rnUnsupported:_cmd];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset
    destinationBytesPerRow:(NSUInteger)destinationBytesPerRow
    destinationBytesPerImage:(NSUInteger)destinationBytesPerImage {
    [self rnUnsupported:_cmd];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset
    destinationBytesPerRow:(NSUInteger)destinationBytesPerRow
    destinationBytesPerImage:(NSUInteger)destinationBytesPerImage options:(MTLBlitOption)options {
    [self rnUnsupported:_cmd];
}
- (void)copyIndirectCommandBuffer:(id<MTLIndirectCommandBuffer>)source sourceRange:(NSRange)sourceRange
    destination:(id<MTLIndirectCommandBuffer>)destination destinationIndex:(NSUInteger)destinationIndex {
    [self rnUnsupported:_cmd];
}
- (void)generateMipmapsForTexture:(id<MTLTexture>)texture {
    [self rnUnsupported:_cmd];
}
- (void)optimizeContentsForCPUAccess:(id<MTLTexture>)texture {
    [self rnUnsupported:_cmd];
}
- (void)optimizeContentsForCPUAccess:(id<MTLTexture>)texture slice:(NSUInteger)slice
    level:(NSUInteger)level {
    [self rnUnsupported:_cmd];
}
- (void)optimizeContentsForGPUAccess:(id<MTLTexture>)texture {
    [self rnUnsupported:_cmd];
}
- (void)optimizeContentsForGPUAccess:(id<MTLTexture>)texture slice:(NSUInteger)slice
    level:(NSUInteger)level {
    [self rnUnsupported:_cmd];
}
- (void)optimizeIndirectCommandBuffer:(id<MTLIndirectCommandBuffer>)indirectCommandBuffer
    withRange:(NSRange)range {
    [self rnUnsupported:_cmd];
}
- (void)resetCommandsInBuffer:(id<MTLIndirectCommandBuffer>)buffer withRange:(NSRange)range {
    [self rnUnsupported:_cmd];
}
- (void)buildAccelerationStructure:(id<MTLAccelerationStructure>)accelerationStructure
    descriptor:(MTL4AccelerationStructureDescriptor *)descriptor
    scratchBuffer:(MTL4BufferRange)scratchBuffer {
    [self rnUnsupported:_cmd];
}
- (void)copyAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    toAccelerationStructure:(id<MTLAccelerationStructure>)destinationAccelerationStructure {
    [self rnUnsupported:_cmd];
}
- (void)copyAndCompactAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    toAccelerationStructure:(id<MTLAccelerationStructure>)destinationAccelerationStructure {
    [self rnUnsupported:_cmd];
}
- (void)writeCompactedAccelerationStructureSize:(id<MTLAccelerationStructure>)accelerationStructure
    toBuffer:(MTL4BufferRange)buffer {
    [self rnUnsupported:_cmd];
}
- (void)refitAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    descriptor:(MTL4AccelerationStructureDescriptor *)descriptor
    destination:(id<MTLAccelerationStructure>)destinationAccelerationStructure
    scratchBuffer:(MTL4BufferRange)scratchBuffer options:(MTLAccelerationStructureRefitOptions)options {
    [self rnUnsupported:_cmd];
}
- (void)refitAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    descriptor:(MTL4AccelerationStructureDescriptor *)descriptor
    destination:(id<MTLAccelerationStructure>)destinationAccelerationStructure
    scratchBuffer:(MTL4BufferRange)scratchBuffer {
    [self rnUnsupported:_cmd];
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)indirectCommandbuffer
    indirectBuffer:(MTLGPUAddress)indirectRangeBuffer {
    [self rnUnsupported:_cmd];
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)indirectCommandBuffer
    withRange:(NSRange)executionRange {
    [self rnUnsupported:_cmd];
}
- (void)writeTimestampWithGranularity:(MTL4TimestampGranularity)granularity
    intoHeap:(id<MTL4CounterHeap>)counterHeap atIndex:(NSUInteger)index {
    [self rnUnsupported:_cmd];
}
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 270000
- (void)copyFromTensor:(id<MTLTensor>)sourceTensor sourceOrigin:(MTLTensorExtents *)sourceOrigin
    sourceDimensions:(MTLTensorExtents *)sourceDimensions sourcePlane:(MTLTensorPlaneType)sourcePlane
    toTensor:(id<MTLTensor>)destinationTensor destinationOrigin:(MTLTensorExtents *)destinationOrigin
    destinationDimensions:(MTLTensorExtents *)destinationDimensions
    destinationPlane:(MTLTensorPlaneType)destinationPlane {
    [self rnUnsupported:_cmd];
}
#endif
