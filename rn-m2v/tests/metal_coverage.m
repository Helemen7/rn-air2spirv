// Count public required and optional instance selectors and check their Objective-C calling
// convention. A successfully dispatched refusal is not a functional GPU test.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>

static const char *abi(const char *t) {
    while (*t && strchr("rnNoORV",*t)) ++t;
    // Pointer, object and block pointee names do not affect the call ABI.
    if (*t=='^' || *t=='*') return "^";
    if (*t=='@') return "@";
    if (*t=='Q' || *t=='q') return "64";
    if (*t=='I' || *t=='i') return "32";
    return t;
}
static BOOL matches(Method m, const char *types) {
    NSMethodSignature *a=[NSMethodSignature signatureWithObjCTypes:method_getTypeEncoding(m)];
    NSMethodSignature *b=[NSMethodSignature signatureWithObjCTypes:types];
    if (a.numberOfArguments!=b.numberOfArguments || strcmp(abi(a.methodReturnType),abi(b.methodReturnType))) return NO;
    for (NSUInteger i=2;i<a.numberOfArguments;i++)
        if (strcmp(abi([a getArgumentTypeAtIndex:i]),abi([b getArgumentTypeAtIndex:i]))) return NO;
    return YES;
}
static void collect(Class cls, Protocol *p, BOOL required, NSMutableSet *all, NSMutableSet *missing, NSMutableSet *wrong) {
    unsigned n=0;
    struct objc_method_description *methods=protocol_copyMethodDescriptionList(p,required,YES,&n);
    for (unsigned i=0;i<n;i++) {
        SEL sel=methods[i].name;
        NSString *name=NSStringFromSelector(sel);
        [all addObject:name];
        Method m=class_getInstanceMethod(cls,sel);
        if (!m) [missing addObject:name];
        else if (!matches(m,methods[i].types)) [wrong addObject:name];
    }
    free(methods);
    Protocol *__unsafe_unretained *parents=protocol_copyProtocolList(p,&n);
    for (unsigned i=0;i<n;i++) if (!protocol_isEqual(parents[i],@protocol(NSObject))) collect(cls,parents[i],required,all,missing,wrong);
    free(parents);
}
static NSString *owner(Class cls, SEL selector) {
    Method m=class_getInstanceMethod(cls,selector);
    if (!m) return @"";
    while (class_getSuperclass(cls) && class_getInstanceMethod(class_getSuperclass(cls),selector)==m) cls=class_getSuperclass(cls);
    return NSStringFromClass(cls);
}
static NSMutableArray *rows;
static NSUInteger report(NSDictionary *map, NSString *title, BOOL required) {
    NSUInteger errors=0, count=0, absent=0;
    for (NSString *key in [map.allKeys sortedArrayUsingSelector:@selector(compare:)]) {
        Class cls=NSClassFromString(map[key]);
        Protocol *protocol=NSProtocolFromString(key);
        if (!cls || !protocol || !class_conformsToProtocol(cls,protocol)) { fprintf(stderr,"missing class, protocol or conformance %s %s\n", key.UTF8String,[map[key] UTF8String]);errors++;continue; }
        NSMutableSet *all=[NSMutableSet set],*missing=[NSMutableSet set],*wrong=[NSMutableSet set];
        collect(cls,protocol,required,all,missing,wrong);
        if (!all.count && !required) continue;
        for (NSString *sel in [all.allObjects sortedArrayUsingSelector:@selector(compare:)]) {
            [rows addObject:@{@"protocol":key,@"selector":sel,@"required":@(required),
                @"implementation":owner(cls,NSSelectorFromString(sel)),
                @"abiMatch":@(![missing containsObject:sel] && ![wrong containsObject:sel])}];
        }
        count+=all.count; absent+=missing.count;
        errors+=missing.count+wrong.count;
        printf("%s %lu/%lu",key.UTF8String,all.count-missing.count,all.count);
        for (NSSet *s in @[missing,wrong]) if (s.count) {
            NSString *names=[[s.allObjects sortedArrayUsingSelector:@selector(compare:)] componentsJoinedByString:@", "];
            printf(" %s %s",s==missing ? "missing":"ABI mismatch",names.UTF8String);
        }
        puts("");
    }
    printf("%s %lu/%lu selectors, %lu missing or mismatched\n",title.UTF8String,count-absent,count,errors);
    return errors;
}
int main(int argc,char **argv) {
    @autoreleasepool {
        if ((argc!=2 && argc!=3) || ![[NSBundle bundleWithPath:@(argv[1])] loadAndReturnError:NULL]) return 1;
        NSDictionary *base=@{
            @"MTLLibrary":@"RedNaviM2VLibrary", @"MTLCommandQueue":@"RedNaviM2VQueue", @"MTLFunction":@"RedNaviM2VFunction",
            @"MTLBuffer":@"RedNaviM2VBuffer", @"MTLTexture":@"RedNaviM2VTexture", @"MTLHeap":@"RedNaviM2VHeap",
            @"MTLSamplerState":@"RedNaviM2VSampler", @"MTLComputePipelineState":@"RedNaviM2VComputeState",
            @"MTLRenderPipelineState":@"RedNaviM2VRenderState", @"MTLCommandBuffer":@"RedNaviM2VCommandBuffer",
            @"MTLRenderCommandEncoder":@"RedNaviM2VRenderEncoder", @"MTLComputeCommandEncoder":@"RedNaviM2VComputeEncoder",
            @"MTLBlitCommandEncoder":@"RedNaviM2VBlitEncoder"};
        NSDictionary *extra=@{@"MTLArgumentEncoder":@"RNM2VArgumentEncoder",@"MTLResidencySet":@"RNM2VResidencySet",
            @"MTLFunctionHandle":@"RNM2VFunctionHandle",@"MTLVisibleFunctionTable":@"RNM2VTable",
            @"MTLIndirectCommandBuffer":@"RNM2VIndirectBuffer",@"MTLIndirectComputeCommand":@"RNM2VIndirectCommand",
            @"MTLIndirectRenderCommand":@"RNM2VIndirectCommand",@"MTLDepthStencilState":@"RedNaviM2VDepthStencilState",
            @"MTLEvent":@"RNM2VEvent",@"MTLSharedEvent":@"RNM2VSharedEvent",@"MTLFence":@"RNM2VFence"};
        NSDictionary *bindings=@{@"MTLBinding":@"RNBinding",@"MTLBufferBinding":@"RNBufferBinding",
            @"MTLTextureBinding":@"RNTextureBinding",@"MTLThreadgroupBinding":@"RNThreadgroupBinding",
            @"MTLObjectPayloadBinding":@"RNPayloadBinding"};
        NSDictionary *device=@{@"MTLDevice":@"RedNaviMTLDevice"};
        rows=[NSMutableArray array];
        NSUInteger errors=report(base,@"Original protocols",YES);
        errors+=report(extra,@"Additional protocols",YES);
        errors+=report(bindings,@"Reflection protocols",YES);
        errors+=report(device,@"Registered device (includes superclass)",YES);
        NSMutableDictionary *all=[base mutableCopy];
        [all addEntriesFromDictionary:extra];
        [all addEntriesFromDictionary:bindings];
        [all addEntriesFromDictionary:device];
        errors+=report(all,@"Optional methods",NO);
        printf("Metal ABI: %lu protocol/selector pairs in %lu protocols, %lu errors\n",rows.count,all.count,errors);
        if (argc==3) {
            NSData *result=[NSJSONSerialization dataWithJSONObject:rows options:NSJSONWritingPrettyPrinted|NSJSONWritingSortedKeys error:NULL];
            if (![result writeToFile:@(argv[2]) atomically:YES]) return 3;
        }
        return errors ? 2 : 0;
    }
}
