// Opt-in offscreen acceptance only. Compiled, never launched by test-io.sh.
// Use the offscreen bundle with a prepared runtime, never the desktop bundle.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>

@interface NSObject (RNIOOpen)
- (instancetype)initWithAcceleratorPort:(unsigned)port;
@end

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "io_offscreen:%d: %s\n", __LINE__, #x); return 1; } } while (0)

static int verify(id<MTLDevice> dev, NSURL *url, const uint8_t *src) {
    NSError *error = nil;
    id<MTLIOCommandQueue> q = [dev newIOCommandQueueWithDescriptor:[MTLIOCommandQueueDescriptor new] error:&error];
    id<MTLIOFileHandle> f = [dev newIOFileHandleWithURL:url error:&error];
    id<MTLIOFileHandle> old = [dev newIOHandleWithURL:url error:&error];
    CHECK(q && f && old && !error);
    id<MTLBuffer> priv = [dev newBufferWithLength:256 options:MTLResourceStorageModePrivate];
    id<MTLBuffer> cpu = [dev newBufferWithLength:256 options:MTLResourceStorageModeShared];
    id<MTLBuffer> back = [dev newBufferWithLength:9*256 options:MTLResourceStorageModeShared];
    MTLTextureDescriptor *d = [MTLTextureDescriptor new];
    d.textureType = MTLTextureType2DArray;
    d.pixelFormat = MTLPixelFormatRGBA8Unorm;
    d.width = d.height = 16;
    d.arrayLength = 2;
    d.mipmapLevelCount = 2;
    d.storageMode = MTLStorageModePrivate;
    d.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> texture = [dev newTextureWithDescriptor:d];
    id<MTLSharedEvent> ready = [dev newSharedEvent];
    CHECK(priv && cpu.contents && back.contents && texture && ready);
    memset(cpu.contents, 0xa5, 256);
    memset(back.contents, 0x6d, back.length);
    uint8_t raw[16] = {0};
    id<MTLIOCommandBuffer> init = [q commandBuffer];
    id<MTLIOCommandBuffer> load = [q commandBuffer];
    CHECK(init && load);
    [init enqueue];
    [init loadBuffer:priv offset:0 size:256 sourceHandle:f sourceHandleOffset:512];
    [init loadTexture:texture slice:1 level:1 size:MTLSizeMake(8,8,1)
        sourceBytesPerRow:32 sourceBytesPerImage:0 destinationOrigin:MTLOriginMake(0,0,0)
        sourceHandle:f sourceHandleOffset:512];
    [q enqueueBarrier];
    [load loadBytes:raw size:16 sourceHandle:old sourceHandleOffset:13];
    [load loadBuffer:cpu offset:17 size:49 sourceHandle:f sourceHandleOffset:11];
    [load loadBuffer:priv offset:5 size:71 sourceHandle:f sourceHandleOffset:31];
    [load addBarrier];
    [load loadTexture:texture slice:1 level:1 size:MTLSizeMake(3,4,1)
        sourceBytesPerRow:17 sourceBytesPerImage:0 destinationOrigin:MTLOriginMake(2,3,0)
        sourceHandle:f sourceHandleOffset:37];
    [load signalEvent:ready value:7];
    __block NSUInteger calls = 0;
    [load addCompletedHandler:^(id<MTLIOCommandBuffer> done) {
        [done waitUntilCompleted];
        if (done.status == MTLIOStatusComplete && !done.error) ++calls;
    }];
    [load commit];
    [init commit];
    // The ordinary command queue can be committed without a CPU completion wait.
    id<MTLCommandQueue> queue = [dev newCommandQueue];
    id<MTLCommandBuffer> cmd = [queue commandBuffer];
    [cmd encodeWaitForEvent:ready value:7];
    id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
    CHECK(blit);
    [blit copyFromBuffer:priv sourceOffset:0 toBuffer:back destinationOffset:0 size:256];
    [blit copyFromTexture:texture sourceSlice:1 sourceLevel:1 sourceOrigin:MTLOriginMake(0,0,0)
        sourceSize:MTLSizeMake(8,8,1) toBuffer:back destinationOffset:256
        destinationBytesPerRow:256 destinationBytesPerImage:0];
    [blit endEncoding];
    [cmd commit];
    [load waitUntilCompleted];
    [init waitUntilCompleted];
    if (ready.signaledValue < 7) {
        // Drain even the failed test's consumer. Never claim publication.
        ready.signaledValue = 7;
        [cmd waitUntilCompleted];
        NSLog(@"Missing I/O signal %@ %@", init.error, load.error);
        return 1;
    }
    [cmd waitUntilCompleted];
    if (init.error || load.error) NSLog(@"Metal I/O error %@ %@",init.error,load.error);
    CHECK(init.status == MTLIOStatusComplete && load.status == MTLIOStatusComplete && calls == 1);
    CHECK(!memcmp(raw,src+13,16));
    uint8_t expect[256];
    memset(expect,0xa5,sizeof(expect));
    memcpy(expect+17,src+11,49);
    CHECK(!memcmp(cpu.contents,expect,sizeof(expect)));
    CHECK(cmd.status == MTLCommandBufferStatusCompleted && !cmd.error);
    memset(expect,0xa5,sizeof(expect));
    memcpy(expect+5,src+31,71);
    CHECK(!memcmp(back.contents,expect,sizeof(expect)));
    for (unsigned y=0; y<8; ++y) {
        memset(expect,0x6d,sizeof(expect));
        memset(expect,0xa5,32);
        if (y >= 3 && y < 7) memcpy(expect+8,src+37+17*(y-3),12);
        CHECK(!memcmp((uint8_t *)back.contents+(y+1)*256,expect,sizeof(expect)));
    }
    puts("Metal I/O offscreen: raw, Shared and Private buffers, mip 1 slice 1, pixel and padding readback passed");
    return 0;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 3 || strcmp(argv[1],"--offscreen")) return 2;
        NSString *path = @(argv[2]);
        CHECK(path.isAbsolutePath && [path.lastPathComponent isEqual:@"RedNaviM2VDriver.bundle"]);
        CHECK([[NSBundle bundleWithPath:path] loadAndReturnError:NULL]);
        Class wrapper = NSClassFromString(@"RedNaviM2VDevice");
        id<MTLDevice> device = [[wrapper alloc] initWithAcceleratorPort:0];
        CHECK(device);
        uint8_t src[768];
        for (unsigned i=0; i<512; ++i) src[i]=(uint8_t)(i*23+3);
        memset(src+512,0xa5,256);
        NSURL *url = [NSURL fileURLWithPath:[NSTemporaryDirectory()
            stringByAppendingPathComponent:[NSUUID UUID].UUIDString]];
        CHECK([[NSData dataWithBytes:src length:sizeof(src)] writeToURL:url
            options:NSDataWritingWithoutOverwriting error:NULL]);
        int result = verify(device,url,src);
        CHECK([[NSFileManager defaultManager] removeItemAtURL:url error:NULL]);
        return result;
    }
}
