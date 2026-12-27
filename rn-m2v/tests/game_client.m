// SPDX-License-Identifier: BSD-3-Clause
// No Metal device or ICD. An optional path checks a signed Player on disk.
#import <Foundation/Foundation.h>
#include "../plugin/game_client.h"
#include <assert.h>

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        const char *game = "/Applications/Roblox.app/Contents/MacOS/RobloxPlayer";
        assert(rn_player_path(game, 501));
        assert(!rn_player_path(game, 0));
        assert(!rn_player_path(NULL, 501));
        assert(!rn_player_path("RobloxPlayer", 501));
        assert(!rn_player_path("/tmp/Roblox.app/Contents/MacOS/RobloxPlayer", 501));
        assert(!rn_player_path("/Applications/Roblox.app/Contents/MacOS/RobloxCrashHandler", 501));
        assert(!rn_player_path("/Applications/Roblox.app/Contents/MacOS/RobloxMenuBar.app/Contents/MacOS/RobloxMenuBar", 501));
        assert(!rn_signed_player());
        SecRequirementRef req = rn_player_requirement();
        assert(req);
        if (argc == 2) {
            NSURL *url = [NSURL fileURLWithPath:@(argv[1])];
            SecStaticCodeRef app = NULL;
            assert(SecStaticCodeCreateWithPath((__bridge CFURLRef)url, kSecCSDefaultFlags, &app) == errSecSuccess);
            assert(SecStaticCodeCheckValidity(app, kSecCSDefaultFlags, req) == errSecSuccess);
            CFRelease(app);
        }
        CFRelease(req);
        puts("Native player identity tests passed");
    }
}
