"""Exercise the report join without checking in Apple data or claiming a macOS run."""
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory

root = Path(__file__).resolve().parents[1]
tool = runpy.run_path(str(root / "tools/io-inventory.py"))
with TemporaryDirectory() as tmp:
    ref = Path(tmp)
    key = {"protocol": "MTLDevice", "selector": "exampleFromSystem"}
    encoder = {"protocol": "MTLBlitCommandEncoder", "selector": "endEncoding"}
    (ref / "coverage.json").write_text(json.dumps([
        dict(key, implementation="_MTLDevice", abiMatch=True),
        dict(encoder, implementation="RedNaviM2VBlitEncoder", abiMatch=True),
        dict(key, selector="badABI", implementation="_MTLDevice", abiMatch=False)]))
    (ref / "encoder.json").write_text(json.dumps([dict(encoder, initialResult="query or empty operation")]))
    (ref / "runtime.json").write_text(json.dumps({"entries": [{"name": "rn_m2v_open", "imported": True}]}))
    (ref / "protocols.tsv").write_text("protocol\trequired\tselector\ttypes\nMTLTest\t1\tprobe:\tv24@0:8@16\n")
    rows = {(r[0], r[1]): dict(zip(tool["COLUMNS"], r)) for r in tool["inventory"](ref)}
    assert rows["MTLTest", "probe:"]["evidence"] == "unresolved"
    assert rows["MTLDevice", "exampleFromSystem"]["evidence"] == "inherited"
    assert rows["MTLDevice", "exampleFromSystem"]["dispatch"] == "inherited-sdk"
    assert rows["MTLBlitCommandEncoder", "device"]["dispatch"] == "inherited-source"
    assert rows["MTLDevice", "badABI"]["evidence"] == "abi-mismatch"
    assert rows["MTLBlitCommandEncoder", "endEncoding"]["evidence"] == "abi-only"
    assert "empty operation" in rows["MTLBlitCommandEncoder", "endEncoding"]["boundary"]
    assert rows["MTLArgumentEncoder", "setTextures:withRange:"]["source"].startswith("plugin/arguments.inc:")
    assert rows["MTLDevice", "newIOFileHandleWithURL:compressionMethod:error:"]["evidence"] == "refused"
    assert ("MTLDevice", "error:") not in rows
    for key in ("newIOFileHandleWithURL:error:", "newIOHandleWithURL:error:",
                "newIOCommandQueueWithDescriptor:error:"):
        r = rows["MTLDevice", key]
        assert r["source"].startswith("plugin/device_boundaries.inc:")
        assert "tests/device_checks.inc" in r["boundary"] and r["evidence"] == "positive-case"
        assert r["dispatch"] == "standalone+registered-copy" and r["abi"] == "unverified"
    for proto in tool["IO"]:
        assert rows[proto, "label"]["dispatch"] == rows[proto, "setLabel:"]["dispatch"] == "property"
        for (p, _), r in rows.items():
            if p == proto:
                assert r["source"].startswith("plugin/io_metal.inc:") and r["test"] == "tests/io_host.m"
    assert rows["C", "rn_m2v_open"]["evidence"] == "invalid-input-only"
    assert rows["C", "rn_m2v_open"]["abi"] == "imported"
    assert rows["C", "rn_m2v_buffer_contents"]["source"].startswith("src/abi/resources.rs:")
    with TemporaryDirectory() as other:
        io = Path(other)
        (io / "io-abi.json").write_text(json.dumps([dict(protocol="MTLIOCommandBuffer", selector="label",
                                                        implementation="RNM2VIOCommand", abiMatch=True)]))
        (io / "protocols.tsv").write_text("MTLTest\toptional\topen:\tv24@0:8@16\n")
        full = {(r[0], r[1]): dict(zip(tool["COLUMNS"], r)) for r in tool["inventory"]([ref, io])}
        assert full["MTLIOCommandBuffer", "label"]["abi"] == "match"
        assert ("MTLTest", "open:") in full and ("MTLTest", "probe:") in full
        assert full["MTLDevice", "badABI"]["evidence"] == "abi-mismatch"
    for r in rows.values():
        if r["test"]:
            assert (root / r["test"]).is_file(), r
print("I/O inventory joins and evidence separation passed")
