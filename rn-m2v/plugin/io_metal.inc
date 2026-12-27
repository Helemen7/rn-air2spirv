// Included once by plugin.m. Both standalone and registered devices enter
// through -rnHandle. Only the original initializer can admit a runtime device.
#include "io_load.h"

static NSError *rn_io_error(int code, NSString *message, BOOL file) {
    NSError *cause = [NSError errorWithDomain:NSPOSIXErrorDomain code:code userInfo:nil];
    return [NSError errorWithDomain:MTLIOErrorDomain code:file ? MTLIOErrorURLInvalid : MTLIOErrorInternal
        userInfo:@{NSLocalizedDescriptionKey:message, NSUnderlyingErrorKey:cause}];
}

static id rn_io_failure(NSError **error, int code, NSString *message, BOOL file) {
    if (error) *error = rn_io_error(code, message, file);
    return nil;
}

@interface RNM2VIOFile : NSObject <MTLIOFileHandle> {
@public
    RedNaviM2VDevice *_device;
    rn_m2v_device *_runtime;
    int _fd;
}
@property(atomic,copy) NSString *label;
- (instancetype)initWithDevice:(RedNaviM2VDevice *)device fd:(int)fd;
@end

@implementation RNM2VIOFile
- (instancetype)init { return nil; }
- (instancetype)initWithDevice:(RedNaviM2VDevice *)device fd:(int)fd {
    if ((self = [super init])) {
        _fd = fd;
        _device = device;
        _runtime = device.rnHandle;
    }
    return self;
}
- (void)dealloc { if (_device && _fd >= 0) close(_fd); }
@end

static id rn_io_file(RedNaviM2VDevice *device, NSURL *url, NSError **error) {
    if (!device.rnHandle) return rn_io_failure(error, ENODEV, @"No active Metal I/O device", NO);
    if (![url isKindOfClass:NSURL.class] || !url.isFileURL || !url.path.isAbsolutePath ||
        [url.absoluteString containsString:@"%00"] ||
        (url.host.length && [url.host caseInsensitiveCompare:@"localhost"] != NSOrderedSame) ||
        url.user || url.password || url.port)
        return rn_io_failure(error, EINVAL, @"Metal I/O requires a local file URL", YES);
    int fd;
    int rc = rn_io_open(url.fileSystemRepresentation, &fd);
    if (rc) return rn_io_failure(error, rc, @"Metal I/O could not open a local regular file", YES);
    RNM2VIOFile *file = [[RNM2VIOFile alloc] initWithDevice:device fd:fd];
    if (!file) {
        close(fd);
        return rn_io_failure(error, ENOMEM, @"Metal I/O file handle allocation failed", NO);
    }
    return file;
}

@interface RNM2VIOQueue : NSObject <MTLIOCommandQueue> {
@public
    RedNaviM2VDevice *_device;
    rn_m2v_device *_runtime;
    rn_io_queue _queue;
    rn_io_upload _uploads[RN_IO_LANES];
    rn_io_pool _pool;
    id<MTLIOScratchBufferAllocator> _allocator;
    long _priority;
    BOOL _ready;
}
@property(atomic,copy) NSString *label;
- (instancetype)initWithDevice:(RedNaviM2VDevice *)device descriptor:(MTLIOCommandQueueDescriptor *)desc
                         error:(NSError **)error;
@end

@interface RNM2VIOCommand : NSObject <MTLIOCommandBuffer>
@property(atomic,copy) NSString *label;
- (instancetype)initWithQueue:(RNM2VIOQueue *)queue retained:(BOOL)retained;
- (int)rnRun:(unsigned)lane cancel:(const atomic_bool *)cancel;
- (void)rnNotify;
@end

static void rn_io_dispatch(void *executor, void (*invoke)(void *), void *job) {
    RNM2VIOQueue *queue = (__bridge RNM2VIOQueue *)executor;
    dispatch_async_f(dispatch_get_global_queue(queue->_priority, 0), job, invoke);
}

static int rn_io_take_scratch(void *ctx, size_t minimum, rn_io_resource *resource, void **token);

@implementation RNM2VIOQueue
- (instancetype)init { return nil; }
- (instancetype)initWithDevice:(RedNaviM2VDevice *)device descriptor:(MTLIOCommandQueueDescriptor *)desc
                         error:(NSError **)error {
    if (!(self = [super init])) return nil;
    if (!device.rnHandle) return rn_io_failure(error, ENODEV, @"No active Metal I/O device", NO);
    if (![desc isKindOfClass:MTLIOCommandQueueDescriptor.class])
        return rn_io_failure(error, EINVAL, @"Invalid Metal I/O queue descriptor", NO);
    MTLIOCommandQueueType type = desc.type;
    if (type != MTLIOCommandQueueTypeSerial && type != MTLIOCommandQueueTypeConcurrent)
        return rn_io_failure(error, EINVAL, @"Invalid Metal I/O queue type", NO);
    _allocator = desc.scratchBufferAllocator;
    if (_allocator && ![_allocator respondsToSelector:@selector(newScratchBufferWithMinimumSize:)])
        return rn_io_failure(error, EINVAL, @"Invalid Metal I/O scratch allocator", NO);
    switch (desc.priority) {
    case MTLIOPriorityHigh: _priority = QOS_CLASS_USER_INITIATED; break;
    case MTLIOPriorityNormal: _priority = QOS_CLASS_DEFAULT; break;
    case MTLIOPriorityLow: _priority = QOS_CLASS_UTILITY; break;
    default: return rn_io_failure(error, EINVAL, @"Invalid Metal I/O priority", NO);
    }
    _device = device;
    _runtime = device.rnHandle;
    NSUInteger limit = desc.maxCommandsInFlight, capacity = desc.maxCommandBufferCount;
    unsigned width = type == MTLIOCommandQueueTypeSerial || limit == 1 || capacity == 1 ? 1 : RN_IO_LANES;
    int rc = rn_io_queue_init(&_queue, width, capacity, rn_io_dispatch, (__bridge void *)self);
    if (rc) return rn_io_failure(error, rc, @"Metal I/O queue initialization failed", NO);
    _queue.concurrent = type == MTLIOCommandQueueTypeConcurrent;
    _pool = (rn_io_pool){.context=(__bridge void *)self, .lock=&_queue.lock,
                         .take=rn_io_take_scratch, .drop=release_objc};
    for (unsigned i = 0; i < width; i++) {
        rn_io_upload_init(&_uploads[i], _runtime, limit / width);
        if (_allocator) _uploads[i].pool = &_pool;
    }
    _ready = YES;
    return self;
}
- (void)dealloc {
    if (!_ready) return;
    for (unsigned i = 0; i < _queue.width; i++) rn_io_upload_destroy(&_uploads[i]);
    rn_io_queue_destroy(&_queue);
}
- (void)enqueueBarrier { rn_io_barrier(&_queue); }
- (id<MTLIOCommandBuffer>)commandBuffer {
    return [[RNM2VIOCommand alloc] initWithQueue:self retained:YES];
}
- (id<MTLIOCommandBuffer>)commandBufferWithUnretainedReferences {
    return [[RNM2VIOCommand alloc] initWithQueue:self retained:NO];
}
@end

// Deliberate allowlist. rn_pixel_format_layout's default width is not a
// promise that a compressed, packed, depth/stencil or unknown format works.
static size_t rn_io_texel(MTLPixelFormat format) {
    switch (format) {
    case MTLPixelFormatR8Unorm: case MTLPixelFormatR8Snorm:
    case MTLPixelFormatR8Uint: case MTLPixelFormatR8Sint:
    case MTLPixelFormatRG8Unorm: case MTLPixelFormatRG8Snorm:
    case MTLPixelFormatRG8Uint: case MTLPixelFormatRG8Sint:
    case MTLPixelFormatRGBA8Unorm: case MTLPixelFormatRGBA8Unorm_sRGB:
    case MTLPixelFormatRGBA8Snorm: case MTLPixelFormatRGBA8Uint: case MTLPixelFormatRGBA8Sint:
    case MTLPixelFormatBGRA8Unorm: case MTLPixelFormatBGRA8Unorm_sRGB:
    case MTLPixelFormatR16Unorm: case MTLPixelFormatR16Snorm:
    case MTLPixelFormatR16Uint: case MTLPixelFormatR16Sint: case MTLPixelFormatR16Float:
    case MTLPixelFormatRG16Unorm: case MTLPixelFormatRG16Snorm:
    case MTLPixelFormatRG16Uint: case MTLPixelFormatRG16Sint: case MTLPixelFormatRG16Float:
    case MTLPixelFormatRGBA16Unorm: case MTLPixelFormatRGBA16Snorm:
    case MTLPixelFormatRGBA16Uint: case MTLPixelFormatRGBA16Sint: case MTLPixelFormatRGBA16Float:
    case MTLPixelFormatR32Uint: case MTLPixelFormatR32Sint: case MTLPixelFormatR32Float:
    case MTLPixelFormatRG32Uint: case MTLPixelFormatRG32Sint: case MTLPixelFormatRG32Float:
    case MTLPixelFormatRGBA32Uint: case MTLPixelFormatRGBA32Sint: case MTLPixelFormatRGBA32Float:
        return rn_row_bytes(format, 1);
    default: return 0;
    }
}

@interface RedNaviM2VBuffer (RNIOValidation)
- (BOOL)isAliasable;
- (BOOL)isPurgeable;
@end
@interface RedNaviM2VTexture (RNIOValidation)
- (BOOL)isAliasable;
- (BOOL)isPurgeable;
- (BOOL)isSparse;
@end

static int rn_io_bind(rn_io_request *op, RedNaviM2VDevice *device, id obj) {
    rn_io_resource *r = &op->target;
    r->device = device.rnHandle;
    MTLStorageMode mode;
    if (op->kind == RN_IO_BUFFER) {
        if (object_getClass(obj) != RedNaviM2VBuffer.class) return EINVAL;
        RedNaviM2VBuffer *b = obj;
        if (b.device != device || !b.handle) return EXDEV;
        r->excluded = b.iosurface || b.protectionOptions || b.heap || b.isAliasable || b.isPurgeable;
        r->buffer = b.handle;
        r->length = b.length;
        mode = b.storageMode;
    } else {
        if (object_getClass(obj) != RedNaviM2VTexture.class) return EINVAL;
        RedNaviM2VTexture *t = obj;
        if (t.device != device || !t.handle) return EXDEV;
        r->excluded = t.iosurface || t.protectionOptions || t.heap || t.buffer || t.parentTexture ||
                      t.isFramebufferOnly || t.isSparse || t.isAliasable || t.isPurgeable;
        r->texture = t.handle;
        mode = t.storageMode;
        rn_io_dimension dimension;
        switch (t.textureType) {
        case MTLTextureType1D: dimension = RN_IO_1D; break;
        case MTLTextureType1DArray: dimension = RN_IO_1D_ARRAY; break;
        case MTLTextureType2D: dimension = RN_IO_2D; break;
        case MTLTextureType2DArray: dimension = RN_IO_2D_ARRAY; break;
        case MTLTextureType3D: dimension = RN_IO_3D; break;
        case MTLTextureTypeCube: dimension = RN_IO_CUBE; break;
        case MTLTextureTypeCubeArray: dimension = RN_IO_CUBE_ARRAY; break;
        default: return ENOTSUP;
        }
        r->shape = (rn_io_texture){{t.width,t.height,t.depth}, t.mipmapLevelCount,
                                   t.arrayLength, t.sampleCount, rn_io_texel(t.pixelFormat), dimension};
    }
    switch (mode) {
    case MTLStorageModeShared: r->storage = RN_IO_SHARED; return 0;
    case MTLStorageModeManaged: r->storage = RN_IO_MANAGED; return 0;
    case MTLStorageModePrivate: r->storage = RN_IO_PRIVATE; return 0;
    default: return ENOTSUP;
    }
}

static int rn_io_take_scratch(void *ctx, size_t minimum, rn_io_resource *resource, void **token) {
    RNM2VIOQueue *q = (__bridge RNM2VIOQueue *)ctx;
    @autoreleasepool {
        @try {
            id<MTLIOScratchBuffer> scratch = [q->_allocator newScratchBufferWithMinimumSize:minimum];
            if (!scratch) return ECANCELED;
            if (![scratch respondsToSelector:@selector(buffer)]) return EINVAL;
            id buffer = scratch.buffer;
            rn_io_request op = {.kind=RN_IO_BUFFER};
            int rc = rn_io_bind(&op, q->_device, buffer);
            if (rc) return rc;
            *resource = op.target;
            // Preserve both objects through the last fence, including a
            // wrapper that vends a different buffer on its next getter.
            *token = (__bridge_retained void *)@[scratch, buffer];
            return 0;
        } @catch (NSException *exception) { return EIO; }
    }
}

// Weak commands do not pin objects while queued. A disappearing reference
// fails preflight, before using any file descriptor or native resource.
@interface RNM2VIOWeak : NSObject
@property(nonatomic,weak) id value;
@end
@implementation RNM2VIOWeak
@end

static bool rn_io_writable(const void *p, size_t size) { return rn_host_range_writable(p, size); }

static int rn_io_run_job(void *ptr, unsigned lane, const atomic_bool *cancel) {
    @autoreleasepool {
        @try { return [(__bridge RNM2VIOCommand *)ptr rnRun:lane cancel:cancel]; }
        @catch (NSException *exception) { return EIO; }
    }
}
static void rn_io_notify_job(void *ptr) {
    @autoreleasepool { [(__bridge RNM2VIOCommand *)ptr rnNotify]; }
}

@implementation RNM2VIOCommand {
    RNM2VIOQueue *_owner;
    rn_io_job _job;
    rn_io_progress _progress;
    NSMutableData *_program;
    NSMutableArray *_references;
    NSMutableArray<MTLIOCommandBufferHandler> *_handlers;
    NSMutableArray<NSString *> *_groups;
    NSError *_failure;
    BOOL _sealed, _retained;
}
- (instancetype)init { return nil; }
- (instancetype)initWithQueue:(RNM2VIOQueue *)queue retained:(BOOL)retained {
    if ((self = [super init])) {
        _owner = queue;
        _retained = retained;
        _program = [NSMutableData new];
        _references = [NSMutableArray new];
        _handlers = [NSMutableArray new];
        rn_io_job_init(&_job, &queue->_queue);
    }
    return self;
}
- (void)dealloc {
    if (_owner) rn_io_abandon(&_job);
}
- (void)rnCheckEncoding {
    if (_sealed) rn_invalid(@"Metal I/O command buffer already committed");
}
- (void)rnFail:(int)code message:(NSString *)message {
    @synchronized (self) {
        [self rnCheckEncoding];
        if (_failure || !rn_io_reject(&_job, code)) return;
        NSString *group = _groups.lastObject ?: self.label;
        if (group.length) message = [NSString stringWithFormat:@"%@ (%@)", message, group];
        _failure = rn_io_error(code, message, NO);
    }
}
- (void)rnKeep:(id)obj {
    if (_retained) {
        [_references addObject:obj];
    } else {
        RNM2VIOWeak *ref = [RNM2VIOWeak new];
        ref.value = obj;
        [_references addObject:ref];
    }
}
- (void)rnAppend:(rn_io_request)op source:(id)source target:(id)target {
    @synchronized (self) {
        [self rnCheckEncoding];
        if (_failure) return;
        if (op.kind == RN_IO_SIGNAL || op.kind == RN_IO_WAIT) {
            if (object_getClass(target) != RNM2VSharedEvent.class) {
                [self rnFail:ENOTSUP message:@"Metal I/O requires a local RedNavi shared event"];
                return;
            }
            [self rnKeep:target];
        } else if (op.kind != RN_IO_BARRIER) {
            RNM2VIOFile *file = source;
            if (object_getClass(source) != RNM2VIOFile.class || file->_fd < 0 ||
                file->_device != _owner->_device || file->_runtime != _owner->_runtime) {
                [self rnFail:EBADF message:@"Invalid or foreign Metal I/O file handle"];
                return;
            }
            if ((op.kind == RN_IO_BUFFER && object_getClass(target) != RedNaviM2VBuffer.class) ||
                (op.kind == RN_IO_TEXTURE && object_getClass(target) != RedNaviM2VTexture.class)) {
                [self rnFail:EINVAL message:@"Invalid Metal I/O destination"];
                return;
            }
            // Only a retained file/resource pair has a stable identity here.
            // Keep one pair and bind the combined range once at execution.
            if (_retained && target && _program.length) {
                rn_io_request *ops = _program.mutableBytes;
                rn_io_request *last = &ops[_program.length / sizeof(*ops) - 1];
                if (last->kind == op.kind && _references.lastObject == target &&
                    _references[_references.count - 2] == source) {
                    if (rn_io_contiguous(last, last->size, &op)) {
                        last->size += op.size;
                        return;
                    }
                    if (rn_io_contiguous_rows(last, last->region.size.y, &op)) {
                        last->region.size.y += op.region.size.y;
                        return;
                    }
                }
            }
            [self rnKeep:source];
            if (target) [self rnKeep:target];
        }
        [_program appendBytes:&op length:sizeof(op)];
    }
}
- (void)loadBytes:(void *)bytes size:(NSUInteger)size sourceHandle:(id<MTLIOFileHandle>)file
    sourceHandleOffset:(NSUInteger)sourceOffset {
    rn_io_request op = {.kind=RN_IO_BYTES, .bytes=bytes, .size=size, .file.offset=sourceOffset};
    [self rnAppend:op source:file target:nil];
}
- (void)loadBuffer:(id<MTLBuffer>)buffer offset:(NSUInteger)offset size:(NSUInteger)size
    sourceHandle:(id<MTLIOFileHandle>)file sourceHandleOffset:(NSUInteger)sourceOffset {
    rn_io_request op = {.kind=RN_IO_BUFFER, .offset=offset, .size=size, .file.offset=sourceOffset};
    [self rnAppend:op source:file target:buffer];
}
- (void)loadTexture:(id<MTLTexture>)texture slice:(NSUInteger)slice level:(NSUInteger)level size:(MTLSize)size
    sourceBytesPerRow:(NSUInteger)row sourceBytesPerImage:(NSUInteger)image destinationOrigin:(MTLOrigin)origin
    sourceHandle:(id<MTLIOFileHandle>)file sourceHandleOffset:(NSUInteger)sourceOffset {
    rn_io_request op = {.kind=RN_IO_TEXTURE, .file.offset=sourceOffset,
        .region={{origin.x,origin.y,origin.z},{size.width,size.height,size.depth},slice,level,row,image}};
    [self rnAppend:op source:file target:texture];
}
- (void)addBarrier {
    [self rnAppend:(rn_io_request){.kind=RN_IO_BARRIER} source:nil target:nil];
}
- (void)copyStatusToBuffer:(id<MTLBuffer>)buffer offset:(NSUInteger)offset {
    [self rnFail:ENOTSUP message:@"Metal I/O status copies are unavailable"];
}
- (void)signalEvent:(id<MTLSharedEvent>)event value:(uint64_t)value {
    [self rnAppend:(rn_io_request){.kind=RN_IO_SIGNAL, .value=value} source:nil target:event];
}
- (void)waitForEvent:(id<MTLSharedEvent>)event value:(uint64_t)value {
    [self rnAppend:(rn_io_request){.kind=RN_IO_WAIT, .value=value} source:nil target:event];
}
- (void)pushDebugGroup:(NSString *)name {
    @synchronized (self) {
        [self rnCheckEncoding];
        if (!_groups) _groups = [NSMutableArray new];
        [_groups addObject:[name copy] ?: @""];
    }
}
- (void)popDebugGroup {
    @synchronized (self) {
        [self rnCheckEncoding];
        if (!_groups.count) [self rnFail:EINVAL message:@"Unbalanced Metal I/O debug group"];
        else [_groups removeLastObject];
    }
}
- (void)addCompletedHandler:(MTLIOCommandBufferHandler)handler {
    @synchronized (self) {
        [self rnCheckEncoding];
        if (handler) [_handlers addObject:[handler copy]];
    }
}
- (void)enqueue { rn_io_enqueue(&_job); }
- (void)commit {
    @synchronized (self) {
        if (_sealed) return;
        _sealed = YES;
        void *owner = (__bridge_retained void *)self;
        if (!rn_io_commit(&_job, owner, rn_io_run_job, rn_io_notify_job, release_objc))
            release_objc(owner);
    }
}
- (void)tryCancel { rn_io_cancel(&_job); }
- (void)waitUntilCompleted { (void)rn_io_wait(&_job); }
- (MTLIOStatus)status {
    bool terminal;
    int rc = rn_io_result(&_job, &terminal);
    if (!terminal) return MTLIOStatusPending;
    if (rc == ECANCELED) return MTLIOStatusCancelled;
    return rc ? MTLIOStatusError : MTLIOStatusComplete;
}
- (NSError *)error {
    bool terminal;
    int rc = rn_io_result(&_job, &terminal);
    if (!terminal || !rc || rc == ECANCELED) return nil;
    @synchronized (self) {
        if (!_failure) {
            NSString *why = rc == EAGAIN ? @"Metal I/O queue is full" : @"Metal I/O load failed";
            _failure = rn_io_error(rc, why, NO);
        }
        return _failure;
    }
}
- (int)rnBindProgram:(rn_io_request *)ops count:(size_t)count {
    if (!_retained) {
        for (NSUInteger i = 0; i < _references.count; ++i) {
            id obj = ((RNM2VIOWeak *)_references[i]).value;
            if (!obj) return EINVAL;
            _references[i] = obj;
        }
    }
    NSUInteger cursor = 0;
    for (size_t i = 0; i < count; ++i) {
        rn_io_request *op = &ops[i];
        if (op->kind == RN_IO_BARRIER) continue;
        if (op->kind == RN_IO_SIGNAL || op->kind == RN_IO_WAIT) {
            RNM2VSharedEvent *event = _references[cursor++];
            if ((id)event.device != _owner->_device || !event.handle) return EXDEV;
            op->target.device = _owner->_runtime;
            op->event = event.handle;
            continue;
        }
        RNM2VIOFile *file = _references[cursor++];
        op->file.device = file->_runtime;
        op->file.fd = file->_fd;
        if (op->kind != RN_IO_BYTES) {
            int rc = rn_io_bind(op, _owner->_device, _references[cursor++]);
            if (rc) return rc;
        }
    }
    return 0;
}
- (int)rnRun:(unsigned)lane cancel:(const atomic_bool *)cancel {
    if (!_owner->_runtime || _owner->_runtime != _owner->_device.rnHandle) return ENODEV;
    size_t count = _program.length / sizeof(rn_io_request);
    rn_io_request *ops = _program.mutableBytes;
    if (!_progress.prepared) {
        int rc = [self rnBindProgram:ops count:count];
        if (rc) return rc;
    }
    rn_io_upload *u = &_owner->_uploads[lane];
    rn_io_stats stats = {0};
    rn_io_reader reader = {pread, rn_io_writable, cancel, &stats};
    int rc = rn_io_execute(u, &reader, ops, count, &_progress);
    if ((rc == EIO || rc == ENOMEM) && u->error[0]) {
        NSString *detail = [NSString stringWithUTF8String:u->error];
        _failure = rn_io_error(rc, detail ?: @"Metal I/O upload failed", NO);
    }
    return rc;
}
- (void)rnNotify {
    for (MTLIOCommandBufferHandler handler in _handlers) {
        @try { handler(self); }
        @catch (NSException *exception) { os_log_error(rn_log(), "rn-m2v Metal I/O handler threw"); }
    }
    _handlers = nil;
    _program = nil;
    _groups = nil;
    _references = nil;
}
@end
