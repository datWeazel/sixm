//! A small BC7 encoder (mode 6 only: one subset, RGBA endpoints of 7 bits
//! and a shared bit, 4-bit indices), for pictures the game wants in BC7, as
//! its map icons are (64 x 64, DXGI_FORMAT_BC7_UNORM). Each 4x4 block tries
//! every pair of its own colours as the ends of its line and keeps the pair
//! that misses least: plenty for flat icons of a few colours.

/// BC7's 4-bit index weights, out of 64.
const WEIGHTS: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

/// `rgba` (`w` x `h`, straight alpha) scaled to `nw` x `nh` by averaging
/// the pixels under each new one (colours weighted by their alpha, so a
/// see-through pixel adds no colour to an edge).
pub fn resize(w: usize, h: usize, rgba: &[u8], nw: usize, nh: usize) -> Vec<u8> {
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
            let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
            let (mut c, mut a, mut n) = ([0u64; 3], 0u64, 0u64);
            for sy in y0..y1.min(h) {
                for sx in x0..x1.min(w) {
                    let p = &rgba[(sy * w + sx) * 4..][..4];
                    let alpha = u64::from(p[3]);
                    for k in 0..3 {
                        c[k] += u64::from(p[k]) * alpha;
                    }
                    a += alpha;
                    n += 1;
                }
            }
            let o = &mut out[(y * nw + x) * 4..][..4];
            for k in 0..3 {
                o[k] = if a > 0 { (c[k] / a) as u8 } else { 0 };
            }
            o[3] = if n > 0 { (a / n) as u8 } else { 0 };
        }
    }
    out
}

/// An endpoint of 8 bits as mode 6 keeps it: 7 bits and the shared bit.
fn quantise(v: u8, p: u8) -> (u8, u8) {
    let q = ((u32::from(v) + 1 - u32::from(p)) / 2).min(127) as u8;
    (q, (q << 1) | p)
}

fn mix(e0: [u8; 4], e1: [u8; 4], i: usize) -> [u8; 4] {
    let w = WEIGHTS[i];
    std::array::from_fn(|k| (((64 - w) * u32::from(e0[k]) + w * u32::from(e1[k]) + 32) >> 6) as u8)
}

fn miss(a: [u8; 4], b: [u8; 4]) -> u32 {
    (0..4)
        .map(|k| (i32::from(a[k]) - i32::from(b[k])).unsigned_abs().pow(2))
        .sum()
}

/// Bits written from the lowest up.
struct Bits {
    out: u128,
    at: u32,
}

impl Bits {
    fn put(&mut self, value: u32, n: u32) {
        self.out |= u128::from(value & ((1 << n) - 1)) << self.at;
        self.at += n;
    }
}

/// One 4x4 block of RGBA as 16 bytes of BC7 mode 6.
fn block(px: &[[u8; 4]; 16]) -> [u8; 16] {
    // The ends tried: each colour in the block, and the corners of the box
    // round them (darkest and lightest of each channel), so a soft edge
    // gets a line that runs from fully clear to fully solid.
    let mut colours: Vec<[u8; 4]> = Vec::new();
    let lo: [u8; 4] = std::array::from_fn(|k| px.iter().map(|p| p[k]).min().unwrap_or(0));
    let hi: [u8; 4] = std::array::from_fn(|k| px.iter().map(|p| p[k]).max().unwrap_or(0));
    for p in px.iter().chain([&lo, &hi]) {
        if !colours.contains(p) {
            colours.push(*p);
        }
    }
    let mut best: Option<(u32, [u8; 4], [u8; 4], u8, u8, [usize; 16])> = None;
    for (i, a) in colours.iter().enumerate() {
        for b in &colours[i..] {
            for (p0, p1) in [(0u8, 0u8), (1, 1), (0, 1), (1, 0)] {
                let (q0, e0): (Vec<u8>, Vec<u8>) = a.iter().map(|v| quantise(*v, p0)).unzip();
                let (q1, e1): (Vec<u8>, Vec<u8>) = b.iter().map(|v| quantise(*v, p1)).unzip();
                let (e0, e1): ([u8; 4], [u8; 4]) =
                    ([e0[0], e0[1], e0[2], e0[3]], [e1[0], e1[1], e1[2], e1[3]]);
                let palette: Vec<[u8; 4]> = (0..16).map(|k| mix(e0, e1, k)).collect();
                let mut indices = [0usize; 16];
                let mut total = 0;
                for (n, p) in px.iter().enumerate() {
                    let (k, m) = palette
                        .iter()
                        .enumerate()
                        .map(|(k, c)| (k, miss(*c, *p)))
                        .min_by_key(|x| x.1)
                        .unwrap_or((0, 0));
                    indices[n] = k;
                    total += m;
                }
                if best.as_ref().is_none_or(|b| total < b.0) {
                    let q = |v: Vec<u8>| [v[0], v[1], v[2], v[3]];
                    best = Some((total, q(q0), q(q1), p0, p1, indices));
                }
            }
        }
    }
    let (_, mut q0, mut q1, mut p0, mut p1, mut indices) =
        best.unwrap_or((0, [0; 4], [0; 4], 0, 0, [0; 16]));
    // The first pixel's index has its top bit left out: it must be below 8.
    if indices[0] >= 8 {
        std::mem::swap(&mut q0, &mut q1);
        std::mem::swap(&mut p0, &mut p1);
        for i in &mut indices {
            *i = 15 - *i;
        }
    }
    let mut bits = Bits { out: 0, at: 0 };
    bits.put(1 << 6, 7); // mode 6
    for k in 0..4 {
        bits.put(u32::from(q0[k]), 7);
        bits.put(u32::from(q1[k]), 7);
    }
    bits.put(u32::from(p0), 1);
    bits.put(u32::from(p1), 1);
    for (n, i) in indices.iter().enumerate() {
        bits.put(*i as u32, if n == 0 { 3 } else { 4 });
    }
    bits.out.to_le_bytes()
}

/// `rgba` (`w` x `h`, each a multiple of 4) as BC7, blocks in rows.
pub fn encode(w: usize, h: usize, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h);
    for by in (0..h).step_by(4) {
        for bx in (0..w).step_by(4) {
            let px: [[u8; 4]; 16] = std::array::from_fn(|n| {
                let (x, y) = (bx + n % 4, by + n / 4);
                let p = &rgba[(y * w + x) * 4..][..4];
                // Kept as it is, colour and all: a see-through pixel made
                // black would pull the colour of its block's soft edges
                // towards black when they are mixed.
                [p[0], p[1], p[2], p[3]]
            });
            out.extend_from_slice(&block(&px));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mode 6 read back, as a GPU would.
    fn decode(b: &[u8; 16]) -> [[u8; 4]; 16] {
        let v = u128::from_le_bytes(*b);
        let mut at = 0;
        let mut take = |n: u32| {
            let r = ((v >> at) & ((1u128 << n) - 1)) as u32;
            at += n;
            r
        };
        assert_eq!(take(7), 1 << 6, "mode 6");
        let mut e = [[0u32; 4]; 2];
        for k in 0..4 {
            e[0][k] = take(7);
            e[1][k] = take(7);
        }
        let (p0, p1) = (take(1), take(1));
        let e0: [u8; 4] = std::array::from_fn(|k| (e[0][k] << 1 | p0) as u8);
        let e1: [u8; 4] = std::array::from_fn(|k| (e[1][k] << 1 | p1) as u8);
        std::array::from_fn(|n| mix(e0, e1, take(if n == 0 { 3 } else { 4 }) as usize))
    }

    #[test]
    fn two_colour_blocks_come_back_close() {
        let blue = [45, 140, 255, 255];
        let white = [255, 255, 255, 255];
        let px: [[u8; 4]; 16] = std::array::from_fn(|n| if n % 3 == 0 { white } else { blue });
        let back = decode(&block(&px));
        for (a, b) in px.iter().zip(back) {
            assert!(miss(*a, b) <= 4 * 2 * 2, "{a:?} came back {b:?}");
        }
    }

    #[test]
    fn edges_and_see_through_come_back() {
        let px: [[u8; 4]; 16] = std::array::from_fn(|n| match n % 4 {
            0 => [0, 0, 0, 0],
            1 => [11, 13, 20, 255],
            _ => [45, 140, 255, 255],
        });
        let back = decode(&block(&px));
        assert!(back[0][3] <= 2, "see-through stays see-through");
        assert!(miss(back[2], [45, 140, 255, 255]) <= 16);
    }

    #[test]
    fn a_white_cut_out_keeps_its_shape_and_its_colour() {
        // A disc with a hole and soft edges, white all over, as a map icon is.
        let (w, h) = (64usize, 64usize);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let d = ((x as f32 - 31.5).powi(2) + (y as f32 - 31.5).powi(2)).sqrt();
                let inside = (28.0 - d).clamp(0.0, 1.0) * (d - 10.0).clamp(0.0, 1.0);
                rgba.extend_from_slice(&[255, 255, 255, (inside * 255.0) as u8]);
            }
        }
        let bc = encode(w, h, &rgba);
        let mut worst_alpha = 0;
        let mut worst_colour = 0;
        for (i, b) in bc.chunks(16).enumerate() {
            let (bx, by) = ((i % (w / 4)) * 4, (i / (w / 4)) * 4);
            let back = decode(b.try_into().unwrap());
            for (n, p) in back.iter().enumerate() {
                let want = &rgba[((by + n / 4) * w + bx + n % 4) * 4..][..4];
                worst_alpha = worst_alpha.max((i32::from(p[3]) - i32::from(want[3])).abs());
                if want[3] > 0 {
                    worst_colour = worst_colour.max(255 - i32::from(p[0].min(p[1]).min(p[2])));
                }
            }
        }
        assert!(
            worst_alpha <= 10,
            "the shape comes back within 10 of 255, not {worst_alpha}"
        );
        assert!(
            worst_colour <= 4,
            "white stays white, even at the edges (off by {worst_colour})"
        );
    }

    #[test]
    fn a_picture_is_a_block_each_16_bytes() {
        let rgba = vec![200u8; 64 * 64 * 4];
        assert_eq!(encode(64, 64, &rgba).len(), 16 * 16 * 16);
        let small = resize(128, 128, &vec![255u8; 128 * 128 * 4], 64, 64);
        assert_eq!(small.len(), 64 * 64 * 4);
        assert!(small.iter().all(|b| *b == 255));
    }
}
