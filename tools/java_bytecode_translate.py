"""Experimental JVM-to-Rust translator for verified, pure static int methods.

Reads class files as data. Emits Rust source, never executes imported Java or
automatically installs a mod. Unsupported instructions and control flow fail
closed. This is a development tool, not a Fabric runtime.
"""
import argparse
import hashlib
import json
import re
import zipfile
from pathlib import Path

from java_class_inspect import inspect_class, Reader

LIMIT_CLASS = 8 * 1024 * 1024
LIMIT_TOTAL = 128 * 1024 * 1024
MAX_CLASSES = 20000


class Unsupported(ValueError):
    """Method cannot be translated without broader JVM support."""


BINARY = {
    0x60: "wrapping_add", 0x64: "wrapping_sub", 0x68: "wrapping_mul",
    0x6c: "wrapping_div", 0x70: "wrapping_rem", 0x78: "wrapping_shl",
    0x7a: "wrapping_shr", 0x7c: "ushr", 0x7e: "&", 0x80: "|", 0x82: "^",
}
COMPARE = ["==", "!=", "<", ">=", ">", "<="]


def decode(code, constants):
    """Decode only the explicitly supported subset, with byte-accurate offsets."""
    if not 0 < len(code) <= 8192:
        raise Unsupported("code length outside supported range")
    reader = Reader(code)
    ins = {}
    while reader.pos < len(code):
        pc = reader.pos
        op = reader.u1()
        arg = None
        if 0x02 <= op <= 0x08:
            kind, arg = "const", op - 3
        elif op in (0x10, 0x11):
            kind = "const"
            arg = int.from_bytes(reader.take(1 if op == 0x10 else 2), "big", signed=True)
        elif op in (0x12, 0x13):
            index = reader.u1() if op == 0x12 else reader.u2()
            if index not in constants:
                raise Unsupported(f"non-integer ldc at {pc}")
            kind, arg = "const", constants[index]
        elif op == 0x15 or 0x1a <= op <= 0x1d:
            kind, arg = "load", reader.u1() if op == 0x15 else op - 0x1a
        elif op == 0x36 or 0x3b <= op <= 0x3e:
            kind, arg = "store", reader.u1() if op == 0x36 else op - 0x3b
        elif op == 0x84:
            kind, arg = "inc", (reader.u1(), int.from_bytes(reader.take(1), "big", signed=True))
        elif op in BINARY:
            kind, arg = "binary", BINARY[op]
        elif op == 0x74:
            kind = "neg"
        elif 0x91 <= op <= 0x93:
            kind, arg = "cast", ["i8", "u16", "i16"][op - 0x91]
        elif 0x99 <= op <= 0xa4:
            offset = int.from_bytes(reader.take(2), "big", signed=True)
            kind = "if_zero" if op <= 0x9e else "if_two"
            arg = (COMPARE[op - (0x99 if kind == "if_zero" else 0x9f)], pc + offset)
        elif op == 0xa7:
            kind, arg = "goto", pc + int.from_bytes(reader.take(2), "big", signed=True)
        elif op in (0x00, 0x57, 0x59, 0x5f, 0xac):
            kind = {0x00:"nop", 0x57:"pop", 0x59:"dup", 0x5f:"swap", 0xac:"return"}[op]
        else:
            raise Unsupported(f"unsupported opcode 0x{op:02x} at {pc}")
        ins[pc] = (kind, arg, reader.pos)
        if len(ins) > 1024:
            raise Unsupported("too many instructions")
    return ins


def verify(ins, max_stack, max_locals, nargs):
    """Validate stack depth, initialized locals and every forward control edge."""
    if not 0 < max_stack <= 1024 or not nargs <= max_locals <= 1024:
        raise Unsupported("invalid or oversized stack/local limits")
    incoming = {0: (0, frozenset(range(nargs)))}
    heights = {}
    returns = 0

    def edge(pc, target, height, initialized):
        if target not in ins or target <= pc:
            raise Unsupported(f"invalid or backward control edge {pc}->{target}")
        old = incoming.get(target)
        if old is not None:
            if old[0] != height:
                raise Unsupported(f"stack height mismatch at {target}")
            initialized &= old[1]
        incoming[target] = (height, initialized)

    for pc, (kind, arg, next_pc) in ins.items():
        if pc not in incoming:
            raise Unsupported(f"unreachable instruction at {pc}")
        height, initialized = incoming[pc]
        heights[pc] = height
        need, delta = {
            "const": (0, 1), "load": (0, 1), "store": (1, -1),
            "inc": (0, 0), "binary": (2, -1), "neg": (1, 0),
            "cast": (1, 0), "if_zero": (1, -1), "if_two": (2, -2),
            "goto": (0, 0), "nop": (0, 0), "pop": (1, -1),
            "dup": (1, 1), "swap": (2, 0), "return": (1, -1),
        }[kind]
        if height < need or height + delta > max_stack:
            raise Unsupported(f"operand stack out of bounds at {pc}")
        if kind in ("load", "store", "inc"):
            local = arg[0] if kind == "inc" else arg
            if local >= max_locals:
                raise Unsupported(f"local index out of bounds at {pc}")
            if kind == "store":
                initialized |= {local}
            elif local not in initialized:
                raise Unsupported(f"uninitialized local at {pc}")
        if kind == "return":
            if height != 1:
                raise Unsupported(f"nonempty stack at return {pc}")
            returns += 1
            continue
        height += delta
        if kind == "goto":
            edge(pc, arg, height, initialized)
        else:
            edge(pc, next_pc, height, initialized)
            if kind.startswith("if_"):
                edge(pc, arg[1], height, initialized)
    if not returns:
        raise Unsupported("no int return")
    return heights


def rust_source(symbol, ins, heights, max_stack, max_locals, nargs):
    """Generate standalone Rust with verified stack locations and JVM int semantics."""
    params = ", ".join(f"arg{i}: i32" for i in range(nargs))
    lines = [
        "#[allow(unused_mut, unused_assignments, unused_variables)]",
        f"pub fn {symbol}({params}) -> Result<i32, &'static str> {{",
        f"    let mut locals = [0i32; {max_locals}];",
        f"    let mut stack = [0i32; {max_stack}];",
    ]
    lines += [f"    locals[{i}] = arg{i};" for i in range(nargs)]
    lines += ["    let mut pc = 0usize;", "    loop {", "        match pc {"]
    for pc, (kind, arg, next_pc) in ins.items():
        h = heights[pc]
        top, left = f"stack[{h-1}]", f"stack[{h-2}]"
        stmts = []
        if kind == "const":
            stmts.append(f"stack[{h}] = {arg}i32;")
        elif kind == "load":
            stmts.append(f"stack[{h}] = locals[{arg}];")
        elif kind == "store":
            stmts.append(f"locals[{arg}] = {top};")
        elif kind == "inc":
            i, amount = arg
            stmts.append(f"locals[{i}] = locals[{i}].wrapping_add({amount}i32);")
        elif kind == "binary":
            if arg in ("wrapping_div", "wrapping_rem"):
                stmts.append(f'if {top} == 0 {{ return Err("division by zero"); }}')
            if arg in ("&", "|", "^"):
                expr = f"{left} {arg} {top}"
            elif arg == "ushr":
                expr = f"(({left} as u32).wrapping_shr({top} as u32)) as i32"
            elif arg in ("wrapping_shl", "wrapping_shr"):
                expr = f"{left}.{arg}({top} as u32)"
            else:
                expr = f"{left}.{arg}({top})"
            stmts.append(f"{left} = {expr};")
        elif kind == "neg":
            stmts.append(f"{top} = {top}.wrapping_neg();")
        elif kind == "cast":
            stmts.append(f"{top} = ({top} as {arg}) as i32;")
        elif kind == "dup":
            stmts.append(f"stack[{h}] = {top};")
        elif kind == "swap":
            stmts.append(f"stack.swap({h-2}, {h-1});")
        if kind == "return":
            stmts.append(f"return Ok({top});")
        elif kind == "goto":
            stmts.append(f"pc = {arg};")
        elif kind.startswith("if_"):
            cmp, target = arg
            a, b = (top, "0") if kind == "if_zero" else (left, top)
            stmts.append(f"pc = if {a} {cmp} {b} {{ {target} }} else {{ {next_pc} }};")
        else:
            stmts.append(f"pc = {next_pc};")
        lines.append(f"            {pc} => {{")
        lines.extend(f"                {s}" for s in stmts)
        lines.append("            }")
    lines += ['            _ => return Err("invalid translated program counter"),',
              "        }", "    }", "}"]
    return "\n".join(lines) + "\n"


def translate_method(class_info, method):
    if not 45 <= class_info["major"] <= 70:
        raise Unsupported("unsupported class version")
    flags = method["flags"]
    if not flags & 0x0008 or flags & (0x0020 | 0x0100 | 0x0400):
        raise Unsupported("requires a static, unsynchronized, concrete method")
    if method["name"] in ("<init>", "<clinit>"):
        raise Unsupported("initializers are not translated")
    match = re.fullmatch(r"\((I{0,255})\)I", method["descriptor"])
    if not match:
        raise Unsupported("only int parameters and int return are supported")
    code = method.get("code")
    if code is None or code["exceptions"]:
        raise Unsupported("missing Code or exception handlers")
    nargs = len(match[1])
    ins = decode(code["bytecode"], class_info["integer_constants"])
    heights = verify(ins, code["max_stack"], code["max_locals"], nargs)
    identity = json.dumps([class_info["name"], method["name"], method["descriptor"]])
    symbol = "jvm_" + hashlib.sha256(identity.encode()).hexdigest()[:24]
    return symbol, rust_source(symbol, ins, heights, code["max_stack"], code["max_locals"], nargs)


def load_class(jar_path, class_name):
    # Exact internal class name, not a filesystem path.
    if not class_name or any(p in ("", ".", "..") for p in class_name.split("/")):
        raise ValueError("invalid internal class name")
    with zipfile.ZipFile(jar_path) as jar:
        entries = [e for e in jar.infolist() if e.filename.endswith(".class")]
        if len(entries) > MAX_CLASSES or sum(e.file_size for e in entries) > LIMIT_TOTAL:
            raise ValueError("class archive exceeds limits")
        wanted = [e for e in entries if e.filename == class_name + ".class"]
        if len(wanted) != 1 or wanted[0].file_size > LIMIT_CLASS:
            raise ValueError("class missing, duplicated or oversized")
        info = inspect_class(jar.read(wanted[0]), include_code=True)
    if info["name"] != class_name:
        raise ValueError("class name does not match JAR entry")
    return info


def report_methods(info):
    report = []
    for method in info["methods"]:
        entry = {k: method[k] for k in ("name", "descriptor")}
        try:
            symbol, _ = translate_method(info, method)
            entry.update(status="translated_subset", rust_symbol=symbol)
        except ValueError as error:
            entry.update(status="unsupported", reason=str(error))
        report.append(entry)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--class", dest="class_name", required=True, help="JVM internal name: pkg/Class")
    parser.add_argument("--method")
    parser.add_argument("--descriptor", help="JVM descriptor, e.g. (II)I")
    parser.add_argument("--output", type=Path, help="new Rust source file")
    args = parser.parse_args()
    if any((args.method, args.descriptor, args.output)) and not all((args.method, args.descriptor, args.output)):
        parser.error("--method, --descriptor and --output must be used together")
    try:
        info = load_class(args.jar, args.class_name)
        if args.output is None:
            print(json.dumps({"class": info["name"], "methods": report_methods(info)}, indent=2))
            return
        selected = [m for m in info["methods"] if (m["name"], m["descriptor"]) == (args.method, args.descriptor)]
        if len(selected) != 1:
            raise ValueError("method not found or duplicated")
        symbol, source = translate_method(info, selected[0])
        # Never overwrite existing source or write any byte until translation succeeds.
        with args.output.open("x", encoding="utf-8") as out:
            out.write(source)
        print(json.dumps({"status": "translated_subset", "symbol": symbol, "output": str(args.output)}))
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
