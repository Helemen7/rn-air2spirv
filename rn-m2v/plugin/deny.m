#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>
#import <objc/message.h>

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 2) {
            fprintf(stderr, "usage: rn_m2v_plugin_deny BUNDLE\n");
            return 2;
        }
        unsetenv("RN_METAL_REQUEST");
        unsetenv("RN_METAL_COMPUTE");
        NSBundle *bundle = [NSBundle bundleWithPath:@(argv[1])];
        NSError *error = nil;
        if (![bundle loadAndReturnError:&error]) {
            fprintf(stderr, "load failed: %s\n", error.localizedDescription.UTF8String);
            return 1;
        }
        Class cls = NSClassFromString(@"RedNaviM2VDevice");
        if (!cls) {
            fprintf(stderr, "RedNaviM2VDevice missing\n");
            return 1;
        }
        id raw = ((id (*)(id, SEL))objc_msgSend)((id)cls, sel_registerName("alloc"));
        id device = ((id (*)(id, SEL, unsigned))objc_msgSend)(raw, sel_registerName("initWithAcceleratorPort:"), 0);
        if (device) {
            fprintf(stderr, "admission allowed an unlisted process\n");
            return 1;
        }
        printf("admission: unlisted process refused\n");
    }
    return 0;
}
