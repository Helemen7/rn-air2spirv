# Moving to upstream metal2vulkan

State on 2026-12-26. `rn-m2v/` is a second translator library over upstream metal2vulkan. It covers compute kernels with buffers and
is **not** used by the RedNavi plug-in. `rn-capi/` with `translator/` stays the default and is unchanged.

It ran on an Intel Mac with Mesa's lavapipe and on an RX 7800 XT with RedNavi's RADV (compute kernels with buffers only, through
`m2v_compare`). Inside the plug-in nothing ran.

## Pin

`metal2vulkan` at `219300f541ef4a8f75b1ebcd1290dc5cc7a58b22` (<https://github.com/steelbrain/metal2vulkan>, by Anees Iqbal /
steelbrain), a git `rev` dependency, unmodified, used through its public API. The same commit is pinned by
<https://github.com/steelbrain/reims-vgpu>. Its licence is `GPL-2.0-or-later OR LGPL-3.0-or-later`; we take the LGPL option.

To bump: change `rev` in `rn-m2v/Cargo.toml`, run `cargo update -p metal2vulkan`, commit `Cargo.lock`, build, then repeat the
checks under "Measurements". A change of upstream's `PushField`, `BindingSource` or `RuntimeFact` must be handled in
`rn-m2v/src/lib.rs`; unknown values are refused at compile time.

## Where the vendored copy came from

NullMoth's import (`2e55904`) matches no upstream commit: 16 of its 354 files exist anywhere in upstream history. The closest commit by
Rust diff is `43c46ac8a` (2026-09-06), with 46,762 changed lines over 259 files. This is an inference, not a recorded origin.
NullMoth-only files include `mesh_lower.rs`, `ray_query.rs`, `b78_tcg.rs`, `ift_runtime.rs` and `passes/byte_words.rs`.

### Changes made after the import

"Translates" means: upstream's CLI produced SPIR-V that `spirv-val` accepts, for the input of that change's test. It does not mean the
output computes the right result. Fragment inputs were paired with a generated vertex function.

| Change | Status against upstream | Evidence |
|---|---|---|
| Plan cache, Fx hashing, planner reuse (modest-tao) | not applicable | performance of code upstream replaced; see timing |
| `icmp` on `i1` vectors (advokat11) | translates | `bool_vector_compare` |
| Immutable local pointer fields (Geek) | translates | 5 kernel fixtures |
| Instruction metadata in AIR (fayzetwin) | translates | `instruction_metadata` |
| `gather_compare` on depth (mickys) | translates | `shadow_taps` |
| Sampler arrays and phis, ANGLE texture environment | translates | `lights_env`, `lights_env_after_field` |
| Nested struct vector load, byte reads through a word aggregate, padding `memset` | translates | their tests |
| Stage output type alias | translates | `record_return` |
| OpenCL helpers, image element, work size | translates | their tests |
| Function constants by index and name, `static_init`, LLVM folding | native upstream for constants; `static_init` not checked | upstream fixture kernels with constants pass |
| Stitching of Metal stitched functions | **still needed** | upstream has no stitching generator (`docs/METAL-COVERAGE.md`: missing) |
| OpenGL path: modules with language `OpenGL GLSL` | **blocked** | upstream refuses them: `Abi(BadValue)`, key `air.language_version`; with the string changed to Metal they also need a vertex descriptor, not tried further |
| Cube arrays, image selects, `fcmp ord/uno`, loop exits, `fast_ldexp`, phi of textures, cube-as-array, rate maps, `gld.*` helpers, empty inline assembly, constant buffers, single-field struct alloca | not checked | no standalone input; needs a case each |

## Interface: upstream against the plug-in

| Topic | Upstream | RedNavi today (`rn_air.h`, `rn_vk.c`) | In `rn-m2v` |
|---|---|---|---|
| Buffers | set 0 storage/uniform descriptors, or device addresses in push constants | descriptors by `[[buffer(n)]]` | done |
| Textures, samplers | only identity arrays in set 1, named by 64-bit resource IDs in push | per-slot descriptors; bindless heap at set 2 | not done |
| Argument buffers | the same resource IDs; `Function::argument_buffer_layout` | own layout code and set 2 | not done |
| Function constants | `FunctionConstantValues` | by index and name | done |
| Threadgroup size | specialization constants; edge regions of `dispatchThreads` get their own | one module per size | done |
| `[[threadgroup(n)]]` lengths | specialization constants | same idea | done |
| Visible functions, function tables | `LinkedFunctions` | linked through LLVM text | not done |
| Stitching | none | `stitch.rs` | not done |
| Vertex input, colour formats, raster samples | pipeline descriptor; fragment compiles with its vertex function | per function | not done |
| Errors at run time | `RuntimeFact`s the caller must honour | none | unknown facts refused |

The C ABI is new (`RN_M2V_ABI` 2, `rn-m2v/include/rn_m2v.h`) and shares no symbol with ABI 1. The current plug-in given this library
fails in `rn_air.c` because `rn_air_translate_stage` is missing, so it cannot bind wrongly. That path was read, not run.

### Plug-in work this needs

1. Heap at set 1 in upstream's layout: sampled images 65536, storage images 65536, three sampler bindings of 4000, two texel-buffer
   bindings of 65536, element 0 null, partially bound and update-after-bind. Our heap is at set 2 with 131072 images and 2048
   samplers, compute stage only. The allocator can be kept (null slot 0 already), but it needs one free list per index class.
2. Slot release only after the GPU work using it has retired. Today `bindless_release` recycles a slot at once.
3. Instance `apiVersion` 1.2 or higher (today 1.1), and every feature `rn_m2v_device_enables` returns (today the plug-in enables a
   short fixed list).

## LLVM

The new path needs no `llvm-dis`, no `spirv-val` and no LLVM library: the dylib links only libSystem, and the 319-row comparison gave
the same counts with an empty `PATH` and no `METAL2VULKAN_*` variable (bitcode inputs prepared beforehand). libLLVM still cannot be
removed from the product:

| Use | Upstream replacement | Blocks removal |
|---|---|---|
| Stitching and DAG functions (`stitch.rs`, `llvmc.rs`, `bufarray.rs`) | none for stitching | yes |
| Visible function linking (same files) | `LinkedFunctions` | until wired into the ABI |
| Function-constant folding (`reduce.rs`) | native constants | no, on the new path |
| Plug-in visible-function reflection (`rn_visible_reflection.inc`) | `Function::reflection` may cover it, not compared | unknown |
| Plug-in OpenGL path (`compute.m`) | none; uses Apple's own LLVM container, not ours | no for our libLLVM, but blocked by the language check above |

## Translator only (A) or upstream's runtime (B)

A: keep our Objective-C layer and `rn_vk.c`, take upstream's translator, move the plug-in to set 1. B: run our Objective-C layer on
`metal2vulkan-runtime` in the same process, as `reims-vgpu`'s host library does for a guest.

The runtime refuses a device below its floor (`crates/metal2vulkan-runtime/README.md`, "Floor"). Against RADV on RDNA 3 as RedNavi
builds it:

| Floor item | Expectation | How sure |
|---|---|---|
| Vulkan 1.3; `bufferDeviceAddress`, descriptor indexing set, 8/16-bit, memory model, timeline semaphores, synchronization2, dynamic rendering, tessellation and the other core features | RADV offers them on RDNA 3 | version 1.4.366 and the subgroup range (32 to 64) read on our build; the rest from RADV's general support |
| `VK_EXT_robustness2` with `nullDescriptor`, `VK_EXT_line_rasterization` | `robustness2` and `nullDescriptor` offered; line rasterization expected | the first read on our build |
| `VK_KHR_surface`, `VK_KHR_swapchain` | offered | read on our build |
| `VK_KHR`/`EXT_calibrated_timestamps` | optional in effect; `mesa-bridge` does not answer the GPU timestamp query | hardware |
| `external_memory_host` | used by us already | verified in daily use |
| External fd, dma-buf, DRM modifiers | listed "where listed"; the bridge has none | code (`mesa-bridge/README.md`) |
| Sparse resources | off in our build; Metal sparse textures would not work | code |

B would replace pipeline creation, encoders, the heap, render passes and synchronisation. We would have to port, on the runtime's own
device: IOSurface sharing, presentation to WindowServer, VCN video decode, memory budget and residency, MPS stitching, and the OpenGL
path. None of these has an equivalent in the runtime.

**State: open, to be decided with a prototype.** The first recommendation was A, partly because the runtime might not start on our driver.
It does (2026-12-26, RX 7800 XT, upstream's conformance suite in processes of 12 cases, no GPU reset):

| cases | same as Metal's recording | with a difference or a refusal | device lost |
|---|---|---|---|
| 2,924 | 2,553 | 352 (73 of them also on lavapipe) | 19 |

- 18 of the 19 end with `The CS has been rejected (-22)`, all cases that use object or mesh functions. The likely reason is that RADV
  submits an object function's work on the compute and graphics queues together and our bridge has no such submission; not confirmed.
  In one process for the whole suite, the first of them makes every later case fail.
- The 352 are not sorted yet. Among them are ASTC (42 refusals), extended-range and YCbCr sampling, NaN bits and small rounding steps.

The suite does not test speed, WindowServer, presentation, IOSurface sharing or video. A prototype should run one application's compute
work through the runtime, inside the plug-in and behind a switch, and compare time and results with the current path.

## Coverage of `rn-m2v`

| Feature | State |
|---|---|
| Compute, buffers, inline bytes, function constants, threadgroup memory, `dispatchThreads`, buffer offsets | right results on lavapipe and on the RX 7800 XT |
| SIMD-group operations | right on lavapipe, including its emulated form; a threadgroup size that needs a multiple of 8 and is not one is refused |
| Textures, samplers, texture queries, imageblocks, stage input, argument buffers | refused, or translated and not run |
| Vertex, fragment, visible functions, stitching, buffer arrays | not in the ABI |

This is **less** than the old library covers. It is not a replacement yet.

## Measurements

Prerequisites: Rust 1.98 or later, MacPorts `llvm-22`, `spirv-tools`, a Vulkan driver (`VK_DRIVER_FILES`), upstream checked out at the
pin in `../metal2vulkan-upstream`.

```sh
(cd rn-capi && cargo build --release)
(cd rn-m2v && cargo build --release)
(cd rn-m2v/compare && cargo build --release)
export PATH=/opt/local/libexec/llvm-22/bin:/opt/local/bin:$PATH DYLD_FALLBACK_LIBRARY_PATH=/opt/local/lib
export VK_DRIVER_FILES=<icd.json>
C=../metal2vulkan-upstream/crates/metal2vulkan-conformance
rn-m2v/compare/target/release/m2v_compare $C $C/../metal2vulkan-validation/fixtures/public/engine \
    <old librn_air2spirv.dylib> rn-m2v/target/release/librn_m2v.dylib compare.tsv
```

Put `libLLVM.dylib` and `libSPIRV-Tools.dylib` next to the old library, as the product ships them. `rn-m2v/compare/timing.py`
documents its own arguments.

### Upstream's conformance suite

It tests upstream's translator and runtime, **not** our library or plug-in. In the upstream checkout:

```sh
RUSTUP_TOOLCHAIN=stable RUSTC_BOOTSTRAP=1 cargo run --release -p metal2vulkan-conformance --bin conformance -- replay --cpu
```

On lavapipe (built with `-Dplatforms=macos`, for `VK_KHR_surface`) it replayed about 2,924 cases and exited 1: 74 cases have gaps its
ledger does not list (63 divergent, 11 refused), mostly blending, `ARGB8`, ASTC and bicubic on this driver.

`m2v_compare` is our way to send the same fixture kernels through both of our libraries, against the answers Metal recorded. It sets up
buffers only, and it imitates the plug-in's binding for the old library, so an old `WRONG` can be the harness and not the translator.

### On the RX 7800 XT (2026-12-26)

319 rows, each in its own process, buffers in video memory (`M2V_COMPARE_VRAM=1`):

| | pass | wrong | refused | translated, not run | tool | GPU hangs |
|---|---|---|---|---|---|---|
| `rn-m2v` | 149 | 0 | 99 | 69 | 2 | 0 |
| old library | 45 | 88 | 39 | 145 | 2 | 3 |

- The three hangs repeat: `fixture-rows-attend` ("a sum in a loop of eight", "a sum outside every loop") and `fixture-ab-pointers`
  ("words behind a pointer converted to an integer"). The kext's graphics-queue reset recovered each one.
- RADV answers `DeviceProfile::binds_kernel_buffers`, lavapipe does not. So on RADV a kernel needs `robust_storage_buffers`
  (`VkPipelineRobustnessCreateInfo`), and each storage descriptor covers the Metal buffer from its first byte, with the whole bind
  offset in the push data: Metal lets a kernel read before the bind offset.
- With the buffers in host memory one row is wrong, "thirty two threads race on four atomics": the integer XOR and SUB are lost, the
  fetch-add and the compare-and-swap loop are not. PCIe has no other atomics. The plug-in's shared buffers are not affected
  (nine operations checked with a Metal program).

## To test on the RX 7800 XT

1. Check `rn_m2v_device_enables` against what RADV reports.
2. Repeat the timing script on the desktop.
