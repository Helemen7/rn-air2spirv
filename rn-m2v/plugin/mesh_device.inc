- (id)newRenderPipelineStateWithMeshDescriptor:(MTLMeshRenderPipelineDescriptor *)d
    options:(MTLPipelineOption)opts reflection:(MTLAutoreleasedRenderPipelineReflection *)reflection error:(NSError **)error {
    if (reflection) *reflection = nil;
    if (!d.meshFunction || d.maxTotalThreadsPerObjectThreadgroup > UINT32_MAX ||
        d.maxTotalThreadsPerMeshThreadgroup > UINT32_MAX || d.maxTotalThreadgroupsPerMeshGrid > UINT32_MAX ||
        d.payloadMemoryLength > UINT32_MAX || d.maxVertexAmplificationCount > UINT32_MAX || d.rasterSampleCount > UINT32_MAX)
        return rn_pipeline_error(error, @"invalid mesh descriptor");
    rn_m2v_mesh m = {0};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep = [NSMutableArray array];
    if (!rn_pack_fn(d.meshFunction, &m.mesh, keep) || !rn_pack_fn(d.objectFunction, &m.object, keep) ||
        !rn_pack_fn(d.fragmentFunction, &m.fragment, keep) ||
        !rn_pack_links(d.objectLinkedFunctions, &m.links[0], keep) ||
        !rn_pack_links(d.meshLinkedFunctions, &m.links[1], keep) ||
        !rn_pack_links(d.fragmentLinkedFunctions, &m.links[2], keep) ||
        !rn_dims(d.requiredThreadsPerObjectThreadgroup, m.object_threads) ||
        !rn_dims(d.requiredThreadsPerMeshThreadgroup, m.mesh_threads))
        return rn_pipeline_error(error, @"invalid mesh stage, function group or threadgroup dimensions");
    for (NSUInteger i=0; i<8; i++)
        if (d.colorAttachments[i].pixelFormat) pack_color(d.colorAttachments[i], &m.colors[i]);
    m.flags = (d.alphaToCoverageEnabled ? 1 : 0) | (d.alphaToOneEnabled ? 2 : 0) |
              (d.rasterizationEnabled ? 0 : 4) | (d.supportIndirectCommandBuffers ? 8 : 0) |
              (d.objectThreadgroupSizeIsMultipleOfThreadExecutionWidth ? 16 : 0) |
              (d.meshThreadgroupSizeIsMultipleOfThreadExecutionWidth ? 32 : 0);
    m.depth = d.depthAttachmentPixelFormat; m.stencil = d.stencilAttachmentPixelFormat;
    m.samples = d.rasterSampleCount; m.max_object = d.maxTotalThreadsPerObjectThreadgroup;
    m.max_mesh = d.maxTotalThreadsPerMeshThreadgroup; m.max_groups = d.maxTotalThreadgroupsPerMeshGrid;
    m.payload = d.payloadMemoryLength; m.amplification = d.maxVertexAmplificationCount;
    if (!(opts & (MTLPipelineOptionBindingInfo | MTLPipelineOptionBufferTypeInfo))) reflection=NULL;
    __attribute__((objc_precise_lifetime)) NSArray *lanes=reflection ? rn_sink(&m.reflection) : nil;
    rn_m2v_render *state = NULL;
    if (rn_m2v_mesh_pipeline(self.rnHandle, &m, &state, g_err, sizeof(g_err)))
        return rn_pipeline_error(error, @(g_err));
    RedNaviM2VRenderState *out = [RedNaviM2VRenderState new];
    if (reflection) *reflection=rn_render_info(lanes,nil,d.fragmentFunction,d.objectFunction,d.meshFunction);
    out.handle = state; out.device = self; out.label = d.label;
    out.linked = @{@(MTLRenderStageObject):rn_callable(d.objectLinkedFunctions),
                   @(MTLRenderStageMesh):rn_callable(d.meshLinkedFunctions),
                   @(MTLRenderStageFragment):rn_callable(d.fragmentLinkedFunctions)};
    return out;
}
- (void)newRenderPipelineStateWithMeshDescriptor:(MTLMeshRenderPipelineDescriptor *)d
    options:(MTLPipelineOption)opts completionHandler:(MTLNewRenderPipelineStateWithReflectionCompletionHandler)handler {
    if (!handler) return;
    MTLMeshRenderPipelineDescriptor *copy = [d copy];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSError *error = nil;
        MTLRenderPipelineReflection *reflection=nil;
        id state = [self newRenderPipelineStateWithMeshDescriptor:copy options:opts reflection:&reflection error:&error];
        handler(state, reflection, error);
    });
}
- (BOOL)supportsRaytracing { return NO; }
- (BOOL)supportsRaytracingFromRender { return NO; }
- (BOOL)supportsVertexAmplificationCount:(NSUInteger)count { return count == 1; }
- (id)newRenderPipelineStateWithTileDescriptor:(MTLTileRenderPipelineDescriptor *)d options:(MTLPipelineOption)opts
    reflection:(MTLAutoreleasedRenderPipelineReflection *)reflection error:(NSError **)error {
    if (reflection) *reflection = nil;
    return rn_pipeline_error(error, @"tile execution unavailable in this runtime");
}
- (void)newRenderPipelineStateWithTileDescriptor:(MTLTileRenderPipelineDescriptor *)d options:(MTLPipelineOption)opts
    completionHandler:(MTLNewRenderPipelineStateWithReflectionCompletionHandler)handler {
    NSError *error = nil;
    id state = [self newRenderPipelineStateWithTileDescriptor:d options:opts reflection:NULL error:&error];
    if (handler) handler(state,nil,error);
}
