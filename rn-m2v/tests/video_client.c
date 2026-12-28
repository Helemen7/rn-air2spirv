#include "../plugin/video_client.h"
#include <assert.h>
#include <stdio.h>

#ifdef __APPLE__
static void test_policy(void) {
    RNVideoDecision signed_file = {21399, 2047075, 50, 7000000001ULL, 8000000002ULL, 1};
    struct stat dir = {.st_mode=S_IFDIR, .st_dev=16777228, .st_ino=21399};
    struct stat file = {.st_mode=S_IFREG, .st_dev=16777228, .st_ino=2047075, .st_size=50,
                        .st_mtimespec={7,1}, .st_ctimespec={8,2}};
    assert(rn_policy_matches(signed_file, &dir, &file));
    dir.st_dev=16777223;
    assert(!rn_policy_matches(signed_file, &dir, &file));
    file.st_dev=dir.st_dev;
    assert(rn_policy_matches(signed_file, &dir, &file));
    RNVideoDecision changed = signed_file;
    changed.allow=0;
    assert(!rn_policy_matches(changed, &dir, &file));
    assert(!rn_policy_matches((RNVideoDecision){0}, &dir, &file));
    changed=signed_file; changed.parent_ino++;
    assert(!rn_policy_matches(changed, &dir, &file));
    changed=signed_file; changed.ino++;
    assert(!rn_policy_matches(changed, &dir, &file));
    changed=signed_file; changed.size++;
    assert(!rn_policy_matches(changed, &dir, &file));
    changed=signed_file; changed.mtime++;
    assert(!rn_policy_matches(changed, &dir, &file));
    changed=signed_file; changed.ctime++;
    assert(!rn_policy_matches(changed, &dir, &file));
    file.st_mode=S_IFLNK;
    assert(!rn_policy_matches(signed_file, &dir, &file));
    file.st_mode=S_IFREG; dir.st_mode=S_IFLNK;
    assert(!rn_policy_matches(signed_file, &dir, &file));
}
#endif

int main(void) {
#ifdef __APPLE__
    test_policy();
#endif
    char *args[] = {"test", "--type=gpu-process", "--no-first-run", NULL};
    const char *name = "Google Chrome Helper (Aperitif)";
    assert(rn_chrome_gpu(name, 3, args));
    assert(rn_chrome_gpu("Google Chrome Helper (GPU)", 3, args));
    assert(rn_chrome_gpu("Google Chrome Helper", 3, args));
    assert(!rn_chrome_gpu(name, 1, args));
    assert(!rn_chrome_gpu("WindowServer", 3, args));
    assert(!rn_chrome_gpu("Google Chrome Helper (Aperitif Renderer)", 3, args));
    assert(!rn_chrome_gpu("Google Chrome", 3, args));
    assert(!rn_chrome_gpu(NULL, 3, args));
    args[2] = "--type=renderer";
    assert(!rn_chrome_gpu(name, 3, args));
    args[2] = "--disable-accelerated-video-decode";
    assert(!rn_chrome_gpu(name, 3, args));
    args[2] = "--disable-gpu";
    assert(!rn_chrome_gpu(name, 3, args));
    args[1] = "--type=utility";
    assert(!rn_chrome_gpu(name, 2, args));
    puts("Chrome video client admission checks passed");
}
