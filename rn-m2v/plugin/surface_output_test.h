// Offscreen-only workload, included by ws_compositor.m. No display lease.
// Refuse to count an ordinary full sync as a successful optimization.
#import "target_output.h"

static BOOL verifyOutputPixels(IOSurfaceRef s, uint32_t outside, uint32_t inside) {
    if (IOSurfaceLock(s,kIOSurfaceLockReadOnly,NULL)) return NO;
    const uint8_t *base=IOSurfaceGetBaseAddress(s);
    BOOL ok=base!=NULL;
    size_t pitch=IOSurfaceGetBytesPerRow(s);
    for (unsigned y=0;ok && y<1080;y++) {
        const uint32_t *row=(const uint32_t *)(base+pitch*y);
        for (unsigned x=0;x<1920;x++) {
            BOOL patch=x>=1344 && y>=720;
            if (row[x]!=(patch ? inside : outside)) { ok=NO; break; }
        }
    }
    return !IOSurfaceUnlock(s,kIOSurfaceLockReadOnly,NULL) && ok;
}

static BOOL runSurfaceOutput(id<MTLDevice> device, id<MTLCommandQueue> queue,
                             id<MTLRenderPipelineState> pso, MTLTextureDescriptor *td,
                             id<MTLTexture> writer, IOSurfaceRef dst) {
    IOSurfaceRef src=writer.iosurface;
    id<MTLTexture> reader=[device newTextureWithDescriptor:td iosurface:src plane:0];
    id<MTLTexture> sink=[device newTextureWithDescriptor:td iosurface:dst plane:0];
    if (!reader || !sink || !IOSurfaceGetSeed(src)) return NO;
    const uint32_t green=0xff00ff00, red=0xffff0000, blue=0xff0000ff;
    for (unsigned i=0;i<3;i++) {
        id<MTLCommandBuffer> cb=[queue commandBuffer];
        MTLRenderPassDescriptor *pass=[MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture=writer;
        pass.colorAttachments[0].storeAction=MTLStoreActionStore;
        pass.colorAttachments[0].loadAction=i==1 ? MTLLoadActionLoad : MTLLoadActionClear;
        pass.colorAttachments[0].clearColor=MTLClearColorMake(0,i==0,i==2,1);
        id<MTLRenderCommandEncoder> enc=[cb renderCommandEncoderWithDescriptor:pass];
        if (!enc) return NO;
        if (i==1) {
            const float vertices[]={-1,-1,3,-1,-1,3}, uv[]={0,1,2,1,0,-1}, fill[]={1,0,0,1};
            const float mvp[]={1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1};
            [enc setRenderPipelineState:pso];
            [enc setViewport:(MTLViewport){0,0,1920,1080,0,1}];
            [enc setScissorRect:(MTLScissorRect){1344,720,576,360}];
            [enc setVertexBytes:vertices length:sizeof(vertices) atIndex:0];
            [enc setVertexBytes:uv length:sizeof(uv) atIndex:1];
            [enc setVertexBytes:mvp length:sizeof(mvp) atIndex:2];
            [enc setFragmentBytes:fill length:sizeof(fill) atIndex:0];
            [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        }
        [enc endEncoding];
        const uint32_t seed=IOSurfaceGetSeed(src);
        if (i==2) [(id<RNM2VQueueHandoff>)cb rnKeepOutputOnQueue:writer];
        if (![(id<RNDisplayCommit>)cb commitAndWaitUntilSubmitted]) return NO;
        if (i==2) {
            // This second wrapper must see the latest GPU image. The source
            // belongs to this queue until the ordinary store below.
            id<MTLCommandBuffer> next=[queue commandBuffer];
            id<MTLBlitCommandEncoder> blit=[next blitCommandEncoder];
            if (!blit) return NO;
            [blit copyFromTexture:reader toTexture:sink];
            [blit endEncoding];
            if (![(id<RNDisplayCommit>)next commitAndWaitUntilSubmitted] ||
                !verifyOutputPixels(dst,blue,blue)) return NO;
        }
        [cb waitUntilCompleted];
        rn_m2v_output_usage u={0};
        if (cb.error || ![(id<RNM2VQueueHandoff>)cb rnOutputUsage:&u] || u.mirrored!=1) return NO;
        if (i<2) {
            if (seed==IOSurfaceGetSeed(src) || !verifyOutputPixels(src,green,i ? red : green)) return NO;
            if (i==0 && (u.export_bytes<7680*1080 || u.region_bytes)) return NO;
            if (i==1 && (u.export_bytes!=576*360*4 || u.region_bytes!=u.export_bytes)) return NO;
        } else {
            if (u.local!=1 || u.export_bytes || seed!=IOSurfaceGetSeed(src)) return NO;
            id<MTLCommandBuffer> restore=[queue commandBuffer];
            pass.colorAttachments[0].loadAction=MTLLoadActionLoad;
            enc=[restore renderCommandEncoderWithDescriptor:pass];
            if (!enc) return NO;
            [enc endEncoding];
            if (![(id<RNDisplayCommit>)restore commitAndWaitUntilSubmitted] ||
                seed==IOSurfaceGetSeed(src) || !verifyOutputPixels(src,blue,blue)) return NO;
        }
    }
    puts("P0 offscreen: full baseline, 829440-byte patch, local writer, second wrapper and full host recovery passed");
    return YES;
}
