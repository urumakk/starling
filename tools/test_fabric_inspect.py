"""Run with python3 -m unittest discover -s tools -p test_fabric_inspect.py."""
import io
import json
import unittest
import zipfile
from contextlib import redirect_stdout

from fabric_inspect import inspect_jar, main


def archive(meta=None, *names):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as jar:
        if meta is not None:
            jar.writestr("fabric.mod.json", meta)
        for name in names:
            jar.writestr(name, b"placeholder")
    buf.seek(0)
    return buf


def manifest(**extra):
    return json.dumps(dict(schemaVersion=1, id="demo", version="1", **extra))


class InspectorTests(unittest.TestCase):
    def test_candidates(self):
        paths = ["assets/demo/textures/a.png", "data/demo/recipe/b.json"]
        report = inspect_jar(archive(manifest(), *paths, "assets/demo/../x"))
        self.assertEqual(report["resource_candidates"], paths)
        self.assertFalse(report["review"])

    def test_code_and_dependencies(self):
        meta = manifest(depends={"minecraft": "26.3"}, mixins=["demo.json"],
                        entrypoints={"main": ["demo.Start"]})
        report = inspect_jar(archive(meta, "demo/Start.class", "lib.jar", "x.so"))
        self.assertEqual(report["classes"], 1)
        self.assertEqual(report["depends"]["minecraft"], "26.3")
        self.assertEqual(set(report["review"]), {"entrypoints", "mixins",
                         "classes", "native_libraries", "nested_archives"})

    def test_reject_invalid_input(self):
        for meta in (None, "bad", "{}", manifest(mixins=1), "x" * 1048577):
            with self.assertRaises(ValueError):
                inspect_jar(archive(meta))

    def test_continue_after_error(self):
        with redirect_stdout(io.StringIO()) as output:
            self.assertEqual(main([io.BytesIO(b"broken"), archive(manifest())]), 1)
        first, second = map(json.loads, output.getvalue().splitlines())
        self.assertIn("error", first)
        self.assertEqual(second["id"], "demo")
