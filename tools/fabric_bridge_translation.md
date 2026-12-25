# Fabric bridge: JVM bytecode to Rust, experimental

This developer tool is a first step toward a generic converter. It reads a
Java class in a local JAR, verifies a small subset of JVM instructions and
generates a standalone Rust function. It does not run the original bytecode,
install a mod, load dependencies, execute class initialization or implement the
Fabric API. The caller must explicitly decide how to bind a translated method
to a compatible game hook.

## Usage

Inspect the methods of a class (use its JVM internal name, without .class):

```sh
python3 tools/java_bytecode_translate.py mod.jar --class example/ModMath
```

Translate one selected method. The output must be a new file:

```sh
python3 tools/java_bytecode_translate.py mod.jar --class example/ModMath \
  --method calculate --descriptor '(II)I' --output calculate.rs
rustc --edition=2021 --crate-type lib calculate.rs
```

The report emits a stable Rust function symbol. The generated function accepts
signed 32-bit integers and returns `Result<i32, &'static str>`. Integer overflow,
shift masks, signed and unsigned shifts, narrowing conversions and the
MIN_VALUE / -1 edge case use JVM arithmetic semantics. Division by zero comes
back as an error, which is the bridge caller's responsibility to interpret.

## Scope

- Static concrete unsynchronized methods, descriptors consisting solely of
  zero or more int parameters and an int return.
- Integer constants, locals, basic stack operations, arithmetic, bitwise
  operations, narrowing conversions, and forward conditional branches.
- Bounds and initialized-local checks on every reachable control-flow edge;
  no native calls, fields, objects, loops, exception handlers, arbitrary
  switches, reflection, or allocation.
- Class and method names are never injected into generated Rust identifiers.
  The symbol is derived from a hash of their identity.
- Unsupported methods are reported explicitly. A result labeled
  `translated_subset` means the isolated method body is supported, not that
  the whole class, JAR, or mod is compatible. Class initialization, method
  accessibility, registry integration and surrounding state remain separate.

## Tests

```sh
python3 -m unittest discover -s tools -p 'test_java*.py' -v
```

The fixture is original Java code compiled in a temporary directory by the JDK.
If rustc is available, the differential test builds emitted Rust and compares
its output with the JVM on 35 cases including overflow, branches, casts, shifts
and divide-by-zero. It is skipped locally when rustc is unavailable. No game
files or third-party JARs are needed.
