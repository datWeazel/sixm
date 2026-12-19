//! Pure validation and preparation for pictures on named models.
use std::io::Cursor;

pub const MAX_PNG_BYTES: usize = 8 << 20;
pub const MAX_PICTURE_BYTES: usize = 16 << 20;
pub const MAX_CORNERS: usize = 65_535;
pub const MAX_FACES: usize = 65_535;
pub const MAX_UV: f32 = 64.0;
/// Inert extra bundle files: older clients see the unchanged six-float model.
pub const SIDECAR_PREFIX: &str = ".sixm-model-pictures/";
pub const MAX_SIDECAR_BYTES: usize = 12 << 20;

pub fn sidecar_for(model_path: &str) -> String {
    format!("{SIDECAR_PREFIX}{model_path}.json")
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    pub key: u64,
    pub png: String,
    /// Only the donor parts with authored geometry, not padding parts.
    pub uv: Vec<PartUv>,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PartUv {
    pub part: u16,
    pub lod: u8,
    pub uv: Vec<[f32; 2]>,
}

pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn picture(bytes: &[u8]) -> Result<Picture, String> {
    if bytes.len() > MAX_PNG_BYTES {
        return Err("model picture exceeds 8 MiB encoded".into());
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits { bytes: 32 << 20 },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    if ![w, h].into_iter().all(|n| (16..=2048).contains(&n) && n.is_power_of_two()) {
        return Err("model PNG sides must be powers of two from 16 to 2048".into());
    }
    if info.animation_control.is_some() {
        return Err("model picture must be a still PNG".into());
    }
    let pixels = (w * h) as usize;
    let mut raw = vec![0; reader.output_buffer_size().filter(|n| *n <= MAX_PICTURE_BYTES)
        .ok_or("model PNG output exceeds 16 MiB")?];
    let frame = reader.next_frame(&mut raw).map_err(|e| e.to_string())?;
    reader.finish().map_err(|e| e.to_string())?;
    let channels = match frame.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Err("model PNG did not decode to colour or greyscale".into()),
    };
    if frame.bit_depth != png::BitDepth::Eight || frame.buffer_size() != pixels * channels {
        return Err("model PNG returned an unexpected pixel layout".into());
    }
    raw.truncate(frame.buffer_size());
    let rgba = if channels == 4 { raw } else {
        let mut out = Vec::with_capacity(pixels * 4);
        for p in raw.chunks_exact(channels) {
            out.extend_from_slice(&match channels {
                1 => [p[0], p[0], p[0], 255],
                2 => [p[0], p[0], p[0], p[1]],
                3 => [p[0], p[1], p[2], 255],
                _ => unreachable!(),
            });
        }
        out
    };
    Ok(Picture { width: w, height: h, rgba })
}

const UV_SCALE: f32 = 8192.0;
const UV_POSITIVE_MAX: f32 = i16::MAX as f32 / UV_SCALE;
const UV_SPAN: f64 = 4.0;

pub fn uv_word([u, v]: [f32; 2]) -> u32 {
    let word = |x: f32| u32::from((x * UV_SCALE).round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16 as u16);
    word(u) | (word(v) << 16)
}

/// Position, normal, texture U and texture V; all finite, unit normal.
pub type Vertex = [f32; 8];

fn mix(a: [f64; 8], b: [f64; 8], axis: usize, bound: f64) -> [f64; 8] {
    let t = (bound - a[axis]) / (b[axis] - a[axis]);
    let mut v = std::array::from_fn(|i| a[i] + t * (b[i] - a[i]));
    v[axis] = bound;
    v
}

fn half_plane(p: &[[f64; 8]], axis: usize, bound: f64, above: bool) -> Vec<[f64; 8]> {
    let inside = |v: &[f64; 8]| if above { v[axis] >= bound } else { v[axis] <= bound };
    let mut out = Vec::with_capacity(p.len() + 1);
    let Some(mut prev) = p.last().copied() else { return out };
    for &next in p {
        let a = inside(&prev);
        let b = inside(&next);
        if a != b && next[axis] != bound && prev[axis] != bound {
            out.push(mix(prev, next, axis, bound));
        }
        if b {
            out.push(next);
        }
        prev = next;
    }
    out
}

fn area_nonzero(a: [f64; 8], b: [f64; 8], c: [f64; 8]) -> bool {
    let u: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
    let v: [f64; 3] = std::array::from_fn(|i| c[i] - a[i]);
    (0..3).any(|i| u[i] * v[(i + 1) % 3] != u[(i + 1) % 3] * v[i])
}

// Prefer floor(lo) so ordinary 0..1 UVs do not move. If the upper
// endpoint would overflow, shift a whole repeat towards the negative side.
// In particular an exact four-repeat span fits without clamping.
fn shift(lo: f64, hi: f64) -> f64 {
    lo.floor().max((hi - f64::from(UV_POSITIVE_MAX)).ceil())
}

/// Rebase each triangle by whole repeats, clipping only spans above four per
/// axis. Share a corner only when all of its attributes, including UV, agree.
pub fn split(vertices: &[Vertex], faces: &[[u32; 3]]) -> Result<(Vec<Vertex>, Vec<[u32; 3]>), &'static str> {
    if !(3..=MAX_CORNERS).contains(&vertices.len()) || !(1..=MAX_FACES).contains(&faces.len()) {
        return Err("invalid textured part counts");
    }
    if vertices.iter().any(|v| v.iter().any(|x| !x.is_finite())
        || v[..3].iter().any(|x| x.abs() > 1000.)
        || v[6..].iter().any(|x| x.abs() > MAX_UV)
        || !(0.98..=1.02).contains(&v[3..6].iter().map(|x| x*x).sum::<f32>())) {
        return Err("invalid textured corner position, normal or UV");
    }
    let mut out = Vec::new();
    let mut triangles = Vec::new();
    let mut indices = std::collections::HashMap::<[u32; 8], u32>::new();
    // Includes empty cell visits. This protects validation from shapes that
    // repeatedly span many cells but yield little or no geometric area.
    let mut visits = 0usize;
    for face in faces {
        let vertex = |i| vertices.get(i as usize).copied().map(|v| v.map(f64::from));
        let [Some(a), Some(b), Some(c)] = face.map(vertex) else { return Err("face names a missing corner") };
        let t = [a, b, c];
        let bounds = |axis: usize| {
            let lo = t.iter().map(|v| v[axis]).fold(f64::INFINITY, f64::min);
            let hi = t.iter().map(|v| v[axis]).fold(f64::NEG_INFINITY, f64::max);
            (lo, hi, (((hi - lo) / UV_SPAN).ceil() as usize).max(1))
        };
        let (u0, u1, us) = bounds(6);
        let (v0, v1, vs) = bounds(7);
        for u in 0..us {
            let lo_u = u0 + u as f64 * UV_SPAN;
            let hi_u = (lo_u + UV_SPAN).min(u1);
            let p = if us == 1 { t.to_vec() } else {
                half_plane(&half_plane(&t, 6, lo_u, true), 6, hi_u, false)
            };
            if p.len() < 3 { continue; }
            for v in 0..vs {
                visits += 1;
                if visits > 4 * MAX_FACES { return Err("UV repeat exceeds part work limit"); }
                let lo_v = v0 + v as f64 * UV_SPAN;
                let hi_v = (lo_v + UV_SPAN).min(v1);
                let q = if vs == 1 { p.clone() } else {
                    half_plane(&half_plane(&p, 7, lo_v, true), 7, hi_v, false)
                };
                let u_shift = shift(lo_u, hi_u);
                let v_shift = shift(lo_v, hi_v);
                for i in 2..q.len() {
                    let points = [q[0], q[i-1], q[i]];
                    if !area_nonzero(points[0], points[1], points[2]) { continue; }
                    if triangles.len() == MAX_FACES { return Err("UV repeat exceeds 65535 faces"); }
                    let mut t = [0; 3];
                    for (j, mut p) in points.into_iter().enumerate() {
                        let n = (p[3]*p[3] + p[4]*p[4] + p[5]*p[5]).sqrt();
                        if n <= 1e-9 { return Err("UV seam interpolates opposing normals"); }
                        for x in &mut p[3..6] { *x /= n; }
                        p[6] -= u_shift;
                        p[7] -= v_shift;
                        let p = p.map(|x| if x == 0. { 0. } else { x as f32 });
                        let key = p.map(f32::to_bits);
                        t[j] = if let Some(&i) = indices.get(&key) { i } else {
                            if out.len() == MAX_CORNERS { return Err("UV repeat exceeds 65535 corners"); }
                            let i = out.len() as u32;
                            out.push(p);
                            indices.insert(key, i);
                            i
                        };
                    }
                    triangles.push(t);
                }
            }
        }
    }
    if triangles.is_empty() { return Err("textured part has no nondegenerate faces"); }
    Ok((out, triangles))
}

/// Lowercase Jenkins one-at-a-time: shader names use ASCII.
pub fn joaat(name: &[u8]) -> u32 {
    let mut h = 0u32;
    for b in name {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Read only the verified texture-parameter prefix (not constant rows).
pub fn diffuse_slot(table: &[u8], texture_count: usize) -> Option<usize> {
    let texture_rows = table.get(..texture_count.checked_mul(16)?)?;
    let mut matches = texture_rows.chunks_exact(16).enumerate().filter_map(|(i, row)| {
        (u32::from_le_bytes(row[..4].try_into().ok()?) == joaat(b"DiffuseTex")).then_some(i)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut e = png::Encoder::new(&mut bytes, w, h);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            let mut writer = e.write_header().unwrap();
            writer.write_image_data(&[5, 6, 7, 8].repeat((w*h) as usize)).unwrap();
        }
        bytes
    }

    #[test]
    fn png_validation_keeps_straight_alpha() {
        let data = png(16, 32);
        let pic = picture(&data).unwrap();
        assert_eq!((pic.width, pic.height, pic.rgba.len()), (16, 32, 2048));
        assert_eq!(&pic.rgba[..4], &[5, 6, 7, 8]);
        assert!(picture(&png(17, 16)).is_err());
        assert!(picture(&data[..data.len()/2]).is_err());
    }

    fn decoded(word: u32) -> [f32; 2] {
        [word as u16, (word >> 16) as u16].map(|w| w as i16 as f32 / UV_SCALE)
    }

    fn corner(x: f32, y: f32) -> Vertex {
        [x, y, 0., 0., 0., 1., x, y]
    }

    #[test]
    fn a_repeat_quad_up_to_four_needs_no_split() {
        for width in [2., 4.] {
            let src = [corner(0.,0.), corner(width,0.), corner(width,2.), corner(0.,2.)];
            let (vs, ts) = split(&src, &[[0,1,2], [0,2,3]]).unwrap();
            assert_eq!((vs.len(), ts.len()), (4, 2));
            let u = [vs[0], vs[1]].map(|v| decoded(uv_word([v[6], v[7]]))[0]);
            assert_eq!(u[1] - u[0], width);
        }
    }

    #[test]
    fn a_long_repeat_preserves_area_and_uv_gradients() {
        let src = [corner(0.,0.), corner(9.,0.), corner(0.,9.)];
        let (vs, ts) = split(&src, &[[0,1,2]]).unwrap();
        assert!(ts.len() > 1);
        let mut area = 0.;
        for t in ts {
            let [a,b,c] = t.map(|i| vs[i as usize]);
            let cross = (b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0]);
            assert!(cross > 0.);
            area += cross;
            for axis in 0..2 {
                let offsets = [a,b,c].map(|v| {
                    assert_eq!(&v[3..6], &[0.,0.,1.]);
                    assert!((-4. ..=UV_POSITIVE_MAX).contains(&v[axis+6]));
                    let packed = decoded(uv_word([v[6],v[7]]));
                    v[axis] - packed[axis]
                });
                for offset in offsets {
                    assert!((offset - offsets[0].round()).abs() <= 0.5 / UV_SCALE);
                }
            }
        }
        assert!((area - 81.).abs() < 1e-5);
    }

    #[test]
    fn triangles_with_different_whole_shifts_get_distinct_shared_corners() {
        let src = [corner(0.,0.), corner(2.,0.), corner(2.,2.), corner(1.,2.)];
        let (vs, ts) = split(&src, &[[0,1,2], [1,2,3]]).unwrap();
        assert_eq!((vs.len(), ts.len()), (6, 2));
        assert_eq!(vs[ts[0][1] as usize][6], 2.);
        assert_eq!(vs[ts[1][0] as usize][6], 1.);
    }

    #[test]
    fn signed_uv_words_round_and_clamp() {
        for x in [-4., -1., 0., 0.5, 1., 3.9998] {
            let [a,b] = decoded(uv_word([x, x]));
            assert_eq!(a, b);
            assert!((a - x).abs() <= 0.5 / UV_SCALE);
        }
        assert_eq!(uv_word([0.5, 1.]), 0x2000_1000);
        assert_eq!(uv_word([-1., 2.]), 0x4000_e000);
        assert_eq!(uv_word([-8., 8.]), 0x7fff_8000);
        assert_eq!(decoded(uv_word([-8., 8.])), [-4., UV_POSITIVE_MAX]);
    }

    #[test]
    fn shader_prefix() {
        assert_eq!(joaat(b"DiffuseTex"), 0xc8e8c282);
        assert_eq!(joaat(b"TintPaletteTex"), 0x2c8d7182);
        let mut rows = [0; 48];
        rows[16..20].copy_from_slice(&joaat(b"DiffuseTex").to_le_bytes());
        assert_eq!(diffuse_slot(&rows, 2), Some(1));
        assert_eq!(diffuse_slot(&rows, 1), None);
        assert_eq!(diffuse_slot(&rows[..31], 2), None);
        rows[32..36].copy_from_slice(&joaat(b"DiffuseTex").to_le_bytes());
        assert_eq!(diffuse_slot(&rows, 3), None);
    }
}
