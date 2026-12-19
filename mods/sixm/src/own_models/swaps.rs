#![forbid(unsafe_code)]
use super::{fit, format::*, grow, hook::{Find, Found, Grown, Half as GrownHalf, Site, Table}};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

type R<T> = Result<T, &'static str>;
pub(super) fn word(b: &[u8], at: usize) -> R<u32> {
    Ok(u32::from_le_bytes(
        b.get(at..at + 4).ok_or("short block")?.try_into().unwrap(),
    ))
}
pub(super) fn layout(b: &[u8]) -> R<(usize, [u8; 5])> {
    if b.len() < 128 || word(b, 0)? != (128 << 7 | 0x42) {
        return Err("expected packed positions");
    }
    let mut formats = [0; 5];
    let mut first = b.len();
    let mut offsets = [0; 5];
    for i in 0..8 {
        let w = word(b, i * 4)?;
        if w == 0 {
            continue;
        }
        if i >= 5 {
            return Err("extra stream");
        }
        formats[i] = (w & 127) as u8;
        offsets[i] = (w >> 7) as usize;
        if i > 0 {
            first = first.min(offsets[i]);
        }
    }
    if !matches!(
        formats,
        [0x42, 0x26, 0x21, 0, 0] | [0x42, 0x26, 0x21, 0x28 | 0x42, 0x28 | 0x42]
    ) || first <= 128
        || !(first - 128).is_multiple_of(8)
    {
        return Err("unknown packed layout");
    }
    let n = (first - 128) / 8;
    if !(3..=MAX_CORNERS).contains(&n) {
        return Err("corner count");
    }
    let mut end = 128;
    for i in [0, 2, 1, 3, 4] {
        if formats[i] == 0 {
            continue;
        }
        if offsets[i] != end {
            return Err("unexpected stream order or padding");
        }
        end += n * if formats[i] == 0x42 { 8 } else { 4 };
    }
    if end > b.len() {
        return Err("truncated streams");
    }
    Ok((n, formats))
}
/// The box of a packed block's first `n` corners, in the part's own space: what a model's
/// `low`/`high` in targets.json may be. Read-only, cheap enough for the loading callback.
pub(super) fn bounds(b: &[u8], n: usize) -> Option<([f32; 3], [f32; 3])> {
    if n == 0 || b.len() < 128 + n * 8 {
        return None;
    }
    let f = |j: usize| word(b, 96 + 4 * j).ok().map(|x| f32::from_bits(x) as f64);
    let mut q = [[u64::MAX, 0]; 3];
    for i in 0..n {
        let u = u64::from_le_bytes(b[128 + i * 8..136 + i * 8].try_into().ok()?);
        let code = [u >> 48, ((u >> 32) & 0xffff) << 8 | (u & 255), (u >> 8) & 0xff_ffff];
        for (r, c) in q.iter_mut().zip(code) {
            r[0] = r[0].min(c);
            r[1] = r[1].max(c);
        }
    }
    let (mut low, mut high) = ([0f32; 3], [0f32; 3]);
    for a in 0..3 {
        let (lo, step) = (f(2 - a)?, f(6 - a)?);
        if !lo.is_finite() || !step.is_finite() {
            return None;
        }
        low[a] = (lo + step * q[a][0] as f64) as f32;
        high[a] = (lo + step * q[a][1] as f64) as f32;
    }
    Some((low, high))
}
pub(super) fn pack([x, y, z]: [u64; 3]) -> u64 {
    x << 48 | (y >> 8) << 32 | z << 8 | (y & 255)
}
pub(super) fn oct([x, y, z]: [f32; 3]) -> u32 {
    let len = x.abs() + y.abs() + z.abs();
    let (x, y) = (x / len, y / len);
    let (x, y) = if z < 0. {
        ((1. - y.abs()).copysign(x), (1. - x.abs()).copysign(y))
    } else {
        (x, y)
    };
    let enc = |v: f32| ((1. + v) * 512.).round().clamp(0., 1023.) as u32;
    enc(x) | (enc(y) << 10)
}
/// Only the identity remap profile. Keep each cluster's original count,
/// references, bounds metadata and order. Never move a face across clusters.
fn triangles(b: &mut [u8], n: usize, p: &Part) -> R<()> {
    let (_, t) = header(b, n)?;
    fit::budget(
        p,
        fit::Slots {
            target: p.target,
            corners: n,
            triangles: t,
        },
    )?;
    faces(b, n, &p.triangles)
}
/// Each stock cluster's culling sphere made to hold the corners now in it, `at` slot by slot
/// ([`super::grow::cluster_bounds`]): a stock sphere around our corners would hide them.
fn rebound(b: &mut [u8], n: usize, at: impl Fn(usize) -> [f32; 3]) -> R<()> {
    let (k, _) = header(b, n)?;
    let mut vi = 0;
    for j in 0..k {
        let record = 12 + 16 * j;
        let a = word(b, record)?;
        let nv = (a & 127) as usize + 1;
        if vi + nv > n {
            return Err("unsupported cluster counts");
        }
        let [radius, b0, b1] = super::grow::cluster_bounds((vi..vi + nv).map(&at));
        for (o, w) in [(0, a & 0xFFFF | radius), (8, b0), (12, b1)] {
            b[record + o..record + o + 4].copy_from_slice(&w.to_le_bytes());
        }
        vi += nv;
    }
    Ok(())
}
/// Every face of the stock layout collapsed to a point: nothing drawn, nothing stretched. For a
/// part whose corners were already ours when its faces turned out not to fit.
fn collapsed(b: &mut [u8], n: usize) -> R<()> {
    faces(b, n, &[])
}
/// A triangle half with every face's three corners set to the cluster's first: nothing drawn,
/// whatever corners lie under it. Only the header is read.
fn points_only(b: &[u8]) -> Option<Vec<u8>> {
    let k = (word(b, 0).ok()? ^ 0x8000_0000) as usize;
    let t = word(b, 4).ok()? as usize;
    let start = 12 + 16 * k;
    if !(1..=2048).contains(&k) || t > MAX_TRIANGLES || start + 4 * t > b.len() {
        return None;
    }
    let mut out = b.to_vec();
    for r in 0..t {
        let at = start + 4 * r;
        let w = word(&out, at).ok()? & !0x1F_FFFF;
        out[at..at + 4].copy_from_slice(&w.to_le_bytes());
    }
    Some(out)
}
pub(super) fn header(b: &[u8], n: usize) -> R<(usize, usize)> {
    let k = (word(b, 0)? ^ 0x80000000) as usize;
    let t = word(b, 4)? as usize;
    if !(1..=2048).contains(&k) || t > MAX_TRIANGLES || word(b, 8)? as usize != n {
        return Err("unknown triangle header or pair mismatch");
    }
    Ok((k, t))
}
/// Writes `list` over the stock faces, row by row (rows past its end: collapsed).
pub(super) fn faces(b: &mut [u8], n: usize, list: &[[u32; 3]]) -> R<()> {
    let (k, t) = header(b, n)?;
    let start = 12 + 16 * k;
    let map = start + 4 * t;
    if map + 2 * n > b.len() {
        return Err("short remap");
    }
    for i in 0..n {
        if b[map + 2 * i..map + 2 * i + 2] != (i as u16).to_le_bytes() {
            return Err("expected identity remap");
        }
    }
    let (mut vi, mut ti) = (0usize, 0usize);
    for j in 0..k {
        let at = 12 + j * 16;
        let a = word(b, at)? as usize;
        let (nv, nt) = ((a & 127) + 1, ((a >> 7) & 127) + 1);
        if a & 0xc000 != 0
            || !(3..=126).contains(&nv)
            || nt > 76
            || vi + nv > n
            || ti + nt > t
            || ti > 65535
            || word(b, at + 4)? as usize != (vi | ti << 16)
        {
            return Err("unsupported cluster counts");
        }
        for row in ti..ti + nt {
            let index = start + 4 * row;
            let prev = word(b, index)?;
            if prev >> 21 != j as u32
                || [0, 7, 14]
                    .iter()
                    .any(|&s| ((prev >> s) & 127u32) as usize >= nv)
            {
                return Err("bad stock face");
            }
            let mut out = (j as u32) << 21;
            if let Some(face) = list.get(row) {
                for (&v, shift) in face.iter().zip([0, 7, 14]) {
                    let v = v as usize;
                    if !(vi..vi + nv).contains(&v) {
                        return Err("face crosses stock cluster");
                    }
                    out |= ((v - vi) as u32) << shift;
                }
            }
            b[index..index + 4].copy_from_slice(&out.to_le_bytes());
        }
        vi += nv;
        ti += nt;
    }
    if (vi, ti) != (n, t) {
        return Err("incomplete cluster coverage");
    }
    Ok(())
}
/// A corner's place in the stock part's packed code: within its box and the code's range.
pub(super) fn code(b: &[u8], position: [f32; 3], s: Stock) -> R<u64> {
    let mut code = [0; 3];
    for a in 0..3 {
        let f = |j: usize| word(b, 96 + 4 * j).map(|x| f32::from_bits(x) as f64);
        let (lo, step) = (f(2 - a)?, f(6 - a)?);
        if !lo.is_finite() || !step.is_finite() || step < 0. {
            return Err("bad transform");
        }
        let v = position[a] as f64;
        let q = if step == 0. {
            if v != lo {
                return Err("flat axis");
            }
            0.
        } else {
            ((v - lo) / step).round()
        };
        let max = if a == 0 { 65535. } else { 16777215. };
        let back = lo + step * q;
        if !(0.0..=max).contains(&q) || back < s.low[a] as f64 || back > s.high[a] as f64 {
            return Err("outside encoded box");
        }
        code[a] = q as u64;
    }
    Ok(pack(code))
}
fn points(b: &mut [u8], p: &Part, s: Stock, n: usize) -> R<()> {
    let normal = (word(b, 8)? >> 7) as usize;
    for i in 0..n {
        let c = p.corners.get(i).unwrap_or(&p.corners[0]);
        let packed = code(b, c.position, s)?;
        let pos = 128 + i * 8;
        b[pos..pos + 8].copy_from_slice(&packed.to_le_bytes());
        let at = normal + 4 * i;
        let v = word(b, at)? & !0xfffff | oct(c.normal);
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    Ok(())
}
struct Entry {
    before: Vec<u8>,
    after: Vec<u8>,
    offered: AtomicUsize,
}
/// Corner halves written and not yet followed by their triangle half, per pair: a triangle half
/// is only ever written over corners of ours. Loads of one part on several threads each count.
#[derive(Default)]
struct Armed(Vec<AtomicUsize>);
impl Armed {
    fn add(&mut self) {
        self.0.push(AtomicUsize::new(0));
    }
    fn corners_written(&self, pair: usize) {
        self.0[pair].fetch_add(1, Relaxed);
    }
    /// One corner half of `pair` written before: used up.
    fn take(&self, pair: usize) -> bool {
        self.0[pair].fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok()
    }
}
#[derive(Default)]
pub(super) struct Swaps(Vec<Entry>, std::sync::atomic::AtomicBool, Armed);
impl Swaps {
    pub(super) fn disable(&self) {
        self.1.store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn add(&mut self, p: &Part, s: Stock, v: Vec<u8>, t: Vec<u8>) -> R<()> {
        if p.target != s.target {
            return Err("target changed");
        }
        let (n, _) = layout(&v)?;
        let mut new_v = v.clone();
        let mut new_t = t.clone();
        triangles(&mut new_t, n, p)?;
        rebound(&mut new_t, n, |i| p.corners.get(i).unwrap_or(&p.corners[0]).position)?;
        points(&mut new_v, p, s, n)?;
        for (before, after) in [(v, new_v), (t, new_t)] {
            self.0.push(Entry {
                before,
                after,
                offered: AtomicUsize::new(0),
            });
        }
        self.2.add();
        Ok(())
    }
    pub(super) fn status(&self) -> String {
        self.0
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .map(|(i, p)| {
                format!(
                    "pair {i} offered points={} triangles={}",
                    p[0].offered.load(Relaxed),
                    p[1].offered.load(Relaxed)
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}
impl Find for Swaps {
    fn wants(&self, len: usize) -> bool {
        self.0.iter().any(|x| x.before.len() == len)
    }
    fn find(&self, b: &[u8], writable: bool, _: &dyn Site) -> Found<'_> {
        // Capture already verified SHA-256. Compare every byte on each reload.
        if self.1.load(std::sync::atomic::Ordering::Acquire) {
            return Found::No;
        }
        let Some((i, e)) = self.0.iter().enumerate().find(|(_, e)| e.before.as_slice() == b) else {
            return Found::No;
        };
        if !writable {
            return Found::Refused;
        }
        let (pair, corners) = (i / 2, i % 2 == 0);
        if corners {
            self.2.corners_written(pair);
        } else if !self.2.take(pair) {
            // Its corners weren't ours this load: stock faces on stock corners.
            return Found::No;
        }
        e.offered.fetch_add(1, Relaxed);
        Found::Write(&e.after)
    }
}
/// One half (corners or triangles) of a listed stock part, fitted the first time the game loads it.
struct Half {
    key: super::format::Fingerprint,
    pair: usize,
    corners: bool,
    part: Part,
    stock: Stock,
    after: std::sync::OnceLock<Vec<u8>>,
    offered: AtomicUsize,
    /// Loads of this block seen, taken or not.
    seen: AtomicUsize,
    /// A model of a key of its own ([`super::keys`]): its blocks are those placed into this shape
    /// slot (kind, slot), never the template's own, which look the same.
    slot: Option<(u64, SlotRoute)>,
}
/// A part grown whole (`grow`), per pair: its clusters, then each half as first made.
#[derive(Default)]
struct Big {
    plan: Option<grow::Plan>,
    /// The corner half, its plan and its triangle half's block, built together.
    corners: std::sync::OnceLock<Option<(Grown, grow::Plan, Vec<u8>)>>,
    triangles: std::sync::OnceLock<Option<Grown>>,
    /// The stock triangle half with every face a point: for the one load whose grown corners
    /// went in and whose triangles then couldn't.
    collapsed: std::sync::OnceLock<Option<Vec<u8>>>,
    /// The same, handed out of place where the stock block can't be written.
    collapsed_out: std::sync::OnceLock<Option<Grown>>,
}
/// A part's triangles as corner positions.
pub(super) fn triangles_of(p: &Part) -> Vec<[[f32; 3]; 3]> {
    p.triangles
        .iter()
        .filter_map(|t| t.map(|i| p.corners.get(i as usize).map(|c| c.position)).into_iter().collect::<Option<Vec<_>>>()?.try_into().ok())
        .collect()
}

/// Swaps that need no capture: a block of a listed length is hashed, and on a match our shape is
/// fitted into a copy of it there and then. The corner half comes first and gives the triangle
/// half its corner count; a triangle half seen before its corners stays stock that time.
///
/// Where the part's table can take it, a part goes in grown instead, whatever its size: blocks of
/// its own, with clusters of its own (`grow`). Else it is fitted in place as before.
#[derive(Default)]
pub(super) struct Lazy {
    halves: Vec<Half>,
    corners: Vec<AtomicUsize>,
    armed: Armed,
    big: Vec<Big>,
    /// Corner halves gone in grown and not yet followed by their triangle half, per pair.
    armed_big: Armed,
    /// Grown corners whose triangle half then couldn't grow: stock faces over them that load.
    unmatched: AtomicUsize,
    /// Pairs whose faces didn't fit the stock layout: stock from then on.
    failed: Vec<std::sync::atomic::AtomicBool>,
    /// Per pair, why its corners last didn't go in grown ([`WHY`]), for the status.
    why: Vec<std::sync::atomic::AtomicU8>,
    off: std::sync::atomic::AtomicBool,
}
/// Why a corner half didn't grow, by code: what `models` status shows per pair.
const WHY: [&str; 8] = ["", "no plan", "unknown layout", "no table beside the block", "plan padding", "planes", "triangles", "in place too"];
/// An unbound keyed route never matches stock buffers. Bind it once, before
/// publishing the new engine key.
pub(super) type SlotRoute = std::sync::Arc<std::sync::OnceLock<(u8, u32)>>;

impl Lazy {
    pub(super) fn add(&mut self, p: &Part, s: Stock) -> R<()> {
        self.add_planned(p, s, grow::plan(p), None)
    }
    /// As [`Lazy::add`], with the part's plan made beforehand (off the game's thread).
    /// `slot`: the shape slot of a model of its own key, whose blocks alone are ours.
    pub(super) fn check_plan(p: &Part, s: Stock, plan: &R<grow::Plan>) -> R<()> {
        if p.target != s.target {
            return Err("target changed");
        }
        // A part over what a grown part can hold is over any stock part too: said, not kept.
        if let Err(e @ ("too many clusters for one part (at most 2048)" | "part too big: at most about 65,000 corners and triangles")) = plan {
            return Err(*e);
        }
        Ok(())
    }
    pub(super) fn add_planned(&mut self, p: &Part, s: Stock, plan: R<grow::Plan>, slot: Option<(u64, SlotRoute)>) -> R<()> {
        Self::check_plan(p, s, &plan)?;
        let pair = self.corners.len();
        self.corners.push(AtomicUsize::new(0));
        self.failed.push(false.into());
        self.why.push(0.into());
        self.armed.add();
        self.armed_big.add();
        self.big.push(Big { plan: plan.ok(), ..Big::default() });
        for (key, corners) in [(s.target.vertices, true), (s.target.indices, false)] {
            self.halves.push(Half {
                key,
                pair,
                corners,
                part: p.clone(),
                stock: s,
                after: std::sync::OnceLock::new(),
                offered: AtomicUsize::new(0),
                seen: AtomicUsize::new(0),
                slot: slot.clone(),
            });
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn staged_uv(&self, key: u64) -> Option<[f32; 2]> {
        let h = self.halves.iter().find(|h| h.slot.as_ref().is_some_and(|(k, _)| *k == key))?;
        h.part.corners.first()?.uv
    }
    pub(super) fn disable(&self) {
        self.off.store(true, std::sync::atomic::Ordering::Release);
    }
    pub(super) fn status(&self) -> String {
        self.halves
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let grown = self.big[i].triangles.get().and_then(Option::as_ref).map(|t| {
                    let [k, tr, n] = self.big[i].corners.get().and_then(Option::as_ref).map_or([0; 3], |(_, p, _)| p.counts());
                    format!(" grown {n} corners {tr} triangles {k} clusters ({} bytes)", t.len())
                });
                let why = WHY.get(self.why[i].load(Relaxed) as usize).copied().unwrap_or_default();
                format!(
                    "pair {i} seen {}/{} offered points={} triangles={}{}{}{}",
                    h[0].seen.load(Relaxed),
                    h[1].seen.load(Relaxed),
                    h[0].offered.load(Relaxed),
                    h[1].offered.load(Relaxed),
                    grown.unwrap_or_default(),
                    if why.is_empty() { String::new() } else { format!(" (not grown: {why})") },
                    if self.failed[i].load(Relaxed) { " (faces don't fit the stock part: left stock)" } else { "" }
                )
            })
            .chain((self.unmatched.load(Relaxed) > 0).then(|| format!("{} grown corners without their triangles", self.unmatched.load(Relaxed))))
            .chain({
                let blanked = super::hook::BLANKED.load(Relaxed);
                (blanked > 0).then(|| format!("{blanked} triangle halves refused over grown corners, drawn as nothing"))
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
    /// The shapes of the corner halves grown so far: what the game's boxes must hold.
    pub(super) fn shapes(&self) -> Vec<super::bounds::Shape> {
        self.shapes_for(None)
    }
    pub(super) fn shapes_for(&self, key: Option<u64>) -> Vec<super::bounds::Shape> {
        match key {
            None => (0..self.big.len()).filter_map(|i| self.grown_shape(i)).collect(),
            Some(key) => self.keyed_grown(Some(key)).into_iter().map(|(_, _, s)| s).collect(),
        }
    }
    /// The shape of pair `i`'s corner half, if it went in grown.
    fn grown_shape(&self, i: usize) -> Option<super::bounds::Shape> {
        let b = &self.big[i];
        let (g, _, _) = b.corners.get().and_then(Option::as_ref)?;
        let mut s = super::bounds::Shape::of(g.bytes())?;
        // Made with the part's plan, off the game's thread: nothing is built here.
        s.pieces = b.plan.as_ref().map(|p| p.pieces.clone()).unwrap_or_default();
        Some(s)
    }
    /// The pairs of models of their own keys (`key`, or every one) routed to their slot and not
    /// left stock, with their key and their part's [`grow::digest`] (none without a plan: such
    /// a part never grows).
    fn keyed_pairs(&self, key: Option<u64>) -> impl Iterator<Item = (usize, u64, u64)> + '_ {
        (0..self.big.len()).filter_map(move |i| {
            let (owner, route) = self.halves[i * 2].slot.as_ref()?;
            let digest = self.big[i].plan.as_ref()?.digest;
            (key.is_none_or(|k| k == *owner) && route.get().is_some() && !self.failed[i].load(Relaxed))
                .then_some((i, *owner, digest))
        })
    }
    /// The digests of `key`'s parts: what its shapes are, whether this finder saw them load or not.
    pub(super) fn keyed_digests(&self, key: u64) -> Vec<u64> {
        self.keyed_pairs(Some(key)).map(|(_, _, d)| d).collect()
    }
    /// The grown shapes of keyed parts (`key`, or every key) this finder saw load: (key, digest,
    /// shape).
    pub(super) fn keyed_grown(&self, key: Option<u64>) -> Vec<(u64, u64, super::bounds::Shape)> {
        self.keyed_pairs(key).filter_map(|(i, k, d)| Some((k, d, self.grown_shape(i)?))).collect()
    }
    /// The corner half grown, if the part's table holds the stock corner count and its planes.
    fn grown_corners(&self, h: &Half, b: &[u8], at: &dyn Site) -> Option<&Grown> {
        if self.failed[h.pair].load(Relaxed) {
            return None;
        }
        let big = &self.big[h.pair];
        let why = |code: u8| self.why[h.pair].store(code, Relaxed);
        let Some(plan) = big.plan.as_ref() else { why(1); return None };
        let Ok((n0, _)) = layout(b) else { why(2); return None };
        if at.corners(n0 as u32).is_none() {
            why(3);
            return None;
        }
        let got = big
            .corners
            .get_or_init(|| {
                let Ok(padded) = plan.padded(n0) else { why(4); return None };
                let Ok(block) = grow::corners(&padded, &h.part, b, h.stock) else { why(5); return None };
                let Ok(triangles) = grow::triangles(&padded, &h.part) else { why(6); return None };
                Some((Grown::new(block, GrownHalf::Corners { stock: n0 as u32 }), padded, triangles))
            })
            .as_ref()
            .map(|(g, _, _)| g);
        if got.is_some() {
            why(0);
        }
        got
    }
    /// The triangle half grown over grown corners, if the part's table has the stock counts.
    fn grown_triangles(&self, h: &Half, b: &[u8], at: &dyn Site) -> Option<&Grown> {
        let big = &self.big[h.pair];
        let (corners, plan, block) = big.corners.get()?.as_ref()?;
        let stock = [word(b, 0).ok()? ^ 0x8000_0000, word(b, 4).ok()?, word(b, 8).ok()?];
        if !(1..=2048).contains(&stock[0]) {
            return None;
        }
        let now = at.triangles()?;
        if now != Table::of(stock) && now != Table::of(plan.counts()) {
            return None;
        }
        big.triangles
            .get_or_init(|| {
                let grown = Grown::new(block.clone(), GrownHalf::Triangles { stock, new: plan.counts(), corners: corners.id(), corner_len: corners.len() });
                Some(match points_only(b) {
                    Some(blank) => grown.with_blank(blank),
                    None => grown,
                })
            })
            .as_ref()
    }
    fn fit(&self, h: &Half, b: &[u8]) -> Option<Vec<u8>> {
        let mut out = b.to_vec();
        if h.corners {
            let (n, _) = layout(b).ok()?;
            points(&mut out, &h.part, h.stock, n).ok()?;
            self.corners[h.pair].store(n, Relaxed);
        } else {
            let n = self.corners[h.pair].load(Relaxed);
            if n == 0 {
                return None;
            }
            if triangles(&mut out, n, &h.part).is_err() {
                // The corners already moved: rather nothing than stock faces stretched over them.
                // Stock from the next load on.
                self.failed[h.pair].store(true, Relaxed);
                let mut none = b.to_vec();
                collapsed(&mut none, n).ok()?;
                return Some(none);
            }
        }
        Some(out)
    }
}
fn prefer_slot<T: Copy>(mut matches: impl Iterator<Item = T> + Clone, slot: Option<(u8, u32)>, slot_of: impl Fn(T) -> Option<(u8, u32)>) -> Option<T> {
    slot.and_then(|s| matches.clone().find(|&h| slot_of(h) == Some(s)))
        .or_else(|| matches.find(|&h| slot_of(h).is_none()))
}

impl Find for Lazy {
    fn wants(&self, len: usize) -> bool {
        self.halves.iter().any(|h| h.key.len as usize == len)
    }
    fn find(&self, b: &[u8], writable: bool, at: &dyn Site) -> Found<'_> {
        if self.off.load(std::sync::atomic::Ordering::Acquire) {
            return Found::No;
        }
        let sha = super::watch::digest(b);
        // A slot's own model wins; else a stock part changed wherever it loads. The template of
        // keyed models stays stock outside their slots.
        let matches = self.halves.iter().filter(|h| h.key.len as usize == b.len() && h.key.sha256 == sha
            && h.slot.as_ref().is_none_or(|(_, route)| route.get().is_some()));
        let Some(h) = prefer_slot(matches, super::slots::loading(), |h| h.slot.as_ref().and_then(|(_, route)| route.get().copied())) else {
            return Found::No;
        };
        h.seen.fetch_add(1, Relaxed);
        // Grown: nothing is written over the stock block, the title copies ours.
        if h.corners {
            if let Some(g) = self.grown_corners(h, b, at) {
                self.armed_big.corners_written(h.pair);
                h.offered.fetch_add(1, Relaxed);
                return Found::Grow(g);
            }
        } else if self.armed_big.take(h.pair) {
            // Over grown corners only grown triangles; else the stock ones, which the table's
            // stock counts keep inside the (padded) grown corners.
            return match self.grown_triangles(h, b, at) {
                Some(g) => {
                    h.offered.fetch_add(1, Relaxed);
                    Found::Grow(g)
                }
                None => {
                    self.unmatched.fetch_add(1, Relaxed);
                    // Our corners went in on this thread and their triangles can't: stock faces
                    // would stretch over corners in another order. Every face a point for this
                    // load (if the block can be written), and the pair stock from now on.
                    let big = &self.big[h.pair];
                    let Some(corners) = big.corners.get().and_then(Option::as_ref).map(|(g, _, _)| g.id()).filter(|&c| at.grown() == c) else {
                        return Found::No;
                    };
                    self.failed[h.pair].store(true, Relaxed);
                    if writable {
                        return big.collapsed.get_or_init(|| points_only(b)).as_ref().map_or(Found::No, |n| Found::Write(n));
                    }
                    // Not writable: the title copies a blanked block of ours instead of its own.
                    big.collapsed_out
                        .get_or_init(|| points_only(b).map(|n| Grown::new(n, GrownHalf::Blank { corners })))
                        .as_ref()
                        .map_or(Found::No, Found::Grow)
                }
            };
        }
        if self.failed[h.pair].load(Relaxed) {
            return Found::No;
        }
        // Nothing fitted or counted for a block that won't be written.
        if !writable {
            return Found::Refused;
        }
        // A triangle half only over corners of ours written before it.
        if !h.corners && !self.armed.take(h.pair) {
            return Found::No;
        }
        let after = match h.after.get() {
            Some(a) => a,
            None => {
                // Collapsed faces of a failed pair are kept here too, but only this load gets
                // them: the check above sends every later one back stock.
                let Some(fitted) = self.fit(h, b) else {
                    if h.corners && self.why[h.pair].load(Relaxed) == 0 {
                        self.why[h.pair].store(7, Relaxed);
                    }
                    return Found::No;
                };
                h.after.get_or_init(|| fitted)
            }
        };
        if h.corners {
            self.armed.corners_written(h.pair);
        }
        h.offered.fetch_add(1, Relaxed);
        Found::Write(after)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use super::super::hook::Nowhere;
    /// What the hook would write, the block being writable.
    fn w<'a>(f: Found<'a>) -> Option<&'a [u8]> {
        match f {
            Found::Write(b) => Some(b),
            _ => None,
        }
    }
    #[test]
    fn vector() {
        assert_eq!(
            pack([0x1234, 0x56789a, 0xabcdef]).to_le_bytes(),
            [0x9a, 0xef, 0xcd, 0xab, 0x78, 0x56, 0x34, 0x12]
        );
        assert_eq!(oct([0., 0., 1.]), 0x80200);
        assert_eq!(oct([1., 0., 0.]), 0x803ff);
    }
    #[test]
    fn bounds_read_the_packed_corners() {
        let mut b = vec![0u8; 128 + 2 * 8];
        for (j, v) in [0.0f32, -0.5, -1.0, 0., 0.001, 0.002, 0.004].iter().enumerate() {
            b[96 + 4 * j..100 + 4 * j].copy_from_slice(&v.to_bits().to_le_bytes());
        }
        b[128..136].copy_from_slice(&pack([10, 20, 30]).to_le_bytes());
        b[136..144].copy_from_slice(&pack([500, 1000, 2000]).to_le_bytes());
        let (lo, hi) = bounds(&b, 2).unwrap();
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        assert!(near(lo, [-1.0 + 0.04, -0.5 + 0.04, 0.03]), "{lo:?}");
        assert!(near(hi, [-1.0 + 2.0, -0.5 + 2.0, 2.0]), "{hi:?}");
        assert!(bounds(&b, 3).is_none(), "more corners than the block holds");
    }
    #[test]
    fn reload() {
        let s = Swaps(
            vec![Entry {
                before: vec![1],
                after: vec![3],
                offered: AtomicUsize::new(0),
            }],
            false.into(),
            Armed(vec![AtomicUsize::new(0)]),
        );
        assert!(w(s.find(&[2], true, &Nowhere)).is_none());
        for _ in 0..2 {
            assert_eq!(w(s.find(&[1], true, &Nowhere)), Some(&[3u8][..]))
        }
    }

    fn pair() -> (Vec<u8>, Vec<u8>, Part, Stock) {
        let mut v = vec![0u8; 128 + 24 * 4];
        let put =
            |b: &mut [u8], at: usize, val: u32| b[at..at + 4].copy_from_slice(&val.to_le_bytes());
        for (i, (off, f)) in [
            (128, 0x42),
            (176, 0x26),
            (160, 0x21),
            (192, 0x28),
            (208, 0x28),
        ]
        .into_iter()
        .enumerate()
        {
            put(&mut v, 4 * i, off << 7 | f)
        }
        for i in 4..7 {
            put(&mut v, 96 + i * 4, 1f32.to_bits())
        }
        v[192..].fill(77);
        let mut t = vec![0; 44];
        for (at, x) in [(0, 0x80000001), (4, 2), (8, 4), (12, 3 | 128)] {
            put(&mut t, at, x)
        }
        for i in 0..4 {
            t[36 + i * 2] = i as u8
        }
        let target = Target {
            lod: 0,
            part: 0,
            vertices: Fingerprint {
                sha256: [1; 32],
                len: 224,
            },
            indices: Fingerprint {
                sha256: [2; 32],
                len: 44,
            },
        };
        let stock = Stock {
            target,
            low: [0.; 3],
            high: [1.; 3],
        };
        let p = Part {
            target,
            corners: [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]
                .map(|position| Corner {
                    position,
                    normal: [0., 0., 1.],
                    rgba: [0; 4],
                    uv: None,
                })
                .to_vec(),
            triangles: vec![[0, 1, 2]],
        };
        (v, t, p, stock)
    }

    #[test]
    fn complete_pair() {
        let (v, t, p, stock) = pair();
        let mut s = Swaps::default();
        assert!(s.add(&p, stock, v.clone(), t[..38].to_vec()).is_err());
        assert!(!s.wants(v.len()));
        s.add(&p, stock, v.clone(), t.clone()).unwrap();
        assert!(w(s.find(&t, true, &Nowhere)).is_none(), "triangles before their corners stay stock");
        assert_eq!(&w(s.find(&v, true, &Nowhere)).unwrap()[192..], &v[192..]);
        let b = w(s.find(&t, true, &Nowhere)).unwrap();
        assert_eq!(word(b, 28), Ok(128 | 2 << 14));
        assert_eq!(word(b, 32), Ok(0));
        assert_eq!(word(w(s.find(&v, true, &Nowhere)).unwrap(), 160).unwrap() & 0xfffff, 0x80200);
        assert!(w(s.find(&t, true, &Nowhere)).is_some());
        s.disable();
        assert!(w(s.find(&t, true, &Nowhere)).is_none());
    }

    #[test]
    fn exact_slot_wins_even_if_stock_was_first() {
        let halves = [None, Some((2, 6)), Some((1, 6))];
        assert_eq!(prefer_slot(halves.iter(), Some((1, 6)), |&s| s), Some(&Some((1, 6))));
        assert_eq!(prefer_slot(halves.iter(), Some((2, 7)), |&s| s), Some(&None));
        assert_eq!(prefer_slot(halves[1..].iter(), None, |&s| s), None);
    }

    #[test]
    fn lazy_fits_on_first_sight() {
        let (v, t, p, mut stock) = pair();
        let key = |b: &[u8]| Fingerprint { sha256: crate::own_models::watch::digest(b), len: b.len() as u32 };
        stock.target.vertices = key(&v);
        stock.target.indices = key(&t);
        let mut p = p;
        p.target = stock.target;
        let mut s = Lazy::default();
        s.add(&p, stock).unwrap();
        assert!(s.wants(v.len()) && s.wants(t.len()) && !s.wants(7));
        assert!(w(s.find(&t, true, &Nowhere)).is_none(), "triangles before their corners stay stock");
        assert_eq!(word(w(s.find(&v, true, &Nowhere)).unwrap(), 160).unwrap() & 0xfffff, 0x80200);
        let b = w(s.find(&t, true, &Nowhere)).unwrap();
        assert_eq!(word(b, 28), Ok(128 | 2 << 14));
        let mut other = v.clone();
        other[200] ^= 1;
        assert!(w(s.find(&other, true, &Nowhere)).is_none(), "same length, other bytes");
        assert!(s.status().contains("points=1 triangles=1"));
        s.disable();
        assert!(w(s.find(&v, true, &Nowhere)).is_none());
    }

    #[test]
    fn faces_that_dont_fit_collapse_once_then_stock() {
        let (v, mut t, p, mut stock) = pair();
        // Stock faces that draw something, so collapsing shows.
        t[28..32].copy_from_slice(&(1u32 | 2 << 7 | 3 << 14).to_le_bytes());
        let key = |b: &[u8]| Fingerprint { sha256: crate::own_models::watch::digest(b), len: b.len() as u32 };
        stock.target.vertices = key(&v);
        stock.target.indices = key(&t);
        let mut p = p;
        p.target = stock.target;
        p.triangles = vec![[0, 1, 5]]; // corner 5 is outside the stock cluster
        let mut s = Lazy::default();
        s.add(&p, stock).unwrap();
        assert!(w(s.find(&v, true, &Nowhere)).is_some(), "corners fit");
        let b = w(s.find(&t, true, &Nowhere)).expect("faces collapsed, not stock over moved corners");
        assert_eq!((word(b, 28), word(b, 32)), (Ok(0), Ok(0)));
        assert!(w(s.find(&v, true, &Nowhere)).is_none() && w(s.find(&t, true, &Nowhere)).is_none(), "stock from then on");
        assert!(s.status().contains("left stock"));
    }

    #[test]
    fn a_refused_half_never_leaves_the_other_alone() {
        let (v, t, p, mut stock) = pair();
        let key = |b: &[u8]| Fingerprint { sha256: crate::own_models::watch::digest(b), len: b.len() as u32 };
        stock.target.vertices = key(&v);
        stock.target.indices = key(&t);
        let mut p = p;
        p.target = stock.target;
        let mut s = Lazy::default();
        s.add(&p, stock).unwrap();
        // Corners can't be written this load: refused, and its triangles stay stock.
        assert!(matches!(s.find(&v, false, &Nowhere), Found::Refused));
        assert!(w(s.find(&t, true, &Nowhere)).is_none());
        // Next load both go; one triangle half per corner half written.
        assert!(w(s.find(&v, true, &Nowhere)).is_some());
        assert!(w(s.find(&t, true, &Nowhere)).is_some());
        assert!(w(s.find(&t, true, &Nowhere)).is_none(), "no corners of ours under these");
        // Two loads at once on two threads: both pairs complete.
        assert!(w(s.find(&v, true, &Nowhere)).is_some() && w(s.find(&v, true, &Nowhere)).is_some());
        assert!(w(s.find(&t, true, &Nowhere)).is_some() && w(s.find(&t, true, &Nowhere)).is_some());
        assert!(s.status().contains("points=3 triangles=3"), "{}", s.status());
    }
}
