#pragma once
#include <stdbool.h>
#include <string.h>
#ifdef __APPLE__
#include <stdint.h>
#include <sys/stat.h>

typedef struct {
    uint64_t parent_ino, ino, size, mtime, ctime, allow;
} RNVideoDecision;

// Compare the live device IDs with each other. APFS can assign another
// device number to the same volume on the next boot.
static inline bool rn_policy_matches(RNVideoDecision v, const struct stat *dir, const struct stat *st) {
    return v.allow && v.ino && S_ISDIR(dir->st_mode) && S_ISREG(st->st_mode) &&
        dir->st_dev == st->st_dev && dir->st_ino == v.parent_ino &&
        st->st_ino == v.ino && (uint64_t)st->st_size == v.size &&
        st->st_mtimespec.tv_sec * 1000000000ULL + st->st_mtimespec.tv_nsec == v.mtime &&
        st->st_ctimespec.tv_sec * 1000000000ULL + st->st_ctimespec.tv_nsec == v.ctime;
}
#endif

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
