import json
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

from java_bytecode_translate import (
    Unsupported, decode, load_class, report_methods, translate_method, verify,
)

HERE = Path(__file__).resolve().parent

JAVA = """
public class BridgeFixture {
    public static int arithmetic(int a, int b) {
        int c = a * b + 1234567;
        c++;
        return (c ^ (a >>> b)) - (b << a);
    }
    public static int choose(int a, int b) {
        if (a < b) return a + 1;
        return b - 1;
    }
    public static int join(int a, int b) {
        int c;
        if (a < b) c = a + 1;
        else c = b - 1;
        return c * 2;
    }
    public static int divide(int a, int b) { return a / b; }
    public static int remainder(int a, int b) { return a % b; }
    public static int casts(int a, int b) { return (byte)a + (char)b + (short)a; }
    public static int unsupported(int a) { return Math.abs(a); }
    public static int loop(int a) { while (a > 0) a--; return a; }
    public static int caught(int a) { try { return 1 / a; } catch (Exception e) { return 0; } }
    public static int constant() { return -2147483648; }
    public static void main(String[] args) {
        int a = Integer.parseInt(args[1]), b = Integer.parseInt(args[2]);
        try {
            int v = switch (args[0]) {
                case "arithmetic" -> arithmetic(a, b);
                case "choose" -> choose(a, b);
                case "join" -> join(a, b);
                case "divide" -> divide(a, b);
                case "remainder" -> remainder(a, b);
                case "casts" -> casts(a, b);
                case "constant" -> constant();
                default -> throw new IllegalArgumentException();
            };
            System.out.println(v);
        } catch (ArithmeticException e) { System.out.println("ERR"); }
    }
}
"""


class VerifierTests(unittest.TestCase):
    def test_rejects_invalid_programs(self):
        for program in (
            "60ac",       # operand underflow
            "15ffac",     # local out of bounds
            "1bac",       # local not initialized
            "03a70000",   # backward/self edge
            "03a70002ac", # branch into an operand
            "03",         # falls off code
            "0304ac",     # extra operand at return
            "b80001ac",   # external method invocation
            "12ffac",     # missing integer constant
            "10",         # truncated operand
            "0399000704a7000303ac", # mismatched stack on join
        ):
            with self.subTest(program=program), self.assertRaises(ValueError):
                verify(decode(bytes.fromhex(program), {}), 4, 2, 1)

    def test_valid_const(self):
        ins = decode(bytes.fromhex("110400ac"), {})
        self.assertEqual(verify(ins, 1, 0, 0), {0: 0, 3: 1})

    def test_integer_constant_and_branch(self):
        ins = decode(bytes.fromhex("1a9a00061201ac04ac"), {1: 1024})
        self.assertEqual(verify(ins, 1, 1, 1), {0: 0, 1: 1, 4: 0, 6: 1, 7: 0, 8: 1})


@unittest.skipUnless(shutil.which("java"), "Java compiler/runtime unavailable")
class CompiledFixtureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.root = Path(cls.tmp.name)
        src = cls.root / "BridgeFixture.java"
        src.write_text(JAVA, encoding="utf-8")
        cmd = ["java", "-m", "jdk.compiler/com.sun.tools.javac.Main", "-d", str(cls.root), str(src)]
        process = subprocess.run(cmd, capture_output=True, text=True)
        if process.returncode:
            cls.tmp.cleanup()
            raise RuntimeError(process.stderr)
        cls.jar = cls.root / "fixture.jar"
        with zipfile.ZipFile(cls.jar, "w") as jar:
            jar.write(cls.root / "BridgeFixture.class", "BridgeFixture.class")
        cls.info = load_class(cls.jar, "BridgeFixture")

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def method(self, name):
        return next(m for m in self.info["methods"] if m["name"] == name)

    def test_report(self):
        report = {m["name"]: m for m in report_methods(self.info)}
        for name in ("arithmetic", "choose", "join", "divide", "remainder", "casts", "constant"):
            self.assertEqual(report[name]["status"], "translated_subset", report[name])
        for name in ("unsupported", "loop", "caught", "main", "<init>"):
            self.assertEqual(report[name]["status"], "unsupported", report[name])

    def test_source(self):
        _, source = translate_method(self.info, self.method("arithmetic"))
        for operation in ("wrapping_mul", "wrapping_add", "wrapping_sub", "wrapping_shr", "wrapping_shl", "^"):
            self.assertIn(operation, source)
        _, source = translate_method(self.info, self.method("divide"))
        self.assertIn('Err("division by zero")', source)
        self.assertIn("wrapping_div", source)
        _, source = translate_method(self.info, self.method("constant"))
        self.assertIn("-2147483648i32", source)

    def test_cli_rejects_and_does_not_overwrite(self):
        out = self.root / "out.rs"
        cmd = [sys.executable, str(HERE / "java_bytecode_translate.py"), str(self.jar),
               "--class", "BridgeFixture", "--method", "choose", "--descriptor", "(II)I",
               "--output", str(out)]
        first = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(json.loads(first.stdout)["status"], "translated_subset")
        before = out.read_bytes()
        self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
        self.assertEqual(before, out.read_bytes())
        bad = self.root / "bad.rs"
        cmd[cmd.index("choose")] = "unsupported"
        cmd[cmd.index("(II)I")] = "(I)I"
        cmd[-1] = str(bad)
        self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
        self.assertFalse(bad.exists())

    def test_duplicate_classes_rejected(self):
        with zipfile.ZipFile(self.root / "duplicate.jar", "w") as jar:
            import warnings
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", UserWarning)
                for _ in range(2):
                    jar.write(self.root / "BridgeFixture.class", "BridgeFixture.class")
        with self.assertRaises(ValueError):
            load_class(self.root / "duplicate.jar", "BridgeFixture")

    @unittest.skipUnless(shutil.which("rustc"), "rustc unavailable")
    def test_rust_jvm_differential(self):
        snippets, cases = [], []
        values = [(0, 0), (5, 3), (-5, 3), (-2147483648, -1), (2147483647, 33)]
        for name in ("arithmetic", "choose", "join", "divide", "remainder", "casts", "constant"):
            symbol, source = translate_method(self.info, self.method(name))
            snippets.append(source)
            for a, b in values:
                args = "" if name == "constant" else f"{a}i32, {b}i32"
                cases.append((name, a, b, f'{symbol}({args})'))
        body = "\n".join(f'println!("{{}}", {invoke}.map(|v| v.to_string()).unwrap_or_else(|_| "ERR".to_string()));'
                         for _, _, _, invoke in cases)
        rust = self.root / "differential.rs"
        exe = self.root / "differential"
        rust.write_text("\n".join(snippets) + "\nfn main() {\n" + body + "\n}\n")
        subprocess.run(["rustc", "--edition=2021", str(rust), "-o", str(exe)], check=True, capture_output=True)
        actual = subprocess.check_output([str(exe)], text=True).splitlines()
        expected = [subprocess.check_output(["java", "-cp", str(self.root), "BridgeFixture", name, str(a), str(b)],
                                            text=True).strip() for name, a, b, _ in cases]
        self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
