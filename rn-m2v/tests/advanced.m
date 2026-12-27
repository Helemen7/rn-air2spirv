// Exercise bridge semantics with ordinary host storage. No accelerator or ICD.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <sys/mman.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr,"advanced:%d: %s\n",__LINE__,#x); return 1; } } while (0)
#define INVALID(expr) do { BOOL failed=NO; @try { expr; } @catch (NSException *e) { \
    failed=[e.name isEqual:NSInvalidArgumentException]; } CHECK(failed); } while (0)

@interface NSObject (BridgeTesting)
- (void)setDevice:(id)device;
- (void)setCommands:(id)commands;
- (NSArray *)rnSets;
- (NSArray *)rnCommitted;
- (void)replaceRange:(NSRange)range from:(id)source start:(NSUInteger)start;
- (NSMutableDictionary *)states;
@end
@interface Storage : NSObject
@property(nonatomic,strong) id<MTLDevice> device;
@property(nonatomic) NSUInteger length;
@property(nonatomic) void *contents;
@property(nonatomic) uint64_t gpuAddress;
@property(nonatomic) MTLResourceID gpuResourceID;
@property(nonatomic) MTLStorageMode storageMode;
@property(nonatomic) NSRange modified;
@end
@implementation Storage
- (NSUInteger)allocatedSize { return _length; }
- (void)didModifyRange:(NSRange)r { _modified=r; }
@end

static MTLArgumentDescriptor *argument(MTLDataType type,NSUInteger index,NSUInteger n) {
    MTLArgumentDescriptor *d=[MTLArgumentDescriptor argumentDescriptor];
    d.dataType=type; d.index=index; d.arrayLength=n;
    return d;
}
static int arguments(id<MTLDevice> dev) {
    id<MTLArgumentEncoder> a=[dev newArgumentEncoderWithArguments:@[
        argument(MTLDataTypeUInt,2,1),argument(MTLDataTypeTexture,6,2),argument(MTLDataTypePointer,10,1)]];
    CHECK(a && a.device==dev && a.alignment==8 && a.encodedLength==32);
    uint64_t words[10]={0};
    Storage *s=[Storage new];
    s.device=dev; s.length=sizeof(words); s.contents=words; s.storageMode=MTLStorageModeManaged;
    s.gpuAddress=0x10000;
    s.gpuResourceID=(MTLResourceID){0xAA55};
    [a setArgumentBuffer:(id)s startOffset:8 arrayElement:1];
    uint32_t *constant=[a constantDataAtIndex:2];
    CHECK(constant==(void *)&words[5] && ![a constantDataAtIndex:3] && ![a constantDataAtIndex:6]);
    *constant=0x1234;
    const id<MTLTexture> textures[]={(id)s,nil};
    [a setTextures:textures withRange:NSMakeRange(6,2)];
    [a setBuffer:(id)s offset:16 atIndex:10];
    CHECK(words[4]==0 && words[5]==0x1234 && words[6]==0xAA55 && words[7]==0 && words[8]==0x10010 && words[9]==0);
    CHECK(NSEqualRanges(s.modified,NSMakeRange(64,8)));
    INVALID([a setBuffer:(id)s offset:0 atIndex:6]);
    INVALID([a setBuffer:(id)s offset:NSUIntegerMax atIndex:10]);
    CHECK(words[6]==0xAA55 && words[8]==0x10010);
    [a setBuffer:nil offset:0 atIndex:10];
    CHECK(!words[8]);
    INVALID([a setArgumentBuffer:(id)s startOffset:0 arrayElement:NSUIntegerMax]);
    CHECK(![a constantDataAtIndex:2]);
    INVALID([a setArgumentBuffer:(id)s offset:1]);
    INVALID([a setArgumentBuffer:(id)s offset:56]);
    s.device=[NSClassFromString(@"RedNaviM2VDevice") new];
    INVALID([a setArgumentBuffer:(id)s offset:0]);
    s.device=dev;
    s.contents=mmap(NULL,4096,PROT_READ,MAP_ANON|MAP_PRIVATE,-1,0);
    CHECK(s.contents!=MAP_FAILED);
    INVALID([a setArgumentBuffer:(id)s offset:0]);
    CHECK(!munmap(s.contents,4096));
    CHECK(![dev newArgumentEncoderWithArguments:@[]]);
    return 0;
}
static int residency(id<MTLDevice> dev) {
    MTLResidencySetDescriptor *d=[MTLResidencySetDescriptor new];
    d.label=@"working";
    id<MTLResidencySet> r=[dev newResidencySetWithDescriptor:d error:NULL];
    CHECK(r && r.device==dev && [r.label isEqual:@"working"]);
    Storage *s=[Storage new]; s.device=dev;s.length=55;
    id<MTLAllocation> resources[]={(id)s,(id)s};
    [r addAllocations:resources count:2];
    CHECK(r.allocationCount==1 && r.allocatedSize==0 && [r containsAllocation:(id)s]);
    [r commit]; [r requestResidency];
    CHECK(r.allocatedSize==55 && [[(id)r rnCommitted] containsObject:s]);
    [r removeAllAllocations];
    CHECK(!r.allocationCount && r.allocatedSize==55);
    [r endResidency]; [r commit];
    CHECK(!r.allocatedSize && ![(id)r rnCommitted].count);
    id<MTLCommandQueue> q=[NSClassFromString(@"RedNaviM2VQueue") new];
    [(id)q setDevice:dev];
    [q addResidencySet:r]; [q addResidencySet:r];
    CHECK([(id)q rnSets].count==1);
    [q removeResidencySet:r];
    CHECK(![(id)q rnSets].count);
    id other=[NSClassFromString(@"RedNaviM2VDevice") new];
    [(id)q setDevice:other]; s.device=other;
    INVALID([q addResidencySet:r]);
    INVALID([r addAllocation:(id)s]);
    return 0;
}
static int boundaries(id<MTLDevice> dev) {
    MTLSize z=[dev sparseTileSizeWithTextureType:MTLTextureType2D pixelFormat:MTLPixelFormatR8Unorm sampleCount:1];
    CHECK(!z.width && !z.height && !z.depth && !dev.sparseTileSizeInBytes);
    if (@available(macOS 26.4,*)) CHECK(!dev.supportsPlacementSparse);
    CHECK(!dev.supportsRaytracing && !dev.supportsRaytracingFromRender && !dev.counterSets.count);
    CHECK(![dev supportsFamily:MTLGPUFamilyMetal4]);
    MTLSamplePosition p={0};
    [dev getDefaultSamplePositions:&p count:1];
    CHECK(p.x==0.5f && p.y==0.5f);
    INVALID([dev getDefaultSamplePositions:&p count:3]);
    NSError *error=nil;
    CHECK(![dev newRenderPipelineStateWithTileDescriptor:[MTLTileRenderPipelineDescriptor new] options:0 reflection:NULL error:&error] && error);
    error=nil;
    CHECK(![dev newRenderPipelineStateWithMeshDescriptor:[MTLMeshRenderPipelineDescriptor new] options:0 reflection:NULL error:&error] && error);
    id<MTLCommandBuffer> cb=[NSClassFromString(@"RedNaviM2VCommandBuffer") new];
    id<MTLRenderCommandEncoder> enc=[NSClassFromString(@"RedNaviM2VRenderEncoder") new];
    [(id)enc setCommands:cb];
    [enc setVertexAmplificationCount:1 viewMappings:NULL];
    CHECK(!cb.error);
    [enc dispatchThreadsPerTile:MTLSizeMake(1,1,1)];
    CHECK([cb.error.localizedDescription containsString:@"tile"]);
    [cb commit]; [cb waitUntilCompleted];
    CHECK(cb.status==MTLCommandBufferStatusError);
    cb=[NSClassFromString(@"RedNaviM2VCommandBuffer") new];
    [(id)enc setCommands:cb];
    id<MTLTexture> texture=nil;
    [enc setMeshTextures:&texture withRange:(NSRange){NSUIntegerMax,1}];
    CHECK([cb.error.localizedDescription containsString:@"range"]);
    id<MTLIndirectCommandBuffer> icb=[NSClassFromString(@"RNM2VIndirectBuffer") new];
    NSMutableDictionary *states=[(id)icb states];
    states[@0]=@"a"; states[@1]=@"b"; states[@2]=@"c";
    [(id)icb replaceRange:NSMakeRange(1,2) from:icb start:0];
    CHECK([states[@1] isEqual:@"a"] && [states[@2] isEqual:@"b"]);
    [(id)icb replaceRange:NSMakeRange(0,2) from:nil start:0];
    CHECK(states.count==1 && [states[@2] isEqual:@"b"]);
    INVALID([icb indirectRenderCommandAtIndex:0]);
    INVALID([icb resetWithRange:NSMakeRange(0,1)]);
    id<MTLVisibleFunctionTable> table=[NSClassFromString(@"RNM2VTable") new];
    INVALID([table setFunction:nil atIndex:1]);
    return 0;
}
#include "device_checks.inc"
int main(int argc,char **argv) {
    @autoreleasepool {
        CHECK(argc==2 && [[NSBundle bundleWithPath:@(argv[1])] loadAndReturnError:NULL]);
        CHECK(!NSClassFromString(@"RedNaviMTLDevice"));
        id<MTLDevice> device=[NSClassFromString(@"RedNaviM2VDevice") new];
        CHECK(device && !arguments(device) && !residency(device) && !boundaries(device));
        CHECK(!device_boundaries(device) && !regions(device));
        puts("advanced: argument writes, residency snapshots, capability and rejection checks passed");
    }
    return 0;
}
