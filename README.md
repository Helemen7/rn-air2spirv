# rn-air2spirv

The AIR to SPIR-V translator used by the [RedNavi](https://github.com/Helemen7/RedNavi) Metal plug-in: it takes one function of a Metal library (LLVM bitcode, "AIR") and returns a
validated Vulkan 1.2 SPIR-V module that RADV can run, plus the list of resources the kernel uses.

## Where the code comes from

- `translator/` is **metal2vulkan** by Anees Iqbal (<https://github.com/steelbrain/metal2vulkan>), in the version that NullMoth Systems ship in
  <https://github.com/nullmoth/nvidia-macos-driver> under `translator/`; the history of that directory is kept here with the original authors. Licence:
  **GNU Lesser General Public License v3.0 or later** (`LICENSE`, `COPYING`), as stated in NullMoth's `NOTICE`. Their changes are released under the same licence.
- `wrapper/` is NullMoth's C wrapper for their NVK-based plug-in. It is kept as imported and **not used** by RedNavi.
- `rn-capi/` is new, written for RedNavi, and under the same licence (it links the library): the C interface that the plug-in loads.

Nothing in the RedNavi repository (BSD-3-Clause) includes any of this code: the plug-in loads `librn_air2spirv.dylib` at run time (`RedNaviMTL/rn_air.h` there is the interface).
The two projects stay separate works; the library can be replaced by a modified build.

## Build

```sh
cd rn-capi
cargo build --release          # target/release/librn_air2spirv.dylib
```

The translator runs two external tools: `llvm-dis` (a recent LLVM; AIR bitcode is read through it) and `spirv-val` (SPIRV-Tools). Point `METAL2VULKAN_LLVM_DIS` and `METAL2VULKAN_SPIRV_VAL`
at them, or put them on `PATH`, or next to the library (the RedNavi plug-in sets the variables from there). With MacPorts: `llvm-19` (the binary is `llvm-dis-mp-19`) and `spirv-tools`.

## The interface (`rn-capi/src/lib.rs`)

```c
int  rn_air_translate(const void *bitcode, size_t bytes, const char *entry, rn_air_kernel_info *info,
                      uint32_t **spirv, size_t *spirv_bytes, char *err, size_t errlen);
void rn_air_free(uint32_t *spirv, size_t bytes);
```

Compute kernels only for now. They are translated with `KernelDispatch::Workgroups` (Metal's `dispatchThreadgroups:` covers whole threadgroups): storage buffers at set 0, binding
numbers reported in `info`, the threadgroup size as specialization constants 0, 1, 2, no push constants. Kernels that use textures, samplers or other resources are refused
with a message. Not covered: `dispatchThreads:` with a grid that is not a multiple of the threadgroup, function constants, argument buffers, textures.

## Status

Tested (2026-11-05) on one kernel (`v[i] = i * 3 + constant`, built with `xcrun metal`): translated, accepted by `spirv-val` for Vulkan 1.2. Not yet run on the GPU through the plug-in.
metal2vulkan describes itself as alpha; anything beyond that kernel is unverified.
