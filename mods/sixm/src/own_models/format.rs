//! FasterMP original art, v1. No engine structs, native pointers, or stock payloads.
//! All numbers are little endian. Model = S6MO, version u16, part count u16,
//! then records: LOD u8, part u16, vertex and index fingerprints (32-byte
//! SHA-256 then u32 byte length), corner and triangle counts u32, then
//! [xyz f32, normal xyz f32, RGBA8] corners and [u32;3] triangles.
//! The caller supplies an independent local catalogue, never file-supplied bounds.
//! Bound input before reading it: e.g. Read::take(MAX_BYTES as u64 + 1).
#![forbid(unsafe_code)]

pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PARTS: usize = 64;
pub const MAX_CORNERS: usize = 65_535;
pub const MAX_TRIANGLES: usize = 131_072;
type Checked<T> = Result<T, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fingerprint {
    pub sha256: [u8; 32],
    pub len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub lod: u8,
    pub part: u16,
    pub vertices: Fingerprint,
    pub indices: Fingerprint,
}

#[derive(Clone, Copy, Debug)]
pub struct Stock {
    pub target: Target,
    pub low: [f32; 3],
    pub high: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub rgba: [u8; 4],
    /// Rebased UV from a repeating picture; never stored in v1 .s6mo.
    pub uv: Option<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub target: Target,
    pub corners: Vec<Corner>,
    pub triangles: Vec<[u32; 3]>,
}

fn count(n: usize) -> Checked<()> {
    if (1..=MAX_PARTS).contains(&n) {
        Ok(())
    } else {
        Err("expected 1 to 64 parts")
    }
}

fn dimensions(c: usize, t: usize) -> Checked<usize> {
    if !(3..=MAX_CORNERS).contains(&c) || !(1..=MAX_TRIANGLES).contains(&t) {
        return Err("invalid corner or triangle count");
    }
    Ok(28 * c + 12 * t)
}

fn lookup(target: Target, stock: &[Stock], seen: &mut Vec<(u8, u16)>) -> Checked<Stock> {
    let id = (target.lod, target.part);
    if target.lod > 3 || seen.contains(&id) {
        return Err("invalid detail level or duplicate part");
    }
    seen.push(id);
    let mut matches = stock.iter().filter(|s| (s.target.lod, s.target.part) == id);
    let s = *matches.next().ok_or("unknown stock part")?;
    if s.target != target || matches.next().is_some() {
        return Err("ambiguous part or stock SHA-256/length mismatch");
    }
    for fp in [target.vertices, target.indices] {
        if fp.len == 0 || fp.len as usize > MAX_BYTES {
            return Err("invalid stock length");
        }
    }
    for (lo, hi) in s.low.into_iter().zip(s.high) {
        if !lo.is_finite() || !hi.is_finite() || lo > hi {
            return Err("invalid local stock box");
        }
    }
    Ok(s)
}

/// How far from the part's own origin a corner may be, in metres. Outside the stock part's box
/// a part can only go in grown (with a box of its own); fitted in place it stays stock.
pub const MOST_REACH: f32 = 1000.;

fn check_corner(c: Corner, _: Stock) -> Checked<()> {
    if c.position.iter().any(|v| !v.is_finite() || v.abs() > MOST_REACH) {
        return Err("corner nonfinite or more than 1000 m from the part's origin");
    }
    let norm = c.normal.iter().map(|v| v * v).sum::<f32>();
    if !(0.98..=1.02).contains(&norm) {
        return Err("expected a finite unit normal");
    }
    Ok(())
}

fn face(indices: [u32; 3], n: usize) -> Checked<()> {
    if indices.iter().any(|&i| i as usize >= n) {
        return Err("triangle references a missing corner");
    }
    Ok(())
}

/// The maker's side (tests now; a maker tool later).
#[cfg_attr(not(test), allow(dead_code))]
pub fn encode(parts: &[Part], stock: &[Stock]) -> Checked<Vec<u8>> {
    count(parts.len())?;
    let mut seen = Vec::new();
    let mut total = 8;
    for p in parts {
        let s = lookup(p.target, stock, &mut seen)?;
        total += 83 + dimensions(p.corners.len(), p.triangles.len())?;
        if total > MAX_BYTES {
            return Err("model exceeds 16 MiB");
        }
        for &c in &p.corners {
            check_corner(c, s)?;
        }
        for &t in &p.triangles {
            face(t, p.corners.len())?;
        }
    }

    let mut out = Vec::new();
    out.try_reserve_exact(total)
        .map_err(|_| "no room for model")?;
    out.extend(b"S6MO");
    out.extend(1u16.to_le_bytes());
    out.extend((parts.len() as u16).to_le_bytes());
    for p in parts {
        out.push(p.target.lod);
        out.extend(p.target.part.to_le_bytes());
        for fp in [p.target.vertices, p.target.indices] {
            out.extend(fp.sha256);
            out.extend(fp.len.to_le_bytes());
        }
        out.extend((p.corners.len() as u32).to_le_bytes());
        out.extend((p.triangles.len() as u32).to_le_bytes());
        for c in &p.corners {
            for v in c.position.into_iter().chain(c.normal) {
                out.extend(v.to_le_bytes());
            }
            out.extend(c.rgba);
        }
        for index in p.triangles.iter().flatten() {
            out.extend(index.to_le_bytes());
        }
    }
    Ok(out)
}

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Checked<[u8; N]> {
        let (field, rest) = self.0.split_at_checked(N).ok_or("truncated field")?;
        self.0 = rest;
        field.try_into().map_err(|_| "invalid field")
    }
    fn word(&mut self) -> Checked<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn vector(&mut self) -> Checked<[f32; 3]> {
        Ok([self.word()?, self.word()?, self.word()?].map(f32::from_bits))
    }
    fn fingerprint(&mut self) -> Checked<Fingerprint> {
        Ok(Fingerprint {
            sha256: self.bytes()?,
            len: self.word()?,
        })
    }
}

// First pass validates the entire stream before reserving any geometry.
fn read(bytes: &[u8], stock: &[Stock], collect: bool) -> Checked<Vec<Part>> {
    if bytes.len() > MAX_BYTES {
        return Err("model exceeds 16 MiB");
    }
    let mut r = Reader(bytes);
    if r.bytes::<4>()? != *b"S6MO" || u16::from_le_bytes(r.bytes()?) != 1 {
        return Err("unknown model format or version");
    }
    let n = u16::from_le_bytes(r.bytes()?) as usize;
    count(n)?;
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for _ in 0..n {
        let target = Target {
            lod: r.bytes::<1>()?[0],
            part: u16::from_le_bytes(r.bytes()?),
            vertices: r.fingerprint()?,
            indices: r.fingerprint()?,
        };
        let s = lookup(target, stock, &mut seen)?;
        let nc = r.word()? as usize;
        let nt = r.word()? as usize;
        if dimensions(nc, nt)? > r.0.len() {
            return Err("truncated part");
        }
        let mut corners = Vec::new();
        let mut triangles = Vec::new();
        if collect {
            corners
                .try_reserve_exact(nc)
                .map_err(|_| "corner allocation failed")?;
            triangles
                .try_reserve_exact(nt)
                .map_err(|_| "triangle allocation failed")?;
        }
        for _ in 0..nc {
            let c = Corner {
                position: r.vector()?,
                normal: r.vector()?,
                rgba: r.bytes()?,
                uv: None,
            };
            check_corner(c, s)?;
            if collect {
                corners.push(c);
            }
        }
        for _ in 0..nt {
            let t = [r.word()?, r.word()?, r.word()?];
            face(t, nc)?;
            if collect {
                triangles.push(t);
            }
        }
        if collect {
            out.push(Part {
                target,
                corners,
                triangles,
            });
        }
    }
    if !r.0.is_empty() {
        return Err("unexpected bytes after last part");
    }
    Ok(out)
}

pub fn decode(bytes: &[u8], stock: &[Stock]) -> Checked<Vec<Part>> {
    read(bytes, stock, false)?;
    read(bytes, stock, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Stock, Part) {
        let target = Target {
            lod: 0,
            part: 2,
            vertices: Fingerprint {
                sha256: [9; 32],
                len: 144,
            },
            indices: Fingerprint {
                sha256: [7; 32],
                len: 64,
            },
        };
        let stock = Stock {
            target,
            low: [0.; 3],
            high: [1.; 3],
        };
        let corners = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]].map(|position| Corner {
            position,
            normal: [0., 0., 1.],
            rgba: [255, 25, 60, 255],
            uv: None,
        });
        (
            stock,
            Part {
                target,
                corners: corners.into(),
                triangles: vec![[0, 1, 2]],
            },
        )
    }

    #[test]
    fn multiple_levels_keep_their_identity() {
        let (s, p) = fixture();
        let mut next = s;
        next.target.lod = 3;
        let mut q = p.clone();
        q.target = next.target;
        let parts = [p, q];
        let bytes = encode(&parts, &[s, next]).unwrap();
        assert_eq!(bytes.len(), 8 + 2 * (83 + 3 * 28 + 12));
        assert_eq!(decode(&bytes, &[s, next]).unwrap(), parts.to_vec());
        assert!(decode(&bytes, &[s]).is_err());
        assert!(decode(&bytes, &[s, s, next]).is_err());
        let mut bad = bytes;
        bad[8 + 83 + 3 * 28 + 12] = 0;
        assert!(decode(&bad, &[s, next]).is_err());
    }

    #[test]
    fn malformed_inputs() {
        let (s, p) = fixture();
        let bytes = encode(&[p], &[s]).unwrap();
        for cut in 0..bytes.len() {
            assert!(decode(&bytes[..cut], &[s]).is_err());
        }
        for offset in [0, 4, 6, 8, 9, 11, 43, 47, 79, 83, 87, 175] {
            let mut bad = bytes.clone();
            bad[offset] = 255;
            assert!(decode(&bad, &[s]).is_err(), "offset {offset}");
        }
        for (at, value) in [
            (91, 1001f32),
            (95, f32::NAN),
            (103, f32::INFINITY),
            (111, 0.),
        ] {
            let mut bad = bytes.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(decode(&bad, &[s]).is_err());
        }
        let mut extra = bytes;
        extra.push(0);
        assert!(decode(&extra, &[s]).is_err());
    }

    #[test]
    fn fuzz_mutations_reject_or_remain_canonical() {
        let (s, p) = fixture();
        let bytes = encode(&[p], &[s]).unwrap();
        let mut x = 23u32;
        for _ in 0..4096 {
            let mut bad = bytes.clone();
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let at = x as usize % bad.len();
            bad[at] ^= 1 << (x >> 29);
            if let Ok(parts) = decode(&bad, &[s]) {
                assert_eq!(encode(&parts, &[s]).unwrap(), bad);
            }
        }
    }
}
