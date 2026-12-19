//! Public, inert model data: shapes a player's game puts in place of stock ones (own models).
//! Checked here, checked again in every game before anything is used.
use super::Manifest;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const MAX_FILES: usize = sixm_script::content::MAX_MODELS;
const MAX_BYTES: usize = sixm_script::content::MAX_MODEL_BYTES;
const MAX_PARTS: usize = 64;
const MAX_CORNERS: usize = 65_535;
/// What one grown part can hold in the game (16-bit cluster starts).
const MAX_FACES: usize = 65_535;
const MAX_STOCK: u32 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    version: u8,
    /// Set by the server for a named model only: its own key and its template's.
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    like: Option<String>,
    parts: Vec<Part>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    part: u16,
    lod: u8,
    low: [f32; 3],
    high: [f32; 3],
    points: (u32, String),
    triangles: (u32, String),
    corners: Vec<[f32; 6]>,
    faces: Vec<[u32; 3]>,
}

fn fingerprint((len, sha): &(u32, String)) -> Result<(), &'static str> {
    if !(1..=MAX_STOCK).contains(len) || sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("points and triangles must be [length, 64 hex digit SHA-256]");
    }
    Ok(())
}

/// How far from the part's own origin a corner may be, in metres (the player's game's rule too).
const MOST_REACH: f32 = 1000.;

fn check(p: &Part) -> Result<(), &'static str> {
    if p.lod > 3 {
        return Err("lod must be 0..3");
    }
    fingerprint(&p.points)?;
    fingerprint(&p.triangles)?;
    if p.low.iter().chain(&p.high).any(|v| !v.is_finite()) || p.low.iter().zip(&p.high).any(|(l, h)| l > h) {
        return Err("low/high must be a finite box");
    }
    if !(3..=MAX_CORNERS).contains(&p.corners.len()) || !(1..=MAX_FACES).contains(&p.faces.len()) {
        return Err("expected 3..65535 corners and 1..65535 faces (what one part can hold in the game)");
    }
    for c in &p.corners {
        // Outside the stock part's box a part goes in grown, with a box of its own (the player's
        // game fits it in place only when it is inside).
        if c.iter().any(|v| !v.is_finite()) || (0..3).any(|a| c[a].abs() > MOST_REACH) {
            return Err("every corner must be within 1000 m of the part's origin");
        }
        let n = c[3] * c[3] + c[4] * c[4] + c[5] * c[5];
        if !(0.98..=1.02).contains(&n) {
            return Err("every corner needs a unit normal");
        }
    }
    if p.faces.iter().flatten().any(|&i| i as usize >= p.corners.len()) {
        return Err("a face names a missing corner");
    }
    Ok(())
}

fn validate(text: &str) -> Result<usize, String> {
    let model: Model = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let shape: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if !shape["parts"].as_array().is_some_and(|rows| rows.iter().all(|r| r.is_object())) {
        return Err("model and parts must be JSON objects".into());
    }
    if model.version != 1 {
        return Err("expected model version 1".into());
    }
    if model.key.is_some() != model.like.is_some() {
        return Err("a key without its template".into());
    }
    if !(1..=MAX_PARTS).contains(&model.parts.len()) {
        return Err(format!("expected 1..={MAX_PARTS} parts"));
    }
    let mut seen = HashSet::new();
    for (i, p) in model.parts.iter().enumerate() {
        check(p).map_err(|e| format!("parts[{i}]: {e}"))?;
        if !seen.insert((p.part, p.lod)) {
            return Err(format!("parts[{i}]: part and lod listed twice"));
        }
    }
    Ok(model.parts.len())
}

/// A model of a name of its own ([`super::names`]): its shape per detail level, no stock part.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    version: u8,
    name: String,
    parts: Vec<NamedPart>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedPart {
    #[serde(default)]
    lod: u8,
    corners: Vec<[f32; 6]>,
    faces: Vec<[u32; 3]>,
}

impl Named {
    fn read(text: &str) -> Result<Option<Named>, String> {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if v.get("name").is_none() {
            return Ok(None);
        }
        let n: Named = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if n.version != 1 {
            return Err("expected model version 1".into());
        }
        if !super::names::valid(&n.name) {
            return Err("name must be 1-48 of a-z, 0-9 and _".into());
        }
        if !(1..=4).contains(&n.parts.len()) || n.parts.iter().any(|p| p.lod > 3) {
            return Err("a named model has 1..4 parts, lod 0..3".into());
        }
        let mut lods: Vec<u8> = n.parts.iter().map(|p| p.lod).collect();
        lods.sort_unstable();
        lods.dedup();
        if lods.len() != n.parts.len() {
            return Err("a lod listed twice".into());
        }
        Ok(Some(n))
    }
    /// The box of its finest part.
    #[cfg(test)]
    fn shape(&self) -> ([f32; 3], [f32; 3]) {
        let p = self.parts.iter().min_by_key(|p| p.lod).expect("1..4 parts");
        let mut b = ([f32::MAX; 3], [f32::MIN; 3]);
        for c in &p.corners {
            for k in 0..3 {
                b.0[k] = b.0[k].min(c[k]);
                b.1[k] = b.1[k].max(c[k]);
            }
        }
        b
    }
    /// The ordinary model file for `donor`: its finest part of each detail level gets the shape
    /// of that level (or the nearest finer one), every other part of the donor nothing.
    fn for_donor(&self, donor: &super::names::Donor) -> String {
        let nothing = (vec![[0f32, 0., 0., 0., 0., 1.]; 3], vec![[0u32, 1, 2]]);
        let parts: Vec<serde_json::Value> = donor
            .parts
            .iter()
            .map(|d| {
                let first = donor.parts.iter().filter(|o| o.lod == d.lod).map(|o| o.part).min() == Some(d.part);
                let shape = first.then(|| {
                    self.parts
                        .iter()
                        .filter(|p| p.lod <= d.lod)
                        .max_by_key(|p| p.lod)
                        .or_else(|| self.parts.iter().min_by_key(|p| p.lod))
                        .map(|p| (p.corners.clone(), p.faces.clone()))
                });
                let (corners, faces) = shape.flatten().unwrap_or_else(|| nothing.clone());
                serde_json::json!({
                    "part": d.part, "lod": d.lod, "low": d.low, "high": d.high,
                    "points": [d.points.0, d.points.1], "triangles": [d.triangles.0, d.triangles.1],
                    "corners": corners, "faces": faces,
                })
            })
            .collect();
        serde_json::json!({"version": 1, "parts": parts}).to_string()
    }
}

/// The resource's model files, as every player's game gets them, and its model names with the
/// keys they stand for.
pub(super) fn load(resource: &str, dir: &Path, m: &Manifest) -> Result<(BTreeMap<String, String>, BTreeMap<String, u64>), String> {
    if m.models.len() > MAX_FILES {
        return Err(format!("at most {MAX_FILES} model files per resource"));
    }
    if !m.models.is_empty() && m.client_scripts.is_empty() && m.ui_page.is_none() && !m.files.is_empty() {
        return Err("a models-only client bundle cannot also declare files".into());
    }
    let mut names = HashSet::new();
    for p in &m.models {
        if !p.starts_with("models/") || !p.ends_with(".model.json") || !sixm_script::nui::valid_path(p) {
            return Err(format!("expected models/<name>.model.json, got {p:?}"));
        }
        if !names.insert(p.to_ascii_lowercase()) || m.files.iter()
            .chain(&m.server_scripts).chain(&m.client_scripts).chain(&m.ui_page).chain(&m.maps)
            .any(|s| s.replace('\\', "/").eq_ignore_ascii_case(p)) {
            return Err(format!("{p}: duplicate model or already declared elsewhere"));
        }
    }
    let mut files = BTreeMap::new();
    let mut named = Vec::new();
    let mut remaining = MAX_BYTES;
    for p in &m.models {
        let bytes = super::bounded_file(dir, p, remaining, "models exceed 16 MiB per resource")
            .map_err(|e| format!("{p}: {e}"))?;
        remaining -= bytes.len();
        let text = String::from_utf8(bytes).map_err(|e| format!("{p}: {e}"))?;
        match Named::read(&text).map_err(|e| format!("{p}: {e}"))? {
            Some(n) => {
                if named.iter().any(|(_, o): &(String, Named)| o.name == n.name) {
                    return Err(format!("{p}: model name {:?} used twice", n.name));
                }
                named.push((p.clone(), n));
            }
            None => {
                let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{p}: {e}"))?;
                if v.get("key").is_some() || v.get("like").is_some() {
                    return Err(format!("{p}: a model's own key is the server's to give: give the model a name"));
                }
                validate(&text).map_err(|e| format!("{p}: {e}"))?;
                files.insert(p.clone(), text);
            }
        }
    }
    let mut names = BTreeMap::new();
    if !named.is_empty() {
        let like = template()?;
        for (p, n) in &named {
            let key = own_key(resource, &n.name, &n.for_donor(like));
            let text = keyed(&n.for_donor(like), key, like.key());
            validate(&text).map_err(|e| format!("{p}: {e}"))?;
            if text.len() > MAX_BYTES {
                return Err(format!("{p}: models exceed 16 MiB per resource"));
            }
            files.insert(p.clone(), text);
            names.insert(n.name.clone(), key);
        }
    }
    Ok((files, names))
}

/// What every named model is shaped like in a game until its own shape goes in: a one-part prop
/// whose drawable is found and grown live. Its key's model info and file are copied; the prop
/// itself is never touched.
const TEMPLATE: u64 = 0x441b_6c55_5b26_8ee6;

fn template() -> Result<&'static super::names::Donor, String> {
    super::names::table().iter().find(|d| d.key() == TEMPLATE).ok_or_else(|| "the model template is missing from the donor table".to_owned())
}

/// The top 16 bits of every own key: none of the game's keys seen has them, and a game that has
/// one anyway refuses the model rather than take it over.
const OWN: u64 = 0x5A5A << 48;

/// A named model's own key: from the resource, the name and the model itself, so the same model
/// has the same key in every game and on every start, and a changed one a new key (a game keeps a
/// key's shape until it exits).
fn own_key(resource: &str, name: &str, text: &str) -> u64 {
    let hex = larp_net::update::sha256_hex(format!("{resource}\0{name}\0{text}").as_bytes());
    OWN | u64::from_str_radix(&hex[..12], 16).unwrap_or(1).max(1)
}

/// The model file with its own key and its template.
fn keyed(text: &str, key: u64, like: u64) -> String {
    let mut v: serde_json::Value = serde_json::from_str(text).expect("for_donor writes JSON");
    v["key"] = format!("{key:#018x}").into();
    v["like"] = format!("{like:#018x}").into();
    v.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "4505b9a7a2643c1d017b13a71b1fdec6a2c374cb7f70a3795dc7a8e48cd8c9f2";

    fn data() -> String {
        format!(r#"{{"version":1,"parts":[{{"part":0,"lod":0,"low":[-1,-1,0],"high":[1,1,2],
            "points":[2400,"{SHA}"],"triangles":[672,"{SHA}"],
            "corners":[[0,0,0,0,0,1],[1,0,0,0,0,1],[0,1,2,0,0,1]],"faces":[[0,1,2]]}}]}}"#)
    }

    #[test]
    fn strict_schema() {
        assert_eq!(validate(&data()), Ok(1));
        for (from, to) in [
            ("\"version\":1", "\"version\":2"),
            ("\"lod\":0", "\"lod\":4"),
            ("[2400,", "[0,"),
            (SHA, "abc"),
            ("[0,1,2,0,0,1]", "[0,1,3000,0,0,1]"),
            ("[0,1,2,0,0,1]", "[0,1,2,0,0,2]"),
            ("[[0,1,2]]", "[[0,1,3]]"),
            ("\"high\":[1,1,2]", "\"high\":[1,1,-1]"),
            ("\"faces\"", "\"script\":1,\"faces\""),
        ] {
            assert!(validate(&data().replacen(from, to, 1)).is_err(), "{to}");
        }
        let mut twice: serde_json::Value = serde_json::from_str(&data()).unwrap();
        let part = twice["parts"][0].clone();
        twice["parts"].as_array_mut().unwrap().push(part);
        assert!(validate(&twice.to_string()).unwrap_err().contains("twice"));
    }

    #[test]
    fn declarations_checked_before_io() {
        let path = "models/kiosk.model.json";
        let mut m = Manifest { models: vec![path.into(), "models/Kiosk.model.json".into()], ..Default::default() };
        let dir = Path::new("missing");
        assert!(load("t", dir, &m).unwrap_err().contains("duplicate"));
        m.models.pop();
        m.files.push(path.into());
        assert!(load("t", dir, &m).unwrap_err().contains("models-only"));
        m.client_scripts.push("client.luau".into());
        assert!(load("t", dir, &m).unwrap_err().contains("duplicate"));
        m.files.clear();
        for p in ["../a.model.json", "models/a.json", "maps/a.model.json"] {
            m.models = vec![p.into()];
            assert!(load("t", dir, &m).unwrap_err().contains("expected models/"));
        }
        m.models = vec![path.into(); MAX_FILES + 1];
        assert!(load("t", dir, &m).unwrap_err().contains("at most"));
    }

    #[test]
    fn only_declared_files_are_content_in_the_bundle() {
        let dir = std::env::temp_dir().join(format!("sixm-models-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(dir.join("models")).unwrap();
        std::fs::write(dir.join("models/kiosk.model.json"), data()).unwrap();
        std::fs::write(dir.join("models/extra.model.json"), data()).unwrap();
        std::fs::write(dir.join("client.luau"), "").unwrap();
        let mut m = Manifest {
            models: vec!["models/kiosk.model.json".into()],
            client_scripts: vec!["client.luau".into()],
            files: vec!["models/extra.model.json".into()],
            ..Default::default()
        };
        let bundle = super::super::client_bundle("demo", &dir, &m, None, &Default::default()).unwrap();
        assert!(bundle.files.contains_key("models/extra.model.json"));
        let (maps, models) = sixm_script::content::declared(&bundle.files).unwrap();
        assert!(maps.is_empty());
        assert_eq!(models.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["models/kiosk.model.json"]);
        m.files = vec![sixm_script::content::INDEX.into()];
        assert!(super::super::client_bundle("demo", &dir, &m, None, &Default::default()).unwrap_err().contains("reserved"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_games_get_the_bundle_without_models_past_their_limit() {
        let dir = std::env::temp_dir().join(format!("sixm-legacy-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(dir.join("models")).unwrap();
        std::fs::write(dir.join("client.luau"), "print(1)").unwrap();
        // A small model: everyone gets the same files.
        std::fs::write(dir.join("models/small.model.json"), data()).unwrap();
        let m = Manifest { models: vec!["models/small.model.json".into()], client_scripts: vec!["client.luau".into()], ..Default::default() };
        let bundle = super::super::client_bundle("demo", &dir, &m, None, &Default::default()).unwrap();
        assert!(super::super::legacy_bundle(&bundle, &m, false).is_none());
        // Past 2 MiB of models: older games get the script and no models.
        let big = format!("{}{}", data(), " ".repeat(2_200_000));
        assert!(big.len() > 2 * 1024 * 1024);
        std::fs::write(dir.join("models/small.model.json"), &big).unwrap();
        let bundle = super::super::client_bundle("demo", &dir, &m, None, &Default::default()).unwrap();
        let legacy = super::super::legacy_bundle(&bundle, &m, false).expect("a legacy bundle");
        assert!(legacy.files.contains_key("client.luau") && !legacy.files.contains_key("models/small.model.json"));
        assert!(legacy.is_whole() && legacy.hash != bundle.hash && legacy.size() <= larp_net::proto::LEGACY_BUNDLE);
        assert!(sixm_script::content::declared(&legacy.files).map_or(true, |(maps, models)| maps.is_empty() && models.is_empty()));
        // With a map: kept for older games, unless it places named models, whose model files
        // they don't get (it would show the donors' stock props).
        std::fs::create_dir_all(dir.join("maps")).unwrap();
        std::fs::write(dir.join("maps/a.map.json"), r#"{"version":1,"objects":[{"model":"0x29d36e3922988b3d","pos":[0,0,0],"rotation":[0,0,0],"distance":150,"solid":true,"frozen":false}]}"#).unwrap();
        let m = Manifest { maps: vec!["maps/a.map.json".into()], ..m };
        let bundle = super::super::client_bundle("demo", &dir, &m, None, &Default::default()).unwrap();
        let plain = super::super::legacy_bundle(&bundle, &m, false).expect("a legacy bundle");
        assert!(plain.files.contains_key("maps/a.map.json") && !plain.files.contains_key("models/small.model.json"));
        let named = super::super::legacy_bundle(&bundle, &m, true).expect("a legacy bundle");
        assert!(!named.files.contains_key("maps/a.map.json") && named.files.contains_key("client.luau"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn small_keyed_bundle_strips_only_keyed_content_for_an_unkeyed_client() {
        let (owned, stock, map, empty) = ("models/owned.model.json", "models/stock.model.json", "maps/a.map.json", "maps/b.map.json");
        let key = "0x5a5a000000000001";
        let files = BTreeMap::from([
            (owned.into(), format!(r#"{{"key":"{key}","like":"0x0000000000000002"}}"#)),
            (stock.into(), "{}".into()),
            ("client.luau".into(), "".into()),
            (map.into(), format!(r#"{{"version":1,"objects":[{{"model":"{key}"}},{{"model":"0x0000000000000002"}}]}}"#)),
            (empty.into(), format!(r#"{{"version":1,"hide":[{{"model":"{key}"}}]}}"#)),
        ]);
        let m = Manifest { models: vec![owned.into(), stock.into()], maps: vec![map.into(), empty.into()], ..Default::default() };
        let full = larp_net::proto::Bundle::new("demo", vec!["client.luau".into()], files);
        assert!(super::super::legacy_bundle(&full, &m, true).is_none());
        let fallback = super::super::keyless_bundle(&full, &m).unwrap();
        let (maps, models) = sixm_script::content::declared(&fallback.files).unwrap();
        assert_eq!(maps.len(), 1);
        assert_eq!(models.len(), 1);
        assert!(!fallback.files.contains_key(owned) && !fallback.files.contains_key(empty));
        assert!(fallback.files.contains_key(stock) && fallback.files.contains_key("client.luau"));
        let map: serde_json::Value = serde_json::from_str(&fallback.files[map]).unwrap();
        assert_eq!(map["objects"].as_array().unwrap().len(), 1);
        assert_eq!(map["objects"][0]["model"], "0x0000000000000002");
    }

    #[test]
    fn a_named_model_is_its_donors_model() {
        let text = r#"{"version":1,"name":"my_bench","parts":[
            {"corners":[[0,0,0,0,0,1],[1.5,0,0,0,0,1],[0,1.5,3,0,0,1]],"faces":[[0,1,2]]}]}"#;
        let n = Named::read(text).unwrap().expect("named");
        let ([lx, _, _], [hx, _, hz]) = n.shape();
        assert_eq!((lx, hx, hz), (0., 1.5, 3.));
        let table = super::super::names::test_table();
        let out = n.for_donor(&table[1]);
        // An ordinary model file: both detail levels of the donor, its fingerprints, our shape.
        assert_eq!(validate(&out), Ok(2));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["parts"][1]["lod"], 1);
        assert_eq!(v["parts"][1]["corners"][1][0], 1.5);
        assert_eq!(v["parts"][0]["points"][0], 2400);
        // Ordinary files are not named; bad names and twice-listed lods are refused.
        assert!(Named::read(&data()).unwrap().is_none());
        // On the server, a named model is the template's file under a key of its own: the same
        // key for the same model, another for another resource or a changed model.
        let like = template().unwrap();
        let k = own_key("r1", "my_bench", &out);
        assert_eq!((k >> 48, k), (0x5A5A, own_key("r1", "my_bench", &out)));
        assert_ne!(k, own_key("r2", "my_bench", &out));
        assert_ne!(k, own_key("r1", "my_bench", &out.replace("1.5", "1.25")));
        let keyed = keyed(&n.for_donor(like), k, like.key());
        assert_eq!(validate(&keyed), Ok(1));
        let v: serde_json::Value = serde_json::from_str(&keyed).unwrap();
        assert_eq!((v["key"].as_str(), v["like"].as_str()), (Some(format!("{k:#018x}").as_str()), Some("0x441b6c555b268ee6")));
        let mut half = v.clone();
        half.as_object_mut().unwrap().remove("like");
        assert!(validate(&half.to_string()).is_err(), "a key without its template");
        assert!(Named::read(&text.replace("my_bench", "My Bench")).is_err());
        assert!(Named::read(&text.replace("{\"corners\"", "{\"lod\":0,\"corners\"").replace("]]}]}", "]]},{\"corners\":[[0,0,0,0,0,1],[1,0,0,0,0,1],[0,1,0,0,0,1]],\"faces\":[[0,1,2]]}]}")).is_err());
    }
}
