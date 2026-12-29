//! Files handed to the game from outside its folder (Android's "Open with", share and file
//! picker): what each one is, and putting it where the game finds it.
//!
//! The activity copies a file into the inbox (`inbox_dir`) as `<name>.part` and renames it to
//! `<name>` once complete. `Inbox` installs one complete file at a time on a worker thread and
//! removes it from the inbox, whatever the outcome.
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

#[path = "fabric_item_bridge.rs"]
mod fabric_item_bridge;
#[path = "fabric_nested.rs"]
mod fabric_nested;

/// Where files to import arrive.
pub fn inbox_dir() -> PathBuf {
    crate::logging::private_home().join("import-inbox")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ResourcePack,
    /// A pack with `data/` and no `assets/`: for `datapacks/`, chosen when a world is created.
    DataPack,
    ShaderPack,
    World,
    Mod,
    /// A native mod (`sunrise-native.json`): for `sunrise-native-mods/`, compiled from there.
    NativeMod,
    /// A custom GPU driver package (`meta.json`): for `gpu-drivers/`, loaded at the next
    /// start (`gpu_drivers`).
    GpuDriver,
    /// A folder sunrise-prepare made (`sunrise-resources.json`), zipped.
    Resources,
    /// Bedrock Edition content (.mcpack, .mcaddon, .mcworld, .mctemplate).
    Bedrock,
    /// A PNG: a player skin for `skins/` (`own_skin`).
    Skin,
    Unknown,
}

/// What a file is, and the folder inside the archive its content starts at: "" for the root, or
/// "name/" for its only top folder (an archive made by zipping the folder itself).
pub fn classify(path: &Path) -> (Kind, String) {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(
        ext.as_str(),
        "mcpack" | "mcaddon" | "mcworld" | "mctemplate"
    ) {
        return (Kind::Bedrock, String::new());
    }
    // A picked image may have lost its extension on the way: its first bytes tell.
    let mut head = [0u8; 8];
    if File::open(path).is_ok_and(|mut f| io::Read::read_exact(&mut f, &mut head).is_ok())
        && crate::own_skin::is_png(&head)
    {
        return (Kind::Skin, String::new());
    }
    let Some(names) = File::open(path)
        .ok()
        .and_then(|f| zip::ZipArchive::new(f).ok())
        .map(|a| {
            a.file_names()
                .filter_map(|n| n.ok().map(|n| n.into_owned()))
                .collect::<Vec<_>>()
        })
    else {
        return (Kind::Unknown, String::new());
    };
    // A custom GPU driver (Turnip, PanVK, RADV...): `meta.json` names the driver library.
    if let Some(prefix) = crate::gpu_drivers::manifest_prefix(&names)
        && crate::gpu_drivers::read_manifest(path, &prefix).is_some()
    {
        return (Kind::GpuDriver, prefix);
    }
    let found = |marker: &str| marker_prefix(&names, marker);
    // Starling: and Starling 0.8.0's (Horizon's preparer named it `horizon-resources.json`), which a
    // player with a slow connection kept to import instead of downloading the game's files (#1065).
    if let Some(prefix) = found("sunrise-resources.json").or_else(|| found(HORIZON_RESOURCES)) {
        return (Kind::Resources, prefix);
    }
    if names.iter().any(|n| n == "sunrise-native.json") {
        return (Kind::NativeMod, String::new());
    }
    // A flat package with native code (Sunrise's native mod) goes where Compile reads it.
    if (ext == "smod" || names.iter().any(|n| n == "sunrise-mod.toml"))
        && sunrise_mod_package::index::native::holds(path)
    {
        return (Kind::NativeMod, String::new());
    }
    if let Some(prefix) = found("sunrise-mod.toml") {
        return (Kind::Mod, prefix);
    }
    if ext == "smod" {
        return (Kind::Mod, String::new());
    }
    if let Some(prefix) = found("level.dat") {
        return (Kind::World, prefix);
    }
    if let Some(prefix) = found("pack.mcmeta") {
        let holds = |top: &str| {
            let at = format!("{prefix}{top}/");
            names.iter().any(|n| n.starts_with(&at))
        };
        let kind = if holds("data") && !holds("assets") {
            Kind::DataPack
        } else {
            Kind::ResourcePack
        };
        return (kind, prefix);
    }
    // OptiFine and Iris packs: a `shaders/` folder.
    if let Some(prefix) = names.iter().find_map(|n| match n.split_once('/') {
        Some(("shaders", _)) => Some(String::new()),
        Some((top, rest)) if rest.starts_with("shaders/") => Some(format!("{top}/")),
        _ => None,
    }) {
        return (Kind::ShaderPack, prefix);
    }
    (Kind::Unknown, String::new())
}

/// The next complete file of the inbox as a custom button's picture, taken out of it: any size,
/// and no skin. None while none has arrived.
pub fn take_picture() -> Option<Result<(u32, u32, Vec<u8>), String>> {
    picture_in(&inbox_dir())
}

fn picture_in(dir: &Path) -> Option<Result<(u32, u32, Vec<u8>), String>> {
    let entry = fs::read_dir(dir).ok()?.flatten().find(|e| {
        !e.file_name().to_string_lossy().ends_with(".part")
            && e.file_type().is_ok_and(|t| t.is_file())
    })?;
    let name = entry.file_name().to_string_lossy().into_owned();
    let decoded = fs::read(entry.path())
        .map_err(|e| format!("could not read {name}: {e}"))
        .and_then(|bytes| {
            crate::hud::decode_bytes(&bytes).map_err(|_| format!("{name} is not a PNG"))
        });
    let _ = fs::remove_file(entry.path());
    Some(decoded)
}

/// `marker` at the archive's root (""), or one folder down ("folder/").
fn marker_prefix(names: &[String], marker: &str) -> Option<String> {
    if names.iter().any(|n| n == marker) {
        return Some(String::new());
    }
    names.iter().find_map(|n| {
        let (top, rest) = n.split_once('/')?;
        (rest == marker).then(|| format!("{top}/"))
    })
}

/// Where imports go: the game folder, and the prepared resources' folder.
#[derive(Clone, Debug)]
pub struct Places {
    pub game: PathBuf,
    pub resources: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub kind: Kind,
    /// What the player reads: what was added, and where to turn it on.
    pub message: String,
    /// The file made, for what the game puts to use at once (a skin is chosen).
    pub path: Option<PathBuf>,
}

/// Fabric identifiers are also written into TOML and used in generated paths.
/// Accept only Fabric's identifier alphabet before doing either.
fn fabric_identity(meta: &serde_json::Value) -> io::Result<(&str, &str)> {
    let id = meta["id"].as_str().unwrap_or_default();
    let version = meta["version"].as_str().unwrap_or_default();
    let valid_id = (2..=64).contains(&id.len())
        && id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b));
    let valid_version = !version.is_empty()
        && version.len() <= 128
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+~-".contains(&b));
    if meta["schemaVersion"].as_u64() != Some(1) || !valid_id || !valid_version {
        return Err(io::Error::other("Unsupported Fabric metadata"));
    }
    Ok((id, version))
}

/// Count code and declared integration points without loading any Java classes.
fn fabric_code_summary(meta: &serde_json::Value, names: &[String]) -> String {
    let classes = names.iter().filter(|n| n.ends_with(".class")).count();
    let nested = names.iter().filter(|n| n.ends_with(".jar")).count();
    let entrypoints = meta["entrypoints"].as_object().map_or(0, |m| m.len());
    let mixins = meta["mixins"].as_array().map_or(0, |a| a.len());
    format!(
        "{classes} classes, {entrypoints} entrypoint groups, {mixins} mixin configs, {nested} nested jars"
    )
}

/// Accept only a single main class with Fabric's built-in Java adapter.
/// Empty declarations carry no code. Malformed or active integrations are rejected
/// before reading any class, including JARs undeclared in the manifest.
fn fabric_item_entrypoint(
    meta: &serde_json::Value,
    names: &[String],
    id: &str,
) -> Result<String, &'static str> {
    if matches!(id, "minecraft" | "c" | "sunrise") {
        return Err("reserved item namespace");
    }
    if meta
        .get("environment")
        .is_some_and(|x| x.as_str() != Some("*"))
    {
        return Err("unsupported Fabric environment");
    }
    for (field, reason) in [("mixins", "unsupported mixins"), ("jars", "nested JAR")] {
        if meta
            .get(field)
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            return Err(reason);
        }
    }
    if meta.get("accessWidener").is_some() {
        return Err("unsupported access widener");
    }
    if meta
        .get("languageAdapters")
        .is_some_and(|v| !v.as_object().is_some_and(|map| map.is_empty()))
    {
        return Err("unsupported language adapters");
    }
    if let Some(depends) = meta.get("depends") {
        let deps = depends.as_object().ok_or("invalid Fabric dependencies")?;
        if deps
            .keys()
            .any(|k| !matches!(k.as_str(), "fabricloader" | "minecraft" | "java"))
        {
            return Err("unsupported Fabric dependency");
        }
    }
    let content = format!("data/{id}/sunrise/");
    for name in names {
        if name.ends_with(".jar") {
            return Err("nested JAR");
        }
        if name.starts_with("META-INF/services/") {
            return Err("unsupported Java services");
        }
        if name.starts_with(&content) {
            return Err("conflicting Sunrise content");
        }
    }
    let groups = meta["entrypoints"].as_object().ok_or("no entrypoint")?;
    let main = groups
        .get("main")
        .and_then(|v| v.as_array())
        .ok_or("no main entrypoint")?;
    if main.is_empty() {
        return Err("no main entrypoint");
    }
    if main.len() != 1
        || groups
            .iter()
            .any(|(k, v)| k != "main" && !v.as_array().is_some_and(Vec::is_empty))
    {
        return Err("multiple entrypoints");
    }
    let class = match &main[0] {
        serde_json::Value::String(name) => name.as_str(),
        serde_json::Value::Object(entry) => {
            if entry
                .keys()
                .any(|k| !matches!(k.as_str(), "adapter" | "value"))
            {
                return Err("unsupported entrypoint options");
            }
            if entry
                .get("adapter")
                .is_some_and(|v| v.as_str() != Some("default"))
            {
                return Err("unsupported entrypoint adapter");
            }
            entry
                .get("value")
                .and_then(|v| v.as_str())
                .ok_or("invalid entrypoint value")?
        }
        _ => return Err("nonstandard entrypoint"),
    };
    if class.len() > 256 || class.contains('/') {
        return Err("invalid entrypoint name");
    }
    let class = class.replace('.', "/");
    if !fabric_item_bridge::class_name_ok(&class) {
        return Err("invalid entrypoint name");
    }
    Ok(class)
}

/// Recognize a deliberately small, all-or-nothing subset of Fabric entrypoints.
fn translate_fabric_items<R: io::Read + io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    meta: &serde_json::Value,
    names: &[String],
    id: &str,
) -> Result<Vec<fabric_item_bridge::Item>, &'static str> {
    use std::io::Read;
    let items = fabric_nested::translate(archive, meta, names, id)?;
    for item in &items {
        let path = format!("assets/{id}/items/{}.json", item.path);
        let mut model = Vec::new();
        archive
            .by_name(&path)
            .map_err(|_| "missing item model")?
            .take(1_048_577)
            .read_to_end(&mut model)
            .map_err(|_| "cannot read model")?;
        if model.len() > 1_048_576
            || !serde_json::from_slice::<serde_json::Value>(&model)
                .is_ok_and(|v| v["model"].is_object())
        {
            return Err("invalid item model");
        }
    }
    Ok(items)
}

/// Only migrate the mod's own legacy recipes. Modern files always win.
fn legacy_recipe_target(name: &str, id: &str) -> Option<String> {
    if matches!(id, "minecraft" | "sunrise" | "c") {
        return None;
    }
    let path = name
        .strip_prefix("data/")?
        .strip_prefix(id)?
        .strip_prefix("/recipes/")?;
    let stem = path.strip_suffix(".json")?;
    if !recipe_path(stem) {
        return None;
    }
    Some(format!("data/{id}/recipe/{path}"))
}

fn recipe_path(path: &str) -> bool {
    path.len() <= 256
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(&c))
        })
}

/// Convert vanilla JSON only. Never discard conditions, components or custom serializers.
fn convert_legacy_recipe(bytes: &[u8]) -> Option<Vec<u8>> {
    use serde_json::Value;

    fn valid(id: &str) -> bool {
        let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
        !ns.contains('/') && recipe_path(ns) && recipe_path(path)
    }
    fn ingredient(v: &mut Value) -> Option<()> {
        let obj = v.as_object()?;
        if obj.len() != 1 {
            return None;
        }
        let text = if let Some(item) = obj.get("item") {
            let id = item.as_str()?;
            valid(id).then(|| id.to_owned())?
        } else {
            let tag = obj.get("tag")?.as_str()?;
            valid(tag).then(|| format!("#{tag}"))?
        };
        *v = Value::String(text);
        Some(())
    }

    let mut value: Value = serde_json::from_slice(bytes).ok()?;
    let obj = value.as_object_mut()?;
    let kind = obj.get("type")?.as_str()?.strip_prefix("minecraft:")?;
    let cooking = match kind {
        "smelting" | "blasting" | "smoking" | "campfire_cooking" => true,
        "crafting_shapeless" | "crafting_shaped" => false,
        _ => return None,
    };
    let shaped = kind == "crafting_shaped";
    for (field, v) in obj.iter() {
        match field.as_str() {
            "type" | "result" => (),
            "group" if v.is_string() => (),
            "category" => {
                let category = v.as_str()?;
                if !(category == "misc"
                    || (cooking && matches!(category, "food" | "blocks"))
                    || (!cooking && matches!(category, "building" | "redstone" | "equipment")))
                {
                    return None;
                }
            }
            "ingredient" if cooking => (),
            "experience" if cooking && v.as_f64().is_some_and(|x| (0.0..=1000.0).contains(&x)) => {}
            "cookingtime" if cooking && v.as_u64().is_some_and(|t| (1..=72000).contains(&t)) => (),
            "pattern" | "key" if shaped => (),
            "ingredients" if !cooking && !shaped => (),
            _ => return None,
        }
    }
    if cooking {
        ingredient(obj.get_mut("ingredient")?)?;
    } else if shaped {
        let rows = obj.get("pattern")?.as_array()?;
        let width = rows.first()?.as_str()?.len();
        if !(1..=3).contains(&width) || rows.len() > 3 {
            return None;
        }
        let mut symbols = std::collections::BTreeSet::new();
        for row in rows {
            let row = row.as_str()?;
            if row.len() != width || !row.is_ascii() {
                return None;
            }
            symbols.extend(row.bytes().filter(|&c| c != b' '));
        }
        let keys = obj.get_mut("key")?.as_object_mut()?;
        if keys.is_empty() || keys.len() != symbols.len() {
            return None;
        }
        for (key, v) in keys {
            if key.len() != 1 || !symbols.contains(&key.as_bytes()[0]) {
                return None;
            }
            ingredient(v)?;
        }
    } else {
        let items = obj.get_mut("ingredients")?.as_array_mut()?;
        if !(1..=9).contains(&items.len()) {
            return None;
        }
        for item in items {
            ingredient(item)?;
        }
    }
    let result = obj.get_mut("result")?;
    if cooking {
        let id = result.as_str()?;
        if !valid(id) {
            return None;
        }
        *result = serde_json::json!({"id": id});
    } else {
        let fields = result.as_object_mut()?;
        let item = fields.remove("item")?;
        if !valid(item.as_str()?)
            || fields
                .iter()
                .any(|(k, v)| k != "count" || !v.as_u64().is_some_and(|n| (1..=64).contains(&n)))
        {
            return None;
        }
        fields.insert("id".into(), item);
    }
    serde_json::to_vec(&value).ok()
}

// Modrinth ICn1dVVw. The original class is never executed in the client.
fn crouch_release(id: &str, version: &str, fingerprint: &str) -> bool {
    id == "veinminer"
        && version == "1.0.1+mc26.3"
        && fingerprint
            == "bb57c724cc7f7369a31afd887d2ef2e48d6298da12e12c8e05a30e1e99352117ef094f1f72e440c5d9892261d980345640eaa307ece7efbb272f8a85896e0161"
}

#[test]
fn crouch_requires_exact_release() {
    let sha = "bb57c724cc7f7369a31afd887d2ef2e48d6298da12e12c8e05a30e1e99352117ef094f1f72e440c5d9892261d980345640eaa307ece7efbb272f8a85896e0161";
    assert!(crouch_release("veinminer", "1.0.1+mc26.3", sha));
    assert!(!crouch_release(
        "veinminer",
        "1.0.1+mc26.3",
        &"0".repeat(128)
    ));
    assert!(!crouch_release("veinminer", "2.14.1", sha));
    assert!(!crouch_release("mr_ore_veinminer", "1.0.1+mc26.3", sha));
}

/// Identify a local behavior preset, not the publisher or the authenticity of the JAR.
/// Only built-in behavior is enabled. No classes, assets or data from these JARs run.
fn local_preset<R: io::Read + io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    meta: &serde_json::Value,
    id: &str,
    version: &str,
) -> Option<(&'static str, &'static str, &'static str)> {
    use std::io::Read;

    let (release, group, expected, bridge, title, detail) = match id {
        "hotbarautofill" => (
            "1.3.3",
            "client",
            Some("com.draconicvelum.hotbarautofill.HotbarAutoFillMod"),
            "hotbar_fill_bridge",
            "Hotbar Auto Fill (local subset)",
            "Refill the last used item from the main inventory after an instant use.",
        ),
        "veinminer" => (
            "2.14.1",
            "main",
            Some("de.miraculixx.veinminer.Veinminer"),
            "vein_miner_bridge",
            "VeinMiner (local subset)",
            "Sneak with a suitable pickaxe to mine up to 16 connected identical ores.",
        ),
        "harvest_with_ease" => (
            "9.4.0",
            "main",
            Some("it.crystalnest.harvest_with_ease.ModLoader"),
            "harvest_ease_bridge",
            "Harvest with ease (local subset)",
            "Use empty hands on ripe wheat, carrots, potatoes, beetroots or nether wart.",
        ),
        // These two presets allow a relocated entrypoint matching the mod family.
        "stimber" | "timber" => (
            "2.1.0",
            "main",
            None,
            "timber_bridge",
            "Timber (local subset)",
            "Sneak with an axe. Cuts straight trunks under natural leaves, up to 16 logs.",
        ),
        "simpleautotool" | "simple_autotool" | "simple_auto_tool" | "simple-auto-tool" => (
            "1.1.0",
            "client",
            None,
            "auto_tool_bridge",
            "Simple AutoTool (local subset)",
            "Select a suitable hotbar tool when mining. Sneak to keep manual control.",
        ),
        _ => return None,
    };
    let suffix = version.strip_prefix(release)?;
    if !suffix.is_empty() && !suffix.starts_with(['+', '-']) {
        return None;
    }
    let entrypoints = &meta["entrypoints"];
    let entries = entrypoints[group].as_array().or_else(|| {
        (bridge == "auto_tool_bridge" && entrypoints[group].is_null())
            .then(|| entrypoints["main"].as_array())
            .flatten()
    })?;
    let [entry] = entries.as_slice() else {
        return None;
    };
    let class = entry.as_str().or_else(|| entry["value"].as_str())?;
    if class.len() > 256
        || !class.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
        })
    {
        return None;
    }
    if let Some(expected) = expected {
        if class != expected {
            return None;
        }
    } else {
        let family = if bridge == "timber_bridge" {
            "timber"
        } else {
            "autotool"
        };
        if !class.to_ascii_lowercase().replace('_', "").contains(family) {
            return None;
        }
    }
    let path = format!("{}.class", class.replace('.', "/"));
    let mut header = [0u8; 8];
    archive.by_name(&path).ok()?.read_exact(&mut header).ok()?;
    header
        .starts_with(&[0xca, 0xfe, 0xba, 0xbe])
        .then_some((bridge, title, detail))
}

/// Stage original Fabric resources for Sunrise. Never invoke a JVM or enable a mod.
fn fabric_layer(path: &Path, game: &Path) -> io::Result<Installed> {
    use sha2::{Digest, Sha256, Sha512};
    use std::io::{Read, Write};
    use sunrise_mod_package::manifest::JarRef;

    const LIMIT: u64 = 512 * 1024 * 1024;
    let file = File::open(path)?;
    if file.metadata()?.len() > LIMIT {
        return Err(io::Error::other("JAR exceeds 512 MiB"));
    }
    let mut archive = zip::ZipArchive::new(file).map_err(io::Error::other)?;
    let mut raw = Vec::new();
    archive
        .by_name("fabric.mod.json")
        .map_err(|_| io::Error::other("Expected Fabric JAR with fabric.mod.json"))?
        .take(1_048_577)
        .read_to_end(&mut raw)?;
    if raw.len() > 1_048_576 {
        return Err(io::Error::other("Fabric manifest too large"));
    }
    let meta: serde_json::Value = serde_json::from_slice(&raw).map_err(io::Error::other)?;
    let (id, version) = fabric_identity(&meta)?;
    let names = archive
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect::<Vec<_>>();
    let preset = local_preset(&mut archive, &meta, id, version);
    let code_summary = fabric_code_summary(&meta, &names);
    let mut total = 0u64;
    let mut resources = 0usize;
    let mut seen = std::collections::HashSet::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(io::Error::other)?;
        total = total.saturating_add(entry.size());
        if total > LIMIT
            || entry.enclosed_name().is_none()
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
        {
            return Err(io::Error::other("Unsafe or oversized JAR"));
        }
        let name = entry
            .name()
            .map_err(|_| io::Error::other("Invalid JAR filename"))?;
        if !seen.insert(name.to_string()) {
            return Err(io::Error::other("Duplicate JAR entry"));
        }
        if !entry.is_dir() && (name.starts_with("assets/") || name.starts_with("data/")) {
            if (preset.is_none() && name.split('/').count() < 3)
                || name.contains(['\\', ':'])
                || name
                    .split('/')
                    .any(|s| s.is_empty() || s.ends_with(['.', ' ']))
            {
                return Err(io::Error::other("Invalid JAR resource path"));
            }
            resources += 1;
        }
    }
    let translation = translate_fabric_items(&mut archive, &meta, &names, id);
    // Bound allocations and decompression even for misleading ZIP size fields.
    let mut recipes = Vec::new();
    let mut skipped = 0usize;
    let mut budget = 4 * 1024 * 1024u64;
    for name in &names {
        let Some(target) = legacy_recipe_target(name, id) else {
            continue;
        };
        if seen.contains(&target) {
            continue;
        }
        if recipes.len() >= 256 || budget == 0 {
            skipped += 1;
            continue;
        }
        let limit = budget.min(64 * 1024);
        let mut bytes = Vec::new();
        archive
            .by_name(name)
            .map_err(io::Error::other)?
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        budget = budget.saturating_sub(bytes.len() as u64);
        if bytes.len() as u64 <= limit
            && let Some(json) = convert_legacy_recipe(&bytes)
        {
            recipes.push((target, json));
        } else {
            skipped += 1;
        }
    }
    let recipe_summary = if recipes.is_empty() && skipped == 0 {
        String::new()
    } else {
        format!(
            "Legacy recipes: {} converted, {skipped} skipped. ",
            recipes.len()
        )
    };
    drop(archive);
    // The adapter is deliberately bound to the tested Fabric release, not its display name.
    let fingerprint = hash(path)?;
    let preset = if crouch_release(id, version, &fingerprint) {
        Some((
            "vein_crouch_bridge",
            "Vein Miner Crouch (native subset)",
            "Sneak with a suitable pickaxe. Up to 64 identical vanilla ores including diagonals. Disable the other VeinMiner preset.",
        ))
    } else {
        preset
    };
    let stackable = id == "stackable"
        && version == "2.1.1"
        && fingerprint
            == "dae44e5c41e8f50342da068a8ff913761012ad0bbfaf9994a8c9dcd15f6feebeef9ae10a6d8274f94eb32e56777656d546fc3d5d9d2e86d4f9fe433ca114f1e0";
    if resources == 0
        && preset.is_none()
        && !stackable
        && let Err(reason) = &translation
    {
        return Err(io::Error::other(format!(
            "{id}: no assets/data. Not translated: {reason}. {code_summary}."
        )));
    }

    let store = game.join("jars");
    let mods = game.join("sunrise-mods");
    fs::create_dir_all(&store)?;
    fs::create_dir_all(&mods)?;
    let bridge = format!(
        "fabric_{}_{}",
        id.replace('-', "_").chars().take(48).collect::<String>(),
        &format!("{:x}", Sha256::digest(id.as_bytes()))[..8]
    );
    let bridge = if stackable {
        "stackable_bridge".to_owned()
    } else if let Some((key, _, _)) = preset {
        key.to_owned()
    } else {
        bridge
    };
    let target = mods.join(format!("{bridge}.smod"));
    if target.try_exists()? {
        return Err(io::Error::other(format!(
            "{id}: resource bridge already installed"
        )));
    }
    fn hash(path: &Path) -> io::Result<String> {
        let mut source = File::open(path)?.take(LIMIT + 1);
        let mut digest = Sha512::new();
        let mut buf = [0u8; 16384];
        loop {
            let count = source.read(&mut buf)?;
            if count == 0 {
                return Ok(format!("{:x}", digest.finalize()));
            }
            digest.update(&buf[..count]);
        }
    }
    let reference =
        JarRef::new(id.to_owned(), version.to_owned(), fingerprint).map_err(io::Error::other)?;
    let cached = reference.cache_path(&store);
    let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    writer
        .start_file("sunrise-mod.toml", zip::write::SimpleFileOptions::default())
        .map_err(io::Error::other)?;
    if stackable || preset.is_some() {
        let marker = if let Some((_, title, detail)) = preset {
            writeln!(
                writer,
                r#"id = "{bridge}"
name = "{title}"
version = "0.1.0"
description = "Local survival only. {detail} No Java or original settings."
side = "both"
api = "0.2"
capabilities = ["registries"]"#
            )?;
            "enabled"
        } else {
            writer.write_all(
                br#"id = "stackable_bridge"
name = "Stackable Bridge 1024"
version = "0.3.0"
description = "Experimental local stacks. Test on a new world. No Java execution."
side = "both"
api = "0.2"
capabilities = ["registries"]
"#,
            )?;
            "stack_rule"
        };
        // A registry marker follows the world's content selection and never checks disk per tick.
        writer
            .start_file(
                format!("data/{bridge}/sunrise/item/{marker}.json"),
                zip::write::SimpleFileOptions::default(),
            )
            .map_err(io::Error::other)?;
        writer.write_all(br#"{"template":"minecraft:stick","max_stack_size":1}"#)?;
        writer
            .start_file(
                format!("assets/{bridge}/items/{marker}.json"),
                zip::write::SimpleFileOptions::default(),
            )
            .map_err(io::Error::other)?;
        writer
            .write_all(br#"{"model":{"type":"minecraft:model","model":"minecraft:item/stick"}}"#)?;
    } else {
        if let Ok(items) = &translation {
            writeln!(
                writer,
                "id = \"{bridge}\"\nname = \"{id} (translated items)\"\nversion = \"0.3.0\"\nside = \"both\"\napi = \"0.2\"\ncapabilities = [\"registries\"]\nnamespaces = [\"{id}\"]\n\n[[jar]]\nid = \"{id}\"\nversion = \"{version}\"\nsha512 = \"{}\"",
                reference.sha512()
            )?;
            for item in items {
                writer
                    .start_file(
                        format!("data/{id}/sunrise/item/{}.json", item.path),
                        zip::write::SimpleFileOptions::default(),
                    )
                    .map_err(io::Error::other)?;
                let mut declaration = serde_json::json!({
                    "template": "minecraft:stick", "max_stack_size": item.stack
                });
                if let Some(rarity) = item.rarity {
                    declaration["rarity"] = rarity.into();
                }
                serde_json::to_writer(&mut writer, &declaration).map_err(io::Error::other)?;
            }
        } else {
            let namespaces = if recipes.is_empty() {
                String::new()
            } else {
                format!("namespaces = [\"{id}\"]\n")
            };
            writeln!(
                writer,
                "id = \"{bridge}\"\nname = \"{id} (resources only)\"\nversion = \"0.2.0\"\nside = \"both\"\napi = \"0.2\"\ncapabilities = [\"registries\"]\n{namespaces}\n[[jar]]\nid = \"{id}\"\nversion = \"{version}\"\nsha512 = \"{}\"",
                reference.sha512()
            )?;
        }
        for (target, json) in recipes {
            writer
                .start_file(target, zip::write::SimpleFileOptions::default())
                .map_err(io::Error::other)?;
            writer.write_all(&json)?;
        }
    }
    let bytes = writer.finish().map_err(io::Error::other)?.into_inner();
    let mut check = zip::ZipArchive::new(io::Cursor::new(&bytes)).map_err(io::Error::other)?;
    sunrise_mod_package::Package::read_zip(&mut check).map_err(io::Error::other)?;
    let fresh = !cached.try_exists()?;
    let mut created = false;
    let result = (|| -> io::Result<()> {
        if fresh {
            let mut copy = File::create_new(&cached)?;
            created = true;
            io::copy(&mut File::open(path)?.take(LIMIT + 1), &mut copy)?;
            copy.sync_all()?;
        }
        if hash(&cached)? != reference.sha512() {
            return Err(io::Error::other("JAR cache verification failed"));
        }
        let mut package = File::create_new(&target)?;
        if let Err(e) = package.write_all(&bytes).and_then(|_| package.sync_all()) {
            drop(package);
            let _ = fs::remove_file(&target);
            return Err(e);
        }
        Ok(())
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(&cached);
    }
    result?;
    Ok(Installed {
        kind: Kind::Mod,
        message: if stackable {
            "Stackable Bridge 1024: enable in a new world under Mods & Data Packs".into()
        } else if let Some((_, title, detail)) = preset {
            format!("{title}: {detail} Enable in Mods & Data Packs. Local survival only.")
        } else {
            match &translation {
                Ok(items) => format!(
                    "{id}: {recipe_summary}{} plain items translated; {resources} assets/data. Enable in a new world under Mods & Data Packs.",
                    items.len()
                ),
                Err(reason) => format!(
                    "{id}: {resources} assets/data files only. Not translated: {reason}. {recipe_summary}{code_summary}. Options > Mods"
                ),
            }
        },
        path: Some(target),
    })
}

/// Put the file `name` (at `path`) where the game finds it.
pub fn install(path: &Path, name: &str, places: &Places) -> Result<Installed, String> {
    if Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jar"))
    {
        return fabric_layer(path, &places.game).map_err(|e| e.to_string());
    }
    // Starling: a Horizon package (`.hmod`) is a copy of it rewritten as Sunrise's, as the
    // catalog's install adopts it, and then imported as one.
    if sunrise_mod_package::horizon::holds(path) {
        let adopted = path.with_extension("adopted.smod");
        let result = fs::copy(path, &adopted)
            .map_err(|e| format!("could not import {name}: {e}"))
            .and_then(|_| {
                sunrise_mod_package::horizon::adopt(&adopted)
                    .map_err(|e| format!("could not import {name}: {e}"))
            })
            .and_then(|()| {
                let stem = Path::new(name)
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                install(&adopted, &format!("{stem}.smod"), places)
            });
        let _ = fs::remove_file(&adopted);
        return result;
    }
    let (kind, prefix) = classify(path);
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_owned());
    // An archive of one folder is named after the folder.
    let title = if prefix.is_empty() {
        safe_name(&stem)
    } else {
        safe_name(prefix.trim_end_matches('/'))
    };
    let fail = |e: io::Error| format!("could not import {name}: {e}");
    let mut made = None;
    let message = match kind {
        Kind::ResourcePack | Kind::DataPack | Kind::ShaderPack => {
            let (folder, what) = match kind {
                Kind::ResourcePack => ("resourcepacks", "Resource pack"),
                Kind::DataPack => ("datapacks", "Data pack"),
                _ => ("shaderpacks", "Shader pack"),
            };
            let dir = places.game.join(folder);
            fs::create_dir_all(&dir).map_err(fail)?;
            if prefix.is_empty() {
                // Packs are read from their zip.
                let to = unique(&dir, &title, ".zip");
                copy_file(path, &to).map_err(fail)?;
            } else {
                extract_into(path, &prefix, &unique(&dir, &title, ""), &[]).map_err(fail)?;
            }
            let turn_on = match kind {
                Kind::ResourcePack => "turn it on in Options > Resource Packs",
                Kind::DataPack => "pick it in Create New World > More > Data Packs",
                _ => "pick it in Video Settings > Shader Pack",
            };
            format!("{what} \"{title}\" added: {turn_on}")
        }
        Kind::World => {
            let dir = places.game.join("saves");
            fs::create_dir_all(&dir).map_err(fail)?;
            extract_into(path, &prefix, &unique(&dir, &title, ""), &["session.lock"])
                .map_err(fail)?;
            format!("World \"{title}\" added to Singleplayer")
        }
        Kind::Mod => {
            let dir = places.game.join("sunrise-mods");
            fs::create_dir_all(&dir).map_err(fail)?;
            if prefix.is_empty() {
                copy_file(path, &unique(&dir, &title, ".smod")).map_err(fail)?;
            } else {
                extract_into(path, &prefix, &unique(&dir, &title, ""), &[]).map_err(fail)?;
            }
            format!(
                "Mod \"{title}\" added: turn it on in Options > Mods, or, if it adds blocks or items, pick it for a new world in Create New World > More > Mods & Data Packs"
            )
        }
        Kind::NativeMod => {
            // Either format: the registry's `sunrise-native.json` bundle or a flat package.
            let bundle = sunrise_mod_package::index::native::Bundle::read(path)
                .map_err(|e| format!("{name} can't be added: {e}"))?;
            let id = bundle.manifest.id.clone();
            let dir = places.game.join("sunrise-native-mods");
            fs::create_dir_all(&dir).map_err(fail)?;
            copy_file(path, &dir.join(format!("{id}.hnmod"))).map_err(fail)?;
            format!("Native mod \"{id}\" added: compile it in Options > Mods")
        }
        Kind::GpuDriver => {
            let driver = crate::gpu_drivers::install_from_zip(path, &title)
                .map_err(|e| format!("{name} can't be added: {e}"))?;
            format!(
                "GPU driver \"{}\" added: pick it in Video Settings > GPU Drivers",
                driver.meta.name
            )
        }
        Kind::Resources => resources_message(install_resources(path, &prefix, &places.resources)?),
        Kind::Skin => {
            // The file as it came: the game lays out a legacy 64x32 one when it reads it.
            let bytes = fs::read(path).map_err(fail)?;
            crate::own_skin::decode(&bytes).map_err(|e| format!("{name} is not a skin: {e}"))?;
            let dir = places.game.join(crate::own_skin::DIR);
            fs::create_dir_all(&dir).map_err(fail)?;
            let to = unique(&dir, &title, ".png");
            copy_file(path, &to).map_err(fail)?;
            made = Some(to);
            format!("Skin \"{title}\" added and put on")
        }
        Kind::Bedrock => {
            return Err(format!(
                "{name} is Bedrock Edition content: this game plays Java Edition packs, worlds and mods"
            ));
        }
        Kind::Unknown => {
            return Err(format!(
                "the game does not know what {name} is: it takes resource packs, shader packs, \
                 worlds, mods and GPU drivers as .zip or .starling, and skins as .png"
            ));
        }
    };
    Ok(Installed {
        kind,
        message,
        path: made,
    })
}

/// Unpack prepared resources beside the current ones, check they are for this Sunrise, then
/// swap them in: a failed import leaves the old ones as they were.
/// Starling 0.8.0's prepared resources' manifest: Horizon's preparer named it so.
const HORIZON_RESOURCES: &str = "horizon-resources.json";

/// What the player reads once [`install_resources`] took a zip: `older` when an older preparer made them.
fn resources_message(older: bool) -> String {
    if older {
        "Minecraft resources from an older Starling imported: the game prepares them again at its \
         next start, taking their sounds and languages instead of downloading them"
            .to_owned()
    } else {
        "Minecraft resources imported".to_owned()
    }
}

/// Starling: a zip of prepared resources picked in the launcher (`ha_launcher::documents`), whose
/// `pack.mcmeta` made it a resource pack there (#1065): installed as the game's own resources at
/// `resources`. `None` when it holds no resources' manifest.
pub fn install_resources_zip(path: &Path, resources: &Path) -> Option<Result<String, String>> {
    let (kind, prefix) = classify(path);
    (kind == Kind::Resources)
        .then(|| install_resources(path, &prefix, resources).map(resources_message))
}

/// Whether the resources came from an older preparer (Starling 0.8.0's `horizon-resources.json`): their
/// manifest takes Sunrise's name, and the next start, finding no stamp of this preparer, sets them
/// aside and prepares again taking their assets (`preparer::set_aside_stale`).
fn install_resources(path: &Path, prefix: &str, resources: &Path) -> Result<bool, String> {
    let staged = sibling(resources, ".new");
    let _ = fs::remove_dir_all(&staged);
    extract_into(path, prefix, &staged, &[])
        .map_err(|e| format!("could not unpack the resources: {e}"))?;
    let older = !staged.join("sunrise-resources.json").is_file()
        && staged.join(HORIZON_RESOURCES).is_file();
    if older
        && let Err(e) = fs::rename(
            staged.join(HORIZON_RESOURCES),
            staged.join("sunrise-resources.json"),
        )
    {
        let _ = fs::remove_dir_all(&staged);
        return Err(format!("could not take the resources: {e}"));
    }
    let manifest: serde_json::Value = fs::read(staged.join("sunrise-resources.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let wanted = i64::from(sunrise_world::DATA_VERSION);
    if manifest["data_version"].as_i64() != Some(wanted) {
        let _ = fs::remove_dir_all(&staged);
        return Err(format!(
            "these resources are for another Minecraft version (data version {}, Sunrise needs {wanted})",
            manifest["data_version"]
        ));
    }
    let old = sibling(resources, ".old");
    let _ = fs::remove_dir_all(&old);
    if resources.exists() {
        fs::rename(resources, &old).map_err(|e| format!("could not replace the resources: {e}"))?;
    }
    if let Err(e) = fs::rename(&staged, resources) {
        // Put the old ones back.
        let _ = fs::rename(&old, resources);
        return Err(format!("could not replace the resources: {e}"));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(older)
}

/// `dir/name.suffix` beside `path`'s folder name: `resources` -> `resources.new`.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// A file or folder name made of `name` that has no path separators or reserved characters.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.is_empty() {
        "Imported".to_owned()
    } else {
        cleaned
    }
}

/// `dir/name<ext>`, or `dir/name (2)<ext>` and so on when that is taken.
fn unique(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{name}{ext}"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{name} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("an unused name")
}

/// Copy through a `.part` file, so a failed copy leaves nothing the game would read.
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    let part = sibling(to, ".part");
    fs::copy(from, &part)?;
    fs::rename(&part, to)
}

/// Unpack the archive's entries under `prefix` into the new folder `to` (through `to.part`),
/// leaving out entries named in `skip` and any whose path would leave the folder.
fn extract_into(path: &Path, prefix: &str, to: &Path, skip: &[&str]) -> io::Result<()> {
    let part = sibling(to, ".part");
    let _ = fs::remove_dir_all(&part);
    fs::create_dir_all(&part)?;
    let mut archive = zip::ZipArchive::new(File::open(path)?).map_err(io::Error::other)?;
    let prefix = Path::new(prefix.trim_end_matches('/'));
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(io::Error::other)?;
        // enclosed_name: no absolute paths and no `..`.
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let Ok(rel) = name.strip_prefix(prefix) else {
            continue;
        };
        if rel.as_os_str().is_empty()
            || rel
                .file_name()
                .is_some_and(|f| skip.iter().any(|s| f == *s))
        {
            continue;
        }
        let out = part.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        io::copy(&mut entry, &mut File::create(&out)?)?;
    }
    fs::rename(&part, to)
}

/// What the inbox is doing, for a note on screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The activity is still copying the file in.
    Receiving {
        name: String,
        bytes: u64,
    },
    Installing {
        name: String,
    },
    Done(Installed),
    Failed {
        name: String,
        error: String,
    },
}

/// The inbox, installed from one file at a time on a worker.
pub struct Inbox {
    dir: PathBuf,
    places: Places,
    running: Option<(String, JoinHandle<Result<Installed, String>>)>,
}

impl Inbox {
    pub fn new(dir: PathBuf, places: Places) -> Self {
        Self {
            dir,
            places,
            running: None,
        }
    }

    /// Look at the inbox (a few times a second at most): finish or start an import, or say what
    /// is arriving. None when nothing is happening.
    pub fn poll(&mut self) -> Option<Event> {
        if let Some((name, handle)) = &self.running {
            if !handle.is_finished() {
                return Some(Event::Installing { name: name.clone() });
            }
            let (name, handle) = self.running.take()?;
            return Some(
                match handle
                    .join()
                    .unwrap_or_else(|_| Err(format!("the import of {name} stopped")))
                {
                    Ok(installed) => Event::Done(installed),
                    Err(error) => Event::Failed { name, error },
                },
            );
        }
        let mut receiving = None;
        let mut entries: Vec<_> = fs::read_dir(&self.dir).ok()?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(arriving) = name.strip_suffix(".part") {
                let bytes = entry.metadata().map_or(0, |m| m.len());
                receiving = Some(Event::Receiving {
                    name: arriving.to_owned(),
                    bytes,
                });
                continue;
            }
            if !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let (path, places, shown) = (entry.path(), self.places.clone(), name.clone());
            let handle = std::thread::Builder::new()
                .name("sunrise-import".into())
                .spawn(move || {
                    let result = install(&path, &shown, &places);
                    let _ = fs::remove_file(&path);
                    result
                })
                .ok()?;
            self.running = Some((name.clone(), handle));
            return Some(Event::Installing { name });
        }
        receiving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn fabric_identity_rejects_unsafe_values() {
        let good = serde_json::json!({"schemaVersion": 1, "id": "demo_mod", "version": "1.2.0+mc"});
        assert_eq!(fabric_identity(&good).unwrap(), ("demo_mod", "1.2.0+mc"));
        for id in ["a", "../escape", "a/escape", "a\\\"evil", "Demo", "a\nb"] {
            let bad = serde_json::json!({"schemaVersion": 1, "id": id, "version": "1"});
            assert!(fabric_identity(&bad).is_err(), "{id:?}");
        }
        for version in ["", "../bad", "1\nside = \"both\""] {
            let bad = serde_json::json!({"schemaVersion": 1, "id": "demo", "version": version});
            assert!(fabric_identity(&bad).is_err(), "{version:?}");
        }
    }

    #[test]
    fn fabric_summary_reports_untranslated_code() {
        let meta = serde_json::json!({"entrypoints": {"main": ["Demo"], "client": ["Client"]}, "mixins": ["demo.mixins.json"]});
        let names = [
            "Demo.class",
            "Client.class",
            "META-INF/jars/api.jar",
            "assets/demo/lang/en_us.json",
        ]
        .map(str::to_owned);
        assert_eq!(
            fabric_code_summary(&meta, &names),
            "2 classes, 2 entrypoint groups, 1 mixin configs, 1 nested jars"
        );
    }

    #[test]
    fn legacy_recipe_formats() {
        let convert = |bytes: &[u8]| {
            serde_json::from_slice::<serde_json::Value>(&convert_legacy_recipe(bytes).unwrap())
                .unwrap()
        };
        let furnace = convert(
            br#"{"type":"minecraft:smelting","ingredient":{"item":"minecraft:rotten_flesh"},
                "result":"minecraft:leather","experience":0.1,"cookingtime":200}"#,
        );
        assert_eq!(furnace["ingredient"], "minecraft:rotten_flesh");
        assert_eq!(furnace["result"]["id"], "minecraft:leather");
        assert_eq!(furnace["cookingtime"], 200);
        let craft = convert(
            br#"{"type":"minecraft:crafting_shapeless","ingredients":[{"tag":"minecraft:wool"}],
                "result":{"item":"minecraft:string","count":4}}"#,
        );
        assert_eq!(craft["ingredients"][0], "#minecraft:wool");
        assert_eq!(craft["result"]["count"], 4);
        let shaped = convert(
            br#"{"type":"minecraft:crafting_shaped","pattern":["XX"," X"],
                "key":{"X":{"item":"minecraft:stone"}},"result":{"item":"minecraft:stone_button"}}"#,
        );
        assert_eq!(shaped["key"]["X"], "minecraft:stone");
        assert_eq!(shaped["result"]["id"], "minecraft:stone_button");
    }

    #[test]
    fn legacy_recipe_refusals() {
        for name in [
            "data/demo/recipes/../escape.json",
            "data/demo/recipe/modern.json",
            "data/other/recipes/item.json",
            "data/demo/recipes/.json",
        ] {
            assert!(legacy_recipe_target(name, "demo").is_none());
        }
        assert!(legacy_recipe_target("data/minecraft/recipes/x.json", "minecraft").is_none());
        let bad: &[&[u8]] = &[
            b"{",
            br#"{"type":"other:smelting","ingredient":{"item":"stone"},"result":"glass"}"#,
            br#"{"type":"minecraft:smelting","ingredient":{"item":"a","tag":"b"},"result":"c"}"#,
            br#"{"type":"minecraft:smelting","ingredient":{"item":"a"},"result":"c","conditions":[]}"#,
            br#"{"type":"minecraft:crafting_shapeless","ingredients":[{"item":"a"}],
                "result":{"item":"b","count":0}}"#,
            br#"{"type":"minecraft:crafting_shaped","pattern":["A"],"key":{"B":{"item":"a"}},
                "result":{"item":"b"}}"#,
        ];
        for bytes in bad {
            assert!(convert_legacy_recipe(bytes).is_none());
        }
    }

    #[test]
    fn fabric_layer_migrates_only_missing_recipes() {
        use std::io::Read;

        let dir = scratch("legacy-recipes");
        let jar = dir.join("demo.jar");
        let places = Places {
            game: dir.clone(),
            resources: dir.join("resources"),
        };
        let meta = br#"{"schemaVersion":1,"id":"demo","version":"1.0"}"#;
        let old = br#"{"type":"minecraft:smelting","ingredient":{"item":"minecraft:rotten_flesh"},
            "result":"minecraft:leather","experience":0.1,"cookingtime":200}"#;
        let modern = br#"{"type":"minecraft:smelting","ingredient":"minecraft:sand",
            "result":{"id":"minecraft:glass"},"experience":0.1,"cookingtime":200}"#;
        zip_of(
            &jar,
            &[
                ("fabric.mod.json", meta),
                ("data/demo/recipes/food/leather.json", old),
                ("data/demo/recipes/glass.json", old),
                ("data/demo/recipe/glass.json", modern),
                ("data/demo/recipes/bad.json", b"{"),
            ],
        );
        let added = install(&jar, "demo.jar", &places).unwrap();
        assert!(
            added
                .message
                .contains("Legacy recipes: 1 converted, 1 skipped")
        );
        let path = added.path.unwrap();
        let package = sunrise_mod_package::Package::read(&path).unwrap();
        assert!(package.manifest.owned_namespaces().any(|ns| ns == "demo"));
        let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        assert!(zip.by_name("data/demo/recipe/glass.json").is_err());
        assert!(zip.by_name("data/demo/recipe/bad.json").is_err());
        let mut json = String::new();
        zip.by_name("data/demo/recipe/food/leather.json")
            .unwrap()
            .read_to_string(&mut json)
            .unwrap();
        assert!(json.contains("minecraft:leather"));
        drop(zip);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn local_presets_are_opt_in_and_exclude_jar_payloads() {
        for (id, version, group, class, bridge) in [
            (
                "hotbarautofill",
                "1.3.3",
                "client",
                "com.draconicvelum.hotbarautofill.HotbarAutoFillMod",
                "hotbar_fill_bridge",
            ),
            (
                "veinminer",
                "2.14.1+26.3",
                "main",
                "de.miraculixx.veinminer.Veinminer",
                "vein_miner_bridge",
            ),
            (
                "harvest_with_ease",
                "9.4.0",
                "main",
                "it.crystalnest.harvest_with_ease.ModLoader",
                "harvest_ease_bridge",
            ),
            (
                "stimber",
                "2.1.0+26.3",
                "main",
                "stimber.mycf.TimberServer",
                "timber_bridge",
            ),
            (
                "simpleautotool",
                "1.1.0+mc26.3",
                "client",
                "example.SimpleAutoToolClient",
                "auto_tool_bridge",
            ),
        ] {
            let dir = scratch(bridge);
            let jar = dir.join("mod.jar");
            let places = Places {
                game: dir.clone(),
                resources: dir.join("resources"),
            };
            let meta = serde_json::json!({
                "schemaVersion": 1, "id": id, "version": version,
                "entrypoints": {(group): [class]}
            });
            let path = format!("{}.class", class.replace('.', "/"));
            zip_of(
                &jar,
                &[
                    ("fabric.mod.json", meta.to_string().as_bytes()),
                    (&path, fabric_item_bridge::PROBE_CLASS),
                    ("assets/standalone.png", b"icon"),
                ],
            );
            let mut original = zip::ZipArchive::new(File::open(&jar).unwrap()).unwrap();
            assert!(local_preset(&mut original, &meta, id, "1.3.30").is_none());
            assert!(local_preset(&mut original, &serde_json::Value::Null, id, version).is_none());
            let mut other = meta.clone();
            other["entrypoints"][group] = serde_json::json!(["example.Unrelated"]);
            assert!(local_preset(&mut original, &other, id, version).is_none());
            assert!(local_preset(&mut original, &meta, "unknown", version).is_none());
            let result = install(&jar, "mod.jar", &places).unwrap();
            assert!(result.message.contains("local subset"));
            let path = result.path.unwrap();
            let package = sunrise_mod_package::Package::read(&path).unwrap();
            assert_eq!(package.manifest.id, bridge);
            let content =
                sunrise_mod_package::content::Content::read(&path, &package.manifest).unwrap();
            assert_eq!(content.items.len(), 1);
            assert_eq!(content.items[0].id, format!("{bridge}:enabled"));
            assert_eq!(
                zip::ZipArchive::new(File::open(path).unwrap())
                    .unwrap()
                    .len(),
                3
            );
            drop(original);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn fabric_entrypoint_rejects_active_or_malformed_integrations() {
        use serde_json::json;
        let base = json!({"entrypoints": {"main": ["bridgeprobe.Probe"]}});
        let check = |meta, names: &[String]| fabric_item_entrypoint(&meta, names, "jar_probe");
        for (key, value, reason) in [
            ("mixins", json!(["mod.json"]), "unsupported mixins"),
            ("mixins", json!({}), "unsupported mixins"),
            ("jars", json!([{"file": "x.jar"}]), "nested JAR"),
            ("jars", json!(null), "nested JAR"),
            (
                "accessWidener",
                json!("example.accesswidener"),
                "unsupported access widener",
            ),
            (
                "languageAdapters",
                json!({"kotlin": "custom.Adapter"}),
                "unsupported language adapters",
            ),
            (
                "languageAdapters",
                json!([]),
                "unsupported language adapters",
            ),
            (
                "depends",
                json!({"external-mod": "*"}),
                "unsupported Fabric dependency",
            ),
            (
                "environment",
                json!("client"),
                "unsupported Fabric environment",
            ),
        ] {
            let mut meta = base.clone();
            meta[key] = value;
            assert_eq!(check(meta, &[]), Err(reason), "{key}");
        }
        for (name, reason) in [
            ("undeclared.jar", "nested JAR"),
            ("META-INF/services/Example", "unsupported Java services"),
            (
                "data/jar_probe/sunrise/item/x.json",
                "conflicting Sunrise content",
            ),
        ] {
            assert_eq!(check(base.clone(), &[name.to_owned()]), Err(reason));
        }
        for entry in [
            json!({"value": "bridgeprobe.Probe", "adapter": "kotlin"}),
            json!({"value": "bridgeprobe.Probe", "adapter": null}),
            json!({"value": "bridgeprobe.Probe", "extra": true}),
            json!({"value": "bridgeprobe.Probe::register"}),
            json!({"value": "bridgeprobe/Probe"}),
            json!({"value": "java.lang.Object"}),
            json!({"value": 123}),
            json!({"adapter": "default"}),
        ] {
            let meta = json!({"entrypoints": {"main": [entry]}});
            assert!(check(meta, &[]).is_err(), "{entry}");
        }
        for other in [json!(["Other"]), json!(null)] {
            let mut meta = base.clone();
            meta["entrypoints"]["client"] = other;
            assert_eq!(check(meta, &[]), Err("multiple entrypoints"));
        }
    }

    #[test]
    fn fabric_layer_checks_the_adapter_before_translating_any_item() {
        use serde_json::json;
        let name = "bridgeprobe.Probe";
        let model = br#"{"model":{"type":"minecraft:model","model":"minecraft:item/stick"}}"#;
        for (entry, accepted) in [
            (json!({"value": name}), true),
            (json!({"adapter": "default", "value": name}), true),
            (json!({"adapter": "other", "value": name}), false),
        ] {
            let dir = scratch("fabric-adapter");
            let jar = dir.join("probe.jar");
            let meta = json!({
                "schemaVersion": 1, "id": "jar_probe", "version": "1.0",
                "entrypoints": {"main": [entry], "client": []},
                "mixins": [], "jars": [], "languageAdapters": {}
            });
            zip_of(
                &jar,
                &[
                    ("fabric.mod.json", meta.to_string().as_bytes()),
                    ("bridgeprobe/Probe.class", fabric_item_bridge::PROBE_CLASS),
                    ("assets/jar_probe/items/cobalt_chip.json", model),
                    ("assets/jar_probe/items/amber_chip.json", model),
                ],
            );
            let result = fabric_layer(&jar, &dir).unwrap();
            let path = result.path.unwrap();
            let package = sunrise_mod_package::Package::read(&path).unwrap();
            let content =
                sunrise_mod_package::content::Content::read(&path, &package.manifest).unwrap();
            if accepted {
                assert_eq!(content.items.len(), 2, "{}", result.message);
                assert!(result.message.contains("2 plain items translated"));
            } else {
                assert!(content.items.is_empty());
                assert!(result.message.contains("unsupported entrypoint adapter"));
            }
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn fabric_layer_writes_translated_items() {
        let dir = scratch("fabric-items");
        let jar = dir.join("probe.jar");
        let meta = br#"{"schemaVersion":1,"id":"jar_probe","version":"1.0","entrypoints":{"main":["bridgeprobe.Probe"]}}"#;
        let model = br#"{"model":{"type":"minecraft:model","model":"minecraft:item/stick"}}"#;
        let places = Places {
            game: dir.clone(),
            resources: dir.join("resources"),
        };
        zip_of(
            &jar,
            &[
                ("fabric.mod.json", meta),
                ("bridgeprobe/Probe.class", fabric_item_bridge::PROBE_CLASS),
                ("assets/jar_probe/items/cobalt_chip.json", model),
                ("assets/jar_probe/items/amber_chip.json", model),
            ],
        );
        let result = install(&jar, "probe.jar", &places).unwrap();
        assert!(result.message.contains("2 plain items translated"));
        let path = result.path.unwrap();
        let package = sunrise_mod_package::Package::read(&path).unwrap();
        let content =
            sunrise_mod_package::content::Content::read(&path, &package.manifest).unwrap();
        assert_eq!(content.items.len(), 2);
        assert!(
            content
                .items
                .iter()
                .any(|i| i.id == "jar_probe:cobalt_chip" && i.max_stack_size == Some(21))
        );
        assert!(
            content
                .items
                .iter()
                .any(|i| i.id == "jar_probe:amber_chip" && i.max_stack_size == Some(64))
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore]
    fn fabric_layer_preserves_explicit_rarity() {
        check_rarity_probe("Jar-Rarity-Probe-1.0.0.jar", "jar_rarity");
    }

    #[test]
    #[ignore]
    fn fabric_layer_imports_batch_probe_with_give_function() {
        use std::io::Read;
        let jar = check_rarity_probe("Jar-Batch-Probe-1.0.0.jar", "jar_batch");
        let mut zip = zip::ZipArchive::new(File::open(jar).unwrap()).unwrap();
        let mut commands = String::new();
        zip.by_name("data/jar_batch/function/teste.mcfunction")
            .unwrap()
            .read_to_string(&mut commands)
            .unwrap();
        assert_eq!(
            commands.lines().collect::<Vec<_>>(),
            [
                "give @s jar_batch:plain_shard 17",
                "give @s jar_batch:common_shard 17",
                "give @s jar_batch:shard 17",
                "give @s jar_batch:rare_shard 17",
                "give @s jar_batch:epic_shard 17",
            ]
        );
    }

    fn check_rarity_probe(filename: &str, namespace: &str) -> PathBuf {
        use sunrise_mod_package::content::{Content, Rarity};
        let dir = scratch(namespace);
        let jar = fabric_item_bridge::probe_dir().join(filename);
        let result = fabric_layer(&jar, &dir).unwrap();
        assert!(
            result.message.contains("5 plain items translated"),
            "{}",
            result.message
        );
        let path = result.path.unwrap();
        let package = sunrise_mod_package::Package::read(&path).unwrap();
        let content = Content::read(&path, &package.manifest).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let expected = [
            ("plain_shard", None),
            ("common_shard", Some(Rarity::Common)),
            ("shard", Some(Rarity::Uncommon)),
            ("rare_shard", Some(Rarity::Rare)),
            ("epic_shard", Some(Rarity::Epic)),
        ];
        assert_eq!(content.items.len(), expected.len());
        for (name, rarity) in expected {
            let id = format!("{namespace}:{name}");
            let item = content.items.iter().find(|i| i.id == id).unwrap();
            assert_eq!(item.max_stack_size, Some(16), "{name}");
            assert_eq!(item.rarity, rarity, "{name}");
            // None also deserializes from null. Require the key to be absent.
            let file = zip
                .by_name(&format!("data/{namespace}/sunrise/item/{name}.json"))
                .unwrap();
            let fields: serde_json::Value = serde_json::from_reader(file).unwrap();
            assert_eq!(fields.get("rarity").is_some(), rarity.is_some(), "{name}");
        }
        drop(zip);
        fs::remove_dir_all(dir).unwrap();
        jar
    }

    #[test]
    #[ignore]
    fn fabric_layer_drops_all_items_on_second_rarity_error() {
        let dir = scratch("fabric-rarity-invalid");
        let jar = dir.join("invalid.jar");
        let class = fs::read(fabric_item_bridge::probe_dir().join("InvalidSecond.class")).unwrap();
        let meta = br#"{"schemaVersion":1,"id":"jar_rarity","version":"1.0","entrypoints":{"main":["bridgeprobe.InvalidSecond"]}}"#;
        let model = br#"{"model":{"type":"minecraft:model","model":"minecraft:item/stick"}}"#;
        zip_of(
            &jar,
            &[
                ("fabric.mod.json", meta),
                ("bridgeprobe/InvalidSecond.class", &class),
                ("assets/jar_rarity/items/shard.json", model),
                ("assets/jar_rarity/items/invalid.json", model),
            ],
        );
        let result = fabric_layer(&jar, &dir).unwrap();
        assert!(
            result
                .message
                .contains("Not translated: duplicate item rarity"),
            "{}",
            result.message
        );
        let path = result.path.unwrap();
        let zip = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        assert!(
            zip.file_names()
                .all(|n| !n.unwrap().starts_with("data/jar_rarity/sunrise/item/"))
        );
        drop(zip);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore]
    fn fabric_layer_imports_multi_class_probe() {
        check_library_probe("Jar-MultiClass-Probe-1.0.0.jar", "jar_multi_probe");
        check_library_probe("Jar-Nested-Probe-1.0.0.jar", "jar_nested_probe");
    }

    fn check_library_probe(filename: &str, namespace: &str) {
        let jar = fabric_item_bridge::probe_dir().join(filename);
        let dir = scratch("fabric-multiclass");
        let places = Places {
            game: dir.clone(),
            resources: dir.join("resources"),
        };
        let result = install(&jar, filename, &places).unwrap();
        assert!(
            result.message.contains("4 plain items translated"),
            "{}",
            result.message
        );
        let path = result.path.unwrap();
        let package = sunrise_mod_package::Package::read(&path).unwrap();
        let content =
            sunrise_mod_package::content::Content::read(&path, &package.manifest).unwrap();
        let expected = [
            ("cobalt_chip", 21),
            ("amber_chip", 64),
            ("jade_chip", 10),
            ("onyx_chip", 7),
        ];
        assert_eq!(content.items.len(), expected.len());
        for (name, count) in expected {
            assert!(
                content
                    .items
                    .iter()
                    .any(|item| item.id == format!("{namespace}:{name}")
                        && item.max_stack_size == Some(count))
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fabric_layer_requires_resources_and_keeps_the_original_external() {
        let dir = scratch("fabric-layer");
        let jar = dir.join("test.jar");
        let meta = br#"{"schemaVersion":1,"id":"demo","version":"1.0"}"#;
        let places = Places {
            game: dir.clone(),
            resources: dir.join("resources"),
        };
        zip_of(&jar, &[("fabric.mod.json", meta), ("Demo.class", b"test")]);
        let error = install(&jar, "test.jar", &places).unwrap_err();
        assert!(error.contains("Not translated: no entrypoint"), "{error}");
        assert!(!dir.join("sunrise-mods").exists());
        zip_of(
            &jar,
            &[
                ("fabric.mod.json", meta),
                ("assets/demo/lang/en_us.json", b"{}"),
            ],
        );
        let added = install(&jar, "test.jar", &places).unwrap();
        assert_eq!(added.kind, Kind::Mod);
        let cache = fs::read_dir(dir.join("jars"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(cache).unwrap(), fs::read(&jar).unwrap());
        assert!(sunrise_mod_package::Package::read(&added.path.unwrap()).is_ok());
        assert!(install(&jar, "test.jar", &places).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sunrise-import-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn archives_are_told_apart_by_what_they_hold() {
        let dir = scratch("classify");
        let cases: &[(&str, &[(&str, &[u8])], Kind, &str)] = &[
            (
                "pack.zip",
                &[("pack.mcmeta", b"{}"), ("assets/a.png", b"")],
                Kind::ResourcePack,
                "",
            ),
            (
                "nested.zip",
                &[("Faithful/pack.mcmeta", b"{}")],
                Kind::ResourcePack,
                "Faithful/",
            ),
            (
                "datapack.zip",
                &[
                    ("pack.mcmeta", b"{}"),
                    ("data/show/function/build.mcfunction", b""),
                ],
                Kind::DataPack,
                "",
            ),
            (
                "both.zip",
                &[
                    ("Both/pack.mcmeta", b"{}"),
                    ("Both/data/x/function/f.mcfunction", b""),
                    ("Both/assets/x/lang/en_us.json", b"{}"),
                ],
                Kind::ResourcePack,
                "Both/",
            ),
            (
                "world.zip",
                &[
                    ("My World/level.dat", b""),
                    ("My World/region/r.0.0.mca", b""),
                ],
                Kind::World,
                "My World/",
            ),
            (
                "bsl.zip",
                &[("shaders/composite.fsh", b"")],
                Kind::ShaderPack,
                "",
            ),
            (
                "deep.zip",
                &[("BSL/shaders/final.fsh", b"")],
                Kind::ShaderPack,
                "BSL/",
            ),
            (
                "res.zip",
                &[("26.3/sunrise-resources.json", b"{}")],
                Kind::Resources,
                "26.3/",
            ),
            (
                "m.zip",
                &[("sunrise-mod.toml", b""), ("mod.wasm", b"")],
                Kind::Mod,
                "",
            ),
            (
                "driver.adpkg",
                &[
                    (
                        "meta.json",
                        br#"{"name":"Turnip","libraryName":"vulkan.ad07XX.so"}"#,
                    ),
                    ("vulkan.ad07XX.so", b""),
                ],
                Kind::GpuDriver,
                "",
            ),
            (
                "nested-driver.zip",
                &[(
                    "Turnip/meta.json",
                    br#"{"name":"Turnip","libraryName":"vulkan.ad07XX.so"}"#,
                )],
                Kind::GpuDriver,
                "Turnip/",
            ),
            (
                "fake-driver.zip",
                &[("meta.json", b"{}")],
                Kind::Unknown,
                "",
            ),
            ("notes.zip", &[("readme.txt", b"")], Kind::Unknown, ""),
        ];
        for (name, files, kind, prefix) in cases {
            let path = dir.join(name);
            zip_of(&path, files);
            assert_eq!(classify(&path), (*kind, prefix.to_string()), "{name}");
        }
        fs::write(dir.join("addon.mcaddon"), b"").unwrap();
        assert_eq!(classify(&dir.join("addon.mcaddon")).0, Kind::Bedrock);
        fs::write(dir.join("plain.txt"), b"hello").unwrap();
        assert_eq!(classify(&dir.join("plain.txt")).0, Kind::Unknown);
    }

    #[test]
    fn imports_land_where_the_game_reads_them_without_overwriting() {
        let dir = scratch("install");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("private/resources"),
        };
        let pack = dir.join("Faithful 32x.zip");
        zip_of(&pack, &[("pack.mcmeta", b"{}")]);
        let first = install(&pack, "Faithful 32x.zip", &places).unwrap();
        assert_eq!(first.kind, Kind::ResourcePack);
        install(&pack, "Faithful 32x.zip", &places).unwrap();
        assert!(places.game.join("resourcepacks/Faithful 32x.zip").is_file());
        assert!(
            places
                .game
                .join("resourcepacks/Faithful 32x (2).zip")
                .is_file()
        );

        let world = dir.join("w.zip");
        zip_of(
            &world,
            &[
                ("Castle/level.dat", b"L"),
                ("Castle/session.lock", b""),
                ("Castle/region/r.0.0.mca", b"R"),
            ],
        );
        install(&world, "w.zip", &places).unwrap();
        let castle = places.game.join("saves/Castle");
        assert_eq!(fs::read(castle.join("level.dat")).unwrap(), b"L");
        assert_eq!(fs::read(castle.join("region/r.0.0.mca")).unwrap(), b"R");
        assert!(!castle.join("session.lock").exists());

        let evil = dir.join("evil.zip");
        zip_of(&evil, &[("level.dat", b""), ("../escaped.txt", b"x")]);
        install(&evil, "evil.zip", &places).unwrap();
        assert!(!places.game.join("saves/escaped.txt").exists());
        assert!(!places.game.join("escaped.txt").exists());

        assert!(install(&dir.join("addon.mcaddon"), "addon.mcaddon", &places).is_err());
    }

    #[test]
    fn a_picture_comes_out_of_the_inbox_at_any_size() {
        let dir = scratch("picture");
        assert!(picture_in(&dir).is_none());
        fs::write(dir.join("big.png.part"), b"arriving").unwrap();
        assert!(picture_in(&dir).is_none());
        fs::remove_file(dir.join("big.png.part")).unwrap();
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 24, 16);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255; 24 * 16 * 4]).unwrap();
        }
        fs::write(dir.join("0.png"), &png_bytes).unwrap();
        let (w, h, pixels) = picture_in(&dir).unwrap().unwrap();
        assert_eq!((w, h, pixels.len()), (24, 16, 24 * 16 * 4));
        assert!(picture_in(&dir).is_none(), "taken out of the inbox");
        fs::write(dir.join("photo.jpg"), b"not a png").unwrap();
        assert_eq!(
            picture_in(&dir).unwrap().unwrap_err(),
            "photo.jpg is not a PNG"
        );
        assert!(picture_in(&dir).is_none(), "taken out of the inbox");
    }

    #[test]
    fn a_png_skin_goes_to_the_skins_folder() {
        let dir = scratch("skin");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        let image = |width: u32, height: u32| {
            let mut out = Vec::new();
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![255; (width * height * 4) as usize])
                .unwrap();
            writer.finish().unwrap();
            out
        };
        // The picker's copy may have no extension.
        let legacy = dir.join("old skin");
        fs::write(&legacy, image(64, 32)).unwrap();
        assert_eq!(classify(&legacy).0, Kind::Skin);
        let done = install(&legacy, "old skin", &places).unwrap();
        assert_eq!(done.kind, Kind::Skin);
        let to = places.game.join("skins/old skin.png");
        assert_eq!(done.path.as_deref(), Some(to.as_path()));
        assert_eq!(fs::read(&to).unwrap(), fs::read(&legacy).unwrap());
        let photo = dir.join("photo.png");
        fs::write(&photo, image(16, 16)).unwrap();
        let error = install(&photo, "photo.png", &places).unwrap_err();
        assert!(error.contains("not a skin"), "{error}");
        assert!(!places.game.join("skins/photo.png").exists());
    }

    #[test]
    fn resources_of_another_version_leave_the_old_ones() {
        let dir = scratch("resources");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        fs::create_dir_all(&places.resources).unwrap();
        fs::write(places.resources.join("old.txt"), b"old").unwrap();
        let wrong = dir.join("wrong.zip");
        zip_of(
            &wrong,
            &[("sunrise-resources.json", br#"{"data_version": 1}"#)],
        );
        assert!(install(&wrong, "wrong.zip", &places).is_err());
        assert!(places.resources.join("old.txt").is_file());
        let right = dir.join("right.zip");
        let manifest = format!(r#"{{"data_version": {}}}"#, sunrise_world::DATA_VERSION);
        zip_of(
            &right,
            &[
                ("26.3/sunrise-resources.json", manifest.as_bytes()),
                ("26.3/facts.json", b"[]"),
            ],
        );
        let done = install(&right, "right.zip", &places).unwrap();
        assert_eq!(done.kind, Kind::Resources);
        assert!(places.resources.join("facts.json").is_file());
        assert!(!places.resources.join("old.txt").exists());
    }

    /// #1065: Starling 0.8.0's prepared resources, with their pack.mcmeta, are the game's files, not a
    /// resource pack; their manifest takes Sunrise's name for the next start to prepare them again.
    #[test]
    fn starling_0_8_resources_import_as_the_games_files() {
        let dir = scratch("resources-0-8");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        let zip = dir.join("game-files.zip");
        let manifest = format!(r#"{{"data_version": {}}}"#, sunrise_world::DATA_VERSION);
        zip_of(
            &zip,
            &[
                ("26.3/horizon-resources.json", manifest.as_bytes()),
                ("26.3/pack.mcmeta", br#"{"pack": {}}"#),
                ("26.3/assets/minecraft/sounds.json", b"{}"),
            ],
        );
        assert_eq!(classify(&zip).0, Kind::Resources);
        let done = install(&zip, "game-files.zip", &places).unwrap();
        assert_eq!(done.kind, Kind::Resources);
        assert!(done.message.contains("older Starling"));
        assert!(places.resources.join("sunrise-resources.json").is_file());
        assert!(!places.resources.join(HORIZON_RESOURCES).exists());
        assert!(places.game.join("resourcepacks").read_dir().is_err());
        // The launcher's import takes the same zip as the game's files too.
        let resources = dir.join("launcher-resources");
        let message = install_resources_zip(&zip, &resources).unwrap().unwrap();
        assert!(message.contains("older Starling"));
        assert!(resources.join("assets/minecraft/sounds.json").is_file());
    }

    #[test]
    fn the_inbox_waits_for_complete_files_and_empties_itself() {
        let dir = scratch("inbox");
        let inbox_dir = dir.join("inbox");
        fs::create_dir_all(&inbox_dir).unwrap();
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        let mut inbox = Inbox::new(inbox_dir.clone(), places.clone());
        assert_eq!(inbox.poll(), None);
        fs::write(inbox_dir.join("pack.zip.part"), b"half").unwrap();
        assert!(matches!(
            inbox.poll(),
            Some(Event::Receiving { bytes: 4, .. })
        ));
        fs::remove_file(inbox_dir.join("pack.zip.part")).unwrap();
        zip_of(&inbox_dir.join("pack.zip"), &[("pack.mcmeta", b"{}")]);
        assert!(matches!(inbox.poll(), Some(Event::Installing { .. })));
        let done = loop {
            match inbox.poll() {
                Some(Event::Installing { .. }) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                other => break other,
            }
        };
        assert!(matches!(
            done,
            Some(Event::Done(Installed {
                kind: Kind::ResourcePack,
                ..
            }))
        ));
        assert!(!inbox_dir.join("pack.zip").exists());
        assert!(places.game.join("resourcepacks/pack.zip").is_file());
    }
}
