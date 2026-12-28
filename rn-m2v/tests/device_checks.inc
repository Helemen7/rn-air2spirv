// Loaded in a process denied accelerator access. A non-nil placeholder checks
// refusal before attempting I/O or using an object from a different driver.
static int device_boundaries(id<MTLDevice> dev) {
    CHECK(dev.currentAllocatedSize==0);
    id foreign=[NSObject new];
    NSURL *url=[NSURL fileURLWithPath:@"/invalid/rednavi-host-test"];
    CHECK(![dev newSharedTextureWithDescriptor:[MTLTextureDescriptor new]]);
    CHECK(![dev newSharedTextureWithHandle:foreign]);
    CHECK(![dev newRasterizationRateMapWithDescriptor:foreign]);
    CHECK(![dev newAccelerationStructureWithSize:4096] && ![dev newAccelerationStructureWithDescriptor:foreign]);
    MTLAccelerationStructureSizes sizes=[dev accelerationStructureSizesWithDescriptor:foreign];
    CHECK(!sizes.accelerationStructureSize && !sizes.buildScratchBufferSize && !sizes.refitScratchBufferSize);
    MTLSizeAndAlign fit=[dev heapAccelerationStructureSizeAndAlignWithSize:8];
    CHECK(!fit.size && !fit.align);
    fit=[dev heapAccelerationStructureSizeAndAlignWithDescriptor:foreign];
    CHECK(!fit.size && !fit.align);
    NSError *e=nil;
#define REJECT(call) do { e=nil; CHECK(![dev call error:&e] && e.localizedDescription.length); } while (0)
    REJECT(newIOCommandQueueWithDescriptor:[MTLIOCommandQueueDescriptor new]);
    REJECT(newIOCommandQueueWithDescriptor:foreign);
    REJECT(newIOFileHandleWithURL:foreign);
    REJECT(newIOHandleWithURL:foreign);
    REJECT(newIOHandleWithURL:url);
    REJECT(newIOFileHandleWithURL:url);
    REJECT(newIOHandleWithURL:url compressionMethod:MTLIOCompressionMethodLZ4);
    REJECT(newIOFileHandleWithURL:url compressionMethod:MTLIOCompressionMethodLZ4);
    REJECT(newLogStateWithDescriptor:[MTLLogStateDescriptor new]);
    REJECT(newDynamicLibrary:foreign);
    REJECT(newDynamicLibraryWithURL:url);
    REJECT(newBinaryArchiveWithDescriptor:[MTLBinaryArchiveDescriptor new]);
    REJECT(newLibraryWithStitchedDescriptor:[MTLStitchedLibraryDescriptor new]);
    CHECK([e.domain isEqual:MTLLibraryErrorDomain] && e.code==MTLLibraryErrorUnsupported);
    dispatch_semaphore_t done=dispatch_semaphore_create(0);
    __block BOOL rejected=NO;
    [dev newLibraryWithStitchedDescriptor:[MTLStitchedLibraryDescriptor new] completionHandler:^(id<MTLLibrary> lib,NSError *err) {
        rejected=(!lib && [err.domain isEqual:MTLLibraryErrorDomain] && err.code==MTLLibraryErrorUnsupported);
        dispatch_semaphore_signal(done);
    }];
    CHECK(!dispatch_semaphore_wait(done,dispatch_time(DISPATCH_TIME_NOW,5*NSEC_PER_SEC)) && rejected);
    if (@available(macOS 26.0,*)) {
        CHECK(![dev newBufferWithLength:4096 options:0 placementSparsePageSize:MTLSparsePageSize16]);
        CHECK(![dev newMTL4CommandQueue] && ![dev newCommandAllocator] && ![dev newCommandBuffer]);
        CHECK(![dev functionHandleWithFunction:foreign] && ![dev functionHandleWithBinaryFunction:foreign]);
        CHECK(![dev newPipelineDataSetSerializerWithDescriptor:foreign]);
        CHECK(![dev sizeOfCounterHeapEntry:MTL4CounterHeapTypeTimestamp]);
        fit=[dev tensorSizeAndAlignWithDescriptor:foreign];
        CHECK(!fit.size && !fit.align);
        REJECT(newTensorWithDescriptor:foreign);
        REJECT(newCommandAllocatorWithDescriptor:foreign);
        REJECT(newMTL4CommandQueueWithDescriptor:foreign);
        REJECT(newArgumentTableWithDescriptor:foreign);
        // Even well-formed Metal 4 descriptors must not bypass admission.
        REJECT(newCommandAllocatorWithDescriptor:[MTL4CommandAllocatorDescriptor new]);
        REJECT(newMTL4CommandQueueWithDescriptor:[MTL4CommandQueueDescriptor new]);
        MTL4ArgumentTableDescriptor *table = [MTL4ArgumentTableDescriptor new];
        table.maxBufferBindCount = 2;
        REJECT(newArgumentTableWithDescriptor:table);
        REJECT(newTextureViewPoolWithDescriptor:foreign);
        REJECT(newCompilerWithDescriptor:foreign);
        REJECT(newArchiveWithURL:url);
        REJECT(newCounterHeapWithDescriptor:foreign);
    }
#undef REJECT
    return 0;
}

static int regions(id<MTLDevice> dev) {
    MTLSize t=MTLSizeMake(8,4,2);
    MTLRegion pixels[]={MTLRegionMake3D(1,5,2,18,8,5),MTLRegionMake3D(8,4,0,8,0,2)};
    MTLRegion tiles[2];
    [dev convertSparsePixelRegions:pixels toTileRegions:tiles withTileSize:t
        alignmentMode:MTLSparseTextureRegionAlignmentModeOutward numRegions:2];
    CHECK(tiles[0].origin.x==0 && tiles[0].origin.y==1 && tiles[0].origin.z==1);
    CHECK(tiles[0].size.width==3 && tiles[0].size.height==3 && tiles[0].size.depth==3);
    CHECK(tiles[1].size.width==1 && !tiles[1].size.height && tiles[1].size.depth==1);
    [dev convertSparsePixelRegions:pixels toTileRegions:tiles withTileSize:t
        alignmentMode:MTLSparseTextureRegionAlignmentModeInward numRegions:2];
    CHECK(tiles[0].origin.x==1 && tiles[0].origin.y==2 && tiles[0].origin.z==1);
    CHECK(tiles[0].size.width==1 && tiles[0].size.height==1 && tiles[0].size.depth==2);
    [dev convertSparseTileRegions:tiles toPixelRegions:tiles withTileSize:t numRegions:2];
    CHECK(tiles[0].origin.x==8 && tiles[0].origin.y==8 && tiles[0].origin.z==2);
    CHECK(tiles[0].size.width==8 && tiles[0].size.height==4 && tiles[0].size.depth==4);
    INVALID([dev convertSparseTileRegions:tiles toPixelRegions:pixels withTileSize:MTLSizeMake(1,0,1) numRegions:1]);
    tiles[0].origin.x=NSUIntegerMax/8;
    INVALID([dev convertSparseTileRegions:tiles toPixelRegions:pixels withTileSize:t numRegions:1]);
    tiles[0].origin.x=NSUIntegerMax;
    INVALID([dev convertSparsePixelRegions:tiles toTileRegions:pixels withTileSize:t
        alignmentMode:MTLSparseTextureRegionAlignmentModeInward numRegions:1]);
    return 0;
}
