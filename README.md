# rn-air2spirv

The AIR to SPIR-V translator used by the [RedNavi](https://github.com/Helemen7/RedNavi) Metal plug-in: it takes one function of a Metal library (LLVM bitcode, "AIR") and returns a
validated Vulkan 1.2 SPIR-V module that RADV can run, plus the list of resources the kernel uses.

## Where the code comes from

- `translator/` is **metal2vulkan** by Anees Iqbal (<https://github.com/steelbrain/metal2vulkan>), in the version that NullMoth Systems ship in
  <https://github.com/nullmoth/nvidia-macos-driver> under `translator/`; the history of that directory is kept here with the original authors. Licence:
  **GNU Lesser General Public License v3.0 or later** (`LICENSE`, `COPYING`), as stated in NullMoth's `NOTICE`. Their changes are released under the same licence.
- `wrapper/` is NullMoth's C wrapper for their NVK-based plug-in. It is kept as imported and **not used** by RedNavi.
- `rn-m2v/` is new: a second library over **upstream** metal2vulkan, pinned to `219300f541ef4a8f75b1ebcd1290dc5cc7a58b22` and not
  modified. It covers compute kernels with buffers only and is not used by the plug-in yet. See [docs/METAL2VULKAN.md](docs/METAL2VULKAN.md)
  for the pin, how to bump it, its coverage, the conformance command and what is not verified. It needs no `llvm-dis` or `spirv-val`.
- `rn-capi/` is new, written for RedNavi, and under the same licence (it links the library): the C interface that the plug-in loads.

Nothing in the RedNavi repository (GPL-3.0-only) includes any of this code: the plug-in loads `librn_air2spirv.dylib` at run time (`RedNaviMTL/rn_air.h` there is the interface).
The two projects stay separate works; the library can be replaced by a modified build.

## Build

The library the plug-in uses (the default):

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

Besides compute kernels (`rn_air_translate`), the library translates vertex and fragment functions (`rn_air_translate_stage`, fragment functions in descriptor set 1) and takes
function constants by index and by name (`rn_air_translate_stage_fc`). The raster sample count of a pipeline goes in bits 8 and up of the stage word, for `air.get_num_samples`; a
caller finds out whether a build reads it by looking up `rn_air_raster_samples_supported`. The info struct reports the resources a function uses (buffers, textures, samplers,
`[[color(n)]]` inputs as binding kind 6). Other entry points exist for the RedNavi plug-in (prepared LLVM text, `RN_AIR_CACHE_ONLY`); `rn-capi/src/lib.rs` is the reference.

## Status

What this branch (`stitching`) does, and where it has been run: on one machine (RX 7800 XT on macOS, through the RedNavi Metal plug-in and RADV), as of 2026-11-28.

- Compute, vertex and fragment functions translate; the Metal test suite of the RedNavi repository passes (19 of 19), and the Geekbench GPU workloads and WebGL in Brave run on it.
- MetalPerformanceShaders graphs: stitched functions (sret callees, INPUT arguments, built-in function constants), visible functions linked into a kernel, buffer arrays (`array_ref<void>`,
  MPSNDArray kernels) lowered to one buffer argument per element, byte vectors reinterpreted as integers, PCIe atomics, multisampled textures.
- DaVinci Resolve's display shader loads a float4 through structs that wrap an int array: `translator/tests/nested_struct_vector_load.rs`. It is the only test added by this
  work that runs under `cargo test`; everything else was checked on the GPU through the plug-in, not by tests in this repository.
- Not covered or known to fail: `maxpool` (MPSGraph) does not translate (a buffer array index that is not constant), and `avgpool3` (`ndArrayPooling_tgMem`) hangs the GPU. `dispatchThreads:` with a grid
  that is not a multiple of the threadgroup is not covered.
- metal2vulkan describes itself as alpha.

### Other work, not in this branch

darrenintr (GitHub `@darrenintr`) wrote the translator's other line of work on the branches `for-darren` and `translator(darren)` of this repository: the 0.2.0 API port (native function
constants, render-state lowering, full reflection), the fixes for the native translator's ABI, varying, push-constant and Vulkan 1.2 mismatches, a 2.2 times faster cold translation of a
render pipeline pair, borrowed Vulkan handles (`rn_air_set_vk_device`), and Vulkan 1.3 lowering with UBO descriptors and subgroup size control (ABI v3, 2026-11-27). None of it is merged
into `stitching`, and `stitching` has not been run against it: the two lines have diverged, and merging them is still to be done. The RedNavi plug-in's use of ABI v3 is not integrated either.

## Credits

- **Anees Iqbal** (steelbrain): metal2vulkan. **NullMoth Systems**: the version and the history of `translator/` kept here.
- **darrenintr**: the translator work described above, and the first working version of the translator for the Metal plug-in on the RX 7600.
- **Helemen7**: `rn-capi/` and the changes for MetalPerformanceShaders, stitching and buffer arrays on this branch.
