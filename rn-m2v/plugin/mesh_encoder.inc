// Included inside the render encoder. Both mesh stages have the same slot API.
#define RN_CHECK_RESOURCE(value, cls) do { if ((value) && (![(id)(value) isKindOfClass:cls.class] || \
    ((cls *)(value)).device != _commands.queue.device)) { [_commands recordFailure:@"foreign render resource"]; return; } } while (0)
#define RN_CHECK_RANGE(r, p) do { if ((r).length && (!(p) || (r).location > UINT32_MAX || \
    (r).length > UINT32_MAX - (r).location)) { [_commands recordFailure:@"invalid binding range"]; return; } } while (0)
#define RN_STAGE_BINDINGS(S, mesh) \
- (void)set##S##Bytes:(const void *)data length:(NSUInteger)n atIndex:(NSUInteger)i { \
    RN_ENCODE(rn_m2v_mesh_bytes(_commands.handle,mesh,data,n,i,g_err,sizeof(g_err))); \
} \
- (void)set##S##Buffer:(id<MTLBuffer>)b offset:(NSUInteger)off atIndex:(NSUInteger)i { \
    RN_CHECK_RESOURCE(b,RedNaviM2VBuffer); \
    RN_ENCODE(rn_m2v_mesh_buffer(_commands.handle,mesh,rn_hold_buffer(_commands,(id)b),off,i,0,g_err,sizeof(g_err))); \
} \
- (void)set##S##BufferOffset:(NSUInteger)off atIndex:(NSUInteger)i { \
    RN_ENCODE(rn_m2v_mesh_buffer(_commands.handle,mesh,NULL,off,i,1,g_err,sizeof(g_err))); \
} \
- (void)set##S##Buffers:(const id<MTLBuffer> [])arr offsets:(const NSUInteger [])off withRange:(NSRange)r { \
    RN_CHECK_RANGE(r,arr); RN_CHECK_RANGE(r,off); \
    for (NSUInteger i=0; i<r.length && !_commands.error; i++) [self set##S##Buffer:arr[i] offset:off[i] atIndex:r.location+i]; \
} \
- (void)set##S##Texture:(id<MTLTexture>)t atIndex:(NSUInteger)i { \
    RN_CHECK_RESOURCE(t,RedNaviM2VTexture); \
    RN_ENCODE(rn_m2v_mesh_texture(_commands.handle,mesh,rn_hold_texture(_commands,(id)t),i,g_err,sizeof(g_err))); \
} \
- (void)set##S##Textures:(const id<MTLTexture> [])arr withRange:(NSRange)r { \
    RN_CHECK_RANGE(r,arr); \
    for (NSUInteger i=0; i<r.length && !_commands.error; i++) [self set##S##Texture:arr[i] atIndex:r.location+i]; \
} \
- (void)set##S##SamplerState:(id<MTLSamplerState>)s atIndex:(NSUInteger)i { \
    RN_CHECK_RESOURCE(s,RedNaviM2VSampler); \
    RN_ENCODE(rn_m2v_mesh_sampler(_commands.handle,mesh,((RedNaviM2VSampler *)s).handle,i,0,0,0,g_err,sizeof(g_err))); \
} \
- (void)set##S##SamplerState:(id<MTLSamplerState>)s lodMinClamp:(float)lo lodMaxClamp:(float)hi atIndex:(NSUInteger)i { \
    RN_CHECK_RESOURCE(s,RedNaviM2VSampler); \
    RN_ENCODE(rn_m2v_mesh_sampler(_commands.handle,mesh,((RedNaviM2VSampler *)s).handle,i,1,lo,hi,g_err,sizeof(g_err))); \
} \
- (void)set##S##SamplerStates:(const id<MTLSamplerState> [])arr withRange:(NSRange)r { \
    RN_CHECK_RANGE(r,arr); \
    for (NSUInteger i=0; i<r.length && !_commands.error; i++) [self set##S##SamplerState:arr[i] atIndex:r.location+i]; \
} \
- (void)set##S##SamplerStates:(const id<MTLSamplerState> [])arr lodMinClamps:(const float [])lo lodMaxClamps:(const float [])hi withRange:(NSRange)r { \
    RN_CHECK_RANGE(r,arr); RN_CHECK_RANGE(r,lo); RN_CHECK_RANGE(r,hi); \
    for (NSUInteger i=0; i<r.length && !_commands.error; i++) [self set##S##SamplerState:arr[i] lodMinClamp:lo[i] lodMaxClamp:hi[i] atIndex:r.location+i]; \
}
RN_STAGE_BINDINGS(Object,0)
RN_STAGE_BINDINGS(Mesh,1)
#undef RN_STAGE_BINDINGS

- (void)setObjectThreadgroupMemoryLength:(NSUInteger)n atIndex:(NSUInteger)i {
    RN_ENCODE(rn_m2v_object_memory(_commands.handle,n,i,g_err,sizeof(g_err)));
}
#define RN_GRID(s) {(s).width,(s).height,(s).depth}
- (void)drawMeshThreadgroups:(MTLSize)g threadsPerObjectThreadgroup:(MTLSize)o threadsPerMeshThreadgroup:(MTLSize)m {
    rn_m2v_mesh_sizes sizes = {RN_GRID(g),RN_GRID(o),RN_GRID(m)};
    RN_ENCODE(rn_m2v_mesh_draw(_commands.handle,0,&sizes,NULL,0,g_err,sizeof(g_err)));
}
- (void)drawMeshThreads:(MTLSize)g threadsPerObjectThreadgroup:(MTLSize)o threadsPerMeshThreadgroup:(MTLSize)m {
    rn_m2v_mesh_sizes sizes = {RN_GRID(g),RN_GRID(o),RN_GRID(m)};
    RN_ENCODE(rn_m2v_mesh_draw(_commands.handle,1,&sizes,NULL,0,g_err,sizeof(g_err)));
}
- (void)drawMeshThreadgroupsWithIndirectBuffer:(id<MTLBuffer>)b indirectBufferOffset:(NSUInteger)off
    threadsPerObjectThreadgroup:(MTLSize)o threadsPerMeshThreadgroup:(MTLSize)m {
    RN_CHECK_RESOURCE(b,RedNaviM2VBuffer);
    rn_m2v_mesh_sizes sizes = {{0},RN_GRID(o),RN_GRID(m)};
    RN_ENCODE(rn_m2v_mesh_draw(_commands.handle,2,&sizes,rn_hold_buffer(_commands,(id)b),off,g_err,sizeof(g_err)));
}
#undef RN_GRID

- (void)setTessellationFactorBuffer:(id<MTLBuffer>)b offset:(NSUInteger)off instanceStride:(NSUInteger)stride {
    RN_CHECK_RESOURCE(b,RedNaviM2VBuffer);
    RN_ENCODE(rn_m2v_tess_buffer(_commands.handle,rn_hold_buffer(_commands,(id)b),off,stride,g_err,sizeof(g_err)));
}
- (void)setTessellationFactorScale:(float)s {
    RN_ENCODE(rn_m2v_tess_scale(_commands.handle,s,g_err,sizeof(g_err)));
}
- (void)rnPatches:(rn_m2v_patches)d index:(id)p control:(id)c indirect:(id)b {
    RN_CHECK_RESOURCE(p,RedNaviM2VBuffer); RN_CHECK_RESOURCE(c,RedNaviM2VBuffer); RN_CHECK_RESOURCE(b,RedNaviM2VBuffer);
    d.patch = rn_hold_buffer(_commands,(id)p);
    d.control = rn_hold_buffer(_commands,(id)c);
    d.indirect = rn_hold_buffer(_commands,(id)b);
    RN_ENCODE(rn_m2v_patch_draw(_commands.handle,&d,g_err,sizeof(g_err)));
}
- (void)drawPatches:(NSUInteger)n patchStart:(NSUInteger)start patchCount:(NSUInteger)count patchIndexBuffer:(id<MTLBuffer>)p
    patchIndexBufferOffset:(NSUInteger)po instanceCount:(NSUInteger)instances baseInstance:(NSUInteger)base {
    rn_m2v_patches d = {n,start,count,instances,base,.patch_offset=po};
    [self rnPatches:d index:p control:nil indirect:nil];
}
- (void)drawPatches:(NSUInteger)n patchIndexBuffer:(id<MTLBuffer>)p patchIndexBufferOffset:(NSUInteger)po
    indirectBuffer:(id<MTLBuffer>)b indirectBufferOffset:(NSUInteger)bo {
    if (!b) { [_commands recordFailure:@"missing patch draw arguments"]; return; }
    rn_m2v_patches d = {.points=n,.patch_offset=po,.indirect_offset=bo};
    [self rnPatches:d index:p control:nil indirect:b];
}
- (void)drawIndexedPatches:(NSUInteger)n patchStart:(NSUInteger)start patchCount:(NSUInteger)count patchIndexBuffer:(id<MTLBuffer>)p
    patchIndexBufferOffset:(NSUInteger)po controlPointIndexBuffer:(id<MTLBuffer>)c controlPointIndexBufferOffset:(NSUInteger)co
    instanceCount:(NSUInteger)instances baseInstance:(NSUInteger)base {
    if (!c) { [_commands recordFailure:@"missing control point indices"]; return; }
    rn_m2v_patches d = {n,start,count,instances,base,.patch_offset=po,.control_offset=co};
    [self rnPatches:d index:p control:c indirect:nil];
}
- (void)drawIndexedPatches:(NSUInteger)n patchIndexBuffer:(id<MTLBuffer>)p patchIndexBufferOffset:(NSUInteger)po
    controlPointIndexBuffer:(id<MTLBuffer>)c controlPointIndexBufferOffset:(NSUInteger)co
    indirectBuffer:(id<MTLBuffer>)b indirectBufferOffset:(NSUInteger)bo {
    if (!c || !b) { [_commands recordFailure:@"missing indexed patch arguments"]; return; }
    rn_m2v_patches d = {.points=n,.patch_offset=po,.control_offset=co,.indirect_offset=bo};
    [self rnPatches:d index:p control:c indirect:b];
}
#undef RN_CHECK_RESOURCE
#undef RN_CHECK_RANGE

#define RN_TABLE_METHODS(S,stage) \
- (void)set##S##VisibleFunctionTable:(id<MTLVisibleFunctionTable>)t atBufferIndex:(NSUInteger)i { \
    RN_ENCODE(rn_bind_table(_commands,t,stage,i)); \
} \
- (void)set##S##VisibleFunctionTables:(const id<MTLVisibleFunctionTable> [])t withBufferRange:(NSRange)r { \
    if (r.length && (!t || r.location>UINT32_MAX || r.length>UINT32_MAX-r.location)) { [_commands recordFailure:@"invalid table range"];return; } \
    for(NSUInteger j=0;j<r.length && !_commands.error;j++) [self set##S##VisibleFunctionTable:t[j] atBufferIndex:r.location+j]; \
}
RN_TABLE_METHODS(Vertex,MTLRenderStageVertex)
RN_TABLE_METHODS(Fragment,MTLRenderStageFragment)
#undef RN_TABLE_METHODS
