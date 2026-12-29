// RX 7600 offscreen test. The GPU, IOSurface and standard encoders are real.
// Only the display endpoint is a fixture. No DCN service is opened.
#import "scanout_device.h"
#import "target_output.h"
#import "rn_target_transport.h"
#define REQUIRE(x) do { if (!(x)) { fprintf(stderr,"native:%d %s\n",__LINE__,#x); abort(); } } while (0)
@protocol RNTestDeviceLimits
- (NSUInteger)iosurfaceReadOnlyTextureAlignmentBytes;
- (NSUInteger)iosurfaceTextureAlignmentBytes;
- (NSUInteger)maxTextureWidth2D;
- (NSUInteger)maxTextureHeight2D;
- (NSUInteger)maxFragmentTextures;
- (NSUInteger)requiredLinearTextureBytesPerRowForDescriptor:(MTLTextureDescriptor *)desc;
- (NSUInteger)minConstantBufferAlignmentBytes;
- (BOOL)supportsMemorylessRenderTargets;
@end
static IOSurfaceRef surface;
static unsigned tickets, ready, aborted;
static BOOL refuse, busy;
static char linkStorage;
#ifdef RN_TEST_SNAPSHOT
// The test redirects allocation in commands.m only. Keep borrowed handles
// to the actual rotating private buffers, owned by the test device's pool.
static rn_m2v_buffer *slots[RN_TARGET_MAX_SLOTS];
static rn_m2v_device *gpu;
static unsigned slotCount, lastReady;
int rn_test_target_new(rn_m2v_device *dev,uint32_t w,uint32_t h,uint64_t pitch,
                       rn_m2v_buffer **b,rn_m2v_texture **t,char *err,size_t n) {
    int rc=rn_m2v_target_new(dev,w,h,pitch,b,t,err,n);
    if (!rc) { REQUIRE(slotCount<RN_TARGET_MAX_SLOTS); gpu=dev; slots[slotCount++]=*b; }
    return rc;
}
static void verifySlot(const void *expected) {
    char error[512]={0};
    rn_m2v_queue *q=NULL;
    rn_m2v_command *cmd=NULL;
    rn_m2v_buffer *dst=NULL;
    REQUIRE(slotCount==RN_TARGET_MAX_SLOTS && lastReady<slotCount && !rn_m2v_queue_new(gpu,&q,error,sizeof(error)));
    REQUIRE(!rn_m2v_buffer_new(gpu,7680*1080,&dst,error,sizeof(error)));
    REQUIRE(!rn_m2v_command_new(q,&cmd,error,sizeof(error)));
    REQUIRE(!rn_m2v_blit_begin(cmd,error,sizeof(error)));
    REQUIRE(!rn_m2v_blit_copy_buffer_to_buffer(cmd,slots[lastReady],0,dst,0,7680*1080,error,sizeof(error)));
    rn_m2v_blit_end(cmd);
    REQUIRE(!rn_m2v_command_commit(cmd,error,sizeof(error)));
    REQUIRE(rn_m2v_buffer_contents(dst) && !memcmp(rn_m2v_buffer_contents(dst),expected,7680*1080));
    rn_m2v_command_release(cmd);
    rn_m2v_buffer_release(dst);
    rn_m2v_queue_release(q);
}
#endif
struct rn_target_link *rn_target_open(void) { return (void *)&linkStorage; }
void rn_target_close(struct rn_target_link *link) {}
int rn_target_begin(struct rn_target_link *link, uint32_t id, const uint64_t *addresses,
                    struct rn_target_ticket *ticket) { abort(); }
int rn_target_begin_native(struct rn_target_link *link, uint32_t id, const uint64_t *addresses,
                           struct rn_target_ticket *ticket) {
    abort();
}
unsigned rn_target_native_count(const struct rn_target_link *link) { return RN_TARGET_MAX_SLOTS; }
int rn_target_begin_wide(struct rn_target_link *link, uint32_t id, const uint64_t *addresses,
                         struct rn_target_ticket *ticket) {
    REQUIRE(link && id == IOSurfaceGetID(surface));
    for (unsigned i=0;i<RN_TARGET_MAX_SLOTS;i++) {
        REQUIRE(addresses[i]);
        for (unsigned j=0;j<i;j++) REQUIRE(addresses[i]!=addresses[j]);
    }
    REQUIRE(addresses[0] && addresses[1] && addresses[2] && addresses[0]!=addresses[1] &&
            addresses[1]!=addresses[2] && addresses[2]!=addresses[0]);
    if (busy) return 0;
    unsigned slot=tickets%RN_TARGET_MAX_SLOTS;
    *ticket=(struct rn_target_ticket){++tickets,slot,7};
    return 1;
}
int rn_target_finish(struct rn_target_link *link, struct rn_target_ticket ticket, uint32_t seed, int publish) {
    REQUIRE(link && ticket.epoch==7 && ticket.token && ticket.slot==(ticket.token-1)%RN_TARGET_MAX_SLOTS);
    if (!publish) { aborted++; return 1; }
    REQUIRE(seed && seed == IOSurfaceGetSeed(surface));
    if (refuse) return 0;
#ifdef RN_TEST_SNAPSHOT
    lastReady=ticket.slot;
#endif
    ready++;
    return 1;
}
static void finish(id<MTLCommandBuffer> b) {
    [b commit];
    [b waitUntilCompleted];
    if (b.error) NSLog(@"%@",b.error);
    REQUIRE(b.status==MTLCommandBufferStatusCompleted);
}
static void check(const uint32_t *pixels,uint32_t color) {
    for (unsigned i=0;i<1920*1080;i++) {
        if (pixels[i]!=color) {
            fprintf(stderr,"pixel %u got %08x expected %08x\n",i,pixels[i],color);
            abort();
        }
    }
}
// Strided BGRA data must survive both IOSurface upload and render-store.
// Vary every pixel so an incorrect stride cannot pass with a flat color.
static void checkSurfacePitch(id<MTLDevice> device, NSUInteger w, NSUInteger h, NSUInteger supplied) { @autoreleasepool {
    NSUInteger pitch=supplied ?: IOSurfaceAlignProperty(kIOSurfaceBytesPerRow,w*4);
    id<RNTestDeviceLimits> caps=(id)device;
    REQUIRE(pitch>=w*4 && caps.iosurfaceTextureAlignmentBytes && caps.iosurfaceReadOnlyTextureAlignmentBytes);
    if (supplied) REQUIRE(!(pitch % 4));
    else REQUIRE(!(pitch%caps.iosurfaceTextureAlignmentBytes) && !(pitch%caps.iosurfaceReadOnlyTextureAlignmentBytes));
    IOSurfaceRef s=IOSurfaceCreate((__bridge CFDictionaryRef)@{
        (id)kIOSurfaceWidth:@(w),(id)kIOSurfaceHeight:@(h),(id)kIOSurfaceBytesPerRow:@(pitch),
        (id)kIOSurfaceBytesPerElement:@4,(id)kIOSurfacePixelFormat:@(0x42475241)});
    REQUIRE(s && IOSurfaceGetBytesPerRow(s)==pitch && !IOSurfaceLock(s,0,NULL));
    uint8_t *base=IOSurfaceGetBaseAddress(s);
    REQUIRE(base);
    for (NSUInteger y=0;y<h;y++)
        for (NSUInteger x=0;x<w;x++)
            ((uint32_t *)(base+y*pitch))[x]=0xff000000u | (uint32_t)(y*w+x);
    REQUIRE(!IOSurfaceUnlock(s,0,NULL));
    MTLTextureDescriptor *d=[MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                width:w height:h mipmapped:NO];
    d.storageMode=MTLStorageModeShared;
    d.usage=MTLTextureUsageShaderRead;
    NSUInteger linear=[caps requiredLinearTextureBytesPerRowForDescriptor:d];
    REQUIRE(linear>=w*4);
    id<MTLCommandQueue> queue=[device newCommandQueue];
    id<MTLTexture> src=[device newTextureWithDescriptor:d iosurface:s plane:0];
    id<MTLBuffer> buf=[device newBufferWithLength:linear*h options:MTLResourceStorageModeShared];
    REQUIRE(queue && src && buf);
    id<MTLCommandBuffer> cb=[queue commandBuffer];
    id<MTLBlitCommandEncoder> blit=[cb blitCommandEncoder];
    REQUIRE(blit);
    [blit copyFromTexture:src sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0)
           sourceSize:MTLSizeMake(w,h,1) toBuffer:buf destinationOffset:0
           destinationBytesPerRow:linear destinationBytesPerImage:linear*h];
    [blit endEncoding];
    finish(cb);
    REQUIRE(buf.contents);
    for (NSUInteger y=0;y<h;y++)
        for (NSUInteger x=0;x<w;x++)
            REQUIRE(((uint32_t *)((uint8_t *)buf.contents+y*linear))[x]==(0xff000000u | (uint32_t)(y*w+x)));
    d.usage=MTLTextureUsageShaderRead|MTLTextureUsageRenderTarget;
    id<MTLTexture> dst=[device newTextureWithDescriptor:d iosurface:s plane:0];
    REQUIRE(dst);
    MTLRenderPassDescriptor *pass=[MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture=dst;
    pass.colorAttachments[0].loadAction=MTLLoadActionClear;
    pass.colorAttachments[0].storeAction=MTLStoreActionStore;
    pass.colorAttachments[0].clearColor=MTLClearColorMake(1,0,1,1);
    cb=[queue commandBuffer];
    id<MTLRenderCommandEncoder> enc=[cb renderCommandEncoderWithDescriptor:pass];
    REQUIRE(enc);
    [enc endEncoding];
    finish(cb);
    REQUIRE(!IOSurfaceLock(s,kIOSurfaceLockReadOnly,NULL));
    base=IOSurfaceGetBaseAddress(s);
    REQUIRE(base);
    for (NSUInteger y=0;y<h;y++)
        for (NSUInteger x=0;x<w;x++)
            REQUIRE(((uint32_t *)(base+y*pitch))[x]==0xffff00ffu);
    REQUIRE(!IOSurfaceUnlock(s,kIOSurfaceLockReadOnly,NULL));
    CFRelease(s);
    printf("IOSurface %lux%lu pitch %lu, linear %lu: upload + render-store passed\n",
           (unsigned long)w,(unsigned long)h,(unsigned long)pitch,(unsigned long)linear);
} }
int main(int argc,const char **argv) { @autoreleasepool {
    REQUIRE(argc==3);
    id<MTLDevice,RNScanoutTestDevice> device=rn_open_test_device(argv[1],argv[2]);
    REQUIRE(device);
    id<RNTestDeviceLimits> caps=(id)device;
    NSUInteger align=caps.minConstantBufferAlignmentBytes;
    REQUIRE(!caps.supportsMemorylessRenderTargets && align>=256 && !(align&(align-1)));
    REQUIRE(caps.maxFragmentTextures==128);
    REQUIRE(caps.maxTextureWidth2D>=1920 && caps.maxTextureHeight2D>=1080);
    printf("limits 2D %lux%lu alignment %lu\n",(unsigned long)caps.maxTextureWidth2D,
           (unsigned long)caps.maxTextureHeight2D,(unsigned long)align);
    // Exercise both menu bar strips and the affected Qt window without
    // letting any of these small surfaces enter the scanout fixture.
    checkSurfacePitch(device,44,30,0);
    checkSurfacePitch(device,1876,30,0);
    checkSurfacePitch(device,875,600,0);
    // RenderBox icon rows rejected by the Simulator deserializer when the
    // device advertised system allocation alignment for existing surfaces.
    checkSurfacePitch(device,17,17,0x44);
    checkSurfacePitch(device,146,146,0x248);
    checkSurfacePitch(device,15,17,0x44);
    RNM2VEnableTargets(device);
    id<MTLCommandQueue> q=[device newCommandQueue];
    surface=IOSurfaceCreate((__bridge CFDictionaryRef)@{
        (id)kIOSurfaceWidth:@1920,(id)kIOSurfaceHeight:@1080,(id)kIOSurfaceBytesPerRow:@7680,
        (id)kIOSurfaceBytesPerElement:@4,(id)kIOSurfacePixelFormat:@(0x42475241)});
    REQUIRE(surface && q);
    MTLTextureDescriptor *desc=[MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                  width:1920 height:1080 mipmapped:NO];
    desc.usage=MTLTextureUsageRenderTarget|MTLTextureUsageShaderRead;
    desc.storageMode=MTLStorageModeShared;
    MTLTextureDescriptor *narrow=[desc copy];
    narrow.width=129;
    NSUInteger row=[caps requiredLinearTextureBytesPerRowForDescriptor:narrow];
    NSUInteger pitchAlign=[device minimumLinearTextureAlignmentForPixelFormat:narrow.pixelFormat];
    REQUIRE(pitchAlign && row>=129*4 && row-129*4<pitchAlign && !(row%pitchAlign));
    REQUIRE(caps.iosurfaceReadOnlyTextureAlignmentBytes == caps.iosurfaceTextureAlignmentBytes);
    REQUIRE(caps.iosurfaceTextureAlignmentBytes == (IOSurfaceGetPropertyAlignment(kIOSurfaceBytesPerRow) ?: 64));
    REQUIRE(![caps requiredLinearTextureBytesPerRowForDescriptor:nil]);
    id<MTLTexture> tex=[device newTextureWithDescriptor:desc iosurface:surface plane:0];
    id<MTLBuffer> read=[device newBufferWithLength:7680*1080 options:MTLResourceStorageModeShared];
    REQUIRE(tex && read);
    MTLRenderPassDescriptor *pass=[MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture=tex;
    pass.colorAttachments[0].storeAction=MTLStoreActionStore;
    pass.colorAttachments[0].loadAction=MTLLoadActionClear;
    for (int i=0; i<10; i++) { @autoreleasepool {
        busy=i==0;
        refuse=i==8;
        uint32_t value=(i&1)?0xffff0000:0xff0000ff;
        pass.colorAttachments[0].clearColor=MTLClearColorMake(i&1,0,!(i&1),1);
        uint32_t before=IOSurfaceGetSeed(surface);
        id<MTLCommandBuffer> cb=[q commandBuffer];
        id<MTLRenderCommandEncoder> enc=[cb renderCommandEncoderWithDescriptor:pass];
        REQUIRE(enc);
        [enc endEncoding];
        if (i==7) {
            id<MTLBlitCommandEncoder> b=[cb blitCommandEncoder];
            REQUIRE(b); [b endEncoding];
        }
        finish(cb);
        REQUIRE(IOSurfaceGetSeed(surface)!=before && !IOSurfaceLock(surface,kIOSurfaceLockReadOnly,NULL));
        check(IOSurfaceGetBaseAddress(surface),value);
        REQUIRE(!IOSurfaceUnlock(surface,kIOSurfaceLockReadOnly,NULL));
        id<MTLCommandBuffer> reader=[q commandBuffer];
        id<MTLBlitCommandEncoder> blit=[reader blitCommandEncoder];
        [blit copyFromTexture:tex sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0)
              sourceSize:MTLSizeMake(1920,1080,1) toBuffer:read destinationOffset:0
              destinationBytesPerRow:7680 destinationBytesPerImage:7680*1080];
        [blit endEncoding];
        finish(reader);
        check(read.contents,value);
        printf("frame=%d tickets=%u ready=%u abort=%u IOSurface+GPU reader ok\n",i,tickets,ready,aborted);
    }}
    REQUIRE(tickets==9 && ready==7 && aborted==2);
#ifdef RN_TEST_SNAPSHOT
    pass.colorAttachments[0].loadAction=MTLLoadActionLoad;
    uint32_t *pattern=malloc(7680*1080);
    REQUIRE(pattern);
    for (unsigned i=0;i<6;i++) { @autoreleasepool {
        for (unsigned j=0;j<1920*1080;j++)
            pattern[j]=0xff000000u|((j*101u+i*5009u)&0xffffffu);
        REQUIRE(!IOSurfaceLock(surface,0,NULL));
        memcpy(IOSurfaceGetBaseAddress(surface),pattern,7680*1080);
        REQUIRE(!IOSurfaceUnlock(surface,0,NULL));
        uint32_t seed=IOSurfaceGetSeed(surface);
        id<MTLCommandBuffer> cb=[q commandBuffer];
        for (unsigned j=0;j<1+(i&1);j++) {
            id<MTLRenderCommandEncoder> e=[cb renderCommandEncoderWithDescriptor:pass];
            REQUIRE(e);
            [e endEncoding];
        }
        finish(cb);
        REQUIRE(tickets==10+i && ready==8+i && aborted==2 && IOSurfaceGetSeed(surface)!=seed);
        REQUIRE(!IOSurfaceLock(surface,kIOSurfaceLockReadOnly,NULL));
        REQUIRE(!memcmp(IOSurfaceGetBaseAddress(surface),pattern,7680*1080));
        REQUIRE(!IOSurfaceUnlock(surface,kIOSurfaceLockReadOnly,NULL));
        verifySlot(pattern);
        id<MTLCommandBuffer> next=[q commandBuffer];
        id<MTLBlitCommandEncoder> blit=[next blitCommandEncoder];
        [blit copyFromTexture:tex sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0)
            sourceSize:MTLSizeMake(1920,1080,1) toBuffer:read destinationOffset:0
            destinationBytesPerRow:7680 destinationBytesPerImage:7680*1080];
        [blit endEncoding];
        finish(next);
        REQUIRE(!memcmp(read.contents,pattern,7680*1080));
        printf("LOAD frame=%u slot=%u IOSurface, private buffer and GPU reader match\n",i,lastReady);
    }}
    // Even when the IOSurface can be patched, each private slot has an
    // unrelated previous occupant. Compare every pixel on both sides.
    NSError *error=nil;
    NSData *libData=[NSData dataWithContentsOfFile:@"/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib"];
    REQUIRE(libData.length);
    dispatch_data_t data=dispatch_data_create(libData.bytes,libData.length,NULL,DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    id<MTLLibrary> core=[device newLibraryWithData:data error:&error];
    MTLRenderPipelineDescriptor *pd=[MTLRenderPipelineDescriptor new];
    pd.vertexFunction=[core newFunctionWithName:@"ViewportToNDC"];
    pd.fragmentFunction=[core newFunctionWithName:@"ColorFill"];
    pd.colorAttachments[0].pixelFormat=MTLPixelFormatBGRA8Unorm;
    id<MTLRenderPipelineState> pso=[device newRenderPipelineStateWithDescriptor:pd error:&error];
    REQUIRE(pso);
    for (unsigned i=0; i<8; i++) { @autoreleasepool {
        if (i==2) {
            REQUIRE(!IOSurfaceLock(surface,0,NULL));
            ((uint32_t *)IOSurfaceGetBaseAddress(surface))[0]=pattern[0]=0xff123456u;
            REQUIRE(!IOSurfaceUnlock(surface,0,NULL));
        }
        pass.renderTargetWidth=i==5 ? 1920 : 0;
        pass.renderTargetHeight=i==5 ? 1080 : 0;
        id<MTLCommandBuffer> cb=[q commandBuffer];
        id<MTLRenderCommandEncoder> e=[cb renderCommandEncoderWithDescriptor:pass];
        REQUIRE(e);
        const float v[]={-1,-1,3,-1,-1,3}, uv[]={0,1,2,1,0,-1};
        const float fills[][4]={{1,0,0,1},{0,1,0,1}};
        const float mvp[]={1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1};
        // The two edits are small but their bounding box covers most of the
        // frame. An external write at i=2 must still force a full export.
        const BOOL distant=i==1 || i==2 || i==4;
        const unsigned x0=1344-64*i, x1=32+64*i;
        MTLScissorRect rects[]={{x0,720,576,360},{x1,32,64,64}};
        for (unsigned draw=0; draw<(distant ? 2u : 1u); draw++) {
            if (draw && i==4) {
                // Continue on the same output with a second LOAD/STORE pass.
                [e endEncoding];
                e=[cb renderCommandEncoderWithDescriptor:pass];
                REQUIRE(e);
            }
            [e setRenderPipelineState:pso];
            [e setViewport:(MTLViewport){0,0,1920,1080,0,1}];
            if (i==6) [e setScissorRects:&rects[draw] count:1];
            else [e setScissorRect:rects[draw]];
            [e setVertexBytes:v length:sizeof(v) atIndex:0];
            [e setVertexBytes:uv length:sizeof(uv) atIndex:1];
            [e setVertexBytes:mvp length:sizeof(mvp) atIndex:2];
            [e setFragmentBytes:fills[draw] length:sizeof(fills[draw]) atIndex:0];
            [e drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        }
        [e endEncoding];
        if (i==7) {
            // A later public blit revokes the final-pass contract.
            id<MTLBlitCommandEncoder> b=[cb blitCommandEncoder];
            REQUIRE(b); [b endEncoding];
        }
        finish(cb);
        REQUIRE(ready==14+i-(i==7) && aborted==2);
        rn_m2v_output_usage usage={0};
        REQUIRE([(id<RNM2VQueueHandoff>)cb rnOutputUsage:&usage]);
        printf("snapshot %u slot %u exported %llu region %llu\n",i,lastReady,
               (unsigned long long)usage.export_bytes,(unsigned long long)usage.region_bytes);
        for (unsigned y=720; y<1080; y++)
            for (unsigned x=x0; x<x0+576; x++) pattern[y*1920+x]=0xffff0000u;
        if (distant) for (unsigned y=32; y<96; y++)
            for (unsigned x=x1; x<x1+64; x++) pattern[y*1920+x]=0xff00ff00u;
        REQUIRE(!IOSurfaceLock(surface,kIOSurfaceLockReadOnly,NULL));
        REQUIRE(!memcmp(IOSurfaceGetBaseAddress(surface),pattern,7680*1080));
        REQUIRE(!IOSurfaceUnlock(surface,kIOSurfaceLockReadOnly,NULL));
        if (i!=7) verifySlot(pattern);
        const uint64_t patchBytes=(576*360+(distant ? 64*64 : 0))*4;
        if (i==2 || i==7) REQUIRE(!usage.region_bytes && usage.export_bytes>=7680*1080);
        else REQUIRE(usage.region_bytes==patchBytes && usage.export_bytes==usage.region_bytes);
    }}
    free(pattern);
#endif
    CFRelease(surface);
    puts("Native Metal offscreen host coherence passed. DCN endpoint simulated.");
} }
