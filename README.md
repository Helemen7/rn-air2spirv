# rn-air2spirv

The part of the [RedNavi](https://github.com/Helemen7/RedNavi) Metal plug-in that turns Metal into Vulkan. `rn-m2rt/` is a C interface over [metal2vulkan](https://github.com/steelbrain/metal2vulkan)
and its runtime by Anees Iqbal (steelbrain): Metal libraries in, Vulkan work on RADV out. The plug-in's Objective-C classes (`RedNaviMTL/rt/` in the RedNavi repository) call it.

metal2vulkan is a dependency, unmodified, taken from the newest commit of its `master`; `rn-m2rt/Cargo.lock` holds which one, so that everybody builds the same. Every day the workflow
[`metal2vulkan`](.github/workflows/metal2vulkan.yml) looks for newer commits, builds this library with them and keeps one pull request (`bot/metal2vulkan`) up to date. A machine without the card cannot say
whether the pictures are still right, so that pull request is merged after `scripts/test_metal2vulkan.sh` of the RedNavi repository has passed. By hand: `scripts/update_metal2vulkan.sh [COMMIT]`, then
`scripts/check_build.sh`.

The earlier translator, which the old plug-in (`RedNaviMTL/compute.m`) loads as `librn_air2spirv.dylib`, is not in this branch. It is on [`legacy`](https://github.com/Helemen7/rn-air2spirv/tree/legacy), with its own licence notes and credits.

## Build

```sh
cd rn-m2rt
cargo build --release          # target/release/librn_m2rt.dylib
```

No LLVM and no external tools are needed. `rn-m2rt/include/rn_m2rt.h` is the interface. In the RedNavi repository, `make mtl-rt RN_M2RT=<path of rn-m2rt>` builds the plug-in with it.

`scripts/build_pgo.sh REDNAVI` builds the same library with profile-guided optimization. The profile comes from test programs of a RedNavi checkout, which an instrumented build runs: Core Animation through `CARenderer`,
surfaces and compute, but not the window server itself. It needs the machine with the card, the plug-in installed and `rustup component add llvm-tools`. The profile belongs to the source, to the commit in `Cargo.lock` and
to the compiler: take a new one when any of them moves. A later `cargo build --release`, which `scripts/test_metal2vulkan.sh` of RedNavi also runs, replaces the library with a plain one unless `RUSTFLAGS` is exported as the
script's last line says.

## Status

Run on one card, an RX 7800 XT on macOS 26.7.3 with RADV: the window server, applications, OpenGL games, Geekbench and MPSGraph. What works and what is missing is in RedNavi's `docs/RUNTIME_PLUGIN.md`;
what was found in metal2vulkan on the way is in [docs/upstream](docs/upstream/2026-12-26-findings.md).

## Licence

GNU Lesser General Public License v3.0 or later (`LICENSE`, `COPYING`). metal2vulkan is `GPL-2.0-or-later OR LGPL-3.0-or-later` and is taken under the LGPL option.

The RedNavi repository (GPL-3.0-only) includes none of this code: the plug-in links the library dynamically, and it can be replaced by a modified build.

## Credits

- **Anees Iqbal** (steelbrain): metal2vulkan and its runtime, which do the work.
- **Helemen7**: `rn-m2rt/`.
