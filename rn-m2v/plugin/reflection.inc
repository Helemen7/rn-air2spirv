// Capture only the requested channel. Published objects retain no Rust pointers.
@interface RNMeta : NSObject
@property(nonatomic) rn_m2v_meta value;
@property(nonatomic,copy) NSString *name;
@property(nonatomic,copy) NSData *code;
@property(nonatomic,strong) NSMutableArray<RNMeta *> *items;
- (RNMeta *)child:(uint32_t)kind;
@end
@implementation RNMeta
- (RNMeta *)child:(uint32_t)kind {
    for (RNMeta *n in _items) if (n.value.kind==kind) return n;
    return nil;
}
@end
static void rn_meta_visit(void *context,const rn_m2v_meta *m,const uint8_t *bytes,size_t len) {
    RNMeta *root=(__bridge RNMeta *)context;
    for (uint32_t d=0;d<m->depth;d++) root=root.items.lastObject;
    RNMeta *n=[RNMeta new];
    n.value=*m;
    if (m->kind==RN_CODE) n.code=[NSData dataWithBytes:bytes length:len];
    else n.name=[[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
    if (!root.items) root.items=[NSMutableArray array];
    [root.items addObject:n];
}
static RNMeta *rn_metadata(RedNaviM2VFunction *f,uint32_t what) {
    rn_m2v_fn fn={0};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep=[NSMutableArray array];
    if (!f || !rn_pack_fn(f,&fn,keep)) return nil;
    RNMeta *root=[RNMeta new];
    if (rn_m2v_metadata(&fn,what,(__bridge void *)root,rn_meta_visit)) return nil;
    return root;
}

#define RN_META_CLASS(cls,base) \
@interface cls : base \
@property(nonatomic,strong) RNMeta *node; \
@end
RN_META_CLASS(RNVertexAttribute,MTLVertexAttribute)
RN_META_CLASS(RNStageAttribute,MTLAttribute)
#define RN_ATTRIBUTE(cls) \
@implementation cls \
- (NSString *)name { return _node.name; } \
- (NSUInteger)attributeIndex { return _node.value.index; } \
- (MTLDataType)attributeType { return _node.value.type; } \
- (BOOL)isActive { return (_node.value.flags & 1)!=0; } \
- (BOOL)isPatchData { return (_node.value.flags & 2)!=0; } \
- (BOOL)isPatchControlPointData { return (_node.value.flags & 4)!=0; } \
@end
RN_ATTRIBUTE(RNVertexAttribute)
RN_ATTRIBUTE(RNStageAttribute)
#undef RN_ATTRIBUTE
RN_META_CLASS(RNFunctionConstant,MTLFunctionConstant)
@implementation RNFunctionConstant
- (NSString *)name { return _node.name; }
- (NSUInteger)index { return _node.value.index; }
- (MTLDataType)type { return _node.value.type; }
- (BOOL)required { return _node.value.flags!=0; }
@end
static NSArray *rn_attrs(RNMeta *meta,uint32_t kind) {
    if (!([meta child:RN_PATCH].value.flags & (kind==RN_VERTEX_ATTR ? 1 : 2))) return nil;
    NSMutableArray *out=[NSMutableArray array];
    for (RNMeta *n in meta.items) if (n.value.kind==kind) {
        id a=kind==RN_VERTEX_ATTR ? (id)[RNVertexAttribute new] : (id)[RNStageAttribute new];
        [a setNode:n];[out addObject:a];
    }
    return [out copy];
}

RN_META_CLASS(RNStruct,MTLStructType)
RN_META_CLASS(RNMember,MTLStructMember)
RN_META_CLASS(RNArray,MTLArrayType)
RN_META_CLASS(RNPointer,MTLPointerType)
RN_META_CLASS(RNTextureRef,MTLTextureReferenceType)
#undef RN_META_CLASS
static id rn_type_node(RNMeta *n) {
    id obj;
    switch (n.value.kind) {
        case RN_STRUCT: obj=[RNStruct new];break;
        case RN_MEMBER: obj=[RNMember new];break;
        case RN_ARRAY: obj=[RNArray new];break;
        case RN_POINTER: obj=[RNPointer new];break;
        case RN_TEXTURE_REF: obj=[RNTextureRef new];break;
        default: return nil;
    }
    [obj setNode:n];return obj;
}
@implementation RNStruct
- (MTLDataType)dataType { return MTLDataTypeStruct; }
- (NSArray *)members {
    NSMutableArray *items=[NSMutableArray array];
    for (RNMeta *n in _node.items) [items addObject:rn_type_node(n)];
    return [items copy];
}
- (MTLStructMember *)memberByName:(NSString *)name {
    for (RNMeta *n in _node.items) if ([n.name isEqual:name]) return rn_type_node(n);
    return nil;
}
@end
@implementation RNMember
- (NSString *)name { return _node.name; }
- (NSUInteger)offset { return _node.value.size; }
- (NSUInteger)argumentIndex { return _node.value.index; }
- (MTLDataType)dataType { return _node.value.type; }
- (MTLStructType *)structType { return rn_type_node([_node child:RN_STRUCT]); }
- (MTLArrayType *)arrayType { return rn_type_node([_node child:RN_ARRAY]); }
- (MTLTextureReferenceType *)textureReferenceType { return rn_type_node([_node child:RN_TEXTURE_REF]); }
- (MTLPointerType *)pointerType { return rn_type_node([_node child:RN_POINTER]); }
- (MTLTensorReferenceType *)tensorReferenceType { return nil; }
@end
@implementation RNArray
- (MTLDataType)dataType { return MTLDataTypeArray; }
- (MTLDataType)elementType { return _node.value.type; }
- (NSUInteger)arrayLength { return _node.value.count; }
- (NSUInteger)stride { return _node.value.size; }
- (NSUInteger)argumentIndexStride { return _node.value.index; }
- (MTLStructType *)elementStructType { return rn_type_node([_node child:RN_STRUCT]); }
- (MTLArrayType *)elementArrayType { return rn_type_node([_node child:RN_ARRAY]); }
- (MTLTextureReferenceType *)elementTextureReferenceType { return rn_type_node([_node child:RN_TEXTURE_REF]); }
- (MTLPointerType *)elementPointerType { return rn_type_node([_node child:RN_POINTER]); }
- (MTLTensorReferenceType *)elementTensorReferenceType { return nil; }
@end
@implementation RNPointer
- (MTLDataType)dataType { return MTLDataTypePointer; }
- (MTLDataType)elementType { return _node.value.type; }
- (MTLBindingAccess)access { return _node.value.access; }
- (NSUInteger)alignment { return _node.value.alignment; }
- (NSUInteger)dataSize { return _node.value.size; }
- (BOOL)elementIsArgumentBuffer { return _node.value.flags!=0; }
- (MTLStructType *)elementStructType { return rn_type_node([_node child:RN_STRUCT]); }
- (MTLArrayType *)elementArrayType { return rn_type_node([_node child:RN_ARRAY]); }
@end
@implementation RNTextureRef
- (MTLDataType)dataType { return MTLDataTypeTexture; }
- (MTLTextureType)textureType { return _node.value.type; }
- (MTLDataType)textureDataType { return _node.value.data; }
- (MTLBindingAccess)access { return _node.value.access; }
- (BOOL)isDepthTexture { return _node.value.flags!=0; }
@end

@interface RNBinding : NSObject <MTLBinding>
@property(nonatomic,strong) RNMeta *node;
@property(nonatomic,strong) RedNaviM2VFunction *source;
@end
@implementation RNBinding
- (NSString *)name { return _node.name; }
- (NSUInteger)index { return _node.value.index; }
- (MTLBindingType)type { return _node.value.type; }
- (MTLBindingAccess)access { return _node.value.access; }
- (BOOL)isUsed { return (_node.value.flags&1)!=0; }
- (BOOL)isArgument { return (_node.value.flags&2)!=0; }
- (BOOL)isActive { return self.used; }
@end
@interface RNBufferBinding : RNBinding <MTLBufferBinding>
@end
@implementation RNBufferBinding
- (NSUInteger)bufferAlignment { return self.node.value.alignment; }
- (NSUInteger)bufferDataSize { return self.node.value.size; }
- (MTLDataType)bufferDataType { return self.node.value.data; }
- (MTLPointerType *)bufferPointerType { return rn_type_node([self.node child:RN_POINTER]); }
- (MTLStructType *)bufferStructType { return self.bufferPointerType.elementStructType; }
@end
@interface RNTextureBinding : RNBinding <MTLTextureBinding>
@end
@implementation RNTextureBinding
- (MTLTextureType)textureType { return self.node.value.size; }
- (MTLDataType)textureDataType { return self.node.value.data; }
- (BOOL)isDepthTexture { return (self.node.value.flags&4)!=0; }
- (NSUInteger)arrayLength { return self.node.value.count; }
@end
@interface RNThreadgroupBinding : RNBinding <MTLThreadgroupBinding>
@end
@implementation RNThreadgroupBinding
- (NSUInteger)threadgroupMemoryAlignment { return self.node.value.alignment; }
- (NSUInteger)threadgroupMemoryDataSize { return self.node.value.size; }
@end
@interface RNPayloadBinding : RNBinding <MTLObjectPayloadBinding>
@end
@implementation RNPayloadBinding
- (NSUInteger)objectPayloadAlignment { return self.node.value.alignment; }
- (NSUInteger)objectPayloadDataSize { return self.node.value.size; }
@end

@interface RNFunctionReflection : MTLFunctionReflection
@property(nonatomic,copy) NSArray *inputs;
@property(nonatomic,copy) NSString *annotation;
@end
@implementation RNFunctionReflection
- (NSArray *)bindings { return _inputs; }
- (NSString *)userAnnotation { return _annotation; }
@end
static NSArray *rn_bindings(RNMeta *meta,RedNaviM2VFunction *fn) {
    NSMutableArray *bindings=[NSMutableArray array];
    for (RNMeta *n in meta.items) {
        if (n.value.kind!=RN_BINDING) continue;
        RNBinding *b;
        switch (n.value.type) {
            case MTLBindingTypeBuffer: b=[RNBufferBinding new];break;
            case MTLBindingTypeTexture: b=[RNTextureBinding new];break;
            case MTLBindingTypeThreadgroupMemory: b=[RNThreadgroupBinding new];break;
            case MTLBindingTypeObjectPayload: b=[RNPayloadBinding new];break;
            default: b=[RNBinding new];
        }
        b.source=fn; b.node=n;
        [bindings addObject:b];
    }
    return [bindings copy];
}
static RNFunctionReflection *rn_reflection(RedNaviM2VFunction *fn) {
    RNMeta *meta=rn_metadata(fn,RN_BINDINGS);
    if (!meta) return nil;
    RNFunctionReflection *out=[RNFunctionReflection new];
    out.annotation=[meta child:RN_ANNOTATION].name;
    out.inputs=rn_bindings(meta,fn);
    return out;
}

static NSArray *rn_sink(rn_m2v_reflect *sink) {
    NSMutableArray *lanes=[NSMutableArray arrayWithCapacity:5];
    sink->callback=rn_meta_visit;
    for (NSUInteger i=0;i<5;i++) {
        RNMeta *node=[RNMeta new];
        [lanes addObject:node];
        sink->lanes[i]=(__bridge void *)node;
    }
    return lanes;
}
@interface RNComputeReflection : MTLComputePipelineReflection
@property(nonatomic,copy) NSArray *inputs;
@end
@implementation RNComputeReflection
- (NSArray *)bindings { return _inputs; }
- (NSArray *)arguments { return _inputs; }
@end
@interface RNRenderReflection : MTLRenderPipelineReflection
@property(nonatomic,copy) NSArray *inputs;
@end
@implementation RNRenderReflection
- (NSArray *)vertexBindings { return _inputs[0]; }
- (NSArray *)fragmentBindings { return _inputs[1]; }
- (NSArray *)tileBindings { return _inputs[2]; }
- (NSArray *)objectBindings { return _inputs[3]; }
- (NSArray *)meshBindings { return _inputs[4]; }
- (NSArray *)vertexArguments { return self.vertexBindings; }
- (NSArray *)fragmentArguments { return self.fragmentBindings; }
- (NSArray *)tileArguments { return self.tileBindings; }
@end

static RNRenderReflection *rn_render_info(NSArray *lanes,id vertex,id fragment,id object,id mesh) {
    RNRenderReflection *out=[RNRenderReflection new];
    out.inputs=@[rn_bindings(lanes[0],vertex),rn_bindings(lanes[1],fragment),rn_bindings(lanes[2],nil),
                 rn_bindings(lanes[3],object),rn_bindings(lanes[4],mesh)];
    return out;
}
