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
        }
        for cls, source in mutations.items():
            f=temp/"bridgeprobe"/(cls+".java"); f.parent.mkdir(parents=True,exist_ok=True)
            f.write_text("package bridgeprobe;\n"+IMPORTS+source.replace("Probe",cls))
            sources.append(f)
        javac=["javac"] if __import__("shutil").which("javac") else ["java","-m","jdk.compiler/com.sun.tools.javac.Main"]
        subprocess.run(javac+["-source","21","-target","21","-g:none","-d",str(temp/"classes")]+list(map(str,sources)), check=True)
        for cls in mutations:
            (out/(cls+".class")).write_bytes((temp/"classes"/"bridgeprobe"/(cls+".class")).read_bytes())
    manifest={"schemaVersion":1,"id":"jar_probe","version":"1.0.0","name":"JAR Bridge Probe","environment":"*","entrypoints":{"main":["bridgeprobe.Probe"]},"depends":{"fabricloader":"*","minecraft":"26.3"}}
    with zipfile.ZipFile(out/"Jar-Bridge-Probe-1.0.0.jar","w",zipfile.ZIP_DEFLATED) as jar:
        jar.writestr("fabric.mod.json",json_bytes(manifest))
        jar.write(out/"Probe.class","bridgeprobe/Probe.class")
        for path, color in (("cobalt_chip",(44,125,230)),("amber_chip",(239,151,38))):
            jar.writestr(f"assets/jar_probe/items/{path}.json",json_bytes({"model":{"type":"minecraft:model","model":f"jar_probe:item/{path}"}}))
            jar.writestr(f"assets/jar_probe/models/item/{path}.json",json_bytes({"parent":"minecraft:item/generated","textures":{"layer0":f"jar_probe:item/{path}"}}))
            jar.writestr(f"assets/jar_probe/textures/item/{path}.png",png(color))
        for lang, names in (("en_us",("Cobalt Chip","Amber Chip")),("pt_br",("Fragmento de cobalto","Fragmento de âmbar"))):
            jar.writestr(f"assets/jar_probe/lang/{lang}.json",json_bytes(dict(zip(("item.jar_probe.cobalt_chip","item.jar_probe.amber_chip"),names))))
    return out
if __name__=="__main__":
    print(build(sys.argv[1] if len(sys.argv)>1 else "probe-output"))
