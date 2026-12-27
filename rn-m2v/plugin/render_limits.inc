// No Vulkan operation is issued for features outside the runtime contract.
// Fail the command before submission, including on an unexpected private caller.
- (void)setVertexAmplificationCount:(NSUInteger)n viewMappings:(const MTLVertexAmplificationViewMapping *)m {
    if (n!=1 || (m && (m->viewportArrayIndexOffset || m->renderTargetArrayIndexOffset)))
        [_commands recordFailure:@"vertex amplification not supported"];
}
- (void)setDepthTestMinBound:(float)lo maxBound:(float)hi {
    if (lo!=0 || hi!=1) [_commands recordFailure:@"depth bounds not supported"];
}
- (void)setColorAttachmentMap:(MTLLogicalToPhysicalColorAttachmentMap *)map {
    if (!map) return;
    for (NSUInteger i=0;i<8;i++) if ([map getPhysicalIndexForLogicalIndex:i] != i) {
        [_commands recordFailure:@"nonidentity attachment remap unsupported"]; break;
    }
}
- (NSUInteger)tileWidth { return 0; }
- (NSUInteger)tileHeight { return 0; }
- (void)rnTileUnavailable { [_commands recordFailure:@"runtime cannot execute a tile function"]; }
- (void)dispatchThreadsPerTile:(MTLSize)s { [self rnTileUnavailable]; }
- (void)setThreadgroupMemoryLength:(NSUInteger)n offset:(NSUInteger)o atIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileBytes:(const void *)data length:(NSUInteger)n atIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileBuffer:(id<MTLBuffer>)b offset:(NSUInteger)o atIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileBufferOffset:(NSUInteger)o atIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileBuffers:(const id<MTLBuffer> [])v offsets:(const NSUInteger [])o withRange:(NSRange)r { [self rnTileUnavailable]; }
- (void)setTileTexture:(id<MTLTexture>)t atIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileTextures:(const id<MTLTexture> [])t withRange:(NSRange)r { [self rnTileUnavailable]; }
- (void)setTileSamplerState:(id<MTLSamplerState>)s atIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileSamplerStates:(const id<MTLSamplerState> [])s withRange:(NSRange)r { [self rnTileUnavailable]; }
- (void)setTileSamplerState:(id<MTLSamplerState>)s lodMinClamp:(float)lo lodMaxClamp:(float)hi atIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileSamplerStates:(const id<MTLSamplerState> [])s lodMinClamps:(const float [])lo lodMaxClamps:(const float [])hi withRange:(NSRange)r { [self rnTileUnavailable]; }
- (void)setTileVisibleFunctionTable:(id<MTLVisibleFunctionTable>)t atBufferIndex:(NSUInteger)i { [self rnTileUnavailable]; }
- (void)setTileVisibleFunctionTables:(const id<MTLVisibleFunctionTable> [])t withBufferRange:(NSRange)r { [self rnTileUnavailable]; }
#define RN_NO_RT(S) \
- (void)set##S##AccelerationStructure:(id<MTLAccelerationStructure>)a atBufferIndex:(NSUInteger)i { \
    if (a) [_commands recordFailure:@"ray tracing not supported"]; \
} \
- (void)set##S##IntersectionFunctionTable:(id<MTLIntersectionFunctionTable>)t atBufferIndex:(NSUInteger)i { \
    if (t) [_commands recordFailure:@"intersection function tables not supported"]; \
} \
- (void)set##S##IntersectionFunctionTables:(const id<MTLIntersectionFunctionTable> [])t withBufferRange:(NSRange)r { \
    if (r.length) [_commands recordFailure:@"intersection function tables not supported"]; \
}
RN_NO_RT(Vertex)
RN_NO_RT(Fragment)
RN_NO_RT(Tile)
#undef RN_NO_RT
