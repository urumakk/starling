import struct
import unittest
from java_class_inspect import inspect_class


def u2(n):
    return struct.pack(">H", n)


def utf(s):
    b = s.encode()
    return b"\x01" + u2(len(b)) + b


def sample():
    pool = utf("Example") + b"\x07" + u2(1) + utf("java/lang/Object") + b"\x07" + u2(3)
    return bytes.fromhex("cafebabe00000041") + u2(5) + pool + b"".join(map(u2, [1, 2, 4, 0, 0, 0, 0]))


class ClassTests(unittest.TestCase):
    def test_minimal(self):
        c = inspect_class(sample())
        self.assertEqual(c["name"], "Example")
        self.assertEqual(c["parent"], "java/lang/Object")
        self.assertEqual(c["major"], 65)
        self.assertFalse(c["mixin_candidate"])

    def test_truncation(self):
        for n in range(len(sample())):
            with self.assertRaises(ValueError):
                inspect_class(sample()[:n])

    def test_invalid_magic(self):
        with self.assertRaises(ValueError):
            inspect_class(bytes(12))
