#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
# Cold translation time of real functions, old library against upstream's translator, one process per translation.
# usage: timing.py funcs.tsv bcdir old.dylib m2v_compare metal2vulkan profile.json out.tsv
# funcs.tsv: index, metallib function type (0 vertex, 1 fragment, 2 kernel), bitcode size, name, metallib path.
# The shaders are read where they are and never stored in the repository.
import os, subprocess, sys, tempfile, time

funcs, bcdir, old, tool, cli, profile, out = sys.argv[1:]
rows = [l.rstrip("\n").split("\t") for l in open(funcs)]


def spread(kind, evenly, largest):
    of = [r for r in rows if r[1] == kind]
    pick = of[:: max(1, len(of) // evenly)][:evenly]
    for r in sorted(of, key=lambda r: -int(r[2]))[:largest]:
        if r not in pick:
            pick.append(r)
    return pick


def run(cmd):
    t = time.monotonic()
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        return 60000.0, None, "over 60 s"
    return (time.monotonic() - t) * 1000, p.returncode, p.stdout + p.stderr


def valid(spv):
    p = subprocess.run(["spirv-val", "--target-env", "vulkan1.3", "--scalar-block-layout", spv], capture_output=True)
    return "valid" if p.returncode == 0 else "invalid"


tmp = tempfile.mkdtemp()
with open(out, "w") as o:
    for r in spread("2", 200, 20) + spread("0", 30, 3) + spread("1", 60, 5):
        n, kind, size, name, lib = r
        spv = os.path.join(tmp, "o.spv")
        stage = {"2": "0", "0": "1", "1": "2"}[kind]
        ms, code, text = run([tool, "--old", old, stage, f"{bcdir}/{n}.bc", name, spv])
        line = next((l for l in text.splitlines()[::-1] if l.startswith("@@")), "@@CRASH\t\t0") if text else "@@CRASH"
        ok = line.startswith("@@OK")
        print(n, kind, size, "old", "OK" if ok else "FAIL", f"{ms:.0f}", valid(spv) if ok else line.split("\t")[1:2], sep="\t", file=o)
        for f in os.listdir(tmp):
            os.remove(os.path.join(tmp, f))
        base = ["--profile", profile, "--no-spirv-val", "--timeout-ms", "60000"]
        spv = os.path.join(tmp, "n.spv")
        if kind != "1":
            ms, code, text = run([cli, f"{bcdir}/{n}.bc", spv, "--function", name] + base)
        else:
            # A fragment function needs a vertex function: the first few of its own library are tried.
            for v in [x[3] for x in rows if x[4] == lib and x[1] == "0"][:4] or [""]:
                ms, code, text = run([cli, lib, spv, "--function", v, "--fragment", name, "--color-format", "0:RGBA8Unorm"] + base)
                if code == 0:
                    break
        made = [os.path.join(tmp, f) for f in os.listdir(tmp) if f.endswith(".spv")]
        state = "OK" if code == 0 and made else "FAIL"
        detail = ("valid" if all(valid(m) == "valid" for m in made) else "invalid") if state == "OK" else " ".join(text.split())[:200]
        print(n, kind, size, "new", state, f"{ms:.0f}", detail, sep="\t", file=o)
        o.flush()
        for f in os.listdir(tmp):
            os.remove(os.path.join(tmp, f))
