#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <IOKit/IOKitLib.h>
#import <objc/runtime.h>
#import <objc/message.h>

static int fail(NSString *msg) {
    fprintf(stderr, "%s\n", msg.UTF8String);
    return 1;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 2) return fail(@"usage: rn_m2v_ws_probe BUNDLE");
        setenv("RN_METAL_REQUEST", "1", 1);
        NSBundle *bundle = [NSBundle bundleWithPath:@(argv[1])];
        NSError *error = nil;
        if (![bundle loadAndReturnError:&error]) return fail(error.localizedDescription);
        Class cls = NSClassFromString(@"RedNaviMTLDevice");
        if (!cls) return fail(@"RedNaviMTLDevice missing");
        printf("class: %s super: %s\n", class_getName(cls), class_getName(class_getSuperclass(cls)));

        io_service_t service = 0;
        io_iterator_t it;
        if (IORegistryCreateIterator(kIOMainPortDefault, kIOServicePlane, kIORegistryIterateRecursively, &it) == KERN_SUCCESS) {
            io_object_t obj;
            while (!service && (obj = IOIteratorNext(it))) {
                if (IOObjectConformsTo(obj, "IOAccelerator")) service = obj;
                else IOObjectRelease(obj);
            }
        }
        io_name_t accel = "?";
        if (service) IOObjectGetClass(service, accel);
        printf("accelerator: %u %s\n", service, accel);

        id raw = ((id (*)(id, SEL))objc_msgSend)((id)cls, sel_registerName("alloc"));
        id device = ((id (*)(id, SEL, unsigned))objc_msgSend)(raw, sel_registerName("initWithAcceleratorPort:"), service);
        if (service) IOObjectRelease(service);
        if (!device) return fail(@"initWithAcceleratorPort failed");
        printf("device: %s conforms=%d name=%s\n",
               class_getName(object_getClass(device)),
               [device conformsToProtocol:@protocol(MTLDevice)],
               [[device name] UTF8String]);
        if ([device respondsToSelector:sel_registerName("featureProfile")]) {
            unsigned long long profile = ((unsigned long long (*)(id, SEL))objc_msgSend)(device, sel_registerName("featureProfile"));
            printf("featureProfile: %llu\n", profile);
        }
        printf("isHeadless: %d\n", [device isHeadless]);

        NSString *path = @"/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib";
        NSData *bytes = [NSData dataWithContentsOfFile:path];
        if (!bytes) return fail(@"CoreDisplay metallib missing");
        dispatch_data_t data = dispatch_data_create(bytes.bytes, bytes.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
        id<MTLLibrary> lib = [device newLibraryWithData:data error:&error];
        if (!lib) return fail(error.localizedDescription ?: @"CoreDisplay metallib refused");
        printf("CoreDisplay metallib: %lu functions\n", (unsigned long)lib.functionNames.count);
        for (NSString *name in lib.functionNames) printf("  %s\n", name.UTF8String);

        id<MTLFunction> vertex = [lib newFunctionWithName:@"ViewportToNDC"];
        id<MTLFunction> fragment = [lib newFunctionWithName:@"GPUPass"];
        if (!vertex || !fragment) return fail(@"ViewportToNDC or GPUPass missing");
        MTLRenderPipelineDescriptor *desc = [MTLRenderPipelineDescriptor new];
        desc.vertexFunction = vertex;
        desc.fragmentFunction = fragment;
        desc.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
        id pso = [device newRenderPipelineStateWithDescriptor:desc error:&error];
        if (!pso) {
            printf("ViewportToNDC+GPUPass: refused: %s\n", error.localizedDescription.UTF8String);
            return 2;
        }
        printf("ViewportToNDC+GPUPass: compiled\n");
        pso = nil;
        fragment = nil;
        vertex = nil;
        lib = nil;
        device = nil;
        printf("ws probe passed\n");
    }
    return 0;
}
