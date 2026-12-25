"""Inspect Java class structure without loading or executing code (Python 3.10+)."""
import argparse
import json
import struct
import zipfile
from pathlib import Path


class Reader:
    def __init__(self, data):
        self.data = memoryview(data)
        self.pos = 0

    def take(self, n):
        if n < 0 or self.pos + n > len(self.data):
            raise ValueError("truncated class file")
        result = self.data[self.pos:self.pos+n]
        self.pos += n
        return result

    def u1(self):
        return self.take(1)[0]

    def u2(self):
        return int.from_bytes(self.take(2), "big")

    def u4(self):
        return int.from_bytes(self.take(4), "big")


def inspect_class(data):
    r = Reader(data)
    if r.u4() != 0xCAFEBABE:
        raise ValueError("not a class file")
    minor, major, count = r.u2(), r.u2(), r.u2()
    if count < 1:
        raise ValueError("invalid constant pool size")
    pool = [None] * count
    i = 1
    while i < count:
        tag = r.u1()
        if tag == 1:
            # JVM modified UTF-8 differs for NUL and surrogate pairs. Names
            # in this report use replacement characters for unsupported bytes.
            value = bytes(r.take(r.u2())).decode("utf-8", errors="replace")
        elif tag in (3, 4):
            value = bytes(r.take(4)).hex()
        elif tag in (5, 6):
            value = bytes(r.take(8)).hex()
            if i + 1 >= count:
                raise ValueError("invalid wide constant")
        elif tag in (7, 8, 16, 19, 20):
            value = r.u2()
        elif tag in (9, 10, 11, 12, 17, 18):
            value = (r.u2(), r.u2())
        elif tag == 15:
            value = (r.u1(), r.u2())
        else:
            raise ValueError(f"unknown constant pool tag {tag}")
        pool[i] = (tag, value)
        i += 2 if tag in (5, 6) else 1

    def get(index, tag):
        if not 0 < index < count or pool[index] is None or pool[index][0] != tag:
            raise ValueError("invalid constant pool reference")
        return pool[index][1]

    def utf(index):
        return get(index, 1)

    def class_name(index):
        return utf(get(index, 7)) if index else None

    def attributes():
        result = []
        for _ in range(r.u2()):
            name = utf(r.u2())
            r.take(r.u4())
            result.append(name)
        return result

    def members():
        result = []
        for _ in range(r.u2()):
            flags, name, desc = r.u2(), utf(r.u2()), utf(r.u2())
            result.append(dict(name=name, descriptor=desc, flags=flags,
                               attributes=attributes()))
        return result

    flags, this, parent = r.u2(), r.u2(), r.u2()
    interfaces = [class_name(r.u2()) for _ in range(r.u2())]
    fields, methods = members(), members()
    attrs = attributes()
    if r.pos != len(r.data):
        raise ValueError("trailing class bytes")
    references = []
    for entry in pool:
        if entry and entry[0] in (9, 10, 11):
            owner, pair = entry[1]
            name, desc = get(pair, 12)
            references.append(dict(kind={9:"field",10:"method",11:"interface"}[entry[0]],
                                   owner=class_name(owner), name=utf(name), descriptor=utf(desc)))
    return dict(name=class_name(this), parent=class_name(parent), major=major,
                minor=minor, flags=flags, interfaces=interfaces, fields=fields,
                methods=methods, attributes=attrs, references=references,
                mixin_candidate=any(e and e[0] == 1 and
                    e[1].startswith("Lorg/spongepowered/asm/mixin/") for e in pool))


def inspect_jar(path):
    reports, errors = [], []
    with zipfile.ZipFile(path) as jar:
        entries = [i for i in jar.infolist() if i.filename.endswith(".class")]
        if len(entries) > 20000 or sum(i.file_size for i in entries) > 128 * 1024 * 1024:
            raise ValueError("class archive exceeds limits")
        for entry in entries:
            if entry.file_size > 8 * 1024 * 1024:
                errors.append(dict(file=entry.filename, error="class exceeds limit"))
                continue
            try:
                reports.append(inspect_class(jar.read(entry)))
            except (ValueError, zipfile.BadZipFile) as error:
                errors.append(dict(file=entry.filename, error=str(error)))
    return dict(classes=reports, errors=errors)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jar", type=Path)
    args = parser.parse_args()
    try:
        report = inspect_jar(args.jar)
        print(json.dumps(report, indent=2, ensure_ascii=True))
        raise SystemExit(bool(report["errors"]))
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        parser.exit(1, f"{error}\n")
