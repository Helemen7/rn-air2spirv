// Desktop clients are selected before class registration and device creation.
// Device methods are the typed implementations of RedNaviM2VDevice, not a second
// Metal frontend. Their only access to device state is through -rnHandle.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>
#import "rn_m2v.h"
#ifdef RN_M2V_FX314
#import "fx314.h"
#endif
#ifdef RN_M2V_DCN_TARGETS
#import "target_output.h"
#endif

#include <dlfcn.h>
#include <unistd.h>
#include <os/log.h>
#ifdef RN_M2V_DESKTOP
#include "game_client.h"
#import <IOKit/IOKitLib.h>
#include <mach-o/dyld.h>
#include <sys/stat.h>
#endif

int rn_probe_admitted(void) {
    const char *name = getprogname();
    return name && (!strcmp(name, "rn_m2v_plugin_test") || !strcmp(name, "rn_m2v_ws_probe") ||
                    !strcmp(name, "rn_m2v_ws_compositor"));
}

#ifdef RN_M2V_DESKTOP
static BOOL systemCompositor(void) {
    char executable[PATH_MAX];
    uint32_t size = sizeof executable;
    struct stat actual, expected;
    if (_NSGetExecutablePath(executable, &size) || stat(executable, &actual) ||
        stat("/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer", &expected) ||
        actual.st_dev != expected.st_dev || actual.st_ino != expected.st_ino) return NO;
    // Respect the existing kill switch. File errors other than absence also deny.
    if (!lstat("/Users/Shared/rednavi-off", &actual) || errno != ENOENT) return NO;
    return YES;
}

static BOOL excluded(NSString *path, NSString *entry) {
    if (access(path.fileSystemRepresentation, F_OK)) return errno != ENOENT;
    NSString *list = [NSString stringWithContentsOfFile:path encoding:NSUTF8StringEncoding error:NULL];
    if (!list) return YES;
    for (NSString *line in [list componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet]) {
        NSString *value = [[line componentsSeparatedByString:@"#"].firstObject stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
        if ([value isEqualToString:entry]) return YES;
    }
    return NO;
}
#endif

#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_VCN)
#include "video_client.h"
#include <crt_externs.h>

static const char *videoExecutable(void) {
    static char path[PATH_MAX];
    static const char *name;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        uint32_t size = sizeof path;
        if (_NSGetExecutablePath(path, &size)) return;
        const char *sep = strrchr(path, '/');
        name = sep ? sep + 1 : path;
    });
    return name;
}

static BOOL videoAllowed(const char *name);

static void videoDiagnostic(const char *stage) {
    if (getenv("RN_M2V_DIAGNOSTICS")) fprintf(stderr, "rn-m2v video: %s\n", stage);
}

static BOOL chromeVideoClient(void) {
    static BOOL client;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        const char *name = videoExecutable();
        if (!rn_chrome_gpu(name, *_NSGetArgc(), *_NSGetArgv())) return;
        char path[PATH_MAX];
        uint32_t size = sizeof path;
        if (_NSGetExecutablePath(path, &size) ||
            !strstr(path, "/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/") ||
            !strstr(path, "/Helpers/Google Chrome Helper")) return;
        struct stat st;
        if (!lstat("/Users/Shared/rednavi-chrome-off", &st) || errno != ENOENT) return;
        // Snapshot process-level controls before exposing a class to Metal.
        // A denied client must never get an uninitialized MTLIOAccelDevice.
        @autoreleasepool {
            client = videoAllowed(name);
            videoDiagnostic(client ? "eligible helper" : "disabled by process controls");
        }
    });
    return client;
}

// macOS lets Chrome's GPU helper check control file metadata but may deny
// reading the list. The signed build carries a single eligibility decision.
// If the original file changes, require a fresh decision. A missing switch
// is different from a switch whose status the process cannot determine.
#ifndef RN_VIDEO_DENY
#define RN_VIDEO_DENY {0}
#define RN_VIDEO_ON {0}
#endif
static BOOL unchangedPolicy(const char *path, RNVideoDecision v) {
    struct stat dir, st;
    if (lstat(path, &st)) return errno == ENOENT && !v.ino;
    return !lstat("/Users/Shared", &dir) && rn_policy_matches(v, &dir, &st);
}

static BOOL videoAllowed(const char *name) {
    if (!name || getenv("RN_VIDEO_DISABLE") || getenv("RN_VT_BRIDGE_DISABLE")) return NO;
    const char *flag = getenv("RN_VT_DECODER_REGISTER");
    if (flag && !strcmp(flag, "0")) return NO;
    struct stat st;
    if (!lstat("/Users/Shared/rednavi-off", &st) || errno != ENOENT ||
        !lstat("/Users/Shared/rednavi-vt-decoder-off", &st) || errno != ENOENT) {
        videoDiagnostic("video or driver disabled");
        return NO;
    }
    if (!strcmp(name, "rn_vt_decoder_test"))
        return !excluded(@"/Users/Shared/rednavi-deny", @(name)) &&
               !excluded(@"/Users/Shared/rednavi-on", [@"!" stringByAppendingString:@(name)]);
    if (!unchangedPolicy("/Users/Shared/rednavi-deny", (RNVideoDecision)RN_VIDEO_DENY) ||
        !unchangedPolicy("/Users/Shared/rednavi-on", (RNVideoDecision)RN_VIDEO_ON)) {
        videoDiagnostic("shared configuration disabled, unavailable or changed");
        return NO;
    }
    return YES;
}

#if defined(RN_M2V_ICON_UID) && RN_M2V_ICON_UID >= 501
// A signed build may opt in exactly one login user's icon renderer. The
// system instance, Dock itself and arbitrary programs with the same name
// stay outside this path. No display targets or video decoder registration.
static BOOL userIconRenderer(void) {
    if (getuid() != RN_M2V_ICON_UID || geteuid() != RN_M2V_ICON_UID ||
        strcmp(videoExecutable(), "iconservicesagent")) return NO;
    static const char expected[] = "/System/Library/CoreServices/iconservicesagent";
    char path[PATH_MAX];
    uint32_t size = sizeof path;
    struct stat st;
    if (_NSGetExecutablePath(path, &size) || strcmp(path, expected) ||
        lstat(expected, &st) || !S_ISREG(st.st_mode) || st.st_uid != 0 || (st.st_mode & 022))
        return NO;
    if (!lstat("/Users/Shared/rednavi-off", &st) || errno != ENOENT ||
        !lstat("/Users/Shared/rednavi-icons-off", &st) || errno != ENOENT) return NO;
    return unchangedPolicy("/Users/Shared/rednavi-deny", (RNVideoDecision)RN_ICON_DENY) &&
           unchangedPolicy("/Users/Shared/rednavi-on", (RNVideoDecision)RN_ICON_ON);
}
#endif

#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
#include "simulator_client.h"
// Recheck disable switches and the signed control-file snapshot on each
// device admission. Only the identity of the running image is immutable.
static BOOL simulatorIdentity(BOOL *isDiscovery, BOOL *isHost) {
    static BOOL verified, discovery, host;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        char path[PATH_MAX];
        uint32_t size = sizeof path;
        if (!_NSGetExecutablePath(path, &size)) {
            discovery = !strcmp(path, RN_SIM_DISCOVERY);
            host = !strcmp(path, RN_SIM_METAL_HOST);
            verified = rn_sim_signed(rn_sim_requirement(path, getuid(), geteuid(), RN_M2V_SIM_UID));
        }
    });
    if (isDiscovery) *isDiscovery = discovery;
    if (isHost) *isHost = host;
    return verified && getuid() == RN_M2V_SIM_UID && geteuid() == RN_M2V_SIM_UID;
}

// This is an immutable capability of an already admitted device. It never
// grants device access or alters admission when a live switch changes.
BOOL rn_sim_metal_host(void) {
    BOOL host;
    return simulatorIdentity(NULL, &host) && host;
}

static BOOL simulatorWorker(void) {
    BOOL discovery;
    if (!simulatorIdentity(&discovery, NULL)) return NO;
    struct stat st;
    if (!lstat("/Users/Shared/rednavi-off", &st) || errno != ENOENT ||
        !lstat("/Users/Shared/rednavi-simulator-off", &st) || errno != ENOENT) return NO;
    if (discovery && !rn_sim_discovery_opted_in("/Users/Shared/rednavi-simulator-metal-on", RN_M2V_SIM_UID))
        return NO;
    return unchangedPolicy("/Users/Shared/rednavi-deny", (RNVideoDecision)RN_SIM_DENY) &&
           unchangedPolicy("/Users/Shared/rednavi-on", (RNVideoDecision)RN_SIM_ON);
}
#endif

// The standalone VT test can register the decoders explicitly without a
// Metal device. The module owns process-lifetime VideoToolbox callbacks.
__attribute__((visibility("default"))) uint32_t RedNaviVTRegisterDecoders(void) {
    const char *name = videoExecutable();
    if (!name || (!chromeVideoClient() &&
        (strcmp(name, "rn_vt_decoder_test") || !videoAllowed(name)))) return 0;
    static dispatch_once_t once;
    static uint32_t mask;
    dispatch_once(&once, ^{
        Dl_info image = {0};
        if (!dladdr((const void *)videoExecutable, &image) || !image.dli_fname || image.dli_fname[0] != '/') return;
        videoDiagnostic("opening decoder module");
        NSString *dir = [@(image.dli_fname) stringByDeletingLastPathComponent];
        NSString *module = [dir stringByAppendingPathComponent:@"librn_vcn.dylib"];
        void *lib = dlopen(module.fileSystemRepresentation, RTLD_LOCAL | RTLD_NOW | RTLD_FIRST);
        if (!lib) {
            os_log_error(OS_LOG_DEFAULT, "rn-m2v: VCN module unavailable: %{public}s", dlerror());
            return;
        }
        uint32_t (*start)(void) = dlsym(lib, "RedNaviVTRegisterDecoders");
        if (start && start != RedNaviVTRegisterDecoders) mask = start();
        videoDiagnostic(mask ? "hardware decoders registered" : "decoder unavailable");
        os_log(OS_LOG_DEFAULT, "rn-m2v: VideoToolbox registered VCN mask 0x%x", mask);
    });
    return mask;
}

static void scheduleVideoRegistration(void) {
    if (!chromeVideoClient()) return;
    // VT enumerates Metal drivers during its own registry initialization.
    // Never enter VT from this loader callback or wait for that queue here.
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool { (void)RedNaviVTRegisterDecoders(); }
    });
}
#endif

#ifdef RN_M2V_DESKTOP
static BOOL nativePlayer(void) {
    static dispatch_once_t once;
    static BOOL signedPlayer;
    dispatch_once(&once, ^{
        char path[PATH_MAX];
        uint32_t size = sizeof path;
        if (!_NSGetExecutablePath(path, &size) && rn_player_path(path, geteuid()))
            signedPlayer = rn_signed_player();
    });
    if (!signedPlayer || !geteuid()) return NO;
    struct stat st;
    if (!lstat("/Users/Shared/rednavi-off", &st) || errno != ENOENT) return NO;
    return !excluded(@"/Users/Shared/rednavi-deny", @"RobloxPlayer") &&
           !excluded(@"/Users/Shared/rednavi-on", @"!RobloxPlayer");
}

// Preferences are per user and read once, outside the render loop. A
// preference never authorizes a process to open the device.
unsigned rn_player_options(void) {
    static dispatch_once_t once;
    static unsigned options;
    dispatch_once(&once, ^{
        if (!nativePlayer()) return;
#ifdef RN_M2V_FX314
        if (RNM2VFXClient()) return;
#endif
        const char *hud = getenv("MTL_HUD_ENABLED");
        if (hud && *hud && strcmp(hud, "0")) return;
        CFStringRef panel = CFSTR("org.rednavi.RedNaviPanel");
        if (CFPreferencesGetAppBooleanValue(CFSTR("RobloxImmediatePresent"), panel, NULL))
            options |= RNPlayerImmediate;
        if (CFPreferencesGetAppBooleanValue(CFSTR("RobloxPacingLog"), panel, NULL))
            options |= RNPlayerMeasure;
    });
    return options;
}

static BOOL desktopClient(void) {
    if (systemCompositor()) {
        return !excluded(@"/Users/Shared/rednavi-deny", @"WindowServer") &&
               !excluded(@"/Users/Shared/rednavi-on", @"!WindowServer");
    }
#if defined(RN_M2V_VCN) && defined(RN_M2V_ICON_UID) && RN_M2V_ICON_UID >= 501
    if (userIconRenderer()) return YES;
#endif
#if defined(RN_M2V_VCN) && defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
    if (simulatorWorker()) return YES;
#endif
    if (nativePlayer()) return YES;
#ifdef RN_M2V_FX314
    if (RNM2VFXClient()) return YES;
#endif
#ifdef RN_M2V_VCN
    return chromeVideoClient();
#else
    return NO;
#endif
}
#endif

int rn_device_admitted(unsigned port) {
#ifdef RN_M2V_DESKTOP
    if (!port || !IOObjectConformsTo(port, "RedNaviAccel2")) return NO;
    @autoreleasepool {
        if (!desktopClient()) return NO;
    }
    id gate = CFBridgingRelease(IORegistryEntryCreateCFProperty(port, CFSTR("RedNaviMetalGate"), NULL, 0));
    return [gate isKindOfClass:NSNumber.class] && [gate unsignedIntValue] == 2;
#else
    (void)port;
    return rn_probe_admitted();
#endif
}

// Metal asks the dynamically registered class for its bundle, so calling
// +[NSBundle bundleForClass:] here would re-enter the same selector.
static NSBundle *deviceBundle(id cls, SEL cmd) {
    (void)cls; (void)cmd;
    Dl_info image = {0};
    if (!dladdr((const void *)deviceBundle, &image) || !image.dli_fname) return nil;
    NSString *path = [NSString stringWithUTF8String:image.dli_fname];
    return [NSBundle bundleWithPath:path.stringByDeletingLastPathComponent.stringByDeletingLastPathComponent.stringByDeletingLastPathComponent];
}

// RedNavi's macOS feature-profile ABI. _MTLDevice uses this during super init,
// before the per-device runtime handle exists.
static unsigned long long featureProfile(id obj, SEL cmd) {
    (void)obj; (void)cmd;
    return 10002ull;
}

@interface RedNaviM2VDevice : NSObject
- (instancetype)initWithAcceleratorPort:(unsigned)port;
- (rn_m2v_device *)rnHandle;
@end

static char ownerKey;
#ifdef RN_M2V_DESKTOP
static char registryKey;
static uint64_t registryID(id obj, SEL cmd) {
    (void)cmd;
    return [objc_getAssociatedObject(obj, &registryKey) unsignedLongLongValue];
}
#endif
static rn_m2v_device *handle(id obj, SEL sel) {
    (void)sel;
    return [(RedNaviM2VDevice *)objc_getAssociatedObject(obj, &ownerKey) rnHandle];
}

// Use an Objective-C method, not an untyped block IMP: init consumes its receiver
// and returns a retained object under ARC. Install with the SDK's method encoding.
@interface RNProbeInit : NSObject
@end
@implementation RNProbeInit
- (instancetype)initWithAcceleratorPort:(unsigned)port {
    // The framework calls -dealloc when an initializer returns nil. Its
    // superclass must first construct the dispatch objects that it releases.
    // No adapter, runtime or decoder is opened before the service check.
    Class base = objc_getClass("MTLIOAccelDevice");
    SEL init = @selector(initWithAcceleratorPort:);
    IMP imp = class_getMethodImplementation(base, init);
    typedef id __attribute__((ns_returns_retained)) (*SuperInit)(__attribute__((ns_consumed)) id, SEL, unsigned);
    self = ((SuperInit)imp)(self, init, port);
    if (!self) return nil;
    if (!rn_device_admitted(port)) {
        os_log_error(OS_LOG_DEFAULT, "rn-m2v: accelerator service or driver gate rejected");
        return nil;
    }
#ifdef RN_M2V_DESKTOP
    uint64_t identifier = 0;
    if (IORegistryEntryGetRegistryEntryID(port, &identifier) != KERN_SUCCESS || !identifier) return nil;
    objc_setAssociatedObject(self, &registryKey, @(identifier), OBJC_ASSOCIATION_RETAIN_NONATOMIC);
#ifdef RN_M2V_VCN
    if (chromeVideoClient()) {
        videoDiagnostic("Metal service admitted");
        scheduleVideoRegistration();
    }
#endif
#endif
    RedNaviM2VDevice *owner = [[RedNaviM2VDevice alloc] initWithAcceleratorPort:port];
    if (!owner) {
        os_log_error(OS_LOG_DEFAULT, "rn-m2v: runtime device creation failed");
        return nil;
    }
#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_VCN)
    if (chromeVideoClient()) videoDiagnostic("runtime ready");
#if defined(RN_M2V_SIM_UID) && RN_M2V_SIM_UID >= 501
    if (simulatorWorker()) os_log(OS_LOG_DEFAULT, "rn-m2v: Simulator worker ready");
#endif
#if defined(RN_M2V_ICON_UID) && RN_M2V_ICON_UID >= 501
    if (userIconRenderer()) os_log(OS_LOG_DEFAULT, "rn-m2v: user icon renderer ready");
#endif
#endif
#ifdef RN_M2V_DESKTOP
    if (systemCompositor()) {
        rn_m2v_compositor_mirrors([owner rnHandle]);
#ifdef RN_M2V_DCN_TARGETS
        RNM2VEnableTargets(self);
#endif
    }
#else
    const char *name = getprogname();
    if (name && !strcmp(name, "rn_m2v_ws_compositor"))
        rn_m2v_compositor_mirrors([owner rnHandle]);
#endif
    objc_setAssociatedObject(self, &ownerKey, owner, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
#ifdef RN_M2V_FX314
    if (RNM2VFXClient() && !RNM2VFXAttach(self, owner)) return nil;
#endif
    return self;
}
@end

__attribute__((constructor)) static void register_device(void) {
#ifdef RN_M2V_DESKTOP
    @autoreleasepool {
        if (!desktopClient()) return;
    }
#else
    if (!rn_probe_admitted()) return;
#endif
    Class base = objc_getClass("MTLIOAccelDevice");
    SEL init = @selector(initWithAcceleratorPort:);
    if (!base || !class_getInstanceMethod(base, init)) return;
    Class probe = objc_allocateClassPair(base, "RedNaviMTLDevice", 0);
    if (!probe) return;
    class_addMethod(object_getClass(probe), sel_registerName("bundleForClass"), (IMP)deviceBundle, "@16@0:8");
    class_addMethod(probe, sel_registerName("featureProfile"), (IMP)featureProfile, "Q16@0:8");
#ifdef RN_M2V_DESKTOP
    class_addMethod(probe, @selector(registryID), (IMP)registryID, "Q16@0:8");
#endif
    class_addProtocol(probe, @protocol(MTLDevice));
    Protocol *spi = objc_getProtocol("MTLDeviceSPI");
    if (spi) class_addProtocol(probe, spi);
    Method initializer = class_getInstanceMethod([RNProbeInit class], init);
    class_addMethod(probe, init, method_getImplementation(initializer), method_getTypeEncoding(initializer));
    Method getter = class_getInstanceMethod([RedNaviM2VDevice class], @selector(rnHandle));
    class_addMethod(probe, @selector(rnHandle), (IMP)handle, method_getTypeEncoding(getter));
    unsigned count = 0;
    Method *methods = class_copyMethodList([RedNaviM2VDevice class], &count);
    for (unsigned i = 0; i < count; i++) {
        SEL sel = method_getName(methods[i]);
        // Do not copy ivar accessors, ARC destruction or lifecycle methods.
        const char *name = sel_getName(sel);
        if (sel == init || sel == @selector(rnHandle) || !strcmp(name, "dealloc") || name[0] == '.') continue;
        class_addMethod(probe, sel, method_getImplementation(methods[i]), method_getTypeEncoding(methods[i]));
    }
    free(methods);
    objc_registerClassPair(probe);
}

#if defined(RN_M2V_DESKTOP) && defined(RN_M2V_VCN)
BOOL rn_m2v_chrome_client(void) { return chromeVideoClient(); }
#endif
