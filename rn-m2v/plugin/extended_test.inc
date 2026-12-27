// An explicit offscreen hardware test, compiled but never run by host checks.
static int extended(id<MTLDevice> device, id<MTLCommandQueue> queue, id<MTLFunction> kernel) {
    NSError *error=nil;
    MTLComputePipelineDescriptor *p=[MTLComputePipelineDescriptor new];
    p.computeFunction=kernel;
    p.supportIndirectCommandBuffers=YES;
    MTLComputePipelineReflection *reflection=nil;
    id<MTLComputePipelineState> state=[device newComputePipelineStateWithDescriptor:p
        options:MTLPipelineOptionBindingInfo reflection:&reflection error:&error];
    if (!state || !state.supportIndirectCommandBuffers || reflection.bindings.count!=2)
        return fail(error.localizedDescription ?: @"ICB pipeline or reflection unavailable");
    MTLSizeAndAlign fit=[device heapBufferSizeAndAlignWithLength:4 options:MTLResourceStorageModeShared];
    if (!fit.size || !fit.align || fit.size>SIZE_MAX/4 || fit.align>SIZE_MAX/4) return fail(@"invalid heap fit");
    NSUInteger step=((fit.size+fit.align-1)/fit.align)*fit.align;
    MTLHeapDescriptor *hd=[MTLHeapDescriptor new];
    hd.storageMode=MTLStorageModeShared; hd.type=MTLHeapTypePlacement;hd.size=step*2;
    id<MTLHeap> heap=[device newHeapWithDescriptor:hd];
    id<MTLBuffer> src=[heap newBufferWithLength:4 options:MTLResourceStorageModeShared offset:0];
    id<MTLBuffer> dst=[heap newBufferWithLength:4 options:MTLResourceStorageModeShared offset:step];
    if (!src.contents || !dst.contents || dst.heapOffset!=step || heap.usedSize!=2*fit.size) return fail(@"heap placement failed");
    if (device.currentAllocatedSize<heap.usedSize) return fail(@"runtime allocation counters missed the heap");
    *(uint32_t *)src.contents=0xFE019ADC;
    *(uint32_t *)dst.contents=0;
    MTLIndirectCommandBufferDescriptor *d=[MTLIndirectCommandBufferDescriptor new];
    d.commandTypes=MTLIndirectCommandTypeConcurrentDispatch;
    d.inheritPipelineState=YES; d.inheritBuffers=YES;
    id<MTLIndirectCommandBuffer> icb=[device newIndirectCommandBufferWithDescriptor:d maxCommandCount:1 options:MTLResourceStorageModePrivate];
    if (!icb) return fail(@"indirect commands unavailable on this device");
    id<MTLIndirectComputeCommand> command=[icb indirectComputeCommandAtIndex:0];
    [command concurrentDispatchThreadgroups:MTLSizeMake(1,1,1) threadsPerThreadgroup:MTLSizeMake(1,1,1)];
    id<MTLResidencySet> set=[device newResidencySetWithDescriptor:[MTLResidencySetDescriptor new] error:&error];
    if (!set) return fail(error.localizedDescription ?: @"residency set creation failed");
    [set addAllocation:heap];[set commit];
    [queue addResidencySet:set];
    id<MTLCommandBuffer> cb=[queue commandBuffer];
    id<MTLComputeCommandEncoder> e=[cb computeCommandEncoderWithDispatchType:MTLDispatchTypeConcurrent];
    [e setComputePipelineState:state];
    [e setBuffer:src offset:0 atIndex:0];[e setBuffer:dst offset:0 atIndex:1];
    [e executeCommandsInBuffer:icb withRange:NSMakeRange(0,1)];
    [e endEncoding];[cb commit];[cb waitUntilCompleted];
    [queue removeResidencySet:set];
    if (cb.status!=MTLCommandBufferStatusCompleted || *(uint32_t *)dst.contents!=0xFE019ADC)
        return fail(cb.error.localizedDescription ?: @"indirect compute word mismatch");
    [icb resetWithRange:NSMakeRange(0,1)];
    puts("extended: heap placement, residency, reflection and indirect compute passed");
    return 0;
}
