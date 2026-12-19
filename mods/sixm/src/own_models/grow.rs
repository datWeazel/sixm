//! Parts of any size: whole blocks of our own, laid out as the title lays out its own, which the
//! title copies into memory it allocates and owns (`hook::Found::Grow`). Nothing here has to fit a
//! stock part's corner or triangle counts or its clusters: the part gets clusters of its own.
//!
//! The corner block keeps the stock header (its transform, so the same box) with three planes:
//! packed positions, octahedral normals and the surface word, which each corner takes from the
//! stock corner nearest to it; a stock part with two texture planes keeps them too, each corner
//! taking its nearest stock corner's. The triangle block is the stock form: a header of counts, one
//! 16-byte head per cluster (at most 126 corners and 76 triangles), a word per triangle with the
//! cluster in its top bits, then an identity remap.
#![forbid(unsafe_code)]
use super::format::Part;
use super::swaps::{code, layout, oct, word};
use std::collections::HashMap;

type R<T> = Result<T, &'static str>;

const CLUSTER_CORNERS: usize = 126;
const CLUSTER_TRIANGLES: usize = 76;
const MOST_CLUSTERS: usize = 2048;
/// Corner and triangle starts are 16-bit in a cluster's head, and so is the remap.
const MOST_START: usize = 65_535;
/// The most neighbours a growing cluster weighs at once: each step's work stays bounded.
const MOST_NEAR: usize = 256;
/// The most of a corner's triangles looked at past its taken ones when it joins a cluster: a
/// corner of thousands of triangles (a fan's middle) costs no more than an ordinary one.
const MOST_LOOKED: usize = 4 * MOST_NEAR;

/// A part cut into clusters: which part corner each slot is, and each cluster's triangles as
/// slots local to it. Made once from the part alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Plan {
    slots: Vec<u32>,
    /// Corners and triangles of each cluster, in order.
    clusters: Vec<(usize, usize)>,
    faces: Vec<[u8; 3]>,
    /// The part's collision boxes (lod 0 only, else none), made here with the plan, off the
    /// game's thread ([`super::collision::pieces`]).
    pub(super) pieces: std::sync::Arc<Vec<super::collision::Piece>>,
    /// The part it was made from, as a number ([`digest`]): a keyed model's grown shape is
    /// known again by it after its resource restarts ([`super::kept_shapes`]).
    pub(super) digest: u64,
}

impl Plan {
    /// Clusters, triangles and corners, as the title's table holds them.
    pub(super) fn counts(&self) -> [u32; 3] {
        [self.clusters.len() as u32, self.faces.len() as u32, self.slots.len() as u32]
    }

    fn close(&mut self, first_slot: usize, faces: usize) {
        if faces == 0 {
            return;
        }
        // Even, and at least four: as every stock cluster is.
        let fill = self.slots[first_slot];
        while self.slots.len() - first_slot < 4 || !(self.slots.len() - first_slot).is_multiple_of(2) {
            self.slots.push(fill);
        }
        self.clusters.push((self.slots.len() - first_slot, faces));
    }

    /// At least `corners` slots in all: clusters of copies of the first corner with one empty
    /// triangle each, so every slot is in a cluster. A grown block never has fewer corners than
    /// the stock one, which the title may still read with the stock counts.
    pub(super) fn padded(&self, corners: usize) -> R<Plan> {
        let mut p = self.clone();
        while p.slots.len() < corners {
            let first = p.slots.len();
            let take = (corners - first).clamp(4, CLUSTER_CORNERS);
            p.slots.extend(std::iter::repeat_n(p.slots[0], take));
            p.faces.push([0; 3]);
            p.close(first, 1);
        }
        p.check()?;
        Ok(p)
    }

    fn check(&self) -> R<()> {
        if self.clusters.is_empty() || self.clusters.len() > MOST_CLUSTERS {
            return Err("too many clusters for one part (at most 2048)");
        }
        let (mut vi, mut ti) = (0, 0);
        for &(nv, nt) in &self.clusters {
            if vi > MOST_START || ti > MOST_START {
                return Err("part too big: at most about 65,000 corners and triangles");
            }
            vi += nv;
            ti += nt;
        }
        if vi > MOST_START || (vi, ti) != (self.slots.len(), self.faces.len()) {
            return Err("part too big: at most about 65,000 corners and triangles");
        }
        Ok(())
    }
}

/// Cuts a part into clusters of at most 126 corners and 76 triangles. Each cluster grows from the
/// first triangle not yet taken through its neighbours, taking the one that adds fewest new
/// corners each time, so corners shared across clusters (which are repeated) stay few. With no
/// neighbour that fits, the next triangle in the part's order is taken.
pub(super) fn plan(p: &Part) -> R<Plan> {
    if p.triangles.is_empty() || p.corners.len() < 3 {
        return Err("a part needs corners and triangles");
    }
    if p.triangles.iter().flatten().any(|&i| i as usize >= p.corners.len()) {
        return Err("triangle references a missing corner");
    }
    // Over what any grown part holds: said before any work.
    if p.triangles.len() > MOST_START + CLUSTER_TRIANGLES {
        return Err("part too big: at most about 65,000 corners and triangles");
    }
    // The triangles at each corner.
    let mut at: Vec<Vec<u32>> = vec![Vec::new(); p.corners.len()];
    for (n, t) in p.triangles.iter().enumerate() {
        for &i in t {
            if at[i as usize].last() != Some(&(n as u32)) {
                at[i as usize].push(n as u32);
            }
        }
    }
    let mut taken = vec![false; p.triangles.len()];
    // Per corner: the cluster (its number + 1) it is in, and its slot there. Per triangle: the
    // cluster it was last queued for. No hashing, nothing queued twice for one cluster.
    let mut in_cluster = vec![0u32; p.corners.len()];
    let mut slot_of = vec![0u8; p.corners.len()];
    let mut queued = vec![0u32; p.triangles.len()];
    // Per corner: how many of its triangles from the start are taken (taken stays taken), so
    // none is looked at twice for that.
    let mut from = vec![0u32; p.corners.len()];
    let mut plan = Plan::default();
    let mut near: Vec<u32> = Vec::new();
    let mut seed = 0;
    let mut cluster = 0u32;
    loop {
        while seed < taken.len() && taken[seed] {
            seed += 1;
        }
        if seed == taken.len() {
            break;
        }
        cluster += 1;
        let first = plan.slots.len();
        let (mut faces, mut corners) = (0, 0usize);
        near.clear();
        let mut sum = [0f64; 3];
        let new_in = |in_cluster: &[u32], t: &[u32; 3]| {
            t.iter().enumerate().filter(|&(k, &i)| in_cluster[i as usize] != cluster && !t[..k].contains(&i)).count()
        };
        let mut next = Some(seed);
        while let Some(n) = next {
            let t = p.triangles[n];
            taken[n] = true;
            let mut face = [0u8; 3];
            for (f, &i) in face.iter_mut().zip(&t) {
                let i = i as usize;
                if in_cluster[i] != cluster {
                    in_cluster[i] = cluster;
                    slot_of[i] = (plan.slots.len() - first) as u8;
                    plan.slots.push(i as u32);
                    corners += 1;
                    let q = p.corners[i].position;
                    (0..3).for_each(|k| sum[k] += f64::from(q[k]));
                    let list = &at[i];
                    let mut c = from[i] as usize;
                    while c < list.len() && taken[list[c] as usize] {
                        c += 1;
                    }
                    from[i] = c as u32;
                    for &m in list[c..].iter().take(MOST_LOOKED) {
                        if near.len() >= MOST_NEAR {
                            break;
                        }
                        if !taken[m as usize] && queued[m as usize] != cluster {
                            queued[m as usize] = cluster;
                            near.push(m);
                        }
                    }
                }
                *f = slot_of[i];
            }
            plan.faces.push(face);
            faces += 1;
            if faces == CLUSTER_TRIANGLES {
                break;
            }
            // Room for the new corners and one more for an even count.
            let room = CLUSTER_CORNERS - 1 - corners;
            near.retain(|&m| !taken[m as usize]);
            // Fewest new corners, then nearest the cluster's middle: compact clusters, not strips.
            let mid = sum.map(|v| v / corners as f64);
            let away = |t: &[u32; 3]| {
                (0..3)
                    .map(|k| {
                        let c: f64 = t.iter().map(|&i| f64::from(p.corners[i as usize].position[k])).sum();
                        (c / 3. - mid[k]).powi(2)
                    })
                    .sum::<f64>()
            };
            next = near
                .iter()
                .map(|&m| (new_in(&in_cluster, &p.triangles[m as usize]), away(&p.triangles[m as usize]), m))
                .filter(|&(new, d, _)| new <= room && d.is_finite())
                .min_by(|a, b| (a.0, a.1, a.2).partial_cmp(&(b.0, b.1, b.2)).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(_, _, m)| m as usize);
            if next.is_none() {
                // The first free triangle: `seed` only moves on, past ones taken for good.
                while seed < taken.len() && taken[seed] {
                    seed += 1;
                }
                next = (seed < taken.len() && new_in(&in_cluster, &p.triangles[seed]) <= room).then_some(seed);
            }
        }
        plan.close(first, faces);
    }
    plan.check()?;
    if p.target.lod == 0 {
        plan.pieces = std::sync::Arc::new(super::collision::pieces(&super::swaps::triangles_of(p)));
    }
    plan.digest = digest(p);
    Ok(plan)
}

/// A part as a number: the same for the same part (its target, corners and faces), whichever
/// read of the resource made it. Its grown block is then the same too: made from the part and the
/// title's own stock block alone.
pub(super) fn digest(p: &Part) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    (p.target.lod, p.target.part, p.target.vertices, p.target.indices).hash(&mut h);
    p.corners.len().hash(&mut h);
    for c in &p.corners {
        for v in c.position.iter().chain(&c.normal) {
            v.to_bits().hash(&mut h);
        }
        c.rgba.hash(&mut h);
        c.uv.map(|[u, v]| (u.to_bits(), v.to_bits())).hash(&mut h);
    }
    p.triangles.hash(&mut h);
    h.finish()
}

/// The corner block for `plan` (padded already), made over the stock corner block: its header and
/// box, three planes, at least as long as the stock block.
pub(super) fn corners(plan: &Plan, p: &Part, stock: &[u8], s: super::format::Stock) -> R<Vec<u8>> {
    let (n0, formats) = layout(stock)?;
    // Corners, normals and surface; or those and two texture planes (4 bytes a corner each),
    // which each corner of ours takes from the stock corner nearest it, as it does its surface.
    let textured = match formats {
        [0x42, 0x26, 0x21, 0, 0] => false,
        [0x42, 0x26, 0x21, 0x28, 0x28] => true,
        _ => return Err("the stock part has planes a grown part can't take"),
    };
    if !textured && p.corners.iter().any(|c| c.uv.is_some()) {
        return Err("textured corners require both stock UV planes");
    }
    let n = plan.slots.len();
    if n < n0 {
        return Err("fewer corners than the stock part");
    }
    let (stock_normals, stock_surface) = ((word(stock, 8)? >> 7) as usize, (word(stock, 4)? >> 7) as usize);
    let stock_word = |plane: usize, i: usize| word(stock, plane + 4 * i);
    let mut out = stock[..128].to_vec();
    let d = |at: usize, format: u32| ((at as u32) << 7) | format;
    let (t3, t4) = if textured { (d(128 + 16 * n, 0x28), d(128 + 20 * n, 0x28)) } else { (0, 0) };
    for (k, w) in [d(128, 0x42), d(128 + 12 * n, 0x26), d(128 + 8 * n, 0x21), t3, t4, 0, 0, 0].into_iter().enumerate() {
        out[4 * k..4 * k + 4].copy_from_slice(&w.to_le_bytes());
    }
    // The stock box and transform when every corner fits them, else a transform of our own over
    // the part's own box: then the shape may be larger than the stock one.
    let used = || plan.slots.iter().map(|&i| p.corners[i as usize].position);
    let own = if used().all(|v| code(stock, v, s).is_ok()) {
        s
    } else {
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in used() {
            for a in 0..3 {
                low[a] = low[a].min(v[a]);
                high[a] = high[a].max(v[a]);
            }
        }
        for a in 0..3 {
            let most = if a == 0 { 65535. } else { 16_777_215. };
            let step = ((high[a] - low[a]) / most).max(1e-7) * 1.0001;
            out[96 + 4 * (2 - a)..100 + 4 * (2 - a)].copy_from_slice(&low[a].to_bits().to_le_bytes());
            out[96 + 4 * (6 - a)..100 + 4 * (6 - a)].copy_from_slice(&step.to_bits().to_le_bytes());
            high[a] = low[a] + step * most;
        }
        super::format::Stock { low, high, ..s }
    };
    // Where the stock corners are, for the surface each of ours takes.
    let stock_at: Vec<[f32; 3]> = {
        let f = |j: usize| word(stock, 96 + 4 * j).map(f32::from_bits).unwrap_or(0.);
        (0..n0)
            .map(|i| {
                let u = u64::from_le_bytes(stock[128 + 8 * i..136 + 8 * i].try_into().unwrap_or_default());
                let q = [(u >> 48) as f32, (((u >> 32) & 0xffff) << 8 | (u & 255)) as f32, ((u >> 8) & 0xff_ffff) as f32];
                [0, 1, 2].map(|a| f(2 - a) + f(6 - a) * q[a])
            })
            .collect()
    };
    // Both searches through a grid: a few cells' work for each corner however many the stock
    // part has, on the loader's thread.
    let by_place = Grid::new(stock_at.clone());
    let by_facing = Grid::new(
        (0..n0)
            .map(|j| {
                let w = stock_word(stock_normals, j).unwrap_or(0);
                [(w & 1023) as f32, (w >> 10 & 1023) as f32]
            })
            .collect(),
    );
    let (stock_t3, stock_t4) = if textured { ((word(stock, 12)? >> 7) as usize, (word(stock, 16)? >> 7) as usize) } else { (0, 0) };
    out.resize(128 + if textured { 24 } else { 16 } * n, 0);
    // Each part corner once: its code, normal word and surface word, and its stock corner's
    // texture words.
    let mut done: HashMap<u32, (u64, u32, u32, usize)> = HashMap::new();
    for (slot, &i) in plan.slots.iter().enumerate() {
        let (packed, normal, surface, closest) = match done.get(&i) {
            Some(&v) => v,
            None => {
                let c = &p.corners[i as usize];
                let packed = code(&out, c.position, own)?;
                let o = oct(c.normal);
                // The top bits of a normal word go with the normal: those of the stock corner
                // facing most nearly the same way.
                let facing = by_facing.nearest([(o & 1023) as f32, (o >> 10 & 1023) as f32], Metric::Steps);
                let closest = by_place.nearest(c.position, Metric::Squared);
                let v = (packed, stock_word(stock_normals, facing)? & !0xfffff | o, stock_word(stock_surface, closest)?, closest);
                done.insert(i, v);
                v
            }
        };
        out[128 + 8 * slot..136 + 8 * slot].copy_from_slice(&packed.to_le_bytes());
        let (nw, sw) = (128 + 8 * n + 4 * slot, 128 + 12 * n + 4 * slot);
        out[nw..nw + 4].copy_from_slice(&normal.to_le_bytes());
        out[sw..sw + 4].copy_from_slice(&surface.to_le_bytes());
        if textured {
            for (k, plane) in [stock_t3, stock_t4].into_iter().enumerate() {
                let at = 128 + (16 + 4 * k) * n + 4 * slot;
                let word = match p.corners[i as usize].uv {
                    Some(uv) => sixm_script::model_picture::uv_word(uv),
                    None => stock_word(plane, closest)?,
                };
                out[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
    }
    if out.len() < stock.len() {
        out.resize(stock.len(), 0);
    }
    Ok(out)
}

/// The triangle block for `plan`, with the stock part's cluster flags and bounds words.
/// How [`Grid::nearest`] measures: squared straight distance, or the sum of steps on each axis.
#[derive(Clone, Copy)]
enum Metric {
    Squared,
    Steps,
}

/// Fixed points in cells, for the nearest one to any point: what a search of every point gives
/// (the first of equals), looking only at the cells that can hold it.
struct Grid<const D: usize> {
    points: Vec<[f32; D]>,
    low: [f32; D],
    cell: f32,
    dims: [usize; D],
    cells: Vec<Vec<u32>>,
}

impl<const D: usize> Grid<D> {
    fn new(points: Vec<[f32; D]>) -> Self {
        let (mut low, mut high) = ([f32::MAX; D], [f32::MIN; D]);
        for p in &points {
            for a in 0..D {
                low[a] = low[a].min(p[a]);
                high[a] = high[a].max(p[a]);
            }
        }
        if points.is_empty() {
            (low, high) = ([0.; D], [0.; D]);
        }
        let side = (0..D).map(|a| high[a] - low[a]).fold(0f32, f32::max);
        let per = (points.len() as f32).powf(1. / D as f32).ceil().clamp(1., 64.);
        let cell = (side / per).max(1e-6);
        // At most 65 cells an axis: every point lies in its own cell.
        let dims: [usize; D] = std::array::from_fn(|a| ((high[a] - low[a]) / cell) as usize + 1);
        let mut grid = Grid { cells: vec![Vec::new(); dims.iter().product()], points, low, cell, dims };
        for i in 0..grid.points.len() {
            let at = grid.at(grid.cell_of(grid.points[i]).map(|c| c.clamp(0, i64::MAX) as usize));
            grid.cells[at].push(i as u32);
        }
        grid
    }
    fn cell_of(&self, p: [f32; D]) -> [i64; D] {
        let mut c = [0i64; D];
        for a in 0..D {
            // A point outside the grid goes in the nearest edge cell: every cell r rings out is
            // still at least r - 1 whole cells away from it.
            c[a] = (((p[a] - self.low[a]) / self.cell).floor().clamp(0., 1e9) as i64).min(self.dims[a] as i64 - 1);
        }
        c
    }
    fn at(&self, c: [usize; D]) -> usize {
        (0..D).rev().fold(0, |i, a| i * self.dims[a] + c[a].min(self.dims[a] - 1))
    }
    /// The index of the nearest point (0 with none).
    fn nearest(&self, q: [f32; D], metric: Metric) -> usize {
        let d = |p: &[f32; D]| match metric {
            Metric::Squared => (0..D).map(|a| (p[a] - q[a]).powi(2)).sum::<f32>(),
            Metric::Steps => (0..D).map(|a| (p[a] - q[a]).abs()).sum::<f32>(),
        };
        let centre = self.cell_of(q);
        let reach = (0..D).map(|a| centre[a].abs().max((self.dims[a] as i64 - 1 - centre[a]).abs())).max().unwrap_or(0);
        let mut best: Option<(f32, u32)> = None;
        for r in 0..=reach {
            // Every cell at ring distance r from the centre, within the grid.
            let lo: [i64; D] = std::array::from_fn(|a| (centre[a] - r).max(0));
            let hi: [i64; D] = std::array::from_fn(|a| (centre[a] + r).min(self.dims[a] as i64 - 1));
            let mut c = lo;
            if (0..D).all(|a| lo[a] <= hi[a]) {
                loop {
                    if (0..D).any(|a| (c[a] - centre[a]).abs() == r) {
                        for &i in &self.cells[self.at(c.map(|v| v as usize))] {
                            let v = d(&self.points[i as usize]);
                            if best.is_none_or(|(bd, bi)| v < bd || (v == bd && i < bi)) {
                                best = Some((v, i));
                            }
                        }
                    }
                    let mut a = 0;
                    while a < D {
                        c[a] += 1;
                        if c[a] <= hi[a] {
                            break;
                        }
                        c[a] = lo[a];
                        a += 1;
                    }
                    if a == D {
                        break;
                    }
                }
            }
            // Cells further out are at least r whole cells away: none of their points is as near.
            if let Some((bd, _)) = best {
                let gap = r as f32 * self.cell;
                let bound = match metric {
                    Metric::Squared => gap * gap,
                    Metric::Steps => gap,
                };
                if bd < bound {
                    break;
                }
            }
        }
        best.map_or(0, |(_, i)| i as usize)
    }
}

/// Built with the corner half, before that goes in: the pair goes in whole or not at all.
pub(super) fn triangles(plan: &Plan, part: &Part) -> R<Vec<u8>> {
    let at = |slot: usize| plan.slots.get(slot).and_then(|&i| part.corners.get(i as usize)).map_or([0.; 3], |c| c.position);
    let [k, t, n] = plan.counts();
    let mut out = Vec::with_capacity(12 + 16 * k as usize + 4 * t as usize + 2 * n as usize + 2);
    for w in [0x8000_0000 | k, t, n] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    let (mut vi, mut ti) = (0usize, 0usize);
    for &(nv, nt) in &plan.clusters {
        let [radius, b0, b1] = cluster_bounds((vi..vi + nv).map(at));
        for w in [radius | ((nt as u32 - 1) << 7) | (nv as u32 - 1), (vi | ti << 16) as u32, b0, b1] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        vi += nv;
        ti += nt;
    }
    let mut cluster = 0;
    let mut left = plan.clusters[0].1;
    for f in &plan.faces {
        while left == 0 {
            cluster += 1;
            left = plan.clusters[cluster].1;
        }
        left -= 1;
        let w = (cluster as u32) << 21 | u32::from(f[2]) << 14 | u32::from(f[1]) << 7 | u32::from(f[0]);
        out.extend_from_slice(&w.to_le_bytes());
    }
    for i in 0..n as u16 {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.resize(out.len().next_multiple_of(4), 0);
    Ok(out)
}

/// A cluster's culling record, as the game keeps it in words 0, 2 and 3 of the cluster (read off
/// 1329 stock clusters): word 0 bits 16..31 the radius in metres as a half float; word 2 bits
/// 0..11 z, 12..23 y and 28..30 a scale e; word 3 bits 0..11 x and 12..31 more culling data,
/// written 0. The centre is (field - 2048) x 2^e / 16 on each axis.
///
/// Our clusters are drawn by the title's cluster cull only if the sphere also holds the part's
/// origin: a tight sphere about the corners hid every cluster away from it, though the decoded
/// sphere held them (measured live on a part grown past the stock box, 2026-12-18). So the sphere
/// sits on the origin (every field 2048, whatever the scale) and reaches the farthest point: a
/// part may pass the cull with more clusters than it draws, never fewer.
pub(super) fn cluster_bounds(points: impl Iterator<Item = [f32; 3]>) -> [u32; 3] {
    let far = points.map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt()).fold(0f32, f32::max);
    [half_up(far * 1.001 + 0.001) << 16, 2048 | 2048 << 12, 2048]
}

/// A half float at least `v` (v >= 0): the largest one for anything beyond.
fn half_up(v: f32) -> u32 {
    if v.is_nan() || v > 65504. {
        return 0x7BFF;
    }
    let bits = v.max(1. / 16384.).to_bits();
    let mut exponent = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    let mut mantissa = (bits & 0x7F_FFFF) >> 13;
    if bits & 0x1FFF != 0 {
        mantissa += 1;
        if mantissa == 1024 {
            mantissa = 0;
            exponent += 1;
        }
    }
    if exponent > 30 { 0x7BFF } else { (exponent as u32) << 10 | mantissa }
}

#[cfg(test)]
mod tests {
    use super::super::format::{Corner, Fingerprint, Stock, Target};
    use super::super::hook::{Find, Found, Site, Table};
    use super::super::swaps::{Lazy, bounds, faces, header};
    use super::*;

    /// A stock corner block of `n` corners in the box 0..1 (code steps of 1/1000), three planes.
    fn stock_corners(n: usize) -> Vec<u8> {
        let mut b = vec![0u8; 128 + 16 * n];
        let d = |at: usize, f: u32| ((at as u32) << 7) | f;
        for (k, w) in [d(128, 0x42), d(128 + 12 * n, 0x26), d(128 + 8 * n, 0x21)].into_iter().enumerate() {
            b[4 * k..4 * k + 4].copy_from_slice(&w.to_le_bytes());
        }
        for j in 0..3 {
            b[96 + 4 * j..100 + 4 * j].copy_from_slice(&0f32.to_bits().to_le_bytes());
            b[112 + 4 * j..116 + 4 * j].copy_from_slice(&0.001f32.to_bits().to_le_bytes());
        }
        for i in 0..n {
            b[128 + 8 * n + 4 * i..132 + 8 * n + 4 * i].copy_from_slice(&0x9000_0000u32.to_le_bytes());
            b[128 + 12 * n + 4 * i..132 + 12 * n + 4 * i].copy_from_slice(&(0xff00_ffffu32 | (i as u32 % 2) << 16).to_le_bytes());
        }
        b
    }
    /// As [`stock_corners`] with two texture planes, corner `i` at x = i/(n-1) and texture
    /// words of its own.
    fn textured_stock(n: usize) -> Vec<u8> {
        let mut b = vec![0u8; 128 + 24 * n];
        let d = |at: usize, f: u32| ((at as u32) << 7) | f;
        for (k, w) in [d(128, 0x42), d(128 + 12 * n, 0x26), d(128 + 8 * n, 0x21), d(128 + 16 * n, 0x28), d(128 + 20 * n, 0x28)]
            .into_iter()
            .enumerate()
        {
            b[4 * k..4 * k + 4].copy_from_slice(&w.to_le_bytes());
        }
        for j in 0..3 {
            b[96 + 4 * j..100 + 4 * j].copy_from_slice(&0f32.to_bits().to_le_bytes());
            b[112 + 4 * j..116 + 4 * j].copy_from_slice(&0.001f32.to_bits().to_le_bytes());
        }
        let put = |b: &mut Vec<u8>, at: usize, w: u32| b[at..at + 4].copy_from_slice(&w.to_le_bytes());
        for i in 0..n {
            let steps = (i * 1000 / (n - 1)) as u64;
            b[128 + 8 * i..136 + 8 * i].copy_from_slice(&(steps << 48).to_le_bytes());
            put(&mut b, 128 + 8 * n + 4 * i, 0x9000_0000);
            put(&mut b, 128 + 12 * n + 4 * i, 0xff00_ffff);
            put(&mut b, 128 + 16 * n + 4 * i, 0x3000_0000 | i as u32);
            put(&mut b, 128 + 20 * n + 4 * i, 0x4000_0000 | i as u32);
        }
        b
    }

    #[test]
    fn a_part_with_texture_planes_grows_and_keeps_its_nearest_texture() {
        let n = 8;
        let stock = textured_stock(n);
        let p = grid(10);
        let plan = plan(&p).unwrap();
        let out = corners(&plan, &p, &stock, box_stock()).unwrap();
        let m = plan.slots.len();
        assert!(m > n);
        assert_eq!(layout(&out).unwrap(), (m, [0x42, 0x26, 0x21, 0x28, 0x28]));
        let xs: Vec<f32> = (0..n).map(|i| 0.001 * (i * 1000 / (n - 1)) as f32).collect();
        for (slot, &c) in plan.slots.iter().enumerate() {
            let x = p.corners[c as usize].position[0];
            let near = (0..n).fold(0, |b, j| if (xs[j] - x).abs() < (xs[b] - x).abs() { j } else { b }) as u32;
            assert_eq!(word(&out, 128 + 16 * m + 4 * slot).unwrap(), 0x3000_0000 | near, "slot {slot}");
            assert_eq!(word(&out, 128 + 20 * m + 4 * slot).unwrap(), 0x4000_0000 | near, "slot {slot}");
        }
        // Texture planes of another kind: refused, the part stays stock.
        let mut other = stock.clone();
        other[12..16].copy_from_slice(&(((128 + 16 * n as u32) << 7) | 0x42).to_le_bytes());
        assert!(corners(&plan, &p, &other, box_stock()).is_err());
    }

    #[test]
    fn proved_uv_planes_use_our_corners_not_the_stock_words() {
        let mut part = grid(10);
        for c in &mut part.corners {
            c.uv = Some([0.5, 1.]);
        }
        let plan = plan(&part).unwrap();
        let n = plan.slots.len();
        let out = corners(&plan, &part, &textured_stock(8), box_stock()).unwrap();
        for i in 0..n {
            assert_eq!(word(&out, 128 + 16 * n + 4 * i), Ok(0x2000_1000));
            assert_eq!(word(&out, 128 + 20 * n + 4 * i), Ok(0x2000_1000));
        }
        assert!(corners(&plan, &part, &stock_corners(8), box_stock()).is_err());
    }

    fn stock_triangles(n: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for w in [0x8000_0001u32, 1, n, 0x1234_0000 | 3, 0, 0xAAAA, 0xBBBB, 0x0002_0100] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        for i in 0..n as u16 {
            b.extend_from_slice(&i.to_le_bytes());
        }
        b
    }
    fn box_stock() -> Stock {
        let fp = Fingerprint { sha256: [0; 32], len: 1 };
        Stock { target: Target { lod: 0, part: 0, vertices: fp, indices: fp }, low: [0.; 3], high: [1.001; 3] }
    }
    /// A grid of `w` by `w` squares: many more corners and triangles than any one cluster holds.
    fn grid(w: usize) -> Part {
        let s = box_stock();
        let at = |i: usize, j: usize| (i * (w + 1) + j) as u32;
        let mut corners = Vec::new();
        for i in 0..=w {
            for j in 0..=w {
                corners.push(Corner { position: [i as f32 / w as f32, j as f32 / w as f32, 0.5], normal: [0., 0., 1.], rgba: [255; 4], uv: None });
            }
        }
        let mut triangles = Vec::new();
        for i in 0..w {
            for j in 0..w {
                triangles.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
                triangles.push([at(i + 1, j + 1), at(i, j + 1), at(i, j)]);
            }
        }
        Part { target: s.target, corners, triangles }
    }

    #[test]
    fn clusters_hold_their_limits_and_every_triangle() {
        let p = grid(60);
        let plan = plan(&p).unwrap();
        assert!(plan.clusters.len() > 1);
        for &(nv, nt) in &plan.clusters {
            assert!((4..=126).contains(&nv) && nv % 2 == 0 && (1..=76).contains(&nt));
        }
        // Each triangle, read back through its cluster, is one of the part's own, each once.
        let (mut vi, mut ti) = (0, 0);
        let mut back = Vec::new();
        for &(nv, nt) in &plan.clusters {
            for f in &plan.faces[ti..ti + nt] {
                assert!(f.iter().all(|&l| (l as usize) < nv));
                back.push(f.map(|l| plan.slots[vi + l as usize]));
            }
            vi += nv;
            ti += nt;
        }
        let mut own = p.triangles.clone();
        back.sort_unstable();
        own.sort_unstable();
        assert_eq!(back, own);
        assert_eq!(plan.counts(), [plan.clusters.len() as u32, 7200, plan.slots.len() as u32]);
    }

    #[test]
    fn a_fan_of_sixty_thousand_triangles_on_one_corner_plans_whole() {
        // One corner in every triangle: its list is looked at past its taken triangles once, and
        // at most MOST_LOOKED of the rest per cluster, never all 60,000 again.
        let n = 60_000u32;
        let mut corners = vec![Corner { position: [0., 0., 0.5], normal: [0., 0., 1.], rgba: [255; 4], uv: None }];
        for i in 0..=n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            corners.push(Corner { position: [a.cos(), a.sin(), 0.5], normal: [0., 0., 1.], rgba: [255; 4], uv: None });
        }
        let triangles: Vec<[u32; 3]> = (1..=n).map(|i| [0, i, i + 1]).collect();
        let p = Part { target: box_stock().target, corners, triangles };
        let t = std::time::Instant::now();
        let plan = plan(&p).unwrap();
        let took = t.elapsed();
        let (mut vi, mut ti, mut back) = (0, 0, Vec::new());
        for &(nv, nt) in &plan.clusters {
            assert!((4..=126).contains(&nv) && (1..=76).contains(&nt));
            back.extend(plan.faces[ti..ti + nt].iter().map(|f| f.map(|l| plan.slots[vi + l as usize])));
            vi += nv;
            ti += nt;
        }
        let mut own = p.triangles.clone();
        back.sort_unstable();
        own.sort_unstable();
        assert_eq!(back, own, "every triangle once");
        assert!(took.as_secs() < 60, "planning took {took:?} (the old quadratic walk took minutes; slow CI runners take ~25 s)");
    }

    #[test]
    fn blocks_read_back_as_the_title_reads_them() {
        let p = grid(60);
        let s = box_stock();
        let (sc, st) = (stock_corners(142), stock_triangles(142));
        let plan = plan(&p).unwrap().padded(142).unwrap();
        let c = corners(&plan, &p, &sc, s).unwrap();
        let (n, _) = layout(&c).unwrap();
        assert_eq!(n, plan.slots.len());
        let (low, high) = bounds(&c, n).unwrap();
        assert!(low.iter().zip(high).all(|(l, h)| (0.0..=1.0).contains(l) && (0.0..=1.0001).contains(&h)));
        // Normals keep the stock top bits; surfaces come from stock corners.
        let w = |at: usize| word(&c, at).unwrap();
        assert_eq!(w(128 + 8 * n) >> 20, 0x900);
        assert!(w(128 + 12 * n) & 0xff00_ffff == 0xff00_ffff);

        let t = triangles(&plan, &p).unwrap();
        let _ = &st;
        assert_eq!(header(&t, n).unwrap(), (plan.clusters.len(), 7200));
        // Every cluster's own sphere holds its corners, with no facing cone.
        let mut vi = 0;
        for (j, &(nv, _)) in plan.clusters.iter().enumerate() {
            let r = |i: usize| word(&t, 12 + 16 * j + 4 * i).unwrap();
            let (centre, radius) = sphere([r(0), r(2), r(3)]);
            assert_eq!(r(3) >> 12, 0);
            for s in &plan.slots[vi..vi + nv] {
                let c = p.corners[*s as usize].position;
                assert!((0..3).map(|a| (c[a] - centre[a]).powi(2)).sum::<f32>().sqrt() <= radius);
            }
            vi += nv;
        }
        // The stock reader takes the block whole: every triangle in its cluster's range, every
        // corner in a cluster, identity remap. Written again with the same faces, it is unchanged.
        let global: Vec<[u32; 3]> = {
            let (mut out, mut vi) = (Vec::new(), 0);
            let mut ti = 0;
            for &(nv, nt) in &plan.clusters {
                out.extend(plan.faces[ti..ti + nt].iter().map(|f| f.map(|l| (vi + l as usize) as u32)));
                vi += nv;
                ti += nt;
            }
            out
        };
        let mut again = t.clone();
        faces(&mut again, n, &global).unwrap();
        assert_eq!(again, t);
    }

    /// The sphere a cluster record holds, as the game reads it.
    fn sphere([w0, b0, b1]: [u32; 3]) -> ([f32; 3], f32) {
        let scale = (1 << ((b0 >> 28) & 7)) as f32 / 16.;
        let f = |v: u32| ((v & 0xFFF) as f32 - 2048.) * scale;
        let h = w0 >> 16;
        let radius = f32::from_bits((((h >> 10) & 31) + 112) << 23 | (h & 1023) << 13);
        ([f(b1), f(b0 >> 12), f(b0)], radius)
    }

    #[test]
    fn cluster_spheres_hold_their_points_and_the_origin() {
        // A stock record read back: 0x4518 is 5.09 m, centre (2.31, -7.5, -8.63) at scale 0.
        let (c, r) = sphere([0x4518_0000, 0x0078_8776, 0x79e8_4825]);
        assert!((r - 5.094).abs() < 0.01 && (c[0] - 2.3125).abs() < 1e-6 && (c[1] + 7.5).abs() < 1e-6 && (c[2] + 8.625).abs() < 1e-6);
        for points in [
            vec![[0.1, 0.2, 0.3]],
            vec![[-1., -1., 0.], [1., 1., 4.55]],
            vec![[400., -300., 2.], [410., -290., 60.], [405., -295., 30.]],
            vec![[-990., 0., 0.], [-980., 5., 1.]],
        ] {
            let w = cluster_bounds(points.iter().copied());
            let (centre, radius) = sphere(w);
            assert_eq!(w[2] >> 12, 0);
            for p in &points {
                assert!((0..3).map(|a| (p[a] - centre[a]).powi(2)).sum::<f32>().sqrt() <= radius, "{p:?} {centre:?} {radius}");
            }
            // On the origin, and not much larger than the farthest point.
            assert_eq!(centre, [0.; 3]);
            let far = points.iter().map(|p| (0..3).map(|a| p[a].powi(2)).sum::<f32>().sqrt()).fold(0f32, f32::max);
            assert!(radius <= far * 1.01 + 0.01, "{radius} {far}");
        }
        assert_eq!(half_up(0.), 0x0400);
        assert_eq!(half_up(1.), 0x3C00);
        assert_eq!(half_up(1.0001), 0x3C01);
        assert_eq!(half_up(1e9), 0x7BFF);
    }

    #[test]
    fn the_grid_finds_what_a_search_of_every_point_finds() {
        let mut seed = 0x1234_5678u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as f32 / (1u64 << 31) as f32
        };
        for n in [1usize, 2, 7, 81, 500] {
            // Clumped points with repeats, so equals happen.
            let pts: Vec<[f32; 3]> = (0..n).map(|_| [(next() * 8.).round() / 4., next() * 0.5, (next() * 4.).round()]).collect();
            let g = Grid::new(pts.clone());
            let flat: Vec<[f32; 2]> = pts.iter().map(|p| [(p[0] * 100.).round(), (p[2] * 100.).round()]).collect();
            let g2 = Grid::new(flat.clone());
            for _ in 0..300 {
                let q = [next() * 6. - 2., next() * 3. - 1., next() * 9. - 2.];
                let brute = (0..n).min_by(|&x, &y| {
                    let d = |j: usize| (0..3).map(|a| (pts[j][a] - q[a]).powi(2)).sum::<f32>();
                    d(x).total_cmp(&d(y))
                });
                assert_eq!(Some(g.nearest(q, Metric::Squared)), brute, "{n} {q:?}");
                let q2 = [(q[0] * 100.).round(), (q[2] * 100.).round()];
                let brute2 = (0..n).min_by(|&x, &y| {
                    let d = |j: usize| (flat[j][0] - q2[0]).abs() + (flat[j][1] - q2[1]).abs();
                    d(x).total_cmp(&d(y))
                });
                assert_eq!(Some(g2.nearest(q2, Metric::Steps)), brute2, "{n} {q2:?}");
            }
        }
        assert_eq!(Grid::<3>::new(Vec::new()).nearest([1.; 3], Metric::Squared), 0);
    }

    #[test]
    fn small_parts_are_padded_to_the_stock_count() {
        let mut p = grid(1);
        p.triangles.truncate(1);
        let plan = plan(&p).unwrap();
        assert_eq!(plan.clusters, vec![(4, 1)]);
        let big = plan.padded(300).unwrap();
        assert!(big.slots.len() >= 300 && big.clusters.iter().all(|&(nv, nt)| nv <= 126 && nt >= 1));
        let c = corners(&big, &p, &stock_corners(300), box_stock()).unwrap();
        assert!(c.len() >= stock_corners(300).len());
    }

    /// A part's table, as the hook would read it, and the grown corners this thread put in.
    struct Fake(std::sync::Mutex<Option<Table>>, std::sync::atomic::AtomicUsize);
    impl Site for Fake {
        fn corners(&self, stock: u32) -> Option<Table> {
            self.triangles().filter(|t| t.corners == stock)
        }
        fn triangles(&self) -> Option<Table> {
            *self.0.lock().unwrap()
        }
        fn grown(&self) -> usize {
            self.1.load(std::sync::atomic::Ordering::Relaxed)
        }
    }
    fn fake(t: Option<Table>) -> Fake {
        Fake(t.into(), 0.into())
    }

    #[test]
    fn a_larger_part_goes_in_grown_through_the_finder() {
        let (sc, st) = (stock_corners(142), stock_triangles(142));
        let key = |b: &[u8]| Fingerprint { sha256: super::super::watch::digest(b), len: b.len() as u32 };
        let mut s = box_stock();
        s.target.vertices = key(&sc);
        s.target.indices = key(&st);
        let mut p = grid(60);
        p.target = s.target;
        let mut lazy = Lazy::default();
        lazy.add(&p, s).unwrap();
        let stock = fake(Some(Table::of([1, 1, 142])));
        let grown = |f: Found<'_>| match f {
            Found::Grow(g) => Some(g.len()),
            _ => None,
        };
        assert_eq!(grown(lazy.find(&st, true, &stock)), None, "triangles before their corners: stock");
        let c = grown(lazy.find(&sc, true, &stock)).expect("corners grown");
        let t = grown(lazy.find(&st, true, &stock)).expect("triangles grown");
        assert!(c > sc.len() && t > st.len());
        assert!(lazy.status().contains("grown") && lazy.status().contains("7200 triangles"), "{}", lazy.status());
        // A table that is neither stock nor ours, corners grown on another thread: the
        // triangles stay stock and it is said.
        assert!(grown(lazy.find(&sc, true, &stock)).is_some());
        let other = fake(Some(Table::of([5, 5, 142])));
        assert_eq!(grown(lazy.find(&st, true, &other)), None);
        assert!(lazy.status().contains("1 grown corners without their triangles"));
        // Our corners went in on this thread and the triangles can't follow: every face a point,
        // and the pair stays stock from then on, both halves.
        let id = match lazy.find(&sc, true, &stock) {
            Found::Grow(g) => g.id(),
            _ => panic!("corners grown"),
        };
        other.1.store(id, std::sync::atomic::Ordering::Relaxed);
        let none = match lazy.find(&st, true, &other) {
            Found::Write(b) => b.to_vec(),
            _ => panic!("collapsed faces"),
        };
        let (k, t) = header(&none, 142).unwrap();
        assert!((0..t).all(|r| word(&none, 12 + 16 * k + 4 * r).unwrap() & 0x1F_FFFF == 0));
        assert!(!matches!(lazy.find(&sc, true, &stock), Found::Grow(_)), "the pair is stock from then on");
        // The same where the stock triangle block can't be written: a blanked block of ours goes
        // in out of place, its counts left stock.
        let mut ro = Lazy::default();
        ro.add(&p, s).unwrap();
        let id = match ro.find(&sc, true, &stock) {
            Found::Grow(g) => g.id(),
            _ => panic!("corners grown"),
        };
        let other = fake(Some(Table::of([5, 5, 142])));
        other.1.store(id, std::sync::atomic::Ordering::Relaxed);
        match ro.find(&st, false, &other) {
            Found::Grow(g) => {
                assert!(matches!(g.half, crate::own_models::hook::Half::Blank { .. }));
                assert_eq!(g.bytes(), &none[..], "the same blanked faces, out of place");
            }
            _ => panic!("blanked out of place"),
        }
        assert!(!matches!(ro.find(&sc, true, &stock), Found::Grow(_)), "that pair is stock from then on");
        // No table to put counts in: fitted in place as before (here too big: collapsed).
        let mut fresh = Lazy::default();
        fresh.add(&p, s).unwrap();
        assert!(matches!(fresh.find(&sc, true, &fake(None)), Found::Write(_)));
    }

    /// A keyed model's part behind a finder of its own, as a start of its resource makes it.
    struct Restart {
        sc: Vec<u8>,
        s: super::super::format::Stock,
        table: Fake,
    }
    const KEY: u64 = 0x5a5a_0000_0000_0001;
    const SLOT: (u8, u32) = (super::super::slots::DRAWABLE, 0x77);
    impl Restart {
        fn new() -> (Self, Part) {
            let (sc, st) = (stock_corners(142), stock_triangles(142));
            let key = |b: &[u8]| Fingerprint { sha256: super::super::watch::digest(b), len: b.len() as u32 };
            let mut s = box_stock();
            s.target.vertices = key(&sc);
            s.target.indices = key(&st);
            let mut p = grid(60);
            p.target = s.target;
            (Self { sc, s, table: fake(Some(Table::of([1, 1, 142]))) }, p)
        }
        /// A start: a new finder over the part, routed to the key's slot made before.
        fn start(&self, p: &Part) -> Lazy {
            let mut lazy = Lazy::default();
            let route = super::super::swaps::SlotRoute::default();
            route.set(SLOT).unwrap();
            lazy.add_planned(p, self.s, plan(p), Some((KEY, route))).unwrap();
            lazy
        }
        /// The game loads the model's slot through `lazy`: whether its corners went in grown.
        fn load(&self, lazy: &Lazy) -> bool {
            super::super::slots::set_loading(Some(SLOT));
            let grown = matches!(lazy.find(&self.sc, true, &self.table), Found::Grow(_));
            super::super::slots::set_loading(None);
            grown
        }
    }
    /// What `fit_model` hands the box fit for the key under `lazy`.
    fn shapes(kept: &mut super::super::Kept, lazy: &Lazy) -> Vec<super::super::bounds::Shape> {
        let fresh = lazy.keyed_grown(Some(KEY)).into_iter().map(|(_, d, s)| (d, s)).collect();
        super::super::kept_shapes(kept, KEY, &lazy.keyed_digests(KEY), fresh)
    }
    /// A stop: `off` keeps what the finder grew, then it goes.
    fn stop(kept: &mut super::super::Kept, lazy: Lazy) {
        super::super::keep(kept, lazy.keyed_grown(None));
    }

    #[test]
    fn a_restarted_pack_finds_its_loaded_shapes_again() {
        let (r, p) = Restart::new();
        let mut kept = Default::default();
        let first = r.start(&p);
        assert!(shapes(&mut kept, &first).is_empty(), "no shape before the model loads");
        assert!(r.load(&first));
        let seen = shapes(&mut kept, &first);
        assert_eq!(seen.len(), 1);
        stop(&mut kept, first);
        // The same files again; the slot stayed loaded, so this finder never sees it load.
        let again = r.start(&p);
        assert!(again.keyed_grown(None).is_empty());
        assert_eq!(shapes(&mut kept, &again), seen, "the shape it was loaded with");
        // A load through the new finder gives the same shape.
        assert!(r.load(&again));
        assert_eq!(shapes(&mut kept, &again), seen);
    }

    #[test]
    fn a_quick_start_stop_start_keeps_the_shapes() {
        let (r, p) = Restart::new();
        let mut kept = Default::default();
        let first = r.start(&p);
        assert!(r.load(&first));
        let seen = shapes(&mut kept, &first);
        stop(&mut kept, first);
        // Started and stopped again before anything loaded or was placed.
        let brief = r.start(&p);
        stop(&mut kept, brief);
        let last = r.start(&p);
        assert_eq!(shapes(&mut kept, &last), seen);
        // A brief start that asked for its shapes once, and a mode switch in between.
        stop(&mut kept, last);
        let brief = r.start(&p);
        assert_eq!(shapes(&mut kept, &brief), seen);
        stop(&mut kept, brief);
        assert_eq!(shapes(&mut kept, &r.start(&p)), seen);
    }

    #[test]
    fn a_restart_with_changed_files_never_takes_the_old_shape() {
        let (r, p) = Restart::new();
        let mut kept = Default::default();
        let first = r.start(&p);
        assert!(r.load(&first));
        let old = shapes(&mut kept, &first);
        stop(&mut kept, first);
        let mut changed = p.clone();
        changed.corners[0].position[0] += 0.25;
        let next = r.start(&changed);
        assert_ne!(next.keyed_digests(KEY), r.start(&p).keyed_digests(KEY));
        assert!(shapes(&mut kept, &next).is_empty(), "the loaded model is the old file's: wait for its load");
        assert!(r.load(&next));
        let new = shapes(&mut kept, &next);
        assert_eq!(new.len(), 1);
        stop(&mut kept, next);
        // Restarted again with the changed files: only the new shape is known.
        assert_eq!(shapes(&mut kept, &r.start(&changed)), new);
        assert_eq!(kept[&KEY].len(), 1, "the old file's shape is gone");
        // Back to the first files: their shape went with them, so it waits for a load again.
        let back = r.start(&p);
        assert!(shapes(&mut kept, &back).is_empty());
        assert!(r.load(&back));
        assert_eq!(shapes(&mut kept, &back), old);
    }

    #[test]
    fn what_cant_be_made_is_said() {
        let p = grid(4);
        let mut five = stock_corners(8);
        five[12..16].copy_from_slice(&(((128 + 16 * 8) << 7 | 0x28) as u32).to_le_bytes());
        assert!(corners(&plan(&p).unwrap().padded(8).unwrap(), &p, &five, box_stock()).is_err());
        // Outside the stock box: a transform of its own, and every corner reads back.
        let mut outside = p.clone();
        outside.corners[0].position = [3., -2., 7.5];
        let c = corners(&plan(&outside).unwrap().padded(8).unwrap(), &outside, &stock_corners(8), box_stock()).unwrap();
        let (n, _) = layout(&c).unwrap();
        let (low, high) = bounds(&c, n).unwrap();
        assert!((low[1] + 2.).abs() < 1e-3 && (high[0] - 3.).abs() < 1e-3 && (high[2] - 7.5).abs() < 1e-3, "{low:?} {high:?}");
        assert!(plan(&grid(250)).is_err(), "more than 65,535 corners after clustering");
    }

    #[test]
    fn clusters_grow_through_neighbours_and_repeat_few_corners() {
        // 32,761 corners, 64,800 triangles: in the part's own row order its clusters repeated
        // more than 65,535 corners. Grown through neighbours, they repeat far fewer.
        let p = grid(180);
        let plan = plan(&p).expect("fits");
        assert!(plan.slots.len() < 50_000, "{}", plan.slots.len());
        assert_eq!(plan.faces.len(), p.triangles.len());
        // Every triangle once, as the part has it.
        let mut seen: Vec<[u32; 3]> = Vec::new();
        let mut at = 0;
        for &(c, t) in &plan.clusters {
            for f in &plan.faces[seen.len()..seen.len() + t] {
                seen.push(f.map(|k| plan.slots[at + k as usize]));
            }
            at += c;
        }
        let (mut a, mut b) = (seen, p.triangles.clone());
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b);
    }

    #[test]
    fn a_part_over_what_the_game_holds_is_refused_aloud() {
        let (sc, st) = (stock_corners(142), stock_triangles(142));
        let key = |b: &[u8]| Fingerprint { sha256: super::super::watch::digest(b), len: b.len() as u32 };
        let mut s = box_stock();
        s.target.vertices = key(&sc);
        s.target.indices = key(&st);
        let mut p = grid(250);
        p.target = s.target;
        let e = Lazy::default().add(&p, s).unwrap_err();
        assert!(e.contains("65,000") || e.contains("2048"), "{e}");
        let mut fine = grid(60);
        fine.target = s.target;
        assert!(Lazy::default().add(&fine, s).is_ok());
    }
}
