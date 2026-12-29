"""Build a standalone synthetic Fabric item probe. API stubs used only at compile time."""
from itertools import permutations
from pathlib import Path
import io
import json, os, struct, subprocess, sys, tempfile, zipfile, zlib

STUBS = {
    "net.fabricmc.api.ModInitializer": "public interface ModInitializer { void onInitialize(); }",
    "net.minecraft.resources.Identifier": """public class Identifier {
        public String getNamespace() { throw new AssertionError(); }
        public String getPath() { throw new AssertionError(); }
        public Identifier withPrefix(String s) { throw new AssertionError(); }
        public Identifier withSuffix(String s) { throw new AssertionError(); }
        public Identifier withPath(String s) { throw new AssertionError(); }
        public Identifier withPath(int n) { throw new AssertionError(); } // deliberately unsupported
        public static Identifier fromNamespaceAndPath(String a, String b) { throw new AssertionError(); }
    }""",
    "net.minecraft.resources.ResourceKey": """public class ResourceKey<T> {
        public static <T> ResourceKey<T> create(ResourceKey<? extends Registry<T>> a, Identifier b) { throw new AssertionError(); }
    }""",
    "net.minecraft.core.Registry": """public interface Registry<T> {
        static <V, T extends V> T register(Registry<V> a, Identifier b, T c) { throw new AssertionError(); }
        static <V, T extends V> T register(Registry<V> a, ResourceKey<V> b, T c) { throw new AssertionError(); }
    }""",
    "net.minecraft.core.DefaultedRegistry": "public interface DefaultedRegistry<T> extends Registry<T> {}",
    "net.minecraft.core.registries.Registries": "public class Registries { public static ResourceKey<Registry<Item>> ITEM; }",
    "net.minecraft.core.registries.BuiltInRegistries": "public class BuiltInRegistries { public static DefaultedRegistry<Item> ITEM; }",
    # Extra fields and the int overload exercise rejected constants, owners and descriptors.
    "net.minecraft.world.item.Rarity": "public enum Rarity { COMMON, UNCOMMON, RARE, EPIC, LEGENDARY; public static int LEVEL; }",
    "net.minecraft.world.item.Other": "public class Other { public static Rarity UNCOMMON; }",
    "net.minecraft.world.item.Item": """public class Item {
        public Item(Properties p) {}
        public static class Properties {
            public Properties setId(ResourceKey<Item> a) { throw new AssertionError(); }
            public Properties stacksTo(int n) { throw new AssertionError(); }
            public Properties rarity(Rarity r) { throw new AssertionError(); }
            public Properties rarity(int r) { throw new AssertionError(); }
        }
    }""",
}
IMPORTS = """import net.fabricmc.api.ModInitializer;
import net.minecraft.resources.*;
import net.minecraft.core.*;
import net.minecraft.core.registries.*;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.Rarity;
"""
PROBE = """public final class Probe implements ModInitializer {
    public void onInitialize() {
        ResourceKey<Item> key = ResourceKey.create(Registries.ITEM,
            Identifier.fromNamespaceAndPath("jar_probe", "cobalt_chip"));
        int size = 7;
        Registry.register(BuiltInRegistries.ITEM, key, new Item(
            new Item.Properties().setId(key).stacksTo(size * 3)));
        ResourceKey<Item> another = ResourceKey.create(Registries.ITEM,
            Identifier.fromNamespaceAndPath("jar_probe", "amber_chip"));
        Registry.register(BuiltInRegistries.ITEM, another, new Item(
            new Item.Properties().setId(another)));
    }
}"""
DERIVED = """public final class Probe implements ModInitializer {
    private static final Identifier BASE = Identifier.fromNamespaceAndPath("jar_ids", "chip");
    private static final Identifier BLUE = BASE.withPrefix("cobalt_");
    private static final ResourceKey<Item> BLUE_KEY = ResourceKey.create(Registries.ITEM, BLUE);

    public void onInitialize() {
        Registry.register(BuiltInRegistries.ITEM, BLUE,
            new Item(new Item.Properties().setId(BLUE_KEY).stacksTo(13)));
        Identifier amber = BASE.withPath("amber").withSuffix("_chip");
        ResourceKey<Item> key = ResourceKey.create(Registries.ITEM, amber);
        Registry.register(BuiltInRegistries.ITEM, key,
            new Item(new Item.Properties().setId(key).stacksTo(29)));
        Identifier jade = Identifier.fromNamespaceAndPath(BLUE.getNamespace(), BASE.getPath())
            .withPrefix("jade_");
        ResourceKey<Item> jadeKey = ResourceKey.create(Registries.ITEM, jade);
        Registry.register(BuiltInRegistries.ITEM, jade,
            new Item(new Item.Properties().setId(jadeKey).stacksTo(47)));
    }
}"""
HELPER = """public final class HelperProbe implements ModInitializer {
    public static final Item COBALT = register("cobalt_chip", 21);
    private static final Item AMBER = register("amber_chip", 64);

    private static ResourceKey<Item> key(String name) {
        return ResourceKey.create(Registries.ITEM, Identifier.fromNamespaceAndPath("jar_helper_probe", name));
    }
    private static int size(int n) { return n * 2; }
    private static Item register(String name, int count) {
        ResourceKey<Item> k = key(name);
        return Registry.register(BuiltInRegistries.ITEM, k,
            new Item(new Item.Properties().setId(k).stacksTo(count)));
    }
    public void onInitialize() {
        Item result = register("jade_chip", size(5));
    }
}"""
# The entrypoint and item registry are intentionally in different classes, and the
# factory is public in a subpackage. Each class file is built from original stubs.
MULTI = {
    "bridgeprobe.MultiProbe": """public final class MultiProbe implements ModInitializer {
        public static final String MOD_ID = "jar_multi_probe";
        public static final int EXTRA_STACK = 7;
        public void onInitialize() {
            Item item = ModItems.COBALT; // getstatic initializes ModItems first.
            ModItems.initialize();
            ModItems.initialize(); // must not register the final fields twice.
            Item another = bridgeprobe.factory.ItemFactory.register("onyx_chip", EXTRA_STACK);
        }
    }""",
    "bridgeprobe.ModItems": """final class ModItems {
        static final Item COBALT = bridgeprobe.factory.ItemFactory.register("cobalt_chip", 21);
        static final Item AMBER = bridgeprobe.factory.ItemFactory.register("amber_chip", 64);
        static final Item JADE = bridgeprobe.factory.ItemFactory.register("jade_chip", 10);
        private ModItems() {}
        static void initialize() {}
    }""",
    "bridgeprobe.factory.ItemFactory": """public final class ItemFactory {
        private ItemFactory() {}
        public static Item register(String name, int size) {
            ResourceKey<Item> key = Keys.key(name);
            return Registry.register(BuiltInRegistries.ITEM, key,
                new Item(new Item.Properties().setId(key).stacksTo(size)));
        }
    }""",
    "bridgeprobe.factory.Keys": """final class Keys {
        private Keys() {}
        static ResourceKey<Item> key(String name) {
            return ResourceKey.create(Registries.ITEM, Identifier.fromNamespaceAndPath(bridgeprobe.MultiProbe.MOD_ID, name));
        }
    }""",
}
# Same registrations, but the public factory and its keys live only in a nested library.
NESTED = {
    name.replace("bridgeprobe", "nestedprobe"): source.replace("bridgeprobe", "nestedprobe")
    .replace("jar_multi_probe", "jar_nested_probe")
    for name, source in MULTI.items()
}

MULTI_NEGATIVE = {
    "bridgeprobe.EmptyUtility": "final class EmptyUtility { private EmptyUtility() {} }",
    "bridgeprobe.CycleRoot": """public final class CycleRoot implements ModInitializer {
        public void onInitialize() { Item a = CycleA.A; }
    }""",
    "bridgeprobe.CycleA": "final class CycleA { static final Item A = CycleB.B; }",
    "bridgeprobe.CycleB": "final class CycleB { static final Item B = CycleA.A; }",
    "bridgeprobe.MethodCycleRoot": """public final class MethodCycleRoot implements ModInitializer {
        public void onInitialize() { MethodCycleA.call(); }
    }""",
    "bridgeprobe.MethodCycleA": "final class MethodCycleA { static void call() { MethodCycleB.call(); } }",
    "bridgeprobe.MethodCycleB": "final class MethodCycleB { static void call() { MethodCycleA.call(); } }",
}
def json_bytes(x): return json.dumps(x, separators=(",", ":")).encode()

def png(color):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
    pixels = bytearray()
    for y in range(16):
        pixels.append(0)
        for x in range(16):
            if abs(x-7.5) + abs(y-7.5) > 10:
                pixels.extend((0,0,0,0))
            else:
                light = 1.25 if x+y < 12 else .65 if x+y > 19 else 1
                pixels.extend(tuple(min(255, int(c*light)) for c in color)+(255,))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR",struct.pack(">IIBBBBB",16,16,8,6,0,0,0)) + chunk(b"IDAT",zlib.compress(pixels)) + chunk(b"IEND",b"")

# Every input is an independent entrypoint. Only the valid multi-item probe is packaged.
RARITY_LEVELS = ("COMMON", "UNCOMMON", "RARE", "EPIC")
RARITY_CALLS = (".setId(KEY)", ".stacksTo(16)", ".rarity(Rarity.UNCOMMON)")


def rarity_fixtures():
    def registration(path, calls):
        suffix = "" if path == "shard" else "_" + path.upper()
        key = "KEY" + suffix
        return f'''    private static final ResourceKey<Item> {key} = ResourceKey.create(Registries.ITEM,
        Identifier.fromNamespaceAndPath("jar_rarity", "{path}"));
    private static final Item SHARD{suffix} = Registry.register(BuiltInRegistries.ITEM, {key},
        new Item(new Item.Properties(){calls.replace("KEY", key)}));
'''

    def probe(*items):
        return ("public final class Probe implements ModInitializer {\n" + "".join(items)
                + "    public void onInitialize() {}\n}\n")

    prefix = "".join(RARITY_CALLS[:2])
    full = "".join(RARITY_CALLS)
    double = prefix + ".rarity(Rarity.COMMON).rarity(Rarity.UNCOMMON)"
    single = {
        "Control": prefix,
        **{level.title(): prefix + f".rarity(Rarity.{level})" for level in RARITY_LEVELS},
        "Twice": double,
        "BadRarityName": full.replace("UNCOMMON", "LEGENDARY"),
        "BadRarityOwner": full.replace("Rarity.UNCOMMON", "net.minecraft.world.item.Other.UNCOMMON"),
        "BadRarityType": full.replace("Rarity.UNCOMMON", "Rarity.LEVEL"),
        "RarityDefaultStack": full.replace(".stacksTo(16)", ""),
        "BadRarityOverload": full.replace("Rarity.UNCOMMON", "1"),
        "RarityMissingKey": full.replace(".setId(KEY)", ""),
        "RarityBadStack": full.replace("(16)", "(100)"),
        **{f"RarityOrder{i}": "".join(order) for i, order in enumerate(permutations(RARITY_CALLS))},
    }
    sources = {name: probe(registration("shard", calls)) for name, calls in single.items()}
    sources["InvalidSecond"] = probe(registration("shard", full), registration("invalid", double))
    sources["RarityProbe"] = probe(
        registration("plain_shard", prefix),
        registration("common_shard", single["Common"]),
        registration("shard", single["Uncommon"]),
        registration("rare_shard", ".rarity(Rarity.RARE).setId(KEY).stacksTo(16)"),
        registration("epic_shard", ".stacksTo(16).rarity(Rarity.EPIC).setId(KEY)"),
    )
    # A separate namespace lets both Android probes coexist in the import cache.
    sources["BatchProbe"] = sources["RarityProbe"].replace('"jar_rarity"', '"jar_batch"')
    return sources


def build(out):
    out = Path(out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        temp=Path(temp); sources=[]
        for fqcn, source in STUBS.items():
            f=temp/(fqcn.replace(".","/")+".java"); f.parent.mkdir(parents=True,exist_ok=True)
            package=fqcn.rsplit(".",1)[0]
            f.write_text("package "+package+";\n"+(IMPORTS if package!="net.fabricmc.api" else "")+source)
            sources.append(f)
        base=PROBE
        mutations={
            "Probe":base,
            **rarity_fixtures(),
            "DerivedProbe":DERIVED,
            "WrongId":DERIVED.replace("ITEM, jade,", "ITEM, BLUE,"),
            "WrongOverload":DERIVED.replace('withPath("amber")', 'withPath(2)'),
            "ForeignId":DERIVED.replace('"jar_ids"', '"foreign"'),
            "MutableId":DERIVED.replace("final Identifier BASE", "Identifier BASE"),
            "MutableKey":DERIVED.replace("final ResourceKey<Item>", "ResourceKey<Item>"),
            "WrongKey":DERIVED.replace("ResourceKey<Item> BLUE_KEY", "ResourceKey<?> BLUE_KEY")
                             .replace(".setId(BLUE_KEY)", ".setId(ResourceKey.create(Registries.ITEM, BLUE))"),
            "DuplicateId":DERIVED.replace('"jade_"', '"amber_"'),
            "BadPrefix":DERIVED.replace('"jade_"', '"../"'),
            "BadSuffix":DERIVED.replace('"_chip"', '":chip"'),
            "BadPath":DERIVED.replace('"amber"', '"bad//path"'),
            "OversizeId":DERIVED.replace('"jade_"', '"' + 'a' * 125 + '"'),
            "Foreign":base.replace('"jar_probe"', '"minecraft"'),
            "BadStack":base.replace("size * 3", "100"),
            "Unsupported":base.replace("int size = 7;", "int size = Math.abs(-7);"),
            "Duplicate":base.replace('"amber_chip"', '"cobalt_chip"'),
            "Constructor":base.replace("public void onInitialize()", "public Probe() { System.out.println(42); } public void onInitialize()"),
            "Fields":base.replace("public void onInitialize()", "static int x=1; public void onInitialize()"),
            "HelperProbe":HELPER,
            "Recursive":HELPER.replace("return n * 2;", "return size(n);"),
            "UnsupportedHelper":HELPER.replace("return n * 2;", "return Math.abs(n);"),
            "DuplicateHelper":HELPER.replace('"jade_chip"', '"cobalt_chip"'),
            "MutableField":HELPER.replace("public static final Item COBALT", "public static Item COBALT"),
            "UnusedHelper":HELPER.replace("public void onInitialize()", "private static int unused(int n) { return n; } public void onInitialize()"),
            "ForeignHelper":HELPER.replace('"jar_helper_probe"', '"minecraft"'),
            "BadHelperStack":HELPER.replace("size(5)", "size(50)"),
            "NoFieldInit":HELPER.replace('register("cobalt_chip", 21)', 'null'),
            "InstanceHelper":HELPER.replace('private static int size', 'private int size'),

        }
        for cls, source in mutations.items():
            f=temp/"bridgeprobe"/(cls+".java"); f.parent.mkdir(parents=True,exist_ok=True)
            f.write_text("package bridgeprobe;\n"+IMPORTS+source.replace("HelperProbe" if "class HelperProbe" in source else "Probe",cls))
            sources.append(f)
        for fqcn, source in (MULTI | MULTI_NEGATIVE | NESTED).items():
            f=temp/(fqcn.replace(".","/")+".java")
            f.parent.mkdir(parents=True,exist_ok=True)
            f.write_text("package "+fqcn.rsplit(".",1)[0]+";\n"+IMPORTS+source)
            sources.append(f)
        javac=["javac"] if __import__("shutil").which("javac") else ["java","-m","jdk.compiler/com.sun.tools.javac.Main"]
        subprocess.run(javac+["-source","21","-target","21","-g:none","-d",str(temp/"classes")]+list(map(str,sources)), check=True)
        for cls in mutations:
            (out/(cls+".class")).write_bytes((temp/"classes"/"bridgeprobe"/(cls+".class")).read_bytes())
        for fqcn in MULTI | MULTI_NEGATIVE | NESTED:
            classpath=fqcn.replace(".","/")+".class"
            dst=out/classpath
            dst.parent.mkdir(parents=True,exist_ok=True)
            dst.write_bytes((temp/"classes"/classpath).read_bytes())
    def package(namespace, cls, filename, entries, classes=None):
        manifest={"schemaVersion":1,"id":namespace,"version":"1.0.0","name":{"Probe":"JAR Bridge Probe","RarityProbe":"JAR Rarity Probe","BatchProbe":"JAR Batch Probe","DerivedProbe":"JAR Identifier Probe","HelperProbe":"JAR Helper Probe","MultiProbe":"JAR Multi-Class Probe"}[cls],
                  "environment":"*","entrypoints":{"main":[f"bridgeprobe.{cls}"]},"depends":{"fabricloader":"*","minecraft":"26.3"}}
        if cls == "BatchProbe":
            manifest.update(mixins=[], jars=[], languageAdapters={})
            manifest["entrypoints"] = {
                "main": [{"adapter": "default", "value": f"bridgeprobe.{cls}"}],
                "client": [],
            }
        if classes is NESTED:
            nested = io.BytesIO()
            with zipfile.ZipFile(nested, "w", zipfile.ZIP_DEFLATED) as lib:
                lib.writestr("fabric.mod.json", json_bytes({
                    "schemaVersion": 1, "id": "probe_factory", "version": "1.0.0"
                }))
                for name in NESTED:
                    if ".factory." in name:
                        path = name.replace(".", "/") + ".class"
                        lib.write(out/path, path)
            manifest["name"] = "JAR Nested Probe"
            manifest["entrypoints"]["main"] = ["nestedprobe.MultiProbe"]
            manifest["depends"]["probe_factory"] = "1.0.0"
            manifest["jars"] = [{"file": "META-INF/jars/factory.jar"}]
        with zipfile.ZipFile(out/filename,"w",zipfile.ZIP_DEFLATED) as jar:
            jar.writestr("fabric.mod.json",json_bytes(manifest))
            if classes is NESTED:
                jar.writestr("META-INF/jars/factory.jar", nested.getvalue())
                commands = "".join(f"give @s {namespace}:{entry[0]} {count}\n"
                                   for entry, count in zip(entries, [22, 65, 11, 8], strict=True))
                jar.writestr(f"data/{namespace}/function/teste.mcfunction", commands)
            if cls == "BatchProbe":
                commands = "".join(f"give @s {namespace}:{path} 17\n" for path, *_ in entries)
                jar.writestr(f"data/{namespace}/function/teste.mcfunction", commands)
            if classes is None:
                jar.write(out/(cls+".class"),f"bridgeprobe/{cls}.class")
            else:
                for fqcn in classes:
                    if classes is NESTED and ".factory." in fqcn:
                        continue
                    classpath=fqcn.replace(".","/")+".class"
                    jar.write(out/classpath, classpath)
            for path,color,en,pt in entries:
                jar.writestr(f"assets/{namespace}/items/{path}.json",json_bytes({"model":{"type":"minecraft:model","model":f"{namespace}:item/{path}"}}))
                jar.writestr(f"assets/{namespace}/models/item/{path}.json",json_bytes({"parent":"minecraft:item/generated","textures":{"layer0":f"{namespace}:item/{path}"}}))
                jar.writestr(f"assets/{namespace}/textures/item/{path}.png",png(color))
            for lang,i in (("en_us",2),("pt_br",3)):
                jar.writestr(f"assets/{namespace}/lang/{lang}.json",json_bytes({f"item.{namespace}.{x[0]}":x[i] for x in entries}))
    entries=[("cobalt_chip",(44,125,230),"Cobalt Chip","Fragmento de cobalto"),
             ("amber_chip",(239,151,38),"Amber Chip","Fragmento de âmbar")]
    package("jar_probe","Probe","Jar-Bridge-Probe-1.0.0.jar",entries)
    package("jar_ids","DerivedProbe","Jar-Identifier-Probe-1.0.0.jar",
            entries+[("jade_chip",(41,190,115),"Jade Chip","Fragmento de jade")])
    shards = [
        ("plain_shard", (165, 165, 165), "Plain Shard", "Fragmento sem raridade"),
        ("common_shard", (210, 210, 210), "Common Shard", "Fragmento comum"),
        ("shard", (245, 205, 55), "Uncommon Shard", "Fragmento incomum"),
        ("rare_shard", (60, 200, 230), "Rare Shard", "Fragmento raro"),
        ("epic_shard", (180, 70, 205), "Epic Shard", "Fragmento épico"),
    ]
    package("jar_rarity", "RarityProbe", "Jar-Rarity-Probe-1.0.0.jar", shards)
    package("jar_batch", "BatchProbe", "Jar-Batch-Probe-1.0.0.jar", shards)
    package("jar_helper_probe","HelperProbe","Jar-Helper-Probe-1.0.0.jar",
            entries+[("jade_chip",(41,190,115),"Jade Chip","Fragmento de jade")])
    package("jar_multi_probe","MultiProbe","Jar-MultiClass-Probe-1.0.0.jar",
            entries+[("jade_chip",(41,190,115),"Jade Chip","Fragmento de jade"),
                     ("onyx_chip",(65,56,83),"Onyx Chip","Fragmento de ônix")],
            classes=MULTI)
    package("jar_nested_probe", "MultiProbe", "Jar-Nested-Probe-1.0.0.jar",
            entries+[("jade_chip",(41,190,115),"Jade Chip","Fragmento de jade"),
                     ("onyx_chip",(65,56,83),"Onyx Chip","Fragmento de ônix")],
            classes=NESTED)
    return out
if __name__=="__main__":
    print(build(sys.argv[1] if len(sys.argv)>1 else "probe-output"))

