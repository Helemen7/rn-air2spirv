// Exercise a single process, as used by the browser. Each order needs a fresh
// process because RADV keeps the lowest negotiated loader version until exit.
#import <Foundation/Foundation.h>
#include <dlfcn.h>
#include <stdint.h>
#include <string.h>

static void *symbol(NSString *file, const char *name) {
    void *lib = dlopen(file.fileSystemRepresentation, RTLD_NOW | RTLD_LOCAL | RTLD_FIRST);
    void *ptr = lib ? dlsym(lib, name) : NULL;
    if (!ptr) fprintf(stderr, "%s: %s\n", name, dlerror());
    return ptr;
}
int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc != 3 || (strcmp(argv[2], "video-first") && strcmp(argv[2], "metal-first"))) return 2;
        NSString *dir = [@(argv[1]) stringByAppendingPathComponent:@"Contents"];
        NSString *vk = [dir stringByAppendingPathComponent:@"Resources/vk"];
        NSString *bin = [dir stringByAppendingPathComponent:@"MacOS"];
        NSString *icd = [vk stringByAppendingPathComponent:@"libvulkan_radeon.dylib"];
        NSString *loader = [vk stringByAppendingPathComponent:@"libvulkan.1.dylib"];
        uint32_t (*start)(void) = symbol([bin stringByAppendingPathComponent:@"librn_vcn.dylib"], "RedNaviVTRegisterDecoders");
        int (*probe)(const char *, const char *, char *, size_t) =
            symbol([bin stringByAppendingPathComponent:@"librn_m2v.dylib"], "rn_m2v_probe_floor");
        if (!start || !probe) return 1;
        for (int i = 0; i < 3; ++i) {
            if ((!strcmp(argv[2], "video-first") && !i) || (!strcmp(argv[2], "metal-first") && i == 1)) {
                uint32_t mask = start();
                printf("registered mask 0x%x\n", mask);
                if (!(mask & 1)) return 1;
            } else {
                char report[2048] = {0};
                int status = probe(loader.fileSystemRepresentation, icd.fileSystemRepresentation, report, sizeof report);
                printf("runtime probe %d: %s\n", status, report);
                if (status) return 1;
            }
        }
    }
    return 0;
}
