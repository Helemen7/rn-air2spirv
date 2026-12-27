// SPDX-License-Identifier: BSD-3-Clause
#pragma once
#include <Security/Security.h>
#include <stdbool.h>
#include <string.h>
#include <unistd.h>

enum { RNPlayerImmediate = 1, RNPlayerMeasure = 2 };
__attribute__((visibility("hidden"))) unsigned rn_player_options(void);

// Native Metal admission is independent of the optional FX descriptor hooks.
// Check the running code, so an app update does not require pinning an inode
// and a similarly named helper cannot opt itself in via its environment.
static inline bool rn_player_path(const char *path, uid_t uid) {
    return uid != 0 && path &&
        !strcmp(path, "/Applications/Roblox.app/Contents/MacOS/RobloxPlayer");
}

static inline SecRequirementRef rn_player_requirement(void) {
    SecRequirementRef requirement = NULL;
    OSStatus status = SecRequirementCreateWithString(
        CFSTR("anchor apple generic and identifier \"com.roblox.RobloxPlayer\" "
              "and certificate leaf[subject.OU] = \"2CFABCH843\""),
        kSecCSDefaultFlags, &requirement);
    return status == errSecSuccess ? requirement : NULL;
}

static inline bool rn_signed_player(void) {
    SecCodeRef code = NULL;
    if (SecCodeCopySelf(kSecCSDefaultFlags, &code) != errSecSuccess) return false;
    SecRequirementRef requirement = rn_player_requirement();
    bool matches = requirement &&
        SecCodeCheckValidity(code, kSecCSDefaultFlags, requirement) == errSecSuccess;
    if (requirement) CFRelease(requirement);
    CFRelease(code);
    return matches;
}
