// Exercise every public direct and indirect encoder selector without a device.
// These tests verify failure containment, never draw or dispatch results.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>

@interface NSObject (RNEncoderTesting)
- (void)setCommands:(id<MTLCommandBuffer>)commands;
- (void)setParent:(id<MTLIndirectCommandBuffer>)parent;
- (void)setCompute:(BOOL)compute;
- (void)recordFailure:(NSString *)reason;
@end

#define CHECK(x) do { if (!(x)) { fprintf(stderr,"%s %s: %s\n",protocol.UTF8String,selector.UTF8String,#x); return 1; } } while (0)
// Queries, labels, zero-element ranges, nil fences and hints do not encode
// commands. Anything else must reject a missing runtime command on first use.
static BOOL passive(NSString *p, NSString *s) {
    if ([@[@"device",@"dispatchType",@"tileHeight",@"tileWidth",@"label",@"setLabel:",@"endEncoding",
           @"pushDebugGroup:",@"popDebugGroup",@"insertDebugSignpost:",@"setColorAttachmentMap:",
           @"setColorStoreActionOptions:atIndex:",@"setDepthStoreActionOptions:",@"setStencilStoreActionOptions:",
           @"useHeap:stages:",@"useResource:usage:stages:"] containsObject:s]) return YES;
    if ([s hasPrefix:@"updateFence:"] || [s hasPrefix:@"waitForFence:"] ||
        [s hasPrefix:@"useHeaps:count:"] || [s hasPrefix:@"useResources:count:"] ||
        [s hasSuffix:@"AccelerationStructure:atBufferIndex:"] ||
        [s hasSuffix:@"IntersectionFunctionTable:atBufferIndex:"] ||
        [s hasSuffix:@"IntersectionFunctionTables:withBufferRange:"]) return YES;
    if ([s hasPrefix:@"set"] && ![s hasPrefix:@"setTile"] &&
        ([s hasSuffix:@"withRange:"] || [s hasSuffix:@"withBufferRange:"])) return YES;
    return [p isEqual:@"MTLBlitCommandEncoder"] &&
        ([s hasPrefix:@"synchronize"] || [s hasPrefix:@"optimizeContentsFor"] ||
         [s hasSuffix:@"sliceCount:levelCount:"] || [s isEqual:@"barrierAfterQueueStages:beforeStages:"]);
}
static int check(NSString *protocol, NSString *selector, Class cls, NSMutableArray *results) {
    id obj=[cls new];
    BOOL indirect=[protocol hasPrefix:@"MTLIndirect"];
    id<MTLCommandBuffer> cmd=[NSClassFromString(@"RedNaviM2VCommandBuffer") new];
    if (indirect) {
        [obj setParent:[NSClassFromString(@"RNM2VIndirectBuffer") new]];
        [obj setCompute:[protocol isEqual:@"MTLIndirectComputeCommand"]];
    } else {
        [obj setCommands:cmd];
    }
    SEL sel=NSSelectorFromString(selector);
    NSMethodSignature *sig=[obj methodSignatureForSelector:sel];
    CHECK(sig && cmd);
    NSInvocation *call=[NSInvocation invocationWithMethodSignature:sig];
    call.selector=sel;
    // Each zero-count array is paired with a null base, each handle is absent.
    for (NSUInteger i=2;i<sig.numberOfArguments;i++) {
        NSUInteger n=0;
        NSGetSizeAndAlignment([sig getArgumentTypeAtIndex:i],&n,NULL);
        CHECK(n && n<=256);
        unsigned char bytes[256]={0};
        [call setArgument:bytes atIndex:i];
    }
    BOOL raised=NO;
    @try { [call invokeWithTarget:obj]; }
    @catch (NSException *e) {
        CHECK(indirect && [e.name isEqual:NSInvalidArgumentException] && [e.reason hasPrefix:@"rn-m2v "]);
        raised=YES;
    }
    CHECK(raised==indirect);
    NSString *result=@"invalid argument";
    if (!indirect) {
        CHECK((cmd.error==nil)==passive(protocol,selector));
        result=cmd.error ? @"command error" : @"query or empty operation";
        // An encoder may still receive callbacks after a failed encode.
        // The first error must survive and completion must not become success.
        if (!cmd.error) [(id)cmd recordFailure:@"rejected before submission"];
        NSError *first=cmd.error;
        CHECK(first && [first.domain isEqual:@"rn-m2v"]);
        [call invokeWithTarget:obj];
        CHECK(cmd.error==first);
        [cmd commit];
        [cmd waitUntilCompleted];
        CHECK(cmd.status==MTLCommandBufferStatusError && cmd.error==first);
    }
    [results addObject:@{@"protocol":protocol,@"selector":selector,@"initialResult":result}];
    return 0;
}
int main(int argc,char **argv) {
    @autoreleasepool {
        if (argc!=4 || ![[NSBundle bundleWithPath:@(argv[1])] loadAndReturnError:NULL] ||
            NSClassFromString(@"RedNaviMTLDevice")) return 2;
        NSDictionary *classes=@{@"MTLRenderCommandEncoder":@"RedNaviM2VRenderEncoder",
            @"MTLComputeCommandEncoder":@"RedNaviM2VComputeEncoder",
            @"MTLBlitCommandEncoder":@"RedNaviM2VBlitEncoder",
            @"MTLIndirectComputeCommand":@"RNM2VIndirectCommand",
            @"MTLIndirectRenderCommand":@"RNM2VIndirectCommand"};
        NSArray *inventory=[NSJSONSerialization JSONObjectWithData:[NSData dataWithContentsOfFile:@(argv[2])] options:0 error:NULL];
        NSMutableArray *rows=[NSMutableArray array];
        NSMutableSet *seen=[NSMutableSet set];
        for (NSDictionary *item in inventory) @autoreleasepool {
            NSString *protocol=item[@"protocol"];
            NSString *className=classes[protocol];
            if (!className) continue;
            if (![item[@"abiMatch"] boolValue] || check(protocol,item[@"selector"],NSClassFromString(className),rows)) return 3;
            [seen addObject:protocol];
        }
        if (seen.count!=classes.count) return 4;
        // Keep simulator-only ABI checks separate from public API coverage.
        NSDictionary *simulator=@{
            @"MTLRenderCommandEncoder":@[@"setDepthClipModeSPI:", @"setTriangleFrontFillMode:backFillMode:",
                @"setVertexSamplerState:lodMinClamp:lodMaxClamp:lodBias:atIndex:",
                @"setFragmentSamplerState:lodMinClamp:lodMaxClamp:lodBias:atIndex:"],
            @"MTLComputeCommandEncoder":@[@"setSamplerState:lodMinClamp:lodMaxClamp:lodBias:atIndex:"],
            @"MTLBlitCommandEncoder":@[@"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:"]};
        for (NSString *protocol in simulator)
            for (NSString *selector in simulator[protocol])
                if (check(protocol,selector,NSClassFromString(classes[protocol]),nil)) return 6;
        NSData *json=[NSJSONSerialization dataWithJSONObject:rows options:NSJSONWritingPrettyPrinted|NSJSONWritingSortedKeys error:NULL];
        if (![json writeToFile:@(argv[3]) atomically:YES]) return 5;
        printf("Encoder failure handling: %lu selectors across %lu protocols passed\n",rows.count,seen.count);
    }
    return 0;
}
