// Replay QuartzCore's library setup against a real plugin, without initializing
// the accelerator. Library parsing only requires the upstream CPU translator.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>
#include <unistd.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "library:%d: %s\n", __LINE__, #x); return 1; } } while (0)

static BOOL checkProtocol(Class cls, Protocol *protocol) {
    unsigned count = 0;
    struct objc_method_description *methods = protocol_copyMethodDescriptionList(protocol, YES, YES, &count);
    BOOL ok = count > 0;
    for (unsigned i = 0; i < count; i++) {
        Method m = class_getInstanceMethod(cls, methods[i].name);
        if (!m || strcmp(method_getTypeEncoding(m), methods[i].types)) {
            fprintf(stderr, "%s %s: expected %s, got %s\n", class_getName(cls), sel_getName(methods[i].name),
                    methods[i].types, m ? method_getTypeEncoding(m) : "missing");
            ok = NO;
        }
    }
    free(methods);
    return ok;
}

@protocol RNSimulatorLibrary <NSObject>
@property (atomic, copy) NSString *overrideTriple;
@end

// Verify the two ABI entries used by the simulator XPC bridge before invoking
// them. Missing selectors abort the guest compositor, even with no apps open.
static int checkSimulatorLibrary(id<RNSimulatorLibrary> library) {
    Method setter = class_getInstanceMethod([library class], @selector(setOverrideTriple:));
    Method getter = class_getInstanceMethod([library class], @selector(overrideTriple));
    CHECK(setter && !strcmp(method_getTypeEncoding(setter), "v24@0:8@16"));
    CHECK(getter && !strcmp(method_getTypeEncoding(getter), "@16@0:8"));
    CHECK(!library.overrideTriple);
    NSString *triple = @"air64-apple-ios26.0.0-simulator";
    NSMutableString *input = [triple mutableCopy];
    library.overrideTriple = input;
    [input appendString:@" mutated"];
    CHECK([library.overrideTriple isEqual:triple]);
    return 0;
}

@protocol RNLabelAccess <NSObject>
@property (atomic, copy) NSString *label;
@end

static int checkLabels(void) {
    for (NSString *name in @[@"RedNaviM2VLibrary", @"RedNaviM2VFunction", @"RedNaviM2VTexture",
            @"RedNaviM2VBuffer", @"RedNaviM2VHeap", @"RedNaviM2VSampler", @"RedNaviM2VComputeState",
            @"RedNaviM2VRenderState", @"RedNaviM2VDepthStencilState", @"RedNaviM2VQueue",
            @"RedNaviM2VCommandBuffer", @"RNM2VEvent", @"RNM2VSharedEvent",
            @"RedNaviM2VComputeEncoder", @"RedNaviM2VRenderEncoder", @"RedNaviM2VBlitEncoder"]) {
        id<RNLabelAccess> obj = [NSClassFromString(name) new];
        CHECK(obj && [obj respondsToSelector:@selector(setLabel:)] && [obj respondsToSelector:@selector(label)]);
        NSMutableString *original = [name mutableCopy];
        obj.label = original;
        [original appendString:@" changed"];
        CHECK([obj.label isEqual:name]);
        obj.label = nil;
        CHECK(!obj.label);
    }
    puts("labels: 16 Metal wrappers copy and clear labels");
    return 0;
}

static int checkLibrary(id<MTLDevice> device, NSString *file, NSString *entry) {
    NSError *error = nil;
    id<MTLLibrary> library = [device newLibraryWithURL:[NSURL fileURLWithPath:file] error:&error];
    if (!library) NSLog(@"parse failed: %@", error);
    CHECK(library && !error);
    // 0.0.35 crashed here inside CA::OGL::new_metal_context.
    library.label = @"QuartzCore compositor";
    CHECK([library.label isEqual:@"QuartzCore compositor"] && library.device == device);
    CHECK(checkProtocol([library class], @protocol(MTLLibrary)));
    CHECK([library conformsToProtocol:@protocol(MTLLibrary)]);
    CHECK(library.type == MTLLibraryTypeExecutable && !library.installName);
    CHECK(!checkSimulatorLibrary((id)library));
    id<MTLFunction> function = [library newFunctionWithName:entry];
    CHECK([function respondsToSelector:NSSelectorFromString(@"bindings")]);
    [(id<RNSimulatorLibrary>)library setOverrideTriple:nil];
    CHECK(![(id<RNSimulatorLibrary>)library overrideTriple]);
    CHECK(function && [function.name isEqual:entry] && function.device == device);
    CHECK(checkProtocol([function class], @protocol(MTLFunction)));
    function.label = @"vertex";
    CHECK([function.label isEqual:@"vertex"] && ![function.label isEqual:library.label]);
    CHECK([library.functionNames containsObject:entry]);

    MTLFunctionDescriptor *desc = [MTLFunctionDescriptor functionDescriptor];
    desc.name = entry;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block BOOL success = NO;
    [library newFunctionWithDescriptor:desc completionHandler:^(id<MTLFunction> fn, NSError *err) {
        success = [fn.name isEqual:entry] && !err;
        dispatch_semaphore_signal(done);
    }];
    desc.name = @"missing_after_snapshot";
    CHECK(!dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 3*NSEC_PER_SEC)) && success);
    [library newFunctionWithName:@"missing" constantValues:[MTLFunctionConstantValues new]
             completionHandler:^(id<MTLFunction> fn, NSError *err) {
        success = !fn && err.code == MTLLibraryErrorFunctionNotFound && [err.domain isEqual:MTLLibraryErrorDomain];
        dispatch_semaphore_signal(done);
    }];
    CHECK(!dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 3*NSEC_PER_SEC)) && success);
    printf("library: %s parse, labels, function lookup, callbacks and ABI passed\n", entry.UTF8String);
    return 0;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        alarm(45);
        CHECK(argc == 2);
        NSBundle *bundle = [NSBundle bundleWithPath:@(argv[1])];
        CHECK([bundle loadAndReturnError:NULL]);
        id<MTLDevice> device = [NSClassFromString(@"RedNaviM2VDevice") new];
        CHECK(device);
        @try {
            CHECK(!checkLibrary(device, @"/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib", @"fixed_vert_lph_spc"));
            CHECK(!checkLibrary(device, @"/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib", @"ViewportToNDC"));
            CHECK(!checkLibrary(device, @"/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib", @"UberCompositeFragment"));
            NSError *mpsErr = nil;
            id<MTLLibrary> mpsImg = [device newLibraryWithURL:[NSURL fileURLWithPath:@"/System/Library/Frameworks/MetalPerformanceShaders.framework/Versions/A/Frameworks/MPSImage.framework/Versions/A/Resources/default.metallib"] error:&mpsErr];
            CHECK(mpsImg && !mpsErr && mpsImg.functionNames.count > 1000);
            CHECK(!checkLabels());
        } @catch (NSException *e) {
            fprintf(stderr, "%s: %s\n", e.name.UTF8String, e.reason.UTF8String);
            return 2;
        }
    }
    return 0;
}
