#!/bin/bash
# Creates a side probe and an explicitly separate desktop candidate. No install,
# EFI change, WindowServer restart, or signing unless --sign was supplied.
set -euo pipefail
cd "$(dirname "$0")/.."
sign=0
video_root=''
work=''
while [[ $# -gt 0 ]]; do
    case "$1" in
        --output) work=$(cd "${2:?missing empty directory}" && pwd); [[ -z $(ls -A "$work") ]] || { echo 'Output must be empty' >&2; exit 2; }; shift 2 ;;
        --sign) sign=1; shift ;;
        --vcn-root) video_root=$(cd "${2:?missing RedNavi checkout}" && pwd); shift 2 ;;
        *) printf 'usage: bash tools/build-display.sh [--sign] [--vcn-root PATH] [--output DIR]\n' >&2; exit 2 ;;
    esac
done
vk_source=${RN_M2V_VK_DIR:-/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk}
codesign --verify --strict "$vk_source/libvulkan_radeon.dylib"
loader="${RN_M2V_LOADER:-$HOME/rednavi/inputs/vk/libvulkan.1.dylib}"
# Pinned Khronos Vulkan loader with VK_LUNARG_direct_driver_loading.
expected=0bcd62c6b3bcba4ef7c82344da3eb058892bb00b56b75ac6a6e7c8765a208c85
[[ $(shasum -a 256 "$loader" | cut -d' ' -f1) == "$expected" ]] || { printf 'Unexpected Vulkan loader\n' >&2; exit 1; }
if (( sign )); then
    ca="$HOME/.rednavi-anchor-ca"
    rc="$HOME/rednavi/toolchain/rcodesign-0.29.0/apple-codesign-0.29.0-x86_64-apple-darwin/rcodesign"
    [[ $("$rc" --version) == 'apple-codesign 0.29.0' ]]
    openssl verify -CAfile "$ca/root.cert.pem" -untrusted "$ca/intermediate.cert.pem" "$ca/leaf.cert.pem"
fi
mkdir -p "$PWD/target"
[[ -n "$work" ]] || work=$(mktemp -d "$PWD/target/display.XXXXXXXX")
python3 -I tools/source_manifest.py write "$work/source-manifest.json" "$video_root"
python3 -I tools/upstream.py check
export CARGO_TARGET_DIR="$PWD/target/isolated-release"
cargo build --release --offline --locked --lib --bin rn_m2v_floor
if [[ ${RN_M2V_INTEGRATED_FX:-0} == 1 ]]; then
    : "${video_root:?integrated FX requires --vcn-root with built FSR 3.1.4 objects}"
    fx_target=${RN_M2V_FX_TARGET_DIR:-$PWD/target/fx-desktop-release}
    cargo build --target-dir "$fx_target" --release --offline --locked --features fx314 --lib
fi
revision=$(sed -n 's|^metal2vulkan-runtime = .*\.upstream/\([a-f0-9]*\)/.*|\1|p' Cargo.toml)
[[ ${#revision} == 40 ]]
printf 'Staging: %s\n' "$work"
flags=(-fobjc-arc -fobjc-arc-exceptions -O2 -Wall -Werror -Wno-deprecated-declarations -framework Foundation -framework Metal -framework IOSurface -framework IOKit)
sources=(plugin/plugin.m plugin/plugin_ws.m plugin/display.m plugin/commands.m)
clang "${flags[@]}" tests/host.m -o "$work/host"
clang "${flags[@]}" tests/advanced.m -o "$work/advanced"
clang "${flags[@]}" tests/library.m -o "$work/library"
if [[ -n $video_root ]]; then
    clang "${flags[@]}" -framework VideoToolbox tests/video_and_metal.m -o "$work/video_and_metal"
fi
mkdir "$work/metadata" "$work/coverage"
clang "${flags[@]}" tests/metal_coverage.m -o "$work/coverage/rn_m2v_ws_probe"
clang "${flags[@]}" tests/registration.m -o "$work/metadata/rn_m2v_ws_probe"
clang "${flags[@]}" plugin/ws_probe.m -o "$work/rn_m2v_ws_probe"
clang "${flags[@]}" plugin/test.m -o "$work/rn_m2v_plugin_test"
clang "${flags[@]}" plugin/ws_compositor.m -o "$work/rn_m2v_ws_compositor"
cp -R shaders "$work/"
cp "$CARGO_TARGET_DIR/release/rn_m2v_floor" "$work/"
for name in RedNaviM2VDriver RedNaviMTLDriver; do
    opts=()
    abi=()
    runtime="$CARGO_TARGET_DIR/release/librn_m2v.dylib"
    if [[ $name == RedNaviMTLDriver ]]; then opts=(-DRN_M2V_DESKTOP -framework Security); fi
    bundle="$work/$name.bundle"
    mac="$bundle/Contents/MacOS"
    vk="$bundle/Contents/Resources/vk"
    mkdir -p "$mac" "$vk"
    mkdir -p "$bundle/Contents/Resources/licenses"
    cp ".upstream/$revision"/LICENSE* "$bundle/Contents/Resources/licenses/"
    python3 -I - "$name" "$bundle/Contents/Info.plist" "$revision" "$video_root" <<'PY'
from pathlib import Path
import plistlib, sys
name, dest, revision, video = sys.argv[1:]
info = plistlib.loads(Path('plugin/Info.plist').read_bytes())
info.update(CFBundleExecutable=name, CFBundleName=name, CFBundleIdentifier='org.rednavi.'+name,
            CFBundleVersion='0.0.67', CFBundleShortVersionString='0.0.67',
            RNMetalBackend='rn-m2v', RNMetal2VulkanRevision=revision,
            RNVideoDecoder=bool(video and name=='RedNaviMTLDriver'),
            CFBundleInfoDictionaryVersion='6.0', CFBundleDevelopmentRegion='en')
Path(dest).write_bytes(plistlib.dumps(info))
PY
    if [[ $name == RedNaviMTLDriver && ${RN_M2V_DCN_TARGETS:-0} == 1 ]]; then
        : "${video_root:?the DCN build requires --vcn-root pointing at the matching RedNavi tree}"
        clang -dynamiclib -O2 -Wall -Wextra -Werror -I"$video_root/RedNavi" \
            "$video_root/RedNaviDisplay/rn_target_transport.c" -framework IOKit -framework CoreFoundation \
            -install_name @loader_path/librn_targets.dylib -o "$mac/librn_targets.dylib"
        opts+=(-DRN_M2V_DCN_TARGETS -I"$video_root/RedNaviDisplay" "$mac/librn_targets.dylib")
        plutil -insert RNMetalDCNTargets -bool YES "$bundle/Contents/Info.plist"
    fi
    cp "$loader" "$vk_source"/libvulkan_radeon.dylib "$vk/"
    if [[ $name == RedNaviMTLDriver && ${RN_M2V_INTEGRATED_FX:-0} == 1 ]]; then
        runtime="$fx_target/release/librn_m2v.dylib"
        opts+=(-DRN_M2V_FX314=1 -mmacosx-version-min=26 -framework MetalFX -lc++
               -I"$video_root/RedNaviFX" -I"$video_root/build/toolchain/vulkan-headers/include"
               plugin/fx314.m "$video_root/build/fsr314/RNFXVulkan.o" "$video_root/build/fsr314/libRNFSR314.a")
        cp "$video_root/build/fsr314/FidelityFX-LICENSE.txt" "$bundle/Contents/Resources/licenses/"
        plutil -insert RNFXExperimental -bool YES "$bundle/Contents/Info.plist"
        plutil -insert RNMetalFXVersion -string 3.1.4 "$bundle/Contents/Info.plist"
        abi=(--fx-header plugin/fx314.h)
    fi
    cp "$runtime" "$mac/"
    if [[ $name == RedNaviMTLDriver && -n $video_root ]]; then
        python3 -I tools/video_policy.py "$work/video_profile.h"
        if [[ ${RN_M2V_USER_ICONS:-0} == 1 ]]; then
            plutil -insert RNMetalUserIconsUID -integer "$(id -u)" "$bundle/Contents/Info.plist"
        fi
        if [[ ${RN_M2V_SIMULATOR:-0} == 1 ]]; then
            plutil -insert RNMetalSimulatorUID -integer "$(id -u)" "$bundle/Contents/Info.plist"
        fi
        opts+=(-DRN_M2V_VCN -include "$work/video_profile.h")
        bash "$video_root/tools/rn_build_vt_decoder.sh" "$mac/librn_vcn.dylib"
        pre="$video_root/prebuilt/vcn-macos-x86_64"
        cp "$pre"/ffmpeg/lib/{libavcodec.62,libavutil.60}.dylib "$vk/"
        cp "$pre/LGPL-2.1.txt" "$bundle/Contents/Resources/FFmpeg-LGPL-2.1.txt"
        cp "$pre/README.md" "$bundle/Contents/Resources/VCN-dependencies.md"
    fi
    clang "${flags[@]}" ${opts[@]+"${opts[@]}"} -bundle "${sources[@]}" "$mac/librn_m2v.dylib" -o "$mac/$name"
    imports=$(nm -u "$mac/$name")
    if grep -Eq 'IOConnect|IOServiceOpen|rn_bridge_scanout|rn_bridge_present' <<<"$imports"; then
        printf 'Direct display access is not allowed in this build.\n' >&2; exit 1
    fi
    otool -L "$mac/$name" | grep -F '@loader_path/librn_m2v.dylib'
    if (( sign )); then
        parts=("$vk"/*.dylib "$mac"/*.dylib)
        for part in "${parts[@]}"; do
            "$rc" sign --timestamp-url none --pem-file "$ca/leaf.key.pem" --pem-file "$ca/leaf.cert.pem" \
                --pem-file "$ca/intermediate.cert.pem" --pem-file "$ca/root.cert.pem" "$part"
        done
    fi
    # Bind the separately built runtime to the candidate before sealing the bundle.
    python3 -I - "$bundle/Contents" "$work/source-manifest.json" <<'PYHASH'
from pathlib import Path
from hashlib import sha256
import plistlib, re, subprocess, sys
contents = Path(sys.argv[1])
runtime = contents / 'MacOS/librn_m2v.dylib'
header = Path('plugin/rn_m2v.h').read_text()
if plistlib.loads((contents / 'Info.plist').read_bytes()).get("RNFXExperimental"):
    header += Path("plugin/fx314.h").read_text()
declared = set(re.findall(r'\b(rn_m2v_\w+)\(', header))
exported = set(re.findall(r'^_(rn_m2v_\w+)$', subprocess.check_output(
    ['nm', '-gjU', runtime], text=True), re.M))
if not declared or declared != exported:
    raise SystemExit(f'Release ABI mismatch {declared ^ exported}')
plist = contents / 'Info.plist'
info = plistlib.loads(plist.read_bytes())
info.update(RNMetalSourceSHA256=sha256(Path(sys.argv[2]).read_bytes()).hexdigest(),
            RNMetalRuntimeSHA256=sha256(runtime.read_bytes()).hexdigest(),
            RNMetalRuntimeExports=len(exported))
plist.write_bytes(plistlib.dumps(info))
PYHASH
    if (( sign )); then
        # Do not re-sign sealed dylibs while sealing the outer bundle.
        "$rc" sign --shallow --exclude 'Contents/**/*.dylib' --timestamp-url none --pem-file "$ca/leaf.key.pem" --pem-file "$ca/leaf.cert.pem" \
            --pem-file "$ca/intermediate.cert.pem" --pem-file "$ca/root.cert.pem" "$bundle"
        for part in "${parts[@]}" "$bundle"; do
            codesign --verify --strict "$part"
            chain=$(codesign -dvvv "$part" 2>&1 | grep '^Authority=')
            [[ "$chain" == $'Authority=RedNavi Local Software Signing\nAuthority=RedNavi Local Code Signing CA\nAuthority=RedNavi Local Root CA' ]] || {
                echo "Incomplete signing chain on $part" >&2; exit 1
            }
        done
        codesign --verify --deep --strict "$bundle"
    fi
    recorded=$(plutil -extract RNMetalRuntimeSHA256 raw -o - "$bundle/Contents/Info.plist")
    [[ "$recorded" == "$(shasum -a 256 "$mac/librn_m2v.dylib" | cut -d' ' -f1)" ]] || {
        echo "Runtime changed while sealing $bundle" >&2; exit 1
    }
    python3 -I tests/runtime_entries.py "$mac/librn_m2v.dylib" "$mac/$name" "$work/$name-entries.json" ${abi[@]+"${abi[@]}"}
    "$work/host" "$bundle"
    "$work/advanced" "$bundle"
    "$work/library" "$bundle"
done
bash tools/reflection-test.sh "$work" "$work/RedNaviM2VDriver.bundle" "$work/RedNaviMTLDriver.bundle"
"$work/metadata/rn_m2v_ws_probe" "$work/RedNaviM2VDriver.bundle"
"$work/coverage/rn_m2v_ws_probe" "$work/RedNaviM2VDriver.bundle" "$work/metal-coverage.json"
clang "${flags[@]}" tests/encoder_boundaries.m -o "$work/encoders"
"$work/encoders" "$work/RedNaviM2VDriver.bundle" "$work/metal-coverage.json" "$work/encoder-boundaries.json"
# The same probe name must not be able to open the desktop device.
mkdir "$work/negative"
cp "$work/host" "$work/negative/rn_m2v_plugin_test"
"$work/negative/rn_m2v_plugin_test" "$work/RedNaviMTLDriver.bundle"
python3 -I tools/upstream.py check
python3 -I tools/source_manifest.py check "$work/source-manifest.json" "$video_root"
(cd "$work" && find *.bundle/Contents source-manifest.json metal-coverage.json encoder-boundaries.json *-entries.json -type f -print | LC_ALL=C sort | while IFS= read -r f; do shasum -a 256 "$f"; done > SHA256SUMS)
printf 'Candidate only, not installed: %s\n' "$work"
