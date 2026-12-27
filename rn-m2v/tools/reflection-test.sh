#!/bin/bash
# Build test inputs outside the bundles, from the pinned upstream checkout.
set -euo pipefail
cd "$(dirname "$0")/.."
work=${1:?missing test directory}
revision=$(sed -n 's|^metal2vulkan-runtime = .*\.upstream/\([a-f0-9]*\)/.*|\1|p' Cargo.toml)
[[ ${#revision} == 40 ]]
root=".upstream/$revision/crates/metal2vulkan-validation/fixtures/public"
mkdir -p "$work/reflection"
for test in reflection/argument_buffers reflection/tessellation reflection/constant_branches shader_programs/mesh_groups; do
    clang -c -emit-llvm -Wno-override-module "$root/$test.ll" -o "$work/reflection/${test##*/}.bc"
done
clang -fobjc-arc -fobjc-arc-exceptions -O2 -Wall -Werror -Wno-deprecated-declarations -framework Foundation -framework Metal tests/reflection.m -o "$work/reflection/test"
shift
for bundle in "$@"; do
    "$work/reflection/test" "$bundle" "$work/reflection"
done
