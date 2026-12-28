// Loads a side bundle with no Vulkan resources. No accelerator or GPU work.
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#import <Metal/Metal.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <dlfcn.h>
#include <mach/mach.h>
#include <sys/mman.h>
#import "x420_fixture.h"

#define CHECK(condition) do { if (!(condition)) { fprintf(stderr, "failed: %s\n", #condition); return 1; } } while (0)

@interface NSObject (RNHostChecks)
- (NSUInteger)iosurfaceReadOnlyTextureAlignmentBytes;
- (NSUInteger)iosurfaceTextureAlignmentBytes;
- (instancetype)initWithAcceleratorPort:(unsigned)port;
- (void)setDevice:(id)device;
- (void)setCompletionQueue:(dispatch_queue_t)queue;
- (dispatch_queue_t)completionQueue;
- (void)setSubmissionQueue:(dispatch_queue_t)queue;
- (NSUInteger)protectionOptions;
- (void)setProtectionOptions:(NSUInteger)options;
- (BOOL)commitAndWaitUntilSubmitted;
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state;
- (kern_return_t)setOwnerWithIdentity:(task_id_token_t)identity;
- (void)setResponsibleProcess:(pid_t)pid;
- (pid_t)responsibleProcess;
- (id)newTextureWithBytesNoCopy:(void *)pointer length:(NSUInteger)length descriptor:(MTLTextureDescriptor *)desc deallocator:(void (^)(void *, NSUInteger))deallocator;
- (NSString *)vendorName;
- (uint64_t)globalTraceObjectID;
- (NSMutableDictionary *)userDictionary;
- (void)setCommands:(id)commands;
- (id)commandBuffer;
- (void)setFunctionName:(NSString *)name;
- (const struct { uint8_t key[32]; } *)bitCodeHash;
- (void)setQueue:(id)queue;
- (void)setStorageMode:(MTLStorageMode)mode;
- (BOOL)isDepth24Stencil8PixelFormatSupported;
- (BOOL)supportsSampleCount:(NSUInteger)count;
- (BOOL)isSystemDefaultDevice;
- (BOOL)metalAssertionsEnabled;
- (void)setMetalAssertionsEnabled:(BOOL)enabled;
- (NSUInteger)singleFPConfig;
- (NSUInteger)halfFPConfig;
- (NSUInteger)doubleFPConfig;
- (uint64_t)allocationID;
- (MTLResourceOptions)unfilteredResourceOptions;
- (BOOL)isPurgeable;
- (BOOL)isWriteComplete;
- (BOOL)doesAliasResource:(id)resource;
@end

static unsigned long long rn_test_feature_profile(id obj, SEL cmd) {
    (void)obj; (void)cmd;
    return 10002ull;
}

static id rn_test_new_heap(id obj, SEL cmd, MTLHeapDescriptor *desc) {
    (void)cmd;
    id h = [NSClassFromString(@"RedNaviM2VHeap") new];
    [h setDevice:obj];
    [h setValue:@(desc.size) forKey:@"size"];
    [h setValue:@(desc.storageMode) forKey:@"storageMode"];
    return h;
}

static BOOL rn_test_supports_family(id obj, SEL cmd, MTLGPUFamily fam) {
    (void)obj; (void)cmd; (void)fam;
    return NO;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        CHECK(argc == 2);
        setenv("RN_METAL_REQUEST", "1", 1);
        setenv("RN_METAL_COMPUTE", "1", 1);
        NSBundle *bundle = [NSBundle bundleWithPath:@(argv[1])];
        CHECK([bundle loadAndReturnError:NULL]);
        CHECK(!NSClassFromString(@"RedNaviMTLDevice"));
        Class probe = NSClassFromString(@"RedNaviM2VDevice");
        CHECK(probe && ![[probe alloc] initWithAcceleratorPort:0]);
        id<MTLDevice> nullDev = [probe new];
        CHECK([[(id)nullDev vendorName] isEqual:@"AMD"]);
        CHECK(![(id)nullDev isDepth24Stencil8PixelFormatSupported]);
        CHECK([(id)nullDev supportsSampleCount:1] && ![(id)nullDev supportsSampleCount:4]);
        NSUInteger surfaceAlign = IOSurfaceGetPropertyAlignment(kIOSurfaceBytesPerRow) ?: 64;
        CHECK([(id)nullDev iosurfaceTextureAlignmentBytes] == surfaceAlign);
        CHECK([(id)nullDev iosurfaceReadOnlyTextureAlignmentBytes] == surfaceAlign);
        CHECK([nullDev minimumLinearTextureAlignmentForPixelFormat:MTLPixelFormatBGRA8Unorm] == 256);
        CHECK([nullDev minimumTextureBufferAlignmentForPixelFormat:MTLPixelFormatBGRA8Unorm] >= 1);
        CHECK([(id)nullDev isSystemDefaultDevice]);
        CHECK(![(id)nullDev metalAssertionsEnabled]);
        [(id)nullDev setMetalAssertionsEnabled:YES];
        CHECK([(id)nullDev metalAssertionsEnabled]);
        [(id)nullDev setMetalAssertionsEnabled:NO];
        CHECK(![(id)nullDev metalAssertionsEnabled]);
        CHECK([(id)nullDev singleFPConfig] != 0 && [(id)nullDev halfFPConfig] != 0);
        NSError *srcErr = nil;
        CHECK(![nullDev newLibraryWithSource:@"kernel void k() {}" options:nil error:&srcErr]);
        CHECK(srcErr && [srcErr.domain isEqual:MTLLibraryErrorDomain] && srcErr.code == MTLLibraryErrorUnsupported);
        __block BOOL asyncCalled = NO;
        [nullDev newLibraryWithSource:@"kernel void k() {}" options:nil completionHandler:^(id<MTLLibrary> lib, NSError *err) {
            asyncCalled = (!lib && err && [err.domain isEqual:MTLLibraryErrorDomain] && err.code == MTLLibraryErrorUnsupported);
        }];
        CHECK(asyncCalled);

        // Verify 0.0.39 menu-bar regression: 1920x30 BGRA IOSurface has allocSize=230400
        // (not a multiple of 4096) while its RW Mach VM mapping is 233472 (57*4096).
        // rn_page_aligned_import_len must round IOSurface up to page alignment without
        // rounding unaligned stack buffers.
        typedef size_t (*fn_page_align)(const void *, size_t);
        fn_page_align alignFn = (fn_page_align)dlsym(RTLD_DEFAULT, "rn_page_aligned_import_len");
        CHECK(alignFn != NULL);
        IOSurfaceRef menuSurface = IOSurfaceCreate((__bridge CFDictionaryRef)@{
            (id)kIOSurfaceWidth: @1920, (id)kIOSurfaceHeight: @30,
            (id)kIOSurfaceBytesPerElement: @4, (id)kIOSurfacePixelFormat: @(0x42475241)
        });
        CHECK(menuSurface != NULL);
        CHECK(IOSurfaceLock(menuSurface, kIOSurfaceLockReadOnly, NULL) == kIOReturnSuccess);
        void *menuBase = IOSurfaceGetBaseAddress(menuSurface);
        size_t menuAlloc = IOSurfaceGetAllocSize(menuSurface);
        CHECK(IOSurfaceUnlock(menuSurface, kIOSurfaceLockReadOnly, NULL) == kIOReturnSuccess);
        CHECK(menuAlloc == 230400 && (menuAlloc % vm_page_size) != 0);
        size_t alignedMenu = alignFn(menuBase, menuAlloc);
        CHECK(alignedMenu >= menuAlloc && (alignedMenu % vm_page_size) == 0 && alignedMenu == 233472);
        // The stack can happen to start on a page boundary. Force a nonzero
        // offset for the unaligned test regardless of the process layout.
        _Alignas(16) uint8_t dummy[64] = {0};
        CHECK((uintptr_t)(dummy+1)%vm_page_size != 0);
        CHECK(alignFn(dummy+1, sizeof(dummy)-1) == sizeof(dummy)-1);
        rn_m2v_x420_layout planes = {0};
        CHECK(!rn_x420_layout(menuSurface, menuBase, &planes));
        CFRelease(menuSurface);

        IOSurfaceRef padded = rn_x420_fixture();
        CHECK(padded && IOSurfaceLock(padded, kIOSurfaceLockReadOnly, NULL) == kIOReturnSuccess);
        void *base = IOSurfaceGetBaseAddress(padded);
        CHECK(rn_x420_layout(padded, base, &planes));
        CHECK(planes.width == 5632 && planes.height == 3524);
        CHECK(planes.offsets[0] == 822720 && planes.offsets[1] == 42919040);
        CHECK(planes.pitches[0] == 11584 && planes.pitches[1] == 11584);
        CHECK(IOSurfaceUnlock(padded, kIOSurfaceLockReadOnly, NULL) == kIOReturnSuccess);
        CFRelease(padded);

        // Verify rn_host_range_writable accurately detects read-only shared
        // memory mappings (CoreAnimation r--/r-- SM=SHM) vs writable pages.
        typedef BOOL (*fn_range_writable)(const void *, size_t);
        fn_range_writable writableFn = (fn_range_writable)dlsym(RTLD_DEFAULT, "rn_host_range_writable");
        CHECK(writableFn != NULL);
        CHECK(!writableFn(NULL, 4096) && !writableFn(dummy, 0));
        size_t pg = (size_t)vm_page_size;
        void *pages = mmap(NULL, pg * 2, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
        CHECK(pages != MAP_FAILED);
        CHECK(writableFn(pages, pg * 2));
        CHECK(mprotect((uint8_t *)pages + pg, pg, PROT_READ) == 0);
        CHECK(writableFn(pages, pg));
        CHECK(!writableFn((uint8_t *)pages + pg, pg));
        CHECK(!writableFn(pages, pg * 2)); // mixed RW + RO span must not attempt InOut USERPTR
        CHECK(munmap(pages, pg * 2) == 0);

        // No-copy host import failure must NOT run the caller's deallocator.
        __block int deallocCalls = 0;
        CHECK(![nullDev newBufferWithBytesNoCopy:dummy length:sizeof(dummy) options:MTLResourceStorageModeShared deallocator:^(void *p, NSUInteger l) {
            (void)p; (void)l; deallocCalls++;
        }]);
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm width:4 height:4 mipmapped:NO];
        CHECK(![(id)nullDev newTextureWithBytesNoCopy:dummy length:sizeof(dummy) descriptor:td deallocator:^(void *p, NSUInteger l) {
            (void)p; (void)l; deallocCalls++;
        }]);
        CHECK(deallocCalls == 0);

        for (NSString *name in @[@"RedNaviM2VLibrary", @"RedNaviM2VQueue", @"RedNaviM2VHeap", @"RedNaviM2VDepthStencilState"]) {
            id object = [NSClassFromString(name) new];
            NSObject *owner = [NSObject new];
            [object setDevice:owner];
            CHECK([object device] == (id)owner);
        }
        // Exercise MTLResource / MTLHeap purgeable state & ownership SPIs.
        for (NSString *name in @[@"RedNaviM2VBuffer", @"RedNaviM2VTexture", @"RedNaviM2VHeap"]) {
            id res = [NSClassFromString(name) new];
            CHECK([res unfilteredResourceOptions] == [res resourceOptions]);
            if (![name isEqual:@"RedNaviM2VHeap"]) {
                CHECK([res allocationID] > 0);
                CHECK(![res isPurgeable]);
                CHECK([res isWriteComplete]);
                CHECK(![res doesAliasResource:res]);
            }
            CHECK([res setPurgeableState:MTLPurgeableStateKeepCurrent] == MTLPurgeableStateNonVolatile);
            CHECK([res setPurgeableState:MTLPurgeableStateVolatile] == MTLPurgeableStateNonVolatile);
            if (![name isEqual:@"RedNaviM2VHeap"]) CHECK([res isPurgeable]);
            CHECK([res setPurgeableState:MTLPurgeableStateNonVolatile] == MTLPurgeableStateVolatile);
            if (![name isEqual:@"RedNaviM2VHeap"]) CHECK(![res isPurgeable]);
            CHECK([res setPurgeableState:MTLPurgeableStateKeepCurrent] == MTLPurgeableStateNonVolatile);
            if (![name isEqual:@"RedNaviM2VHeap"]) {
                CHECK([res setOwnerWithIdentity:0] == KERN_SUCCESS);
                [res setResponsibleProcess:1234];
                CHECK([res responsibleProcess] == 1234);
            }
        }
        // Verify RedNaviM2VTexture swizzle property round-trip.
        id<MTLTexture> swTex = [NSClassFromString(@"RedNaviM2VTexture") new];
        MTLTextureSwizzleChannels customSw = MTLTextureSwizzleChannelsMake(
            MTLTextureSwizzleBlue, MTLTextureSwizzleGreen, MTLTextureSwizzleRed, MTLTextureSwizzleOne);
        [(id)swTex setValue:[NSValue valueWithBytes:&customSw objCType:@encode(MTLTextureSwizzleChannels)] forKey:@"swizzle"];
        CHECK(swTex.swizzle.red == MTLTextureSwizzleBlue && swTex.swizzle.alpha == MTLTextureSwizzleOne);
        // Verify RNM2VFence conforms to MTLFence and has unique trace ID.
        id fence = [NSClassFromString(@"RNM2VFence") new];
        CHECK([fence conformsToProtocol:@protocol(MTLFence)] && [fence globalTraceObjectID] > 0);
        // SkyLight new_compositor sends this before the first command buffer.
        id queue = [NSClassFromString(@"RedNaviM2VQueue") new];
        CHECK(queue);
        dispatch_queue_t target = dispatch_queue_create("host.compositor", DISPATCH_QUEUE_SERIAL);
        @try {
            [queue setCompletionQueue:target];
            CHECK([queue completionQueue] == target);
            [queue setSubmissionQueue:target];
            [queue setCompletionQueue:nil];
            CHECK([queue completionQueue] && [queue completionQueue] != target);
        } @catch (NSException *e) {
            fprintf(stderr, "compositor queue: %s\n", e.reason.UTF8String);
            return 2;
        }
        id<MTLCommandBuffer> cb = [NSClassFromString(@"RedNaviM2VCommandBuffer") new];
        CHECK(cb);
        // Replay 0.0.38 crash: MPSCommandBufferImageCache rejects command buffers
        // that do not conform to @protocol(MTLCommandBuffer), causing MPSAutoCache SIGSEGV at 0x228.
        CHECK([cb conformsToProtocol:@protocol(MTLCommandBuffer)]);
        CHECK([queue conformsToProtocol:@protocol(MTLCommandQueue)]);
        CHECK([[NSClassFromString(@"RedNaviM2VTexture") new] conformsToProtocol:@protocol(MTLTexture)]);
        CHECK([[NSClassFromString(@"RedNaviM2VBuffer") new] conformsToProtocol:@protocol(MTLBuffer)]);
        CHECK([[NSClassFromString(@"RedNaviM2VComputeState") new] conformsToProtocol:@protocol(MTLComputePipelineState)]);

        // Replay CoreImage CI::mtl_func_hash: unconditionally dereferences 32 bytes from -bitCodeHash.
        id fnA = [NSClassFromString(@"RedNaviM2VFunction") new];
        id fnB = [NSClassFromString(@"RedNaviM2VFunction") new];
        [fnA setFunctionName:@"kernel_a"];
        [fnB setFunctionName:@"kernel_b"];
        const void *hA = [fnA bitCodeHash], *hB = [fnB bitCodeHash];
        CHECK(hA && hB && memcmp(hA, hB, 32) != 0);

        // Verify live MPSCommandBufferImageCache initializes cleanly with RedNaviM2VCommandBuffer.
        if (dlopen("/System/Library/Frameworks/MetalPerformanceShaders.framework/Versions/A/Frameworks/MPSCore.framework/Versions/A/MPSCore", RTLD_LAZY)) {
            Class baseDev = objc_getClass("_MTLDevice");
            Class mpsCacheCls = objc_getClass("MPSCommandBufferImageCache");
            if (baseDev && mpsCacheCls) {
                Class stubCls = objc_allocateClassPair(baseDev, "RNHostMPSStubDevice", 0);
                if (stubCls) {
                    class_addProtocol(stubCls, @protocol(MTLDevice));
                    Protocol *devSPI = objc_getProtocol("MTLDeviceSPI");
                    if (devSPI) class_addProtocol(stubCls, devSPI);
                    class_addMethod(stubCls, sel_registerName("featureProfile"), (IMP)rn_test_feature_profile, "Q16@0:8");
                    class_addMethod(stubCls, @selector(newHeapWithDescriptor:), (IMP)rn_test_new_heap, "@24@0:8@16");
                    class_addMethod(stubCls, @selector(supportsFamily:), (IMP)rn_test_supports_family, "c24@0:8q16");
                    // Copy RedNaviM2VDevice's newLibraryWithSource:/newLibraryWithData: onto _MTLDevice subclass
                    // to verify runtime MSL compilation -> RedNaviM2VLibrary end-to-end (SkyLight blur/shadows + CoreImage).
                    SEL copySels[] = {
                        @selector(newLibraryWithSource:options:error:),
                        @selector(newLibraryWithSource:options:completionHandler:),
                        @selector(newLibraryWithData:error:),
                    };
                    for (size_t i = 0; i < sizeof(copySels) / sizeof(copySels[0]); i++) {
                        Method m = class_getInstanceMethod(probe, copySels[i]);
                        if (m) class_addMethod(stubCls, copySels[i], method_getImplementation(m), method_getTypeEncoding(m));
                    }
                    objc_registerClassPair(stubCls);
                    id stubDev = [stubCls new];
                    id mpsQueue = [NSClassFromString(@"RedNaviM2VQueue") new];
                    [mpsQueue setDevice:stubDev];
                    id mpsCb = [NSClassFromString(@"RedNaviM2VCommandBuffer") new];
                    [mpsCb setQueue:mpsQueue];
                    id cache = ((id (*)(id, SEL, id))objc_msgSend)([mpsCacheCls alloc], sel_registerName("initWithCommandBuffer:"), mpsCb);
                    CHECK(cache != nil);
                    CHECK([mpsCb userDictionary][@"MPSCommandBufferImageCache"] == cache);

                    // Test runtime MSL compilation on _MTLDevice subclass (SkyLight ShaderComposer / shadow shaders).
                    NSError *mslErr = nil;
                    NSString *msl = @"#include <metal_stdlib>\nusing namespace metal;\n"
                                     "vertex float4 v_test(uint i [[vertex_id]]) { return float4(float(i), 0, 0, 1); }\n"
                                     "fragment float4 f_test() { return float4(1, 0, 0, 1); }\n"
                                     "kernel void k_test(device uint *p [[buffer(0)]], uint i [[thread_position_in_grid]]) { p[i] = i; }\n";
                    id<MTLLibrary> mslLib = [stubDev newLibraryWithSource:msl options:nil error:&mslErr];
                    CHECK(mslLib != nil && [mslLib isKindOfClass:NSClassFromString(@"RedNaviM2VLibrary")]);
                    CHECK([mslLib newFunctionWithName:@"v_test"].functionType == MTLFunctionTypeVertex);
                    CHECK([mslLib newFunctionWithName:@"f_test"].functionType == MTLFunctionTypeFragment);
                    CHECK([mslLib newFunctionWithName:@"k_test"].functionType == MTLFunctionTypeKernel);
                    NSError *badMslErr = nil;
                    CHECK(![stubDev newLibraryWithSource:@"not valid msl ;;;" options:nil error:&badMslErr]);
                    CHECK(badMslErr && [badMslErr.domain isEqual:MTLLibraryErrorDomain]);
                    dispatch_semaphore_t mslSem = dispatch_semaphore_create(0);
                    __block id<MTLLibrary> asyncLib = nil;
                    [stubDev newLibraryWithSource:msl options:nil completionHandler:^(id<MTLLibrary> lib, NSError *err) {
                        (void)err;
                        asyncLib = lib;
                        dispatch_semaphore_signal(mslSem);
                    }];
                    CHECK(!dispatch_semaphore_wait(mslSem, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)));
                    CHECK(asyncLib != nil && [asyncLib isKindOfClass:NSClassFromString(@"RedNaviM2VLibrary")]);
                }
            }
        }

        // Replay MPSCore+4483: globalTraceObjectID + commandBuffer.userDictionary + encoder.commandBuffer.
        id enc1 = [NSClassFromString(@"RedNaviM2VComputeEncoder") new];
        id enc2 = [NSClassFromString(@"RedNaviM2VRenderEncoder") new];
        [enc1 setCommands:cb];
        CHECK([enc1 commandBuffer] == cb);
        uint64_t tid1 = [enc1 globalTraceObjectID], tid2 = [enc2 globalTraceObjectID], tidCb = [(id)cb globalTraceObjectID];
        CHECK(tid1 > 0 && tid2 > 0 && tidCb > 0 && tid1 != tid2 && tid1 != tidCb);
        NSMutableDictionary *ud = [(id)cb userDictionary];
        CHECK([ud isKindOfClass:NSMutableDictionary.class]);
        ud[@(tid1)] = @"mps-state";
        CHECK([[(id)cb userDictionary][@(tid1)] isEqual:@"mps-state"]);
        MTLSizeAndAlign bufSA = [nullDev heapBufferSizeAndAlignWithLength:100 options:MTLResourceStorageModeShared];
        CHECK(bufSA.size >= 256 && bufSA.align >= 256);
        MTLSizeAndAlign texSA = [nullDev heapTextureSizeAndAlignWithDescriptor:td];
        CHECK(texSA.size >= 4096 && texSA.align >= 4096);
        [(id)cb setProtectionOptions:0x5];
        CHECK([(id)cb protectionOptions] == 0x5);
        CHECK(cb.GPUStartTime == 0.0 && cb.GPUEndTime == 0.0 && cb.kernelStartTime == 0.0 && cb.kernelEndTime == 0.0);
        __block int calls = 0;
        __block BOOL failed = NO;
        [cb addCompletedHandler:^(id<MTLCommandBuffer> completed) {
            calls++;
            failed = completed.status == MTLCommandBufferStatusError && completed.error != nil;
        }];
        CHECK(!calls);
        CHECK(![cb computeCommandEncoder]); // a null handle must fail before submit
        CHECK(cb.error && !calls);
        CHECK(![(id)cb commitAndWaitUntilSubmitted]);
        [cb waitUntilCompleted];
        [cb commit];
        CHECK(failed && calls == 1);
        dispatch_semaphore_t late = dispatch_semaphore_create(0);
        [cb addCompletedHandler:^(id<MTLCommandBuffer> done) { (void)done; calls++; dispatch_semaphore_signal(late); }];
        CHECK(!dispatch_semaphore_wait(late, dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC)));
        CHECK(calls == 2);
        puts("host: denied admission, device ownership, resource SPI, failed command and single completion passed");
    }
    return 0;
}
