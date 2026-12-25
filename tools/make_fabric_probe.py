"""Build a standalone synthetic Fabric item probe. API stubs used only at compile time."""
from pathlib import Path
import json, os, struct, subprocess, sys, tempfile, zipfile, zlib

STUBS = {
    "net.fabricmc.api.ModInitializer": "public interface ModInitializer { void onInitialize(); }",
    "net.minecraft.resources.Identifier": """public class Identifier {
        public static Identifier fromNamespaceAndPath(String a, String b) { throw new AssertionError(); }
    }""",
    "net.minecraft.resources.ResourceKey": """public class ResourceKey<T> {
        public static <T> ResourceKey<T> create(ResourceKey<? extends Registry<T>> a, Identifier b) { throw new AssertionError(); }
    }""",
    "net.minecraft.core.Registry": """public interface Registry<T> {
        static <V, T extends V> T register(Registry<V> a, ResourceKey<V> b, T c) { throw new AssertionError(); }
    }""",
    "net.minecraft.core.DefaultedRegistry": "public interface DefaultedRegistry<T> extends Registry<T> {}",
    "net.minecraft.core.registries.Registries": "public class Registries { public static ResourceKey<Registry<Item>> ITEM; }",
    "net.minecraft.core.registries.BuiltInRegistries": "public class BuiltInRegistries { public static DefaultedRegistry<Item> ITEM; }",
    "net.minecraft.world.item.Item": """public class Item {
        public Item(Properties p) {}
        public static class Properties {
            public Properties setId(ResourceKey<Item> a) { throw new AssertionError(); }
            public Properties stacksTo(int n) { throw new AssertionError(); }
        }
    }""",
}
IMPORTS = """import net.fabricmc.api.ModInitializer;
import net.minecraft.resources.*;
import net.minecraft.core.*;
import net.minecraft.core.registries.*;
import net.minecraft.world.item.Item;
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
        javac=["javac"] if __import__("shutil").which("javac") else ["java","-m","jdk.compiler/com.sun.tools.javac.Main"]
        subprocess.run(javac+["-source","21","-target","21","-g:none","-d",str(temp/"classes")]+list(map(str,sources)), check=True)
        for cls in mutations:
            (out/(cls+".class")).write_bytes((temp/"classes"/"bridgeprobe"/(cls+".class")).read_bytes())
    def package(namespace, cls, filename, entries):
        manifest={"schemaVersion":1,"id":namespace,"version":"1.0.0","name":"JAR Bridge Probe" if cls=="Probe" else "JAR Helper Probe",
                  "environment":"*","entrypoints":{"main":[f"bridgeprobe.{cls}"]},"depends":{"fabricloader":"*","minecraft":"26.3"}}
        with zipfile.ZipFile(out/filename,"w",zipfile.ZIP_DEFLATED) as jar:
            jar.writestr("fabric.mod.json",json_bytes(manifest))
            jar.write(out/(cls+".class"),f"bridgeprobe/{cls}.class")
            for path,color,en,pt in entries:
                jar.writestr(f"assets/{namespace}/items/{path}.json",json_bytes({"model":{"type":"minecraft:model","model":f"{namespace}:item/{path}"}}))
                jar.writestr(f"assets/{namespace}/models/item/{path}.json",json_bytes({"parent":"minecraft:item/generated","textures":{"layer0":f"{namespace}:item/{path}"}}))
                jar.writestr(f"assets/{namespace}/textures/item/{path}.png",png(color))
            for lang,i in (("en_us",2),("pt_br",3)):
                jar.writestr(f"assets/{namespace}/lang/{lang}.json",json_bytes({f"item.{namespace}.{x[0]}":x[i] for x in entries}))
    entries=[("cobalt_chip",(44,125,230),"Cobalt Chip","Fragmento de cobalto"),
             ("amber_chip",(239,151,38),"Amber Chip","Fragmento de âmbar")]
    package("jar_probe","Probe","Jar-Bridge-Probe-1.0.0.jar",entries)
    package("jar_helper_probe","HelperProbe","Jar-Helper-Probe-1.0.0.jar",
            entries+[("jade_chip",(41,190,115),"Jade Chip","Fragmento de jade")])
    return out
if __name__=="__main__":
    print(build(sys.argv[1] if len(sys.argv)>1 else "probe-output"))

