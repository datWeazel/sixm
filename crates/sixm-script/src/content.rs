//! Which files of a resource's client bundle are game content (map files and model files). The
//! server writes [`INDEX`] from the resource's manifest; a player's game reads only what it
//! names, within the limits here, and nothing else as content, whatever a file is called.

use std::collections::BTreeMap;

/// The bundle entry that lists the content files. No manifest path may use this name.
pub const INDEX: &str = ".sixm-content-v1";
/// Map files: at most this many and this many bytes per resource.
pub const MAX_MAPS: usize = 16;
pub const MAX_MAP_BYTES: usize = 4 * 1024 * 1024;
/// Map entries (objects and hides) per resource.
pub const MAX_MAP_ENTRIES: usize = 32_768;
/// Model files: at most this many and this many bytes per resource.
pub const MAX_MODELS: usize = 4096;
pub const MAX_MODEL_PARTS: usize = 4096;
/// The most resources with models that run at once: the server starts no more, and a game takes
/// no more (the same ones in every game: it goes by what started and stopped, not by timing).
pub const MAX_MODEL_RESOURCES: usize = 64;
pub const MAX_MODEL_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declared {
    pub maps: Vec<String>,
    pub models: Vec<String>,
}

impl Declared {
    /// The index text for a bundle, `None` when there's no content.
    pub fn index(&self) -> Option<String> {
        (!self.maps.is_empty() || !self.models.is_empty()).then(|| serde_json::to_string(self).unwrap_or_default())
    }
}

/// The declared content files of a bundle as (path, text), maps then models. A bundle without a
/// readable index, or whose index breaks any rule (wrong folder or ending, duplicates, a missing
/// file, too many files or bytes), has no content at all: the reason comes back instead.
#[allow(clippy::type_complexity)]
pub fn declared(files: &BTreeMap<String, String>) -> Result<(Vec<(&String, &String)>, Vec<(&String, &String)>), String> {
    let Some(index) = files.get(INDEX) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let d: Declared = serde_json::from_str(index).map_err(|_| "its content list can't be read")?;
    let take = |list: &[String], dir: &str, end: &str, max: usize, bytes: usize| {
        if list.len() > max {
            return Err(format!("more than {max} {dir} files"));
        }
        let mut out = Vec::new();
        let mut total = 0usize;
        let mut seen = std::collections::HashSet::with_capacity(list.len());
        for p in list {
            if !p.starts_with(dir) || !p.ends_with(end) || !seen.insert(p.to_ascii_lowercase()) {
                return Err(format!("{p}: not a {dir}<name>{end} or listed twice"));
            }
            let (path, text) = files.get_key_value(p).ok_or_else(|| format!("{p}: listed but not sent"))?;
            total += text.len();
            if total > bytes {
                return Err(format!("{dir} files over {} KiB", bytes / 1024));
            }
            out.push((path, text));
        }
        Ok(out)
    };
    Ok((
        take(&d.maps, "maps/", ".map.json", MAX_MAPS, MAX_MAP_BYTES)?,
        take(&d.models, "models/", ".model.json", MAX_MODELS, MAX_MODEL_BYTES)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(index: Option<&Declared>, extra: &[(&str, usize)]) -> BTreeMap<String, String> {
        let mut f = BTreeMap::new();
        if let Some(i) = index.and_then(Declared::index) {
            f.insert(INDEX.into(), i);
        }
        for (p, n) in extra {
            f.insert((*p).into(), " ".repeat(*n));
        }
        f
    }
    fn d(maps: &[&str], models: &[&str]) -> Declared {
        Declared { maps: maps.iter().map(|s| (*s).into()).collect(), models: models.iter().map(|s| (*s).into()).collect() }
    }

    #[test]
    fn only_listed_files_are_content() {
        let decl = d(&["maps/a.map.json"], &["models/k.model.json"]);
        let f = bundle(Some(&decl), &[("maps/a.map.json", 3), ("models/k.model.json", 3), ("maps/sneaky.map.json", 3), ("models/x.model.json", 3)]);
        let (maps, models) = declared(&f).unwrap();
        assert_eq!(maps.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["maps/a.map.json"]);
        assert_eq!(models.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["models/k.model.json"]);
        // No index: nothing is content, whatever the names.
        let plain = bundle(None, &[("maps/a.map.json", 3), ("models/k.model.json", 3)]);
        let (maps, models) = declared(&plain).unwrap();
        assert!(maps.is_empty() && models.is_empty());
    }

    #[test]
    fn a_city_pack_can_declare_all_4096_files() {
        let models: Vec<_> = (0..4096).map(|i| format!("models/{i}.model.json")).collect();
        let decl = Declared { maps: vec![], models: models.clone() };
        let files: Vec<_> = models.iter().map(|p| (p.as_str(), 1)).collect();
        assert_eq!(declared(&bundle(Some(&decl), &files)).unwrap().1.len(), 4096);
    }

    #[test]
    fn a_broken_list_gives_no_content() {
        let bad = [
            (d(&["maps/a.map.json"], &[]), vec![]),                                        // listed, not sent
            (d(&["scripts/a.map.json"], &[]), vec![("scripts/a.map.json", 1)]),           // wrong folder
            (d(&[], &["models/a.json"]), vec![("models/a.json", 1)]),                     // wrong ending
            (d(&[], &["models/a.model.json", "models/A.model.json"]), vec![("models/a.model.json", 1), ("models/A.model.json", 1)]),
            (d(&[], &["models/a.model.json"]), vec![("models/a.model.json", MAX_MODEL_BYTES + 1)]),
            (d(&["maps/a.map.json", "maps/b.map.json"], &[]), vec![("maps/a.map.json", MAX_MAP_BYTES), ("maps/b.map.json", 1)]),
        ];
        for (decl, files) in bad {
            assert!(declared(&bundle(Some(&decl), &files)).is_err(), "{decl:?}");
        }
        let many: Vec<String> = (0..=MAX_MODELS).map(|i| format!("models/{i}.model.json")).collect();
        let decl = Declared { maps: vec![], models: many.clone() };
        let files: Vec<(&str, usize)> = many.iter().map(|p| (p.as_str(), 1)).collect();
        assert!(declared(&bundle(Some(&decl), &files)).is_err());
        let mut f = BTreeMap::new();
        f.insert(INDEX.to_string(), "{\"maps\":[],\"models\":[],\"more\":1}".to_string());
        assert!(declared(&f).is_err());
    }
}
