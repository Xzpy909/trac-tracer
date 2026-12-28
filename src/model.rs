//! Adaptive probability model: several context tables, each a set of adaptive probabilities,
//! combined by small online-trained logistic mixers. Integer arithmetic only, so that the
//! encoder and every decoder compute exactly the same probabilities.

use crate::range::BitIo;

const ST_MAX: i32 = 2815;

pub struct Tables {
    squash: Vec<u16>,
    stretch: Vec<i16>,
    recip: Vec<u32>,
    cost: Vec<f32>,
}

/// exp() from basic operations only: IEEE arithmetic gives the same result on every machine.
fn exp_basic(x: f64) -> f64 {
    let y = x / 1024.0;
    let mut s = 1.0;
    let mut t = 1.0;
    for i in 1..12 {
        t = t * y / i as f64;
        s += t;
    }
    for _ in 0..10 {
        s = s * s;
    }
    s
}

impl Tables {
    fn new() -> Self {
        let squash: Vec<u16> = (-ST_MAX..=ST_MAX)
            .map(|d| (65536.0 / (1.0 + exp_basic(-d as f64 / 256.0))).clamp(24.0, 65512.0) as u16)
            .collect();
        let mut stretch = Vec::with_capacity(4096);
        let mut d = 0usize;
        for p in 0..4096u32 {
            while d + 1 < squash.len() && (squash[d] as u32) < p * 16 + 8 {
                d += 1;
            }
            stretch.push((d as i32 - ST_MAX) as i16);
        }
        let recip = (0..1024).map(|n| (65536.0 / (n as f64 + 1.6)) as u32).collect();
        let cost = (0..4097).map(|p| -((p as f32).max(0.5) / 4096.0).log2()).collect();
        Tables {
            squash,
            stretch,
            recip,
            cost,
        }
    }
    pub fn get() -> &'static Tables {
        static T: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
        T.get_or_init(Tables::new)
    }
    /// Cost in bits of coding `bit` when the probability of 1 is `p1` (16 bit).
    #[inline]
    pub fn bits(&self, bit: bool, p1: u32) -> f32 {
        let p = if bit { p1 } else { 65536 - p1 };
        self.cost[(p >> 4) as usize]
    }
}

pub const MAX_IN: usize = 14;

/// One family of binary decisions. A decision is numbered `j` within its symbol; every context
/// table holds a separate probability for each `(context, j)`.
#[derive(Clone)]
pub struct Set {
    pub inputs: usize,
    steps: usize,
    limit: u32,
    rate: i32,
    offs: Vec<usize>,
    /// 22-bit probability, 10-bit count
    slots: Vec<u32>,
    sel: [usize; 2],
    /// Two weight sets are chosen per decision and their outputs averaged.
    weights: [Vec<i32>; 2],
}

#[derive(Clone, Copy)]
pub struct Pred {
    pub p1: u32,
    st: [i32; MAX_IN],
    each: [i32; 2],
    slot: [u32; MAX_IN],
    w: [u32; 2],
}

impl Set {
    pub fn new(sizes: &[usize], steps: usize, sel: [usize; 2], limit: u32, rate: i32) -> Self {
        let mut offs = vec![];
        let mut n = 0;
        for s in sizes {
            offs.push(n);
            n += s * steps;
        }
        let w0 = 65536 / sizes.len() as i32 * 5 / 4;
        let inputs = sizes.len();
        let w = |s: usize| {
            let mut v = vec![w0; s * steps * (inputs + 1)];
            for c in v.chunks_mut(inputs + 1) {
                c[inputs] = 0;
            }
            v
        };
        Set {
            inputs,
            steps,
            limit,
            rate,
            offs,
            slots: vec![1 << 31; n],
            sel,
            weights: [w(sel[0]), w(sel[1])],
        }
    }

    #[inline]
    pub fn predict(&self, t: &Tables, ctx: &[usize], sel: [usize; 2], j: usize) -> Pred {
        let n = self.inputs;
        debug_assert!(j < self.steps && ctx.len() == n && sel[0] < self.sel[0] && sel[1] < self.sel[1]);
        let mut o = Pred {
            p1: 0,
            st: [0; MAX_IN],
            each: [0; 2],
            slot: [0; MAX_IN],
            w: [0; 2],
        };
        for i in 0..n {
            let s = self.offs[i] + ctx[i] * self.steps + j;
            o.slot[i] = s as u32;
            o.st[i] = t.stretch[(self.slots[s] >> 20) as usize] as i32;
        }
        o.st[n] = 256;
        let mut sum = 0;
        for m in 0..2 {
            let b = (sel[m] * self.steps + j) * (n + 1);
            o.w[m] = b as u32;
            let w = &self.weights[m][b..b + n + 1];
            let dot: i64 = (0..=n).map(|i| w[i] as i64 * o.st[i] as i64).sum();
            o.each[m] = ((dot >> 16) as i32).clamp(-ST_MAX, ST_MAX);
            sum += o.each[m];
        }
        o.p1 = t.squash[((sum >> 1) + ST_MAX) as usize] as u32;
        o
    }

    #[inline]
    pub fn update(&mut self, t: &Tables, o: &Pred, bit: bool) {
        let n = self.inputs;
        for i in 0..n {
            let s = &mut self.slots[o.slot[i] as usize];
            let c = *s & 1023;
            let p = (*s >> 10) as i64;
            let target = if bit { (1i64 << 22) - 1 } else { 0 };
            let np = p + (((target - p) * t.recip[c as usize] as i64) >> 16);
            *s = (np as u32) << 10 | (c + 1).min(self.limit);
        }
        for m in 0..2 {
            let p = t.squash[(o.each[m] + ST_MAX) as usize] as i32;
            let err = ((if bit { 65535 } else { 0 }) - p) * self.rate;
            let b = o.w[m] as usize;
            for (w, st) in self.weights[m][b..b + n + 1].iter_mut().zip(&o.st) {
                *w += ((*st as i64 * err as i64 + (1 << 19)) >> 20) as i32;
            }
        }
    }

    #[inline]
    pub fn bit<C: BitIo>(&mut self, t: &Tables, io: &mut C, ctx: &[usize], sel: [usize; 2], j: usize, bit: bool) -> bool {
        let p = self.predict(t, ctx, sel, j);
        let bit = io.code(bit, p.p1);
        self.update(t, &p, bit);
        bit
    }

    /// Starting state learned from the tuning clips: 3 bytes per slot, 4 per weight.
    pub fn save(&self, out: &mut Vec<u8>, cap: u32) {
        for s in &self.slots {
            out.extend_from_slice(&((s >> 16) as u16).to_le_bytes());
            out.push((s & 1023).min(cap) as u8);
        }
        for w in self.weights.iter().flatten() {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }

    pub fn load(&mut self, d: &mut &[u8]) {
        for s in &mut self.slots {
            *s = (u16::from_le_bytes([d[0], d[1]]) as u32) << 16 | 1 << 15 | d[2] as u32;
            *d = &d[3..];
        }
        for w in self.weights.iter_mut().flatten() {
            *w = i32::from_le_bytes([d[0], d[1], d[2], d[3]]);
            *d = &d[4..];
        }
    }
}
