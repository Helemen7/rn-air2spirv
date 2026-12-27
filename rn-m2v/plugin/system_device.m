#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>

int main(void) {
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            fprintf(stderr, "no system Metal device\n");
            return 1;
        }
        printf("system device class: %s name: %s\n",
               class_getName(object_getClass(device)),
               device.name.UTF8String);
    }
    return 0;
}
