// Called on both the standalone wrapper and the registered MTLIOAccelDevice.
// Object construction must stay in the same runtime as the command queue.
- (NSUInteger)currentAllocatedSize {
    return rn_m2v_allocated_bytes(self.rnHandle);
}
- (id)newSharedTextureWithDescriptor:(MTLTextureDescriptor *)descriptor { return nil; }
- (id)newSharedTextureWithHandle:(MTLSharedTextureHandle *)handle { return nil; }
- (id)newBufferWithLength:(NSUInteger)length options:(MTLResourceOptions)options
    placementSparsePageSize:(MTLSparsePageSize)page { return nil; }
- (id)newRasterizationRateMapWithDescriptor:(MTLRasterizationRateMapDescriptor *)descriptor { return nil; }
- (MTLAccelerationStructureSizes)accelerationStructureSizesWithDescriptor:(MTLAccelerationStructureDescriptor *)d {
    return (MTLAccelerationStructureSizes){0};
}
- (MTLSizeAndAlign)heapAccelerationStructureSizeAndAlignWithDescriptor:(MTLAccelerationStructureDescriptor *)d {
    return (MTLSizeAndAlign){0};
}
- (MTLSizeAndAlign)heapAccelerationStructureSizeAndAlignWithSize:(NSUInteger)size {
    return (MTLSizeAndAlign){0};
}
- (id)newAccelerationStructureWithSize:(NSUInteger)size { return nil; }
- (id)newAccelerationStructureWithDescriptor:(MTLAccelerationStructureDescriptor *)d { return nil; }
- (MTLSizeAndAlign)tensorSizeAndAlignWithDescriptor:(MTLTensorDescriptor *)d { return (MTLSizeAndAlign){0}; }
- (id)newTensorWithDescriptor:(MTLTensorDescriptor *)d error:(NSError **)error {
    return rn_pipeline_error(error, @"tensor storage is unavailable");
}
- (id)newDynamicLibrary:(id<MTLLibrary>)library error:(NSError **)error {
    return rn_pipeline_error(error, @"dynamic libraries are unavailable");
}
- (id)newDynamicLibraryWithURL:(NSURL *)url error:(NSError **)error {
    return rn_pipeline_error(error, @"dynamic libraries are unavailable");
}
- (id)newBinaryArchiveWithDescriptor:(MTLBinaryArchiveDescriptor *)d error:(NSError **)error {
    return rn_pipeline_error(error, @"Metal binary archives are unavailable");
}
- (id)newLibraryWithStitchedDescriptor:(MTLStitchedLibraryDescriptor *)d error:(NSError **)error {
    return rn_compile_graph((id)self, d, error);
}
- (void)newLibraryWithStitchedDescriptor:(MTLStitchedLibraryDescriptor *)d
    completionHandler:(MTLNewLibraryCompletionHandler)handler {
    if (!handler) return;
    MTLStitchedLibraryDescriptor *snapshot = [d isKindOfClass:MTLStitchedLibraryDescriptor.class] ? [d copy] : nil;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ @autoreleasepool {
        NSError *error = nil;
        id library = [self newLibraryWithStitchedDescriptor:snapshot error:&error];
        handler(library, error);
    }});
}
- (id)newLogStateWithDescriptor:(MTLLogStateDescriptor *)d error:(NSError **)error {
    return rn_pipeline_error(error, @"shader logging is unavailable");
}
- (id)newIOCommandQueueWithDescriptor:(MTLIOCommandQueueDescriptor *)descriptor error:(NSError **)error {
    return [[RNM2VIOQueue alloc] initWithDevice:self descriptor:descriptor error:error];
}
- (id)newIOFileHandleWithURL:(NSURL *)url error:(NSError **)error {
    return rn_io_file(self, url, error);
}
- (id)newIOFileHandleWithURL:(NSURL *)url compressionMethod:(MTLIOCompressionMethod)method error:(NSError **)error {
    return rn_io_failure(error, ENOTSUP, @"Compressed Metal I/O is unavailable", NO);
}
- (id)newIOHandleWithURL:(NSURL *)url error:(NSError **)error {
    return [self newIOFileHandleWithURL:url error:error];
}
- (id)newIOHandleWithURL:(NSURL *)url compressionMethod:(MTLIOCompressionMethod)method error:(NSError **)error {
    return [self newIOFileHandleWithURL:url compressionMethod:method error:error];
}

// Pipeline-local handles are exposed by the pipeline state objects only.
- (id)functionHandleWithFunction:(id<MTLFunction>)function { return nil; }
- (id)functionHandleWithBinaryFunction:(id<MTL4BinaryFunction>)function { return nil; }
- (id<MTL4CommandAllocator>)newCommandAllocator {
    return rn4_ready(self) ? [[RNM2V4Allocator alloc] initWithDevice:self label:nil] : nil;
}
- (id<MTL4CommandQueue>)newMTL4CommandQueue { return rn4_queue(self, nil, NULL); }
- (id<MTL4CommandBuffer>)newCommandBuffer {
    return rn4_ready(self) ? [[RNM2V4CommandBuffer alloc] initWithDevice:self] : nil;
}
- (id)newPipelineDataSetSerializerWithDescriptor:(MTL4PipelineDataSetSerializerDescriptor *)d { return nil; }
- (NSUInteger)sizeOfCounterHeapEntry:(MTL4CounterHeapType)type { return 0; }
- (id<MTL4CommandAllocator>)newCommandAllocatorWithDescriptor:(MTL4CommandAllocatorDescriptor *)d error:(NSError **)error {
    if (![d isKindOfClass:MTL4CommandAllocatorDescriptor.class])
        return rn_pipeline_error(error, @"invalid Metal 4 allocator descriptor");
    if (!rn4_ready(self)) return rn_pipeline_error(error, @"Metal 4 requires a live non-FX device");
    return [[RNM2V4Allocator alloc] initWithDevice:self label:d.label] ?:
        rn_pipeline_error(error, @"Metal 4 allocator initialization failed");
}
- (id<MTL4CommandQueue>)newMTL4CommandQueueWithDescriptor:(MTL4CommandQueueDescriptor *)d error:(NSError **)error {
    if (![d isKindOfClass:MTL4CommandQueueDescriptor.class])
        return rn_pipeline_error(error, @"invalid Metal 4 queue descriptor");
    return rn4_queue(self, d, error);
}
- (id<MTL4ArgumentTable>)newArgumentTableWithDescriptor:(MTL4ArgumentTableDescriptor *)d error:(NSError **)error {
    if (![d isKindOfClass:MTL4ArgumentTableDescriptor.class])
        return rn_pipeline_error(error, @"invalid Metal 4 argument table descriptor");
    if (!rn4_ready(self)) return rn_pipeline_error(error, @"Metal 4 requires a live non-FX device");
    return [[RNM2V4Table alloc] initWithDevice:self descriptor:d error:error];
}
- (id)newTextureViewPoolWithDescriptor:(MTLResourceViewPoolDescriptor *)d error:(NSError **)error {
    return rn_pipeline_error(error, @"texture view pools are unavailable");
}
- (id)newCompilerWithDescriptor:(MTL4CompilerDescriptor *)d error:(NSError **)error {
    return rn_pipeline_error(error, @"Metal 4 compilation is unavailable");
}
- (id)newArchiveWithURL:(NSURL *)url error:(NSError **)error {
    return rn_pipeline_error(error, @"Metal 4 archives are unavailable");
}
- (id)newCounterHeapWithDescriptor:(MTL4CounterHeapDescriptor *)d error:(NSError **)error {
    return rn_pipeline_error(error, @"Metal 4 counters are unavailable");
}

// Region conversion is pure integer arithmetic. It does not allocate sparse
// storage or change the device's reported page-size support.
static NSRange rn_region_axis(NSUInteger start, NSUInteger length, NSUInteger unit,
                              BOOL pixels, BOOL outward) {
    if (!unit || length>NSUIntegerMax-start) {
        rn_invalid(@"invalid sparse region extent or tile size");
        return NSMakeRange(0,0);
    }
    NSUInteger end=start+length;
    if (pixels) {
        if (end>NSUIntegerMax/unit) {
            rn_invalid(@"sparse pixel coordinates overflow");
            return NSMakeRange(0,0);
        }
        return NSMakeRange(start*unit,length*unit);
    }
    NSUInteger first=start/unit+(!outward && start%unit!=0);
    NSUInteger last=end/unit+(outward && end%unit!=0);
    return NSMakeRange(first,length && last>first ? last-first : 0);
}
static void rn_regions(const MTLRegion *src, MTLRegion *dst, MTLSize t, NSUInteger count,
                       BOOL pixels, BOOL outward) {
    if (!count) return;
    if (!src || !dst || count>NSUIntegerMax/sizeof(MTLRegion)) {
        rn_invalid(@"invalid sparse region array"); return;
    }
    for (NSUInteger i=0;i<count;i++) {
        const MTLRegion r=src[i];
        NSRange x=rn_region_axis(r.origin.x,r.size.width,t.width,pixels,outward);
        NSRange y=rn_region_axis(r.origin.y,r.size.height,t.height,pixels,outward);
        NSRange z=rn_region_axis(r.origin.z,r.size.depth,t.depth,pixels,outward);
        dst[i]=MTLRegionMake3D(x.location,y.location,z.location,x.length,y.length,z.length);
    }
}
- (void)convertSparsePixelRegions:(const MTLRegion *)p toTileRegions:(MTLRegion *)out
    withTileSize:(MTLSize)t alignmentMode:(MTLSparseTextureRegionAlignmentMode)mode numRegions:(NSUInteger)n {
    if (mode!=MTLSparseTextureRegionAlignmentModeOutward && mode!=MTLSparseTextureRegionAlignmentModeInward) {
        rn_invalid(@"unknown sparse alignment"); return;
    }
    rn_regions(p,out,t,n,NO,mode==MTLSparseTextureRegionAlignmentModeOutward);
}
- (void)convertSparseTileRegions:(const MTLRegion *)p toPixelRegions:(MTLRegion *)out
    withTileSize:(MTLSize)t numRegions:(NSUInteger)n {
    rn_regions(p,out,t,n,YES,NO);
}
