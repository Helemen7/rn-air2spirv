#!/bin/bash
# CPU only. No bundle installation, loader, display connection or GPU probe.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/rn-m2v-io.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
platform=$(uname -s)
compiler=${CC:-cc}
flags=(-std=c11 -pthread -Wall -Wextra -Werror -UNDEBUG)
sanitize=(-O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined -fno-sanitize-recover=all)
if [[ $platform == Darwin ]]; then
    flags+=(-D_DARWIN_C_SOURCE=1)
else
    flags+=(-D_POSIX_C_SOURCE=200809L)
    # Avoid random ASan shadow collisions with PIE on Linux.
    sanitize+=(-no-pie)
fi
python3 -I tests/io_inventory.py
inventory=(python3 -I tools/io-inventory.py)
if [[ -n ${RN_IO_REFERENCE:-} ]]; then inventory+=(--reference "$RN_IO_REFERENCE"); fi
"${inventory[@]}" > "$work/source.tsv"
for suite in io_transfer io_queue; do
    "$compiler" "${flags[@]}" -O2 "tests/$suite.c" -o "$work/$suite"
    "$work/$suite"
    echo "$suite with AddressSanitizer and UndefinedBehaviorSanitizer"
    "$compiler" "${flags[@]}" "${sanitize[@]}" "tests/$suite.c" -o "$work/$suite-san"
    "$work/$suite-san"
done
if [[ ${RN_IO_TSAN:-0} == 1 ]]; then
    echo "io_queue with ThreadSanitizer"
    thread=(-O1 -g -fsanitize=thread)
    if [[ $platform == Linux ]]; then thread+=(-no-pie); fi
    "$compiler" "${flags[@]}" "${thread[@]}" tests/io_queue.c -o "$work/io_queue-tsan"
    TSAN_OPTIONS=halt_on_error=1 "$work/io_queue-tsan"
fi
"$compiler" "${flags[@]}" -O2 tests/io_bench.c -o "$work/io_bench"
"$work/io_bench"

if [[ $platform != Darwin ]]; then
    if [[ -n ${RN_IO_CALLS:-} ]]; then cp "$work/source.tsv" "$RN_IO_CALLS"; fi
    echo "Skipped macOS SDK, Objective-C host integration and offscreen compilation ($platform)"
    exit 0
fi

# Link the same production translation units as tools/check.sh. Only the I/O
# runtime operations in this test executable have delayed CPU definitions.
objc=(-fobjc-arc -fobjc-arc-exceptions -Wall -Werror -Wno-deprecated-declarations -Iplugin)
frameworks=(-framework Foundation -framework Metal -framework IOSurface)
clang "${objc[@]}" "${frameworks[@]}" tests/io_offscreen.m -o "$work/rn_m2v_plugin_test"
echo "Compiled offscreen acceptance test, not executed"
sources=(tests/io_host.m plugin/plugin.m plugin/plugin_ws.m plugin/commands.m plugin/display.m)
clang "${objc[@]}" -fsyntax-only "${sources[@]}"
lib=${RN_IO_RUNTIME:-${CARGO_TARGET_DIR:-$PWD/target}/debug/librn_m2v.dylib}
if [[ ! -f "$lib" ]]; then
    echo "Missing $lib. Build the pinned offline runtime first or set RN_IO_RUNTIME." >&2
    exit 1
fi
lib=$(cd "$(dirname "$lib")" && pwd)/$(basename "$lib")
ln -s "$lib" "$work/librn_m2v.dylib"
clang "${objc[@]}" "${frameworks[@]}" "${sources[@]}" "$lib" -o "$work/io_host"
"$work/io_host"
cp "$work/io_host" "$work/rn_m2v_ws_probe"
"$work/rn_m2v_ws_probe" "$work/io-abi.json"
"${inventory[@]}" --reference "$work" > "$work/host.tsv"
if [[ -n ${RN_IO_CALLS:-} ]]; then cp "$work/host.tsv" "$RN_IO_CALLS"; fi
