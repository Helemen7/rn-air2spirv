#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <IOSurface/IOSurface.h>
#import <objc/runtime.h>
#import <objc/message.h>
#import <os/log.h>
#include <CommonCrypto/CommonDigest.h>
#include <dlfcn.h>
#include <mach/mach.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

#import "objects.h"
#import "x420.h"
#ifdef RN_M2V_FX314
#import "fx314.h"
#endif

static _Thread_local char g_err[512];
static _Atomic uint64_t g_rn_trace_id = 0;

static os_log_t rn_log(void) {
    static os_log_t log = NULL;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ log = os_log_create("org.rednavi.m2v", "plugin"); });
    return log;
}

uint64_t rn_next_trace_id(void) {
    return atomic_fetch_add_explicit(&g_rn_trace_id, 1, memory_order_relaxed) + 1;
}

static void release_surface(void *ctx) { CFRelease(ctx); }
static uint32_t surface_seed(void *ctx) { return IOSurfaceGetSeed((IOSurfaceRef)ctx); }
static int surface_sole_owner(void *ctx) {
    return ctx && CFGetRetainCount((CFTypeRef)ctx) <= 1 ? 1 : 0;
}
static void release_objc(void *ctx) {
    @autoreleasepool {
        (void)CFBridgingRelease(ctx);
    }
}

BOOL rn_host_range_writable(const void *base, size_t len) {
    if (!base || !len) return NO;
    uintptr_t cur = (uintptr_t)base;
    if (len > UINTPTR_MAX - cur) return NO;
    uintptr_t end = cur + len;
    while (cur < end) {
        vm_address_t regionAddr = (vm_address_t)cur;
        vm_size_t regionSize = 0;
        vm_region_basic_info_data_64_t info;
        mach_msg_type_number_t count = VM_REGION_BASIC_INFO_COUNT_64;
        mach_port_t obj = MACH_PORT_NULL;
        kern_return_t kr = vm_region_64(mach_task_self(), &regionAddr, &regionSize,
                                        VM_REGION_BASIC_INFO_COUNT_64, (vm_region_info_t)&info, &count, &obj);
        if (obj != MACH_PORT_NULL) mach_port_deallocate(mach_task_self(), obj);
        if (kr != KERN_SUCCESS || regionAddr > cur || regionSize == 0) return NO;
        if ((info.protection & (VM_PROT_READ | VM_PROT_WRITE)) != (VM_PROT_READ | VM_PROT_WRITE)) return NO;
        uintptr_t next = (uintptr_t)regionAddr + (uintptr_t)regionSize;
        if (next <= cur) return NO;
        cur = next;
    }
    return YES;
}

// VK_EXT_external_memory_host (RADV minImportedHostPointerAlignment = 4096)
// requires both pointer and length to be multiples of the host page size.
// macOS IOSurfaceGetAllocSize returns the logical byte size (e.g., 1920x30x4 =
// 230,400, not a multiple of 4096) even though XNU always maps full RW pages
// (233,472 bytes). Round up ONLY when base is page-aligned and vm_region_64
// confirms the rounded range lies inside the same RW mapping.
size_t rn_page_aligned_import_len(const void *base, size_t len) {
    if (!base || !len) return 0;
    size_t page = (size_t)vm_page_size;
    if (!page) page = 4096;
    if (((uintptr_t)base % page) != 0 || (len % page) == 0) return len;
    if (len > SIZE_MAX - (page - 1)) return 0;
    size_t rounded = (len + page - 1) & ~(page - 1);
    vm_address_t regionAddr = (vm_address_t)base;
    vm_size_t regionSize = 0;
    vm_region_basic_info_data_64_t info;
    mach_msg_type_number_t count = VM_REGION_BASIC_INFO_COUNT_64;
    mach_port_t obj = MACH_PORT_NULL;
    kern_return_t kr = vm_region_64(mach_task_self(), &regionAddr, &regionSize,
                                    VM_REGION_BASIC_INFO_64, (vm_region_info_t)&info, &count, &obj);
    if (obj != MACH_PORT_NULL) mach_port_deallocate(mach_task_self(), obj);
    if (kr == KERN_SUCCESS &&
        regionAddr <= (vm_address_t)base &&
        ((vm_address_t)base - regionAddr) <= regionSize &&
        regionSize - ((vm_address_t)base - regionAddr) >= rounded &&
        (info.protection & (VM_PROT_READ | VM_PROT_WRITE)) == (VM_PROT_READ | VM_PROT_WRITE)) {
        return rounded;
    }
    return len;
}

@interface RNM2VDeallocGuard : NSObject
@property (atomic) BOOL armed;
@property (nonatomic) void *pointer;
@property (nonatomic) NSUInteger length;
@property (nonatomic, copy) void (^deallocator)(void *, NSUInteger);
@end
@implementation RNM2VDeallocGuard
- (void)dealloc {
    if (self.armed && _deallocator) _deallocator(_pointer, _length);
}
@end

static NSUInteger rn_desc_protection(id desc) {
    SEL sel = sel_registerName("protectionOptions");
    if (!desc || ![desc respondsToSelector:sel]) return 0;
    return ((NSUInteger (*)(id, SEL))objc_msgSend)(desc, sel);
}

static MTLPurgeableState rn_update_purgeable(MTLPurgeableState *slot, MTLPurgeableState state) {
    MTLPurgeableState prev = *slot ?: MTLPurgeableStateNonVolatile;
    if (state != MTLPurgeableStateKeepCurrent) *slot = state;
    return prev;
}

static void rn_wait_device_idle(id device) {
    if (!device || ![device respondsToSelector:@selector(rnHandle)]) return;
    rn_m2v_device *raw = ((rn_m2v_device *(*)(id, SEL))objc_msgSend)(device, @selector(rnHandle));
    if (raw) rn_m2v_wait_idle(raw);
}

static void rn_pixel_format_layout(MTLPixelFormat format, NSUInteger *blockBytes, NSUInteger *bw, NSUInteger *bh) {
    *bw = 1;
    *bh = 1;
    switch (format) {
    case MTLPixelFormatA8Unorm:
    case MTLPixelFormatR8Unorm:
    case MTLPixelFormatR8Unorm_sRGB:
    case MTLPixelFormatR8Snorm:
    case MTLPixelFormatR8Uint:
    case MTLPixelFormatR8Sint:
    case MTLPixelFormatStencil8:
        *blockBytes = 1; return;
    case MTLPixelFormatR16Unorm:
    case MTLPixelFormatR16Snorm:
    case MTLPixelFormatR16Uint:
    case MTLPixelFormatR16Sint:
    case MTLPixelFormatR16Float:
    case MTLPixelFormatRG8Unorm:
    case MTLPixelFormatRG8Unorm_sRGB:
    case MTLPixelFormatRG8Snorm:
    case MTLPixelFormatRG8Uint:
    case MTLPixelFormatRG8Sint:
    case MTLPixelFormatB5G6R5Unorm:
    case MTLPixelFormatA1BGR5Unorm:
    case MTLPixelFormatABGR4Unorm:
    case MTLPixelFormatBGR5A1Unorm:
    case MTLPixelFormatDepth16Unorm:
        *blockBytes = 2; return;
    case MTLPixelFormatGBGR422:
    case MTLPixelFormatBGRG422:
        *blockBytes = 4; *bw = 2; *bh = 1; return;
    case MTLPixelFormatR32Uint:
    case MTLPixelFormatR32Sint:
    case MTLPixelFormatR32Float:
    case MTLPixelFormatRG16Unorm:
    case MTLPixelFormatRG16Snorm:
    case MTLPixelFormatRG16Uint:
    case MTLPixelFormatRG16Sint:
    case MTLPixelFormatRG16Float:
    case MTLPixelFormatRGBA8Unorm:
    case MTLPixelFormatRGBA8Unorm_sRGB:
    case MTLPixelFormatRGBA8Snorm:
    case MTLPixelFormatRGBA8Uint:
    case MTLPixelFormatRGBA8Sint:
    case MTLPixelFormatBGRA8Unorm:
    case MTLPixelFormatBGRA8Unorm_sRGB:
    case MTLPixelFormatRGB10A2Unorm:
    case MTLPixelFormatRGB10A2Uint:
    case MTLPixelFormatRG11B10Float:
    case MTLPixelFormatRGB9E5Float:
    case MTLPixelFormatBGR10A2Unorm:
    case MTLPixelFormatBGR10_XR:
    case MTLPixelFormatBGR10_XR_sRGB:
    case MTLPixelFormatDepth32Float:
    case MTLPixelFormatDepth24Unorm_Stencil8:
    case MTLPixelFormatX24_Stencil8:
        *blockBytes = 4; return;
    case MTLPixelFormatRG32Uint:
    case MTLPixelFormatRG32Sint:
    case MTLPixelFormatRG32Float:
    case MTLPixelFormatRGBA16Unorm:
    case MTLPixelFormatRGBA16Snorm:
    case MTLPixelFormatRGBA16Uint:
    case MTLPixelFormatRGBA16Sint:
    case MTLPixelFormatRGBA16Float:
    case MTLPixelFormatBGRA10_XR:
    case MTLPixelFormatBGRA10_XR_sRGB:
    case MTLPixelFormatDepth32Float_Stencil8:
    case MTLPixelFormatX32_Stencil8:
        *blockBytes = 8; return;
    case MTLPixelFormatRGBA32Uint:
    case MTLPixelFormatRGBA32Sint:
    case MTLPixelFormatRGBA32Float:
        *blockBytes = 16; return;
    case MTLPixelFormatBC1_RGBA:
    case MTLPixelFormatBC1_RGBA_sRGB:
    case MTLPixelFormatBC4_RUnorm:
    case MTLPixelFormatBC4_RSnorm:
        *blockBytes = 8; *bw = 4; *bh = 4; return;
    case MTLPixelFormatBC2_RGBA:
    case MTLPixelFormatBC2_RGBA_sRGB:
    case MTLPixelFormatBC3_RGBA:
    case MTLPixelFormatBC3_RGBA_sRGB:
    case MTLPixelFormatBC5_RGUnorm:
    case MTLPixelFormatBC5_RGSnorm:
    case MTLPixelFormatBC6H_RGBFloat:
    case MTLPixelFormatBC6H_RGBUfloat:
    case MTLPixelFormatBC7_RGBAUnorm:
    case MTLPixelFormatBC7_RGBAUnorm_sRGB:
        *blockBytes = 16; *bw = 4; *bh = 4; return;
    default:
        *blockBytes = 4; return;
    }
}

static uint64_t rn_row_bytes(MTLPixelFormat format, NSUInteger width) {
    NSUInteger bbytes = 4, bw = 1, bh = 1;
    rn_pixel_format_layout(format, &bbytes, &bw, &bh);
    return (uint64_t)((width + bw - 1) / bw) * (uint64_t)bbytes;
}

static uint64_t rn_block_rows(MTLPixelFormat format, NSUInteger height) {
    NSUInteger bbytes = 4, bw = 1, bh = 1;
    rn_pixel_format_layout(format, &bbytes, &bw, &bh);
    return (uint64_t)((height + bh - 1) / bh);
}

static BOOL pack_texture_desc(MTLTextureDescriptor *desc, rn_m2v_texture_desc *out) {
    if (!desc || !desc.pixelFormat) return NO;
    if (!desc.width || !desc.height || !desc.depth || !desc.mipmapLevelCount || !desc.sampleCount || !desc.arrayLength)
        return NO;
    if ((NSUInteger)desc.textureType > UINT32_MAX || desc.width > UINT32_MAX || desc.height > UINT32_MAX ||
        desc.depth > UINT32_MAX || desc.mipmapLevelCount > UINT32_MAX || desc.sampleCount > UINT32_MAX ||
        desc.arrayLength > UINT32_MAX)
        return NO;
    out->texture_type = (uint32_t)desc.textureType;
    out->pixel_format = (uint32_t)desc.pixelFormat;
    out->width = (uint32_t)desc.width;
    out->height = (uint32_t)desc.height;
    out->depth = (uint32_t)desc.depth;
    out->mipmap_level_count = (uint32_t)desc.mipmapLevelCount;
    out->sample_count = (uint32_t)desc.sampleCount;
    out->array_length = (uint32_t)desc.arrayLength;
    out->usage = (uint32_t)desc.usage;
    MTLTextureSwizzleChannels sw = desc.swizzle;
    out->swizzle_r = (uint8_t)sw.red;
    out->swizzle_g = (uint8_t)sw.green;
    out->swizzle_b = (uint8_t)sw.blue;
    out->swizzle_a = (uint8_t)sw.alpha;
    out->swizzle_set = 1;
    out->storage_mode = (uint32_t)desc.storageMode;
    return YES;
}

static void rn_populate_texture(RedNaviM2VTexture *out, id device, rn_m2v_texture *handle, MTLTextureDescriptor *desc) {
    out.device = device;
    out.handle = handle;
    out.textureType = desc.textureType;
    out.width = desc.width;
    out.height = desc.height;
    out.depth = desc.depth;
    out.mipmapLevelCount = desc.mipmapLevelCount;
    out.arrayLength = desc.arrayLength;
    out.sampleCount = desc.sampleCount;
    out.pixelFormat = desc.pixelFormat;
    out.usage = desc.usage;
    out.storageMode = desc.storageMode;
    out.protectionOptions = rn_desc_protection(desc);
    out.framebufferOnly = NO;
    out.allowGPUOptimizedContents = desc.allowGPUOptimizedContents;
    out.swizzle = desc.swizzle;
}

static void pack_stencil_desc(MTLStencilDescriptor *src, rn_m2v_stencil_desc *dst) {
    if (!src) {
        dst->failure_op = (uint32_t)MTLStencilOperationKeep;
        dst->depth_failure_op = (uint32_t)MTLStencilOperationKeep;
        dst->pass_op = (uint32_t)MTLStencilOperationKeep;
        dst->compare = (uint32_t)MTLCompareFunctionAlways;
        dst->read_mask = UINT32_MAX;
        dst->write_mask = UINT32_MAX;
        return;
    }
    dst->failure_op = (uint32_t)src.stencilFailureOperation;
    dst->depth_failure_op = (uint32_t)src.depthFailureOperation;
    dst->pass_op = (uint32_t)src.depthStencilPassOperation;
    dst->compare = (uint32_t)src.stencilCompareFunction;
    dst->read_mask = src.readMask;
    dst->write_mask = src.writeMask;
}

static NSString *bundle_vk(NSString *file) {
    Dl_info info;
    if (!dladdr((const void *)rn_probe_admitted, &info) || !info.dli_fname) return nil;
    NSString *exe = [NSString stringWithUTF8String:info.dli_fname];
    NSString *root = [[[exe stringByDeletingLastPathComponent] stringByDeletingLastPathComponent] stringByDeletingLastPathComponent];
    return [[root stringByAppendingPathComponent:@"Contents/Resources/vk"] stringByAppendingPathComponent:file];
}

static void pack_vertex(MTLVertexDescriptor *vd, rn_m2v_vertex_attr *attrs, rn_m2v_vertex_layout *layouts) {
    memset(attrs, 0, sizeof(rn_m2v_vertex_attr) * 31);
    memset(layouts, 0, sizeof(rn_m2v_vertex_layout) * 31);
    if (!vd) return;
    for (NSUInteger i = 0; i < 31; i++) {
        MTLVertexAttributeDescriptor *a = vd.attributes[i];
        attrs[i].format = (uint32_t)a.format;
        attrs[i].offset = (uint32_t)a.offset;
        attrs[i].buffer_index = (uint32_t)a.bufferIndex;
        MTLVertexBufferLayoutDescriptor *l = vd.layouts[i];
        layouts[i].buffer_index = (uint32_t)i;
        layouts[i].stride = (l.stride == MTLBufferLayoutStrideDynamic) ? UINT32_MAX : (uint32_t)l.stride;
        layouts[i].step_function = (uint32_t)l.stepFunction;
        layouts[i].step_rate = (uint32_t)l.stepRate;
    }
}

static unsigned rn_data_type_size(MTLDataType t) {
    switch (t) {
    case MTLDataTypeBool: case MTLDataTypeChar: case MTLDataTypeUChar: return 1;
    case MTLDataTypeBool2: case MTLDataTypeChar2: case MTLDataTypeUChar2: case MTLDataTypeShort: case MTLDataTypeUShort: case MTLDataTypeHalf: return 2;
    case MTLDataTypeBool3: case MTLDataTypeChar3: case MTLDataTypeUChar3: return 3;
    case MTLDataTypeBool4: case MTLDataTypeChar4: case MTLDataTypeUChar4: case MTLDataTypeShort2: case MTLDataTypeUShort2: case MTLDataTypeHalf2: case MTLDataTypeInt: case MTLDataTypeUInt: case MTLDataTypeFloat: return 4;
    case MTLDataTypeShort3: case MTLDataTypeUShort3: case MTLDataTypeHalf3: return 6;
    case MTLDataTypeShort4: case MTLDataTypeUShort4: case MTLDataTypeHalf4: case MTLDataTypeInt2: case MTLDataTypeUInt2: case MTLDataTypeFloat2: case MTLDataTypeLong: case MTLDataTypeULong: return 8;
    case MTLDataTypeInt3: case MTLDataTypeUInt3: case MTLDataTypeFloat3: return 12;
    case MTLDataTypeInt4: case MTLDataTypeUInt4: case MTLDataTypeFloat4: case MTLDataTypeLong2: case MTLDataTypeULong2: return 16;
    case MTLDataTypeLong3: case MTLDataTypeULong3: return 24;
    case MTLDataTypeLong4: case MTLDataTypeULong4: return 32;
    default: return 0;
    }
}

static NSArray<NSValue *> *rn_capture_constants(MTLFunctionConstantValues *values) {
    if (!values) return nil;
    SEL si = sel_registerName("newIndexedConstantArray"), sn = sel_registerName("newNamedConstantArray");
    if (![values respondsToSelector:si] || ![values respondsToSelector:sn]) return nil;
    NSMutableArray *out = [NSMutableArray array];
    NSArray *idx = ((id (*)(id, SEL))objc_msgSend)(values, si), *named = ((id (*)(id, SEL))objc_msgSend)(values, sn);
    for (int k = 0; k < 2; k++) for (id v in (k ? named : idx)) {
        if (![v respondsToSelector:@selector(dataType)] || ![v respondsToSelector:@selector(data)]) return nil;
        const MTLDataType t = ((MTLDataType (*)(id, SEL))objc_msgSend)(v, @selector(dataType));
        const unsigned n = rn_data_type_size(t);
        const void *p = ((const void *(*)(id, SEL))objc_msgSend)(v, @selector(data));
        if (!n || !p || n > 32) return nil;
        rn_m2v_constant c;
        memset(&c, 0, sizeof(c));
        c.ty = (uint32_t)t;
        c.nbytes = n;
        memcpy(c.bytes, p, n);
        if (k) {
            NSString *name = ((NSString *(*)(id, SEL))objc_msgSend)(v, @selector(name));
            if (!name.length || strlen(name.UTF8String) >= sizeof(c.name)) return nil;
            strcpy(c.name, name.UTF8String);
        } else {
            c.index = (uint32_t)((NSUInteger (*)(id, SEL))objc_msgSend)(v, @selector(index));
        }
        [out addObject:[NSValue valueWithBytes:&c objCType:@encode(rn_m2v_constant)]];
    }
    return out;
}

static uint32_t pack_constants(NSArray<NSValue *> *src, rn_m2v_constant *dst, uint32_t cap) {
    uint32_t n = 0;
    for (NSValue *value in src) {
        if (n >= cap) break;
        [value getValue:&dst[n]];
        n++;
    }
    return n;
}

static void pack_color(MTLRenderPipelineColorAttachmentDescriptor *src, rn_m2v_color_attachment *dst) {
    dst->pixel_format = (uint32_t)src.pixelFormat;
    dst->blending = src.blendingEnabled ? 1 : 0;
    dst->src_rgb = (uint32_t)src.sourceRGBBlendFactor;
    dst->dst_rgb = (uint32_t)src.destinationRGBBlendFactor;
    dst->rgb_op = (uint32_t)src.rgbBlendOperation;
    dst->src_alpha = (uint32_t)src.sourceAlphaBlendFactor;
    dst->dst_alpha = (uint32_t)src.destinationAlphaBlendFactor;
    dst->alpha_op = (uint32_t)src.alphaBlendOperation;
    dst->write_mask = (uint32_t)src.writeMask;
}

#include "pipeline_helpers.inc"
#include "arguments.inc"
#include "io_metal.inc"
#include "reflection.inc"
#include "table_objects.inc"
#include "indirect.inc"
#include "residency.inc"
#include "metal4_device.inc" // also publishes the three GPU name getters below

#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
#include "simulator_client.h"
extern BOOL rn_sim_metal_host(void);

// Finish the expensive native compile between state creation and first draw.
// Keep the XPC path nonblocking, with one compiler and at most four retained
// states per host. Saturation leaves the usual lazy path intact.
static void rn_sim_prepare_render(RedNaviM2VRenderState *state) {
    if (!rn_sim_metal_host()) return;
    uint64_t bytes = rn_m2v_render_code_bytes(state.handle);
    if (!rn_sim_large_pipeline(bytes)) return;
    static dispatch_queue_t queue;
    static dispatch_semaphore_t slots;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        slots = dispatch_semaphore_create(4);
        queue = dispatch_queue_create("org.rednavi.sim.pipeline",
            dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_UTILITY, 0));
    });
    static _Atomic unsigned startup;
    static _Atomic unsigned skipped;
    if (dispatch_semaphore_wait(slots, DISPATCH_TIME_NOW)) {
        atomic_fetch_add_explicit(&skipped, 1, memory_order_relaxed);
        return;
    }
    // A utility queue alone can stretch a cold make over several seconds
    // during concurrent process launches. Give the initial pair a bounded
    // user-initiated priority without running on the submitting XPC thread.
    bool early = rn_sim_take_startup_ticket(&startup);
    qos_class_t qos = early ? QOS_CLASS_USER_INITIATED : QOS_CLASS_UTILITY;
    uint64_t queued = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
    dispatch_block_t task = dispatch_block_create_with_qos_class(
        DISPATCH_BLOCK_ENFORCE_QOS_CLASS, qos, 0, ^{
        // ARC holds the wrapper, device and sampler leases through finish.
        uint64_t begin = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        uint64_t cpu = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID);
        int rc = rn_m2v_render_finish(state.handle);
        cpu = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) - cpu;
        uint64_t elapsed = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) - begin;
        dispatch_semaphore_signal(slots);
        os_log(rn_log(), "rn-m2v simulator pipeline preparation bytes=%llu us=%llu result=%d "
               "queue_us=%llu cpu_us=%llu startup=%d skipped=%u",
               bytes, elapsed / 1000, rc, (begin - queued) / 1000, cpu / 1000, early,
               atomic_load_explicit(&skipped, memory_order_relaxed));
    });
    dispatch_async(queue, task);
}
#endif

static id rn_m2v_make_render_pipeline(rn_m2v_device *device, MTLRenderPipelineDescriptor *desc,
    MTLAutoreleasedRenderPipelineReflection *reflection, NSError **error) {
    if (reflection) *reflection=nil;
    RedNaviM2VFunction *v = (RedNaviM2VFunction *)desc.vertexFunction;
    RedNaviM2VFunction *f = (RedNaviM2VFunction *)desc.fragmentFunction;
    if (!desc || ![v isKindOfClass:RedNaviM2VFunction.class] ||
        (f && ![f isKindOfClass:RedNaviM2VFunction.class])) {
        if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey:@"invalid render pipeline functions"}];
        return nil;
    }
    rn_m2v_vertex_attr attrs[31];
    rn_m2v_vertex_layout layouts[31];
    rn_m2v_color_attachment colors[8];
    memset(colors, 0, sizeof(colors));
    pack_vertex(desc.vertexDescriptor, attrs, layouts);
    uint32_t color_count = 0;
    for (NSUInteger i = 0; i < 8; i++) {
        MTLRenderPipelineColorAttachmentDescriptor *att = desc.colorAttachments[i];
        if (att.pixelFormat != MTLPixelFormatInvalid) {
            pack_color(att, &colors[i]);
            color_count = (uint32_t)(i + 1);
        }
    }
    uint32_t attr_count = desc.vertexDescriptor ? 31 : 0;
    uint32_t layout_count = desc.vertexDescriptor ? 31 : 0;
    rn_m2v_constant vconst[128], fconst[128];
    uint32_t vcount = pack_constants(v.constants, vconst, 128);
    uint32_t fcount = pack_constants(f.constants, fconst, 128);
    uint32_t samples = (uint32_t)(desc.rasterSampleCount ?: 1);
    uint32_t pipeFlags = (desc.isAlphaToCoverageEnabled ? 1u : 0u) |
                         (desc.isAlphaToOneEnabled ? 2u : 0u) |
                         (desc.isRasterizationEnabled ? 0u : 4u);
    rn_m2v_render *state = NULL;
    pipeFlags |= (desc.supportIndirectCommandBuffers ? 8 : 0) |
                 (desc.supportAddingVertexBinaryFunctions ? 16 : 0) | (desc.supportAddingFragmentBinaryFunctions ? 32 : 0);
    if (desc.maxTessellationFactor > UINT32_MAX || desc.maxVertexAmplificationCount > UINT32_MAX ||
        desc.rasterSampleCount > UINT32_MAX) return rn_pipeline_error(error, @"render descriptor out of range");
    rn_m2v_graphics g = {.max_factor = (uint32_t)desc.maxTessellationFactor, .partition = desc.tessellationPartitionMode,
        .format = desc.tessellationFactorFormat, .step = desc.tessellationFactorStepFunction,
        .winding = desc.tessellationOutputWindingOrder, .control_type = desc.tessellationControlPointIndexType,
        .scale = desc.tessellationFactorScaleEnabled, .amplification = (uint32_t)desc.maxVertexAmplificationCount};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep = [NSMutableArray array];
    if (!rn_pack_links(desc.vertexLinkedFunctions, &g.links[0], keep) ||
        !rn_pack_links(desc.fragmentLinkedFunctions, &g.links[1], keep))
        return rn_pipeline_error(error, @"foreign linked functions or unsupported call-site groups");
    __attribute__((objc_precise_lifetime)) NSArray *lanes=reflection ? rn_sink(&g.reflection) : nil;
    int rc = rn_m2v_render_configured(device, v.library.handle, v.functionName.UTF8String,
                                         f ? f.library.handle : NULL, f ? f.functionName.UTF8String : NULL,
                                         color_count ? colors : NULL, color_count,
                                         (uint32_t)desc.depthAttachmentPixelFormat,
                                         (uint32_t)desc.stencilAttachmentPixelFormat,
                                         samples, pipeFlags, (uint32_t)desc.inputPrimitiveTopology,
                                         attrs, attr_count, layouts, layout_count,
                                         vcount ? vconst : NULL, vcount, fcount ? fconst : NULL, fcount,
                                         &g, &state, g_err, sizeof(g_err));
    if (rc) {
        if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey: @(g_err)}];
        return nil;
    }
    RedNaviM2VRenderState *out = [RedNaviM2VRenderState new];
    out.handle = state;
    out.device = v.library.device;
    if (reflection) *reflection=rn_render_info(lanes,v,f,nil,nil);
    out.linked = @{@(MTLRenderStageVertex):rn_callable(desc.vertexLinkedFunctions),
                   @(MTLRenderStageFragment):rn_callable(desc.fragmentLinkedFunctions)};
    out.label = desc.label;
#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
    rn_sim_prepare_render(out);
#endif
    return out;
}

static void rn_apply_buffer_options(RedNaviM2VBuffer *out, MTLResourceOptions options) {
    out.storageMode = (MTLStorageMode)((options & MTLResourceStorageModeMask) >> MTLResourceStorageModeShift);
    out.cpuCacheMode = (MTLCPUCacheMode)(options & MTLResourceCPUCacheModeMask);
    MTLHazardTrackingMode hazard = (MTLHazardTrackingMode)((options & MTLResourceHazardTrackingModeMask) >> MTLResourceHazardTrackingModeShift);
    out.hazardTrackingMode = (hazard == MTLHazardTrackingModeDefault) ? MTLHazardTrackingModeTracked : hazard;
}

@implementation RedNaviM2VBuffer {
    MTLPurgeableState _purgeableState;
    pid_t _responsibleProcess;
    BOOL _aliasable;
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) {
        _storageMode = MTLStorageModeShared;
        _cpuCacheMode = MTLCPUCacheModeDefaultCache;
        _hazardTrackingMode = MTLHazardTrackingModeTracked;
        _purgeableState = MTLPurgeableStateNonVolatile;
        _traceID = rn_next_trace_id();
    }
    return self;
}
- (rn_m2v_buffer *)rnBufferForCommand:(RedNaviM2VCommandBuffer *)command {
    if (_heap) [command rnHold:self];
    return self.handle;
}
- (void)dealloc {
    if (_handle) {
        rn_m2v_buffer_release(_handle);
        _handle = NULL;
    }
}
- (uint64_t)globalTraceObjectID { return _traceID; }
- (uint64_t)uniqueIdentifier { return _traceID; }
- (uint64_t)allocationID { return _traceID; }
- (uint64_t)gpuAddress { return _handle ? rn_m2v_buffer_gpu_address(_handle) : 0; }
- (id)remoteStorageBuffer { return nil; }
- (NSInteger)sparseBufferTier { return 0; }
- (void)addDebugMarker:(NSString *)marker range:(NSRange)range { (void)marker; (void)range; }
- (void)removeAllDebugMarkers {}
- (id)newTensorWithDescriptor:(id)descriptor offset:(NSUInteger)offset error:(NSError **)error {
    (void)descriptor; (void)offset;
    if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey: @"tensor unsupported"}];
    return nil;
}
- (void *)contents { return rn_m2v_buffer_contents(_handle); }
- (NSUInteger)length { return _length; }
- (NSUInteger)allocatedSize { return _length; }
- (MTLResourceOptions)resourceOptions {
    MTLResourceOptions storage = ((MTLResourceOptions)_storageMode) << MTLResourceStorageModeShift;
    MTLResourceOptions cache = (MTLResourceOptions)_cpuCacheMode;
    MTLResourceOptions hazard = ((MTLResourceOptions)_hazardTrackingMode) << MTLResourceHazardTrackingModeShift;
    return storage | cache | hazard;
}
- (MTLResourceOptions)unfilteredResourceOptions { return [self resourceOptions]; }
- (void)makeAliasable { if (_heap) _aliasable = YES; }
- (BOOL)isAliasable { return _aliasable; }
- (BOOL)doesAliasResource:(id<MTLResource>)resource { (void)resource; return NO; }
- (BOOL)doesAliasAllResources:(const id<MTLResource> [])resources count:(NSUInteger)count { (void)resources; (void)count; return NO; }
- (BOOL)doesAliasAnyResources:(const id<MTLResource> [])resources count:(NSUInteger)count { (void)resources; (void)count; return NO; }
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state {
    @synchronized (self) { return rn_update_purgeable(&_purgeableState, state); }
}
- (BOOL)isPurgeable {
    @synchronized (self) {
        return _purgeableState == MTLPurgeableStateVolatile || _purgeableState == MTLPurgeableStateEmpty;
    }
}
- (kern_return_t)setOwnerWithIdentity:(task_id_token_t)task_id_token {
    (void)task_id_token;
    return KERN_SUCCESS;
}
- (void)setResponsibleProcess:(pid_t)pid { _responsibleProcess = pid; }
- (pid_t)responsibleProcess { return _responsibleProcess; }
- (BOOL)isComplete { return YES; }
- (BOOL)isWriteComplete { return YES; }
- (void)waitUntilComplete { rn_wait_device_idle(_device); }
- (void)didModifyRange:(NSRange)range {
    if (_handle) rn_m2v_buffer_did_modify_range(_handle, range.location, range.length);
}
- (id)rnNewTextureWithDescriptor:(MTLTextureDescriptor *)desc offset:(NSUInteger)offset bytesPerRow:(NSUInteger)bytesPerRow tiled:(uint32_t)tiled {
    rn_m2v_texture_desc raw;
    if (!_handle || !_device || !pack_texture_desc(desc, &raw)) return nil;
    if (![_device respondsToSelector:@selector(rnHandle)]) return nil;
    rn_m2v_device *dev = ((rn_m2v_device *(*)(id, SEL))objc_msgSend)(_device, @selector(rnHandle));
    rn_m2v_texture *tex = NULL;
    if (rn_m2v_buffer_new_texture(dev, _handle, &raw, offset, bytesPerRow, tiled, &tex, g_err, sizeof(g_err)))
        return nil;
    RedNaviM2VTexture *out = [RedNaviM2VTexture new];
    rn_populate_texture(out, _device, tex, desc);
    out.buffer = self;
    out.bufferOffset = offset;
    out.bufferBytesPerRow = bytesPerRow;
    out.iosurface = _iosurface;
    if (!out.protectionOptions) out.protectionOptions = _protectionOptions;
    return out;
}
- (id)newTextureWithDescriptor:(MTLTextureDescriptor *)descriptor offset:(NSUInteger)offset bytesPerRow:(NSUInteger)bytesPerRow {
    return [self rnNewTextureWithDescriptor:descriptor offset:offset bytesPerRow:bytesPerRow tiled:0];
}
- (id)newLinearTextureWithDescriptor:(MTLTextureDescriptor *)descriptor offset:(NSUInteger)offset bytesPerRow:(NSUInteger)bytesPerRow bytesPerImage:(NSUInteger)bytesPerImage {
    (void)bytesPerImage;
    return [self rnNewTextureWithDescriptor:descriptor offset:offset bytesPerRow:bytesPerRow tiled:0];
}
- (id)newTiledTextureWithDescriptor:(MTLTextureDescriptor *)descriptor offset:(NSUInteger)offset bytesPerRow:(NSUInteger)bytesPerRow {
    return [self rnNewTextureWithDescriptor:descriptor offset:offset bytesPerRow:bytesPerRow tiled:1];
}
- (id)newRemoteBufferViewForDevice:(id<MTLDevice>)device { (void)device; return nil; }
@end

@implementation RedNaviM2VLibrary {
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (void)dealloc {
    if (_handle) rn_m2v_library_release(_handle);
    _handle = NULL;
}
- (uint64_t)globalTraceObjectID { return _traceID; }
- (NSData *)bitcodeData { return nil; }
- (NSArray<NSString *> *)externFunctionNames { return @[]; }
- (id<MTLFunction>)newExternFunctionWithName:(NSString *)name { (void)name; return nil; }
- (BOOL)serializeToURL:(NSURL *)url error:(NSError **)error {
    (void)url;
    if (error) *error = [NSError errorWithDomain:MTLLibraryErrorDomain code:MTLLibraryErrorUnsupported
                                      userInfo:@{NSLocalizedDescriptionKey: @"library serialization unsupported"}];
    return NO;
}
- (MTLLibraryType)type {
    return rn_m2v_library_is_dynamic(_handle) ? MTLLibraryTypeDynamic : MTLLibraryTypeExecutable;
}
- (NSString *)installName {
    size_t length = 0;
    const uint8_t *name = rn_m2v_library_install_name(_handle, &length);
    return name ? [[NSString alloc] initWithBytes:name length:length encoding:NSUTF8StringEncoding] : nil;
}
- (MTLFunctionReflection *)reflectionForFunctionWithName:(NSString *)name {
    return rn_reflection((id)[self newFunctionWithName:name]);
}
- (id<MTLFunction>)newFunctionWithName:(NSString *)name {
    return [self newEntry:name values:nil error:NULL];
}
- (id<MTLFunction>)newFunctionWithName:(NSString *)name constantValues:(MTLFunctionConstantValues *)values error:(NSError **)error {
    return [self newEntry:name values:values error:error];
}
- (RedNaviM2VFunction *)newEntry:(NSString *)name values:(MTLFunctionConstantValues *)values error:(NSError **)error {
    if (error) *error = nil;
    int stage = name.length ? rn_m2v_function_type(_handle, name.UTF8String) : -1;
    if (stage < 0) {
        if (error) *error = [NSError errorWithDomain:MTLLibraryErrorDomain code:MTLLibraryErrorFunctionNotFound
                                          userInfo:@{NSLocalizedDescriptionKey: @"function missing"}];
        return nil;
    }
    RedNaviM2VFunction *fn = [RedNaviM2VFunction new];
    fn.library = self;
    fn.functionName = name;
    fn.functionType = (MTLFunctionType)stage;
    fn.specialized = values != nil;
    fn.constants = rn_capture_constants(values);
    if (fn.functionType == MTLFunctionTypeVisible) fn.stitchConstants = values;
    if (values && (!fn.constants || fn.constants.count > 128)) {
        if (error) *error = [NSError errorWithDomain:MTLLibraryErrorDomain code:MTLLibraryErrorUnsupported
                                          userInfo:@{NSLocalizedDescriptionKey:@"unsupported function constants"}];
        return nil;
    }
    return fn;
}
- (id<MTLFunction>)newFunctionWithDescriptor:(MTLFunctionDescriptor *)descriptor error:(NSError **)error {
    RedNaviM2VFunction *fn = [self newEntry:descriptor.name values:descriptor.constantValues error:error];
    // The public name can change; runtime pipeline lookup still uses the original entry.
    fn.specializedName = descriptor.specializedName;
    fn.options = descriptor.options;
    if (fn.functionType == MTLFunctionTypeVisible) fn.stitchDescriptor = descriptor;
    fn.specialized = YES;
    return fn;
}
- (id<MTLFunction>)newIntersectionFunctionWithDescriptor:(MTLIntersectionFunctionDescriptor *)descriptor error:(NSError **)error {
    id<MTLFunction> fn = [self newFunctionWithDescriptor:descriptor error:error];
    if (!fn || fn.functionType == MTLFunctionTypeIntersection) return fn;
    if (error) *error = [NSError errorWithDomain:MTLLibraryErrorDomain code:MTLLibraryErrorFunctionNotFound
                                      userInfo:@{NSLocalizedDescriptionKey:@"expected intersection function"}];
    return nil;
}
- (void)newFunctionWithName:(NSString *)name constantValues:(MTLFunctionConstantValues *)values
          completionHandler:(void (^)(id<MTLFunction>, NSError *))handler {
    if (!handler) return;
    NSString *entry = [name copy];
    MTLFunctionConstantValues *snapshot = [values copy];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ @autoreleasepool {
        NSError *error = nil;
        id<MTLFunction> fn = [self newFunctionWithName:entry constantValues:snapshot error:&error];
        handler(fn, error);
    }});
}
- (void)newFunctionWithDescriptor:(MTLFunctionDescriptor *)descriptor
                completionHandler:(void (^)(id<MTLFunction>, NSError *))handler {
    if (!handler) return;
    MTLFunctionDescriptor *snapshot = [descriptor copy];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ @autoreleasepool {
        NSError *error = nil;
        id<MTLFunction> fn = [self newFunctionWithDescriptor:snapshot error:&error];
        handler(fn, error);
    }});
}
- (void)newIntersectionFunctionWithDescriptor:(MTLIntersectionFunctionDescriptor *)descriptor
                            completionHandler:(void (^)(id<MTLFunction>, NSError *))handler {
    if (!handler) return;
    MTLIntersectionFunctionDescriptor *snapshot = [descriptor copy];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ @autoreleasepool {
        NSError *error = nil;
        id<MTLFunction> fn = [self newIntersectionFunctionWithDescriptor:snapshot error:&error];
        handler(fn, error);
    }});
}
- (NSArray<NSString *> *)functionNames {
    uint32_t n = rn_m2v_library_function_count(_handle);
    NSMutableArray *names = [NSMutableArray arrayWithCapacity:n];
    char buf[256];
    for (uint32_t i = 0; i < n; i++) {
        if (rn_m2v_library_function_name(_handle, i, buf, sizeof(buf)) == 0)
            [names addObject:@(buf)];
    }
    return names;
}
@end

typedef struct { uint8_t key[32]; } RNM2VBitCodeHash;

@implementation RedNaviM2VFunction {
    uint64_t _traceID;
    RNM2VBitCodeHash _bitCodeHash;
    BOOL _hasBitCodeHash;
    RNMeta *_properties;
    NSDictionary *_dictionary;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (uint64_t)globalTraceObjectID { return _traceID; }
- (const RNM2VBitCodeHash *)bitCodeHash {
    @synchronized (self) {
        if (!_hasBitCodeHash) {
            CC_SHA256_CTX ctx;
            CC_SHA256_Init(&ctx);
            uintptr_t libKey = (uintptr_t)_library.handle;
            CC_SHA256_Update(&ctx, &libKey, sizeof(libKey));
            uint32_t ftype = (uint32_t)_functionType;
            CC_SHA256_Update(&ctx, &ftype, sizeof(ftype));
            const char *fname = _functionName.UTF8String ?: "";
            CC_SHA256_Update(&ctx, fname, (CC_LONG)strlen(fname) + 1);
            const char *sname = _specializedName.UTF8String ?: "";
            CC_SHA256_Update(&ctx, sname, (CC_LONG)strlen(sname) + 1);
            for (NSValue *v in _constants) {
                rn_m2v_constant c;
                memset(&c, 0, sizeof(c));
                [v getValue:&c];
                CC_SHA256_Update(&ctx, &c, (CC_LONG)sizeof(c));
            }
            CC_SHA256_Final(_bitCodeHash.key, &ctx);
            _hasBitCodeHash = YES;
        }
        return &_bitCodeHash;
    }
}
- (NSData *)bitcodeData { return [rn_metadata(self,RN_BITCODE) child:RN_CODE].code; }
- (NSArray *)bindings { return rn_reflection(self).bindings; }
- (NSArray *)arguments { return self.bindings; }
- (id)returnType { return nil; }
- (NSArray *)importedLibraries { return @[]; }
- (NSString *)name { return self.specializedName ?: self.functionName; }
- (id<MTLDevice>)device { return self.library.device; }
- (RNMeta *)rnProperties {
    @synchronized(self) {
        if (!_properties) _properties=rn_metadata(self,RN_PROPERTIES) ?: [RNMeta new];
        return _properties;
    }
}
- (MTLPatchType)patchType { return [self.rnProperties child:RN_PATCH].value.type; }
- (NSInteger)patchControlPointCount {
    RNMeta *p=[self.rnProperties child:RN_PATCH];
    return (!p || p.value.count==UINT32_MAX) ? -1 : (NSInteger)p.value.count;
}
- (NSArray *)vertexAttributes { return rn_attrs(self.rnProperties,RN_VERTEX_ATTR); }
- (NSArray *)stageInputAttributes { return rn_attrs(self.rnProperties,RN_STAGE_ATTR); }
- (NSDictionary *)functionConstantsDictionary {
    @synchronized(self) {
        if (!_dictionary) {
            NSMutableDictionary *map=[NSMutableDictionary dictionary];
            for (RNMeta *m in rn_metadata(self,RN_CONSTANTS).items) {
                RNFunctionConstant *c=[RNFunctionConstant new];
                c.node=m;map[m.name]=c;
            }
            _dictionary=[map copy];
        }
        return _dictionary;
    }
}

- (id<MTLArgumentEncoder>)newArgumentEncoderWithBufferIndex:(NSUInteger)index {
    rn_m2v_fn fn={0};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep=[NSMutableArray array];
    return rn_pack_fn(self,&fn,keep) ? rn_arguments(self.device,rn_m2v_layout_function(&fn,index)) : nil;
}
- (id<MTLArgumentEncoder>)newArgumentEncoderWithBufferIndex:(NSUInteger)index reflection:(MTLAutoreleasedArgument *)reflection {
    id<MTLArgumentEncoder> encoder=[self newArgumentEncoderWithBufferIndex:index];
    if (reflection) {
        *reflection=nil;
        if (encoder) for (RNBinding *b in rn_reflection(self).bindings)
            if (b.type==MTLBindingTypeBuffer && b.index==index) { *reflection=(id)b;break; }
    }
    return encoder;
}
@end

@implementation RedNaviM2VComputeState {
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (void)dealloc { if (_handle) rn_m2v_compute_release(_handle); }
- (uint64_t)globalTraceObjectID { return _traceID; }
- (uint64_t)uniqueIdentifier { return _traceID; }
- (uint64_t)gpuAddress { return 0; }
- (MTLResourceID)gpuResourceID { MTLResourceID zero = {0}; return zero; }
- (NSUInteger)maxTotalThreadsPerThreadgroup { return rn_m2v_compute_max_threads(_handle); }
- (NSUInteger)threadExecutionWidth { return rn_m2v_compute_width(_handle); }
- (NSUInteger)staticThreadgroupMemoryLength { return self.rnFacts.shared_bytes; }
- (rn_m2v_facts)rnFacts { return rn_m2v_pipeline_facts(_handle, NULL); }
- (NSUInteger)allocatedSize { return self.rnFacts.bytes; }
- (BOOL)supportIndirectCommandBuffers { return self.rnFacts.indirect; }
- (NSUInteger)imageblockMemoryLengthForDimensions:(MTLSize)imageblockDimensions { uint32_t dims[3];
    return rn_dims(imageblockDimensions, dims) ? rn_m2v_image_memory(_handle, NULL, dims[0], dims[1], dims[2]) : 0; }
- (MTLSize)requiredThreadsPerThreadgroup { rn_m2v_facts f = self.rnFacts; return rn_size(f.threads); }
- (NSInteger)shaderValidation { return 0; }
- (id)reflection { return nil; }
- (id)functionHandleWithFunction:(id<MTLFunction>)fn { return rn_function(self,0,fn); }
- (id)functionHandleWithName:(NSString *)name {
    for (id<MTLFunction> f in _linked[@0]) if ([f.name isEqualToString:name]) return rn_function(self,0,f);
    return nil;
}
- (id)functionHandleWithBinaryFunction:(id<MTL4BinaryFunction>)fn { return rn_function(self,0,fn); }
- (id)newVisibleFunctionTableWithDescriptor:(MTLVisibleFunctionTableDescriptor *)d { return rn_table(self,0,d); }
- (id)newIntersectionFunctionTableWithDescriptor:(id)descriptor { return nil; }
- (id)newComputePipelineStateWithAdditionalBinaryFunctions:(NSArray<id<MTLFunction>> *)functions error:(NSError **)error {
    rn_m2v_links links={0};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep=[NSMutableArray array];
    if (!rn_pack_lists(nil,nil,functions,&links,keep)) return rn_pipeline_error(error,@"invalid compute functions");
    rn_m2v_compute *state=NULL;
    if (rn_m2v_add_compute([(RedNaviM2VDevice *)self.device rnHandle],_handle,&links,&state,g_err,sizeof(g_err)))
        return rn_pipeline_error(error,@(g_err));
    RedNaviM2VComputeState *obj=[RedNaviM2VComputeState new];
    obj.handle=state; obj.device=self.device; obj.label=self.label;
    obj.linked=@{@0:[(_linked[@0] ?: @[]) arrayByAddingObjectsFromArray:functions ?: @[]]};
    return obj;
}
- (id)newComputePipelineStateWithBinaryFunctions:(NSArray *)functions error:(NSError **)error {
    return rn_pipeline_error(error,@"Metal 4 binary linking is unavailable");
}
@end

@implementation RedNaviM2VRenderState {
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (void)dealloc { if (_handle) rn_m2v_render_release(_handle); }
- (uint64_t)globalTraceObjectID { return _traceID; }
- (uint64_t)uniqueIdentifier { return _traceID; }
- (uint64_t)gpuAddress { return 0; }
- (MTLResourceID)gpuResourceID { MTLResourceID zero = {0}; return zero; }
- (rn_m2v_facts)rnFacts { return rn_m2v_pipeline_facts(NULL, _handle); }
- (NSUInteger)allocatedSize { return self.rnFacts.bytes; }
- (BOOL)supportIndirectCommandBuffers { return self.rnFacts.indirect; }
- (NSUInteger)maxTotalThreadsPerThreadgroup { return 1024; }
- (NSUInteger)imageblockMemoryLengthForDimensions:(MTLSize)imageblockDimensions { uint32_t dims[3];
    return rn_dims(imageblockDimensions, dims) ? rn_m2v_image_memory(NULL, _handle, dims[0], dims[1], dims[2]) : 0; }
- (MTLSize)requiredThreadsPerThreadgroup { return MTLSizeMake(0, 0, 0); }
- (NSInteger)shaderValidation { return 0; }
- (id)reflection { return nil; }
#include "render_functions.inc"
- (NSUInteger)imageblockSampleLength { return self.rnFacts.image_sample; }
- (NSUInteger)maxTotalThreadgroupsPerMeshGrid { return self.rnFacts.max_groups; }
- (NSUInteger)maxTotalThreadsPerObjectThreadgroup { return self.rnFacts.max_object; }
- (NSUInteger)maxTotalThreadsPerMeshThreadgroup { return self.rnFacts.max_mesh; }
- (NSUInteger)objectThreadExecutionWidth { return self.rnFacts.object_width; }
- (NSUInteger)meshThreadExecutionWidth { return self.rnFacts.mesh_width; }
- (MTLSize)requiredThreadsPerMeshThreadgroup { rn_m2v_facts f = self.rnFacts; return rn_size(f.mesh_threads); }
- (MTLSize)requiredThreadsPerObjectThreadgroup { rn_m2v_facts f = self.rnFacts; return rn_size(f.object_threads); }
// Tile pipelines are refused at creation. Drawing pipelines have no tile threadgroup.
- (MTLSize)requiredThreadsPerTileThreadgroup { return MTLSizeMake(0,0,0); }
- (BOOL)threadgroupSizeMatchesTileSize { return NO; }
@end

@implementation RedNaviM2VDepthStencilState {
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (void)dealloc { if (_handle) rn_m2v_depth_stencil_release(_handle); }
- (uint64_t)globalTraceObjectID { return _traceID; }
- (uint64_t)uniqueIdentifier { return _traceID; }
- (MTLResourceID)gpuResourceID { MTLResourceID zero = {0}; return zero; }
@end

@implementation RedNaviM2VTexture {
    MTLPurgeableState _purgeableState;
    pid_t _responsibleProcess;
    BOOL _aliasable;
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) {
        _textureType = MTLTextureType2D;
        _depth = 1;
        _mipmapLevelCount = 1;
        _arrayLength = 1;
        _sampleCount = 1;
        _storageMode = MTLStorageModeShared;
        _purgeableState = MTLPurgeableStateNonVolatile;
        _allowGPUOptimizedContents = YES;
        _swizzle = MTLTextureSwizzleChannelsDefault;
        _traceID = rn_next_trace_id();
    }
    return self;
}
- (rn_m2v_texture *)rnTextureForCommand:(RedNaviM2VCommandBuffer *)command {
#ifdef RN_M2V_DCN_TARGETS
    if (_iosurface) [command rnCheckTargetReader:self];
#endif
    if (_heap || _parentTexture || _buffer) [command rnHold:self];
    return self.handle;
}
- (void)dealloc {
    if (_handle) {
        rn_m2v_texture_release(_handle);
        _handle = NULL;
    }
    // The imported block owns the retained surface until runtime retirement.
}
- (uint64_t)globalTraceObjectID { return _traceID; }
- (uint64_t)uniqueIdentifier { return _traceID; }
- (uint64_t)allocationID { return _traceID; }
- (uint64_t)gpuAddress { return 0; }
- (MTLResourceID)gpuResourceID {
    MTLResourceID rid = {0};
    rid._impl = _handle ? rn_m2v_texture_gpu_resource_id(_handle) : 0;
    return rid;
}
- (BOOL)isCompressed { return NO; }
- (BOOL)isSparse { return NO; }
- (NSInteger)sparseTextureTier { return 0; }
- (NSUInteger)firstMipmapInTail { return 0; }
- (NSUInteger)tailSizeInBytes { return 0; }
- (id)remoteStorageTexture { return nil; }
- (id)newSharedTextureHandle { return nil; }
- (MTLCPUCacheMode)cpuCacheMode { return MTLCPUCacheModeDefaultCache; }
- (MTLHazardTrackingMode)hazardTrackingMode { return MTLHazardTrackingModeTracked; }
- (MTLResourceOptions)resourceOptions {
    MTLResourceOptions storage = ((MTLResourceOptions)_storageMode) << MTLResourceStorageModeShift;
    return storage | MTLResourceHazardTrackingModeTracked;
}
- (MTLResourceOptions)unfilteredResourceOptions { return [self resourceOptions]; }
- (NSUInteger)allocatedSize {
    NSUInteger row = (NSUInteger)rn_row_bytes(_pixelFormat, _width ?: 1);
    NSUInteger rows = (NSUInteger)rn_block_rows(_pixelFormat, _height ?: 1);
    NSUInteger faces = (_textureType == MTLTextureTypeCube || _textureType == MTLTextureTypeCubeArray) ? 6 : 1;
    return row * rows * (_depth ?: 1) * (_arrayLength ?: 1) * faces * (_sampleCount ?: 1);
}
- (void)makeAliasable { if (_heap) _aliasable = YES; }
- (BOOL)isAliasable { return _aliasable; }
- (BOOL)doesAliasResource:(id<MTLResource>)resource { (void)resource; return NO; }
- (BOOL)doesAliasAllResources:(const id<MTLResource> [])resources count:(NSUInteger)count { (void)resources; (void)count; return NO; }
- (BOOL)doesAliasAnyResources:(const id<MTLResource> [])resources count:(NSUInteger)count { (void)resources; (void)count; return NO; }
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state {
    @synchronized (self) { return rn_update_purgeable(&_purgeableState, state); }
}
- (BOOL)isPurgeable {
    @synchronized (self) {
        return _purgeableState == MTLPurgeableStateVolatile || _purgeableState == MTLPurgeableStateEmpty;
    }
}
- (kern_return_t)setOwnerWithIdentity:(task_id_token_t)task_id_token {
    (void)task_id_token;
    return KERN_SUCCESS;
}
- (void)setResponsibleProcess:(pid_t)pid { _responsibleProcess = pid; }
- (pid_t)responsibleProcess { return _responsibleProcess; }
- (BOOL)isComplete { return YES; }
- (BOOL)isWriteComplete { return YES; }
- (void)waitUntilComplete { rn_wait_device_idle(_device); }
- (void)didModifyData {
    if ([_buffer isKindOfClass:RedNaviM2VBuffer.class]) {
        RedNaviM2VBuffer *buf = (RedNaviM2VBuffer *)_buffer;
        if (buf.handle) rn_m2v_buffer_did_modify_range(buf.handle, _bufferOffset, [self allocatedSize]);
    }
}
- (id)rootResource {
    if ([_parentTexture isKindOfClass:RedNaviM2VTexture.class]) {
        return [(RedNaviM2VTexture *)_parentTexture rootResource] ?: _parentTexture;
    }
    return _buffer;
}
- (BOOL)isShareable { return _iosurface != NULL; }
- (BOOL)isDrawable { return NO; }
- (MTLTextureCompressionType)compressionType { return MTLTextureCompressionTypeLossless; }
- (NSUInteger)rotation { return 0; }
- (id)newRemoteTextureViewForDevice:(id<MTLDevice>)device { (void)device; return nil; }
- (id)rnWrapViewHandle:(rn_m2v_texture *)view
           pixelFormat:(MTLPixelFormat)pixelFormat
           textureType:(MTLTextureType)textureType
                levels:(NSRange)levelRange
                slices:(NSRange)sliceRange
               swizzle:(MTLTextureSwizzleChannels)swizzle {
    RedNaviM2VTexture *out = [RedNaviM2VTexture new];
    out.device = _device;
    out.handle = view;
    out.textureType = textureType;
    NSUInteger shift = levelRange.location < 32 ? levelRange.location : 31;
    out.width = (_width >> shift) ?: 1;
    out.height = (_height >> shift) ?: 1;
    out.depth = (_depth >> shift) ?: 1;
    out.mipmapLevelCount = levelRange.length;
    NSUInteger faces = (textureType == MTLTextureTypeCube || textureType == MTLTextureTypeCubeArray) ? 6 : 1;
    out.arrayLength = (sliceRange.length / faces) ?: 1;
    out.sampleCount = _sampleCount;
    out.pixelFormat = pixelFormat;
    out.usage = _usage;
    out.storageMode = _storageMode;
    out.protectionOptions = _protectionOptions;
    out.iosurface = _iosurface;
    out.iosurfacePlane = _iosurfacePlane;
    out.parentTexture = self;
    out.parentRelativeLevel = levelRange.location;
    out.parentRelativeSlice = sliceRange.location;
    out.buffer = _buffer;
    out.bufferOffset = _bufferOffset;
    out.bufferBytesPerRow = _bufferBytesPerRow;
    out.heap = _heap;
    out.heapOffset = _heapOffset;
    out.framebufferOnly = _framebufferOnly;
    out.allowGPUOptimizedContents = _allowGPUOptimizedContents;
    out.swizzle = swizzle;
    return out;
}
- (id)newTextureViewWithPixelFormat:(MTLPixelFormat)pixelFormat {
    NSUInteger faces = (_textureType == MTLTextureTypeCube || _textureType == MTLTextureTypeCubeArray) ? 6 : 1;
    return [self newTextureViewWithPixelFormat:pixelFormat
                                   textureType:_textureType
                                        levels:NSMakeRange(0, _mipmapLevelCount ?: 1)
                                        slices:NSMakeRange(0, (_arrayLength ?: 1) * faces)];
}
- (id)newTextureViewWithPixelFormat:(MTLPixelFormat)pixelFormat
                        textureType:(MTLTextureType)textureType
                             levels:(NSRange)levelRange
                             slices:(NSRange)sliceRange {
    if (!_handle || !_device || ![_device respondsToSelector:@selector(rnHandle)]) return nil;
    if (!levelRange.length || !sliceRange.length) return nil;
    if ((NSUInteger)textureType > UINT32_MAX || levelRange.location > UINT32_MAX || levelRange.length > UINT32_MAX ||
        sliceRange.location > UINT32_MAX || sliceRange.length > UINT32_MAX) return nil;
    rn_m2v_device *dev = ((rn_m2v_device *(*)(id, SEL))objc_msgSend)(_device, @selector(rnHandle));
    rn_m2v_texture *view = NULL;
    if (rn_m2v_texture_new_view(dev, _handle, (uint32_t)pixelFormat, (uint32_t)textureType,
                                (uint32_t)levelRange.location, (uint32_t)levelRange.length,
                                (uint32_t)sliceRange.location, (uint32_t)sliceRange.length,
                                &view, g_err, sizeof(g_err))) {
        os_log_error(rn_log(), "rn-m2v newTextureView failed (fmt=%lu type=%lu): %{public}s",
                     (unsigned long)pixelFormat, (unsigned long)textureType, g_err);
        return nil;
    }
    return [self rnWrapViewHandle:view pixelFormat:pixelFormat textureType:textureType levels:levelRange slices:sliceRange swizzle:_swizzle];
}
- (id)newTextureViewWithPixelFormat:(MTLPixelFormat)pixelFormat
                        textureType:(MTLTextureType)textureType
                             levels:(NSRange)levelRange
                             slices:(NSRange)sliceRange
                            swizzle:(MTLTextureSwizzleChannels)swizzle {
    if (!_handle || !_device || ![_device respondsToSelector:@selector(rnHandle)]) return nil;
    if (!levelRange.length || !sliceRange.length) return nil;
    if ((NSUInteger)textureType > UINT32_MAX || levelRange.location > UINT32_MAX || levelRange.length > UINT32_MAX ||
        sliceRange.location > UINT32_MAX || sliceRange.length > UINT32_MAX) return nil;
    rn_m2v_device *dev = ((rn_m2v_device *(*)(id, SEL))objc_msgSend)(_device, @selector(rnHandle));
    rn_m2v_texture *view = NULL;
    if (rn_m2v_texture_new_view_swizzle(dev, _handle, (uint32_t)pixelFormat, (uint32_t)textureType,
                                        (uint32_t)levelRange.location, (uint32_t)levelRange.length,
                                        (uint32_t)sliceRange.location, (uint32_t)sliceRange.length,
                                        (uint8_t)swizzle.red, (uint8_t)swizzle.green,
                                        (uint8_t)swizzle.blue, (uint8_t)swizzle.alpha,
                                        &view, g_err, sizeof(g_err))) {
        os_log_error(rn_log(), "rn-m2v newTextureView swizzle failed (fmt=%lu type=%lu swz=%u,%u,%u,%u): %{public}s",
                     (unsigned long)pixelFormat, (unsigned long)textureType,
                     (unsigned)swizzle.red, (unsigned)swizzle.green, (unsigned)swizzle.blue, (unsigned)swizzle.alpha, g_err);
        return nil;
    }
    return [self rnWrapViewHandle:view pixelFormat:pixelFormat textureType:textureType levels:levelRange slices:sliceRange swizzle:swizzle];
}
- (id)newTextureViewWithDescriptor:(id)descriptor {
    if (!descriptor) return nil;
    if (@available(macOS 26.0, *)) {
        MTLTextureViewDescriptor *desc = (MTLTextureViewDescriptor *)descriptor;
        return [self newTextureViewWithPixelFormat:desc.pixelFormat
                                       textureType:desc.textureType
                                            levels:desc.levelRange
                                            slices:desc.sliceRange
                                           swizzle:desc.swizzle];
    }
    return nil;
}
- (void)getBytes:(void *)pixelBytes
     bytesPerRow:(NSUInteger)bytesPerRow
   bytesPerImage:(NSUInteger)bytesPerImage
      fromRegion:(MTLRegion)region
     mipmapLevel:(NSUInteger)level
           slice:(NSUInteger)slice {
    if (level > UINT32_MAX || slice > UINT32_MAX ||
        region.origin.x > UINT32_MAX || region.origin.y > UINT32_MAX || region.origin.z > UINT32_MAX ||
        region.size.width > UINT32_MAX || region.size.height > UINT32_MAX || region.size.depth > UINT32_MAX) {
        os_log_error(rn_log(), "rn-m2v unsupported readback region"); return;
    }
    if (rn_m2v_texture_get_bytes_ex(_handle, pixelBytes, bytesPerRow, bytesPerImage,
                                    (uint32_t)region.origin.x, (uint32_t)region.origin.y, (uint32_t)region.origin.z,
                                    (uint32_t)region.size.width, (uint32_t)region.size.height, (uint32_t)region.size.depth,
                                    (uint32_t)level, (uint32_t)slice, g_err, sizeof(g_err)))
        os_log_error(rn_log(), "rn-m2v readback: %{public}s", g_err);
}
- (void)getBytes:(void *)bytes bytesPerRow:(NSUInteger)bpr fromRegion:(MTLRegion)region mipmapLevel:(NSUInteger)level {
    [self getBytes:bytes bytesPerRow:bpr bytesPerImage:0 fromRegion:region mipmapLevel:level slice:0];
}
- (void)replaceRegion:(MTLRegion)region
          mipmapLevel:(NSUInteger)level
                slice:(NSUInteger)slice
            withBytes:(const void *)pixelBytes
          bytesPerRow:(NSUInteger)bytesPerRow
        bytesPerImage:(NSUInteger)bytesPerImage {
    if (level > UINT32_MAX || slice > UINT32_MAX ||
        region.origin.x > UINT32_MAX || region.origin.y > UINT32_MAX || region.origin.z > UINT32_MAX ||
        region.size.width > UINT32_MAX || region.size.height > UINT32_MAX || region.size.depth > UINT32_MAX) {
        os_log_error(rn_log(), "rn-m2v unsupported upload region"); return;
    }
    if (rn_m2v_texture_replace_ex(_handle, pixelBytes, bytesPerRow, bytesPerImage,
                                  (uint32_t)region.origin.x, (uint32_t)region.origin.y, (uint32_t)region.origin.z,
                                  (uint32_t)region.size.width, (uint32_t)region.size.height, (uint32_t)region.size.depth,
                                  (uint32_t)level, (uint32_t)slice, g_err, sizeof(g_err)))
        os_log_error(rn_log(), "rn-m2v upload: %{public}s", g_err);
    else if (_iosurface) {
        RNM2VFrame *write = [RNM2VFrame new];
        [write writeSurface:_iosurface store:YES];
        NSError *err = [write publishAfterCompletion];
        if (err) os_log_error(rn_log(), "rn-m2v upload publish: %{public}@", err);
    }
}
- (void)replaceRegion:(MTLRegion)region mipmapLevel:(NSUInteger)level withBytes:(const void *)bytes bytesPerRow:(NSUInteger)bytesPerRow {
    [self replaceRegion:region mipmapLevel:level slice:0 withBytes:bytes bytesPerRow:bytesPerRow bytesPerImage:0];
}
@end

@implementation RedNaviM2VSampler {
    uint64_t _traceID;
}
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (void)dealloc { if (_handle) rn_m2v_sampler_release(_handle); }
- (uint64_t)globalTraceObjectID { return _traceID; }
- (uint64_t)uniqueIdentifier { return _traceID; }
- (uint64_t)gpuAddress { return 0; }
- (MTLResourceID)gpuResourceID {
    MTLResourceID rid = {0};
    rid._impl = _handle ? rn_m2v_sampler_gpu_resource_id(_handle) : 0;
    return rid;
}
- (MTLPixelFormat)pixelFormat { return MTLPixelFormatInvalid; }
@end

// Never submit a partially encoded frame after the first runtime refusal.
#define RN_ENCODE(call) do { if (![_commands rnCanEncode]) return; if ((call)) [_commands recordFailure:@(g_err)]; } while (0)

@implementation RNM2VEncoder
- (instancetype)init {
    if ((self = [super init])) _traceID = rn_next_trace_id();
    return self;
}
- (id)device { return _commands.queue.device; }
- (id)commandBuffer { return _commands; }
- (uint64_t)globalTraceObjectID { return _traceID; }
- (void)pushDebugGroup:(NSString *)name { (void)name; }
- (void)popDebugGroup {}
- (void)insertDebugSignpost:(NSString *)label { (void)label; }
- (void)useResidencySet:(id)residencySet { [_commands useResidencySet:residencySet]; }
- (void)useResidencySets:(const id [])residencySets count:(NSUInteger)count { [_commands useResidencySets:residencySets count:count]; }
- (void)updateFence:(id<MTLFence>)fence { (void)fence; }
- (void)waitForFence:(id<MTLFence>)fence { (void)fence; }
- (void)barrierAfterQueueStages:(NSUInteger)afterStages beforeStages:(NSUInteger)beforeStages { (void)afterStages; (void)beforeStages; }
@end

@implementation RedNaviM2VComputeEncoder
- (void)setComputePipelineState:(id)state {
    RN_ENCODE(rn_m2v_compute_set_pipeline(_commands.handle, ((RedNaviM2VComputeState *)state).handle, g_err, sizeof(g_err)));
}
- (void)setBuffer:(id)buffer offset:(NSUInteger)offset atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_buffer_ex(_commands.handle, buffer ? rn_hold_buffer(_commands,(id)buffer) : NULL, (uint32_t)index, offset, g_err, sizeof(g_err)));
}
- (void)setBuffer:(id)buffer offset:(NSUInteger)offset attributeStride:(NSUInteger)stride atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_buffer_stride(_commands.handle, buffer ? rn_hold_buffer(_commands,(id)buffer) : NULL, offset, stride, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setBufferOffset:(NSUInteger)offset atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_buffer_offset(_commands.handle, offset, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setBufferOffset:(NSUInteger)offset attributeStride:(NSUInteger)stride atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_buffer_offset_stride(_commands.handle, offset, stride, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setBuffers:(const id<MTLBuffer> [])buffers offsets:(const NSUInteger [])offsets withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setBuffer:buffers[i] offset:offsets[i] atIndex:range.location + i];
}
- (void)setBuffers:(const id<MTLBuffer> [])buffers offsets:(const NSUInteger [])offsets attributeStrides:(const NSUInteger [])strides withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setBuffer:buffers[i] offset:offsets[i] attributeStride:strides[i] atIndex:range.location + i];
}
- (void)setBytes:(const void *)bytes length:(NSUInteger)length atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_bytes(_commands.handle, bytes, length, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setBytes:(const void *)bytes length:(NSUInteger)length attributeStride:(NSUInteger)stride atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_bytes_stride(_commands.handle, bytes, length, stride, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setTexture:(RedNaviM2VTexture *)texture atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_texture(_commands.handle, rn_hold_texture(_commands,texture), (uint32_t)index, g_err, sizeof(g_err)));
    if (!_commands.error && texture.iosurface &&
        (texture.usage == MTLTextureUsageUnknown || (texture.usage & (MTLTextureUsageShaderWrite | 0x10000)))) {
        [_commands.frame writeSurface:texture.iosurface store:YES];
    }
}
- (void)setTextures:(const id<MTLTexture> [])textures withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setTexture:(RedNaviM2VTexture *)textures[i] atIndex:range.location + i];
}
- (void)setSamplerState:(RedNaviM2VSampler *)sampler atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_sampler(_commands.handle, sampler ? sampler.handle : NULL, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setSamplerState:(id<MTLSamplerState>)sampler lodMinClamp:(float)low lodMaxClamp:(float)high
                    lodBias:(float)bias atIndex:(NSUInteger)index {
    if (bias != 0 || index > UINT32_MAX) {
        [_commands recordFailure:@"unsupported sampler bias or index"]; return;
    }
    [self setSamplerState:sampler lodMinClamp:low lodMaxClamp:high atIndex:index];
}
- (void)setSamplerState:(id<MTLSamplerState>)sampler lodMinClamp:(float)lodMinClamp lodMaxClamp:(float)lodMaxClamp atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_compute_set_sampler_lod(_commands.handle, sampler ? ((RedNaviM2VSampler *)sampler).handle : NULL, lodMinClamp, lodMaxClamp, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setSamplerStates:(const id<MTLSamplerState> [])samplers withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setSamplerState:(RedNaviM2VSampler *)samplers[i] atIndex:range.location + i];
}
- (void)setSamplerStates:(const id<MTLSamplerState> [])samplers lodMinClamps:(const float [])lodMinClamps lodMaxClamps:(const float [])lodMaxClamps withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setSamplerState:samplers[i] lodMinClamp:lodMinClamps[i] lodMaxClamp:lodMaxClamps[i] atIndex:range.location + i];
}
- (void)setStageInRegion:(MTLRegion)region {
    if ((region.origin.x | region.origin.y | region.origin.z | region.size.width | region.size.height | region.size.depth) > UINT32_MAX) {
        [_commands recordFailure:@"stage-in region exceeds ABI width"]; return;
    }
    RN_ENCODE(rn_m2v_compute_set_stage_in_region(_commands.handle,
                                                 (uint32_t)region.origin.x, (uint32_t)region.origin.y, (uint32_t)region.origin.z,
                                                 (uint32_t)region.size.width, (uint32_t)region.size.height, (uint32_t)region.size.depth,
                                                 g_err, sizeof(g_err)));
}
- (void)setStageInRegionWithIndirectBuffer:(id<MTLBuffer>)indirectBuffer indirectBufferOffset:(NSUInteger)indirectBufferOffset {
    RN_ENCODE(rn_m2v_compute_set_stage_in_region_indirect(_commands.handle,
                                                          indirectBuffer ? rn_hold_buffer(_commands,(id)indirectBuffer) : NULL,
                                                          indirectBufferOffset, g_err, sizeof(g_err)));
}
- (void)setThreadgroupMemoryLength:(NSUInteger)length atIndex:(NSUInteger)index {
    if (length > UINT32_MAX) { [_commands recordFailure:@"threadgroup memory exceeds ABI width"]; return; }
    RN_ENCODE(rn_m2v_compute_set_threadgroup_memory(_commands.handle, (uint32_t)length, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setImageblockWidth:(NSUInteger)width height:(NSUInteger)height {
    if ((width | height) > UINT32_MAX) { [_commands recordFailure:@"imageblock size exceeds ABI width"]; return; }
    RN_ENCODE(rn_m2v_compute_set_imageblock_size(_commands.handle, (uint32_t)width, (uint32_t)height, g_err, sizeof(g_err)));
}
- (void)memoryBarrierWithScope:(MTLBarrierScope)scope {
    (void)scope;
    RN_ENCODE(rn_m2v_compute_memory_barrier(_commands.handle, g_err, sizeof(g_err)));
}
- (void)memoryBarrierWithResources:(const id<MTLResource> [])resources count:(NSUInteger)count {
    (void)resources; (void)count;
    RN_ENCODE(rn_m2v_compute_memory_barrier(_commands.handle, g_err, sizeof(g_err)));
}
- (void)barrierAfterQueueStages:(NSUInteger)afterStages beforeStages:(NSUInteger)beforeStages {
    (void)afterStages; (void)beforeStages;
    RN_ENCODE(rn_m2v_compute_memory_barrier(_commands.handle, g_err, sizeof(g_err)));
}
- (void)updateFence:(id<MTLFence>)fence {
    if (!fence) return;
    if (![fence isKindOfClass:RNM2VFence.class]) { [_commands recordFailure:@"foreign fence"]; return; }
    RN_ENCODE(rn_m2v_compute_update_fence(_commands.handle, ((RNM2VFence *)fence).handle, g_err, sizeof(g_err)));
}
- (void)waitForFence:(id<MTLFence>)fence {
    if (!fence) return;
    if (![fence isKindOfClass:RNM2VFence.class]) { [_commands recordFailure:@"foreign fence"]; return; }
    RN_ENCODE(rn_m2v_compute_wait_fence(_commands.handle, ((RNM2VFence *)fence).handle, g_err, sizeof(g_err)));
}
- (void)setVisibleFunctionTable:(id)table atBufferIndex:(NSUInteger)bufferIndex {
    RN_ENCODE(rn_bind_table(_commands,table,0,bufferIndex));
}
- (void)setVisibleFunctionTables:(const id [])tables withBufferRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++) [self setVisibleFunctionTable:tables[i] atBufferIndex:range.location + i];
}
- (void)setIntersectionFunctionTable:(id)table atBufferIndex:(NSUInteger)bufferIndex {
    (void)bufferIndex;
    if (table) [_commands recordFailure:@"intersection function table unsupported"];
}
- (void)setIntersectionFunctionTables:(const id [])tables withBufferRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++) [self setIntersectionFunctionTable:tables[i] atBufferIndex:range.location + i];
}
- (void)setAccelerationStructure:(id)structure atBufferIndex:(NSUInteger)bufferIndex {
    (void)bufferIndex;
    if (structure) [_commands recordFailure:@"acceleration structure unsupported"];
}
#include "use_resources.inc"
- (void)dispatchThreadgroups:(MTLSize)groups threadsPerThreadgroup:(MTLSize)threads {
    if ((groups.width | groups.height | groups.depth | threads.width | threads.height | threads.depth) > UINT32_MAX) {
        [_commands recordFailure:@"dispatch exceeds ABI width"]; return;
    }
    RN_ENCODE(rn_m2v_compute_dispatch_ex(_commands.handle, (uint32_t)groups.width, (uint32_t)groups.height, (uint32_t)groups.depth,
                               (uint32_t)threads.width, (uint32_t)threads.height, (uint32_t)threads.depth, g_err, sizeof(g_err)));
}
- (void)dispatchThreadgroupsWithIndirectBuffer:(id<MTLBuffer>)indirectBuffer indirectBufferOffset:(NSUInteger)indirectBufferOffset threadsPerThreadgroup:(MTLSize)threads {
    if ((threads.width | threads.height | threads.depth) > UINT32_MAX) {
        [_commands recordFailure:@"indirect dispatch exceeds ABI width"]; return;
    }
    RN_ENCODE(rn_m2v_compute_dispatch_indirect(_commands.handle,
                                               indirectBuffer ? rn_hold_buffer(_commands,(id)indirectBuffer) : NULL,
                                               indirectBufferOffset,
                                               (uint32_t)threads.width, (uint32_t)threads.height, (uint32_t)threads.depth,
                                               g_err, sizeof(g_err)));
}
- (void)dispatchThreads:(MTLSize)groups threadsPerThreadgroup:(MTLSize)threads {
    if ((groups.width | groups.height | groups.depth | threads.width | threads.height | threads.depth) > UINT32_MAX) {
        [_commands recordFailure:@"dispatch exceeds ABI width"]; return;
    }
    RN_ENCODE(rn_m2v_compute_dispatch_threads(_commands.handle, (uint32_t)groups.width, (uint32_t)groups.height, (uint32_t)groups.depth,
                               (uint32_t)threads.width, (uint32_t)threads.height, (uint32_t)threads.depth, g_err, sizeof(g_err)));
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)src withRange:(NSRange)r {
    rn_indirect(_commands,RN_ICB_EXECUTE,src,r,nil,nil,0);
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)src indirectBuffer:(id<MTLBuffer>)range indirectBufferOffset:(NSUInteger)off {
    rn_indirect(_commands,RN_ICB_EXECUTE_RANGE,src,NSMakeRange(0,0),nil,range,off);
}
- (void)sampleCountersInBuffer:(id<MTLCounterSampleBuffer>)sampleBuffer atSampleIndex:(NSUInteger)sampleIndex withBarrier:(BOOL)barrier {
    [_commands recordFailure:@"counter sampling unavailable"];
}
- (void)encodeStartWhile:(id<MTLBuffer>)buffer offset:(NSUInteger)offset comparison:(NSUInteger)comparison referenceValue:(uint32_t)referenceValue {
    (void)buffer; (void)offset; (void)comparison; (void)referenceValue;
    [_commands recordFailure:@"predicated compute while unsupported"];
}
- (BOOL)encodeEndWhile { return NO; }
- (void)endEncoding {
    [_commands rnEnd:self];
    if (_commands && !_commands.committed) rn_m2v_compute_end(_commands.handle);
    _commands = nil;
}
@end

_Static_assert(sizeof(MTLViewport) == sizeof(double) * 6, "MTLViewport layout");
_Static_assert(sizeof(MTLScissorRect) == sizeof(uint64_t) * 4, "MTLScissorRect layout");

@implementation RedNaviM2VRenderEncoder {
    IOSurfaceRef _colorSurfaces[8];
    IOSurfaceRef _resolveSurfaces[8];
}
- (void)dealloc {
    for (int i = 0; i < 8; i++) {
        if (_colorSurfaces[i]) CFRelease(_colorSurfaces[i]);
        if (_resolveSurfaces[i]) CFRelease(_resolveSurfaces[i]);
    }
}
- (void)rnSetColorSurface:(IOSurfaceRef)surface resolveSurface:(IOSurfaceRef)resolveSurface atIndex:(NSUInteger)index {
    if (index >= 8) return;
    if (_colorSurfaces[index]) CFRelease(_colorSurfaces[index]);
    if (_resolveSurfaces[index]) CFRelease(_resolveSurfaces[index]);
    _colorSurfaces[index] = surface ? (IOSurfaceRef)CFRetain(surface) : NULL;
    _resolveSurfaces[index] = resolveSurface ? (IOSurfaceRef)CFRetain(resolveSurface) : NULL;
}
- (void)setColorStoreAction:(MTLStoreAction)storeAction atIndex:(NSUInteger)colorAttachmentIndex {
    RN_ENCODE(rn_m2v_render_set_color_store_action(_commands.handle, (uint32_t)storeAction, (uint32_t)colorAttachmentIndex, g_err, sizeof(g_err)));
    if (!_commands.error && colorAttachmentIndex < 8) {
        BOOL storesColor = (storeAction == MTLStoreActionStore ||
                            storeAction == MTLStoreActionStoreAndMultisampleResolve ||
                            storeAction == MTLStoreActionUnknown);
        BOOL storesResolve = (storeAction == MTLStoreActionMultisampleResolve ||
                              storeAction == MTLStoreActionStoreAndMultisampleResolve ||
                              storeAction == MTLStoreActionUnknown);
        if (_colorSurfaces[colorAttachmentIndex])
            [_commands.frame writeSurface:_colorSurfaces[colorAttachmentIndex] store:storesColor];
        if (_resolveSurfaces[colorAttachmentIndex])
            [_commands.frame writeSurface:_resolveSurfaces[colorAttachmentIndex] store:storesResolve];
    }
}
- (void)setDepthStoreAction:(MTLStoreAction)storeAction {
    RN_ENCODE(rn_m2v_render_set_depth_store_action(_commands.handle, (uint32_t)storeAction, g_err, sizeof(g_err)));
}
- (void)setStencilStoreAction:(MTLStoreAction)storeAction {
    RN_ENCODE(rn_m2v_render_set_stencil_store_action(_commands.handle, (uint32_t)storeAction, g_err, sizeof(g_err)));
}
- (void)setColorStoreActionOptions:(MTLStoreActionOptions)storeActionOptions atIndex:(NSUInteger)colorAttachmentIndex {
    (void)storeActionOptions; (void)colorAttachmentIndex;
}
- (void)setDepthStoreActionOptions:(MTLStoreActionOptions)storeActionOptions { (void)storeActionOptions; }
- (void)setStencilStoreActionOptions:(MTLStoreActionOptions)storeActionOptions { (void)storeActionOptions; }
- (void)updateFence:(id<MTLFence>)fence afterStages:(MTLRenderStages)stages {
    (void)stages;
    if (!fence) return;
    if (![fence isKindOfClass:RNM2VFence.class]) { [_commands recordFailure:@"foreign fence"]; return; }
    RN_ENCODE(rn_m2v_render_update_fence(_commands.handle, ((RNM2VFence *)fence).handle, g_err, sizeof(g_err)));
}
- (void)waitForFence:(id<MTLFence>)fence beforeStages:(MTLRenderStages)stages {
    (void)stages;
    if (!fence) return;
    if (![fence isKindOfClass:RNM2VFence.class]) { [_commands recordFailure:@"foreign fence"]; return; }
    RN_ENCODE(rn_m2v_render_wait_fence(_commands.handle, ((RNM2VFence *)fence).handle, g_err, sizeof(g_err)));
}
- (void)setRenderPipelineState:(id)state {
    RN_ENCODE(rn_m2v_render_set_pipeline(_commands.handle, ((RedNaviM2VRenderState *)state).handle, g_err, sizeof(g_err)));
}
- (void)setDepthStencilState:(id<MTLDepthStencilState>)depthStencilState {
    if (depthStencilState && ![depthStencilState isKindOfClass:RedNaviM2VDepthStencilState.class]) {
        [_commands recordFailure:@"foreign depth stencil state"]; return;
    }
    RN_ENCODE(rn_m2v_render_set_depth_stencil_state(_commands.handle,
                                                    depthStencilState ? ((RedNaviM2VDepthStencilState *)depthStencilState).handle : NULL,
                                                    g_err, sizeof(g_err)));
}
// The Simulator command decoder can use the SPI encodings even for
// ordinary public raster states. Never narrow an unknown enum into a hit.
- (void)setDepthClipModeSPI:(NSUInteger)mode {
    if (mode != MTLDepthClipModeClip && mode != MTLDepthClipModeClamp) {
        [_commands recordFailure:@"unsupported depth clip mode"]; return;
    }
    [self setDepthClipMode:(MTLDepthClipMode)mode];
}
- (void)setTriangleFrontFillMode:(NSUInteger)front backFillMode:(NSUInteger)back {
    if (front != back || (front != MTLTriangleFillModeFill && front != MTLTriangleFillModeLines)) {
        [_commands recordFailure:@"unsupported per-face triangle fill mode"]; return;
    }
    [self setTriangleFillMode:(MTLTriangleFillMode)front];
}
- (void)setDepthClipMode:(MTLDepthClipMode)depthClipMode {
    RN_ENCODE(rn_m2v_render_set_depth_clip_mode(_commands.handle, (uint32_t)depthClipMode, g_err, sizeof(g_err)));
}
- (void)setDepthBias:(float)depthBias slopeScale:(float)slopeScale clamp:(float)clamp {
    RN_ENCODE(rn_m2v_render_set_depth_bias(_commands.handle, depthBias, slopeScale, clamp, g_err, sizeof(g_err)));
}
- (void)setStencilReferenceValue:(uint32_t)referenceValue {
    RN_ENCODE(rn_m2v_render_set_stencil_reference(_commands.handle, referenceValue, referenceValue, g_err, sizeof(g_err)));
}
- (void)setStencilFrontReferenceValue:(uint32_t)frontReferenceValue backReferenceValue:(uint32_t)backReferenceValue {
    RN_ENCODE(rn_m2v_render_set_stencil_reference(_commands.handle, frontReferenceValue, backReferenceValue, g_err, sizeof(g_err)));
}
- (void)setVisibilityResultMode:(MTLVisibilityResultMode)mode offset:(NSUInteger)offset {
    RN_ENCODE(rn_m2v_render_set_visibility_result_mode(_commands.handle, (uint32_t)mode, offset, g_err, sizeof(g_err)));
}
- (void)textureBarrier {
    RN_ENCODE(rn_m2v_render_memory_barrier(_commands.handle, g_err, sizeof(g_err)));
}
- (void)memoryBarrierWithScope:(MTLBarrierScope)scope afterStages:(MTLRenderStages)after beforeStages:(MTLRenderStages)before {
    (void)scope; (void)after; (void)before;
    RN_ENCODE(rn_m2v_render_memory_barrier(_commands.handle, g_err, sizeof(g_err)));
}
- (void)memoryBarrierWithResources:(const id<MTLResource> [])resources count:(NSUInteger)count afterStages:(MTLRenderStages)after beforeStages:(MTLRenderStages)before {
    (void)resources; (void)count; (void)after; (void)before;
    RN_ENCODE(rn_m2v_render_memory_barrier(_commands.handle, g_err, sizeof(g_err)));
}
- (void)barrierAfterQueueStages:(NSUInteger)afterStages beforeStages:(NSUInteger)beforeStages {
    (void)afterStages; (void)beforeStages;
    RN_ENCODE(rn_m2v_render_memory_barrier(_commands.handle, g_err, sizeof(g_err)));
}
- (void)setVertexBuffer:(id)buffer offset:(NSUInteger)offset atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_buffer(_commands.handle, buffer ? rn_hold_buffer(_commands,(id)buffer) : NULL, offset, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexBuffer:(id)buffer offset:(NSUInteger)offset attributeStride:(NSUInteger)stride atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_buffer_stride(_commands.handle, buffer ? rn_hold_buffer(_commands,(id)buffer) : NULL, offset, stride, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexBuffers:(const id<MTLBuffer> [])buffers offsets:(const NSUInteger [])offsets withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setVertexBuffer:buffers[i] offset:offsets[i] atIndex:range.location + i];
}
- (void)setVertexBuffers:(const id<MTLBuffer> [])buffers offsets:(const NSUInteger [])offsets attributeStrides:(const NSUInteger [])strides withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setVertexBuffer:buffers[i] offset:offsets[i] attributeStride:strides[i] atIndex:range.location + i];
}
- (void)setVertexBufferOffset:(NSUInteger)offset atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_offset(_commands.handle, 0, offset, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexBufferOffset:(NSUInteger)offset attributeStride:(NSUInteger)stride atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_buffer_offset_stride(_commands.handle, offset, stride, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setFragmentBufferOffset:(NSUInteger)offset atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_offset(_commands.handle, 1, offset, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexSamplerState:(RedNaviM2VSampler *)sampler atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_sampler(_commands.handle, sampler ? sampler.handle : NULL, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexSamplerStates:(const id<MTLSamplerState> [])samplers withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setVertexSamplerState:(RedNaviM2VSampler *)samplers[i] atIndex:range.location + i];
}
- (void)setVertexSamplerState:(id<MTLSamplerState>)sampler lodMinClamp:(float)low lodMaxClamp:(float)high
                    lodBias:(float)bias atIndex:(NSUInteger)index {
    if (bias != 0 || index > UINT32_MAX) {
        [_commands recordFailure:@"unsupported sampler bias or index"]; return;
    }
    [self setVertexSamplerState:sampler lodMinClamp:low lodMaxClamp:high atIndex:index];
}
- (void)setVertexSamplerState:(id<MTLSamplerState>)sampler lodMinClamp:(float)lodMinClamp lodMaxClamp:(float)lodMaxClamp atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_sampler_lod(_commands.handle, sampler ? ((RedNaviM2VSampler *)sampler).handle : NULL, lodMinClamp, lodMaxClamp, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexSamplerStates:(const id<MTLSamplerState> [])samplers lodMinClamps:(const float [])lodMinClamps lodMaxClamps:(const float [])lodMaxClamps withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setVertexSamplerState:samplers[i] lodMinClamp:lodMinClamps[i] lodMaxClamp:lodMaxClamps[i] atIndex:range.location + i];
}
- (void)setVertexBytes:(const void *)bytes length:(NSUInteger)length atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_bytes(_commands.handle, bytes, length, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexBytes:(const void *)bytes length:(NSUInteger)length attributeStride:(NSUInteger)stride atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_bytes_stride(_commands.handle, bytes, length, stride, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setFragmentBuffer:(id)buffer offset:(NSUInteger)offset atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_fragment_buffer(_commands.handle, buffer ? rn_hold_buffer(_commands,(id)buffer) : NULL, offset, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setFragmentBuffers:(const id<MTLBuffer> [])buffers offsets:(const NSUInteger [])offsets withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setFragmentBuffer:buffers[i] offset:offsets[i] atIndex:range.location + i];
}
- (void)setFragmentBytes:(const void *)bytes length:(NSUInteger)length atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_fragment_bytes(_commands.handle, bytes, length, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexTexture:(id)texture atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_vertex_texture(_commands.handle, texture ? rn_hold_texture(_commands,(id)texture) : NULL, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setVertexTextures:(const id<MTLTexture> [])textures withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setVertexTexture:textures[i] atIndex:range.location + i];
}
- (void)setFragmentSamplerState:(id)sampler atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_fragment_sampler(_commands.handle, sampler ? ((RedNaviM2VSampler *)sampler).handle : NULL, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setFragmentSamplerStates:(const id<MTLSamplerState> [])samplers withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setFragmentSamplerState:samplers[i] atIndex:range.location + i];
}
- (void)setFragmentSamplerState:(id<MTLSamplerState>)sampler lodMinClamp:(float)low lodMaxClamp:(float)high
                    lodBias:(float)bias atIndex:(NSUInteger)index {
    if (bias != 0 || index > UINT32_MAX) {
        [_commands recordFailure:@"unsupported sampler bias or index"]; return;
    }
    [self setFragmentSamplerState:sampler lodMinClamp:low lodMaxClamp:high atIndex:index];
}
- (void)setFragmentSamplerState:(id<MTLSamplerState>)sampler lodMinClamp:(float)lodMinClamp lodMaxClamp:(float)lodMaxClamp atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_fragment_sampler_lod(_commands.handle, sampler ? ((RedNaviM2VSampler *)sampler).handle : NULL, lodMinClamp, lodMaxClamp, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setFragmentSamplerStates:(const id<MTLSamplerState> [])samplers lodMinClamps:(const float [])lodMinClamps lodMaxClamps:(const float [])lodMaxClamps withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setFragmentSamplerState:samplers[i] lodMinClamp:lodMinClamps[i] lodMaxClamp:lodMaxClamps[i] atIndex:range.location + i];
}
- (void)setFragmentTexture:(id)texture atIndex:(NSUInteger)index {
    RN_ENCODE(rn_m2v_render_set_fragment_texture(_commands.handle, texture ? rn_hold_texture(_commands,(id)texture) : NULL, (uint32_t)index, g_err, sizeof(g_err)));
}
- (void)setFragmentTexture:(id<MTLTexture>)texture atTextureIndex:(NSUInteger)textureIndex samplerState:(id<MTLSamplerState>)sampler atSamplerIndex:(NSUInteger)samplerIndex {
    [self setFragmentTexture:texture atIndex:textureIndex];
    [self setFragmentSamplerState:sampler atIndex:samplerIndex];
}
- (void)setFragmentTextures:(const id<MTLTexture> [])textures withRange:(NSRange)range {
    for (NSUInteger i = 0; i < range.length; i++)
        [self setFragmentTexture:textures[i] atIndex:range.location + i];
}
- (void)setViewport:(MTLViewport)viewport {
    RN_ENCODE(rn_m2v_render_set_viewport(_commands.handle, viewport.originX, viewport.originY, viewport.width, viewport.height, viewport.znear, viewport.zfar, g_err, sizeof(g_err)));
}
- (void)setViewports:(const MTLViewport [])viewports count:(NSUInteger)count {
    if (count > UINT32_MAX) { [_commands recordFailure:@"viewport count exceeds ABI width"]; return; }
    RN_ENCODE(rn_m2v_render_set_viewports(_commands.handle, (const double *)viewports, (uint32_t)count, g_err, sizeof(g_err)));
}
- (void)setScissorRect:(MTLScissorRect)rect {
    RN_ENCODE(rn_m2v_render_set_scissor(_commands.handle, rect.x, rect.y, rect.width, rect.height, g_err, sizeof(g_err)));
}
- (void)setScissorRects:(const MTLScissorRect [])scissorRects count:(NSUInteger)count {
    if (count > UINT32_MAX) { [_commands recordFailure:@"scissor count exceeds ABI width"]; return; }
    RN_ENCODE(rn_m2v_render_set_scissor_rects(_commands.handle, (const uint64_t *)scissorRects, (uint32_t)count, g_err, sizeof(g_err)));
}
- (void)setCullMode:(MTLCullMode)mode {
    RN_ENCODE(rn_m2v_render_set_cull_mode(_commands.handle, (uint32_t)mode, g_err, sizeof(g_err)));
}
- (void)setFrontFacingWinding:(MTLWinding)winding {
    RN_ENCODE(rn_m2v_render_set_front_facing_winding(_commands.handle, (uint32_t)winding, g_err, sizeof(g_err)));
}
- (void)setTriangleFillMode:(MTLTriangleFillMode)mode {
    RN_ENCODE(rn_m2v_render_set_triangle_fill_mode(_commands.handle, (uint32_t)mode, g_err, sizeof(g_err)));
}
- (void)setBlendColorRed:(float)r green:(float)g blue:(float)b alpha:(float)a {
    RN_ENCODE(rn_m2v_render_set_blend(_commands.handle, r, g, b, a, g_err, sizeof(g_err)));
}
- (void)setLineWidth:(float)width {
    RN_ENCODE(rn_m2v_render_set_line_width(_commands.handle, width, g_err, sizeof(g_err)));
}
#include "use_resources.inc"
- (void)useResource:(id<MTLResource>)v usage:(MTLResourceUsage)u stages:(MTLRenderStages)s { if (s) [self useResource:v usage:u]; }
- (void)useResources:(const id<MTLResource> [])v count:(NSUInteger)n usage:(MTLResourceUsage)u stages:(MTLRenderStages)s {
    if (s) [self useResources:v count:n usage:u];
}
- (void)useHeap:(id<MTLHeap>)h stages:(MTLRenderStages)s { if (s) [self useHeap:h]; }
- (void)useHeaps:(const id<MTLHeap> [])h count:(NSUInteger)n stages:(MTLRenderStages)s { if (s) [self useHeaps:h count:n]; }
- (void)drawPrimitives:(MTLPrimitiveType)type vertexStart:(NSUInteger)start vertexCount:(NSUInteger)count {
    RN_ENCODE(rn_m2v_render_draw_ex(_commands.handle, (uint32_t)type, (uint32_t)start, (uint32_t)count, 1, 0, g_err, sizeof(g_err)));
}
- (void)drawPrimitives:(MTLPrimitiveType)type vertexStart:(NSUInteger)start vertexCount:(NSUInteger)count instanceCount:(NSUInteger)instances {
    RN_ENCODE(rn_m2v_render_draw_ex(_commands.handle, (uint32_t)type, (uint32_t)start, (uint32_t)count, (uint32_t)instances, 0, g_err, sizeof(g_err)));
}
- (void)drawPrimitives:(MTLPrimitiveType)type vertexStart:(NSUInteger)start vertexCount:(NSUInteger)count instanceCount:(NSUInteger)instances baseInstance:(NSUInteger)base {
    RN_ENCODE(rn_m2v_render_draw_ex(_commands.handle, (uint32_t)type, (uint32_t)start, (uint32_t)count, (uint32_t)instances, (uint32_t)base, g_err, sizeof(g_err)));
}
- (void)drawIndexedPrimitives:(MTLPrimitiveType)type indexCount:(NSUInteger)count indexType:(MTLIndexType)indexType indexBuffer:(id)indexBuffer indexBufferOffset:(NSUInteger)offset {
    [self drawIndexedPrimitives:type indexCount:count indexType:indexType indexBuffer:indexBuffer indexBufferOffset:offset instanceCount:1 baseVertex:0 baseInstance:0];
}
- (void)drawIndexedPrimitives:(MTLPrimitiveType)type indexCount:(NSUInteger)count indexType:(MTLIndexType)indexType indexBuffer:(id)indexBuffer indexBufferOffset:(NSUInteger)offset instanceCount:(NSUInteger)instances {
    [self drawIndexedPrimitives:type indexCount:count indexType:indexType indexBuffer:indexBuffer indexBufferOffset:offset instanceCount:instances baseVertex:0 baseInstance:0];
}
- (void)drawIndexedPrimitives:(MTLPrimitiveType)type indexCount:(NSUInteger)count indexType:(MTLIndexType)indexType indexBuffer:(id)indexBuffer indexBufferOffset:(NSUInteger)offset instanceCount:(NSUInteger)instances baseVertex:(NSInteger)baseVertex baseInstance:(NSUInteger)baseInstance {
    RN_ENCODE(rn_m2v_render_draw_indexed(_commands.handle, (uint32_t)type, (uint32_t)count, (uint32_t)indexType,
                               rn_hold_buffer(_commands,(id)indexBuffer), offset, (uint32_t)instances, (int32_t)baseVertex, (uint32_t)baseInstance, g_err, sizeof(g_err)));
}
- (void)drawPrimitives:(MTLPrimitiveType)primitiveType indirectBuffer:(id<MTLBuffer>)indirectBuffer indirectBufferOffset:(NSUInteger)indirectBufferOffset {
    RN_ENCODE(rn_m2v_render_draw_indirect(_commands.handle, (uint32_t)primitiveType,
                                          indirectBuffer ? rn_hold_buffer(_commands,(id)indirectBuffer) : NULL,
                                          indirectBufferOffset, g_err, sizeof(g_err)));
}
- (void)drawIndexedPrimitives:(MTLPrimitiveType)primitiveType indexType:(MTLIndexType)indexType indexBuffer:(id<MTLBuffer>)indexBuffer indexBufferOffset:(NSUInteger)indexBufferOffset indirectBuffer:(id<MTLBuffer>)indirectBuffer indirectBufferOffset:(NSUInteger)indirectBufferOffset {
    RN_ENCODE(rn_m2v_render_draw_indexed_indirect(_commands.handle, (uint32_t)primitiveType, (uint32_t)indexType,
                                                  indexBuffer ? rn_hold_buffer(_commands,(id)indexBuffer) : NULL,
                                                  indexBufferOffset,
                                                  indirectBuffer ? rn_hold_buffer(_commands,(id)indirectBuffer) : NULL,
                                                  indirectBufferOffset, g_err, sizeof(g_err)));
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)src withRange:(NSRange)r {
    rn_indirect(_commands,RN_ICB_EXECUTE,src,r,nil,nil,0);
}
- (void)executeCommandsInBuffer:(id<MTLIndirectCommandBuffer>)src indirectBuffer:(id<MTLBuffer>)range indirectBufferOffset:(NSUInteger)off {
    rn_indirect(_commands,RN_ICB_EXECUTE_RANGE,src,NSMakeRange(0,0),nil,range,off);
}
- (void)sampleCountersInBuffer:(id<MTLCounterSampleBuffer>)sampleBuffer atSampleIndex:(NSUInteger)sampleIndex withBarrier:(BOOL)barrier {
    [_commands recordFailure:@"counter sampling unavailable"];
}
- (void)endEncoding {
    [_commands rnEnd:self];
    if (_commands && !_commands.committed) rn_m2v_render_end(_commands.handle);
    _commands = nil;
}
#include "mesh_encoder.inc"
#include "render_limits.inc"
@end

@implementation RedNaviM2VBlitEncoder
- (void)copyFromTexture:(id)source sourceSlice:(NSUInteger)slice sourceLevel:(NSUInteger)level
           sourceOrigin:(MTLOrigin)origin sourceSize:(MTLSize)size toTexture:(id)destination
       destinationSlice:(NSUInteger)dstSlice destinationLevel:(NSUInteger)dstLevel
      destinationOrigin:(MTLOrigin)dstOrigin options:(MTLBlitOption)options {
    if (options) { [_commands recordFailure:@"unsupported texture copy options"]; return; }
    [self copyFromTexture:source sourceSlice:slice sourceLevel:level sourceOrigin:origin sourceSize:size
                toTexture:destination destinationSlice:dstSlice destinationLevel:dstLevel destinationOrigin:dstOrigin];
}
- (void)copyFromTexture:(id)source sourceSlice:(NSUInteger)sourceSlice sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize toTexture:(id)destination destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel destinationOrigin:(MTLOrigin)destinationOrigin {
    if ((sourceSlice | sourceLevel | destinationSlice | destinationLevel |
         sourceOrigin.x | sourceOrigin.y | sourceOrigin.z |
         sourceSize.width | sourceSize.height | sourceSize.depth |
         destinationOrigin.x | destinationOrigin.y | destinationOrigin.z) > UINT32_MAX) {
        [_commands recordFailure:@"blit region exceeds ABI width"]; return;
    }
    RN_ENCODE(rn_m2v_blit_copy_texture_ex(_commands.handle,
                                          rn_hold_texture(_commands,(id)source), (uint32_t)sourceSlice, (uint32_t)sourceLevel,
                                          (uint32_t)sourceOrigin.x, (uint32_t)sourceOrigin.y, (uint32_t)sourceOrigin.z,
                                          (uint32_t)sourceSize.width, (uint32_t)sourceSize.height, (uint32_t)sourceSize.depth,
                                          rn_hold_texture(_commands,(id)destination), (uint32_t)destinationSlice, (uint32_t)destinationLevel,
                                          (uint32_t)destinationOrigin.x, (uint32_t)destinationOrigin.y, (uint32_t)destinationOrigin.z,
                                          g_err, sizeof(g_err)));
    if (!_commands.error) [_commands.frame writeSurface:((RedNaviM2VTexture *)destination).iosurface store:YES];
}
- (void)copyFromTexture:(id)source sourceSlice:(NSUInteger)sourceSlice sourceLevel:(NSUInteger)sourceLevel toTexture:(id)destination destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel sliceCount:(NSUInteger)sliceCount levelCount:(NSUInteger)levelCount {
    RedNaviM2VTexture *src = (RedNaviM2VTexture *)source;
    for (NSUInteger l = 0; l < levelCount; l++) {
        NSUInteger shift = (sourceLevel + l) < 32 ? (sourceLevel + l) : 31;
        MTLSize size = MTLSizeMake((src.width >> shift) ?: 1, (src.height >> shift) ?: 1, (src.depth >> shift) ?: 1);
        for (NSUInteger s = 0; s < sliceCount; s++) {
            [self copyFromTexture:source sourceSlice:sourceSlice + s sourceLevel:sourceLevel + l
                     sourceOrigin:MTLOriginMake(0, 0, 0) sourceSize:size
                        toTexture:destination destinationSlice:destinationSlice + s destinationLevel:destinationLevel + l
                destinationOrigin:MTLOriginMake(0, 0, 0)];
            if (_commands.error) return;
        }
    }
}
- (void)copyFromTexture:(id)source toTexture:(id)destination {
    RN_ENCODE(rn_m2v_blit_copy_texture(_commands.handle, rn_hold_texture(_commands,(id)source), rn_hold_texture(_commands,(id)destination), g_err, sizeof(g_err)));
    if (!_commands.error) [_commands.frame writeSurface:((RedNaviM2VTexture *)destination).iosurface store:YES];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel destinationOrigin:(MTLOrigin)destinationOrigin {
    [self copyFromBuffer:sourceBuffer sourceOffset:sourceOffset sourceBytesPerRow:sourceBytesPerRow sourceBytesPerImage:sourceBytesPerImage
              sourceSize:sourceSize toTexture:destinationTexture destinationSlice:destinationSlice destinationLevel:destinationLevel
       destinationOrigin:destinationOrigin options:MTLBlitOptionNone];
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset sourceBytesPerRow:(NSUInteger)sourceBytesPerRow sourceBytesPerImage:(NSUInteger)sourceBytesPerImage sourceSize:(MTLSize)sourceSize toTexture:(id<MTLTexture>)destinationTexture destinationSlice:(NSUInteger)destinationSlice destinationLevel:(NSUInteger)destinationLevel destinationOrigin:(MTLOrigin)destinationOrigin options:(MTLBlitOption)options {
    if ((sourceSize.width | sourceSize.height | sourceSize.depth | destinationSlice | destinationLevel |
         destinationOrigin.x | destinationOrigin.y | destinationOrigin.z | (NSUInteger)options) > UINT32_MAX) {
        [_commands recordFailure:@"buffer-to-texture blit exceeds ABI width"]; return;
    }
    RN_ENCODE(rn_m2v_blit_copy_buffer_to_texture(_commands.handle, rn_hold_buffer(_commands,(id)sourceBuffer),
                                                 sourceOffset, sourceBytesPerRow, sourceBytesPerImage,
                                                 (uint32_t)sourceSize.width, (uint32_t)sourceSize.height, (uint32_t)sourceSize.depth,
                                                 rn_hold_texture(_commands,(id)destinationTexture),
                                                 (uint32_t)destinationSlice, (uint32_t)destinationLevel,
                                                 (uint32_t)destinationOrigin.x, (uint32_t)destinationOrigin.y, (uint32_t)destinationOrigin.z,
                                                 (uint32_t)options, g_err, sizeof(g_err)));
    if (!_commands.error) [_commands.frame writeSurface:((RedNaviM2VTexture *)destinationTexture).iosurface store:YES];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset destinationBytesPerRow:(NSUInteger)destinationBytesPerRow destinationBytesPerImage:(NSUInteger)destinationBytesPerImage {
    [self copyFromTexture:sourceTexture sourceSlice:sourceSlice sourceLevel:sourceLevel sourceOrigin:sourceOrigin sourceSize:sourceSize
                 toBuffer:destinationBuffer destinationOffset:destinationOffset destinationBytesPerRow:destinationBytesPerRow
    destinationBytesPerImage:destinationBytesPerImage options:MTLBlitOptionNone];
}
- (void)copyFromTexture:(id<MTLTexture>)sourceTexture sourceSlice:(NSUInteger)sourceSlice sourceLevel:(NSUInteger)sourceLevel sourceOrigin:(MTLOrigin)sourceOrigin sourceSize:(MTLSize)sourceSize toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset destinationBytesPerRow:(NSUInteger)destinationBytesPerRow destinationBytesPerImage:(NSUInteger)destinationBytesPerImage options:(MTLBlitOption)options {
    if ((sourceSlice | sourceLevel | sourceOrigin.x | sourceOrigin.y | sourceOrigin.z |
         sourceSize.width | sourceSize.height | sourceSize.depth | (NSUInteger)options) > UINT32_MAX) {
        [_commands recordFailure:@"texture-to-buffer blit exceeds ABI width"]; return;
    }
    RN_ENCODE(rn_m2v_blit_copy_texture_to_buffer(_commands.handle, rn_hold_texture(_commands,(id)sourceTexture),
                                                 (uint32_t)sourceSlice, (uint32_t)sourceLevel,
                                                 (uint32_t)sourceOrigin.x, (uint32_t)sourceOrigin.y, (uint32_t)sourceOrigin.z,
                                                 (uint32_t)sourceSize.width, (uint32_t)sourceSize.height, (uint32_t)sourceSize.depth,
                                                 rn_hold_buffer(_commands,(id)destinationBuffer),
                                                 destinationOffset, destinationBytesPerRow, destinationBytesPerImage,
                                                 (uint32_t)options, g_err, sizeof(g_err)));
}
- (void)copyFromBuffer:(id<MTLBuffer>)sourceBuffer sourceOffset:(NSUInteger)sourceOffset toBuffer:(id<MTLBuffer>)destinationBuffer destinationOffset:(NSUInteger)destinationOffset size:(NSUInteger)size {
    RN_ENCODE(rn_m2v_blit_copy_buffer_to_buffer(_commands.handle, rn_hold_buffer(_commands,(id)sourceBuffer), sourceOffset,
                                                rn_hold_buffer(_commands,(id)destinationBuffer), destinationOffset, size,
                                                g_err, sizeof(g_err)));
}
- (void)fillBuffer:(id<MTLBuffer>)buffer range:(NSRange)range value:(uint8_t)value {
    RN_ENCODE(rn_m2v_blit_fill_buffer(_commands.handle, rn_hold_buffer(_commands,(id)buffer), range.location, range.length, value, g_err, sizeof(g_err)));
}
- (void)generateMipmapsForTexture:(id<MTLTexture>)texture {
    RN_ENCODE(rn_m2v_blit_generate_mipmaps(_commands.handle, rn_hold_texture(_commands,(id)texture), g_err, sizeof(g_err)));
    if (!_commands.error) [_commands.frame writeSurface:((RedNaviM2VTexture *)texture).iosurface store:YES];
}
- (void)synchronizeResource:(id<MTLResource>)resource {
    if ([resource isKindOfClass:RedNaviM2VBuffer.class]) {
        RN_ENCODE(rn_m2v_blit_synchronize_buffer(_commands.handle, rn_hold_buffer(_commands,(id)resource), g_err, sizeof(g_err)));
    } else if ([resource isKindOfClass:RedNaviM2VTexture.class]) {
        RN_ENCODE(rn_m2v_blit_synchronize_texture(_commands.handle, rn_hold_texture(_commands,(id)resource), g_err, sizeof(g_err)));
    }
}
- (void)synchronizeTexture:(id<MTLTexture>)texture slice:(NSUInteger)slice level:(NSUInteger)level {
    (void)slice; (void)level;
    [self synchronizeResource:texture];
}
- (void)optimizeContentsForGPUAccess:(id<MTLTexture>)texture { (void)texture; }
- (void)optimizeContentsForGPUAccess:(id<MTLTexture>)texture slice:(NSUInteger)slice level:(NSUInteger)level { (void)texture; (void)slice; (void)level; }
- (void)optimizeContentsForCPUAccess:(id<MTLTexture>)texture { (void)texture; }
- (void)optimizeContentsForCPUAccess:(id<MTLTexture>)texture slice:(NSUInteger)slice level:(NSUInteger)level { (void)texture; (void)slice; (void)level; }
- (void)sampleCountersInBuffer:(id<MTLCounterSampleBuffer>)sampleBuffer atSampleIndex:(NSUInteger)sampleIndex withBarrier:(BOOL)barrier {
    [_commands recordFailure:@"counter sampling unavailable"];
}
- (void)updateFence:(id<MTLFence>)fence {
    if (!fence) return;
    if (![fence isKindOfClass:RNM2VFence.class]) { [_commands recordFailure:@"foreign fence"]; return; }
    RN_ENCODE(rn_m2v_blit_update_fence(_commands.handle, ((RNM2VFence *)fence).handle, g_err, sizeof(g_err)));
}
- (void)waitForFence:(id<MTLFence>)fence {
    if (!fence) return;
    if (![fence isKindOfClass:RNM2VFence.class]) { [_commands recordFailure:@"foreign fence"]; return; }
    RN_ENCODE(rn_m2v_blit_wait_fence(_commands.handle, ((RNM2VFence *)fence).handle, g_err, sizeof(g_err)));
}
- (void)endEncoding {
    [_commands rnEnd:self];
    if (_commands && !_commands.committed) rn_m2v_blit_end(_commands.handle);
    _commands = nil;
}
- (void)getTextureAccessCounters:(id<MTLTexture>)texture region:(MTLRegion)region mipLevel:(NSUInteger)level
    slice:(NSUInteger)slice resetCounters:(BOOL)reset countersBuffer:(id<MTLBuffer>)buffer countersBufferOffset:(NSUInteger)off {
    [_commands recordFailure:@"texture access counters unavailable"];
}
- (void)resetTextureAccessCounters:(id<MTLTexture>)texture region:(MTLRegion)region mipLevel:(NSUInteger)level slice:(NSUInteger)slice {
    [_commands recordFailure:@"texture access counters unavailable"];
}
- (void)resolveCounters:(id<MTLCounterSampleBuffer>)sample inRange:(NSRange)range destinationBuffer:(id<MTLBuffer>)dst destinationOffset:(NSUInteger)off {
    [_commands recordFailure:@"counter sample buffers unavailable"];
}
- (void)copyFromTensor:(id<MTLTensor>)src sourceOrigin:(MTLTensorExtents *)origin sourceDimensions:(MTLTensorExtents *)size
    toTensor:(id<MTLTensor>)dst destinationOrigin:(MTLTensorExtents *)dest destinationDimensions:(MTLTensorExtents *)dims {
    [_commands recordFailure:@"tensor copies unavailable"];
}
- (void)resetCommandsInBuffer:(id<MTLIndirectCommandBuffer>)b withRange:(NSRange)r {
    rn_indirect(_commands,RN_ICB_BLIT_RESET,b,r,nil,nil,0);
}
- (void)optimizeIndirectCommandBuffer:(id<MTLIndirectCommandBuffer>)b withRange:(NSRange)r {
    rn_indirect(_commands,RN_ICB_BLIT_OPTIMIZE,b,r,nil,nil,0);
}
- (void)copyIndirectCommandBuffer:(id<MTLIndirectCommandBuffer>)src sourceRange:(NSRange)r
    destination:(id<MTLIndirectCommandBuffer>)dst destinationIndex:(NSUInteger)off {
    rn_indirect(_commands,RN_ICB_BLIT_COPY,src,r,dst,nil,off);
}
@end

#undef RN_ENCODE

#include "heap.inc"


// Metal's graph compiler consumes its own function metadata. Only give it
// functions rebuilt from the originating library on this same device. Import
// its result into the adapter so every dispatched kernel still runs on RADV.
typedef id __attribute__((ns_returns_retained)) (*RNCompileLibrary)(id, SEL, id, NSError **);

static id rn_stitch_failure(NSError **error, NSString *reason) {
    if (error && !*error) *error = [NSError errorWithDomain:MTLLibraryErrorDomain
        code:MTLLibraryErrorUnsupported userInfo:@{NSLocalizedDescriptionKey:reason}];
    return nil;
}

static id<MTLLibrary> rn_compiler_library(RedNaviM2VLibrary *source, RNCompileLibrary load, NSError **error) {
    dispatch_data_t data;
    @synchronized (source) {
        if (source.compilerLibrary) return source.compilerLibrary;
        data = source.stitchData;
    }
    if (!data) return rn_stitch_failure(error, @"No input metallib for stitching");
    // Do not call out to the framework under a wrapper lock. Racing callers
    // may materialize twice, but all graphs use the first published library.
    id<MTLLibrary> library = load(source.device, @selector(newLibraryWithData:error:), data, error);
    if (!library) return rn_stitch_failure(error, @"Cannot open input metallib for stitching");
    NSString *triple = source.overrideTriple;
    SEL setTriple = @selector(setOverrideTriple:);
    if (triple && [library respondsToSelector:setTriple])
        ((void (*)(id, SEL, NSString *))objc_msgSend)(library, setTriple, triple);
    @synchronized (source) {
        if (!source.compilerLibrary) {
            source.compilerLibrary = library;
            source.stitchData = nil;
        }
        return source.compilerLibrary;
    }
}

static dispatch_data_t rn_compiler_bytes(id compiled) {
    for (NSString *key in @[@"libraryDataContents", @"bitcodeData"]) {
        SEL sel = NSSelectorFromString(key);
        if (![compiled respondsToSelector:sel]) continue;
        NSData *data = ((id (*)(id, SEL))objc_msgSend)(compiled, sel);
        if ([data isKindOfClass:NSData.class] && data.length)
            return dispatch_data_create(data.bytes, data.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    }
    return nil;
}

static id rn_compile_graph(id<MTLDevice> device, MTLStitchedLibraryDescriptor *desc, NSError **error) {
    if (error) *error = nil;
    Class base = objc_getClass("_MTLDevice");
    SEL compile = @selector(newLibraryWithStitchedDescriptor:error:);
    Method loader = class_getInstanceMethod(base, @selector(newLibraryWithData:error:));
    Method compiler = class_getInstanceMethod(base, compile);
    if (!loader || !compiler || ![device isKindOfClass:base] ||
        ![desc isKindOfClass:MTLStitchedLibraryDescriptor.class] ||
        !desc.functions.count || !desc.functionGraphs.count)
        return rn_stitch_failure(error, @"Stitching needs a registered device, functions and graphs");
    if (@available(macOS 15.0, *)) {
        if (desc.binaryArchives.count || desc.options)
            return rn_stitch_failure(error, @"Stitched binary archives are unavailable");
    }
    for (MTLFunctionStitchingGraph *graph in desc.functionGraphs) {
        if (![graph isKindOfClass:MTLFunctionStitchingGraph.class] || !graph.functionName.length)
            return rn_stitch_failure(error, @"Invalid stitching graph");
    }
    RNCompileLibrary load = (RNCompileLibrary)method_getImplementation(loader);
    RNCompileLibrary stitch = (RNCompileLibrary)method_getImplementation(compiler);
    NSMutableArray *inputs = [NSMutableArray arrayWithCapacity:desc.functions.count];
    for (RedNaviM2VFunction *fn in desc.functions) {
        if (![fn isKindOfClass:RedNaviM2VFunction.class] || fn.library.device != device ||
            fn.functionType != MTLFunctionTypeVisible || fn.stitchDescriptor.binaryArchives.count)
            return rn_stitch_failure(error, @"Expected visible functions owned by this device without archives");
        id<MTLLibrary> source = rn_compiler_library(fn.library, load, error);
        if (!source) return nil;
        id<MTLFunction> input;
        if (fn.stitchDescriptor)
            input = [source newFunctionWithDescriptor:fn.stitchDescriptor error:error];
        else if (fn.stitchConstants)
            input = [source newFunctionWithName:fn.functionName constantValues:fn.stitchConstants error:error];
        else
            input = [source newFunctionWithName:fn.functionName];
        if (!input) return rn_stitch_failure(error, @"Cannot specialize a stitching input");
        [inputs addObject:input];
    }
    MTLStitchedLibraryDescriptor *graph = [desc copy];
    graph.functions = inputs;
    id compiled = stitch(device, compile, graph, error);
    if (!compiled) return rn_stitch_failure(error, @"Metal stitching failed");
    dispatch_data_t bytes = rn_compiler_bytes(compiled);
    if (!bytes) return rn_stitch_failure(error, @"Stitched library has no importable data");
    return [device newLibraryWithData:bytes error:error];
}

static char g_rn_assertions_key;

@implementation RedNaviM2VDevice
- (instancetype)initWithAcceleratorPort:(unsigned)port {
    if (!rn_device_admitted(port)) return nil;
    self = [super init];
    if (!self) return nil;
    NSString *loader = bundle_vk(@"libvulkan.1.dylib");
    NSString *icd = bundle_vk(@"libvulkan_radeon.dylib");
    if (![[NSFileManager defaultManager] isReadableFileAtPath:loader] ||
        ![[NSFileManager defaultManager] isReadableFileAtPath:icd]) return nil;
    NSString *cache = [NSTemporaryDirectory() stringByAppendingPathComponent:@"rn-m2v-plugin-cache"];
    if (!cache || ![[NSFileManager defaultManager] createDirectoryAtPath:cache withIntermediateDirectories:YES attributes:nil error:NULL])
        cache = nil; // A sandboxed client may have no writable cache directory.
#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
    // The environment is process-wide. Only the admitted, signed Metal host
    // opts in, once, before any of its devices opens the ICD.
    static dispatch_once_t simCacheOnce;
    dispatch_once(&simCacheOnce, ^{
        if (rn_sim_configure_nir_cache(rn_sim_metal_host()))
            os_log(rn_log(), "rn-m2v simulator requested RADV NIR cache");
    });
#endif
    if (rn_m2v_open(loader.UTF8String, icd.UTF8String, cache.UTF8String, &_rnHandle, g_err, sizeof(g_err))) {
        os_log_error(rn_log(), "rn-m2v open failed: %{public}s", g_err);
        return nil;
    }
    return self;
}
- (void)dealloc { if (_rnHandle) rn_m2v_close(_rnHandle); }
- (NSString *)name { return @"AMD Radeon RX 7600"; }
- (NSString *)vendorName { return @"AMD"; }
- (BOOL)isHeadless { return NO; }
- (BOOL)isLowPower { return NO; }
- (BOOL)isRemovable { return NO; }
- (BOOL)isSystemDefaultDevice { return YES; }
- (BOOL)isDepth24Stencil8PixelFormatSupported { return NO; }
- (BOOL)hasUnifiedMemory { return rn_m2v_unified_memory(self.rnHandle); }
- (BOOL)metalAssertionsEnabled {
    return [objc_getAssociatedObject(self, &g_rn_assertions_key) boolValue];
}
- (void)setMetalAssertionsEnabled:(BOOL)enabled {
    objc_setAssociatedObject(self, &g_rn_assertions_key, @(enabled), OBJC_ASSOCIATION_RETAIN_NONATOMIC);
}
- (NSUInteger)singleFPConfig { return 0x3full; }
- (NSUInteger)halfFPConfig { return 0x3full; }
- (NSUInteger)doubleFPConfig { return 0ull; }
- (uint64_t)registryID { return 0x10027480; }
- (MTLSize)maxThreadsPerThreadgroup { return MTLSizeMake(1024, 1024, 64); }
- (NSUInteger)maxThreadgroupMemoryLength { return rn_m2v_threadgroup_memory(self.rnHandle); }
- (NSUInteger)maxBufferLength { return 1ull << 30; }
// QuartzCore also queries these on the plain offscreen device. Do not
// depend on an Apple driver's private feature table or claim tile memory.
- (BOOL)supportsMemorylessRenderTargets { return NO; }
- (BOOL)isFramebufferReadSupported { return NO; }
- (BOOL)supportsTileShaders { return NO; }
- (BOOL)supportsNativeHardwareFP16 { return rn_m2v_device_limits(self.rnHandle).fp16 != 0; }
- (NSUInteger)minConstantBufferAlignmentBytes {
    return rn_m2v_device_limits(self.rnHandle).constant_alignment ?: 256;
}
// Argument table lengths enforced by the pinned runtime's encoder.rs.
// These are per-stage slots, independent of the bindless heap sizes.
- (NSUInteger)maxColorAttachments { return 8; }
- (NSUInteger)maxVertexBuffers { return 31; }
- (NSUInteger)maxFragmentBuffers { return 31; }
- (NSUInteger)maxComputeBuffers { return 31; }
- (NSUInteger)maxVertexTextures { return 128; }
- (NSUInteger)maxFragmentTextures { return 128; }
- (NSUInteger)maxComputeTextures { return 128; }
- (NSUInteger)maxVertexSamplers { return 16; }
- (NSUInteger)maxFragmentSamplers { return 16; }
- (NSUInteger)maxComputeSamplers { return 16; }
- (NSUInteger)maxTextureWidth1D { return rn_m2v_device_limits(self.rnHandle).texture_1d; }
- (NSUInteger)maxTextureWidth2D { return rn_m2v_device_limits(self.rnHandle).texture_2d; }
- (NSUInteger)maxTextureHeight2D { return rn_m2v_device_limits(self.rnHandle).texture_2d; }
- (NSUInteger)maxTextureWidth3D { return rn_m2v_device_limits(self.rnHandle).texture_3d; }
- (NSUInteger)maxTextureHeight3D { return rn_m2v_device_limits(self.rnHandle).texture_3d; }
- (NSUInteger)maxTextureDepth3D { return rn_m2v_device_limits(self.rnHandle).texture_3d; }
- (NSUInteger)maxTextureDimensionCube { return rn_m2v_device_limits(self.rnHandle).cube; }
- (NSUInteger)maxTextureLayers { return rn_m2v_device_limits(self.rnHandle).layers; }
- (NSUInteger)maxTextureBufferWidth { return rn_m2v_device_limits(self.rnHandle).texels; }
- (uint64_t)recommendedMaxWorkingSetSize { return 6ull << 30; }
- (MTLReadWriteTextureTier)readWriteTextureSupport {
    return self.rnHandle ? (MTLReadWriteTextureTier)rn_m2v_device_read_write_tier(self.rnHandle) : MTLReadWriteTextureTier1;
}
- (MTLArgumentBuffersTier)argumentBuffersSupport {
    return rn_m2v_device_caps(self.rnHandle).arguments ? MTLArgumentBuffersTier2 : MTLArgumentBuffersTier1;
}
- (NSUInteger)maxArgumentBufferSamplerCount { return rn_m2v_device_caps(self.rnHandle).sampler_count; }
- (BOOL)supportsFunctionPointers { return rn_m2v_device_caps(self.rnHandle).functions!=0; }
- (BOOL)supportsFunctionPointersFromRender { return rn_m2v_device_caps(self.rnHandle).render_functions!=0; }
- (BOOL)areProgrammableSamplePositionsSupported { return rn_m2v_device_caps(self.rnHandle).positions!=0; }
- (void)getDefaultSamplePositions:(MTLSamplePosition *)out count:(NSUInteger)n {
    float xy[8][2];
    if (!out || !n || n>8) { rn_invalid(@"invalid sample location output");return; }
    if (!self.rnHandle && n==1) { out[0]=MTLSamplePositionMake(0.5,0.5);return; }
    if (rn_m2v_sample_positions(self.rnHandle,n,xy)) { rn_invalid(@"unsupported sample count");return; }
    for (NSUInteger i=0;i<n;i++) out[i]=MTLSamplePositionMake(xy[i][0],xy[i][1]);
}
- (BOOL)supportsPlacementSparse { return NO; }
- (BOOL)supportsCounterSampling:(MTLCounterSamplingPoint)point { return NO; }
- (NSArray *)counterSets { return @[]; }
- (id)newCounterSampleBufferWithDescriptor:(MTLCounterSampleBufferDescriptor *)d error:(NSError **)error {
    return rn_pipeline_error(error,@"counter sampling unavailable");
}
- (BOOL)supportsPrimitiveMotionBlur { return NO; }
- (BOOL)supportsRasterizationRateMapWithLayerCount:(NSUInteger)layers { return NO; }
- (BOOL)supportsDynamicLibraries { return NO; }
- (BOOL)supportsRenderDynamicLibraries { return NO; }

- (BOOL)supportsFamily:(MTLGPUFamily)family {
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_VCN)
    // The Chromium Metal backend uses the Mac family profile, not the Apple
    // tiled-GPU families. Keep the existing compositor capability selection.
    extern BOOL rn_m2v_chrome_client(void);
    if (rn_m2v_chrome_client() && self.rnHandle && !self.hasUnifiedMemory &&
        self.maxThreadgroupMemoryLength >= 32768 && self.readWriteTextureSupport >= MTLReadWriteTextureTier2)
        return family == MTLGPUFamilyMac1 || family == MTLGPUFamilyMac2;
#else
    (void)family;
#endif
    return NO;
}
#include "device_boundaries.inc"
#include "mesh_device.inc"
#include "indirect_device.inc"
- (id<MTLResidencySet>)newResidencySetWithDescriptor:(MTLResidencySetDescriptor *)desc error:(NSError **)error {
    if (!desc) return rn_pipeline_error(error,@"missing residency descriptor");
    RNM2VResidencySet *set=[RNM2VResidencySet new];
    set.device=(id)self; set.label=[desc.label copy];
    return set;
}
- (id<MTLArgumentEncoder>)newArgumentEncoderWithBufferBinding:(id<MTLBufferBinding>)binding {
    if (![binding isKindOfClass:RNBufferBinding.class]) return nil;
    RedNaviM2VFunction *source=((RNBufferBinding *)binding).source;
    return source.device==(id)self ? [source newArgumentEncoderWithBufferIndex:binding.index] : nil;
}
- (id<MTLArgumentEncoder>)newArgumentEncoderWithArguments:(NSArray<MTLArgumentDescriptor *> *)args {
    if (!args.count || args.count>UINT32_MAX) return nil;
    __attribute__((objc_precise_lifetime)) NSMutableData *data=[NSMutableData dataWithLength:args.count*sizeof(rn_m2v_arg)];
    rn_m2v_arg *raw=data.mutableBytes;
    for (NSUInteger i=0;i<args.count;i++) {
        MTLArgumentDescriptor *a=args[i];
        if (a.index>UINT32_MAX || a.arrayLength>UINT32_MAX || a.constantBlockAlignment>UINT32_MAX) return nil;
        raw[i]=(rn_m2v_arg){(uint32_t)a.dataType,(uint32_t)a.index,(uint32_t)a.arrayLength,(uint32_t)a.constantBlockAlignment};
    }
    return rn_arguments(self,rn_m2v_layout_desc(raw,args.count));
}
// Sparse heaps cannot be created on this runtime. Never inherit a nonzero
// page size from the platform driver for a resource we cannot map.
- (NSUInteger)sparseTileSizeInBytes { return 0; }
- (NSUInteger)sparseTileSizeInBytesForSparsePageSize:(MTLSparsePageSize)page { return 0; }
- (MTLSize)sparseTileSizeWithTextureType:(MTLTextureType)type pixelFormat:(MTLPixelFormat)format
    sampleCount:(NSUInteger)samples { return MTLSizeMake(0,0,0); }
- (MTLSize)sparseTileSizeWithTextureType:(MTLTextureType)type pixelFormat:(MTLPixelFormat)format
    sampleCount:(NSUInteger)samples sparsePageSize:(MTLSparsePageSize)page { return MTLSizeMake(0,0,0); }
- (BOOL)supportsTextureSampleCount:(NSUInteger)count {
    return self.rnHandle ? rn_m2v_device_samples(self.rnHandle, count) != 0 : count == 1;
}
- (BOOL)supportsSampleCount:(NSUInteger)count { return [self supportsTextureSampleCount:count]; }
- (NSUInteger)requiredLinearTextureBytesPerRowForDescriptor:(MTLTextureDescriptor *)desc {
    if (!desc || !desc.width || desc.width > UINT32_MAX || desc.pixelFormat > UINT32_MAX ||
        desc.sampleCount != 1) return 0;
    return rn_m2v_device_linear_row(self.rnHandle, (uint32_t)desc.pixelFormat, (uint32_t)desc.width);
}
- (NSUInteger)minimumLinearTextureAlignmentForPixelFormat:(MTLPixelFormat)format {
    uint64_t align = self.rnHandle ? rn_m2v_device_min_linear_align(self.rnHandle, (uint32_t)format) : 0;
    return align ? (NSUInteger)align : 256;
}
// Core Image uses both values as divisors before asking us to import
// the surface. The inherited Metal feature table can return zero here.
// Both access modes use the packed IOSurface import path. Core Animation
// allocates rows using the system IOSurface alignment. The stricter linear
// MTLBuffer pitch applies only to the separate buffer-backed texture path.
- (NSUInteger)iosurfaceTextureAlignmentBytes {
#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
    // SimMetalHost validates existing CGImage rows before calling our import.
    // Packed BGRA rows can be just 0x44 or 0x248 bytes. The copy-backed
    // texture path accepts complete texels and retains the actual row pitch.
    // Do not apply the host allocation preference to those guest surfaces.
    if (rn_sim_metal_host()) return 4;
#endif
    return IOSurfaceGetPropertyAlignment(kIOSurfaceBytesPerRow) ?: 64;
}
- (NSUInteger)iosurfaceReadOnlyTextureAlignmentBytes {
    return [self iosurfaceTextureAlignmentBytes];
}
- (NSUInteger)minimumTextureBufferAlignmentForPixelFormat:(MTLPixelFormat)format {
    uint64_t align = self.rnHandle ? rn_m2v_device_min_texbuf_align(self.rnHandle, (uint32_t)format) : 0;
    return align ? (NSUInteger)align : 256;
}
- (id)newCommandQueue { return [self newCommandQueueWithMaxCommandBufferCount:64]; }
- (id)newCommandQueueWithDescriptor:(MTLCommandQueueDescriptor *)desc {
    if (desc.logState) return nil;
    return [self newCommandQueueWithMaxCommandBufferCount:desc.maxCommandBufferCount ?: 64];
}
- (id)newCommandQueueWithMaxCommandBufferCount:(NSUInteger)count {
    if (!count || count > UINT32_MAX) return nil;
#ifdef RN_M2V_FX314
    if (RNM2VFXActive(self)) return RNM2VFXNewQueue(self, count);
#endif
    rn_m2v_queue *q = NULL;
    if (rn_m2v_queue_with_limit(self.rnHandle, count, &q, g_err, sizeof(g_err))) return nil;
    RedNaviM2VQueue *queue = [RedNaviM2VQueue new];
    queue.handle = q;
    queue.maxCommandBufferCount = count;
    queue.device = self;
    return queue;
}
- (id)newBufferWithLength:(NSUInteger)length options:(MTLResourceOptions)options {
    rn_m2v_buffer *buf = NULL;
    uint32_t storage = (uint32_t)((options & MTLResourceStorageModeMask) >> MTLResourceStorageModeShift);
    if (rn_m2v_buffer_new_with_storage(self.rnHandle, length, storage, &buf, g_err, sizeof(g_err))) return nil;
    RedNaviM2VBuffer *out = [RedNaviM2VBuffer new];
    out.device = self;
    out.handle = buf;
    out.length = length;
    rn_apply_buffer_options(out, options);
    return out;
}
- (id)newBufferWithBytes:(const void *)bytes length:(NSUInteger)length options:(MTLResourceOptions)options {
    if (!bytes) return nil;
    rn_m2v_buffer *buf = NULL;
    if (rn_m2v_buffer_new(self.rnHandle, length, &buf, g_err, sizeof(g_err))) return nil;
    void *dst = rn_m2v_buffer_contents(buf);
    if (!dst) { rn_m2v_buffer_release(buf); return nil; }
    memcpy(dst, bytes, length);
    RedNaviM2VBuffer *out = [RedNaviM2VBuffer new];
    out.device = self;
    out.handle = buf;
    out.length = length;
    rn_apply_buffer_options(out, options);
    return out;
}
- (id)newBufferWithBytesNoCopy:(void *)pointer length:(NSUInteger)length options:(MTLResourceOptions)options deallocator:(void (^)(void *, NSUInteger))deallocator {
    if (!self.rnHandle || !pointer || !length) return nil;
    rn_m2v_buffer *buf = NULL;
    size_t importLen = rn_page_aligned_import_len(pointer, length);
    size_t page = (size_t)vm_page_size;
    if (!page) page = 4096;
    BOOL canZeroCopy = (((uintptr_t)pointer % page) == 0 && (importLen % page) == 0 &&
                        rn_host_range_writable(pointer, importLen));
    if (canZeroCopy) {
        RNM2VDeallocGuard *guard = [RNM2VDeallocGuard new];
        guard.pointer = pointer;
        guard.length = length;
        guard.deallocator = deallocator;
        if (!rn_m2v_buffer_from_host_owned(self.rnHandle, pointer, importLen, (__bridge_retained void *)guard, release_objc, &buf, g_err, sizeof(g_err))) {
            guard.armed = YES;
            RedNaviM2VBuffer *out = [RedNaviM2VBuffer new];
            out.device = self;
            out.handle = buf;
            out.length = length;
            rn_apply_buffer_options(out, options);
            return out;
        }
    }
    // Read-only shared memory (e.g. CoreAnimation r--/r-- SM=SHM) or unaligned
    // host ranges cannot be pinned InOut via USERPTR; fall back to a Shared
    // buffer copy while still honoring the caller's deallocator on release.
    if (rn_m2v_buffer_new(self.rnHandle, length, &buf, g_err, sizeof(g_err))) {
        os_log_error(rn_log(), "rn-m2v newBufferWithBytesNoCopy fallback failed (len=%lu import=%zu rw=%d): %{public}s",
                     (unsigned long)length, importLen, (int)canZeroCopy, g_err);
        return nil;
    }
    void *dst = rn_m2v_buffer_contents(buf);
    if (!dst) {
        rn_m2v_buffer_release(buf);
        os_log_error(rn_log(), "rn-m2v newBufferWithBytesNoCopy fallback missing contents (len=%lu)", (unsigned long)length);
        return nil;
    }
    memcpy(dst, pointer, length);
    RNM2VDeallocGuard *fallbackGuard = [RNM2VDeallocGuard new];
    fallbackGuard.pointer = pointer;
    fallbackGuard.length = length;
    fallbackGuard.deallocator = deallocator;
    fallbackGuard.armed = YES;
    RedNaviM2VBuffer *out = [RedNaviM2VBuffer new];
    out.device = self;
    out.handle = buf;
    out.length = length;
    out.deallocGuard = fallbackGuard;
    rn_apply_buffer_options(out, options);
    return out;
}
- (id)newBufferWithIOSurface:(IOSurfaceRef)surface {
    if (!surface) return nil;
    if (IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL) != kIOReturnSuccess) return nil;
    void *base = IOSurfaceGetBaseAddress(surface);
    size_t len = IOSurfaceGetAllocSize(surface);
    if (IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL) != kIOReturnSuccess || !base || !len) return nil;
    size_t importLen = rn_page_aligned_import_len(base, len);
    rn_m2v_buffer *buf = NULL;
    if (rn_m2v_buffer_from_host_owned(self.rnHandle, base, importLen, (void *)CFRetain(surface), release_surface, &buf, g_err, sizeof(g_err))) {
        if (self.rnHandle) os_log_error(rn_log(), "rn-m2v newBufferWithIOSurface failed (alloc=%zu import=%zu): %{public}s", len, importLen, g_err);
        return nil;
    }
    RedNaviM2VBuffer *out = [RedNaviM2VBuffer new];
    out.device = self;
    out.handle = buf;
    out.length = len;
    out.iosurface = surface;
    return out;
}
- (id)newBufferWithDescriptor:(id)descriptor {
    if (!descriptor) return nil;
    SEL ioSel = sel_registerName("iosurface");
    if ([descriptor respondsToSelector:ioSel]) {
        IOSurfaceRef surface = ((IOSurfaceRef (*)(id, SEL))objc_msgSend)(descriptor, ioSel);
        if (surface) return [self newBufferWithIOSurface:surface];
    }
    NSUInteger length = [descriptor respondsToSelector:@selector(length)]
        ? ((NSUInteger (*)(id, SEL))objc_msgSend)(descriptor, @selector(length)) : 0;
    MTLResourceOptions options = [descriptor respondsToSelector:@selector(resourceOptions)]
        ? ((MTLResourceOptions (*)(id, SEL))objc_msgSend)(descriptor, @selector(resourceOptions)) : MTLResourceStorageModeShared;
    void *contents = [descriptor respondsToSelector:@selector(contents)]
        ? ((void *(*)(id, SEL))objc_msgSend)(descriptor, @selector(contents)) : NULL;
    BOOL noCopy = [descriptor respondsToSelector:sel_registerName("noCopy")]
        ? ((BOOL (*)(id, SEL))objc_msgSend)(descriptor, sel_registerName("noCopy")) : NO;
    void (^deallocator)(void *, NSUInteger) = [descriptor respondsToSelector:sel_registerName("deallocator")]
        ? ((void (^(*)(id, SEL))(void *, NSUInteger))objc_msgSend)(descriptor, sel_registerName("deallocator")) : nil;
    if (contents && noCopy) return [self newBufferWithBytesNoCopy:contents length:length options:options deallocator:deallocator];
    if (contents) return [self newBufferWithBytes:contents length:length options:options];
    return [self newBufferWithLength:length options:options];
}
- (id)newLibraryWithSource:(NSString *)source options:(MTLCompileOptions *)options error:(NSError **)error {
    if (!source) {
        if (error) *error = [NSError errorWithDomain:MTLLibraryErrorDomain code:MTLLibraryErrorCompileFailure
                                          userInfo:@{NSLocalizedDescriptionKey: @"empty shader source"}];
        return nil;
    }
    Class mtlDev = objc_getClass("_MTLDevice");
    if (mtlDev && [self isKindOfClass:mtlDev]) {
        IMP imp = class_getMethodImplementation(mtlDev, @selector(newLibraryWithSource:options:error:));
        if (imp) {
            typedef id __attribute__((ns_returns_retained)) (*CompileFn)(id, SEL, NSString *, MTLCompileOptions *, NSError **);
            NSError *compileErr = nil;
            id compiled = ((CompileFn)imp)(self, @selector(newLibraryWithSource:options:error:), source, options, &compileErr);
            if (!compiled) {
                if (error) *error = compileErr;
                return nil;
            }
            dispatch_data_t data = rn_compiler_bytes(compiled);
            if (data) return [self newLibraryWithData:data error:error];
        }
    }
    if (error) *error = [NSError errorWithDomain:MTLLibraryErrorDomain code:MTLLibraryErrorUnsupported
                                      userInfo:@{NSLocalizedDescriptionKey: @"runtime MSL compilation unsupported"}];
    return nil;
}
- (void)newLibraryWithSource:(NSString *)source options:(MTLCompileOptions *)options completionHandler:(MTLNewLibraryCompletionHandler)completionHandler {
    if (!completionHandler) return;
    Class mtlDev = objc_getClass("_MTLDevice");
    if (mtlDev && [self isKindOfClass:mtlDev]) {
        NSString *srcCopy = [source copy];
        MTLCompileOptions *optCopy = [options copy];
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ @autoreleasepool {
            NSError *error = nil;
            id lib = [self newLibraryWithSource:srcCopy options:optCopy error:&error];
            completionHandler(lib, error);
        }});
        return;
    }
    NSError *error = nil;
    id lib = [self newLibraryWithSource:source options:options error:&error];
    completionHandler(lib, error);
}
- (id)newLibraryWithFile:(NSString *)path error:(NSError **)error {
    NSData *bytes = [NSData dataWithContentsOfFile:path];
    if (!bytes) {
        if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey: @"library file missing"}];
        return nil;
    }
    dispatch_data_t data = dispatch_data_create(bytes.bytes, bytes.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    return [self newLibraryWithData:data error:error];
}
- (id)newLibraryWithURL:(NSURL *)url error:(NSError **)error {
    return [self newLibraryWithFile:url.path error:error];
}
- (id)newLibraryWithData:(dispatch_data_t)data error:(NSError **)error {
    const void *bytes = NULL;
    size_t len = 0;
    __attribute__((objc_precise_lifetime)) dispatch_data_t mapped = dispatch_data_create_map(data, &bytes, &len);
    rn_m2v_library *lib = NULL;
    int rc = rn_m2v_library_new(bytes, len, &lib, g_err, sizeof(g_err));
    (void)mapped;
    if (rc) {
        if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey: @(g_err)}];
        return nil;
    }
    RedNaviM2VLibrary *out = [RedNaviM2VLibrary new];
    // Retain immutable bytes only for potential stitching inputs. Other
    // libraries (including compiled compute kernels) need no second image.
    if (rn_m2v_library_has_visible(lib)) out.stitchData = mapped;
    out.device = (id)self;
    out.handle = lib;
    return out;
}
- (id)newDefaultLibrary {
    return [self newDefaultLibraryWithBundle:[NSBundle mainBundle] error:NULL];
}
- (id)newDefaultLibraryWithBundle:(NSBundle *)bundle error:(NSError **)error {
    NSString *path = [bundle pathForResource:@"default" ofType:@"metallib"];
    return path ? [self newLibraryWithFile:path error:error] : nil;
}
- (id)newComputePipelineStateWithFunction:(id)function error:(NSError **)error {
    return [self rnCompute:function descriptor:nil reflection:NULL error:error];
}
- (id)rnCompute:(id)function descriptor:(MTLComputePipelineDescriptor *)d reflection:(MTLAutoreleasedComputePipelineReflection *)reflection error:(NSError **)error {
    if (reflection) *reflection=nil;
    RedNaviM2VFunction *fn = function;
    if (![fn isKindOfClass:RedNaviM2VFunction.class]) {
        if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey: @"invalid compute function"}];
        return nil;
    }
    rn_m2v_compute *state = NULL;
    rn_m2v_constant values[128];
    uint32_t count = pack_constants(fn.constants, values, 128);
    rn_m2v_kernel k = {0};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep = [NSMutableArray array];
    if (d) {
        if (d.maxTotalThreadsPerThreadgroup > UINT32_MAX || !rn_dims(d.requiredThreadsPerThreadgroup, k.required) ||
            !rn_pack_links(d.linkedFunctions, &k.links, keep))
            return rn_pipeline_error(error, @"invalid compute configuration or linked functions");
        k.indirect = d.supportIndirectCommandBuffers;
        k.max_threads = (uint32_t)d.maxTotalThreadsPerThreadgroup;
        k.multiple = d.threadGroupSizeIsMultipleOfThreadExecutionWidth;
        k.add_binary = d.supportAddingBinaryFunctions;
    }
    __attribute__((objc_precise_lifetime)) NSArray *lanes=reflection ? rn_sink(&k.reflection) : nil;
    if (rn_m2v_compute_configured(self.rnHandle, fn.library.handle, fn.functionName.UTF8String, values, count, &k, &state, g_err, sizeof(g_err))) {
        if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey: @(g_err)}];
        return nil;
    }
    RedNaviM2VComputeState *out = [RedNaviM2VComputeState new];
    out.device = self;
    out.handle = state;
    if (reflection) {
        RNComputeReflection *r=[RNComputeReflection new];
        r.inputs=rn_bindings(lanes[0],fn);
        *reflection=r;
    }
    out.label = d.label ?: fn.label;
    out.linked = @{@0:rn_callable(d.linkedFunctions)};
    return out;
}
- (id)newComputePipelineStateWithFunction:(id<MTLFunction>)computeFunction options:(MTLPipelineOption)options reflection:(MTLAutoreleasedComputePipelineReflection *)reflection error:(NSError **)error {
    if (reflection) *reflection=nil;
    return [self rnCompute:computeFunction descriptor:nil reflection:(options & (MTLPipelineOptionBindingInfo | MTLPipelineOptionBufferTypeInfo)) ? reflection : NULL error:error];
}
- (id)newComputePipelineStateWithDescriptor:(MTLComputePipelineDescriptor *)descriptor error:(NSError **)error {
    RedNaviM2VComputeState *out = [self rnCompute:descriptor.computeFunction descriptor:descriptor reflection:NULL error:error];
    if (out && descriptor.label) out.label = descriptor.label;
    return out;
}
- (id)newComputePipelineStateWithDescriptor:(MTLComputePipelineDescriptor *)descriptor options:(MTLPipelineOption)options reflection:(MTLAutoreleasedComputePipelineReflection *)reflection error:(NSError **)error {
    if (reflection) *reflection=nil;
    return [self rnCompute:descriptor.computeFunction descriptor:descriptor reflection:(options & (MTLPipelineOptionBindingInfo | MTLPipelineOptionBufferTypeInfo)) ? reflection : NULL error:error];
}
- (void)newComputePipelineStateWithFunction:(id<MTLFunction>)computeFunction completionHandler:(MTLNewComputePipelineStateCompletionHandler)completionHandler {
    NSError *error = nil;
    id state = [self newComputePipelineStateWithFunction:computeFunction error:&error];
    if (completionHandler) completionHandler(state, error);
}
- (void)newComputePipelineStateWithFunction:(id<MTLFunction>)computeFunction options:(MTLPipelineOption)options completionHandler:(MTLNewComputePipelineStateWithReflectionCompletionHandler)completionHandler {
    NSError *error = nil;
    MTLComputePipelineReflection *reflection=nil;
    id state = [self newComputePipelineStateWithFunction:computeFunction options:options reflection:&reflection error:&error];
    if (completionHandler) completionHandler(state, reflection, error);
}
- (void)newComputePipelineStateWithDescriptor:(MTLComputePipelineDescriptor *)descriptor options:(MTLPipelineOption)options completionHandler:(MTLNewComputePipelineStateWithReflectionCompletionHandler)completionHandler {
    NSError *error = nil;
    MTLComputePipelineReflection *reflection=nil;
    id state = [self newComputePipelineStateWithDescriptor:descriptor options:options reflection:&reflection error:&error];
    if (completionHandler) completionHandler(state, reflection, error);
}
- (id)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)desc error:(NSError **)error {
    return rn_m2v_make_render_pipeline(self.rnHandle, desc, NULL, error);
}
- (id)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)desc options:(MTLPipelineOption)options reflection:(MTLAutoreleasedRenderPipelineReflection *)reflection error:(NSError **)error {
    if (reflection) *reflection=nil;
    return rn_m2v_make_render_pipeline(self.rnHandle,desc,(options & (MTLPipelineOptionBindingInfo | MTLPipelineOptionBufferTypeInfo)) ? reflection : NULL,error);
}
- (void)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)desc completionHandler:(MTLNewRenderPipelineStateCompletionHandler)handler {
    NSError *error = nil;
    id state = [self newRenderPipelineStateWithDescriptor:desc error:&error];
    if (handler) handler(state, error);
}
- (void)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)desc options:(MTLPipelineOption)options completionHandler:(MTLNewRenderPipelineStateWithReflectionCompletionHandler)handler {
    NSError *error = nil;
    MTLRenderPipelineReflection *reflection=nil;
    id state = [self newRenderPipelineStateWithDescriptor:desc options:options reflection:&reflection error:&error];
    if (handler) handler(state, reflection, error);
}
- (id)newTextureWithDescriptor:(MTLTextureDescriptor *)desc {
    rn_m2v_texture_desc raw;
    if (!pack_texture_desc(desc, &raw)) return nil;
    rn_m2v_texture *tex = NULL;
    if (rn_m2v_texture_new_desc(self.rnHandle, &raw, &tex, g_err, sizeof(g_err))) {
        if (self.rnHandle) {
            os_log_error(rn_log(), "rn-m2v newTextureWithDescriptor failed (%lux%lux%lu fmt=%lu type=%lu usage=0x%lx): %{public}s",
                         (unsigned long)desc.width, (unsigned long)desc.height, (unsigned long)desc.depth,
                         (unsigned long)desc.pixelFormat, (unsigned long)desc.textureType,
                         (unsigned long)desc.usage, g_err);
        }
        return nil;
    }
    RedNaviM2VTexture *out = [RedNaviM2VTexture new];
    rn_populate_texture(out, self, tex, desc);
    return out;
}
- (id)newTextureWithDescriptor:(MTLTextureDescriptor *)desc iosurface:(IOSurfaceRef)surface plane:(NSUInteger)plane {
    rn_m2v_texture_desc raw;
    if (!surface || !pack_texture_desc(desc, &raw)) return nil;
    size_t planes = IOSurfaceGetPlaneCount(surface);
    size_t sw = 0, sh = 0;
    if (planes == 0) {
        if (plane != 0) return nil;
        sw = IOSurfaceGetWidth(surface);
        sh = IOSurfaceGetHeight(surface);
    } else {
        if (plane >= planes) return nil;
        sw = IOSurfaceGetWidthOfPlane(surface, plane);
        sh = IOSurfaceGetHeightOfPlane(surface, plane);
    }
    if (desc.width > sw || desc.height > sh) {
        os_log_error(rn_log(), "rn-m2v iosurface dimensions mismatch (desc=%lux%lu surface=%zux%zu plane=%lu)",
                     (unsigned long)desc.width, (unsigned long)desc.height, sw, sh, (unsigned long)plane);
        return nil;
    }
    if (IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL) != kIOReturnSuccess) return nil;
    void *rootBase = IOSurfaceGetBaseAddress(surface);
    size_t totalAlloc = IOSurfaceGetAllocSize(surface);
    rn_m2v_x420_layout layout;
    bool x420 = planes == 2 && rn_x420_layout(surface, rootBase, &layout);
    void *planeBase = planes ? IOSurfaceGetBaseAddressOfPlane(surface, plane) : rootBase;
    uint64_t pitch = planes ? IOSurfaceGetBytesPerRowOfPlane(surface, plane) : IOSurfaceGetBytesPerRow(surface);
    IOReturn unlock = IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL);
    if (unlock != kIOReturnSuccess || !rootBase || !planeBase || !pitch ||
        (uintptr_t)planeBase < (uintptr_t)rootBase) return nil;
    uint64_t offset = (uint64_t)((uintptr_t)planeBase - (uintptr_t)rootBase);
    if (offset >= totalAlloc) {
        os_log_error(rn_log(), "rn-m2v iosurface offset out of bounds (off=%llu alloc=%zu)", offset, totalAlloc);
        return nil;
    }
    size_t avail = totalAlloc - (size_t)offset;
    uint64_t rowBytes = rn_row_bytes(desc.pixelFormat, desc.width);
    uint64_t blockRows = rn_block_rows(desc.pixelFormat, desc.height);
    uint64_t lastRowOff = 0;
    if (blockRows > 1) {
        if ((blockRows - 1) > avail / pitch) {
            os_log_error(rn_log(), "rn-m2v iosurface height exceeds alloc (%lux%lu avail=%zu pitch=%llu)",
                         (unsigned long)desc.width, (unsigned long)desc.height, avail, pitch);
            return nil;
        }
        lastRowOff = (blockRows - 1) * pitch;
    }
    if (pitch < rowBytes || lastRowOff > avail || rowBytes > avail - lastRowOff) {
        os_log_error(rn_log(), "rn-m2v iosurface span exceeds alloc (%lux%lu fmt=%lu avail=%zu pitch=%llu)",
                     (unsigned long)desc.width, (unsigned long)desc.height, (unsigned long)desc.pixelFormat, avail, pitch);
        return nil;
    }
    size_t importLen = rn_page_aligned_import_len(rootBase, totalAlloc);
    rn_m2v_texture *tex = NULL;
    uint32_t sid = IOSurfaceGetID(surface);
    // Narrow menu-bar strips may be updated without a seed transition.
    // Each validated x420 plane has a separate device span. Other multi-plane
    // formats always use the shared path, as do non-compositor x420 clients.
    bool packed = !planes && sh > 96 && IOSurfaceGetBytesPerElement(surface) == 4;
    rn_read_seed readSeed = packed || x420 ? surface_seed : NULL;
    if (rn_m2v_texture_import_planes(self.rnHandle, sid, rootBase, importLen, &raw, offset, pitch,
                                     x420 ? &layout : NULL, (void *)CFRetain(surface), release_surface,
                                     surface_sole_owner, readSeed, &tex, g_err, sizeof(g_err))) {
        if (self.rnHandle) {
            os_log_error(rn_log(), "rn-m2v iosurface import failed (%lux%lu fmt=%lu usage=0x%lx plane=%lu alloc=%zu import=%zu off=%llu pitch=%llu): %{public}s",
                         (unsigned long)desc.width, (unsigned long)desc.height, (unsigned long)desc.pixelFormat,
                         (unsigned long)desc.usage, (unsigned long)plane, totalAlloc, importLen, offset, pitch, g_err);
        }
        return nil;
    }
    RedNaviM2VTexture *out = [RedNaviM2VTexture new];
    rn_populate_texture(out, self, tex, desc);
    out.iosurface = surface;
    out.iosurfacePlane = plane;
    return out;
}
- (id)newTextureWithBytesNoCopy:(void *)pointer length:(NSUInteger)length descriptor:(MTLTextureDescriptor *)desc deallocator:(void (^)(void *, NSUInteger))deallocator {
    rn_m2v_texture_desc raw;
    if (!self.rnHandle || !pointer || !length || !pack_texture_desc(desc, &raw)) return nil;
    size_t importLen = rn_page_aligned_import_len(pointer, length);
    size_t page = (size_t)vm_page_size;
    if (!page) page = 4096;
    BOOL canZeroCopy = (((uintptr_t)pointer % page) == 0 && (importLen % page) == 0 &&
                        rn_host_range_writable(pointer, importLen));
    rn_m2v_texture *tex = NULL;
    if (canZeroCopy) {
        RNM2VDeallocGuard *guard = [RNM2VDeallocGuard new];
        guard.pointer = pointer;
        guard.length = length;
        guard.deallocator = deallocator;
        if (!rn_m2v_texture_import_desc(self.rnHandle, pointer, importLen, &raw, 0, 0,
                                        (__bridge_retained void *)guard, release_objc, &tex, g_err, sizeof(g_err))) {
            guard.armed = YES;
            RedNaviM2VTexture *out = [RedNaviM2VTexture new];
            rn_populate_texture(out, self, tex, desc);
            return out;
        }
    }
    uint64_t rowBytes = rn_row_bytes(desc.pixelFormat, desc.width);
    uint64_t blockRows = rn_block_rows(desc.pixelFormat, desc.height);
    if (!rowBytes || !blockRows || blockRows > UINT64_MAX / rowBytes) return nil;
    uint64_t imageBytes = rowBytes * blockRows;
    uint64_t depth = desc.depth ?: 1;
    uint64_t slices = desc.arrayLength ?: 1;
    if (depth > UINT64_MAX / imageBytes) return nil;
    uint64_t sliceBytes = imageBytes * depth;
    if (slices > UINT64_MAX / sliceBytes || sliceBytes * slices > (uint64_t)length) {
        os_log_error(rn_log(), "rn-m2v newTextureWithBytesNoCopy fallback span exceeds length (%lux%lu len=%lu)",
                     (unsigned long)desc.width, (unsigned long)desc.height, (unsigned long)length);
        return nil;
    }
    raw.storage_mode = (uint32_t)MTLStorageModeShared;
    if (rn_m2v_texture_new_desc(self.rnHandle, &raw, &tex, g_err, sizeof(g_err))) {
        os_log_error(rn_log(), "rn-m2v newTextureWithBytesNoCopy fallback alloc failed (%lux%lu fmt=%lu len=%lu): %{public}s",
                     (unsigned long)desc.width, (unsigned long)desc.height, (unsigned long)desc.pixelFormat,
                     (unsigned long)length, g_err);
        return nil;
    }
    const uint8_t *src = (const uint8_t *)pointer;
    for (uint32_t s = 0; s < (uint32_t)slices; s++) {
        if (rn_m2v_texture_replace_ex(tex, src + (size_t)s * (size_t)sliceBytes, rowBytes, imageBytes,
                                      0, 0, 0, (uint32_t)desc.width, (uint32_t)desc.height, (uint32_t)depth,
                                      0, s, g_err, sizeof(g_err))) {
            rn_m2v_texture_release(tex);
            os_log_error(rn_log(), "rn-m2v newTextureWithBytesNoCopy fallback upload failed (%lux%lu fmt=%lu): %{public}s",
                         (unsigned long)desc.width, (unsigned long)desc.height, (unsigned long)desc.pixelFormat, g_err);
            return nil;
        }
    }
    RNM2VDeallocGuard *fallbackGuard = [RNM2VDeallocGuard new];
    fallbackGuard.pointer = pointer;
    fallbackGuard.length = length;
    fallbackGuard.deallocator = deallocator;
    fallbackGuard.armed = YES;
    RedNaviM2VTexture *out = [RedNaviM2VTexture new];
    rn_populate_texture(out, self, tex, desc);
    out.deallocGuard = fallbackGuard;
    return out;
}
- (id)newSamplerStateWithDescriptor:(MTLSamplerDescriptor *)desc {
    if (!desc) return nil;
    rn_m2v_sampler_desc raw;
    raw.min_filter = (uint32_t)desc.minFilter;
    raw.mag_filter = (uint32_t)desc.magFilter;
    raw.mip_filter = (uint32_t)desc.mipFilter;
    raw.s_address = (uint32_t)desc.sAddressMode;
    raw.t_address = (uint32_t)desc.tAddressMode;
    raw.r_address = (uint32_t)desc.rAddressMode;
    raw.border_color = (uint32_t)desc.borderColor;
    raw.normalized = desc.normalizedCoordinates ? 1 : 0;
    raw.lod_average = desc.lodAverage ? 1 : 0;
    raw.max_anisotropy = (uint32_t)(desc.maxAnisotropy ?: 1);
    raw.compare_function = (uint32_t)desc.compareFunction;
    raw.lod_min_clamp = desc.lodMinClamp;
    raw.lod_max_clamp = desc.lodMaxClamp;
    rn_m2v_sampler *sampler = NULL;
    if (rn_m2v_sampler_new_desc(self.rnHandle, &raw, &sampler, g_err, sizeof(g_err))) {
        if (self.rnHandle) os_log_error(rn_log(), "rn-m2v newSamplerStateWithDescriptor failed: %{public}s", g_err);
        return nil;
    }
    RedNaviM2VSampler *out = [RedNaviM2VSampler new];
    out.device = self;
    out.handle = sampler;
    out.label = desc.label;
    return out;
}
- (id)newHeapWithDescriptor:(MTLHeapDescriptor *)desc {
    if (!desc || !desc.size || (desc.type!=MTLHeapTypeAutomatic && desc.type!=MTLHeapTypePlacement)) return nil;
    rn_m2v_heap *h=rn_m2v_heap_new(self.rnHandle,desc.size,(uint32_t)desc.storageMode);
    if (!h) return nil;
    RedNaviM2VHeap *heap = [RedNaviM2VHeap new];
    heap.handle=h;
    heap.device = self;
    heap.size = desc.size;
    heap.storageMode = desc.storageMode;
    heap.cpuCacheMode = desc.cpuCacheMode;
    heap.hazardTrackingMode = desc.hazardTrackingMode;
    heap.type = desc.type;
    heap.protectionOptions = rn_desc_protection(desc);
    return heap;
}
- (MTLSizeAndAlign)heapBufferSizeAndAlignWithLength:(NSUInteger)length options:(MTLResourceOptions)options {
    if (self.rnHandle) {
        rn_m2v_fit fit=rn_m2v_heap_fit(self.rnHandle,length,options,NULL);
        return (MTLSizeAndAlign){fit.size,fit.align};
    }
    const NSUInteger align = 256;
    NSUInteger size = length < align ? align : ((length + align - 1) & ~(align - 1));
    return (MTLSizeAndAlign){ .size = size, .align = align };
}
- (MTLSizeAndAlign)heapTextureSizeAndAlignWithDescriptor:(MTLTextureDescriptor *)desc {
    if (self.rnHandle) {
        rn_m2v_texture_desc raw;
        if (!pack_texture_desc(desc,&raw)) return (MTLSizeAndAlign){0,0};
        rn_m2v_fit fit=rn_m2v_heap_fit(self.rnHandle,0,0,&raw);
        return (MTLSizeAndAlign){fit.size,fit.align};
    }
    const NSUInteger align = 4096;
    if (!desc || !desc.pixelFormat) return (MTLSizeAndAlign){ .size = 0, .align = align };
    NSUInteger faces = (desc.textureType == MTLTextureTypeCube || desc.textureType == MTLTextureTypeCubeArray) ? 6 : 1;
    NSUInteger slices = (desc.arrayLength ?: 1) * faces * (desc.sampleCount ?: 1);
    NSUInteger levels = desc.mipmapLevelCount ?: 1;
    NSUInteger total = 0;
    for (NSUInteger l = 0; l < levels; l++) {
        NSUInteger shift = l < 32 ? l : 31;
        NSUInteger w = (desc.width >> shift) ?: 1;
        NSUInteger h = (desc.height >> shift) ?: 1;
        NSUInteger d = (desc.depth >> shift) ?: 1;
        total += (NSUInteger)rn_row_bytes(desc.pixelFormat, w) * (NSUInteger)rn_block_rows(desc.pixelFormat, h) * d * slices;
    }
    NSUInteger size = total < align ? align : ((total + align - 1) & ~(align - 1));
    return (MTLSizeAndAlign){ .size = size, .align = align };
}
- (id)newVisibleFunctionTableWithDescriptor:(id)descriptor { (void)descriptor; return nil; }
- (id)newDepthStencilStateWithDescriptor:(MTLDepthStencilDescriptor *)desc {
    rn_m2v_depth_stencil_desc raw;
    raw.depth_compare = desc ? (uint32_t)desc.depthCompareFunction : (uint32_t)MTLCompareFunctionAlways;
    raw.depth_write = (desc && desc.isDepthWriteEnabled) ? 1 : 0;
    pack_stencil_desc(desc.frontFaceStencil, &raw.front);
    pack_stencil_desc(desc.backFaceStencil, &raw.back);
    rn_m2v_depth_stencil *state = NULL;
    if (rn_m2v_depth_stencil_new(self.rnHandle, &raw, &state, g_err, sizeof(g_err))) return nil;
    RedNaviM2VDepthStencilState *out = [RedNaviM2VDepthStencilState new];
    out.device = (id<MTLDevice>)self;
    out.handle = state;
    out.label = desc.label;
    return out;
}
- (id)newFence {
    RNM2VFence *f = [RNM2VFence new];
    f.device = (id)self;
    f.handle = rn_m2v_fence_new(self.rnHandle);
    return f.handle ? f : nil;
}
- (id)newEvent {
    RNM2VEvent *e = [RNM2VEvent new];
    e.device = (id)self;
    e.handle = rn_m2v_event_new(self.rnHandle, 0);
    return e.handle ? e : nil;
}
- (id)newSharedEventWithHandle:(MTLSharedEventHandle *)handle {
    (void)handle; // Never substitute a fresh, unsignalled event for a foreign one.
    return nil;
}
- (id)newSharedEvent {
    RNM2VSharedEvent *e = [RNM2VSharedEvent new];
    e.device = (id)self;
    e.handle = rn_m2v_event_new(self.rnHandle, 1);
    return e.handle ? e : nil;
}
@end

static void rn_adopt_spi(Class cls, const char *spiName) {
    Protocol *p = cls ? objc_getProtocol(spiName) : nil;
    if (p) class_addProtocol(cls, p);
}

// Apple frameworks (MPSCore's MPSCommandBufferImageCache, CoreImage, QuartzCore,
// SkyLight) check -conformsToProtocol: at runtime and reject or return nil when
// wrapper classes omit their MTL*/MTL*SPI protocols. Register them at load time
// to satisfy runtime conformance without tripping clang's protocol synthesis
// warnings across the full SDK surface.
__attribute__((constructor)) static void rn_register_metal_protocols(void) {
    class_addProtocol([RedNaviM2VDevice class], @protocol(MTLDevice));
    rn_adopt_spi([RedNaviM2VDevice class], "MTLDeviceSPI");

    class_addProtocol([RedNaviM2VQueue class], @protocol(MTLCommandQueue));
    rn_adopt_spi([RedNaviM2VQueue class], "MTLCommandQueueSPI");

    class_addProtocol([RedNaviM2VCommandBuffer class], @protocol(MTLCommandBuffer));
    rn_adopt_spi([RedNaviM2VCommandBuffer class], "MTLCommandBufferSPI");

    class_addProtocol([RedNaviM2VBuffer class], @protocol(MTLBuffer));
    class_addProtocol([RedNaviM2VBuffer class], @protocol(MTLResource));
    rn_adopt_spi([RedNaviM2VBuffer class], "MTLBufferSPI");
    rn_adopt_spi([RedNaviM2VBuffer class], "MTLResourceSPI");

    class_addProtocol([RedNaviM2VTexture class], @protocol(MTLTexture));
    class_addProtocol([RedNaviM2VTexture class], @protocol(MTLResource));
    rn_adopt_spi([RedNaviM2VTexture class], "MTLTextureSPI");
    rn_adopt_spi([RedNaviM2VTexture class], "MTLResourceSPI");

    class_addProtocol([RedNaviM2VSampler class], @protocol(MTLSamplerState));
    rn_adopt_spi([RedNaviM2VSampler class], "MTLSamplerStateSPI");

    class_addProtocol([RedNaviM2VHeap class], @protocol(MTLHeap));
    rn_adopt_spi([RedNaviM2VHeap class], "MTLHeapSPI");

    class_addProtocol([RedNaviM2VComputeState class], @protocol(MTLComputePipelineState));
    rn_adopt_spi([RedNaviM2VComputeState class], "MTLComputePipelineStateSPI");

    class_addProtocol([RedNaviM2VRenderState class], @protocol(MTLRenderPipelineState));
    rn_adopt_spi([RedNaviM2VRenderState class], "MTLRenderPipelineStateSPI");

    class_addProtocol([RedNaviM2VDepthStencilState class], @protocol(MTLDepthStencilState));
    rn_adopt_spi([RedNaviM2VDepthStencilState class], "MTLDepthStencilStateSPI");

    class_addProtocol([RNM2VEncoder class], @protocol(MTLCommandEncoder));
    rn_adopt_spi([RNM2VEncoder class], "MTLCommandEncoderSPI");

    class_addProtocol([RedNaviM2VComputeEncoder class], @protocol(MTLComputeCommandEncoder));
    rn_adopt_spi([RedNaviM2VComputeEncoder class], "MTLComputeCommandEncoderSPI");

    class_addProtocol([RedNaviM2VRenderEncoder class], @protocol(MTLRenderCommandEncoder));
    rn_adopt_spi([RedNaviM2VRenderEncoder class], "MTLRenderCommandEncoderSPI");

    class_addProtocol([RedNaviM2VBlitEncoder class], @protocol(MTLBlitCommandEncoder));
    rn_adopt_spi([RedNaviM2VBlitEncoder class], "MTLBlitCommandEncoderSPI");

    rn_adopt_spi([RedNaviM2VLibrary class], "MTLLibrarySPI");
    rn_adopt_spi([RedNaviM2VFunction class], "MTLFunctionSPI");
    rn_adopt_spi([RNM2VEvent class], "MTLEventSPI");
    rn_adopt_spi([RNM2VSharedEvent class], "MTLSharedEventSPI");
    class_addProtocol([RNM2VFence class], @protocol(MTLFence));
    rn_adopt_spi([RNM2VFence class], "MTLFenceSPI");
}
