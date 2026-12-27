"""Index Metal call evidence. No SDK required, no selector counts as a success."""
import argparse
from collections import Counter, defaultdict
import csv
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
DEVICE = "RedNaviM2VDevice"
IO = {"MTLIOFileHandle": "RNM2VIOFile", "MTLIOCommandQueue": "RNM2VIOQueue",
      "MTLIOCommandBuffer": "RNM2VIOCommand"}
COLUMNS = "protocol selector evidence owner source abi boundary test verify scope dispatch".split()


def read(file):
    return (ROOT / file).read_text(encoding="utf-8")


def methods():
    # Index concrete instance methods, including methods textually inserted
    # into a class. SDK JSON remains authoritative for macros and synthesis.
    index, parents, properties = defaultdict(dict), {}, {}
    token = re.compile(r'^@implementation (\w+)|^@end|^#include "([\w.]+\.inc)"'
                       r'|^-\s*\([^)]*\)\s*(\w[^;{]*)\{', re.M)
    def scan(file, owner=None):
        src = read(file)
        for match in token.finditer(src):
            cls, inc, signature = match.groups()
            if cls:
                owner = cls
            elif inc:
                scan("plugin/" + inc, owner)
            elif signature and owner:
                # Token pasting in argument, indirect, mesh and render adapters.
                signatures = [signature]
                if "##S" in signature:
                    macro = re.findall(r'^#define (RN_\w+)\(S\b', src[:match.start()], re.M)[-1]
                    calls = "RN_ARG_(?:ARRAY|ID)" if macro == "RN_ARG_ARRAY" else macro
                    signatures = [signature.replace("##S", word).replace("##", "")
                                  for word in re.findall(r'^' + calls + r'\((\w+)', src, re.M) if word != "S"]
                pos = src.count("\n", 0, match.start()) + 1
                body = src[match.end():].split("}", 1)[0].strip()
                for sig in signatures:
                    words = re.findall(r'\b(\w+)\s*:', sig)
                    name = "".join(w + ":" for w in words) if words else sig.strip()
                    index[owner][name] = (f"{file}:{pos}", body)
            elif match.group() == "@end":
                owner = None
    for file in ["plugin/plugin.m", "plugin/commands.m"]:
        scan(file)
    # A declared property is only a source hint. Don't expand the inventory
    # with private ivars or attribute a synthesized IMP without SDK evidence.
    for path in sorted((ROOT / "plugin").glob("*")):
        if path.suffix in (".h", ".inc", ".m"):
            src = path.read_text(encoding="utf-8")
            for cls in re.finditer(r'@interface\s+(\w+)\s*:\s*(\w+)(.*?)@end', src, re.S):
                name, parent, body = cls.groups()
                parents[name] = parent
                for prop in re.finditer(r'@property\s*(?:\(([^)]*)\))?[^;]*?\b(\w+)\s*;', body):
                    attrs, field = prop.groups()
                    attrs = attrs or ""
                    getter = re.search(r'getter\s*=\s*(\w+)', attrs)
                    setter = re.search(r'setter\s*=\s*(\w+:)', attrs)
                    line = 1 + src.count("\n", 0, cls.start(3) + prop.start())
                    location = f"{path.relative_to(ROOT)}:{line}"
                    properties[name, getter[1] if getter else field] = location
                    if "readonly" not in attrs:
                        key = setter[1] if setter else "set" + field[0].upper() + field[1:] + ":"
                        properties[name, key] = location
    return index, parents, properties


def device_boundaries():
    src = read("tests/device_checks.inc").split("#undef REJECT")[0]
    for call in re.findall(r'\bREJECT\((new\w+:[^;]*)\);', src):
        yield "".join(w + ":" for w in re.findall(r'\b(\w+):', call)) + "error:"
    for call in re.findall(r'!\[dev ((?!call )\w+[^]\n]*)\]', src):
        parts = re.findall(r'\b(\w+):', call)
        yield "".join(w + ":" for w in parts) if parts else call


def exported_sources():
    for path in sorted((ROOT / "src").rglob("*.rs")):
        src = path.read_text(encoding="utf-8")
        for decl in re.finditer(r'extern "C" fn (rn_m2v_\w+)\(', src):
            line = 1 + src.count("\n", 0, decl.start())
            yield decl[1], f"{path.relative_to(ROOT)}:{line}"


def registrations():
    src = read("tests/registration.m")
    resources = re.search(r'resourceSels\s*=\s*@\[(.*?)\];', src, re.S).group(1)
    for match in re.finditer(r'if \(check_selectors\([^,]+,\s*@\[@"(MTL\w+)"[^]]*\],(.*?)\)\) return', src, re.S):
        protocol, names = match.groups()
        if "resourceSels" in names:
            names += resources
        for selector in re.findall(r'@"([\w:]+)"', names):
            yield protocol, selector


def protocols(path):
    # Accept headerless protocol / required? / selector / types tables too.
    with path.open(encoding="utf-8-sig") as fp:
        rows = csv.reader(fp, delimiter="\t")
        first = next(rows, [])
        keys = [v.strip().lower() for v in first]
        if "protocol" in keys and "selector" in keys:
            for row in rows:
                if row:
                    yield row[keys.index("protocol")].strip(), row[keys.index("selector")].strip()
            return
        for row in [first, *rows]:
            if not row:
                continue
            proto = next((v for v in row if re.fullmatch(r'MTL\w+', v)), None)
            name = next((v for v in row if re.fullmatch(r'[a-zA-Z_]\w*(?::\w+)*:?', v)
                         and v != proto and v.lower() not in
                         ("required", "optional", "yes", "no", "instance", "true", "false")), None)
            if not proto or not name:
                raise ValueError(f"Expected protocol/selector columns in {path}. Add a TSV header.")
            yield proto, name


def evidence():
    # Explicitly reviewed positive and negative cases. A test is not a run.
    with (ROOT / "tests/io_evidence.tsv").open(encoding="utf-8") as fp:
        for item in csv.DictReader(fp, delimiter="\t"):
            for name in item["selectors"].split():
                yield (item["protocol"], name), item


def refusal(name, body):
    return bool(re.fullmatch(r'(?:\(void\)\w+;\s*)*return (?:nil|rn_pipeline_error\(.*\));', body, re.S)
                or re.fullmatch(r'\[_commands recordFailure:@".*"\];', body)
                or re.fullmatch(r'rn_invalid\(@".*"\);', body)
                or name.startswith("newIO") and ("unavailable" in body or "compressionMethod:" in name))


def inventory(reference=None, extra=None):
    mapping = dict(re.findall(r'@"(MTL\w+)":@"(\w+)"', read("tests/metal_coverage.m")))
    mapping.update(IO)
    index, parents, properties = methods()
    registered = set(registrations())
    rejected = set(device_boundaries())
    encoders = set(re.findall(r'@"(MTL\w+)":@"\w+"', read("tests/encoder_boundaries.m")))
    positive = dict(evidence())
    declared, sdk, negative, runtime = set(), {}, {}, {}
    if extra:
        declared.update(protocols(extra))
    for reference in ([reference] if isinstance(reference, Path) else reference or []):
        if not reference.is_dir():
            raise ValueError(f"Reference directory not found: {reference}")
        for path in sorted(reference.iterdir()):
            if path.name == "protocols.tsv":
                declared.update(protocols(path))
            if path.suffix != ".json":
                continue
            data = json.loads(path.read_bytes())
            if isinstance(data, dict) and "entries" in data:
                runtime.update({e["name"]: e for e in data["entries"]})
            elif isinstance(data, list):
                for row in data:
                    if isinstance(row, dict) and "protocol" in row and "selector" in row:
                        key = (row["protocol"], row["selector"])
                        if "abiMatch" in row:
                            sdk[key] = row
                        if "initialResult" in row:
                            negative[key] = row["initialResult"]
    keys = set(sdk) | set(negative) | registered | declared | set(positive)
    keys.update(("MTLDevice", name) for name in rejected)
    for proto, cls in mapping.items():
        owner = DEVICE if proto == "MTLDevice" else cls
        while owner in index:
            for name in index[owner]:
                if name.startswith(("rn", "init", "dealloc", ".")):
                    continue
                # Both indirect protocols use the same class.
                if cls == "RNM2VIndirectCommand" and name not in ("reset", "setBarrier", "clearBarrier"):
                    compute = name.startswith(("setCompute", "concurrent", "setKernel", "setImageblock",
                                               "setThreadgroup", "setStageIn"))
                    if compute != (proto == "MTLIndirectComputeCommand"):
                        continue
                keys.add((proto, name))
            owner = parents.get(owner)
    for proto, name in sorted(keys):
        key = proto, name
        row = sdk.get(key, {})
        owner = mapping.get(proto, "")
        actual = row.get("implementation", "")
        root = DEVICE if proto == "MTLDevice" else owner
        source_class = root
        while source_class and name not in index.get(source_class, {}) and (source_class, name) not in properties:
            source_class = parents.get(source_class)
        location, body = index.get(source_class, {}).get(name, ("", ""))
        dispatch = "unknown"
        if location:
            dispatch = "method" if source_class == root else "inherited-source"
        elif (source_class, name) in properties:
            location, dispatch = properties[source_class, name], "property"
        if location and proto == "MTLDevice":
            dispatch = "standalone+registered-copy"
        if (name == "featureProfile" and proto == "MTLDevice") or proto == "VideoToolbox":
            location, source_class, dispatch = "plugin/plugin_ws.m", owner, "registration"
        if actual and owner and actual != owner:
            dispatch = "inherited-sdk"
        check = positive.get(key, {})
        boundary = negative.get(key, "")
        if name in rejected and proto == "MTLDevice":
            boundary = "no-device:tests/device_checks.inc"
        if key in negative:
            boundary += ":tests/encoder_boundaries.m"
        elif proto in encoders and (key in declared or row):
            boundary = "test-only:tests/encoder_boundaries.m"
        abi = ("match" if row["abiMatch"] else "mismatch") if row else "unverified"
        if key in registered:
            abi += "+tests/registration.m"
        if key in declared:
            abi += "+protocols.tsv"
        if row and not row["abiMatch"]:
            state = "abi-mismatch"
        elif dispatch == "inherited-sdk":
            state = "inherited"
        elif refusal(name, body):
            state = "refused"
        elif check:
            state = check["evidence"]
        elif dispatch == "inherited-source" and not row:
            state = "inherited"
        elif row or key in registered:
            state = "abi-only"
        elif location:
            state = "source-only"
        else:
            state = "unresolved"
        yield (proto, name, state, actual or (source_class if location else ""), location, abi, boundary,
               check.get("test", ""), check.get("verify", "mac-host"), check.get("scope", ""), dispatch)
    sources = dict(exported_sources())
    for decl in re.finditer(r"^extern\s+[^();]*?\b(rn_m2v_\w+)\(", read("plugin/rn_m2v.h"), re.M):
        name = decl.group(1)
        kind = "imported" if runtime.get(name, {}).get("imported") else "declared"
        yield ("C", name, "invalid-input-only", "", sources.get(name, "plugin/rn_m2v.h"), kind,
               "tests/runtime_entries.py" + (" (report)" if name in runtime else ""), "", "mac-host", "", "C")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, action="append",
                        help="directory of local macOS JSON reports and protocols.tsv (repeatable)")
    parser.add_argument("--protocols", type=Path, help="additional protocol/selector TSV")
    args = parser.parse_args()
    rows = list(inventory(args.reference, args.protocols))
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(COLUMNS)
    writer.writerows(rows)
    print("Evidence rows, NOT support rates:", dict(Counter(r[2] for r in rows)), file=sys.stderr)


if __name__ == "__main__":
    main()
