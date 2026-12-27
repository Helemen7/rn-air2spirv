#!/bin/sh
# SPDX-License-Identifier: LGPL-3.0-or-later
# Copyright (c) 2026 Helemen7
# Builds librn_m2rt.dylib from Cargo.lock as it is and checks that every function of the header is in it. It needs no graphics card, so it says nothing about what is drawn.
set -eu
cd "$(dirname "$0")/../rn-m2rt"
rustup target add x86_64-apple-darwin
cargo build --release --locked --target x86_64-apple-darwin
lib=target/x86_64-apple-darwin/release/librn_m2rt.dylib
want=$(grep -oE '\brn_rt_[a-z0-9_]+\(' include/rn_m2rt.h | tr -d '(' | sort -u)
have=$(nm -gU "$lib" | awk '{ print $3 }' | sed 's/^_//' | sort -u)
missing=$(for f in $want; do echo "$have" | grep -qx "$f" || echo "$f"; done)
[ -z "$missing" ] || { echo "in the header and not in the library:"; echo "$missing"; exit 1; }
echo "ok: $(echo "$want" | wc -l | tr -d ' ') functions, $(du -h "$lib" | cut -f1)"
