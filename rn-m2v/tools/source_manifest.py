"""Identify the exact external adapter sources and in-tree decoder inputs."""
import argparse
import hashlib
import json
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def snapshot(video_root):
    files = {name: ROOT / name for name in ("Cargo.toml", "Cargo.lock", "build.rs")}
    for name in ("plugin", "src", "shaders", "tools", "tests"):
        for path in (ROOT / name).rglob("*"):
            rel = path.relative_to(ROOT)
            if path.is_file() and not any(s.startswith(".") or s == "__pycache__" for s in rel.parts):
                files[str(rel)] = path
    if video_root:
        for name in ("tools/rn_build_vt_decoder.sh", "RedNaviMTL/rn_vt_bridge.m",
                     "RedNaviMTL/rn_video_client.h", "RedNavi/rn_uapi.h",
                     "RedNaviVideo/rn_vt_standalone.h", "RedNaviVideo/rn_vk_video.c",
                     "RedNaviVideo/rn_vk_video.h", "RedNaviVideo/rn_cv_video.h",
                     "RedNaviVideo/rn_video_layout.h", "RedNaviVideo/rn_video_shared_surface.h",
                     "RedNaviVideo/rn_video_xfer_profile.h", "prebuilt/vcn-macos-x86_64/SHA256SUMS"):
            files["RedNavi/" + name] = Path(video_root) / name
        for name in ("RedNaviDisplay/rn_target_transport.c", "RedNaviDisplay/rn_target_transport.h",
                     "RedNavi/rn_drm_uapi.h"):
            path = Path(video_root) / name
            if path.is_file():
                files["RedNavi/" + name] = path
        if os.getenv("RN_M2V_INTEGRATED_FX") == "1":
            for name in ("build/fsr314/libRNFSR314.a", "build/fsr314/RNFXVulkan.o",
                         "build/fsr314/FidelityFX-LICENSE.txt", "build/toolchain/vulkan-headers/include/vulkan/vulkan_core.h"):
                files["RedNavi/" + name] = Path(video_root) / name
            for path in (Path(video_root) / "RedNaviFX").glob("*"):
                if path.is_file():
                    files["RedNavi/RedNaviFX/" + path.name] = path
    return {name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in sorted(files.items())}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("write", "check"))
    parser.add_argument("manifest", type=Path)
    parser.add_argument("video_root", nargs="?")
    args = parser.parse_args()
    current = snapshot(args.video_root)
    data = (json.dumps(current, indent=2) + "\n").encode()
    if args.action == "write":
        with args.manifest.open("xb") as f:
            f.write(data)
    elif data != args.manifest.read_bytes():
        previous = json.loads(args.manifest.read_bytes())
        changed = sorted(name for name in current.keys() | previous.keys()
                         if current.get(name) != previous.get(name))
        raise SystemExit("Source changed during build: " + ", ".join(changed))
    print(f"{args.action}: {len(current)} sources, SHA-256 {hashlib.sha256(data).hexdigest()}")
