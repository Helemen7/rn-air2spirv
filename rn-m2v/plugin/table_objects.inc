// Common public MTLResource behavior for indirect commands and visible function tables.
@interface RNM2VRecordStorage : NSObject <MTLResource>
@property(nonatomic,strong) id<MTLDevice> device;
@property(atomic,copy) NSString *label;
@property(nonatomic) NSUInteger allocatedSize;
@property(nonatomic) MTLResourceOptions resourceOptions;
@end
@implementation RNM2VRecordStorage
- (MTLCPUCacheMode)cpuCacheMode { return _resourceOptions & MTLResourceCPUCacheModeMask; }
- (MTLStorageMode)storageMode { return (_resourceOptions & MTLResourceStorageModeMask) >> MTLResourceStorageModeShift; }
- (MTLHazardTrackingMode)hazardTrackingMode {
    return ((_resourceOptions & MTLResourceHazardTrackingModeMask) >> MTLResourceHazardTrackingModeShift) ?: MTLHazardTrackingModeTracked;
}
- (id<MTLHeap>)heap { return nil; }
- (NSUInteger)heapOffset { return 0; }
- (BOOL)isAliasable { return NO; }
- (void)makeAliasable { rn_invalid(@"record storage is not a placement heap allocation"); }
- (kern_return_t)setOwnerWithIdentity:(task_id_token_t)token { return KERN_NOT_SUPPORTED; }
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state { return MTLPurgeableStateNonVolatile; }
@end

@interface RNM2VFunctionHandle : NSObject <MTLFunctionHandle>
@property(nonatomic,strong) id<MTLDevice> device;
@property(nonatomic,strong) NSString *name;
@property(nonatomic) MTLFunctionType functionType;
@property(nonatomic) rn_m2v_function_handle *handle;
@property(nonatomic,strong) id owner;
@property(nonatomic) NSUInteger stage;
@end
@implementation RNM2VFunctionHandle
- (void)dealloc { rn_m2v_function_free(_handle); }
- (MTLResourceID)gpuResourceID { return (MTLResourceID){rn_m2v_function_word(_handle)}; }
@end
@interface RNM2VTable : RNM2VRecordStorage <MTLVisibleFunctionTable>
@property(nonatomic) rn_m2v_table *handle;
@property(nonatomic,strong) id owner;
@property(nonatomic) NSUInteger stage;
@property(nonatomic) NSUInteger count;
@end
@implementation RNM2VTable
- (void)dealloc { rn_m2v_table_free(_handle); }
- (MTLResourceID)gpuResourceID { return (MTLResourceID){rn_m2v_table_id(_handle)}; }
- (void)setFunction:(id<MTLFunctionHandle>)function atIndex:(NSUInteger)i {
    RNM2VFunctionHandle *h = (id)function;
    if (i>=_count || (h && (![h isKindOfClass:RNM2VFunctionHandle.class] || h.owner!=_owner || h.stage!=_stage)) ||
        rn_m2v_table_put(_handle,h.handle,i)) rn_invalid(@"invalid function handle or table index");
}
- (void)setFunctions:(const id<MTLFunctionHandle> [])entries withRange:(NSRange)r {
    if (r.location>_count || r.length>_count-r.location || (!entries && r.length)) {
        rn_invalid(@"invalid function table range"); return;
    }
    for (NSUInteger j=0;j<r.length;j++) [self setFunction:entries[j] atIndex:r.location+j];
}
@end

static RNM2VFunctionHandle *rn_function(id owner, NSUInteger stage, id f) {
    if (![f isKindOfClass:RedNaviM2VFunction.class] || stage>UINT32_MAX) return nil;
    RedNaviM2VComputeState *c=stage ? nil : owner;
    RedNaviM2VRenderState *r=stage ? owner : nil;
    if ((stage && ![owner isKindOfClass:RedNaviM2VRenderState.class]) ||
        (!stage && ![owner isKindOfClass:RedNaviM2VComputeState.class])) return nil;
    rn_m2v_fn desc={0};
    __attribute__((objc_precise_lifetime)) NSMutableArray *keep=[NSMutableArray array];
    if (!rn_pack_fn(f,&desc,keep)) return nil;
    rn_m2v_function_handle *h=rn_m2v_linked_function(c.handle,r.handle,(uint32_t)stage,&desc);
    if (!h) return nil;
    RNM2VFunctionHandle *obj=[RNM2VFunctionHandle new];
    obj.owner=owner; obj.stage=stage; obj.handle=h; obj.device=[owner device];
    obj.name=[f name]; obj.functionType=[(RedNaviM2VFunction *)f functionType];
    return obj;
}
static RNM2VTable *rn_table(id owner, NSUInteger stage, MTLVisibleFunctionTableDescriptor *desc) {
    if (!desc || !desc.functionCount || desc.functionCount>UINT32_MAX ||
        (stage && stage!=MTLRenderStageVertex && stage!=MTLRenderStageFragment)) return nil;
    if ((stage && ![owner isKindOfClass:RedNaviM2VRenderState.class]) ||
        (!stage && ![owner isKindOfClass:RedNaviM2VComputeState.class])) return nil;
    RedNaviM2VComputeState *c=stage ? nil : owner;
    RedNaviM2VRenderState *r=stage ? owner : nil;
    rn_m2v_table *handle=rn_m2v_table_new(c.handle,r.handle,desc.functionCount);
    if (!handle) return nil;
    RNM2VTable *table=[RNM2VTable new];
    table.owner=owner; table.stage=stage; table.handle=handle; table.device=[owner device];
    table.count=desc.functionCount; table.allocatedSize=desc.functionCount*sizeof(uint32_t);
    return table;
}
static int rn_bind_table(RedNaviM2VCommandBuffer *cmd, id value, uint32_t stage, NSUInteger index) {
    RNM2VTable *t=value;
    if (t && (![t isKindOfClass:RNM2VTable.class] || t.stage!=stage || t.device!=cmd.queue.device)) {
        snprintf(g_err,sizeof(g_err),"foreign function table or stage mismatch"); return 1;
    }
    if (t) [cmd rnHold:t];
    return rn_m2v_bind_table(cmd.handle,stage,t.handle,index,g_err,sizeof(g_err));
}
