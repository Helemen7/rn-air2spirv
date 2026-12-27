- (id)functionHandleWithFunction:(id<MTLFunction>)fn stage:(MTLRenderStages)s { return rn_function(self,s,fn); }
- (id)functionHandleWithName:(NSString *)name stage:(MTLRenderStages)s {
    for (id<MTLFunction> f in _linked[@(s)]) if ([f.name isEqualToString:name]) return rn_function(self,s,f);
    return nil;
}
- (id)functionHandleWithBinaryFunction:(id<MTL4BinaryFunction>)f stage:(MTLRenderStages)s {
    // Metal 4 binary functions require a compiler-owned identity, not just a matching name.
    return [f isKindOfClass:RedNaviM2VFunction.class] ? rn_function(self,s,f) : nil;
}
- (id)newVisibleFunctionTableWithDescriptor:(MTLVisibleFunctionTableDescriptor *)d stage:(MTLRenderStages)s {
    return rn_table(self,s,d);
}
- (id)newIntersectionFunctionTableWithDescriptor:(MTLIntersectionFunctionTableDescriptor *)d stage:(MTLRenderStages)s { return nil; }
- (id)newRenderPipelineDescriptorForSpecialization { return nil; }
- (id)newRenderPipelineStateWithBinaryFunctions:(MTL4RenderPipelineBinaryFunctionsDescriptor *)desc error:(NSError **)error {
    return rn_pipeline_error(error,@"Metal 4 binary linking is unavailable");
}
- (id)newRenderPipelineStateWithAdditionalBinaryFunctions:(MTLRenderPipelineFunctionsDescriptor *)d error:(NSError **)error {
    rn_m2v_links links[2]={0};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep=[NSMutableArray array];
    if (!d || d.tileAdditionalBinaryFunctions.count ||
        !rn_pack_lists(nil,nil,d.vertexAdditionalBinaryFunctions,&links[0],keep) ||
        !rn_pack_lists(nil,nil,d.fragmentAdditionalBinaryFunctions,&links[1],keep))
        return rn_pipeline_error(error,@"invalid vertex or fragment additions");
    rn_m2v_render *state=NULL;
    if (rn_m2v_add_render([(RedNaviM2VDevice *)self.device rnHandle],_handle,links,&state,g_err,sizeof(g_err)))
        return rn_pipeline_error(error,@(g_err));
    RedNaviM2VRenderState *obj=[RedNaviM2VRenderState new];
    obj.handle=state; obj.device=self.device; obj.label=self.label;
    obj.linked=@{@(MTLRenderStageVertex):[(_linked[@(MTLRenderStageVertex)] ?: @[]) arrayByAddingObjectsFromArray:d.vertexAdditionalBinaryFunctions ?: @[]],
        @(MTLRenderStageFragment):[(_linked[@(MTLRenderStageFragment)] ?: @[]) arrayByAddingObjectsFromArray:d.fragmentAdditionalBinaryFunctions ?: @[]]};
    return obj;
}
