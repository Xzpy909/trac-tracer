//! Loudness correction over time: after decoding, the upper regions of the spectrum are compared
//! with the original in short slots, and the difference is sent as gains. Long blocks smear sound
//! in time; this puts it back where it belongs.

use crate::mdct::Bank;
use crate::model::{Set, Tables};
use crate::range::BitIo;
use crate::syntax::FRAME;

const M: usize = 256;
/// Samples per slot.
pub const SLOT: usize = 512;
pub const PER_FRAME: usize = FRAME / SLOT;
const EDGES: [u32; 16] = [
    1100, 1600, 2100, 2700, 3400, 4200, 5100, 6200, 7400, 8800, 10400, 12200, 14100, 16100, 18100, 20300,
];
pub const REGIONS: usize = EDGES.len() - 1;
/// Gains go in steps of 1.5 dB.
const STEP: f64 = 1.5;
pub const LIMIT: i32 = 12;

/// Gains per slot and region.
pub type Gains = Vec<[i8; REGIONS]>;

fn edges(rate: u32) -> [usize; REGIONS + 1] {
    EDGES.map(|hz| ((hz as usize * 2 * M + rate as usize / 2) / rate as usize).min(M))
}

fn coefficients(bank: &mut Bank, x: &[f32], slot: usize) -> [[f64; M]; 2] {
    let mut o = [[0.0; M]; 2];
    for (i, o) in o.iter_mut().enumerate() {
        bank.forward(x, (slot * SLOT + i * M) as isize, M, M, M, o);
    }
    o
}

/// Encoder: the gains that bring `got` closer to `want`. Differences below `ignore` steps are left alone.
pub fn measure(want: &[f32], got: &[f32], slots: usize, rate: u32, ignore: f64, bias: f64) -> Gains {
    let mut bank = Bank::new(M, 1);
    let e = edges(rate);
    (0..slots)
        .map(|s| {
            let (a, b) = (coefficients(&mut bank, want, s), coefficients(&mut bank, got, s));
            std::array::from_fn(|r| {
                let sum = |c: &[[f64; M]; 2]| c.iter().flat_map(|c| &c[e[r]..e[r + 1]]).map(|v| v * v).sum::<f64>() + 0.1 * (e[r + 1] - e[r]) as f64;
                let d = 10.0 * (sum(&a) / sum(&b)).log10() / STEP + bias;
                if d.abs() < ignore {
                    0
                } else {
                    d.round().clamp(-LIMIT as f64, LIMIT as f64) as i8
                }
            })
        })
        .collect()
}

/// Apply gains to a decoded channel.
pub fn apply(x: &mut [f32], gains: &Gains, rate: u32) {
    let mut bank = Bank::new(M, 1);
    let e = edges(rate);
    // what is added to the signal; it lags so that slots are measured on the untouched signal
    let mut add = vec![0.0f64; x.len() + 3 * M];
    for (s, g) in gains.iter().enumerate() {
        if g.iter().all(|&g| g == 0) {
            continue;
        }
        for (i, c) in coefficients(&mut bank, x, s).iter_mut().enumerate() {
            c[..e[0]].fill(0.0);
            c[e[REGIONS]..].fill(0.0);
            for r in 0..REGIONS {
                let f = 10f64.powf(g[r] as f64 * STEP / 20.0) - 1.0;
                c[e[r]..e[r + 1]].iter_mut().for_each(|v| *v *= f);
            }
            // `add` starts M / 2 before the signal
            let at = s * SLOT + i * M;
            if at + 2 * M <= add.len() {
                bank.inverse(c, M, M, M, &mut add[at..]);
            }
        }
    }
    for (x, a) in x.iter_mut().zip(&add[M / 2..]) {
        *x += *a as f32;
    }
}

/// Marks the slots that may have gains. Where blocks are short the sound is already precise in time,
/// and a gain, which is blurred over 10 ms, would only spread an attack.
#[derive(Default)]
pub struct Calm(Vec<bool>);

impl Calm {
    /// Tell it about every block in turn.
    pub fn block(&mut self, start: usize, len: usize) {
        self.0.resize((start + len).div_ceil(FRAME) * PER_FRAME + 1, true);
        if len < SHORTEST {
            let from = start.saturating_sub(M / 2) / SLOT;
            let to = (start + len + M / 2 - 1) / SLOT;
            self.0[from..=to].fill(false);
        }
    }
    pub fn at(&self, slot: usize) -> bool {
        self.0.get(slot).copied().unwrap_or(true)
    }
}

/// Blocks shorter than this take no gains.
const SHORTEST: usize = 512;

const J: usize = LIMIT as usize + 3;

pub fn set() -> Set {
    Set::new(&[49 * REGIONS, 7 * 7 * 7, 49 * 2, 13 * REGIONS], J, [REGIONS, 2], 250, 6)
}

/// Code the gains of all channels for a run of slots.
pub fn code<C: BitIo>(set: &mut Set, io: &mut C, gains: &mut [Gains], calm: &Calm, slots: std::ops::Range<usize>) {
    let t = Tables::get();
    let near = |v: i8| (v.clamp(-3, 3) + 3) as usize;
    for s in slots.clone() {
        if !calm.at(s) {
            gains.iter_mut().for_each(|g| g[s] = [0; REGIONS]);
            continue;
        }
        for c in 0..gains.len() {
            for r in 0..REGIONS {
                let old = if s > slots.start { gains[c][s - 1][r] } else { 0 };
                let older = if s > slots.start + 1 { gains[c][s - 2][r] } else { 0 };
                let below = if r > 0 { gains[c][s][r - 1] } else { 0 };
                let twin = if c % 2 == 1 { gains[c - 1][s][r] } else { 0 };
                let pair = c % 2;
                let sum = (old as i32 + below as i32 + twin as i32).clamp(-6, 6) + 6;
                let ctx = [
                    (near(old) * 7 + near(below)) * REGIONS + r,
                    (near(twin) * 7 + near(below)) * 7 + near(old),
                    (near(old) * 7 + near(older)) * 2 + pair,
                    sum as usize * REGIONS + r,
                ];
                let v = gains[c][s][r] as i32;
                let sel = [r, pair];
                let mut n = 0;
                let mut neg = false;
                if set.bit(t, io, &ctx, sel, 0, v != 0) {
                    neg = set.bit(t, io, &ctx, sel, 1, v < 0);
                    n = 1;
                    while n < LIMIT && set.bit(t, io, &ctx, sel, n as usize + 1, v.abs() > n) {
                        n += 1;
                    }
                }
                gains[c][s][r] = if neg { -n } else { n } as i8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_a_smeared_burst() {
        let noise = |i: usize| ((i as u64 * 2862933555777941757 >> 40) % 2001) as f32 - 1000.0;
        let n = 16 * SLOT;
        let want: Vec<f32> = (0..n).map(|i| noise(i) * if i / SLOT == 8 { 1.0 } else { 0.1 }).collect();
        let mut got: Vec<f32> = (0..n).map(|i| noise(i + 77777) * 0.3).collect();
        let g = measure(&want, &got, 16, 48000, 0.6, 0.0);
        apply(&mut got, &g, 48000);
        let left = measure(&want, &got, 16, 48000, 0.0, 0.0);
        // away from the edges of the burst what is left is small
        for s in [2, 3, 4, 5, 11, 12, 13] {
            assert!(left[s].iter().all(|v| v.abs() <= 1), "{s} {:?}", left[s]);
        }
    }
}
