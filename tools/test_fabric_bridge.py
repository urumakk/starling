"""Run python3 -m unittest discover -s tools -p 'test_fabric*.py'."""
import hashlib
import tempfile
import tomllib
import unittest
import zipfile
from pathlib import Path

from fabric_bridge import stage
import json


class BridgeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.jar = Path(tmp.name) / "test.jar"
        self.out = Path(tmp.name) / "home"

    def build(self, *entries, version="1.2.3+26.3"):
        with zipfile.ZipFile(self.jar, "w") as jar:
            jar.writestr("fabric.mod.json", json.dumps(dict(schemaVersion=1, id="demo", version=version)))
            for name in entries:
                jar.writestr(name, "{}")

    def test_external_layer(self):
        self.build("assets/demo/lang/en_us.json", "data/demo/recipe/a.json")
        result = stage(self.jar, self.out)
        self.assertEqual(result["resources"], 2)
        with zipfile.ZipFile(result["package"]) as package:
            self.assertEqual(package.namelist(), ["sunrise-mod.toml"])
            data = tomllib.loads(package.read("sunrise-mod.toml").decode())
        raw = self.jar.read_bytes()
        sha = hashlib.sha512(raw).hexdigest()
        self.assertEqual(data["jar"], [dict(id="demo", version="1.2.3+26.3", sha512=sha)])
        self.assertEqual((self.out / "jars" / (sha + ".jar")).read_bytes(), raw)

    def test_mixed_requires_opt_in(self):
        self.build("assets/demo/lang/en_us.json", "Start.class")
        with self.assertRaisesRegex(ValueError, "partial"):
            stage(self.jar, self.out)
        self.assertEqual(stage(self.jar, self.out, True)["omitted_behavior"], ["classes"])

    def test_code_only(self):
        self.build("Start.class")
        with self.assertRaisesRegex(ValueError, "manual port"):
            stage(self.jar, self.out, True)
        self.assertFalse(self.out.exists())

    def test_invalid_layer(self):
        self.build("data/demo/recipe/a.json", "assets/demo/../../bad")
        with self.assertRaises(ValueError):
            stage(self.jar, self.out)
        self.assertFalse(self.out.exists())

    def test_preserve_existing_directory(self):
        self.out.mkdir()
        with self.assertRaises(FileExistsError):
            stage(self.jar, self.out)
        self.assertTrue(self.out.exists())

    def test_reject_manifest_injection(self):
        self.build("assets/demo/lang/en_us.json", version='1"\n[native]')
        with self.assertRaises(ValueError):
            stage(self.jar, self.out)
