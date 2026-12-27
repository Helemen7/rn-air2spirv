// SPDX-License-Identifier: LGPL-3.0-or-later
// These methods share the compute protocol. Do not skip work or allow
// an earlier dispatch to be submitted after a refused operation.
- (void)setImageblockWidth:(NSUInteger)width height:(NSUInteger)height {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)dispatchThreadsWithIndirectBuffer:(MTLGPUAddress)indirectBuffer {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset
    toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset
    size:(NSUInteger)size {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset
    sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage
    sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    destinationOrigin:(MTLOrigin)destinationOrigin {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset
    sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage
    sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    destinationOrigin:(MTLOrigin)destinationOrigin options:(MTLBlitOption)options {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromTensor:(id<MTLTensor>)sourceTensor sourceOrigin:(MTLTensorExtents *)sourceOrigin
    sourceDimensions:(MTLTensorExtents *)sourceDimensions toTensor:(id<MTLTensor>)destinationTensor
    destinationOrigin:(MTLTensorExtents *)destinationOrigin
    destinationDimensions:(MTLTensorExtents *)destinationDimensions {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture toTexture:(id<MTLTexture>)destinationTexture {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel toTexture:(id<MTLTexture>)destinationTexture
    destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel
    sliceCount:(NSUInteger)sliceCount levelCount:(NSUInteger)levelCount {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toTexture:(id<MTLTexture>)destinationTexture destinationSlice:(NSUInteger)destinationSlice
    destinationLevel:(NSUInteger)destinationLevel destinationOrigin:(MTLOrigin)destinationOrigin {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset
    destinationBytesPerRow:(NSUInteger)destinationBytesPerRow
    destinationBytesPerImage:(NSUInteger)destinationBytesPerImage {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice
    sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize
    toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset
    destinationBytesPerRow:(NSUInteger)destinationBytesPerRow
    destinationBytesPerImage:(NSUInteger)destinationBytesPerImage options:(MTLBlitOption)options {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyIndirectCommandBuffer:(id<MTLIndirectCommandBuffer>)source sourceRange:(NSRange)sourceRange
    destination:(id<MTLIndirectCommandBuffer>)destination destinationIndex:(NSUInteger)destinationIndex {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)fillBuffer:(id<MTLBuffer>)buffer range:(NSRange)range value:(uint8_t)value {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)generateMipmapsForTexture:(id<MTLTexture>)texture {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)optimizeContentsForCPUAccess:(id<MTLTexture>)texture {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)optimizeContentsForCPUAccess:(id<MTLTexture>)texture slice:(NSUInteger)slice
    level:(NSUInteger)level {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)optimizeContentsForGPUAccess:(id<MTLTexture>)texture {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)optimizeContentsForGPUAccess:(id<MTLTexture>)texture slice:(NSUInteger)slice
    level:(NSUInteger)level {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)optimizeIndirectCommandBuffer:(id<MTLIndirectCommandBuffer>)indirectCommandBuffer
    withRange:(NSRange)range {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)resetCommandsInBuffer:(id<MTLIndirectCommandBuffer>)buffer withRange:(NSRange)range {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)buildAccelerationStructure:(id<MTLAccelerationStructure>)accelerationStructure
    descriptor:(MTL4AccelerationStructureDescriptor *)descriptor
    scratchBuffer:(MTL4BufferRange)scratchBuffer {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    toAccelerationStructure:(id<MTLAccelerationStructure>)destinationAccelerationStructure {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)copyAndCompactAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    toAccelerationStructure:(id<MTLAccelerationStructure>)destinationAccelerationStructure {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)writeCompactedAccelerationStructureSize:(id<MTLAccelerationStructure>)accelerationStructure
    toBuffer:(MTL4BufferRange)buffer {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)refitAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    descriptor:(MTL4AccelerationStructureDescriptor *)descriptor
    destination:(id<MTLAccelerationStructure>)destinationAccelerationStructure
    scratchBuffer:(MTL4BufferRange)scratchBuffer options:(MTLAccelerationStructureRefitOptions)options {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)refitAccelerationStructure:(id<MTLAccelerationStructure>)sourceAccelerationStructure
    descriptor:(MTL4AccelerationStructureDescriptor *)descriptor
    destination:(id<MTLAccelerationStructure>)destinationAccelerationStructure
    scratchBuffer:(MTL4BufferRange)scratchBuffer {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)indirectCommandbuffer
    indirectBuffer:(MTLGPUAddress)indirectRangeBuffer {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)indirectCommandBuffer
    withRange:(NSRange)executionRange {
    [self rnCheck:RN4_UNSUPPORTED];
}
- (void)writeTimestampWithGranularity:(MTL4TimestampGranularity)granularity
    intoHeap:(id<MTL4CounterHeap>)counterHeap atIndex:(NSUInteger)index {
    [self rnCheck:RN4_UNSUPPORTED];
}
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 270000
- (void)copyFromTensor:(id<MTLTensor>)sourceTensor sourceOrigin:(MTLTensorExtents *)sourceOrigin
    sourceDimensions:(MTLTensorExtents *)sourceDimensions sourcePlane:(MTLTensorPlaneType)sourcePlane
    toTensor:(id<MTLTensor>)destinationTensor destinationOrigin:(MTLTensorExtents *)destinationOrigin
    destinationDimensions:(MTLTensorExtents *)destinationDimensions
    destinationPlane:(MTLTensorPlaneType)destinationPlane {
    [self rnCheck:RN4_UNSUPPORTED];
}
#endif
