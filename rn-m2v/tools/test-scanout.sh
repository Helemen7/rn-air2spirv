#!/bin/bash
# Offscreen test only. No desktop build, install, display connection or flip.
set -euo pipefail
root=$(cd "${1:?RedNavi checkout}" && pwd)
cd "$(dirname "$0")/.."
case ${2:-} in --build-only|--rx7600) ;; *) echo "choose --build-only or --rx7600" >&2; exit 2 ;; esac
python3 -I tools/upstream.py check
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --offline --locked --lib
work=$(mktemp -d "$CARGO_TARGET_DIR/scanout.XXXXXXXX")
cp "$CARGO_TARGET_DIR/debug/librn_m2v.dylib" "$work/"
# Only this process sees the counting layer. The probe requires a positive
# draw count and a separate positive copy control on every direct frame.
headers=${RN_VK_HEADERS:-$root/build/toolchain/vulkan-headers/include}
clang++ -O2 -Wall -Wextra -Werror -std=c++17 -isystem "$headers" -dynamiclib \
    -install_name @loader_path/libScanoutAudit.dylib "$root/tools/rn_scanout_audit.cpp" \
    -o "$work/libScanoutAudit.dylib"
cat > "$work/audit.json" <<'JSON'
{"file_format_version":"1.2.0","layer":{"name":"VK_LAYER_RN_scanout","type":"GLOBAL",
"library_path":"./libScanoutAudit.dylib","api_version":"1.4.0","implementation_version":"1",
"description":"Count offscreen draws and transfers"}}
JSON
flags=(-O2 -fobjc-arc -fobjc-arc-exceptions -Wall -Werror -Wno-deprecated-declarations -Iplugin -Itests)
clang++ -std=c++17 "${flags[@]}" -I"$root/RedNavi" -I"$root/RedNaviAccel2" \
    -c "$root/tools/rn_scanout_offscreen.mm" -o "$work/offscreen.o"
clang "${flags[@]}" -framework Foundation -framework IOSurface -framework Metal -lc++ \
    plugin/{plugin,commands,display,plugin_ws}.m tests/scanout_device.m \
    "$work/offscreen.o" "$work/libScanoutAudit.dylib" "$work/librn_m2v.dylib" -o "$work/scanout"
imports=$(nm -u "$work/scanout")
if grep -Eq 'IOConnect|IOServiceOpen|rn_bridge_scanout|rn_bridge_present' <<<"$imports"; then
    echo "unexpected display control import" >&2; exit 1
fi
echo "Offscreen probe: $work/scanout"
[[ $2 == --rx7600 ]] || exit 0
loader="${RN_M2V_LOADER:-$HOME/rednavi/inputs/vk/libvulkan.1.dylib}"
icd="${RN_M2V_VK_DIR:-/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk}/libvulkan_radeon.dylib"
codesign --verify --strict "$icd"
expected=0bcd62c6b3bcba4ef7c82344da3eb058892bb00b56b75ac6a6e7c8765a208c85
[[ $(shasum -a 256 "$loader" | cut -d' ' -f1) == "$expected" ]] || { echo 'Unexpected Vulkan loader' >&2; exit 1; }
VK_LAYER_PATH="$work" VK_INSTANCE_LAYERS=VK_LAYER_RN_scanout \
    "$work/scanout" --rx7600 "$loader" "$icd" 2>&1 | tee "$work/result.log"
