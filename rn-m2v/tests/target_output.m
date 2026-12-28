// Real compositor encoders, commit, retirement and IOSurface. The C functions
// below replace the GPU and display endpoints. Never opens a device or a service.
#import "objects.h"
#import "target_output.h"
#import "rn_target_transport.h"
#import <unistd.h>

#define CHECK(e) do { if (!(e)) { fprintf(stderr, "target:%d %s\n", __LINE__, #e); abort(); } } while (0)
enum { bytes = 7680 * 1080 };
static unsigned char staging[bytes];
static char spare[16];
static rn_m2v_texture *original = (void *)&spare[0], *chosen;
static BOOL refuseExport;
static unsigned exports, restored, nativeRequests;
static unsigned snapshots;
static BOOL rejectSnapshot;
static unsigned allocated, acquired, published, aborted, readbacks, localRequests;
static uint32_t outputSeed;
static BOOL busy, failPublish, allowLocal, failCopy;
static dispatch_semaphore_t fence;
static int failAt;

struct rn_target_link *rn_target_open(void) { return (void *)&spare[1]; }
void rn_target_close(struct rn_target_link *link) {}
int rn_target_begin(struct rn_target_link *link, uint32_t id, const uint64_t *addresses,
                    struct rn_target_ticket *ticket) {
    CHECK(link && id && addresses[0] && addresses[0]!=addresses[2]);
    if (busy) return 0;
    *ticket=(struct rn_target_ticket){++acquired, 1, 9};
    return 1;
}
unsigned rn_target_native_count(const struct rn_target_link *link) { return 3; }
int rn_target_begin_wide(struct rn_target_link *link, uint32_t id, const uint64_t *addresses,
                         struct rn_target_ticket *ticket) { abort(); }
int rn_target_begin_native(struct rn_target_link *link, uint32_t id, const uint64_t *addresses,
                           struct rn_target_ticket *ticket) {
    nativeRequests++;
    return rn_target_begin(link,id,addresses,ticket);
}
// The fake C handles have no backing image. Exercise the generic fallback.
int rn_m2v_command_plan_snapshot(rn_m2v_command *cmd, const rn_m2v_buffer *b, const rn_m2v_texture *s) {
    return 1;
}
int rn_m2v_command_export_target(rn_m2v_command *cmd, const rn_m2v_buffer *b, const rn_m2v_texture *s) {
    CHECK(b==(void *)&spare[3] && s==original);
    if (refuseExport) return 1;
    exports++;
    return 0;
}
int rn_m2v_blit_copy_texture(rn_m2v_command *cmd, rn_m2v_texture *src, rn_m2v_texture *dst, char *e, size_t n) {
    CHECK(src==(void *)&spare[6] && dst==original);
    restored++;
    return 0;
}
int rn_target_finish(struct rn_target_link *link, struct rn_target_ticket t, uint32_t seed, int ready) {
    CHECK(link && t.token && t.slot==1 && t.epoch==9);
    if (!ready) {
        CHECK(failCopy ? seed!=0 : seed==0);
        aborted++;
        return 1;
    }
    CHECK(seed);
    if (failPublish) return 0;
    outputSeed=seed;
    published++;
    return 1;
}
int rn_m2v_target_new(rn_m2v_device *dev, uint32_t w, uint32_t h, uint64_t pitch,
                      rn_m2v_buffer **buffer, rn_m2v_texture **texture, char *err, size_t n) {
    CHECK(dev && w==1920 && h==1080 && pitch==7680);
    unsigned i=allocated++ % 3;
    *buffer=(void *)&spare[2+i];
    *texture=(void *)&spare[5+i];
    return 0;
}
uint64_t rn_m2v_buffer_gpu_address(const rn_m2v_buffer *b) { return (uintptr_t)b; }
int rn_m2v_buffer_new(rn_m2v_device *d, uint64_t len, rn_m2v_buffer **b, char *err, size_t n) {
    CHECK(len==bytes);
    *b=(void *)&spare[8];
    return 0;
}
void *rn_m2v_buffer_contents(rn_m2v_buffer *b) { CHECK(b==(void *)&spare[8]); return staging; }
void rn_m2v_buffer_release(rn_m2v_buffer *b) {}
void rn_m2v_texture_release(rn_m2v_texture *t) {}
int rn_m2v_queue_new(rn_m2v_device *d, rn_m2v_queue **q, char *e, size_t n) { *q=(void *)&spare[9]; return 0; }
void rn_m2v_queue_release(rn_m2v_queue *q) {}
int rn_m2v_command_new(rn_m2v_queue *q, rn_m2v_command **c, char *e, size_t n) {
    CHECK(q==(void *)&spare[9]); *c=(void *)&spare[10]; return 0;
}
void rn_m2v_command_release(rn_m2v_command *c) {}
int rn_m2v_blit_begin(rn_m2v_command *c, char *e, size_t n) { return 0; }
int rn_m2v_blit_copy_texture_to_buffer(rn_m2v_command *c, rn_m2v_texture *src,
        uint32_t slice, uint32_t level, uint32_t x, uint32_t y, uint32_t z,
        uint32_t w, uint32_t h, uint32_t depth, rn_m2v_buffer *dst,
        uint64_t off, uint64_t row, uint64_t image, uint32_t opts, char *err, size_t len) {
    CHECK(src==original && dst==(void *)&spare[3]);
    CHECK(!slice && !level && !x && !y && !z && !off && !opts);
    CHECK(w==1920 && h==1080 && depth==1 && row==7680 && image==bytes);
    snapshots++;
    return rejectSnapshot;
}
int rn_m2v_blit_copy_buffer_to_buffer(rn_m2v_command *c, rn_m2v_buffer *src, uint64_t x,
                                      rn_m2v_buffer *dst, uint64_t y, uint64_t count, char *e, size_t n) {
    CHECK(src==(void *)&spare[3] && dst==(void *)&spare[8] && !x && !y && count==bytes);
    for (unsigned i=0; i<bytes; i++) staging[i]=(i*31+3) & 255;
    readbacks++;
    return failCopy;
}
void rn_m2v_blit_end(rn_m2v_command *c) {}
int rn_m2v_command_commit(rn_m2v_command *c, char *err, size_t n) { CHECK(c==(void *)&spare[10]); return 0; }
int rn_m2v_render_begin_samples(rn_m2v_command *cmd, const rn_m2v_render_color_pass *colors, uint32_t n,
        const rn_m2v_render_depth_pass *depth, const rn_m2v_render_stencil_pass *stencil,
        const rn_m2v_render_pass_info *info, const float (*xy)[2], uint32_t count, char *err, size_t len) {
    CHECK(n==1 && colors && colors[0].texture);
    chosen=colors[0].texture;
    return 0;
}
void rn_m2v_render_end(rn_m2v_command *c) {}
int rn_m2v_command_keep_local(rn_m2v_command *c, const rn_m2v_texture *t) {
    CHECK(t==original); localRequests++; return !allowLocal;
}
int rn_m2v_render_set_fragment_texture(rn_m2v_command *c, rn_m2v_texture *t, uint32_t i, char *e, size_t n) {
    return 0;
}
@interface MockDevice : NSObject @end
@implementation MockDevice
- (rn_m2v_device *)rnHandle { return (void *)&spare[11]; }
@end
@interface RedNaviM2VCommandBuffer (SubmitSPI)
- (BOOL)commitAndWaitUntilSubmitted;
@end
@interface TestCommand : RedNaviM2VCommandBuffer @end
@implementation TestCommand
- (BOOL)rnSubmit {
    if (failAt==1) [self recordFailure:@"submission refused"];
    return failAt!=1;
}
- (BOOL)rnAwaitSchedule { return YES; }
- (void)rnAwaitRetirement {
    if (fence) CHECK(!dispatch_semaphore_wait(fence,dispatch_time(DISPATCH_TIME_NOW,3*NSEC_PER_SEC)));
    if (failAt==2) [self recordFailure:@"retirement failed"];
}
@end

static TestCommand *encode(RedNaviM2VQueue *queue, MTLRenderPassDescriptor *pass,
                           RNM2VOutputContract contract, BOOL direct, BOOL alias) {
    TestCommand *cb=[TestCommand new];
    cb.queue=queue;
    chosen=NULL;
    id<MTLRenderCommandEncoder> enc=[(id<RNM2VFinalOutput>)cb rnFinalEncoder:pass contract:contract];
    CHECK(enc && chosen==(direct ? (void *)&spare[6] : original));
    if (alias) [enc setFragmentTexture:pass.colorAttachments[0].texture atIndex:0];
    [enc endEncoding];
    return cb;
}

static TestCommand *standard(RedNaviM2VQueue *queue, MTLRenderPassDescriptor *pass, BOOL direct, BOOL alias) {
    TestCommand *cb=[TestCommand new];
    cb.queue=queue;
    chosen=NULL;
    id<MTLRenderCommandEncoder> enc=[(id<MTLCommandBuffer>)cb renderCommandEncoderWithDescriptor:pass];
    CHECK(enc && chosen==(direct ? (void *)&spare[6] : original));
    if (alias) [enc setFragmentTexture:pass.colorAttachments[0].texture atIndex:0];
    [enc endEncoding];
    return cb;
}

int main(void) {
    @autoreleasepool {
        alarm(15);
        IOSurfaceRef s=IOSurfaceCreate((__bridge CFDictionaryRef)@{
            (id)kIOSurfaceWidth:@1920,(id)kIOSurfaceHeight:@1080,(id)kIOSurfaceBytesPerRow:@7680,
            (id)kIOSurfaceBytesPerElement:@4,(id)kIOSurfacePixelFormat:@(0x42475241)});
        CHECK(s && !IOSurfaceLock(s,0,NULL));
        memset(IOSurfaceGetBaseAddress(s),0x55,bytes);
        CHECK(!IOSurfaceUnlock(s,0,NULL));
        RedNaviM2VQueue *queue=[RedNaviM2VQueue new];
        queue.device=[MockDevice new];
        RedNaviM2VTexture *tex=[RedNaviM2VTexture new];
        tex.width=1920; tex.height=1080; tex.iosurface=s; tex.device=queue.device;
        tex.usage=MTLTextureUsageRenderTarget; tex.handle=original; tex.pixelFormat=MTLPixelFormatBGRA8Unorm;
        MTLRenderPassDescriptor *pass=[MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture=(id)tex;
        pass.colorAttachments[0].loadAction=MTLLoadActionClear;
        pass.colorAttachments[0].storeAction=MTLStoreActionStore;
        RNM2VOutputContract full={YES,YES,YES}, none={NO,NO,NO};
        CHECK([encode(queue,pass,full,NO,NO) commitAndWaitUntilSubmitted]); // ordinary client
        RNM2VEnableTargets(queue.device);
        for (int i=0;i<7;i++) {
            RNM2VOutputContract invalid={!!(i&1),!!(i&2),!!(i&4)};
            CHECK([encode(queue,pass,invalid,NO,NO) commitAndWaitUntilSubmitted]);
        }
        pass.colorAttachments[0].loadAction=MTLLoadActionLoad;
        CHECK([encode(queue,pass,full,NO,NO) commitAndWaitUntilSubmitted]);
        pass.colorAttachments[0].loadAction=MTLLoadActionClear;
        CHECK(!allocated);
        busy=YES;
        CHECK([encode(queue,pass,full,NO,NO) commitAndWaitUntilSubmitted]);
        busy=NO;
        CHECK(allocated==3 && !acquired);
        uint32_t before=IOSurfaceGetSeed(s);
        CHECK([encode(queue,pass,full,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(published==1 && outputSeed==IOSurfaceGetSeed(s) && before!=outputSeed && !readbacks);
        CHECK(*(unsigned char *)IOSurfaceGetBaseAddress(s)==0x55);
        before=outputSeed;
        CHECK(![encode(queue,pass,full,YES,YES) commitAndWaitUntilSubmitted]);
        failAt=1;
        CHECK(![encode(queue,pass,full,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(aborted==2 && published==1 && before==IOSurfaceGetSeed(s));
        failAt=0;
        failPublish=YES;
        CHECK([encode(queue,pass,full,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(aborted==3 && published==1 && readbacks==1);
        CHECK(!IOSurfaceLock(s,kIOSurfaceLockReadOnly,NULL));
        CHECK(!memcmp(staging,IOSurfaceGetBaseAddress(s),bytes));
        CHECK(!IOSurfaceUnlock(s,kIOSurfaceLockReadOnly,NULL));
        CHECK([encode(queue,pass,full,NO,NO) commitAndWaitUntilSubmitted]); // quarantine
        RNM2VEnableTargets(queue.device);
        failCopy=YES;
        CHECK(![encode(queue,pass,full,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(readbacks==2 && published==1);
        failCopy=failPublish=NO;
        RNM2VEnableTargets(queue.device);
        failAt=2;
        before=IOSurfaceGetSeed(s);
        CHECK(![encode(queue,pass,full,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(IOSurfaceGetSeed(s)==before && published==1 && aborted==4);
        failAt=0;
        CHECK([encode(queue,pass,full,NO,NO) commitAndWaitUntilSubmitted]);
        before=IOSurfaceGetSeed(s);
        for (unsigned i=0;i<2;i++) {
            allowLocal=YES; failAt=i ? 2 : 0;
            fence=dispatch_semaphore_create(0);
            TestCommand *cb=encode(queue,pass,none,NO,NO);
            [(id<RNM2VQueueHandoff>)cb rnKeepOutputOnQueue:(id)tex];
            CHECK([cb commitAndWaitUntilSubmitted] && !cb.error && IOSurfaceGetSeed(s)==before);
            dispatch_semaphore_signal(fence);
            [(id<MTLCommandBuffer>)cb waitUntilCompleted];
            CHECK(!!cb.error==!!i && IOSurfaceGetSeed(s)==before);
            fence=nil;
        }
        failAt=0; allowLocal=NO;
        TestCommand *normal=encode(queue,pass,none,NO,NO);
        [(id<RNM2VQueueHandoff>)normal rnKeepOutputOnQueue:(id)tex];
        CHECK([normal commitAndWaitUntilSubmitted] && IOSurfaceGetSeed(s)!=before && localRequests==3);
        CHECK(!nativeRequests);
        RNM2VEnableTargets(queue.device);
        pass.colorAttachments[0].loadAction=MTLLoadActionLoad;
        busy=YES;
        CHECK([standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted]);
        CHECK(nativeRequests==1 && !snapshots);
        nativeRequests=0;
        pass.colorAttachments[0].loadAction=MTLLoadActionDontCare;
        busy=YES;
        CHECK([standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted]);
        busy=NO;
        before=IOSurfaceGetSeed(s);
        CHECK([standard(queue,pass,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(nativeRequests==2 && exports==1 && published==2 && outputSeed!=before &&
              outputSeed==IOSurfaceGetSeed(s));
        pass.colorAttachments[0].loadAction=MTLLoadActionClear;
        TestCommand *continued=standard(queue,pass,YES,NO);
        id<MTLRenderCommandEncoder> later=[(id<MTLCommandBuffer>)continued renderCommandEncoderWithDescriptor:pass];
        CHECK(later && chosen==original && restored==1 && aborted==4);
        [later endEncoding];
        CHECK([continued commitAndWaitUntilSubmitted] && aborted==5 && published==2);
        CHECK([standard(queue,pass,YES,YES) commitAndWaitUntilSubmitted]);
        CHECK(restored==2 && exports==1 && published==2 && aborted==6);
        refuseExport=YES;
        CHECK([standard(queue,pass,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(restored==3 && aborted==7 && published==2);
        refuseExport=NO;
        failPublish=YES;
        before=IOSurfaceGetSeed(s);
        CHECK([standard(queue,pass,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(IOSurfaceGetSeed(s)!=before && published==2 && exports==2 && readbacks==2 && aborted==8);
        failPublish=NO;
        failAt=2;
        before=IOSurfaceGetSeed(s);
        CHECK(![standard(queue,pass,YES,NO) commitAndWaitUntilSubmitted]);
        CHECK(IOSurfaceGetSeed(s)==before && published==2 && aborted==8);
        failAt=0;
        CHECK([standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted]);
        puts("rn-m2v native: standard encoder, host export, late encoders, alias, refusal and GPU failure passed");
        RNM2VEnableTargets(queue.device);
        pass.colorAttachments[0].loadAction=MTLLoadActionLoad;
        unsigned pubs=published, cancels=aborted, requests=nativeRequests;
        TestCommand *load=standard(queue,pass,NO,NO);
        CHECK(nativeRequests==requests && !snapshots);
        before=IOSurfaceGetSeed(s);
        CHECK([load commitAndWaitUntilSubmitted]);
        CHECK(nativeRequests==requests+1 && snapshots==1 && published==pubs+1);
        CHECK(outputSeed!=before && outputSeed==IOSurfaceGetSeed(s));
        CHECK([standard(queue,pass,NO,YES) commitAndWaitUntilSubmitted]);
        CHECK(snapshots==1 && nativeRequests==requests+1);
        rejectSnapshot=YES;
        before=IOSurfaceGetSeed(s);
        CHECK([standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted]);
        CHECK(aborted==cancels+1 && snapshots==2 && published==pubs+1 && before!=IOSurfaceGetSeed(s));
        rejectSnapshot=NO;
        TestCommand *multi=standard(queue,pass,NO,NO);
        id<MTLRenderCommandEncoder> final=[(id<MTLCommandBuffer>)multi renderCommandEncoderWithDescriptor:pass];
        CHECK(final && chosen==original);
        [final endEncoding];
        CHECK([multi commitAndWaitUntilSubmitted] && snapshots==3 && published==pubs+2);
        tex.width=1919;
        CHECK([standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted] && snapshots==3);
        tex.width=1920;
        pass.colorAttachments[0].storeAction=MTLStoreActionDontCare;
        CHECK([standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted] && snapshots==3);
        pass.colorAttachments[0].storeAction=MTLStoreActionStore;
        failAt=2;
        before=IOSurfaceGetSeed(s);
        CHECK(![standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted]);
        CHECK(snapshots==4 && published==pubs+2 && before==IOSurfaceGetSeed(s));
        failAt=0;
        CHECK([standard(queue,pass,NO,NO) commitAndWaitUntilSubmitted] && snapshots==4);
        puts("Native LOAD: deferred copy, final pass, alias, busy, geometry, discard, failure and quarantine passed");
        CFRelease(s);
        puts("rn-m2v P0: real IOSurface, pass routing, busy/alias, retirement, full repair, quarantine and queue handoff passed");
    }
}
