# Experimental Fabric item bridge (Starling fork)

The importer recognizes a restricted, straight-line subset of named Fabric initializer bytecode.
It never invokes Java or compiles arbitrary code on the device. For each recognized plain item it
generates a Sunrise content registry declaration using a plain stick template, original item ID,
and a stack size (default 64). The original JAR remains in the verified resource cache.

## Supported subset

- One public plain class implementing ModInitializer, trivial constructor, and onInitialize;
  additional plain classes in the same JAR may contain static helpers and final item fields.
- Optional static initializer and static final plain Item fields, assigned exclusively in the class initializer.
- Literal static final String and int fields with JVM ConstantValue metadata (such as MOD_ID);
  computed or mutable fields are not accepted.
- Static helpers called from the initializer or another helper, resolving owner, name, signature and
  access flags against the same JAR; parameter types are int,
  String, ResourceKey and Identifier; returns may additionally be void or a registered plain Item.
- Classes are initialized at first active use (static calls/fields), not archive order; same-class
  static accesses work during initialization, but cross-class initialization cycles are rejected.
- Limits: 16 classes, 1 MiB per class, 4 MiB total class bytes, 16 helpers per class, 4 arguments per
  helper, 8 call frames, 64 translated items and 32,768 instructions across the archive.
  Unused classes/helpers, unresolved/inaccessible references, recursion beyond the depth limit,
  uninitialized or reassigned fields and reserved runtime class names are rejected.
- Named item registry, ResourceKey/Identifier, Item.Properties.setId/stacksTo and plain Item.
- Integer literals, locals and JVM integer arithmetic, shifts and bitwise operations.
  Division and remainder by zero reject the translation.
- Item model JSON must exist. Item namespace must be the Fabric manifest ID.
- No mixins, nested JARs, arbitrary dependencies, other calls, custom item subclasses or branches.
- All or nothing; unsupported code continues through the preexisting resource-only path.

The bridge is not a general Fabric loader. It does not run Java, and cannot translate custom
events, blocks, entities, mixins, tools or item behavior. It is a deliberately small proof of concept.

## Reproducible test

Run from repository root (JDK 21 or later, Python 3, Rust):
```sh
python tools/make_fabric_probe.py /tmp/fabric-probe
rustc --edition 2024 --test crates/sunrise-client/src/fabric_item_bridge.rs -o /tmp/fabric-item-tests
FABRIC_PROBE_CLASSES=/tmp/fabric-probe /tmp/fabric-item-tests --include-ignored
```
The regular Rust suite reports tests that depend on generated inputs as ignored. The
standalone command above includes those cases. To run the full set of generated
fixtures (including the client importer), use the same directory and the repository's
exact-test runner. It requires one passing test per selection and fails on missing input.

```sh
FABRIC_PROBE_CLASSES=/tmp/fabric-probe python3 tools/ci/ignored_tests.py \
  --needs FABRIC_PROBE_CLASSES --one-process-each
```

The synthetic test jar is compiled against minimal original signature stubs, which are not packed
in the jar. It is not a claim of verified compatibility with a real Minecraft installation.
The Android test uses its own original pixel textures and name strings.

1. Open Jar-Bridge-Probe-1.0.0.jar with the updated fork.
2. Expect "2 plain items translated". Enable the resulting content mod in a new world.
3. Use `/give @s jar_probe:cobalt_chip 64` and `/give @s jar_probe:amber_chip 64`.
4. Expect cobalt stacks of 21 (21+21+21+1) and amber default 64. Check appearance, drop/pickup,
   saving and reloading. Do not experiment on an important world.
5. If an older resource-only bridge for jar_probe already exists, remove/disable that bridge first.

## Probe for static fields and helper methods

`Jar-Helper-Probe-1.0.0.jar` is a separate mod (`jar_helper_probe`). It registers two final
static items during class initialization and a third through nested helper calls during onInitialize.
Expect **3 plain items translated**, then test in a new world:

- `/give @s jar_helper_probe:cobalt_chip 64` — stacks of 21.
- `/give @s jar_helper_probe:amber_chip 64` — stacks of 64.
- `/give @s jar_helper_probe:jade_chip 64` — stacks of 10.

The same test suite exercises recursive and unsupported calls, foreign namespaces, bad stack sizes,
duplicates, mutable/missing fields, unused and instance helpers, truncated class files and 25,000
deterministic byte mutations. Arbitrary JVM code, dynamically loaded classes and external dependencies remain unsupported.


## Probe for multi-class registration

`Jar-MultiClass-Probe-1.0.0.jar` (namespace `jar_multi_probe`) contains an initializer, a static item
registry, a public factory in a subpackage and a package-private key helper. It also uses named
String and integer constants. The entrypoint reads a
foreign static field first, calls the registry initializer twice, then calls the factory directly.
Expect **4 plain items translated**; initialization must register each item only once.

- `/give @s jar_multi_probe:cobalt_chip 64` — stacks of 21.
- `/give @s jar_multi_probe:amber_chip 64` — stacks of 64.
- `/give @s jar_multi_probe:jade_chip 64` — stacks of 10.
- `/give @s jar_multi_probe:onyx_chip 64` — stacks of 7.

Tests reverse archive class order and reject missing/duplicate classes, extra unused classes, reserved
class names, visibility violations, field initialization cycles and cross-class method recursion.
The multi-class fixtures also receive deterministic byte mutations. The device test still requires
a Starling APK containing this revision.

## Derived identifiers and reusable item keys

The translator supports immutable static final Identifier and ResourceKey<Item> fields assigned
once by their owner's class initializer. It recognizes Identifier.getNamespace(), getPath(),
withPrefix(String), withSuffix(String) and withPath(String). All intermediate identifiers must
remain in the manifest namespace and pass the same restricted path checks (1–128 bytes).
Registry.register accepts a matching Identifier or ResourceKey for the plain item's setId key.
A mismatch, mutable field, incompatible generic key or unsupported overload rejects the entire
item translation. The importer can still report resource-only fallback.

The same generation and test commands above include Jar-Identifier-Probe-1.0.0.jar (jar_ids)
and eleven negative Java fixtures. The probe contains only the original entrypoint and resources.
On a build with this change, expect **3 plain items translated**. In a fresh world with the
probe enabled and no stack override, check one extra unit over each limit:

- `/give @s jar_ids:cobalt_chip 14` — 13 + 1.
- `/give @s jar_ids:amber_chip 30` — 29 + 1.
- `/give @s jar_ids:jade_chip 48` — 47 + 1.

This test covers symbolic item registration only. It does not exercise live Java callbacks,
Mixins, or the independent Fabric Host.

## Explicit item rarity

The importer recognizes a direct read of a vanilla `Rarity` constant followed by
`Item.Properties.rarity(Rarity)`. It checks the field owner, descriptor, constant name
and method signature. The generated item declaration preserves explicit `common`
and omits the rarity field when the builder does not set it. Repeated rarity setters
are outside this subset and reject the whole item translation, including earlier items.
The importer can still keep the original resources.

Use the generator and standalone bridge test above. To also exercise the package
writer and reader on desktop, run from the repository root with the same fixture directory.

```sh
test -s /tmp/fabric-probe/RarityProbe.class && \
  FABRIC_PROBE_CLASSES=/tmp/fabric-probe cargo test --locked -p sunrise-client-lib \
  --no-default-features --lib import::tests::fabric_layer_ -- --include-ignored
```

For a later device check, import `Jar-Rarity-Probe-1.0.0.jar` into a build with this
change. Enable only its generated content in a disposable world. Give the player
17 of each item with no enchantments or stack overrides. Compare the displayed
names of `jar_rarity:plain_shard` (inherited), `common_shard` (common), `shard`
(uncommon), `rare_shard` (rare) and `epic_shard` (epic) in that namespace.
Each should split into 16 and 1. Check the totals again after reloading.

## Fabric class entrypoints and the Android batch probe

The plain-item path accepts one active `main` class. It may be a dotted class name or
a [Fabric entrypoint object](https://wiki.fabricmc.net/documentation:fabric_mod_json_spec)
with a string `value` and an omitted or explicit `"default"` adapter. Empty entrypoint
lists, `mixins: []`, `jars: []` and `languageAdapters: {}` do not add code. Other
active entrypoints, member references, custom adapters, mixins, access wideners,
external dependencies and nested JARs still block item translation. A refusal names
the first unsupported feature, including when the JAR has no resources to keep.

Use the APK and `Jar-Batch-Probe-1.0.0.jar` from the same pull request revision.
The latter uses the object form with its own namespace. Expect **5 plain items
translated**. In a disposable world with commands enabled, activate only this probe.
Leave ten slots free and run `/function jar_batch:teste` once. It gives 17 of each of
`plain_shard`, `common_shard`, `shard`, `rare_shard` and `epic_shard`. Expect white,
white, yellow, aqua and light purple names, respectively. Each item should occupy
16 + 1. Save and reopen without repeating the command. Recheck counts and names.
If the function is unknown, record that separately from the import result.
