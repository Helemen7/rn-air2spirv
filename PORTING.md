# Porting the shell to metal2vulkan 0.2.0 (native bitcode)

Status: vendored, API mapped, not yet wired. `src/lib.rs` still drives the 0.1.x tree in
`translator/` (which now disassembles bitcode in-process through LLVM's C API — feature
`llvm-inproc`, no external tools needed; verified: `rn_direct` translated
`SimpleVertexShadow.bc` to SPIR-V with `METAL2VULKAN_NO_VALIDATE=1` and no llvm-dis on PATH).

## Why 0.2.0

`m2v/crates/metal2vulkan-air` parses AIR bitcode natively in Rust (container, bitstream,
bitcode, typed IR). No LLVM, no `.ll` text, no child processes — the sandbox-safe path by
construction, and the actively developed upstream. Dual-licensed GPL-2.0-or-later OR
LGPL-3.0-or-later; we take the LGPL option, notices kept (`m2v/LICENSE*`).

## The 0.2.0 path for our C ABI

```
bitcode bytes (what the plug-in already hands us)
  -> EntryDescriptor::new(bytes, EntryRef::Name(entry))   // bare module, no metallib parse
  -> descriptor.constants = FunctionConstantValues          // with_index/with_name
  -> profile.compile_entry(&descriptor, &LoweringInputs::new(), &Budget::standard())
  -> CompiledFunction
  -> profile.link_standalone(&compiled) -> StandaloneModule { words: Vec<u32>, layout: PipelineLayout }
```

- `DeviceProfile` comes from `Device::new(DeviceDescription, DevicePolicy::default()).profile()`.
  `DeviceDescription` fields are all `pub`; `DeviceDescription::new(ApiVersion)` defaults the
  rest. Upstream loads profiles from Khronos JSON (`from_khronos_json`); validation's
  `profiles/lavapipe.json` + `vk12-floor.json` are the templates (not vendored — the
  validation crate is not). For RADV NAVI33 build the description from `vulkaninfo` caps or
  use `DeviceDescription::query` (feature `ash`) against the live RADV device.
- SPIR-V words: `link_standalone().words` (u32 LE words; our ABI wants `*mut u32` + byte
  count — direct).
- `KernelFacts.work_group_size` exists on the artifact but has no public accessor seen;
  fall back to scanning the SPIR-V for `OpExecutionMode LocalSize` if needed.

## Reflection -> rn_air_kernel_info

- `compiled.slots() -> &BTreeMap<SlotRef, SlotInterface>`: `SlotRef{stage, class, index}` —
  index IS the Metal `[[buffer(n)]]/[[texture(n)]]/[[sampler(n)]]` index (our `metal_index`).
  `SlotInterface::{Buffer{access,..}, Texture{texture_type, access,..}, Sampler}` gives kind
  and writability.
- `module.layout.sets` -> `DescriptorSetLayout{set, bindings: Vec<DescriptorBinding>}`;
  `DescriptorBinding{binding, ty: vk::DescriptorType, source: BindingSource}` — join to slots
  via `BindingSource::Buffer/Texture(SlotRef)`. **The new layout puts everything in set 0**
  (set 1 is the handle heap only): the plug-in's per-stage sets (vertex/kernel 0, fragment 1,
  color inputs 3) must be reworked to one dense set 0 — plug-in-side change, not just shell.
- `StageInterface.threadgroup: Vec<ThreadgroupArgument>` exists on the artifact
  (`pub(crate)` reachability TBD); `[[threadgroup(n)]]` lengths are `RuntimeFact`s bound at
  dispatch, not baked lengths — the `rn_air_tg` contract needs re-mapping (probably
  specialization or push data; check `pipeline::facts`).

## Known gaps to close

1. **Function constant types**: `FunctionConstantValue{ty: metal::DataType, bytes}` is
   type-checked against the declaration (`canon/fc.rs` -> `FunctionConstantType`). Our
   `rn_air_const` carries only index/name/size/data — no type. Get declared types from
   `Library::from_air(bytes)` -> `function(name)` reflection (`function_constants`), or decode
   via the public `metal2vulkan-air` crate (it is a separate published crate we can depend on).
2. **Vertex `[[attribute]]` / stage_in fetch**: vertex functions may answer
   `NeedsInput(StageInputDescriptor)`; `LoweringInputs.vertex_fetch`/`stage_input` must be
   filled from the plug-in's vertex descriptor (validation's `implied_descriptor` is the
   reference, not vendored).
3. **Render-target locations, vertex/instance-index flags**: not confirmed reachable from
   `CompiledFunction`'s public API; `interface.io` (`StageIo`) is the source but its accessor
   is `pub(crate)`. May need SPIR-V decoration scan or an upstream ask.
4. **Push constants**: kernel dispatch push layout differs from the old 48-byte convention;
   `PipelineLayout.push_constants`/`PushPlacement` describe the new one — plug-in binder work.
5. **DeviceProfile for RADV**: pick caps carefully — the profile decides which SPIR-V
   capabilities the module may use; over-claiming breaks on RADV, under-claiming loses
   features.

## Files

- `m2v/` — vendored `metal2vulkan` + `metal2vulkan-air` 0.2.0 (mini workspace; upstream
  `workspace = true` inheritance kept). Sync by diffing against
  `/Users/Shared/rednavi-air/metal2vulkan` (public checkout).
- `translator/` — the 0.1.x tree + `llvm-inproc` (LLVM C API bitcode disassembly, feature-gated;
  `RN_LLVM_LIB_DIR` or `../llvm/LLVM-19.1.7-macOS-X64/lib`, archives are LLVM-release `.a`
  bitcode lowered by the Apple linker — see `translator/build.rs`).
- `src/lib.rs` — C ABI shell (currently the 0.1.x path).
