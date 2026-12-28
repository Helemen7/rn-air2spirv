// Metadata only: do not initialize the accelerator or open an ICD.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>
#import <objc/message.h>

@protocol RNQueuePriorityProbe
- (NSUInteger)getGPUPriority;
- (NSUInteger)getBackgroundGPUPriority;
- (BOOL)setBackgroundGPUPriority:(NSUInteger)priority;
@end

static struct objc_method_description find_proto_method(Protocol *proto, SEL sel) {
    if (!proto || !strcmp(protocol_getName(proto), "NSObject")) {
        return (struct objc_method_description){NULL, NULL};
    }
    struct objc_method_description d = protocol_getMethodDescription(proto, sel, YES, YES);
    if (d.types) return d;
    d = protocol_getMethodDescription(proto, sel, NO, YES);
    if (d.types) return d;
    unsigned count = 0;
    Protocol * __unsafe_unretained *parents = protocol_copyProtocolList(proto, &count);
    for (unsigned i = 0; i < count; i++) {
        d = find_proto_method(parents[i], sel);
        if (d.types) { free(parents); return d; }
    }
    free(parents);
    return (struct objc_method_description){NULL, NULL};
}

static int check_conformance(Class cls, NSArray<NSString *> *protocols) {
    if (!cls) {
        fprintf(stderr, "missing class for conformance %s\n", protocols.description.UTF8String);
        return 1;
    }
    for (NSString *pname in protocols) {
        Protocol *p = NSProtocolFromString(pname);
        if (!p) continue;
        if (!class_conformsToProtocol(cls, p)) {
            fprintf(stderr, "%s does not conform to %s\n", class_getName(cls), pname.UTF8String);
            return 1;
        }
    }
    return 0;
}

static int check_selectors(Class cls, NSArray<NSString *> *protocols, NSArray<NSString *> *selectors) {
    if (check_conformance(cls, protocols)) return 1;
    for (NSString *name in selectors) {
        SEL sel = NSSelectorFromString(name);
        Method impl = class_getInstanceMethod(cls, sel);
        struct objc_method_description abi = {NULL, NULL};
        for (NSString *pname in protocols) {
            Protocol *p = NSProtocolFromString(pname);
            abi = find_proto_method(p, sel);
            if (abi.types) break;
        }
        if (!impl || !abi.types || strcmp(abi.types, method_getTypeEncoding(impl))) {
            fprintf(stderr, "%s %s mismatch: expected %s, got %s\n",
                    class_getName(cls), name.UTF8String,
                    abi.types ?: "absent-in-protocol",
                    impl ? method_getTypeEncoding(impl) : "absent");
            return 1;
        }
    }
    return 0;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 2) return 2;
        NSBundle *bundle = [NSBundle bundleWithPath:@(argv[1])];
        NSError *error = nil;
        if (![bundle loadAndReturnError:&error]) {
            NSLog(@"load: %@", error);
            return 1;
        }
        Class device = NSClassFromString(@"RedNaviMTLDevice");
        Class accel = NSClassFromString(@"MTLIOAccelDevice");
        if (!device || !accel || class_getSuperclass(device) != accel ||
            ![device conformsToProtocol:@protocol(MTLDevice)] ||
            !class_getInstanceMethod(device, sel_registerName("featureProfile")) ||
            !class_getInstanceMethod(device, @selector(newCommandQueueWithDescriptor:))) return 3;
        // The superclass may implement the selectors with an empty limits
        // table. Verify both the ABI and the actual adapter implementation.
        for (NSString *name in @[@"minConstantBufferAlignmentBytes", @"supportsMemorylessRenderTargets",
             @"maxTextureWidth2D", @"maxTextureHeight2D", @"maxTextureLayers", @"maxFragmentTextures",
             @"supportsTileShaders", @"supportsNativeHardwareFP16", @"maxColorAttachments",
             @"requiredLinearTextureBytesPerRowForDescriptor:"]) {
            SEL query=NSSelectorFromString(name);
            Method base=class_getInstanceMethod(accel,query);
            Method actual=class_getInstanceMethod(device,query);
            if (!actual || (base && (method_getImplementation(base)==method_getImplementation(actual) ||
                                    strcmp(method_getTypeEncoding(base),method_getTypeEncoding(actual))))) return 3;
        }
        NSBundle *owner = ((id (*)(id, SEL))objc_msgSend)(device, sel_registerName("bundleForClass"));
        if (![owner.bundlePath isEqual:bundle.bundlePath]) return 4;

        if (check_selectors(device, @[@"MTLDevice", @"MTLDeviceSPI"], @[
            @"featureProfile", @"vendorName", @"registryID",
            @"newCommandQueueWithDescriptor:", @"newDepthStencilStateWithDescriptor:",
            @"newBufferWithIOSurface:", @"newTextureWithBytesNoCopy:length:descriptor:deallocator:",
            @"heapBufferSizeAndAlignWithLength:options:",
            @"heapTextureSizeAndAlignWithDescriptor:",
            @"newVisibleFunctionTableWithDescriptor:",
            @"newComputePipelineStateWithFunction:options:reflection:error:",
            @"newComputePipelineStateWithDescriptor:error:",
            @"newComputePipelineStateWithDescriptor:options:reflection:error:",
            @"newComputePipelineStateWithFunction:completionHandler:",
            @"newComputePipelineStateWithFunction:options:completionHandler:",
            @"newComputePipelineStateWithDescriptor:options:completionHandler:",
            @"newRenderPipelineStateWithDescriptor:options:completionHandler:",
            @"newLibraryWithSource:options:error:",
            @"newLibraryWithSource:options:completionHandler:",
            @"isDepth24Stencil8PixelFormatSupported",
            @"supportsSampleCount:",
            @"minimumLinearTextureAlignmentForPixelFormat:",
            @"iosurfaceReadOnlyTextureAlignmentBytes",
            @"iosurfaceTextureAlignmentBytes",
            @"minimumTextureBufferAlignmentForPixelFormat:",
            @"newBufferWithDescriptor:",
            @"isSystemDefaultDevice",
            @"metalAssertionsEnabled",
            @"setMetalAssertionsEnabled:",
            @"singleFPConfig",
            @"halfFPConfig",
            @"doubleFPConfig",
            @"newFence",
        ])) return 6;

        Class queueCls = NSClassFromString(@"RedNaviM2VQueue");
        if (check_selectors(queueCls, @[@"MTLCommandQueue", @"MTLCommandQueueSPI"], @[
            @"setCompletionQueue:", @"completionQueue", @"setSubmissionQueue:",
            @"setGPUPriority:", @"setGPUPriority:offset:", @"setBackgroundGPUPriority:",
            @"setBackgroundGPUPriority:offset:", @"getGPUPriority", @"getBackgroundGPUPriority",
            @"maxCommandBufferCount",
            @"commandBufferWithDescriptor:",
            @"setStatEnabled:", @"setStatLocations:", @"setStatOptions:",
            @"addPerfSampleHandler:", @"requestCounters:withIndex:",
        ])) return 7;
        // Match RenderBox's startup queries with no hardware or runtime handle.
        id<RNQueuePriorityProbe> priority = [queueCls new];
        NSUInteger initial = [priority getGPUPriority];
        if (!priority || [priority getBackgroundGPUPriority] != initial ||
            [priority setBackgroundGPUPriority:initial + 1] ||
            [priority getBackgroundGPUPriority] != initial ||
            [priority getGPUPriority] != initial) return 7;
        Method qTrace = class_getInstanceMethod(queueCls, sel_registerName("globalTraceObjectID"));
        if (!qTrace || strcmp(method_getTypeEncoding(qTrace), "Q16@0:8")) return 7;

        Class cb = NSClassFromString(@"RedNaviM2VCommandBuffer");
        if (check_selectors(cb, @[@"MTLCommandBuffer", @"MTLCommandBufferSPI"], @[
            @"commitAndWaitUntilSubmitted", @"commitAndHold",
            @"protectionOptions", @"setProtectionOptions:",
            @"globalTraceObjectID", @"userDictionary", @"errorOptions", @"logs",
            @"useResidencySet:", @"useResidencySets:count:",
            @"parallelRenderCommandEncoderWithDescriptor:",
            @"resourceStateCommandEncoder", @"resourceStateCommandEncoderWithDescriptor:",
            @"accelerationStructureCommandEncoder", @"accelerationStructureCommandEncoderWithDescriptor:",
            @"GPUStartTime", @"GPUEndTime", @"kernelStartTime", @"kernelEndTime",
            @"computeCommandEncoderWithDispatchType:", @"computeCommandEncoderWithDescriptor:",
            @"blitCommandEncoderWithDescriptor:",
            @"presentDrawable:", @"presentDrawable:atTime:", @"presentDrawable:afterMinimumDuration:",
            @"encodeWaitForEvent:value:", @"encodeSignalEvent:value:",
        ])) return 8;
        for (NSString *name in @[@"commitAndWaitUntilScheduled", @"commitAndWaitUntilCompleted"]) {
            Method m = class_getInstanceMethod(cb, NSSelectorFromString(name));
            if (!m || strcmp(method_getTypeEncoding(m), "v16@0:8")) return 8;
        }

        if (check_selectors(NSClassFromString(@"RedNaviM2VDepthStencilState"), @[@"MTLDepthStencilState", @"MTLDepthStencilStateSPI"], @[
            @"device", @"label", @"gpuResourceID", @"uniqueIdentifier",
        ])) return 9;

        if (check_selectors(NSClassFromString(@"RedNaviM2VRenderState"), @[@"MTLRenderPipelineState", @"MTLRenderPipelineStateSPI"], @[
            @"device", @"label", @"allocatedSize", @"supportIndirectCommandBuffers",
            @"maxTotalThreadsPerThreadgroup", @"gpuAddress", @"gpuResourceID", @"uniqueIdentifier",
            @"imageblockMemoryLengthForDimensions:", @"shaderValidation", @"reflection",
        ])) return 10;

        if (check_selectors(NSClassFromString(@"RedNaviM2VComputeState"), @[@"MTLComputePipelineState", @"MTLComputePipelineStateSPI"], @[
            @"device", @"label", @"allocatedSize", @"supportIndirectCommandBuffers",
            @"maxTotalThreadsPerThreadgroup", @"threadExecutionWidth", @"staticThreadgroupMemoryLength",
            @"gpuAddress", @"gpuResourceID", @"uniqueIdentifier",
            @"imageblockMemoryLengthForDimensions:", @"requiredThreadsPerThreadgroup",
            @"shaderValidation", @"reflection",
            @"functionHandleWithFunction:", @"functionHandleWithBinaryFunction:", @"functionHandleWithName:",
            @"newVisibleFunctionTableWithDescriptor:", @"newIntersectionFunctionTableWithDescriptor:",
            @"newComputePipelineStateWithAdditionalBinaryFunctions:error:",
            @"newComputePipelineStateWithBinaryFunctions:error:",
        ])) return 11;

        NSArray<NSString *> *resourceSels = @[
            @"allocatedSize", @"cpuCacheMode", @"storageMode", @"hazardTrackingMode",
            @"resourceOptions", @"unfilteredResourceOptions", @"allocationID",
            @"heap", @"heapOffset", @"makeAliasable", @"isAliasable",
            @"doesAliasResource:", @"doesAliasAllResources:count:", @"doesAliasAnyResources:count:",
            @"setPurgeableState:", @"isPurgeable", @"setOwnerWithIdentity:", @"protectionOptions",
            @"setResponsibleProcess:", @"isComplete", @"isWriteComplete", @"waitUntilComplete",
        ];
        if (check_selectors(NSClassFromString(@"RedNaviM2VTexture"),
                            @[@"MTLTexture", @"MTLTextureSPI", @"MTLResource", @"MTLResourceSPI"],
                            [resourceSels arrayByAddingObjectsFromArray:@[
            @"didModifyData", @"iosurface", @"iosurfacePlane", @"isDrawable", @"rotation",
            @"gpuAddress", @"gpuResourceID", @"uniqueIdentifier",
            @"isCompressed", @"isSparse", @"sparseTextureTier", @"firstMipmapInTail", @"tailSizeInBytes",
            @"remoteStorageTexture", @"newSharedTextureHandle", @"newTextureViewWithDescriptor:",
            @"replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:",
            @"getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:",
            @"newTextureViewWithPixelFormat:",
            @"newTextureViewWithPixelFormat:textureType:levels:slices:",
            @"newRemoteTextureViewForDevice:",
            @"parentTexture", @"parentRelativeLevel", @"parentRelativeSlice",
            @"buffer", @"bufferOffset", @"bufferBytesPerRow", @"rootResource",
            @"isFramebufferOnly", @"isShareable", @"allowGPUOptimizedContents",
            @"swizzle", @"compressionType",
        ]])) return 12;

        if (check_selectors(NSClassFromString(@"RedNaviM2VBuffer"),
                            @[@"MTLBuffer", @"MTLBufferSPI", @"MTLResource", @"MTLResourceSPI"],
                            [resourceSels arrayByAddingObjectsFromArray:@[
            @"iosurface", @"didModifyRange:", @"gpuAddress",
            @"remoteStorageBuffer", @"sparseBufferTier",
            @"addDebugMarker:range:", @"removeAllDebugMarkers",
            @"newTensorWithDescriptor:offset:error:",
            @"newTextureWithDescriptor:offset:bytesPerRow:",
            @"newLinearTextureWithDescriptor:offset:bytesPerRow:bytesPerImage:",
            @"newTiledTextureWithDescriptor:offset:bytesPerRow:",
            @"newRemoteBufferViewForDevice:",
        ]])) return 13;

        if (check_selectors(NSClassFromString(@"RedNaviM2VSampler"), @[@"MTLSamplerState", @"MTLSamplerStateSPI"], @[
            @"device", @"label", @"pixelFormat", @"gpuAddress", @"gpuResourceID", @"uniqueIdentifier",
        ])) return 14;

        if (check_selectors(NSClassFromString(@"RedNaviM2VHeap"), @[@"MTLHeap", @"MTLHeapSPI"], @[
            @"setPurgeableState:", @"allocatedSize", @"cpuCacheMode", @"storageMode",
            @"hazardTrackingMode", @"resourceOptions", @"unfilteredResourceOptions",
            @"type", @"protectionOptions",
            @"gpuAddress",
            @"maxAvailableSizeWithAlignment:", @"newBufferWithLength:options:offset:",
            @"newTextureWithDescriptor:offset:",
        ])) return 15;

        Class rce = NSClassFromString(@"RedNaviM2VRenderEncoder");
        if (check_selectors(rce,
                            @[@"MTLRenderCommandEncoder", @"MTLRenderCommandEncoderSPI"], @[
            @"setDepthStencilState:", @"setDepthClipMode:", @"setDepthBias:slopeScale:clamp:",
            @"setStencilReferenceValue:", @"setStencilFrontReferenceValue:backReferenceValue:",
            @"setVisibilityResultMode:offset:", @"textureBarrier",
            @"memoryBarrierWithScope:afterStages:beforeStages:",
            @"memoryBarrierWithResources:count:afterStages:beforeStages:",
            @"barrierAfterQueueStages:beforeStages:",
            @"setVertexBuffer:offset:attributeStride:atIndex:",
            @"setVertexBufferOffset:attributeStride:atIndex:",
            @"setVertexBuffers:offsets:attributeStrides:withRange:",
            @"setVertexBytes:length:attributeStride:atIndex:",
            @"setFragmentTexture:atTextureIndex:samplerState:atSamplerIndex:",
            @"setViewports:count:", @"setScissorRects:count:",
            @"setVertexTextures:withRange:", @"setVertexSamplerStates:withRange:",
            @"setLineWidth:",
            @"useResource:usage:", @"useResource:usage:stages:",
            @"useResources:count:usage:", @"useResources:count:usage:stages:",
            @"useHeap:", @"useHeap:stages:", @"useHeaps:count:", @"useHeaps:count:stages:",
            @"useResidencySet:", @"useResidencySets:count:",
            @"executeCommandsInBuffer:withRange:",
            @"executeCommandsInBuffer:indirectBuffer:indirectBufferOffset:",
            @"sampleCountersInBuffer:atSampleIndex:withBarrier:",
            @"updateFence:afterStages:", @"waitForFence:beforeStages:",
            @"setColorStoreAction:atIndex:", @"setDepthStoreAction:", @"setStencilStoreAction:",
            @"setColorStoreActionOptions:atIndex:", @"setDepthStoreActionOptions:", @"setStencilStoreActionOptions:",
            @"setVertexSamplerState:lodMinClamp:lodMaxClamp:atIndex:",
            @"setVertexSamplerStates:lodMinClamps:lodMaxClamps:withRange:",
            @"setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:",
            @"setFragmentSamplerStates:lodMinClamps:lodMaxClamps:withRange:",
            @"drawPrimitives:indirectBuffer:indirectBufferOffset:",
            @"drawIndexedPrimitives:indexType:indexBuffer:indexBufferOffset:indirectBuffer:indirectBufferOffset:",
        ])) return 16;

        Class bce = NSClassFromString(@"RedNaviM2VBlitEncoder");
        if (check_selectors(bce, @[@"MTLBlitCommandEncoder", @"MTLBlitCommandEncoderSPI"], @[
            @"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:",
            @"copyFromTexture:sourceSlice:sourceLevel:toTexture:destinationSlice:destinationLevel:sliceCount:levelCount:",
            @"copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:",
            @"copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:",
            @"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:",
            @"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:options:",
            @"copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:",
            @"fillBuffer:range:value:", @"generateMipmapsForTexture:",
            @"synchronizeResource:", @"synchronizeTexture:slice:level:",
            @"optimizeContentsForGPUAccess:", @"optimizeContentsForGPUAccess:slice:level:",
            @"optimizeContentsForCPUAccess:", @"optimizeContentsForCPUAccess:slice:level:",
            @"barrierAfterQueueStages:beforeStages:", @"updateFence:", @"waitForFence:",
            @"sampleCountersInBuffer:atSampleIndex:withBarrier:",
        ])) return 17;

        Class cce = NSClassFromString(@"RedNaviM2VComputeEncoder");
        if (check_selectors(cce, @[@"MTLComputeCommandEncoder", @"MTLComputeCommandEncoderSPI"], @[
            @"dispatchType", @"setBufferOffset:atIndex:", @"setBuffers:offsets:withRange:",
            @"setBuffer:offset:attributeStride:atIndex:",
            @"setBufferOffset:attributeStride:atIndex:",
            @"setBuffers:offsets:attributeStrides:withRange:",
            @"setBytes:length:attributeStride:atIndex:",
            @"setTextures:withRange:", @"setSamplerStates:withRange:",
            @"setSamplerState:lodMinClamp:lodMaxClamp:atIndex:",
            @"setSamplerStates:lodMinClamps:lodMaxClamps:withRange:",
            @"setStageInRegion:", @"setStageInRegionWithIndirectBuffer:indirectBufferOffset:",
            @"dispatchThreadgroupsWithIndirectBuffer:indirectBufferOffset:threadsPerThreadgroup:",
            @"setThreadgroupMemoryLength:atIndex:", @"setImageblockWidth:height:",
            @"memoryBarrierWithScope:", @"memoryBarrierWithResources:count:",
            @"barrierAfterQueueStages:beforeStages:",
            @"setVisibleFunctionTable:atBufferIndex:", @"setVisibleFunctionTables:withBufferRange:",
            @"setIntersectionFunctionTable:atBufferIndex:", @"setIntersectionFunctionTables:withBufferRange:",
            @"setAccelerationStructure:atBufferIndex:",
            @"useResource:usage:", @"useResources:count:usage:",
            @"useHeap:", @"useHeaps:count:",
            @"useResidencySet:", @"useResidencySets:count:",
            @"updateFence:", @"waitForFence:",
            @"executeCommandsInBuffer:withRange:",
            @"executeCommandsInBuffer:indirectBuffer:indirectBufferOffset:",
            @"sampleCountersInBuffer:atSampleIndex:withBarrier:",
            @"encodeStartWhile:offset:comparison:referenceValue:",
            @"encodeEndWhile",
        ])) return 18;

        if (check_selectors(NSClassFromString(@"RedNaviM2VFunction"), @[@"MTLFunction", @"MTLFunctionSPI"], @[
            @"bitCodeHash", @"bitcodeData",
        ])) return 20;
        if (check_conformance(NSClassFromString(@"RedNaviM2VLibrary"), @[@"MTLLibrary", @"MTLLibrarySPI"])) return 21;
        if (check_conformance(NSClassFromString(@"RNM2VEvent"), @[@"MTLEvent", @"MTLEventSPI"])) return 22;
        if (check_conformance(NSClassFromString(@"RNM2VSharedEvent"), @[@"MTLSharedEvent", @"MTLSharedEventSPI"])) return 23;
        if (check_selectors(NSClassFromString(@"RNM2VFence"), @[@"MTLFence", @"MTLFenceSPI"], @[
            @"device", @"label", @"setLabel:",
        ])) return 24;

        // Verify _MTLCommandEncoder SPI methods required by MPSCore/MPSImage.
        for (Class enc in @[rce, bce, cce]) {
            Method tid = class_getInstanceMethod(enc, sel_registerName("globalTraceObjectID"));
            Method cbSel = class_getInstanceMethod(enc, sel_registerName("commandBuffer"));
            if (!tid || strcmp(method_getTypeEncoding(tid), "Q16@0:8") ||
                !cbSel || strcmp(method_getTypeEncoding(cbSel), "@16@0:8")) return 19;
        }

        puts("registration: MTLIOAccelDevice, MTLDevice, bundle ownership and compositor ABI selectors passed");
    }
    return 0;
}
