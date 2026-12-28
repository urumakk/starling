//! One level of explicitly required, code-only Fabric helper libraries.
//! Keep everything in memory. Only the root owns resources and an initializer.
use super::{fabric_identity, fabric_item_bridge as bridge, fabric_item_entrypoint};
use serde_json::Value;
use std::io::{Cursor, Read, Seek};
use zip::ZipArchive;

type Result<T> = std::result::Result<T, &'static str>;
type Classes = Vec<(String, Vec<u8>)>;

#[derive(Default)]
struct Budget {
    bytes: usize,
    count: usize,
    archives: usize,
}

fn read<R: Read + Seek>(zip: &mut ZipArchive<R>, path: &str, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    zip.by_name(path)
        .map_err(|_| "missing JAR entry")?
        .take((limit + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| "cannot read JAR entry")?;
    if data.len() > limit {
        return Err("archive or class code limit");
    }
    Ok(data)
}

impl Budget {
    fn classes<R: Read + Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        names: &[String],
    ) -> Result<Classes> {
        let mut classes = Vec::new();
        for path in names {
            let Some(name) = path.strip_suffix(".class") else {
                continue;
            };
            if self.count >= bridge::ARCHIVE_CLASS_LIMIT {
                return Err("archive class limit");
            }
            if !bridge::class_name_ok(name) {
                return Err("invalid class path");
            }
            let limit = bridge::CLASS_LIMIT.min(bridge::ARCHIVE_CODE_LIMIT - self.bytes);
            let data = read(zip, path, limit)?;
            self.bytes += data.len();
            self.count += 1;
            classes.push((name.to_owned(), data));
        }
        Ok(classes)
    }

    fn library(&mut self, bytes: Vec<u8>, root: &mut Value) -> Result<Classes> {
        let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| "invalid nested ZIP")?;
        if zip.len() > 256 {
            return Err("nested entry limit");
        }
        let mut names = Vec::new();
        for i in 0..zip.len() {
            let file = zip.by_index(i).map_err(|_| "invalid nested entry")?;
            let name = file.name().map_err(|_| "invalid nested name")?.into_owned();
            if file.enclosed_name().is_none()
                || name.contains(['\\', ':'])
                || name.split('/').any(|part| matches!(part, "." | ".."))
                || file.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
                || names.contains(&name)
                || name.starts_with("META-INF/services/")
                || !(file.is_dir()
                    || name.ends_with(".class")
                    || matches!(name.as_str(), "fabric.mod.json" | "META-INF/MANIFEST.MF")
                    || matches!(name.as_str(), "META-INF/LICENSE" | "META-INF/LICENSE.txt"))
            {
                return Err("unsupported nested entry");
            }
            names.push(name);
        }
        let raw = read(&mut zip, "fabric.mod.json", 65536)?;
        let meta: Value = serde_json::from_slice(&raw).map_err(|_| "invalid nested manifest")?;
        let (id, version) = fabric_identity(&meta).map_err(|_| "invalid nested identity")?;
        if matches!(id, "java" | "minecraft" | "fabricloader" | "c" | "sunrise") || root["id"] == id
        {
            return Err("reserved nested identity");
        }
        if meta.get("environment").is_some_and(|v| v != "*")
            || meta
                .as_object()
                .ok_or("invalid nested manifest")?
                .keys()
                .any(|k| {
                    !matches!(
                        k.as_str(),
                        "schemaVersion"
                            | "id"
                            | "version"
                            | "name"
                            | "description"
                            | "authors"
                            | "contributors"
                            | "contact"
                            | "license"
                            | "environment"
                    )
                })
        {
            return Err("unsupported nested metadata");
        }
        // Removing a matched requirement also rejects a second provider of the same ID.
        let required = root
            .get_mut("depends")
            .and_then(Value::as_object_mut)
            .and_then(|deps| deps.remove(id))
            .ok_or("undeclared nested dependency")?;
        if required != "*" && required != version {
            return Err("unsupported nested version");
        }
        self.classes(&mut zip, &names)
    }
}

fn inputs(classes: &Classes) -> Vec<(&str, &[u8])> {
    classes
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect()
}

pub(super) fn translate<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    meta: &Value,
    names: &[String],
    id: &str,
) -> Result<Vec<bridge::Item>> {
    let mut budget = Budget::default();
    let mut libraries = Vec::new();
    let class = if let Some(jars) = meta
        .get("jars")
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty())
    {
        if jars.len() >= bridge::ARCHIVE_CLASS_LIMIT
            || ["provides", "breaks", "conflicts"]
                .iter()
                .any(|k| meta.get(*k).is_some())
        {
            return Err("unsupported nested plan");
        }
        if names.len() > 16384 {
            return Err("nested root entry limit");
        }
        let mut root = meta.clone();
        root.as_object_mut()
            .ok_or("invalid root manifest")?
            .remove("jars");
        let mut paths = Vec::new();
        for entry in jars {
            let path = entry
                .get("file")
                .and_then(Value::as_str)
                .ok_or("invalid nested path")?;
            let file = path
                .strip_prefix("META-INF/jars/")
                .and_then(|s| s.strip_suffix(".jar"))
                .ok_or("invalid nested path")?;
            if entry.as_object().ok_or("invalid nested path")?.len() != 1
                || file.is_empty()
                || file.len() > 200
                || !file
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-+.".contains(&b))
                || paths.contains(&path)
            {
                return Err("invalid nested path");
            }
            paths.push(path);
            let data = read(zip, path, bridge::ARCHIVE_CODE_LIMIT - budget.archives)?;
            budget.archives += data.len();
            libraries.push(budget.library(data, &mut root)?);
        }
        let remaining: Vec<_> = names
            .iter()
            .filter(|n| !paths.contains(&n.as_str()))
            .cloned()
            .collect();
        fabric_item_entrypoint(&root, &remaining, id)?
    } else {
        fabric_item_entrypoint(meta, names, id)?
    };
    if !names.contains(&format!("{class}.class")) {
        return Err("missing entrypoint class");
    }
    let classes = budget.classes(zip, names)?;
    let main = inputs(&classes);
    if libraries.is_empty() {
        return bridge::translate_classes(&main, &class, id);
    }
    let deps: Vec<_> = (1..=libraries.len()).collect();
    let helpers: Vec<_> = libraries.iter().map(inputs).collect();
    let mut units = vec![bridge::ClassUnit {
        classes: &main,
        dependencies: &deps,
    }];
    units.extend(helpers.iter().map(|classes| bridge::ClassUnit {
        classes,
        dependencies: &[],
    }));
    bridge::translate_units(&units, &class, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn fixture(meta: Value, extra: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("fabric.mod.json", options).unwrap();
        zip.write_all(meta.to_string().as_bytes()).unwrap();
        zip.start_file(extra, options).unwrap();
        zip.write_all(b"fixture").unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn nested_dependencies_require_one_matching_provider() {
        let child = json!({"id":"factory","version":"1.0.0","schemaVersion":1});
        let bytes = fixture(child.clone(), "example/Helper.class");
        for predicate in [json!("*"), json!("1.0.0")] {
            let mut root = json!({"id":"root", "depends":{"factory":predicate}});
            let mut budget = Budget::default();
            assert_eq!(budget.library(bytes.clone(), &mut root).unwrap().len(), 1);
            assert_eq!(
                budget.library(bytes.clone(), &mut root),
                Err("undeclared nested dependency")
            );
        }
        for bad in [json!("2"), json!(">=1"), json!(null), json!(["*"])] {
            let mut root = json!({"depends":{"factory":bad}});
            assert_eq!(
                Budget::default().library(bytes.clone(), &mut root),
                Err("unsupported nested version")
            );
        }
    }

    #[test]
    fn nested_libraries_cannot_add_integrations_or_bypass_limits() {
        let mut root = json!({"depends":{"factory":"*"}});
        let child = json!({"id":"factory","version":"1","schemaVersion":1});
        for key in [
            "entrypoints",
            "mixins",
            "accessWidener",
            "jars",
            "depends",
            "provides",
            "languageAdapters",
        ] {
            let mut active = child.clone();
            active[key] = json!(["example"]);
            assert_eq!(
                Budget::default().library(fixture(active, "Helper.class"), &mut root),
                Err("unsupported nested metadata")
            );
        }
        for path in [
            "other.jar",
            "../Hidden.class",
            "assets/foo",
            "META-INF/services/Example",
        ] {
            assert_eq!(
                Budget::default().library(fixture(child.clone(), path), &mut root),
                Err("unsupported nested entry")
            );
        }
        let mut budget = Budget {
            count: bridge::ARCHIVE_CLASS_LIMIT,
            ..Budget::default()
        };
        assert_eq!(
            budget.library(fixture(child, "Helper.class"), &mut root),
            Err("archive class limit")
        );
    }
}
