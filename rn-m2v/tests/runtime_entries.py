"""Call each exported C function through its header type with no live handles.

No Vulkan driver or Metal device is opened. Only invalid-input handling, null
destructors and default queries are under test. This is not GPU coverage.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile


PLUGIN = Path(__file__).resolve().parents[1] / "plugin"
EXPECTED = {
    "library_has_visible": 0,
    "fx_device": 0, "wait_idle": 0, "event_wait": 0, "library_is_dynamic": 0, "device_samples": 0,
    "command_desktop_stats": 0, "command_status": 5, "device_read_write_tier": 1,
    "function_type": -1, "metadata": -1, "sample_positions": -1, "layout_offset": "UINT64_MAX",
}
STRUCT_FIELDS = {
    "rn_m2v_limits": "texture_1d texture_2d texture_3d cube layers texels constant_alignment fp16",
    "rn_m2v_caps": "arguments functions render_functions positions sampler_count",
    "rn_m2v_fit": "size align",
    "rn_m2v_facts": ("bytes indirect shared_bytes image_sample max_object max_mesh max_groups "
                     "object_width mesh_width object_threads[0] object_threads[1] object_threads[2] "
                     "mesh_threads[0] mesh_threads[1] mesh_threads[2] threads[0] threads[1] threads[2]"),
}
PRELUDE = r"""
#include "rn_m2v.h"
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static unsigned releases;
static void release(void *ctx) {
    if (ctx != &releases) abort();
    ++releases;
}
static void notify(void *ctx, uint64_t v) { abort(); }
static void visit(void *ctx, const rn_m2v_meta *meta, const uint8_t *s, size_t n) { abort(); }
#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "%s failed %s\n", name, #expr); return 1; } } while (0)
int main(int argc, char **argv) {
    void *lib = dlopen(argv[1], RTLD_LOCAL | RTLD_NOW);
    if (!lib) { fprintf(stderr, "%s\n", dlerror()); return 1; }
"""


def symbols(path, flags):
    output = subprocess.check_output(["nm", flags, path], text=True)
    return set(re.findall(r"^_(rn_m2v_\w+)$", output, re.M))


def test_case(result, name, signature):
    params = [s.strip() for s in signature.replace("void (*)(void *, uint64_t)", "notify").split(",")]
    args = ["0"] * len(params)
    before = ["{", f'const char *name = "{name}";',
              f'__typeof__(&{name}) fn = (__typeof__(&{name}))dlsym(lib, name);', "CHECK(fn);"]
    checks = []
    if params[-2:] == ["char *", "size_t"]:
        before.append("char msg[6] = {42, 0, 0, 0, 0, 42};")
        args[-2:] = ["msg + 1", "4"]
        checks.append("msg[0] == 42 && msg[5] == 42 && memchr(msg + 1, 0, 4)")
    for i, param in enumerate(params):
        if param.endswith("**"):
            before.append(f"{param[:-1]}out{i} = (void *)&releases;")
            args[i] = f"&out{i}"
            checks.append(f"out{i} == NULL")
        if param == "rn_release":
            context = i - 2 if params[i - 1] == "notify" else i - 1
            if params[context] != "void *":
                raise ValueError(f"Unexpected release context on {name}")
            before.append("releases = 0;")
            args[context], args[i] = "&releases", "release"
            checks.append("releases == 1")
        if param in ("notify", "rn_m2v_visit"):
            args[i] = "notify" if param == "notify" else "visit"
    call = f"fn({', '.join(args)});"
    if result != "void":
        call = f"{result} value = {call}"
        if result in STRUCT_FIELDS:
            checks.extend(f"value.{field} == 0" for field in STRUCT_FIELDS[result].split())
        elif result.endswith("*"):
            checks.append("value == NULL")
        elif result in ("int", "uint32_t", "uint64_t", "double"):
            expected = EXPECTED.get(name[len("rn_m2v_"):], 1 if result == "int" else 0)
            checks.append(f"value == {expected}")
        else:
            raise ValueError(f"Missing return check for {name}: {result}")
    code = before + [call] + [f"CHECK({check});" for check in checks] + ["puts(name);", "}"]
    return "\n".join(code), checks or ["returned safely"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("library", type=Path)
    parser.add_argument("driver", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--fx-header", type=Path, help="additional declarations for an isolated fx314 build")
    parser.add_argument("-I", dest="includes", action="append", type=Path, default=[])
    args = parser.parse_args()
    header = (PLUGIN / "rn_m2v.h").read_text()
    decls = re.findall(r"^extern\s+([^();]*?)\b(rn_m2v_\w+)\(([^;]*)\);", header, re.M)
    options = ["-x", "c"]
    if args.fx_header:
        # Compile the feature's real header and keep the default export set strict.
        extra = re.findall(r"^(?:extern\s+)?(int)\s+(rn_m2v_fx_device)\s*\(([^;]*)\);",
                           args.fx_header.read_text(), re.M)
        if len(extra) != 1:
            raise SystemExit("Expected an rn_m2v_fx_device declaration in --fx-header")
        decls.extend(extra)
        options = ["-x", "objective-c", "-fobjc-arc", "-fblocks", "-DRN_M2V_FX314=1",
                   "-include", PLUGIN / "rn_m2v.h", "-include", args.fx_header.resolve(),
                   "-framework", "Foundation"]
        for directory in args.includes:
            options.extend(["-I", directory])
    names = {name for _, name, _ in decls}
    exports = symbols(args.library, "-gjU")
    imports = symbols(args.driver, "-guj")
    if not names or len(names) != len(decls) or names != exports or not imports or imports - names:
        raise SystemExit(f"Runtime ABI mismatch: exports {names ^ exports}, imports {imports - names}")
    cases = []
    source = [PRELUDE]
    for result, name, signature in decls:
        code, checks = test_case(result.strip(), name, signature)
        source.append(code)
        cases.append(dict(name=name, imported=name in imports, checks=checks))
    source.append("return 0;\n}")
    with tempfile.TemporaryDirectory() as td:
        binary = Path(td) / "runtime_entries"
        subprocess.run(["clang", "-std=c11", "-Wall", "-Werror", "-I", PLUGIN, *options,
                        "-", "-o", binary], input="\n".join(source), text=True, check=True)
        calls = subprocess.check_output([binary, args.library.resolve()], text=True).splitlines()
    if calls != [case["name"] for case in cases]:
        raise SystemExit("Missing runtime calls")
    report = dict(scope="null handles and invalid inputs, no ICD", driver=args.driver.name,
                  features=["fx314"] if args.fx_header else [],
                  runtimeSHA256=hashlib.sha256(args.library.read_bytes()).hexdigest(),
                  exported=len(exports), imported=len(imports), passed=len(calls), entries=cases)
    args.report.write_text(json.dumps(report, indent=2) + "\n")
    print(f"{len(calls)}/{len(exports)} runtime boundary calls passed, {len(imports)} imported by {args.driver.name}")


if __name__ == "__main__":
    main()
