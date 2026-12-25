"""Inspect Fabric JARs for Sunrise port planning. Python 3.10+, no dependencies.

python3 tools/fabric_inspect.py example.jar [other.jar ...]
Print one JSON report per file. Exit 1 if any input fails. No extraction,
class loading or conversion. Resource paths are candidates, not guarantees.
"""
import argparse
import json
import re
import sys
import zipfile
import zlib
from pathlib import Path


def inspect_jar(path):
    with zipfile.ZipFile(path) as jar:
        names = jar.namelist()
        if len(names) != len(set(names)):
            raise ValueError("duplicate archive entry")
        if "fabric.mod.json" not in names:
            raise ValueError("no root fabric.mod.json; expected Fabric")
        with jar.open("fabric.mod.json") as stream:
            raw = stream.read(1048577)
        if len(raw) > 1048576:
            raise ValueError("manifest exceeds 1 MiB")
        meta = json.loads(raw.decode("utf-8-sig"))
    if not isinstance(meta, dict) or meta.get("schemaVersion") != 1:
        raise ValueError("expected Fabric schema 1")
    for key in ("id", "version"):
        if not isinstance(meta.get(key), str) or not meta[key].strip():
            raise ValueError(f"missing or invalid {key}")
    for key, kind in (("depends", dict), ("entrypoints", dict),
                      ("mixins", list), ("jars", list)):
        if key in meta and not isinstance(meta[key], kind):
            raise ValueError(f"invalid {key}")
    resources = []
    for name in names:
        if name.endswith("/"):
            continue
        if name.startswith(("assets/", "data/")):
            if not re.fullmatch(r"(assets|data)/[a-z0-9_.-]+/[a-z0-9_./-]+", name):
                continue
            if not set(name.split("/")).intersection({"", ".", ".."}):
                resources.append(name)
    classes = sum(n.endswith(".class") for n in names)
    review = [k for k in ("entrypoints", "mixins", "accessWidener",
                          "jars", "languageAdapters") if meta.get(k)]
    if classes:
        review.append("classes")
    if any(n.lower().endswith((".so", ".dll", ".dylib")) for n in names):
        review.append("native_libraries")
    if any(n.endswith(".jar") for n in names):
        review.append("nested_archives")
    return dict(loader="fabric", id=meta["id"], version=meta["version"],
                environment=meta.get("environment", "*"),
                depends=meta.get("depends", {}), classes=classes,
                entrypoints=meta.get("entrypoints", {}),
                mixins=meta.get("mixins", []), review=review,
                resource_candidates=sorted(resources))


def main(paths):
    failed = False
    for path in paths:
        try:
            result = inspect_jar(path)
        except (OSError, ValueError, RuntimeError, zipfile.BadZipFile,
                EOFError, zlib.error) as exc:
            result = {"error": str(exc)}
            failed = True
        print(json.dumps({"file": str(path), **result}, ensure_ascii=True))
    return int(failed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jars", nargs="+", type=Path)
    sys.exit(main(parser.parse_args().jars))
