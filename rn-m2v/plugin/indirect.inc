// Command handles retain their parent. Buffer references follow Metal's explicit
// useResource/useHeap contract. Retain bound pipeline wrappers for sampler slots.
@interface RNM2VIndirectBuffer : RNM2VRecordStorage <MTLIndirectCommandBuffer>
@property(nonatomic) rn_m2v_icb *handle;
@property(nonatomic) NSUInteger size;
@property(nonatomic,strong) NSMutableDictionary<NSNumber *,id> *states;
- (NSArray *)pipelines;
- (void)replaceRange:(NSRange)dest from:(RNM2VIndirectBuffer *)source start:(NSUInteger)start;
@end
@interface RNM2VIndirectCommand : NSObject <MTLIndirectComputeCommand, MTLIndirectRenderCommand>
@property(nonatomic,strong) RNM2VIndirectBuffer *parent;
@property(nonatomic) NSUInteger slot;
@property(nonatomic) BOOL compute;
- (void)encode:(rn_m2v_icb_record)r;
@end

@implementation RNM2VIndirectBuffer
- (instancetype)init { if ((self=[super init])) _states=[NSMutableDictionary dictionary]; return self; }
- (void)dealloc { rn_m2v_icb_free(_handle); }
- (MTLResourceID)gpuResourceID { return (MTLResourceID){rn_m2v_icb_id(_handle)}; }
- (NSArray *)pipelines { @synchronized(self) { return _states.allValues; } }
// Preserve the sampler leases of CPU-bound pipeline states after a blit.
// Snapshot the source first because the two ranges may overlap.
- (void)replaceRange:(NSRange)dest from:(RNM2VIndirectBuffer *)source start:(NSUInteger)start {
    NSDictionary *snapshot=nil;
    if (source) { @synchronized(source) { snapshot=[source.states copy]; } }
    @synchronized(self) {
        for (NSNumber *index in _states.allKeys)
            if (NSLocationInRange(index.unsignedIntegerValue,dest)) [_states removeObjectForKey:index];
        for (NSNumber *index in snapshot) {
            NSUInteger i=index.unsignedIntegerValue;
            if (i>=start && i-start<dest.length) _states[@(dest.location+(i-start))]=snapshot[index];
        }
    }
}
- (void)resetWithRange:(NSRange)range {
    @synchronized(self) {
        if (rn_m2v_icb_reset(_handle,range.location,range.length,g_err,sizeof(g_err))) {
            rn_invalid(@(g_err)); return;
        }
        for (NSNumber *index in _states.allKeys)
            if (NSLocationInRange(index.unsignedIntegerValue,range)) [_states removeObjectForKey:index];
    }
}
- (id)command:(NSUInteger)i compute:(BOOL)compute {
    if (i>=_size) { rn_invalid(@"command index past end"); return nil; }
    RNM2VIndirectCommand *c=[RNM2VIndirectCommand new];
    c.parent=self; c.slot=i; c.compute=compute;
    [c encode:(rn_m2v_icb_record){.op=RN_ICB_CHECK}];
    return c;
}
- (id<MTLIndirectRenderCommand>)indirectRenderCommandAtIndex:(NSUInteger)i { return [self command:i compute:NO]; }
- (id<MTLIndirectComputeCommand>)indirectComputeCommandAtIndex:(NSUInteger)i { return [self command:i compute:YES]; }
@end

@implementation RNM2VIndirectCommand
- (void)encode:(rn_m2v_icb_record)r {
    if (rn_m2v_icb_encode(_parent.handle,_compute,_slot,&r,g_err,sizeof(g_err))) rn_invalid(@(g_err));
}
- (rn_m2v_buffer *)buffer:(id)b {
    if (b && (![b isKindOfClass:RedNaviM2VBuffer.class] || [b device]!=_parent.device))
        rn_invalid(@"foreign indirect command buffer argument");
    return ((RedNaviM2VBuffer *)b).handle;
}
- (void)reset {
    @synchronized(_parent) {
        [self encode:(rn_m2v_icb_record){.op=RN_ICB_RESET}];
        [_parent.states removeObjectForKey:@(_slot)];
    }
}
- (void)setBarrier { [self encode:(rn_m2v_icb_record){.op=RN_ICB_BARRIER}]; }
- (void)clearBarrier { [self encode:(rn_m2v_icb_record){.op=RN_ICB_CLEAR_BARRIER}]; }
- (void)setRenderPipelineState:(id<MTLRenderPipelineState>)p {
    if (_compute || ![p isKindOfClass:RedNaviM2VRenderState.class] || p.device!=_parent.device)
        rn_invalid(@"invalid indirect render pipeline");
    @synchronized(_parent) {
        [self encode:(rn_m2v_icb_record){.op=RN_ICB_PIPELINE,.render=((RedNaviM2VRenderState *)p).handle}];
        _parent.states[@(_slot)]=p;
    }
}
- (void)setComputePipelineState:(id<MTLComputePipelineState>)p {
    if (!_compute || ![p isKindOfClass:RedNaviM2VComputeState.class] || p.device!=_parent.device)
        rn_invalid(@"invalid indirect compute pipeline");
    @synchronized(_parent) {
        [self encode:(rn_m2v_icb_record){.op=RN_ICB_PIPELINE,.compute=((RedNaviM2VComputeState *)p).handle}];
        _parent.states[@(_slot)]=p;
    }
}
#define RN_INDIRECT_BIND(S) \
- (void)set##S##Buffer:(id<MTLBuffer>)b offset:(NSUInteger)o atIndex:(NSUInteger)i { \
    [self encode:(rn_m2v_icb_record){RN_ICB_BUFFER,{o,i},.buffer=[self buffer:b]}]; \
} \
- (void)set##S##Buffer:(id<MTLBuffer>)b offset:(NSUInteger)o attributeStride:(NSUInteger)s atIndex:(NSUInteger)i { \
    [self encode:(rn_m2v_icb_record){RN_ICB_BUFFER_STRIDE,{o,i,s},.buffer=[self buffer:b]}]; \
}
RN_INDIRECT_BIND(Kernel)
RN_INDIRECT_BIND(Vertex)
#undef RN_INDIRECT_BIND
- (void)setFragmentBuffer:(id<MTLBuffer>)b offset:(NSUInteger)o atIndex:(NSUInteger)i {
    [self encode:(rn_m2v_icb_record){RN_ICB_FRAGMENT,{o,i},.buffer=[self buffer:b]}];
}
- (void)setThreadgroupMemoryLength:(NSUInteger)n atIndex:(NSUInteger)i {
    [self encode:(rn_m2v_icb_record){RN_ICB_MEMORY,{n,i}}];
}
- (void)setImageblockWidth:(NSUInteger)w height:(NSUInteger)h {
    [self encode:(rn_m2v_icb_record){RN_ICB_IMAGE,{w,h}}];
}
- (void)setStageInRegion:(MTLRegion)r {
    [self encode:(rn_m2v_icb_record){RN_ICB_REGION,{r.origin.x,r.origin.y,r.origin.z,r.size.width,r.size.height,r.size.depth}}];
}
- (void)concurrentDispatchThreadgroups:(MTLSize)g threadsPerThreadgroup:(MTLSize)t {
    [self encode:(rn_m2v_icb_record){RN_ICB_GROUPS,{g.width,g.height,g.depth,t.width,t.height,t.depth}}];
}
- (void)concurrentDispatchThreads:(MTLSize)g threadsPerThreadgroup:(MTLSize)t {
    [self encode:(rn_m2v_icb_record){RN_ICB_THREADS,{g.width,g.height,g.depth,t.width,t.height,t.depth}}];
}
- (void)drawPrimitives:(MTLPrimitiveType)ty vertexStart:(NSUInteger)first vertexCount:(NSUInteger)n
    instanceCount:(NSUInteger)instances baseInstance:(NSUInteger)base {
    [self encode:(rn_m2v_icb_record){RN_ICB_DRAW,{ty,first,n,instances,base}}];
}
- (void)drawIndexedPrimitives:(MTLPrimitiveType)ty indexCount:(NSUInteger)n indexType:(MTLIndexType)type
    indexBuffer:(id<MTLBuffer>)b indexBufferOffset:(NSUInteger)o instanceCount:(NSUInteger)instances
    baseVertex:(NSInteger)v baseInstance:(NSUInteger)base {
    [self encode:(rn_m2v_icb_record){RN_ICB_INDEXED,{ty,n,type,o,instances,base},v,[self buffer:b]}];
}
- (void)drawPatches:(NSUInteger)n patchStart:(NSUInteger)start patchCount:(NSUInteger)count
    patchIndexBuffer:(id<MTLBuffer>)p patchIndexBufferOffset:(NSUInteger)po instanceCount:(NSUInteger)instances
    baseInstance:(NSUInteger)base tessellationFactorBuffer:(id<MTLBuffer>)b tessellationFactorBufferOffset:(NSUInteger)o
    tessellationFactorBufferInstanceStride:(NSUInteger)s {
    rn_m2v_patches patch={n,start,count,instances,base,[self buffer:p],.patch_offset=po};
    [self encode:(rn_m2v_icb_record){RN_ICB_PATCHES,{o,s},.buffer=[self buffer:b],.patches=&patch}];
}
- (void)drawIndexedPatches:(NSUInteger)n patchStart:(NSUInteger)start patchCount:(NSUInteger)count
    patchIndexBuffer:(id<MTLBuffer>)p patchIndexBufferOffset:(NSUInteger)po
    controlPointIndexBuffer:(id<MTLBuffer>)c controlPointIndexBufferOffset:(NSUInteger)co
    instanceCount:(NSUInteger)instances baseInstance:(NSUInteger)base tessellationFactorBuffer:(id<MTLBuffer>)b
    tessellationFactorBufferOffset:(NSUInteger)o tessellationFactorBufferInstanceStride:(NSUInteger)s {
    rn_m2v_patches patch={n,start,count,instances,base,[self buffer:p],[self buffer:c],.patch_offset=po,.control_offset=co};
    [self encode:(rn_m2v_icb_record){RN_ICB_INDEXED_PATCHES,{o,s},.buffer=[self buffer:b],.patches=&patch}];
}
// This runtime only supports inherited raster state in ICBs and no mesh ICBs.
- (void)setDepthStencilState:(id<MTLDepthStencilState>)d { rn_invalid(@"ICB requires inherited depth state"); }
- (void)setDepthBias:(float)d slopeScale:(float)s clamp:(float)c { rn_invalid(@"ICB requires inherited depth bias"); }
- (void)setDepthClipMode:(MTLDepthClipMode)m { rn_invalid(@"ICB requires inherited clip mode"); }
- (void)setCullMode:(MTLCullMode)m { rn_invalid(@"ICB requires inherited culling"); }
- (void)setFrontFacingWinding:(MTLWinding)w { rn_invalid(@"ICB requires inherited winding"); }
- (void)setTriangleFillMode:(MTLTriangleFillMode)m { rn_invalid(@"ICB requires inherited fill mode"); }
- (void)setObjectThreadgroupMemoryLength:(NSUInteger)n atIndex:(NSUInteger)i { rn_invalid(@"mesh ICB unavailable"); }
- (void)setObjectBuffer:(id<MTLBuffer>)b offset:(NSUInteger)o atIndex:(NSUInteger)i { rn_invalid(@"mesh ICB unavailable"); }
- (void)setMeshBuffer:(id<MTLBuffer>)b offset:(NSUInteger)o atIndex:(NSUInteger)i { rn_invalid(@"mesh ICB unavailable"); }
- (void)drawMeshThreadgroups:(MTLSize)g threadsPerObjectThreadgroup:(MTLSize)o threadsPerMeshThreadgroup:(MTLSize)m { rn_invalid(@"mesh ICB unavailable"); }
- (void)drawMeshThreads:(MTLSize)g threadsPerObjectThreadgroup:(MTLSize)o threadsPerMeshThreadgroup:(MTLSize)m { rn_invalid(@"mesh ICB unavailable"); }
@end

static void rn_indirect(RedNaviM2VCommandBuffer *cmd, uint32_t op, id src, NSRange r, id dst, id range, NSUInteger off) {
    if (!cmd || cmd.error || cmd.committed) return;
    if (![src isKindOfClass:RNM2VIndirectBuffer.class] || [src device]!=cmd.queue.device ||
        (op==RN_ICB_BLIT_COPY && (![dst isKindOfClass:RNM2VIndirectBuffer.class] || [dst device]!=cmd.queue.device)) ||
        (op==RN_ICB_EXECUTE_RANGE && (![range isKindOfClass:RedNaviM2VBuffer.class] || [range device]!=cmd.queue.device))) {
        [cmd recordFailure:@"foreign or missing indirect command storage"]; return;
    }
    RNM2VIndirectBuffer *s=src,*d=dst;
    [cmd rnHold:s];
    for (id state in s.pipelines) [cmd rnHold:state];
    if (d) {
        [cmd rnHold:d];
        if (d!=s) for (id state in d.pipelines) [cmd rnHold:state];
    }
    if (range) [cmd rnHold:range];
    if (rn_m2v_icb_commands(cmd.handle,op,s.handle,r.location,r.length,d.handle,((RedNaviM2VBuffer *)range).handle,off,g_err,sizeof(g_err)))
        [cmd recordFailure:@(g_err)];
    else if (op==RN_ICB_BLIT_COPY)
        [d replaceRange:NSMakeRange(off,r.length) from:s start:r.location];
    else if (op==RN_ICB_BLIT_RESET)
        [s replaceRange:r from:nil start:0];
}
