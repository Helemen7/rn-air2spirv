#!/bin/sh
# SPDX-License-Identifier: LGPL-3.0-or-later
# Copyright (c) 2026 Helemen7
# Moves metal2vulkan in Cargo.lock to the newest commit of upstream's master, or to the commit given. Prints "OLD NEW", or nothing when there is nothing to move.
# usage: scripts/update_metal2vulkan.sh [COMMIT]
set -eu
cd "$(dirname "$0")/../rn-m2rt"
now() { sed -nE 's/^source = "git\+https:\/\/github.com\/steelbrain\/metal2vulkan.*#([0-9a-f]{40})"$/\1/p' Cargo.lock | sort -u; }
old=$(now)
cargo update -q -p metal2vulkan-runtime ${1:+--precise "$1"}
new=$(now)
[ "$(echo "$new" | wc -l)" -eq 1 ] || { echo "the crates are at different commits:" "$new" >&2; exit 1; }
[ "$old" = "$new" ] || echo "$old $new"
