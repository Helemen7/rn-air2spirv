// macOS only. Link the actual plugin sources with delayed CPU copies in place
// of the runtime upload operations. Never initialize Metal or open an ICD.
#import "objects.h"
#import <objc/runtime.h>
#import <sys/mman.h>
#import "io_runtime.h"

// Use exactly the original ABI comparison, without extending its denominators.
#define main rn_base_coverage_main
#include "metal_coverage.m"
#undef main

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "io_host:%d: %s\n", __LINE__, #x); abort(); } } while (0)

static rn_m2v_device runtime;
static uint8_t bytes[256], shared[128], gpu[128], pixels[256];
static rn_m2v_buffer hostBuffer, privateBuffer;
static rn_m2v_texture texture;
static rn_m2v_event timeline;
void rn_m2v_event_release(rn_m2v_event *event) { CHECK(event == &timeline); }
void rn_m2v_texture_release(rn_m2v_texture *t) { CHECK(t == &texture); }

// Test-only device. Two identities deliberately share the same C token so an
// implementation that compares only runtime pointers does not pass.
@interface RNIOTestDevice : RedNaviM2VDevice
@property(nonatomic,copy) void (^onDestroy)(void);
@end
@implementation RNIOTestDevice
- (rn_m2v_device *)rnHandle { return &runtime; }
- (void)dealloc { if (_onDestroy) _onDestroy(); }
@end

// Test the actual copied methods on an unrelated receiver with no device
// ivar at the wrapper's offset. Never instantiate or patch MTLIOAccelDevice.
@interface RNIOIMPReceiver : NSObject {
    uint64_t _padding[4];
}
@property(nonatomic) rn_m2v_device *token;
- (rn_m2v_device *)rnHandle;
@end
@implementation RNIOIMPReceiver
- (rn_m2v_device *)rnHandle {
    CHECK(!_padding[0]);
    return _token;
}
@end

static void metadata(NSString *output) {
    Class wrapper = RedNaviM2VDevice.class;
    Class registered = NSClassFromString(@"RedNaviMTLDevice");
    CHECK(registered && class_getSuperclass(registered) == NSClassFromString(@"MTLIOAccelDevice"));
    CHECK(class_conformsToProtocol(registered, @protocol(MTLDevice)));
    CHECK(class_getMethodImplementation(wrapper, @selector(rnHandle)) !=
          class_getMethodImplementation(registered, @selector(rnHandle)));
    // The registered getter must not supply a runtime without its
    // associated owner. The positive cases below supply a CPU double.
    SEL getter = @selector(rnHandle);
    rn_m2v_device *(*registeredHandle)(id,SEL) =
        (rn_m2v_device *(*)(id,SEL))class_getMethodImplementation(registered,getter);
    CHECK(registeredHandle && !registeredHandle([RNIOIMPReceiver new],getter));
    rows = [NSMutableArray array];
    for (NSString *name in @[@"newIOFileHandleWithURL:error:", @"newIOHandleWithURL:error:",
            @"newIOCommandQueueWithDescriptor:error:", @"newIOFileHandleWithURL:compressionMethod:error:",
            @"newIOHandleWithURL:compressionMethod:error:"]) {
        SEL sel = NSSelectorFromString(name);
        Method m = class_getInstanceMethod(wrapper, sel);
        Method r = class_getInstanceMethod(registered, sel);
        CHECK(m && r && method_getImplementation(m) == method_getImplementation(r));
        struct objc_method_description d = protocol_getMethodDescription(@protocol(MTLDevice), sel, YES, YES);
        if (!d.types) d = protocol_getMethodDescription(@protocol(MTLDevice), sel, NO, YES);
        CHECK(d.types && matches(m, d.types) && matches(r, d.types));
        CHECK(class_addMethod(RNIOIMPReceiver.class, sel, method_getImplementation(r), method_getTypeEncoding(r)));
        [rows addObject:@{@"protocol":@"MTLDevice", @"selector":name, @"abiMatch":@YES,
                          @"implementation":owner(registered,sel)}];
    }
    NSDictionary *io = @{@"MTLIOFileHandle":@"RNM2VIOFile", @"MTLIOCommandQueue":@"RNM2VIOQueue",
                         @"MTLIOCommandBuffer":@"RNM2VIOCommand"};
    CHECK(!report(io, @"Metal I/O required", YES) && !report(io, @"Metal I/O optional", NO));
    NSData *data = [NSJSONSerialization dataWithJSONObject:rows options:NSJSONWritingSortedKeys error:NULL];
    CHECK([data writeToFile:output atomically:YES]);
    puts("Metal I/O standalone/registered IMPs and SDK protocol encodings passed (no accelerator)");
}

static void finish(id<MTLIOCommandBuffer> cmd, MTLIOStatus expected) {
    CHECK(cmd && cmd.status == MTLIOStatusPending);
    [cmd commit];
    [cmd waitUntilCompleted];
    CHECK(cmd.status == expected);
    if (expected == MTLIOStatusError) {
        CHECK([cmd.error.domain isEqual:MTLIOErrorDomain] && cmd.error.localizedDescription.length);
        NSError *first = cmd.error;
        [cmd tryCancel];
        [cmd commit];
        CHECK(cmd.status == expected && cmd.error == first);
    } else CHECK(!cmd.error);
}

static id<MTLIOCommandQueue> newQueue(id<MTLDevice> dev, BOOL serial) {
    MTLIOCommandQueueDescriptor *desc = [MTLIOCommandQueueDescriptor new];
    desc.type = serial ? MTLIOCommandQueueTypeSerial : MTLIOCommandQueueTypeConcurrent;
    desc.maxCommandsInFlight = 3;
    desc.maxCommandBufferCount = 4;
    NSError *error = nil;
    id<MTLIOCommandQueue> q = [dev newIOCommandQueueWithDescriptor:desc error:&error];
    CHECK(q && !error && [q conformsToProtocol:@protocol(MTLIOCommandQueue)]);
    desc.maxCommandBufferCount = 1;
    return q;
}

static void factoryTests(id<MTLDevice> dev, NSURL *url) {
    id<MTLDevice> missing = (id)[RedNaviM2VDevice new];
    NSError *e = nil;
#define REFUSE(d, selector) do { e = nil; CHECK(![d selector error:&e] && [e.domain isEqual:MTLIOErrorDomain]); } while (0)
    REFUSE(missing, newIOFileHandleWithURL:url);
    REFUSE(missing, newIOHandleWithURL:url);
    REFUSE(missing, newIOCommandQueueWithDescriptor:[MTLIOCommandQueueDescriptor new]);
    id foreign = [NSObject new];
    REFUSE(dev, newIOCommandQueueWithDescriptor:foreign);
    REFUSE(dev, newIOFileHandleWithURL:foreign);
    REFUSE(dev, newIOFileHandleWithURL:[NSURL URLWithString:@"file://example.invalid/tmp/rn"]);
    REFUSE(dev, newIOFileHandleWithURL:[NSURL URLWithString:[url.absoluteString stringByAppendingString:@"%00tail"]]);
    REFUSE(dev, newIOFileHandleWithURL:[NSURL URLWithString:@"https://example.invalid/asset"]);
    REFUSE(dev, newIOFileHandleWithURL:[NSURL fileURLWithPath:NSTemporaryDirectory()]);
    REFUSE(dev, newIOFileHandleWithURL:url compressionMethod:MTLIOCompressionMethodLZ4);
    REFUSE(dev, newIOHandleWithURL:url compressionMethod:MTLIOCompressionMethodZlib);
#undef REFUSE
}

static RedNaviM2VBuffer *newBuffer(id<MTLDevice> dev, rn_m2v_buffer *b, MTLStorageMode mode) {
    RedNaviM2VBuffer *target = [RedNaviM2VBuffer new];
    target.device = dev;
    target.handle = b;
    target.length = b->length;
    target.storageMode = mode;
    return target;
}

static atomic_int scratchReturned;
@interface RNIOScratchTest : NSObject <MTLIOScratchBuffer>
@property(atomic,strong) id<MTLBuffer> buffer;
@end
@implementation RNIOScratchTest
- (void)dealloc { scratchReturned++; }
@end

@interface RNIOAllocatorTest : NSObject <MTLIOScratchBufferAllocator>
@property(nonatomic,strong) id<MTLDevice> device;
@property(nonatomic) BOOL empty;
@end
@implementation RNIOAllocatorTest
- (id<MTLIOScratchBuffer>)newScratchBufferWithMinimumSize:(NSUInteger)size {
    if (_empty) return nil;
    CHECK(size > 0 && size <= RN_IO_CHUNK);
    rn_m2v_buffer *buf = NULL;
    char detail[128] = {0};
    CHECK(!rn_m2v_buffer_new(&runtime,RN_IO_CHUNK,&buf,detail,sizeof(detail)));
    RNIOScratchTest *scratch = [RNIOScratchTest new];
    scratch.buffer = (id)newBuffer(_device,buf,MTLStorageModeShared);
    return scratch;
}
@end

static void allocatorTest(id<MTLDevice> dev, NSURL *url) {
    RNIOAllocatorTest *pool = [RNIOAllocatorTest new];
    pool.device = dev;
    MTLIOCommandQueueDescriptor *desc = [MTLIOCommandQueueDescriptor new];
    desc.scratchBufferAllocator = pool;
    id<MTLIOCommandQueue> q = [dev newIOCommandQueueWithDescriptor:desc error:NULL];
    desc.scratchBufferAllocator = nil;
    CHECK(q);
    id<MTLIOFileHandle> f = [dev newIOFileHandleWithURL:url error:NULL];
    RedNaviM2VBuffer *priv = newBuffer(dev,&privateBuffer,MTLStorageModePrivate);
    memset(gpu,0xa5,sizeof(gpu));
    id<MTLIOCommandBuffer> cb = [q commandBuffer];
    [cb loadBuffer:(id)priv offset:1 size:31 sourceHandle:f sourceHandleOffset:17];
    finish(cb, MTLIOStatusComplete);
    CHECK(scratchReturned == 1 && gpu[0] == 0xa5 && !memcmp(gpu+1,bytes+17,31));
    pool.empty = YES;
    cb = [q commandBuffer];
    [cb loadBuffer:(id)priv offset:1 size:31 sourceHandle:f sourceHandleOffset:77];
    finish(cb, MTLIOStatusCancelled);
    CHECK(scratchReturned == 1 && !memcmp(gpu+1,bytes+17,31));
    pool.empty = NO;
    pool.device = (id)[RNIOTestDevice new];
    cb = [q commandBuffer];
    [cb loadBuffer:(id)priv offset:1 size:31 sourceHandle:f sourceHandleOffset:77];
    finish(cb, MTLIOStatusError);
    CHECK(scratchReturned == 2);
}

static void textureLoad(id<MTLIOCommandBuffer> c, id t, id f) {
    [c loadTexture:t slice:1 level:1 size:MTLSizeMake(3,2,1) sourceBytesPerRow:15 sourceBytesPerImage:0
        destinationOrigin:MTLOriginMake(2,3,0) sourceHandle:f sourceHandleOffset:7];
}

static int timedWait(const rn_m2v_event *event, uint64_t value, uint64_t ms) {
    struct timespec t = {.tv_sec=(time_t)(ms/1000), .tv_nsec=(long)(ms%1000)*1000000};
    while (nanosleep(&t,&t) == -1 && errno == EINTR) {}
    return rn_m2v_event_value(event) >= value;
}

static void eventWaiters(id<MTLDevice> dev, id<MTLIOFileHandle> f, id<MTLSharedEvent> event) {
    id<MTLIOCommandQueue> q = newQueue(dev, NO);
    id<MTLIOCommandBuffer> a = [q commandBuffer];
    id<MTLIOCommandBuffer> b = [q commandBufferWithUnretainedReferences];
    id<MTLIOCommandBuffer> writer = [q commandBuffer];
    uint8_t out[32] = {0};
    timeline.wait = timedWait;
    [a loadBytes:out size:8 sourceHandle:f sourceHandleOffset:0];
    [a waitForEvent:event value:78];
    [a loadBytes:out+8 size:8 sourceHandle:f sourceHandleOffset:8];
    [b loadBytes:out+16 size:8 sourceHandle:f sourceHandleOffset:16];
    [b waitForEvent:event value:78];
    [b loadBytes:out+24 size:8 sourceHandle:f sourceHandleOffset:24];
    [writer signalEvent:event value:78];
    [a commit];
    [b commit];
    finish(writer,MTLIOStatusComplete);
    [a waitUntilCompleted]; [b waitUntilCompleted];
    CHECK(a.status == MTLIOStatusComplete && b.status == MTLIOStatusComplete);
    CHECK(event.signaledValue == 78 && f.label && !memcmp(out,bytes,sizeof(out)));
    timeline.wait = NULL;
}

static void loads(id<MTLDevice> dev, NSURL *url) {
    id<MTLIOCommandQueue> q = newQueue(dev, YES);
    id<MTLIOFileHandle> f = [dev newIOFileHandleWithURL:url error:NULL];
    id<MTLIOFileHandle> old = [dev newIOHandleWithURL:url error:NULL];
    CHECK(f && old && [old conformsToProtocol:@protocol(MTLIOFileHandle)]);
    uint8_t dst[43];
    memset(dst, 0xa5, sizeof(dst));
    memset(shared, 0xa5, sizeof(shared));
    memset(gpu, 0xa5, sizeof(gpu));
    memset(pixels, 0xa5, sizeof(pixels));
    hostBuffer = (rn_m2v_buffer){.device=&runtime, .data=shared, .length=sizeof(shared)};
    privateBuffer = (rn_m2v_buffer){.device=&runtime, .data=gpu, .length=sizeof(gpu), .gpu_only=true};
    texture = (rn_m2v_texture){&runtime,pixels,32,256,1,4,1,1};
    RedNaviM2VBuffer *host = newBuffer(dev,&hostBuffer,MTLStorageModeManaged);
    RedNaviM2VBuffer *priv = newBuffer(dev,&privateBuffer,MTLStorageModePrivate);
    RedNaviM2VTexture *t = [RedNaviM2VTexture new];
    t.device = dev; t.handle = &texture; t.storageMode = MTLStorageModePrivate;
    t.width = t.height = 16; t.arrayLength = 2; t.mipmapLevelCount = 2;
    t.textureType = MTLTextureType2DArray; t.pixelFormat = MTLPixelFormatRGBA8Unorm;
    id<MTLIOCommandBuffer> c = [q commandBuffer];
    NSMutableString *name = [@"assets" mutableCopy];
    q.label = name; f.label = name; c.label = name;
    [name appendString:@" changed"];
    CHECK([q.label isEqual:@"assets"] && [f.label isEqual:q.label] && [c.label isEqual:q.label]);
    [c enqueue];
    [c pushDebugGroup:@"patch"];
    [c loadBytes:dst+1 size:41 sourceHandle:old sourceHandleOffset:19];
    [c loadBuffer:(id)host offset:5 size:33 sourceHandle:f sourceHandleOffset:1];
    [c loadBuffer:(id)priv offset:7 size:55 sourceHandle:f sourceHandleOffset:14];
    [c addBarrier];
    textureLoad(c,t,f);
    [c popDebugGroup];
    timeline.device = &runtime;
    RNM2VSharedEvent *ready = [RNM2VSharedEvent new];
    ready.device = dev;
    ready.handle = &timeline;
    [c signalEvent:ready value:77];
    [c waitForEvent:ready value:77];
    __block int calls = 0;
    [c addCompletedHandler:^(id<MTLIOCommandBuffer> completed) {
        CHECK(completed.status == MTLIOStatusComplete && !completed.error && ++calls == 1);
        [completed waitUntilCompleted];
        id<MTLIOCommandBuffer> child = [q commandBuffer];
        [child commit];
        [child waitUntilCompleted];
        CHECK(child.status == MTLIOStatusComplete);
    }];
    [c addCompletedHandler:^(id<MTLIOCommandBuffer> completed) {
        CHECK(completed.status == MTLIOStatusComplete && ++calls == 2);
    }];
    finish(c, MTLIOStatusComplete);
    CHECK(calls == 2 && dst[0] == 0xa5 && dst[42] == 0xa5 && !memcmp(dst+1,bytes+19,41));
    CHECK(ready.signaledValue == 77 && !timeline.early);
    CHECK(hostBuffer.modified == 5 && hostBuffer.modified_len == 33);
    CHECK(shared[4] == 0xa5 && shared[38] == 0xa5 && !memcmp(shared+5,bytes+1,33));
    CHECK(gpu[6] == 0xa5 && gpu[62] == 0xa5 && !memcmp(gpu+7,bytes+14,55));
    uint8_t expected[256];
    memset(expected,0xa5,sizeof(expected));
    memcpy(expected+3*32+8,bytes+7,12);
    memcpy(expected+4*32+8,bytes+22,12);
    CHECK(!memcmp(pixels,expected,sizeof(expected)));

    c = [q commandBuffer];
    for (NSUInteger row=0; row<4; ++row) {
        [c loadTexture:(id)t slice:1 level:1 size:MTLSizeMake(4,1,1)
           sourceBytesPerRow:20 sourceBytesPerImage:0 destinationOrigin:MTLOriginMake(1,1+row,0)
           sourceHandle:f sourceHandleOffset:8+20*row];
        memcpy(expected+(1+row)*32+4,bytes+8+20*row,16);
    }
    finish(c, MTLIOStatusComplete);
    CHECK(!memcmp(pixels,expected,sizeof(expected)));

    // Adjacent loads bind one range. A barrier, another file handle (even
    // for the same path) or another buffer must start a different range.
    c = [q commandBuffer];
    memset(shared,0xa5,sizeof(shared));
    for (NSUInteger i=0; i<64; i++)
        [c loadBuffer:(id)host offset:1+i size:1 sourceHandle:f sourceHandleOffset:80+i];
    [c addBarrier];
    [c loadBuffer:(id)host offset:65 size:7 sourceHandle:f sourceHandleOffset:144];
    [c loadBuffer:(id)host offset:72 size:9 sourceHandle:old sourceHandleOffset:151];
    [c loadBuffer:(id)priv offset:81 size:8 sourceHandle:old sourceHandleOffset:160];
    finish(c, MTLIOStatusComplete);
    CHECK(shared[0] == 0xa5 && shared[81] == 0xa5 && !memcmp(shared+1,bytes+80,80));
    CHECK(hostBuffer.modified == 72 && hostBuffer.modified_len == 9);
    CHECK(!memcmp(gpu+81,bytes+160,8));
    c = [q commandBuffer];
    for (NSUInteger i=0; i<16; i++)
        [c loadBuffer:(id)host offset:3+i size:1 sourceHandle:f sourceHandleOffset:i];
    finish(c, MTLIOStatusComplete);
    CHECK(hostBuffer.modified == 3 && hostBuffer.modified_len == 16 && !memcmp(shared+3,bytes,16));

    eventWaiters(dev,f,ready);
    ready.device = (id)[RNIOTestDevice new];
    c = [q commandBuffer]; [c signalEvent:ready value:99]; finish(c, MTLIOStatusError);
    CHECK(ready.signaledValue == 78);
    uint8_t original[sizeof(shared)];
    memcpy(original,shared,sizeof(shared));
    c = [q commandBuffer];
    [c loadBuffer:(id)host offset:0 size:4 sourceHandle:f sourceHandleOffset:0];
    [c copyStatusToBuffer:(id)host offset:8];
    finish(c, MTLIOStatusError);
    NSError *cause = c.error.userInfo[NSUnderlyingErrorKey];
    CHECK(cause.code == ENOTSUP && !memcmp(shared,original,sizeof(shared)));
    BOOL late = NO;
    @try { [c addBarrier]; }
    @catch (NSException *e) { late = [e.name isEqual:NSInvalidArgumentException]; }
    CHECK(late && c.status == MTLIOStatusError && c.error.userInfo[NSUnderlyingErrorKey] == cause);

    t.pixelFormat = MTLPixelFormatBC1_RGBA;
    c = [q commandBuffer]; textureLoad(c,t,f); finish(c, MTLIOStatusError);
    t.pixelFormat = MTLPixelFormatRGBA8Unorm; t.framebufferOnly = YES;
    c = [q commandBuffer]; textureLoad(c,t,f); finish(c, MTLIOStatusError);
    t.framebufferOnly = NO; t.buffer = host;
    c = [q commandBuffer]; textureLoad(c,t,f); finish(c, MTLIOStatusError);
    t.buffer = nil; t.protectionOptions = 1;
    c = [q commandBuffer]; textureLoad(c,t,f); finish(c, MTLIOStatusError);
    CHECK(!memcmp(pixels,expected,sizeof(expected)));
    for (int invalid=0; invalid<5; ++invalid) {
        host.storageMode = invalid == 0 ? MTLStorageModeMemoryless : MTLStorageModeShared;
        host.protectionOptions = invalid == 1;
        host.heap = invalid == 2 ? [NSObject new] : nil;
        [(id<MTLResource>)host setPurgeableState:invalid == 3 ? MTLPurgeableStateVolatile :
                                                             MTLPurgeableStateNonVolatile];
        if (invalid == 4) host.device = [RNIOTestDevice new];
        c = [q commandBuffer];
        [c loadBuffer:(id)host offset:0 size:4 sourceHandle:f sourceHandleOffset:0];
        finish(c, MTLIOStatusError);
        CHECK(!memcmp(shared,original,sizeof(shared)));
    }
}

static void failures(id<MTLDevice> dev, NSURL *url) {
    id<MTLIOCommandQueue> q = newQueue(dev, NO);
    id<MTLIOFileHandle> f = [dev newIOFileHandleWithURL:url error:NULL];
    id<MTLDevice> other = (id)[RNIOTestDevice new];
    id<MTLIOFileHandle> foreign = [other newIOFileHandleWithURL:url error:NULL];
    CHECK(f && foreign);
    uint8_t dst[16];
    memset(dst,0x55,sizeof(dst));
    id<MTLIOCommandBuffer> c = [q commandBuffer];
    [c loadBytes:dst size:4 sourceHandle:f sourceHandleOffset:0];
    [c loadBytes:dst+4 size:12 sourceHandle:f sourceHandleOffset:245];
    finish(c, MTLIOStatusError);
    CHECK(dst[0] == 0x55 && dst[4] == 0x55);
    c = [q commandBuffer];
    [c pushDebugGroup:@"foreign"];
    [c loadBytes:dst size:4 sourceHandle:foreign sourceHandleOffset:0];
    [c popDebugGroup];
    [c addBarrier];
    [c tryCancel];
    finish(c, MTLIOStatusError);
    CHECK([c.error.localizedDescription containsString:@"foreign"]);
    c = [q commandBuffer];
    [c loadBytes:dst size:4 sourceHandle:(id)[NSObject new] sourceHandleOffset:0];
    finish(c, MTLIOStatusError);
    c = [q commandBuffer];
    [c loadBuffer:(id)[NSObject new] offset:0 size:1 sourceHandle:f sourceHandleOffset:0];
    finish(c, MTLIOStatusError);
    c = [q commandBuffer];
    [c signalEvent:(id)[NSObject new] value:1];
    finish(c, MTLIOStatusError);
    c = [q commandBuffer];
    [c waitForEvent:(id)[NSObject new] value:1];
    finish(c, MTLIOStatusError);
    c = [q commandBuffer];
    [c copyStatusToBuffer:(id)[NSObject new] offset:0];
    finish(c, MTLIOStatusError);
    size_t page = (size_t)getpagesize();
    uint8_t *mapping = mmap(NULL,2*page,PROT_READ|PROT_WRITE,MAP_ANON|MAP_PRIVATE,-1,0);
    CHECK(mapping != MAP_FAILED && !mprotect(mapping+page,page,PROT_READ));
    c = [q commandBuffer];
    [c loadBytes:mapping+page-1 size:2 sourceHandle:f sourceHandleOffset:0];
    finish(c, MTLIOStatusError);
    CHECK(!mapping[page-1] && !munmap(mapping,2*page));

    id<MTLIOCommandBuffer> ticket = [q commandBuffer];
    [ticket enqueue];
    [q enqueueBarrier];
    c = [q commandBuffer];
    [c loadBytes:dst size:16 sourceHandle:f sourceHandleOffset:0];
    [c commit];
    [c tryCancel];
    finish(ticket, MTLIOStatusComplete);
    [c waitUntilCompleted];
    CHECK(c.status == MTLIOStatusCancelled && !c.error && dst[0] == 0x55);

    c = [q commandBufferWithUnretainedReferences];
    @autoreleasepool {
        id<MTLIOFileHandle> shortLived = [dev newIOFileHandleWithURL:url error:NULL];
        [c loadBytes:dst size:16 sourceHandle:shortLived sourceHandleOffset:0];
    }
    finish(c, MTLIOStatusError);
    CHECK(dst[0] == 0x55);
    c = [q commandBufferWithUnretainedReferences];
    [c loadBytes:dst size:16 sourceHandle:f sourceHandleOffset:0];
    finish(c, MTLIOStatusComplete);
    CHECK(f.label == nil && !memcmp(dst,bytes,16)); // Keep f alive.

    MTLIOCommandQueueDescriptor *desc = [MTLIOCommandQueueDescriptor new];
    desc.maxCommandBufferCount = 1;
    id<MTLIOCommandQueue> limited = [dev newIOCommandQueueWithDescriptor:desc error:NULL];
    ticket = [limited commandBuffer]; [ticket enqueue];
    c = [limited commandBuffer]; [c enqueue];
    [c loadBytes:dst size:1 sourceHandle:foreign sourceHandleOffset:0];
    finish(c,MTLIOStatusError);
    NSError *underlying = c.error.userInfo[NSUnderlyingErrorKey];
    CHECK([underlying.domain isEqual:NSPOSIXErrorDomain] && underlying.code == EAGAIN);
    finish(ticket,MTLIOStatusComplete);
}

static void registeredCalls(NSURL *url) {
    RNIOIMPReceiver *receiver = [RNIOIMPReceiver new];
    id<MTLDevice> dev = (id)receiver;
    NSError *error = nil;
    CHECK(![dev newIOHandleWithURL:url error:&error] && [error.domain isEqual:MTLIOErrorDomain]);
    receiver.token = &runtime;
    factoryTests(dev,url);
    loads(dev,url);
    id<MTLIOFileHandle> file = [dev newIOHandleWithURL:url error:NULL];
    id<MTLIOCommandQueue> q = newQueue(dev,YES);
    id<MTLIOCommandBuffer> c = [q commandBuffer];
    uint8_t output[8];
    memset(output,0xa5,sizeof(output));
    [c loadBytes:output size:sizeof(output) sourceHandle:file sourceHandleOffset:0];
    [c enqueue];
    receiver.token = NULL; // Device goes away between encoding and execution.
    finish(c,MTLIOStatusError);
    NSError *cause = c.error.userInfo[NSUnderlyingErrorKey];
    CHECK(cause.code == ENODEV);
    for (size_t i=0; i<sizeof(output); ++i) CHECK(output[i] == 0xa5);
}

static void lifetime(NSURL *url) {
    dispatch_semaphore_t destroyed = dispatch_semaphore_create(0);
    __weak RNIOTestDevice *weakDevice;
    __weak id weakFile;
    __weak id weakResource;
    @autoreleasepool {
        RNIOTestDevice *device = [RNIOTestDevice new];
        weakDevice = device;
        device.onDestroy = ^{ dispatch_semaphore_signal(destroyed); };
        id<MTLIOCommandQueue> q = newQueue((id)device, YES);
        id<MTLIOCommandBuffer> c = [q commandBuffer];
        @autoreleasepool {
            id<MTLIOFileHandle> f = [(id<MTLDevice>)device newIOFileHandleWithURL:url error:NULL];
            RedNaviM2VBuffer *b = newBuffer((id)device, &privateBuffer, MTLStorageModePrivate);
            weakFile = f;
            weakResource = b;
            [c loadBuffer:(id)b offset:1 size:9 sourceHandle:f sourceHandleOffset:33];
        }
        CHECK(weakFile && weakResource);
        [c addCompletedHandler:^(id<MTLIOCommandBuffer> completed) {
            CHECK(completed.status == MTLIOStatusComplete && !memcmp(gpu+1,bytes+33,9));
            CHECK(weakDevice && weakFile && weakResource);
        }];
        [c commit]; // Drop all caller references without waiting on the command.
    }
    CHECK(!dispatch_semaphore_wait(destroyed,dispatch_time(DISPATCH_TIME_NOW,5*NSEC_PER_SEC)));
    CHECK(!weakDevice && !weakFile && !weakResource);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        alarm(45);
        if (argc == 2) {
            CHECK(rn_probe_admitted());
            metadata(@(argv[1]));
        } else {
            CHECK(argc == 1 && !rn_probe_admitted() && !rn_device_admitted(0) &&
                  !NSClassFromString(@"RedNaviMTLDevice"));
        }
        NSURL *url = [NSURL fileURLWithPath:[NSTemporaryDirectory()
            stringByAppendingPathComponent:[NSUUID UUID].UUIDString]];
        for (unsigned i = 0; i < sizeof(bytes); i++) bytes[i] = (uint8_t)(i*19+7);
        CHECK([[NSData dataWithBytes:bytes length:sizeof(bytes)] writeToURL:url
            options:NSDataWritingWithoutOverwriting error:NULL]);
        if (argc == 2) {
            registeredCalls(url);
            puts("Registered I/O methods on a CPU test receiver and missing runtime checks passed");
        } else {
            @autoreleasepool {
                id<MTLDevice> dev = (id)[RNIOTestDevice new];
                factoryTests(dev,url);
                loads(dev,url);
                allocatorTest(dev,url);
                failures(dev,url);
            }
            lifetime(url);
            puts("Metal I/O macOS host doubles: files, resource bytes, error, callback and lifetime passed");
        }
        CHECK([[NSFileManager defaultManager] removeItemAtURL:url error:NULL]);
    }
    return 0;
}
