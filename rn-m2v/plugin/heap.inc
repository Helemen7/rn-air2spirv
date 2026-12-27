// One runtime memory block per heap. Automatic placement searches the free gaps
// between live allocations. The command buffer holds its resources through retirement.
@implementation RedNaviM2VHeap {
    MTLPurgeableState _purgeableState;
    uint64_t _traceID;
    NSMapTable<id,NSValue *> *_ranges;
}
- (instancetype)init {
    if ((self = [super init])) {
        _storageMode=MTLStorageModePrivate; _hazardTrackingMode=MTLHazardTrackingModeTracked;
        _purgeableState=MTLPurgeableStateNonVolatile; _traceID=rn_next_trace_id();
        _ranges=[NSMapTable weakToStrongObjectsMapTable];
    }
    return self;
}
- (void)dealloc { rn_m2v_heap_free(_handle); }
- (uint64_t)globalTraceObjectID { return _traceID; }
- (uint64_t)uniqueIdentifier { return _traceID; }
- (uint64_t)gpuAddress { return 0; }
- (NSArray *)rnResources { @synchronized(self) { return _ranges.keyEnumerator.allObjects; } }
- (NSArray<NSValue *> *)rnRanges {
    NSMutableArray *ranges=[NSMutableArray array];
    for (id<MTLResource> resource in _ranges.keyEnumerator) {
        if (!resource.isAliasable) [ranges addObject:[_ranges objectForKey:resource]];
    }
    return [ranges sortedArrayUsingComparator:^NSComparisonResult(NSValue *a,NSValue *b){
        NSUInteger x=a.rangeValue.location,y=b.rangeValue.location;
        return x<y ? NSOrderedAscending : x>y ? NSOrderedDescending : NSOrderedSame;
    }];
}
- (NSRange)rnGap:(NSUInteger)bytes alignment:(NSUInteger)align {
    if (!align) align=1;
    NSUInteger pos=0;
    NSRange best=NSMakeRange(NSNotFound,0);
    for (NSValue *v in [[self rnRanges] arrayByAddingObject:[NSValue valueWithRange:NSMakeRange(_size,0)]]) {
        NSRange r=v.rangeValue;
        NSUInteger padding=pos%align ? align-pos%align : 0;
        if (pos<=r.location && padding<=r.location-pos) {
            NSUInteger n=r.location-pos-padding;
            if (bytes && n>=bytes) return NSMakeRange(pos+padding,bytes);
            if (!bytes && n>best.length) best=NSMakeRange(pos+padding,n);
        }
        pos=MAX(pos,NSMaxRange(r));
    }
    return best;
}
- (NSUInteger)rnPlace:(MTLSizeAndAlign)fit automatic:(BOOL)automatic offset:(NSUInteger)o {
    if (!fit.size || !fit.align || fit.size>_size) return NSNotFound;
    if (automatic) return [self rnGap:fit.size alignment:fit.align].location;
    if (_type!=MTLHeapTypePlacement || o%fit.align || o>_size-fit.size) return NSNotFound;
    return o;
}
- (id)rnBuffer:(NSUInteger)n options:(MTLResourceOptions)options offset:(NSUInteger)offset automatic:(BOOL)automatic {
    if (!n || !_handle || ((options & MTLResourceStorageModeMask)>>MTLResourceStorageModeShift)!=_storageMode) return nil;
    @synchronized(self) {
        MTLSizeAndAlign fit=[_device heapBufferSizeAndAlignWithLength:n options:options];
        NSUInteger at=[self rnPlace:fit automatic:automatic offset:offset];
        if (at==NSNotFound) return nil;
        rn_m2v_buffer *b=rn_m2v_heap_buffer([_device rnHandle],_handle,at,n);
        if (!b) return nil;
        RedNaviM2VBuffer *obj=[RedNaviM2VBuffer new];
        obj.handle=b; obj.device=_device; obj.length=n; obj.heap=self; obj.heapOffset=at;
        obj.protectionOptions=_protectionOptions;
        rn_apply_buffer_options(obj,options);
        [_ranges setObject:[NSValue valueWithRange:NSMakeRange(at,fit.size)] forKey:obj];
        return obj;
    }
}
- (id)newBufferWithLength:(NSUInteger)n options:(MTLResourceOptions)opts {
    return [self rnBuffer:n options:opts offset:0 automatic:YES];
}
- (id)newBufferWithLength:(NSUInteger)n options:(MTLResourceOptions)opts offset:(NSUInteger)o {
    return [self rnBuffer:n options:opts offset:o automatic:NO];
}
- (id)rnTexture:(MTLTextureDescriptor *)desc offset:(NSUInteger)offset automatic:(BOOL)automatic {
    rn_m2v_texture_desc raw;
    if (!_handle || !pack_texture_desc(desc,&raw) || desc.storageMode!=_storageMode) return nil;
    @synchronized(self) {
        MTLSizeAndAlign fit=[_device heapTextureSizeAndAlignWithDescriptor:desc];
        NSUInteger at=[self rnPlace:fit automatic:automatic offset:offset];
        if (at==NSNotFound) return nil;
        rn_m2v_texture *t=rn_m2v_heap_texture([_device rnHandle],_handle,at,&raw);
        if (!t) return nil;
        RedNaviM2VTexture *obj=[RedNaviM2VTexture new];
        rn_populate_texture(obj,_device,t,desc);
        obj.heap=self; obj.heapOffset=at; obj.protectionOptions=_protectionOptions;
        [_ranges setObject:[NSValue valueWithRange:NSMakeRange(at,fit.size)] forKey:obj];
        return obj;
    }
}
- (id)newTextureWithDescriptor:(MTLTextureDescriptor *)d { return [self rnTexture:d offset:0 automatic:YES]; }
- (id)newTextureWithDescriptor:(MTLTextureDescriptor *)d offset:(NSUInteger)o { return [self rnTexture:d offset:o automatic:NO]; }
- (NSUInteger)usedSize {
    @synchronized(self) {
        NSUInteger used=0,end=0;
        for (NSValue *v in [self rnRanges]) {
            NSRange r=v.rangeValue;
            if (NSMaxRange(r)>end) {
                used+=NSMaxRange(r)-MAX(r.location,end);
                end=NSMaxRange(r);
            }
        }
        return used;
    }
}
- (NSUInteger)currentAllocatedSize { return _size; }
- (NSUInteger)allocatedSize { return _size; }
- (MTLResourceOptions)resourceOptions {
    return (_storageMode << MTLResourceStorageModeShift) | _cpuCacheMode | (_hazardTrackingMode << MTLResourceHazardTrackingModeShift);
}
- (MTLResourceOptions)unfilteredResourceOptions { return [self resourceOptions]; }
- (NSUInteger)maxAvailableSizeWithAlignment:(NSUInteger)a {
    @synchronized(self) { return [self rnGap:0 alignment:a].length; }
}
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state {
    @synchronized(self) { return rn_update_purgeable(&_purgeableState,state); }
}
// Ray tracing is not advertised by this backend.
- (id)newAccelerationStructureWithDescriptor:(MTLAccelerationStructureDescriptor *)desc { return nil; }
- (id)newAccelerationStructureWithDescriptor:(MTLAccelerationStructureDescriptor *)desc offset:(NSUInteger)off { return nil; }
- (id)newAccelerationStructureWithSize:(NSUInteger)bytes { return nil; }
- (id)newAccelerationStructureWithSize:(NSUInteger)bytes offset:(NSUInteger)off { return nil; }
@end
