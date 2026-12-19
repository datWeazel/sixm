//! Public, inert model data: shapes a player's game puts in place of stock ones (own models).
//! Checked here, checked again in every game before anything is used.
use super::Manifest;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

const MAX_FILES: usize = sixm_script::content::MAX_MODELS;
const MAX_BYTES: usize = sixm_script::content::MAX_MODEL_BYTES;
const MAX_PARTS: usize = 64; // per file; distinct from the pack limit
const PACK_PARTS: usize = sixm_script::content::MAX_MODEL_PARTS;

/// Use the validated emitted payload, not the size of the source models.
fn needs_large_model_packs(files: usize, parts: usize, bytes: usize) -> bool {
    files > 16 || parts > 64 || bytes > 16 * 1024 * 1024
}

fn account_pack(parts: &mut usize, bytes: &mut usize, n: usize, len: usize) -> Result<(), String> {
    let new_parts = parts.checked_add(n).filter(|&n| n <= PACK_PARTS)
        .ok_or_else(|| format!("models exceed {PACK_PARTS} parts per resource"))?;
    let new_bytes = bytes.checked_add(len).filter(|&n| n <= MAX_BYTES)
        .ok_or_else(|| format!("models exceed {} MiB per resource", MAX_BYTES >> 20))?;
    (*parts, *bytes) = (new_parts, new_bytes);
    Ok(())
}
const SIDECAR_BYTES: usize = 16 * 1024 * 1024;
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

/// Signed volume only when every geometric edge has one face in each direction.
/// Match positions rather than corner indices: a hard normal seam has two
/// corners at the same point, not a hole. Do not weld nearby positions.
fn closed_signed_volume(corners: &[[f32; 6]], faces: &[[u32; 3]]) -> Option<f64> {
    if !(3..=MAX_CORNERS).contains(&corners.len()) || !(4..=MAX_FACES).contains(&faces.len()) {
        return None;
    }
    let mut points = HashMap::new();
    let ids: Vec<_> = corners.iter().enumerate().map(|(i, p)| {
        let key = [p[0], p[1], p[2]].map(|x| if x == 0.0 { 0 } else { x.to_bits() });
        *points.entry(key).or_insert(i)
    }).collect();
    let origin = corners.get(faces[0][0] as usize)?;
    let mut edges = HashMap::new();
    let mut sum = 0.0;
    let mut abs_sum = 0.0;
    for [a, b, c] in faces.iter().map(|f| f.map(|i| i as usize)) {
        let [i, j, k] = [*ids.get(a)?, *ids.get(b)?, *ids.get(c)?];
        for (u, v) in [(i, j), (j, k), (k, i)] {
            if u == v { return None; }
            let (key, sign) = if u < v { ((u, v), 1) } else { ((v, u), -1) };
            match edges.entry(key) {
                std::collections::hash_map::Entry::Vacant(e) => { e.insert(sign); }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    if *e.get() != -sign { return None; }
                    e.insert(0);
                }
            }
        }
        let local = |i: usize| -> [f64; 3] {
            std::array::from_fn(|k| f64::from(corners[i][k]) - f64::from(origin[k]))
        };
        let ([ax, ay, az], [bx, by, bz], [cx, cy, cz]) = (local(a), local(b), local(c));
        let v = ax * (by * cz - bz * cy) + ay * (bz * cx - bx * cz) + az * (bx * cy - by * cx);
        sum += v;
        abs_sum += v.abs();
    }
    if edges.values().any(|&direction| direction != 0) { return None; }
    // Ignore cancellation at numerical noise scale, not small real volumes.
    Some(if sum.abs() <= abs_sum * 1e-10 { 0.0 } else { sum / 6.0 })
}

fn winding_warning(model: &str, part: u16, lod: u8, corners: &[[f32; 6]], faces: &[[u32; 3]]) -> Option<String> {
    closed_signed_volume(corners, faces).is_some_and(|v| v > 0.).then(|| format!(
        "{model}: part {part} LOD {lod}: faces wind the wrong way: it will show inside out (reverse each face, or convert with tools/convert_obj_model.py)"
    ))
}

/// [`winding_warning`] for a named model's part, whose corners may carry a
/// picture's U and V after place and normal: the winding needs the place.
fn named_winding_warning(model: &str, index: u16, part: &NamedPart) -> Option<String> {
    let corners: Vec<[f32; 6]> = part.corners.iter().map(|c| c.get(..6)?.try_into().ok()).collect::<Option<_>>()?;
    winding_warning(model, index, part.lod, &corners, &part.faces)
}

fn validated(text: &str) -> Result<Model, String> {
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
    Ok(model)
}

fn validate(text: &str) -> Result<usize, String> {
    validated(text).map(|m| m.parts.len())
}

/// A model of a name of its own ([`super::names`]): its shape per detail level, no stock part.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    version: u8,
    name: String,
    #[serde(default)]
    picture: Option<String>,
    parts: Vec<NamedPart>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedPart {
    #[serde(default)]
    lod: u8,
    #[serde(default)]
    picture: Option<String>,
    corners: Vec<Vec<f32>>,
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
        let picture = n.picture_path()?;
        for p in &n.parts {
            if picture.is_some() {
                let corners: Vec<[f32; 8]> = p.corners.iter().map(|v| v.as_slice().try_into())
                    .collect::<Result<_, _>>().map_err(|_| "every pictured corner needs both U and V")?;
                sixm_script::model_picture::split(&corners, &p.faces)
                    .map_err(|e| format!("lod {}: {e}", p.lod))?;
            } else if p.corners.iter().any(|v| v.len() != 6) {
                return Err("UV corners require a picture".into());
            }
        }
        Ok(Some(n))
    }
    fn picture_path(&self) -> Result<Option<&str>, String> {
        let mut paths = self.parts.iter().map(|p| p.picture.as_deref().or(self.picture.as_deref()));
        let picture = paths.next().flatten();
        if paths.any(|p| p != picture) {
            return Err("one keyed drawable can use only one picture across its detail levels".into());
        }
        if picture.is_some_and(|p| !p.ends_with(".png") || !sixm_script::nui::valid_path(p)) {
            return Err("picture must name a PNG beside the model or in its resource".into());
        }
        Ok(picture)
    }

    fn at_lod(&self, lod: u8) -> Option<&NamedPart> {
        self.parts.iter().filter(|p| p.lod <= lod).max_by_key(|p| p.lod)
            .or_else(|| self.parts.iter().min_by_key(|p| p.lod))
    }

    fn sidecar(&self, donor: &super::names::Donor, key: u64, png: String) -> Result<String, String> {
        use sixm_script::model_picture::{Sidecar, PartUv, MAX_SIDECAR_BYTES};
        let uv = donor.parts.iter().filter_map(|d| {
            let first = donor.parts.iter().filter(|o| o.lod == d.lod).map(|o| o.part).min() == Some(d.part);
            let p = first.then(|| self.at_lod(d.lod)).flatten()?;
            Some(PartUv { part: d.part, lod: d.lod, uv: p.corners.iter().map(|c| [c[6], c[7]]).collect() })
        }).collect();
        let wire = serde_json::to_string(&Sidecar { key, png, uv }).map_err(|e| e.to_string())?;
        if wire.len() > MAX_SIDECAR_BYTES {
            return Err("picture plus UV data exceeds 12 MiB encoded".into());
        }
        Ok(wire)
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
                    self.at_lod(d.lod).map(|p| {
                            let corners = p.corners.iter().map(|c| std::array::from_fn(|i| c[i])).collect();
                            (corners, p.faces.clone())
                        })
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
pub(super) fn load(resource: &str, dir: &Path, m: &Manifest, warnings: &mut Vec<String>) -> Result<(BTreeMap<String, String>, BTreeMap<String, u64>, bool), String> {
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
    let mut model_names = HashSet::new();
    let (mut outgoing_parts, mut outgoing_bytes) = (0, 0);
    let mut remaining = MAX_BYTES;
    for p in &m.models {
        let bytes = super::bounded_file(dir, p, remaining, "models exceed 20 MiB per resource")
            .map_err(|e| format!("{p}: {e}"))?;
        remaining -= bytes.len();
        let text = String::from_utf8(bytes).map_err(|e| format!("{p}: {e}"))?;
        match Named::read(&text).map_err(|e| format!("{p}: {e}"))? {
            Some(n) => {
                if !model_names.insert(n.name.clone()) {
                    return Err(format!("{p}: model name {:?} used twice", n.name));
                }
                named.push((p.clone(), n));
            }
            None => {
                let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{p}: {e}"))?;
                if v.get("key").is_some() || v.get("like").is_some() {
                    return Err(format!("{p}: a model's own key is the server's to give: give the model a name"));
                }
                let model = validated(&text).map_err(|e| format!("{p}: {e}"))?;
                account_pack(&mut outgoing_parts, &mut outgoing_bytes, model.parts.len(), text.len())
                    .map_err(|e| format!("{p}: {e}"))?;
                for part in &model.parts {
                    warnings.extend(winding_warning(p, part.part, part.lod, &part.corners, &part.faces));
                }
                files.insert(p.clone(), text);
            }
        }
    }
    let mut names = BTreeMap::new();
    if !named.is_empty() {
        let like = template()?;
        let mut sidecar_bytes = 0usize;
        for (p, n) in &named {
            let shape = n.for_donor(like);
            let picture = if let Some(name) = n.picture_path()? {
                use base64::Engine as _;
                use sixm_script::model_picture as pic;
                let relative = if name.starts_with("models/") { name.to_owned() } else {
                    format!("{}/{name}", p.rsplit_once('/').ok_or("missing model folder")?.0)
                };
                let bytes = super::bounded_file(dir, &relative, pic::MAX_PNG_BYTES, "picture exceeds 8 MiB")
                    .map_err(|e| format!("{relative}: {e}"))?;
                pic::picture(&bytes).map_err(|e| format!("{relative}: {e}"))?;
                Some(base64::engine::general_purpose::STANDARD.encode(bytes))
            } else { None };
            // Mix UV and image content into the key. Republishing a name with
            // different pixels must not pick up a previous process-owned texture.
            let key = if let Some(png) = picture.as_ref() {
                let uv_png = n.sidecar(like, 1, png.clone())?;
                let digest = larp_net::update::sha256_hex(uv_png.as_bytes());
                own_key(resource, &n.name, &format!("{shape}\0{digest}"))
            } else { own_key(resource, &n.name, &shape) };
            if let Some(png) = picture {
                let wire = n.sidecar(like, key, png)?;
                sidecar_bytes += wire.len();
                if sidecar_bytes > SIDECAR_BYTES {
                    return Err("model pictures exceed 16 MiB encoded per resource".into());
                }
                files.insert(sixm_script::model_picture::sidecar_for(p), wire);
            }
            let text = keyed(&shape, key, like.key());
            let parts = validate(&text).map_err(|e| format!("{p}: {e}"))?;
            account_pack(&mut outgoing_parts, &mut outgoing_bytes, parts, text.len())
                .map_err(|e| format!("{p}: {e}"))?;
            // Named LODs may be copied to several donor LODs. Warn once per
            // authored part, not once for every copied or blank donor part.
            for (i, part) in n.parts.iter().enumerate() {
                warnings.extend(named_winding_warning(p, i as u16, part));
            }
            files.insert(p.clone(), text);
            names.insert(n.name.clone(), key);
        }
    }
    Ok((files, names, needs_large_model_packs(m.models.len(), outgoing_parts, outgoing_bytes)))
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
    #[test]
    fn escalation_uses_the_emitted_declaration_file_and_byte_limits() {
        let bytes = 16 * 1024 * 1024;
        assert!(!super::needs_large_model_packs(16, 64, bytes));
        assert!(super::needs_large_model_packs(16, 64, bytes + 1));
        assert!(super::needs_large_model_packs(17, 17, 1000));
        assert!(super::needs_large_model_packs(2, 65, 1000));
    }

    #[test]
    fn outgoing_pack_counts_actual_parts_and_bytes_across_files() {
        let (mut parts, mut bytes) = (0, 0);
        for _ in 0..4096 { account_pack(&mut parts, &mut bytes, 1, 5120).unwrap(); }
        assert_eq!((parts, bytes), (4096, MAX_BYTES));
        assert!(account_pack(&mut parts, &mut bytes, 1, 0).unwrap_err().contains("parts"));
        assert!(account_pack(&mut parts, &mut bytes, 0, 1).unwrap_err().contains("MiB"));
        assert_eq!((parts, bytes), (4096, MAX_BYTES));
    }
    #[test]
    fn winding_warning_requires_a_closed_consistently_wound_part() {
        // Hard-edged cube: each of the six sides has its own four corners.
        let xyz = [[0.,0.,0.], [1.,0.,0.], [1.,1.,0.], [0.,1.,0.],
                   [0.,0.,1.], [1.,0.,1.], [1.,1.,1.], [0.,1.,1.]];
        let mut corners = Vec::new();
        let mut faces = Vec::new();
        for quad in [[0,3,2,1], [4,5,6,7], [0,1,5,4],
                     [1,2,6,5], [2,3,7,6], [3,0,4,7]] {
            let i = corners.len() as u32;
            for k in quad {
                let [x,y,z] = xyz[k];
                corners.push([x + 100., y, z, 0., 0., 1.]);
            }
            faces.extend([[i,i+1,i+2], [i,i+2,i+3]]);
        }
        let warn = |f: &[[u32; 3]]| winding_warning("models/cube.model.json", 3, 1, &corners, f);
        assert_eq!(closed_signed_volume(&corners, &faces), Some(1.0));
        assert!(warn(&faces).unwrap().contains("cube.model.json: part 3 LOD 1: faces wind the wrong way"));
        assert!(warn(&faces[..2]).is_none(), "open quad");
        assert!(warn(&faces[..10]).is_none(), "open cube");
        faces.push(faces[0]);
        assert!(warn(&faces).is_none(), "nonmanifold edge");
        faces.pop();
        faces[0].swap(1,2);
        assert!(warn(&faces).is_none(), "inconsistent winding");
        faces[0].swap(1,2);
        for f in &mut faces { f.swap(1,2); }
        assert_eq!(closed_signed_volume(&corners, &faces), Some(-1.0));
        assert!(warn(&faces).is_none(), "clockwise");
        for f in &mut faces { f.swap(1,2); }

        // A pictured named part: U and V after each corner's place and
        // normal still give the warning.
        let pictured = NamedPart {
            lod: 1,
            picture: Some("models/cube.png".into()),
            corners: corners.iter().map(|c| [c.as_slice(), &[0.5, 0.5]].concat()).collect(),
            faces: faces.clone(),
        };
        assert!(named_winding_warning("models/cube.model.json", 3, &pictured).unwrap().contains("part 3 LOD 1: faces wind the wrong way"));
        for f in &mut faces { f.swap(1,2); }
        let pictured = NamedPart { faces: faces.clone(), ..pictured };
        assert!(named_winding_warning("models/cube.model.json", 3, &pictured).is_none(), "clockwise");
    }

    use super::*;

    const SHA: &str = "4505b9a7a2643c1d017b13a71b1fdec6a2c374cb7f70a3795dc7a8e48cd8c9f2";

    fn data() -> String {
        format!(r#"{{"version":1,"parts":[{{"part":0,"lod":0,"low":[-1,-1,0],"high":[1,1,2],
            "points":[2400,"{SHA}"],"triangles":[672,"{SHA}"],
            "corners":[[0,0,0,0,0,1],[1,0,0,0,0,1],[0,1,2,0,0,1]],"faces":[[0,1,2]]}}]}}"#)
    }

    #[test]
    fn named_pictures_require_uvs_on_every_corner_and_a_resource_png() {
        let text = r#"{"version":1,"name":"tile","picture":"models/tile.png","parts":[
            {"corners":[[0,0,0,0,0,1,-1,0],[2,0,0,0,0,1,1,0],[0,1,0,0,0,1,-1,1]],"faces":[[0,1,2]]}]}"#;
        assert!(Named::read(text).unwrap().is_some());
        assert!(Named::read(&text.replace("models/tile.png", "../tile.png")).is_err());
        assert!(Named::read(&text.replace(",-1,0]", "]")).is_err());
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
        assert!(load("t", dir, &m, &mut Vec::new()).unwrap_err().contains("duplicate"));
        m.models.pop();
        m.files.push(path.into());
        assert!(load("t", dir, &m, &mut Vec::new()).unwrap_err().contains("models-only"));
        m.client_scripts.push("client.luau".into());
        assert!(load("t", dir, &m, &mut Vec::new()).unwrap_err().contains("duplicate"));
        m.files.clear();
        for p in ["../a.model.json", "models/a.json", "maps/a.model.json"] {
            m.models = vec![p.into()];
            assert!(load("t", dir, &m, &mut Vec::new()).unwrap_err().contains("expected models/"));
        }
        m.models = vec![path.into(); MAX_FILES + 1];
        assert!(load("t", dir, &m, &mut Vec::new()).unwrap_err().contains("at most"));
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
