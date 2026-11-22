# rn-air2spirv

The AIR to SPIR-V translator of the RedNavi Metal plug-in, as a component of its own.

`RedNaviMTL/rn_air.h` in the RedNavi repository is the interface: the plug-in hands over one
Metal function at a time (AIR bitcode, stage, function constants, threadgroup lengths) and gets
back a SPIR-V module plus a plain description of what the module binds. This repository builds
`librn_air2spirv.dylib`, the shared library that answers it; the plug-in `dlopen`s it at run time
from the `vk` directory of its bundle.

## Layout

- `src/lib.rs` — the shell: the C interface of `rn_air.h`, driving the translator crate.
- `translator/` — the translator itself, the `metal2vulkan` crate (LGPL-3.0-or-later): NullMoth's
  `translator/` directory of `nvidia-macos-driver`, based on metal2vulkan by Anees Iqbal
  (<https://github.com/steelbrain/metal2vulkan>), with the RedNavi changes:
  - `fc_air_specialize`: the predicate of a function constant is read from the static initializer;
  - the translator works without its external tools (`METAL2VULKAN_NO_VALIDATE`);
  - `native/inline.rs`: an inlining budget that resumes after the last replacement (carried over
    uncommitted from the source tree of 2026-11-16; builds and translates correctly, kept for now).

`COPYING` and `LICENSE` of `translator/` are the licence texts that travel with the library.

## Build

```
cargo build --release
codesign -s - -f target/release/librn_air2spirv.dylib
```

The plug-in checks the Mach-O UUID of the library it loads (`translator_matches_abi` in
`RedNaviMTL/rn_air.c`), and the RedNavi `Makefile` checks the SHA-256 of the signed file
(`RN_AIR_ADHOC_HASH` / `RN_AIR_ALLOWED_HASH`). A self-built library needs both updated before it
can ship in the bundle.

## Verified

2026-11-22, first build from this tree: `tools/air_batch` of the RedNavi repository over the
x86_64 slice of `QuartzCore.framework/Resources/default.metallib` translated the first 60
functions as 22 vertex, 37 fragment and 1 kernel with zero failures — the same result the
paired upstream build records in `docs/M6_AIR_TRANSLATOR_LICENCE.md`.

`rn_air_translate_stage_tg` was added the same day: all 18 kernels of that library translate
through it, three report a `RN_AIR_THREADGROUP_BUFFER` binding whose `dim` is the byte length
passed in `rn_air_tg`. `rn_air_stage_for_prewarm` and `rn_air_translate` are plug-in-side
wrappers in `RedNaviMTL/rn_air.c` and need no export here.
