// SPDX-License-Identifier: BSD-3-Clause
#pragma once
#include <Security/Security.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// RADV reads this at Vulkan instance creation. The two attachment formats
// share the shader stages but require distinct native pipelines. Leave any
// explicit caller policy (including an empty value) intact.
static inline bool rn_sim_configure_nir_cache(bool metal_host) {
    if (!metal_host || getenv("RADV_PERFTEST")) return false;
    return setenv("RADV_PERFTEST", "nircache", 0) == 0;
}

// The cold system compositor states measured 580632 bytes of translated
// SPIR-V. Leave ordinary UI shaders lazy to avoid a burst of unused work.
static inline bool rn_sim_large_pipeline(uint64_t spirv_bytes) {
    return spirv_bytes >= 256u * 1024u;
}

// The first two large states cover the cold compositor and its alternate
// attachment format. Bound priority to those two admissions per process.
// A saturated queue must not consume a ticket. Never wrap back to startup.
static inline bool rn_sim_take_startup_ticket(_Atomic unsigned *used) {
    unsigned n = atomic_load_explicit(used, memory_order_relaxed);
    while (n < 2) {
        if (atomic_compare_exchange_strong_explicit(used, &n, n + 1,
                memory_order_relaxed, memory_order_relaxed)) return true;
    }
    return false;
}

// Xcode 26.5 XcodeSystemResources.pkg. Check the image, not getprogname()
// (which may have a per-device suffix), a bundle display name or a prefix.
#define RN_SIM_FRAMEWORK "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Versions/A/"
#define RN_SIM_DISCOVERY RN_SIM_FRAMEWORK "XPCServices/com.apple.CoreSimulator.CoreSimulatorService.xpc/" \
                         "Contents/MacOS/com.apple.CoreSimulator.CoreSimulatorService"
#define RN_SIM_XPC RN_SIM_FRAMEWORK "Resources/" \
                   "SimRenderingServices.simdeviceio/Contents/XPCServices/"
#define RN_SIM_METAL_HOST RN_SIM_XPC "SimMetalHost.xpc/Contents/MacOS/SimMetalHost"
static inline CFStringRef rn_sim_requirement(const char *path, uid_t uid, uid_t euid, uid_t owner) {
    if (!path || owner < 501 || uid != owner || euid != owner) return NULL;
    if (!strcmp(path, RN_SIM_DISCOVERY))
        return CFSTR("anchor apple and identifier \"com.apple.CoreSimulator.CoreSimulatorService\"");
    if (!strcmp(path, RN_SIM_METAL_HOST))
        return CFSTR("anchor apple and identifier \"com.apple.CoreSimulator.SimRenderingServices.SimMetalHost\"");
    if (!strcmp(path, RN_SIM_XPC "SimRenderServer.xpc/Contents/MacOS/SimRenderServer"))
        return CFSTR("anchor apple and identifier \"com.apple.CoreSimulator.SimRenderingServices.SimRenderServer\"");
    return NULL;
}

// Discovery exposes guest Metal at boot. Its live opt-in must fail closed
// without changing eligibility for either rendering worker.
static inline bool rn_sim_discovery_opted_in(const char *path, uid_t owner) {
    struct stat st;
    return owner >= 501 && !lstat(path, &st) && S_ISREG(st.st_mode) &&
           st.st_uid == owner && (st.st_mode & 07777) == 0600 &&
           st.st_nlink == 1 && st.st_size == 0;
}

static inline bool rn_sim_signed(CFStringRef spec) {
    SecRequirementRef requirement = NULL;
    if (!spec || SecRequirementCreateWithString(spec, kSecCSDefaultFlags, &requirement) != errSecSuccess)
        return false;
    SecCodeRef code = NULL;
    bool ok = SecCodeCopySelf(kSecCSDefaultFlags, &code) == errSecSuccess &&
              SecCodeCheckValidity(code, kSecCSDefaultFlags, requirement) == errSecSuccess;
    if (code) CFRelease(code);
    CFRelease(requirement);
    return ok;
}
