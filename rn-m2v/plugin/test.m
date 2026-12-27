#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <IOSurface/IOSurface.h>
#import <objc/runtime.h>
#import <objc/message.h>

static int fail(NSString *msg) {
    fprintf(stderr, "%s\n", msg.UTF8String);
    return 1;
}

#include "extended_test.inc"

static NSData *assemble(NSString *ll) {
    NSString *bc = [NSTemporaryDirectory() stringByAppendingPathComponent:ll.lastPathComponent.stringByDeletingPathExtension];
    bc = [bc stringByAppendingPathExtension:@"bc"];
    NSTask *task = [NSTask new];
    task.launchPath = @"/usr/bin/clang";
    task.arguments = @[@"-c", @"-emit-llvm", @"-Wno-override-module", ll, @"-o", bc];
    [task launch];
    [task waitUntilExit];
    if (task.terminationStatus != 0) return nil;
    return [NSData dataWithContentsOfFile:bc];
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc<2 || argc>3 || (argc==3 && strcmp(argv[2],"--extended")))
            return fail(@"usage: rn_m2v_plugin_test BUNDLE [--extended]");
        setenv("RN_METAL_REQUEST", "1", 1);
        NSBundle *bundle = [NSBundle bundleWithPath:@(argv[1])];
        NSError *error = nil;
        if (![bundle loadAndReturnError:&error]) return fail(error.localizedDescription);
        Class cls = NSClassFromString(@"RedNaviM2VDevice");
        if (!cls) return fail(@"RedNaviM2VDevice missing");
        id raw = ((id (*)(id, SEL))objc_msgSend)((id)cls, sel_registerName("alloc"));
        id<MTLDevice> device = ((id (*)(id, SEL, unsigned))objc_msgSend)(raw, sel_registerName("initWithAcceleratorPort:"), 0);
        if (!device) return fail(@"device open failed");
        printf("device: %s\n", device.name.UTF8String);

        NSString *root = bundle.bundlePath.stringByDeletingLastPathComponent;
        if (![[NSFileManager defaultManager] fileExistsAtPath:[root stringByAppendingPathComponent:@"shaders/copy_word.ll"]])
            root=root.stringByDeletingLastPathComponent;
        NSData *copy = assemble([root stringByAppendingPathComponent:@"shaders/copy_word.ll"]);
        NSData *draw = assemble([root stringByAppendingPathComponent:@"shaders/fullscreen.ll"]);
        if (!copy || !draw) return fail(@"clang assemble failed");

        dispatch_data_t copyData = dispatch_data_create(copy.bytes, copy.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
        id<MTLLibrary> copyLib = [device newLibraryWithData:copyData error:&error];
        if (!copyLib) return fail(error.localizedDescription);
        id<MTLFunction> kernel = [copyLib newFunctionWithName:@"copy_word"];
        id<MTLComputePipelineState> pso = [device newComputePipelineStateWithFunction:kernel error:&error];
        if (!pso) return fail(error.localizedDescription);
        id<MTLBuffer> in = [device newBufferWithLength:4 options:MTLResourceStorageModeShared];
        id<MTLBuffer> out = [device newBufferWithLength:4 options:MTLResourceStorageModeShared];
        if (!in.contents || !out.contents) return fail(@"unmapped compute buffers");
        *(uint32_t *)in.contents = 0xA5A51234;
        id<MTLCommandQueue> queue = [device newCommandQueue];
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        id<MTLComputeCommandEncoder> ce = [cb computeCommandEncoder];
        [ce setComputePipelineState:pso];
        [ce setBuffer:in offset:0 atIndex:0];
        [ce setBuffer:out offset:0 atIndex:1];
        [ce dispatchThreadgroups:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
        [ce endEncoding];
        [cb commit];
        [cb waitUntilCompleted];
        if (cb.status != MTLCommandBufferStatusCompleted) return fail(cb.error.localizedDescription ?: @"command failed");
        uint32_t got = *(uint32_t *)out.contents;
        if (got != 0xA5A51234) return fail([NSString stringWithFormat:@"compute %#x", got]);
        printf("compute: %#x\n", got);

        dispatch_data_t drawData = dispatch_data_create(draw.bytes, draw.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
        id<MTLLibrary> drawLib = [device newLibraryWithData:drawData error:&error];
        MTLRenderPipelineDescriptor *rd = [MTLRenderPipelineDescriptor new];
        rd.vertexFunction = [drawLib newFunctionWithName:@"fullscreen_vertex"];
        rd.fragmentFunction = [drawLib newFunctionWithName:@"constant_color"];
        rd.colorAttachments[0].pixelFormat = MTLPixelFormatRGBA8Unorm;
        id<MTLRenderPipelineState> rpso = [device newRenderPipelineStateWithDescriptor:rd error:&error];
        if (!rpso) return fail(error.localizedDescription);
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm width:8 height:8 mipmapped:NO];
        td.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
        id<MTLTexture> target = [device newTextureWithDescriptor:td];
        MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = target;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        cb = [queue commandBuffer];
        id<MTLRenderCommandEncoder> re = [cb renderCommandEncoderWithDescriptor:pass];
        [re setRenderPipelineState:rpso];
        [re drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        [re endEncoding];
        [cb commit];
        [cb waitUntilCompleted];
        if (cb.status != MTLCommandBufferStatusCompleted) return fail(cb.error.localizedDescription ?: @"command failed");
        uint8_t pixel[4] = {0};
        [target getBytes:pixel bytesPerRow:4 fromRegion:MTLRegionMake2D(4, 4, 1, 1) mipmapLevel:0];
        printf("render: [%u, %u, %u, %u]\n", pixel[0], pixel[1], pixel[2], pixel[3]);
        if (abs((int)pixel[0] - 64) > 1 || abs((int)pixel[1] - 128) > 1 || abs((int)pixel[2] - 191) > 1)
            return fail(@"render pixel mismatch");

        NSDictionary *props = @{
            (id)kIOSurfaceWidth: @8,
            (id)kIOSurfaceHeight: @8,
            (id)kIOSurfaceBytesPerRow: @32,
            (id)kIOSurfaceBytesPerElement: @4,
            (id)kIOSurfaceAllocSize: @65536,
        };
        IOSurfaceRef surface = IOSurfaceCreate((__bridge CFDictionaryRef)props);
        if (!surface) return fail(@"IOSurfaceCreate failed");
        IOSurfaceLock(surface, 0, NULL);
        memset(IOSurfaceGetBaseAddress(surface), 0x11, IOSurfaceGetAllocSize(surface));
        IOSurfaceUnlock(surface, 0, NULL);
        id<MTLTexture> ios = [device newTextureWithDescriptor:td iosurface:surface plane:0];
        if (!ios) { CFRelease(surface); return fail(@"iosurface texture failed"); }
        pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = ios;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        cb = [queue commandBuffer];
        re = [cb renderCommandEncoderWithDescriptor:pass];
        [re setRenderPipelineState:rpso];
        [re drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        [re endEncoding];
        [cb commit];
        [cb waitUntilCompleted];
        if (cb.status != MTLCommandBufferStatusCompleted) return fail(cb.error.localizedDescription ?: @"command failed");
        IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL);
        uint8_t *base = IOSurfaceGetBaseAddress(surface);
        uint8_t spix[4];
        memcpy(spix, base + 4 * 32 + 4 * 4, 4);
        IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL);
        printf("iosurface: [%u, %u, %u, %u]\n", spix[0], spix[1], spix[2], spix[3]);
        CFRelease(surface);
        if (abs((int)spix[0] - 64) > 1 || abs((int)spix[1] - 128) > 1 || abs((int)spix[2] - 191) > 1)
            return fail(@"iosurface pixel mismatch");
        if (argc==3 && extended(device,queue,kernel)) return 1;
        printf("plugin test passed\n");
    }
    return 0;
}
