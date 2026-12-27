// RADV owns physical residency. Snapshot committed allocations for lifetime and
// declare indirect access to every compute/render encoder through the runtime.
@implementation RNM2VResidencySet {
    NSMutableSet *_pending;
    NSArray *_committed;
    uint64_t _bytes;
    NSUInteger _requests;
}
- (instancetype)init {
    if ((self=[super init])) { _pending=[NSMutableSet set]; _committed=@[]; }
    return self;
}
- (void)addAllocation:(id<MTLAllocation>)v {
    if (!v || ![v respondsToSelector:@selector(device)] || [(id)v device]!=_device) {
        rn_invalid(@"foreign residency allocation");return;
    }
    @synchronized(self) { [_pending addObject:v]; }
}
- (void)removeAllocation:(id<MTLAllocation>)v { @synchronized(self) { [_pending removeObject:v]; } }
- (void)addAllocations:(const id<MTLAllocation> [])v count:(NSUInteger)n {
    for (NSUInteger j=0;j<n;j++) [self addAllocation:v[j]];
}
- (void)removeAllocations:(const id<MTLAllocation> [])v count:(NSUInteger)n {
    for (NSUInteger j=0;j<n;j++) [self removeAllocation:v[j]];
}
- (void)removeAllAllocations { @synchronized(self) { [_pending removeAllObjects]; } }
- (BOOL)containsAllocation:(id<MTLAllocation>)v { @synchronized(self) { return [_pending containsObject:v]; } }
- (NSUInteger)allocationCount { @synchronized(self) { return _pending.count; } }
- (NSArray *)allAllocations { @synchronized(self) { return _pending.allObjects; } }
- (NSArray *)rnCommitted { @synchronized(self) { return _committed; } }
- (uint64_t)allocatedSize { @synchronized(self) { return _bytes; } }
- (void)commit {
    @synchronized(self) {
        _committed=_pending.allObjects; _bytes=0;
        for (id<MTLAllocation> v in _committed) _bytes+=v.allocatedSize;
    }
}
- (void)requestResidency { @synchronized(self) { _requests++; } }
- (void)endResidency { @synchronized(self) { if (_requests) _requests--; } }
@end

void rn_declare(RedNaviM2VCommandBuffer *cmd,id v,NSUInteger usage) {
    if (!cmd || cmd.error || cmd.committed) return;
    if (!v || ![v respondsToSelector:@selector(device)] || [v device]!=cmd.queue.device || usage>7) {
        [cmd recordFailure:@"invalid resource declaration"];return;
    }
    [cmd rnHold:v];
    if ([v isKindOfClass:RedNaviM2VHeap.class]) {
        RedNaviM2VHeap *heap=v;
        for (id r in heap.rnResources) [cmd rnHold:r];
        if (rn_m2v_use_heap(cmd.handle,heap.handle,g_err,sizeof(g_err))) [cmd recordFailure:@(g_err)];
        return;
    }
    if ([v isKindOfClass:RNM2VTable.class] || [v isKindOfClass:RedNaviM2VComputeState.class] ||
        [v isKindOfClass:RedNaviM2VRenderState.class]) return;
    RedNaviM2VTexture *t=[v isKindOfClass:RedNaviM2VTexture.class] ? v : nil;
    rn_m2v_buffer *b=[v isKindOfClass:RedNaviM2VBuffer.class] ? ((RedNaviM2VBuffer *)v).handle : NULL;
    rn_m2v_icb *i=[v isKindOfClass:RNM2VIndirectBuffer.class] ? ((RNM2VIndirectBuffer *)v).handle : NULL;
    if (rn_m2v_use_resource(cmd.handle,b,t.handle,i,(uint32_t)usage,g_err,sizeof(g_err))) [cmd recordFailure:@(g_err)];
    else if (t.iosurface && (usage & MTLResourceUsageWrite)) [cmd.frame writeSurface:t.iosurface store:YES];
}
