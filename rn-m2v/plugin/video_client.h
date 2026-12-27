#pragma once
#include <stdbool.h>
#include <string.h>

// Chrome also uses helpers for rendering web content and for network services.
// Match the GPU process only. The caller still checks the device gate.
static inline bool rn_chrome_gpu(const char *name, int argc, char *const *argv) {
    if (!name || !argv ||
        (strcmp(name, "Google Chrome Helper") &&
         strcmp(name, "Google Chrome Helper (GPU)") &&
         strcmp(name, "Google Chrome Helper (Aperitif GPU)") &&
         strcmp(name, "Google Chrome Helper (Aperitif)"))) return false;
    bool gpu = false;
    for (int i = 1; i < argc && argv[i]; ++i) {
        if (!strncmp(argv[i], "--type=", 7)) {
            if (gpu || strcmp(argv[i], "--type=gpu-process")) return false;
            gpu = true;
        }
        if (!strcmp(argv[i], "--disable-accelerated-video-decode") ||
            !strcmp(argv[i], "--disable-gpu")) return false;
    }
    return gpu;
}
