- (id<MTLIndirectCommandBuffer>)newIndirectCommandBufferWithDescriptor:(MTLIndirectCommandBufferDescriptor *)d
    maxCommandCount:(NSUInteger)count options:(MTLResourceOptions)options {
    if (!d || !count || d.supportRayTracing || d.supportColorAttachmentMapping ||
        !d.inheritDepthStencilState || !d.inheritDepthBias || !d.inheritDepthClipMode ||
        !d.inheritCullMode || !d.inheritFrontFacingWinding || !d.inheritTriangleFillMode ||
        (d.commandTypes & (MTLIndirectCommandTypeDrawMeshThreads | MTLIndirectCommandTypeDrawMeshThreadgroups))) return nil;
    rn_m2v_icb_desc raw={d.commandTypes,count,d.maxVertexBufferBindCount,d.maxFragmentBufferBindCount,
                         d.maxKernelBufferBindCount,d.maxKernelThreadgroupMemoryBindCount,
                         d.inheritPipelineState,d.inheritBuffers,d.supportDynamicAttributeStride};
    rn_m2v_icb *h=rn_m2v_icb_new(self.rnHandle,&raw,g_err,sizeof(g_err));
    if (!h) return nil;
    RNM2VIndirectBuffer *b=[RNM2VIndirectBuffer new];
    b.handle=h; b.resourceOptions=options; b.device=(id)self; b.size=count;
    b.allocatedSize=rn_m2v_icb_size(h);
    return b;
}
