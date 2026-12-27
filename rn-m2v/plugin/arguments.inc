// Resource handles in argument buffers are ABI values, never Objective-C pointers.
@interface RNM2VArgumentEncoder : NSObject <MTLArgumentEncoder>
@property(nonatomic,strong) id<MTLDevice> device;
@property(atomic,copy) NSString *label;
@property(nonatomic) rn_m2v_layout *layout;
@property(nonatomic,strong) id<MTLBuffer> buffer;
@property(nonatomic) NSUInteger start;
@end

static RNM2VArgumentEncoder *rn_arguments(id device, rn_m2v_layout *layout) {
    if (!layout) return nil;
    RNM2VArgumentEncoder *obj = [RNM2VArgumentEncoder new];
    obj.layout = layout; obj.device = device;
    return obj;
}
static void rn_invalid(NSString *message) {
    [NSException raise:NSInvalidArgumentException format:@"rn-m2v %@", message];
}
@implementation RNM2VArgumentEncoder
- (void)dealloc { rn_m2v_layout_free(_layout); }
- (NSUInteger)encodedLength { return rn_m2v_layout_length(_layout); }
- (NSUInteger)alignment { return rn_m2v_layout_alignment(_layout); }
- (void)setArgumentBuffer:(id<MTLBuffer>)buffer offset:(NSUInteger)offset {
    [self setArgumentBuffer:buffer startOffset:offset arrayElement:0];
}
- (void)setArgumentBuffer:(id<MTLBuffer>)buffer startOffset:(NSUInteger)offset arrayElement:(NSUInteger)element {
    _buffer = nil;
    if (!buffer) return;
    NSUInteger n=self.encodedLength;
    if (!n || buffer.device != self.device || !buffer.contents || !self.alignment || offset % self.alignment ||
        offset > buffer.length || element >= (buffer.length-offset)/n) {
        rn_invalid(@"argument buffer is foreign, unmapped, misaligned or too short"); return;
    }
    NSUInteger start=offset+element*n;
    if (!rn_host_range_writable((uint8_t *)buffer.contents+start,n)) {
        rn_invalid(@"argument buffer storage is read-only"); return;
    }
    _buffer=buffer; _start=start;
}
- (void *)place:(NSUInteger)i kind:(uint32_t)kind {
    uint64_t off = rn_m2v_layout_offset(_layout,i,kind);
    if (!_buffer || off==UINT64_MAX || !_buffer.contents) return NULL;
    return (uint8_t *)_buffer.contents + _start + off;
}
- (void *)constantDataAtIndex:(NSUInteger)i { return [self place:i kind:RN_ARG_CONSTANT]; }
- (void)put:(uint64_t)value index:(NSUInteger)i kind:(uint32_t)kind {
    void *dst=[self place:i kind:kind];
    if (!dst) { rn_invalid(@"invalid argument slot or type"); return; }
    memcpy(dst,&value,sizeof(value));
    if (_buffer.storageMode == MTLStorageModeManaged)
        [_buffer didModifyRange:NSMakeRange((uint8_t *)dst-(uint8_t *)_buffer.contents,sizeof(value))];
}
- (id<MTLArgumentEncoder>)newArgumentEncoderForBufferAtIndex:(NSUInteger)i {
    return rn_arguments(_device,rn_m2v_layout_child(_layout,i));
}
- (void)setBuffer:(id<MTLBuffer>)b offset:(NSUInteger)o atIndex:(NSUInteger)i {
    if (b && (b.device!=self.device || o>b.length || !b.gpuAddress || o>UINT64_MAX-b.gpuAddress)) {
        rn_invalid(@"invalid argument buffer address"); return;
    }
    [self put:b ? b.gpuAddress+o : 0 index:i kind:RN_ARG_BUFFER];
}
- (void)setBuffers:(const id<MTLBuffer> [])b offsets:(const NSUInteger [])o withRange:(NSRange)r {
    if (r.length && (!b || !o || r.location>NSUIntegerMax-r.length)) { rn_invalid(@"invalid buffer argument range"); return; }
    for (NSUInteger j=0;j<r.length;j++) [self setBuffer:b[j] offset:o[j] atIndex:r.location+j];
}
#define RN_ARG_ARRAY(S,P) \
- (void)set##S##s:(const id<P> [])v withRange:(NSRange)r { \
    if (r.length && (!v || r.location>NSUIntegerMax-r.length)) { rn_invalid(@"invalid resource argument range");return; } \
    for (NSUInteger j=0;j<r.length;j++) [self set##S:v[j] atIndex:r.location+j]; \
}
#define RN_ARG_ID(S,P,K) \
- (void)set##S:(id<P>)v atIndex:(NSUInteger)i { \
    if (v && (v.device!=_device || !v.gpuResourceID._impl)) { rn_invalid(@"invalid argument resource ID");return; } \
    [self put:v ? v.gpuResourceID._impl : 0 index:i kind:K]; \
} \
RN_ARG_ARRAY(S,P)
RN_ARG_ID(Texture,MTLTexture,RN_ARG_TEXTURE)
RN_ARG_ID(SamplerState,MTLSamplerState,RN_ARG_SAMPLER)
RN_ARG_ID(IndirectCommandBuffer,MTLIndirectCommandBuffer,RN_ARG_INDIRECT)
RN_ARG_ID(VisibleFunctionTable,MTLVisibleFunctionTable,RN_ARG_TABLE)
#undef RN_ARG_ID
// Unsupported resource types have no compatible runtime address. Do not encode a zero ID.
- (void)setRenderPipelineState:(id<MTLRenderPipelineState>)v atIndex:(NSUInteger)i { rn_invalid(@"render pipeline ID unavailable"); }
- (void)setComputePipelineState:(id<MTLComputePipelineState>)v atIndex:(NSUInteger)i { rn_invalid(@"compute pipeline ID unavailable"); }
- (void)setIntersectionFunctionTable:(id<MTLIntersectionFunctionTable>)v atIndex:(NSUInteger)i { rn_invalid(@"intersection table unavailable"); }
- (void)setDepthStencilState:(id<MTLDepthStencilState>)v atIndex:(NSUInteger)i { rn_invalid(@"depth stencil ID unavailable"); }
- (void)setAccelerationStructure:(id<MTLAccelerationStructure>)v atIndex:(NSUInteger)i { rn_invalid(@"ray tracing unavailable"); }
RN_ARG_ARRAY(RenderPipelineState,MTLRenderPipelineState)
RN_ARG_ARRAY(ComputePipelineState,MTLComputePipelineState)
RN_ARG_ARRAY(IntersectionFunctionTable,MTLIntersectionFunctionTable)
RN_ARG_ARRAY(DepthStencilState,MTLDepthStencilState)
#undef RN_ARG_ARRAY
@end
