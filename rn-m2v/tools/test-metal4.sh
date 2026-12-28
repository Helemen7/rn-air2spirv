#!/bin/bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# CPU tests only. On a Mac build the offscreen probe but never open it here.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -gt 1 || (${1:-} != "" && ${1:-} != --portable) ]]; then
    echo "usage: bash tools/test-metal4.sh [--portable]" >&2
    exit 2
fi
cc_bin=${CC:-cc}
clang_bin=${CLANG:-clang}
platform=$(uname -s)
flags=(-std=c11 -Wall -Wextra -Werror -pedantic -pthread)
mkdir -p target
work=$(mktemp -d "$PWD/target/metal4.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
for test in core stress bench lookup; do
    "$cc_bin" "${flags[@]}" -O2 -Iplugin "tests/metal4_$test.c" -o "$work/$test"
    "$work/$test"
done
# GCC ASan/TSan on high-ASLR Linux can conflict with a PIE's address range.
san_flags=(-O1 -g -fno-omit-frame-pointer -fno-sanitize-recover=all)
if [[ $platform == Linux ]]; then san_flags+=(-fno-pie -no-pie); fi
printf 'ASan + UBSan\n'
for test in core stress fixture; do
    "$cc_bin" "${flags[@]}" "${san_flags[@]}" -fsanitize=address,undefined -DRN4_C_REFERENCE \
        "tests/metal4_$test.c" -o "$work/$test-san"
    "$work/$test-san"
done
if [[ ${RN_M2V_TSAN:-0} == 1 ]]; then
    printf 'ThreadSanitizer\n'
    "$cc_bin" "${flags[@]}" "${san_flags[@]}" -fsanitize=thread tests/metal4_stress.c -o "$work/tsan"
    "$work/tsan"
fi
if command -v "$clang_bin" >/dev/null; then
    "$clang_bin" -c -Wno-override-module shaders/copy_word.ll -o "$work/copy_word.o"
    "$cc_bin" "${flags[@]}" -O2 tests/metal4_fixture.c "$work/copy_word.o" -o "$work/fixture"
    "$work/fixture"
else
    echo "SKIP native CPU copy_word.ll fixture: set CLANG to a compiler accepting LLVM IR"
fi
if [[ $platform != Darwin || ${1:-} == --portable ]]; then
    # Optional translator-only build. Use a separate package in the test's
    # temporary directory. Keep the adapter's exact lock and upstream inputs,
    # with no Apple build.rs, loader, probe or edits to either checkout.
    if [[ -n ${RN_M2V_METAL4_SOURCE:-} ]]; then
        pin=dd023e0effed020921639f3ac2a0729971b63fd1
        source_dir=$(cd "$RN_M2V_METAL4_SOURCE" && pwd -P)
        head=$(git -C "$source_dir" rev-parse HEAD)
        root=$(git -C "$source_dir" rev-parse --show-toplevel)
        status=$(git -C "$source_dir" status --porcelain --ignored --untracked-files=all)
        if [[ $head != "$pin" || "$root" != "$source_dir" || -n $status ]]; then
            echo "Expected a clean metal2vulkan checkout at $pin" >&2
            exit 1
        fi
        if ! command -v "$clang_bin" >/dev/null; then
            echo "RN_M2V_METAL4_SOURCE requires CLANG to assemble the LLVM fixtures" >&2
            exit 1
        fi
        "$clang_bin" -c -emit-llvm -Wno-override-module shaders/copy_word.ll -o "$work/copy_word.bc"
        "$clang_bin" -c -emit-llvm -Wno-override-module tests/metal4_sample.ll -o "$work/sample_rgba.bc"
        mkdir -p "$work/translator/src"
        ln -s "$source_dir" "$work/translator/pin"
        cp tests/metal4_translate.rs "$work/translator/src/main.rs"
        cp Cargo.lock "$work/translator/"
        sed -n '/^\[package\]/,/^\[lib\]/{ /^\[lib\]/!p; }
                /^\[dependencies\]/,$p' Cargo.toml |
            sed "s|\.upstream/$pin/|pin/|g" > "$work/translator/Cargo.toml"
        unset M2V_REV
        if [[ ${RN_M2V_FETCH_LOCKED:-0} == 1 ]]; then
            # Explicit opt-in for a cold Cargo cache. Resolve with the copy
            # in the temporary package only. The build stays offline.
            cargo fetch --locked --manifest-path "$work/translator/Cargo.toml"
        fi
        CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo build --offline --locked \
            --manifest-path "$work/translator/Cargo.toml" --target-dir "$work/build"
        cmp Cargo.lock "$work/translator/Cargo.lock"
        export RN_M2V_METAL4_SOURCE="$source_dir" RN_M2V_METAL4_BITCODE_DIR="$work"
        if [[ $platform == Linux ]]; then
            timeout --signal=KILL 20s prlimit --as=524288000 "$work/build/debug/rn-m2v"
        else
            "$work/build/debug/rn-m2v"
        fi
    else
        echo "SKIP offline translation: set RN_M2V_METAL4_SOURCE to the clean pinned source"
    fi
    echo "SKIP macOS SDK/Objective-C host tests and probe build (portable run). No GPU tests run."
    exit 0
fi
python3 -I tools/upstream.py check
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo test --offline --locked --test metal4_translate -- --nocapture
cargo build --offline --locked --lib
cp "$CARGO_TARGET_DIR/debug/librn_m2v.dylib" "$work/"
objc=(-Wall -Werror -O2 -mmacosx-version-min=26.0 -fobjc-arc -fobjc-arc-exceptions -Wno-deprecated-declarations
      -Iplugin -framework Foundation -framework Metal -framework IOSurface)
# metal4_host.m includes plugin.m. No loader/ICD, display user client or driver
# initializer. Only the probe name registers the MTLIOAccelDevice subclass.
xcrun clang "${objc[@]}" tests/metal4_host.m plugin/{commands,display,plugin_ws}.m \
    "$work/librn_m2v.dylib" -o "$work/metal4_host"
"$work/metal4_host" standalone
ln "$work/metal4_host" "$work/rn_m2v_ws_probe"
"$work/rn_m2v_ws_probe" registered
probe=$(mktemp -d "$PWD/target/metal4-offscreen.XXXXXXXX")
xcrun clang -c -emit-llvm -Wno-override-module shaders/copy_word.ll -o "$probe/copy_word.bc"
xcrun clang -c -emit-llvm -Wno-override-module tests/metal4_sample.ll -o "$probe/sample_rgba.bc"
xcrun clang "${objc[@]}" tests/metal4_offscreen.m -o "$probe/rn_m2v_plugin_test"
printf 'Offscreen probe built only (no GPU execution): %s\n' "$probe"
