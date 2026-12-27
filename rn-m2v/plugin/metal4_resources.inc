// SPDX-License-Identifier: LGPL-3.0-or-later
#include "metal4_blit.h"

static void rn4_hold_object(void *p) { (void)CFBridgingRetain((__bridge id)p); }
static void rn4_drop_object(void *p) { (void)CFBridgingRelease(p); }
static const rn4_refs rn4_objects = {rn4_hold_object, rn4_drop_object};

static void rn4_require(rn4_result result) {
    if (result) rn_invalid(@(rn4_reason(result)));
}

@interface RNM2V4Catalog : NSObject {
@public
    rn4_index names;
    NSUInteger unindexed;
}
@end
@implementation RNM2V4Catalog
- (void)dealloc { rn4_index_destroy(&names); }
@end

@interface RNM2V4Cell : NSObject
@property(nonatomic, weak) id object;
@end
@implementation RNM2V4Cell
@end

// The publication lives on the resource. Its weak cell stays alive until the
// entry is removed under the catalog lock. No device -> resource retain cycle.
@interface RNM2V4Publication : NSObject {
@public
    RNM2V4Catalog *catalog;
    RNM2V4Cell *cell;
    rn4_name name;
    BOOL indexed;
}
@end
@implementation RNM2V4Publication
- (void)dealloc {
    if (!catalog) return;
    @synchronized (catalog) {
        if (indexed) rn4_unpublish(&catalog->names, name);
        else catalog->unindexed--;
    }
}
@end

static char rn4_catalog_key, rn4_publication_key;

static uint64_t rn4_export(id object, rn4_kind kind, uint64_t value) {
    // Repeated getters need neither another device/length message nor a
    // catalog lock. The resource and its publication have the same lifetime.
    if (!value || objc_getAssociatedObject(object, &rn4_publication_key)) return value;
    id device = [object device];
    uint64_t length = kind == RN4_BUFFER ? ((RedNaviM2VBuffer *)object).length : 1;
    if (!device || !length) return value;
    @synchronized (device) {
        if (objc_getAssociatedObject(object, &rn4_publication_key)) return value;
        RNM2V4Catalog *index = objc_getAssociatedObject(device, &rn4_catalog_key);
        if (!index) {
            index = [RNM2V4Catalog new];
            objc_setAssociatedObject(device, &rn4_catalog_key, index, OBJC_ASSOCIATION_RETAIN);
        }
        RNM2V4Publication *p = [RNM2V4Publication new];
        p->cell = [RNM2V4Cell new];
        p->cell.object = object;
        p->name = (rn4_name){value, length, (__bridge void *)p->cell, kind};
        @synchronized (index) {
            p->catalog = index;
            p->indexed = rn4_publish(&index->names, p->name) == RN4_OK;
            // Fail closed while any unindexed name could alias a known one.
            if (!p->indexed) index->unindexed++;
        }
        objc_setAssociatedObject(object, &rn4_publication_key, p, OBJC_ASSOCIATION_RETAIN);
    }
    return value; // preserve the runtime ABI, including argument buffers
}

static BOOL rn4_live(id object, id device, rn4_kind kind) {
    switch (kind) {
        case RN4_BUFFER: {
            RedNaviM2VBuffer *b = object;
            return [b isKindOfClass:RedNaviM2VBuffer.class] && b.device == device && b.handle &&
                   ![(id<MTLBuffer>)b isAliasable];
        }
        case RN4_TEXTURE: {
            RedNaviM2VTexture *t = object;
            return [t isKindOfClass:RedNaviM2VTexture.class] && t.device == device && t.handle &&
                   !t.framebufferOnly && t.storageMode != MTLStorageModeMemoryless &&
                   ![(id<MTLTexture>)t isAliasable];
        }
        case RN4_SAMPLER: {
            RedNaviM2VSampler *s = object;
            return [s isKindOfClass:RedNaviM2VSampler.class] && s.device == device && s.handle;
        }
        default: return NO;
    }
}

static id rn4_find(id device, rn4_kind kind, uint64_t value, rn4_resource *out) {
    if (!value) return nil;
    RNM2V4Catalog *index = objc_getAssociatedObject(device, &rn4_catalog_key);
    if (!index) return nil;
    id object;
    @synchronized (index) {
        if (index->unindexed) return nil;
        const rn4_name *name = rn4_lookup(&index->names, kind, value);
        if (!name) return nil;
        object = [(__bridge RNM2V4Cell *)name->cookie object];
        *out = (rn4_resource){(__bridge void *)object, (__bridge const void *)device,
                             kind, name->base, name->length};
    }
    return rn4_live(object, device, kind) ? object : nil;
}

@interface RNM2V4Allocator : NSObject <MTL4CommandAllocator> {
@public
    rn4_arena arena;
}
@property(readonly) id<MTLDevice> device;
@property(readonly) NSString *label;
- (instancetype)initWithDevice:(id)device label:(NSString *)label;
@end

@implementation RNM2V4Allocator
- (instancetype)initWithDevice:(id)device label:(NSString *)label {
    if ((self = [super init])) {
        if (rn4_arena_init(&arena, (__bridge const void *)device, rn4_objects, RN4_DEFAULT_LIMIT)) return nil;
        _device = device;
        _label = [label copy];
    }
    return self;
}
- (uint64_t)allocatedSize { return atomic_load_explicit(&arena.allocated, memory_order_relaxed); }
- (void)reset { rn4_require(rn4_reset(&arena)); }
- (void)dealloc { if (_device) rn4_arena_destroy(&arena); }
@end

@interface RNM2V4Table : NSObject <MTL4ArgumentTable> {
@public
    rn4_table slots;
}
@property(readonly) id<MTLDevice> device;
@property(nonatomic, readonly) NSString *label;
- (instancetype)initWithDevice:(id)device descriptor:(MTL4ArgumentTableDescriptor *)desc error:(NSError **)error;
@end

@implementation RNM2V4Table
- (instancetype)initWithDevice:(id)device descriptor:(MTL4ArgumentTableDescriptor *)desc error:(NSError **)error {
    if ((self = [super init])) {
        // Always zero storage, even when initializeBindings permits undefined slots.
        rn4_result result = rn4_table_init(&slots, (__bridge const void *)device, rn4_objects,
            rn_next_trace_id(), desc.maxBufferBindCount, desc.maxTextureBindCount,
            desc.maxSamplerStateBindCount, desc.supportAttributeStrides);
        if (result) return rn_pipeline_error(error, @(rn4_reason(result)));
        _device = device;
        _label = [desc.label copy];
    }
    return self;
}
- (void)dealloc { rn4_table_destroy(&slots); }
- (void)rnSet:(rn4_kind)kind index:(NSUInteger)i value:(uint64_t)value
      strided:(BOOL)strided stride:(NSUInteger)stride {
    rn4_resource resource = {0};
    __attribute__((objc_precise_lifetime)) id live = rn4_find(_device, kind, value, &resource);
    void *old;
    rn4_result result;
    @synchronized (self) {
        result = rn4_replace(&slots, kind, i, value, strided, stride, live ? &resource : NULL, &old);
    }
    if (old) rn4_drop_object(old);
    rn4_require(result);
}
- (void)setAddress:(MTLGPUAddress)address atIndex:(NSUInteger)i {
    [self rnSet:RN4_BUFFER index:i value:address strided:NO stride:0];
}
- (void)setAddress:(MTLGPUAddress)address attributeStride:(NSUInteger)stride atIndex:(NSUInteger)i {
    [self rnSet:RN4_BUFFER index:i value:address strided:YES stride:stride];
}
- (void)setTexture:(MTLResourceID)rid atIndex:(NSUInteger)i {
    [self rnSet:RN4_TEXTURE index:i value:rid._impl strided:NO stride:0];
}
- (void)setSamplerState:(MTLResourceID)rid atIndex:(NSUInteger)i {
    [self rnSet:RN4_SAMPLER index:i value:rid._impl strided:NO stride:0];
}
- (void)setResource:(MTLResourceID)rid atBufferIndex:(NSUInteger)i {
    if (i >= slots.counts[RN4_BUFFER]) { rn4_require(RN4_RANGE); return; }
    if (rid._impl) { rn_invalid(@"Metal 4 resource IDs in buffer slots are unavailable"); return; }
    [self setAddress:0 atIndex:i];
}
@end
