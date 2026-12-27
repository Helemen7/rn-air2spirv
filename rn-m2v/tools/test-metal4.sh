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
for test in core stress bench; do
    "$cc_bin" "${flags[@]}" -O2 "tests/metal4_$test.c" -o "$work/$test"
    "$work/$test"
done
# GCC ASan/TSan on high-ASLR Linux can conflict with a PIE's address range.
san_flags=(-O1 -g -fno-omit-frame-pointer -fno-sanitize-recover=all)
if [[ $platform == Linux ]]; then san_flags+=(-fno-pie -no-pie); fi
printf 'ASan + UBSan\n'
for test in core stress; do
    "$cc_bin" "${flags[@]}" "${san_flags[@]}" -fsanitize=address,undefined \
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
    echo "SKIP macOS SDK/Objective-C host tests and probe build (portable run). No GPU tests run."
    exit 0
fi
python3 -I tools/upstream.py check
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --offline --locked --lib
cp "$CARGO_TARGET_DIR/debug/librn_m2v.dylib" "$work/"
objc=(-Wall -Werror -O2 -fobjc-arc -fobjc-arc-exceptions -Wno-deprecated-declarations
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
xcrun clang "${objc[@]}" tests/metal4_offscreen.m -o "$probe/rn_m2v_plugin_test"
printf 'Offscreen probe built only (no GPU execution): %s\n' "$probe"
