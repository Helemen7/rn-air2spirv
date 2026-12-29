// SPDX-License-Identifier: BSD-3-Clause
// Optional XPC paths in order of Metal, render, then optionally discovery.
#import <Foundation/Foundation.h>
#include "../plugin/simulator_client.h"
#include <assert.h>

static void checkNirCache(void) {
    const char *key = "RADV_PERFTEST";
    assert(!unsetenv(key));
    assert(!rn_sim_configure_nir_cache(false));
    assert(!getenv(key));
    assert(rn_sim_configure_nir_cache(true));
    assert(!rn_sim_configure_nir_cache(true));
    assert(!strcmp(getenv(key), "nircache"));
    assert(!setenv(key, "custom", 1));
    assert(!rn_sim_configure_nir_cache(true));
    assert(!strcmp(getenv(key), "custom"));
    assert(!setenv(key, "", 1));
    assert(!rn_sim_configure_nir_cache(true));
    assert(!strcmp(getenv(key), ""));
    assert(!unsetenv(key));
}

static void checkDiscoveryOptIn(void) {
    uid_t owner = getuid();
    if (owner < 501 || owner != geteuid()) return;
    char path[] = "/tmp/rn-discovery.XXXXXX";
    int fd = mkstemp(path);
    assert(fd >= 0 && !fchmod(fd, 0600));
    assert(rn_sim_discovery_opted_in(path, owner));
    assert(!rn_sim_discovery_opted_in(path, owner + 1));
    assert(!rn_sim_discovery_opted_in(path, 0));
    assert(!fchmod(fd, 0644) && !rn_sim_discovery_opted_in(path, owner));
    assert(!fchmod(fd, 0400) && !rn_sim_discovery_opted_in(path, owner));
    assert(!fchmod(fd, 0600));
    assert(write(fd, "1", 1) == 1 && !rn_sim_discovery_opted_in(path, owner));
    assert(!ftruncate(fd, 0) && !close(fd));
    char alias[sizeof(path) + 8];
    snprintf(alias, sizeof(alias), "%s.link", path);
    assert(!symlink(path, alias));
    assert(!rn_sim_discovery_opted_in(alias, owner) && !unlink(alias));
    assert(!link(path, alias));
    assert(!rn_sim_discovery_opted_in(path, owner) && !unlink(alias));
    assert(rn_sim_discovery_opted_in(path, owner));
    assert(!unlink(path) && !rn_sim_discovery_opted_in(path, owner));
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        const char *paths[] = {RN_SIM_XPC "SimMetalHost.xpc/Contents/MacOS/SimMetalHost",
                               RN_SIM_XPC "SimRenderServer.xpc/Contents/MacOS/SimRenderServer",
                               RN_SIM_DISCOVERY};
        assert(argc == 1 || argc == 3 || argc == 4);
        checkDiscoveryOptIn();
        checkNirCache();
        assert(!rn_sim_large_pipeline(0));
        assert(!rn_sim_large_pipeline(256 * 1024 - 1));
        assert(rn_sim_large_pipeline(256 * 1024));
        assert(rn_sim_large_pipeline(580632));
        _Atomic unsigned used = 0;
        assert(rn_sim_take_startup_ticket(&used));
        assert(rn_sim_take_startup_ticket(&used));
        assert(!rn_sim_take_startup_ticket(&used));
        assert(atomic_load(&used) == 2);
        atomic_store(&used, UINT32_MAX);
        assert(!rn_sim_take_startup_ticket(&used));
        assert(!rn_sim_requirement(NULL, 501, 501, 501));
        assert(!rn_sim_requirement("SimMetalHost", 501, 501, 501));
        assert(!rn_sim_requirement("/tmp/SimRenderServer", 501, 501, 501));
        assert(!rn_sim_requirement(RN_SIM_XPC "SimMetalHost.xpc/Contents/MacOS/SimMetalHost2", 501, 501, 501));
        assert(!rn_sim_requirement("/tmp/com.apple.CoreSimulator.CoreSimulatorService", 501, 501, 501));
        assert(!rn_sim_requirement(RN_SIM_DISCOVERY "2", 501, 501, 501));
        assert(!rn_sim_requirement(RN_SIM_FRAMEWORK "Resources/bin/simctl", 501, 501, 501));
        for (int i = 0; i < 3; ++i) {
            assert(!rn_sim_requirement(paths[i], 0, 0, 0));
            assert(!rn_sim_requirement(paths[i], 501, 0, 501));
            assert(!rn_sim_requirement(paths[i], 502, 502, 501));
            CFStringRef spec = rn_sim_requirement(paths[i], 501, 501, 501);
            assert(spec && !rn_sim_signed(spec));
            SecRequirementRef requirement = NULL;
            assert(!SecRequirementCreateWithString(spec, kSecCSDefaultFlags, &requirement));
            for (int j = 0; j < argc - 1; ++j) {
                NSURL *url = [NSURL fileURLWithPath:@(argv[1+j])];
                SecStaticCodeRef code = NULL;
                assert(!SecStaticCodeCreateWithPath((__bridge CFURLRef)url, kSecCSDefaultFlags, &code));
                OSStatus rc = SecStaticCodeCheckValidity(code, kSecCSDefaultFlags, requirement);
                assert((rc == errSecSuccess) == (i == j));
                CFRelease(code);
            }
            CFRelease(requirement);
        }
        puts("Simulator worker identity tests passed");
    }
}
