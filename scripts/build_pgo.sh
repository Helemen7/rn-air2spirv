#!/bin/bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Copyright (c) 2026 Felipe Eliseu
# Builds librn_m2rt.dylib with profile-guided optimization: an instrumented build runs the test programs of the RedNavi repository on the card, and the compiler then optimizes the library
# for what they did most. Run it on the machine with the card, in a logged-in session. Nothing is installed: only the test programs load the instrumented library.
# usage: scripts/build_pgo.sh REDNAVI [BUNDLE]
#   REDNAVI  a checkout of the RedNavi repository
#   BUNDLE   the plug-in whose other parts are used for the run (default: the installed one). Its librn_m2rt.dylib is replaced in a copy, so it has to fit rn-m2rt/include/rn_m2rt.h
# Needs rustup's llvm-tools component. The library is left where `cargo build --release` leaves it, the profile in rn-m2rt/target/pgo/m2rt.profdata
# and what it was made from in m2rt.txt next to it.
set -euo pipefail
[ $# = 1 ] || [ $# = 2 ] || { sed -n 's/^# usage/usage/p' "$0"; exit 1; }
rednavi=$(cd "$1" && pwd); bundle=${2:-/Library/GPUBundles/RedNaviMTLDriver.bundle}
[ -f "$rednavi/tools/rt_redirect.m" ] || { echo "$rednavi has no tools/rt_redirect.m"; exit 1; }
[ "$(uname -m)" = x86_64 ] || { echo "the profile has to be taken on the x86_64 machine with the card"; exit 1; }
grep -q 'rt_ca_test out.raw \[frames\]' "$rednavi/tools/rt_ca_test.m" || { echo "tools/rt_ca_test.m of $rednavi takes no number of frames: a newer RedNavi is needed"; exit 1; }
cd "$(dirname "$0")/../rn-m2rt"
profdata=$(rustc --print sysroot)/lib/rustlib/x86_64-apple-darwin/bin/llvm-profdata
[ -x "$profdata" ] || { echo "llvm-profdata is missing: rustup component add llvm-tools"; exit 1; }
out=$PWD/target/pgo; profile=$out/m2rt.profdata; run=$out/run
rm -rf "$run" "$profile" "$out/m2rt.txt"; mkdir -p "$run/raw"

# No --target in either build: it changes the names of the functions, and the profile is found by name.
LLVM_PROFILE_FILE="$run/build-%p.profraw" RUSTFLAGS="-Cprofile-generate=$run/raw" cargo build --release --locked --target-dir "$out/instrumented"

cp -R "$bundle" "$run/RedNaviMTLDriver.bundle"
lib=$(find "$run/RedNaviMTLDriver.bundle" -name librn_m2rt.dylib)
[ -f "$lib" ] || { echo "$bundle has no librn_m2rt.dylib, or more than one"; exit 1; }
cp "$out/instrumented/release/librn_m2rt.dylib" "$lib"
xattr -cr "$run/RedNaviMTLDriver.bundle"
codesign -f -s - --timestamp=none "$lib" "$run/RedNaviMTLDriver.bundle"

frameworks="-framework AppKit -framework CoreText -framework Foundation -framework IOSurface -framework Metal -framework QuartzCore -framework CoreImage -framework CoreGraphics -framework MetalPerformanceShaders"
programs="rt_present_test rt_surface_test rt_features_test icb_test function_table_test simd_test atomic_ops_test rn_speed_bench"      # none needs Xcode's metal compiler
for p in rt_ca_test rt_surface_bench $programs; do
    clang -arch x86_64 -mmacosx-version-min=14.0 -O2 -w -fobjc-arc $frameworks "$rednavi/tools/$p.m" -o "$run/$p"
done
clang -arch x86_64 -dynamiclib -fobjc-arc -framework Foundation "$rednavi/tools/rt_redirect.m" -o "$run/rt_redirect.dylib"

export LLVM_PROFILE_FILE="$run/raw/%m.profraw"      # one file for each build of the library: the runs are added up in it
# RN_RT_USE=1: a bundle that holds both plug-ins gives the old one to programs unless /Library/GPUBundles/rednavi-rt-apps exists, and the old one does not load this library.
train() {
    RN_RT_USE=1 DYLD_INSERT_LIBRARIES="$run/rt_redirect.dylib" RN_BUNDLE="$run/RedNaviMTLDriver.bundle" perl -e 'alarm 120; exec @ARGV' "$@" > "$run/log.txt" 2>&1 || { echo "failed: $*"; tail -5 "$run/log.txt"; exit 1; }
    grep -q "^redirected" "$run/log.txt" || { echo "$1 did not load the instrumented plug-in"; exit 1; }
}
# Core Animation draws most of a desktop. A start translates shaders, which is most of what a run of three frames does, so a few starts are enough and the frames need a long run.
for i in $(seq 5); do train "$run/rt_ca_test" "$run/picture.raw"; done
train "$run/rt_ca_test" "$run/picture.raw" 4000
for p in $programs; do train "$run/$p"; done
train "$run/rt_surface_bench" 200
ls "$run"/raw/*.profraw > /dev/null 2>&1 || { echo "no profile was written: the programs did not load $lib"; exit 1; }
"$profdata" merge -o "$profile" "$run"/raw/*.profraw
commit() { echo "$(git -C "$1" rev-parse HEAD)$([ -z "$(git -C "$1" status --porcelain --untracked-files=no)" ] || echo " with uncommitted changes")"; }
{
    echo "profile sha256  $(shasum -a 256 "$profile" | cut -d' ' -f1)"
    echo "rn-air2spirv    $(commit .)"
    echo "metal2vulkan    $(sed -nE 's/^source = "git.*metal2vulkan.*#([0-9a-f]{40})"$/\1/p' Cargo.lock | sort -u)"
    echo "rustc           $(rustc -V)"
    echo "RedNavi tools   $(commit "$rednavi")"
    echo "plug-in         $(dwarfdump --uuid "$bundle/Contents/MacOS/RedNaviMTLDriver" | cut -d' ' -f2), RADV $(dwarfdump --uuid "$(dirname "$lib")/libvulkan_radeon.dylib" | cut -d' ' -f2)"
    echo "taken           $(date -u +%Y-%m-%dT%H:%M:%SZ) on macOS $(sw_vers -productVersion)"
} > "$out/m2rt.txt"

RUSTFLAGS="-Cprofile-use=$profile" cargo build --release --locked
cat "$out/m2rt.txt"
echo "built $PWD/target/release/librn_m2rt.dylib"
echo "a later cargo build --release replaces it, unless RUSTFLAGS is -Cprofile-use=$profile"
