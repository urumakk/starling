# Experimental Fabric item bridge (Starling fork)

The importer recognizes a restricted, straight-line subset of named Fabric initializer bytecode.
It never invokes Java or compiles arbitrary code on the device. For each recognized plain item it
generates a Sunrise content registry declaration using a plain stick template, original item ID,
and a stack size (default 64). The original JAR remains in the verified resource cache.

## Supported subset

- One public plain class implementing ModInitializer, no fields, trivial constructor, only onInitialize.
- Named item registry, ResourceKey/Identifier, Item.Properties.setId/stacksTo and plain Item.
- Integer literals, locals and wrapping addition/subtraction/multiplication.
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
FABRIC_PROBE_CLASSES=/tmp/fabric-probe /tmp/fabric-item-tests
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
