#![forbid(unsafe_code)]
use super::{format::Fingerprint, hook::See, swaps::layout};
use std::{
    io::Write,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::*},
    },
    time::Instant,
};

// SHA-256 compression with stack-only scratch. Compare against the updater in tests.
pub(super) fn digest(bytes: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut tail = [0; 128];
    let rem = bytes.len() % 64;
    let end = if rem < 56 { 64 } else { 128 };
    tail[..rem].copy_from_slice(&bytes[bytes.len() - rem..]);
    tail[rem] = 128;
    tail[end - 8..end].copy_from_slice(&((bytes.len() as u64) * 8).to_be_bytes());
    for block in bytes.as_chunks::<64>().0.iter().chain(tail[..end].as_chunks::<64>().0.iter()) {
        let mut w = [0u32; 64];
        for (i, b) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*b)
        }
        for i in 16..64 {
            let (x, y) = (w[i - 15], w[i - 2]);
            w[i] = w[i - 16]
                .wrapping_add(x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3))
                .wrapping_add(w[i - 7])
                .wrapping_add(y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10));
        }
        let mut v = h;
        for i in 0..64 {
            let [a, b, c, d, e, f, g, z] = v;
            let t = z
                .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let u = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
                .wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v = [t.wrapping_add(u), a, b, c, d.wrapping_add(t), e, f, g];
        }
        for (x, y) in h.iter_mut().zip(v) {
            *x = x.wrapping_add(y)
        }
    }
    std::array::from_fn(|i| h[i / 4].to_be_bytes()[i % 4])
}
struct Capture {
    key: Fingerprint,
    claimed: AtomicBool,
    ready: AtomicBool,
    data: Vec<AtomicU8>,
}
struct Row {
    ms: u128,
    key: Fingerprint,
    n: usize,
    f: [u8; 5],
    bx: Option<([f32; 3], [f32; 3])>,
    slot: Option<(u8, u32)>,
    /// For a corner block: its part's place (before, after the buffer, measured or only found).
    place: Option<(usize, usize, bool)>,
}
pub(super) struct Watch {
    start: Instant,
    seconds: u64,
    rows: Vec<OnceLock<Row>>,
    next: AtomicUsize,
    captures: Vec<Capture>,
}
impl Watch {
    pub(super) fn new(seconds: u64, keys: Vec<Fingerprint>) -> Self {
        let captures = keys
            .into_iter()
            .map(|key| Capture {
                key,
                claimed: false.into(),
                ready: false.into(),
                data: (0..key.len).map(|_| AtomicU8::new(0)).collect(),
            })
            .collect();
        let rows = (0..32768).map(|_| OnceLock::new()).collect();
        Self {
            start: Instant::now(),
            seconds,
            rows,
            next: 0.into(),
            captures,
        }
    }
    pub(super) fn expired(&self) -> bool {
        self.start.elapsed().as_secs() >= self.seconds
    }
    pub(super) fn get(&self, key: Fingerprint) -> Result<Vec<u8>, String> {
        let c = self
            .captures
            .iter()
            .find(|c| c.key == key && c.ready.load(Acquire))
            .ok_or("missing pair or LOD; watch a fresh load with catalogue present")?;
        let data: Vec<_> = c.data.iter().map(|x| x.load(Relaxed)).collect();
        if digest(&data) != key.sha256 {
            return Err("capture changed".into());
        }
        Ok(data)
    }
    pub(super) fn save(&self, mut file: impl Write) -> std::io::Result<()> {
        writeln!(
            file,
            "dropped {}",
            self.next.load(Relaxed).saturating_sub(self.rows.len())
        )?;
        for x in self.rows.iter().filter_map(OnceLock::get) {
            write!(file, "{} {} {} {:02x?} ", x.ms, x.key.len, x.n, x.f)?;
            for b in x.key.sha256 {
                write!(file, "{b:02x}")?
            }
            if let Some((lo, hi)) = x.bx {
                write!(file, " box {:.3},{:.3},{:.3} {:.3},{:.3},{:.3}", lo[0], lo[1], lo[2], hi[0], hi[1], hi[2])?
            }
            if let Some((kind, slot)) = x.slot {
                write!(file, " slot {kind}:{slot}")?
            }
            if let Some((before, after, measured)) = x.place {
                write!(file, " place {}{before:#x}:{after:#x}", if measured { "" } else { "?" })?
            }
            writeln!(file)?;
        }
        Ok(())
    }
}
impl See for Watch {
    fn saw(&self, b: &[u8], buffer: usize) {
        if self.expired() {
            return;
        }
        let i = self.next.fetch_add(1, Relaxed);
        if i >= self.rows.len() && !self.captures.iter().any(|c| c.key.len as usize == b.len()) {
            return;
        }
        let key = Fingerprint {
            len: b.len() as u32,
            sha256: digest(b),
        };
        if let Some(c) = self.captures.iter().find(|c| c.key == key)
            && !c.claimed.swap(true, Relaxed)
        {
            for (dest, &src) in c.data.iter().zip(b) {
                dest.store(src, Relaxed)
            }
            c.ready.store(true, Release);
        }
        if let Some(row) = self.rows.get(i) {
            let (n, f) = layout(b).unwrap_or_default();
            let _ = row.set(Row {
                ms: self.start.elapsed().as_millis(),
                key,
                n,
                f,
                bx: super::swaps::bounds(b, n),
                slot: super::slots::loading(),
                place: (n > 0).then(|| super::hook::place_of(buffer, n as u32)).flatten(),
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hashes() {
        for n in [0, 1, 55, 56, 63, 64, 65, 128, 999] {
            let b = vec![51; n];
            assert_eq!(
                digest(&b)
                    .iter()
                    .map(|x| format!("{x:02x}"))
                    .collect::<String>(),
                larp_net::update::sha256_hex(&b)
            );
        }
    }
}
