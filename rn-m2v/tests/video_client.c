#include "../plugin/video_client.h"
#include <assert.h>
#include <stdio.h>

int main(void) {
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
