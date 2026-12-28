#!/bin/bash
# Standalone Metal device, real image readback, simulated display transport.
set -euo pipefail
root=$(cd "${1:?RedNavi checkout}" && pwd)
cd "$(dirname "$0")/.."
case ${2:-} in --build-only|--rx7600) ;; *) echo "choose --build-only or --rx7600" >&2; exit 2 ;; esac
target=${CARGO_TARGET_DIR:-$PWD/target}
work=$(mktemp -d "$target/native-test.XXXXXXXX")
cp "${RN_NATIVE_TEST_RUNTIME:-$target/debug/librn_m2v.dylib}" "$work/librn_m2v.dylib"
flags=(-O2 -fobjc-arc -fobjc-arc-exceptions -Wall -Werror -Wno-deprecated-declarations
       -DRN_M2V_DCN_TARGETS -Iplugin -Itests -I"$root/RedNaviDisplay")
clang "${flags[@]}" -Drn_m2v_target_new=rn_test_target_new -c plugin/commands.m -o "$work/commands.o"
clang "${flags[@]}" -DRN_TEST_SNAPSHOT tests/native_output.m tests/scanout_device.m \
    plugin/{plugin,plugin_ws,display}.m "$work/commands.o" "$work/librn_m2v.dylib" \
    -framework Metal -framework Foundation -framework IOSurface -o "$work/native-output"
imports=$(nm -u "$work/native-output")
if grep -Eq 'IOConnect|IOServiceOpen|rn_bridge_scanout|rn_bridge_present|_rn_target_' <<<"$imports"; then
    echo "Unexpected display transport import" >&2; exit 1
fi
echo "Native fixture: $work/native-output"
[[ $2 == --rx7600 ]] || exit 0
loader="${RN_M2V_LOADER:-$HOME/rednavi/inputs/vk/libvulkan.1.dylib}"
icd="${RN_M2V_VK_DIR:-/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk}/libvulkan_radeon.dylib"
codesign --verify --strict "$icd"
[[ $(shasum -a 256 "$loader" | cut -d' ' -f1) == 0bcd62c6b3bcba4ef7c82344da3eb058892bb00b56b75ac6a6e7c8765a208c85 ]]
"$work/native-output" "$loader" "$icd"
