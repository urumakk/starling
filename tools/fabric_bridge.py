"""Stage a Fabric JAR as an external Sunrise resource layer (Python 3.11+).

python3 tools/fabric_bridge.py example.jar new-folder [--resources-only]

Use a new folder for each run. Merge its jars/ and mods/ into a test game
home, then enable the mod. Both files are required. Do not redistribute the
original without permission. No Java code runs. No item or block registrations
are inferred. Recipes that require missing registrations may fail to load.
See docs/modding/src/how-to/content-mods.md, Java jars as external assets.
"""
import argparse
import hashlib
import json
import re
import shutil
import stat
import zipfile
import zlib
from pathlib import Path

from fabric_inspect import inspect_jar

LIMIT = 512 * 1024 * 1024


def stage(source, output, resources_only=False):
    output.mkdir()  # Never merge into or clean up an existing game home.
    try:
        jars = output / "jars"
        jars.mkdir()
        temp = jars / "input.jar"
        digest = hashlib.sha512()
        with source.open("rb") as src, temp.open("xb") as dst:
            while chunk := src.read(1024 * 1024):
                if dst.tell() + len(chunk) > LIMIT:
                    raise ValueError("JAR exceeds 512 MiB")
                digest.update(chunk)
                dst.write(chunk)
        info = inspect_jar(temp)
        paths = info["resource_candidates"]
        if not paths:
            raise ValueError(f"{info['id']}: no passive resources; "
                             f"{info['classes']} classes, {len(info['mixins'])} "
                             "mixin configurations; manual port required")
        if info["review"] and not resources_only:
            raise ValueError("Java behavior cannot be ported automatically. "
                             "Use --resources-only to accept partial results.")
        mod, version = info["id"], info["version"]
        if not re.fullmatch(r"[a-z][a-z0-9_-]{1,63}", mod):
            raise ValueError("unsupported Fabric id")
        if not re.fullmatch(r"[A-Za-z0-9_.+~-]{1,128}", version):
            raise ValueError("unsupported Fabric version")
        # The engine sees the whole external layer, not a filtered subset.
        allowed = set(paths)
        with zipfile.ZipFile(temp) as jar:
            if sum(i.file_size for i in jar.infolist()) > LIMIT:
                raise ValueError("expanded JAR exceeds 512 MiB")
            for i in jar.infolist():
                if i.is_dir():
                    continue
                if i.filename.startswith(("assets/", "data/")):
                    if (i.filename not in allowed or i.orig_filename != i.filename
                            or any(p.endswith(".") for p in i.filename.split("/"))
                            or stat.S_ISLNK(i.external_attr >> 16)):
                        raise ValueError("invalid resource path or symlink")
                    with jar.open(i) as stream:
                        while stream.read(65536):
                            pass  # Verify resource CRC without extraction.
        sha = digest.hexdigest()
        temp.rename(jars / (sha + ".jar"))
        bridge = "fabric_" + mod.replace("-", "_")[:48] + "_" + hashlib.sha256(
            mod.encode()).hexdigest()[:8]
        manifest = f'''id = "{bridge}"
name = "{mod} (resources only)"
version = "0.2.0"
side = "both"
api = "0.2"
capabilities = ["registries"]

[[jar]]
id = "{mod}"
version = "{version}"
sha512 = "{sha}"
'''
        mods = output / "mods"
        mods.mkdir()
        target = mods / (bridge + ".smod")
        with zipfile.ZipFile(target, "x", zipfile.ZIP_DEFLATED) as package:
            package.writestr("sunrise-mod.toml", manifest)
        return dict(package=str(target), jar=str(jars / (sha + ".jar")),
                    resources=len(paths), omitted_behavior=info["review"],
                    java_executed=False, dependencies_to_review=info["depends"])
    except BaseException:
        shutil.rmtree(output)
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jar", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--resources-only", action="store_true",
                        help="allow partial import of mods with Java behavior")
    args = parser.parse_args()
    try:
        print(json.dumps(stage(args.jar, args.output, args.resources_only), indent=2))
    except (ValueError, OSError, EOFError, RuntimeError, zipfile.BadZipFile,
            zlib.error) as exc:
        parser.exit(1, f"Import failed: {exc}\n")
