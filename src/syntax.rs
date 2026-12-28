//! Everything that encoder and decoder must agree on: block sizes, bands, the order of the
//! bitstream, the contexts of the probability model and the reconstruction of a block.

use crate::model::{Set, Tables};
use crate::range::BitIo;

pub const VERSION: u8 = 0;
pub const FRAME: usize = 4096;
pub const MIN_BLOCK: usize = 64;
/// Block sizes are `MIN_BLOCK << i` for `i` in `0..SIZES`.
pub const SIZES: usize = 7;
/// Silence put before the first sample, so that the first overlap falls outside the sound.
pub const LEAD: usize = FRAME / 2;
/// Frames per independently decodable segment (about 30 s at 48 kHz).
pub const SEGMENT: usize = 352;
pub const ANGLES: usize = 16;
pub const MAX_STEP: i32 = 107;
const UNARY: usize = 14;

const PRIORS: &[u8] = include_bytes!("priors.bin");

/// Band edges in Hz.
const EDGES: [u32; 29] = [
    0, 100, 200, 300, 400, 510, 630, 770, 920, 1080, 1270, 1480, 1720, 2000, 2320, 2700, 3150, 3700, 4400, 5300, 6400, 7700, 9300, 11000, 12800,
    14700, 16600, 18500, 20300,
];
pub const POSITIONS: usize = EDGES.len() - 1;

pub struct Bands {
    /// `edges[i]` are the band edges in bins for block size `i`.
    pub edges: Vec<Vec<usize>>,
    /// Position of each band on the full scale of `POSITIONS`.
    pub pos: Vec<Vec<usize>>,
    /// `map[from][to][b]`: the band of size `from` that lies at band `b` of size `to`.
    pub map: Vec<Vec<Vec<usize>>>,
}

impl Bands {
    pub fn new(rate: u32) -> Self {
        let mut edges = vec![];
        let mut pos = vec![];
        for i in 0..SIZES {
            let m = MIN_BLOCK << i;
            let (mut e, mut p) = (vec![0usize], vec![]);
            for (n, hz) in EDGES.iter().enumerate().skip(1) {
                let k = ((*hz as u64 * 2 * m as u64 + rate as u64 / 2) / rate as u64) as usize;
                let last = *e.last().unwrap();
                if k.min(m) >= last + 4 {
                    e.push(k.min(m));
                    p.push(n - 1);
                }
            }
            edges.push(e);
            pos.push(p);
        }
        let map = (0..SIZES)
            .map(|f| {
                (0..SIZES)
                    .map(|t| {
                        (0..edges[t].len() - 1)
                            .map(|b| {
                                // centre of band b, in quarter bins of the largest size
                                let c = ((edges[t][b] + edges[t][b + 1]) << (SIZES - t)) as u64;
                                let n = edges[f].len() - 1;
                                (0..n).find(|&x| ((edges[f][x + 1] as u64 * 2) << (SIZES - f)) > c).unwrap_or(n - 1)
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();
        Bands { edges, pos, map }
    }
    pub fn count(&self, size: usize) -> usize {
        self.edges[size].len() - 1
    }
}

/// Step sizes grow by 1.5 dB. In 1/256 of a 16-bit sample unit.
#[inline]
pub fn step_fixed(s: i32) -> u32 {
    const Q: [u32; 4] = [16384, 19484, 23170, 27554];
    (((Q[(s & 3) as usize] as u64) << (s >> 2)) >> 10) as u32
}
#[inline]
pub fn step_real(s: i32) -> f64 {
    step_fixed(s) as f64 / 256.0
}

/// Noise put on the zeros of a coded band, as a share of the step (root mean square).
pub const FILL: [f64; 8] = [0.0, 0.09, 0.15, 0.20, 0.25, 0.30, 0.36, 0.44];

#[derive(Clone, Default)]
pub struct Channel {
    pub coded: Vec<bool>,
    /// Coded bands: step index. Other bands: half the step index of the noise level, 0 = silence.
    pub step: Vec<i32>,
    pub level: Vec<i32>,
    pub fill: Vec<u8>,
    pub q: Vec<i32>,
}

impl Channel {
    pub fn reset(&mut self, bands: usize, m: usize) {
        self.coded.clear();
        self.coded.resize(bands, false);
        self.step.clear();
        self.step.resize(bands, 0);
        self.level.clear();
        self.level.resize(bands, 0);
        self.fill.clear();
        self.fill.resize(bands, 0);
        self.q.clear();
        self.q.resize(m, 0);
    }
}

/// One block of one element (one or two channels).
#[derive(Clone, Default)]
pub struct Block {
    pub size: usize,
    pub angle: Vec<u8>,
    pub ch: Vec<Channel>,
}

/// What the encoder adds so that rounding can weigh error against bits while coding.
pub struct Rdo<'a> {
    /// Coefficients per channel, after rotation.
    pub x: [&'a [f64]; 2],
    pub lambda: f32,
    pub zero_penalty: f32,
    pub fill: f64,
    pub recon: [f64; 2],
}

#[derive(Clone)]
struct ChanState {
    size: usize,
    mags: Vec<u32>,
    prev: Vec<u32>,
    prev2: Vec<u32>,
    step: Vec<i32>,
    level: Vec<i32>,
    coded: Vec<bool>,
    fill: Vec<u8>,
}

#[derive(Clone)]
pub struct ElementState {
    ch: Vec<ChanState>,
    angle: Vec<u8>,
    size: usize,
    rng: u32,
}

impl ElementState {
    pub fn new(channels: usize, bands: &Bands) -> Self {
        let top = SIZES - 1;
        let n = bands.count(top);
        let m = FRAME;
        let c = ChanState {
            size: top,
            mags: vec![0; m],
            prev: vec![0; m],
            prev2: vec![0; m],
            step: vec![44; n],
            level: vec![16; n],
            coded: vec![false; n],
            fill: vec![4; n],
        };
        ElementState {
            ch: vec![c; channels],
            angle: vec![0; n],
            size: top,
            rng: 1,
        }
    }
    pub fn angle(&self, bands: &Bands, size: usize, b: usize) -> u8 {
        self.angle[bands.map[self.size][size][b]]
    }
    pub fn step(&self, bands: &Bands, c: usize, size: usize, b: usize) -> i32 {
        let s = &self.ch[c];
        s.step[bands.map[s.size][size][b]]
    }
    pub fn level(&self, bands: &Bands, c: usize, size: usize, b: usize) -> i32 {
        let s = &self.ch[c];
        s.level[bands.map[s.size][size][b]]
    }
}

/// Bring magnitudes from one block size to another.
fn resize(v: &[u32], from: usize, to: usize) -> Vec<u32> {
    use std::cmp::Ordering::*;
    match from.cmp(&to) {
        Equal => v.to_vec(),
        Greater => v
            .chunks(1 << (from - to))
            .map(|c| (c.iter().map(|&x| x as u64).sum::<u64>() / c.len() as u64) as u32)
            .collect(),
        Less => v.iter().flat_map(|&x| std::iter::repeat_n(x, 1 << (to - from))).collect(),
    }
}

#[derive(Clone)]
pub struct Model {
    split: Set,
    angle: Set,
    coded: Set,
    step: Set,
    level: Set,
    fill: Set,
    coef: Set,
    escape: Set,
    pub env: Set,
    t: &'static Tables,
}

#[inline]
fn rel(sum: u64, per: f64) -> usize {
    // `per` turns the sum into sixteenths of a step; logarithmic, two classes per factor of two
    let r = (sum as f64 * per) as u64;
    if r == 0 {
        return 0;
    }
    if r >= 1 << 9 {
        return 15;
    }
    let r = r as u32;
    let l = 31 - r.leading_zeros();
    let h = if l > 0 { r >> (l - 1) & 1 } else { 0 };
    ((2 * l + h) as usize).clamp(2, 16) - 1
}

#[inline]
fn rel_fine(sum: u64, per: f64) -> usize {
    // four classes per factor of two
    let r = (sum as f64 * per * 4.0) as u64;
    if r == 0 {
        return 0;
    }
    if r >= 1 << 11 {
        return 31;
    }
    let r = r as u32;
    let l = 31 - r.leading_zeros();
    let h = if l > 1 { r >> (l - 2) & 3 } else { (r << (2 - l)) & 3 };
    ((4 * l + h) as usize).clamp(5, 35) - 4
}

fn small(d: i32) -> usize {
    (d.clamp(-3, 3) + 3) as usize
}

/// Two interleaved quantisers share the work: in states 0 and 1 the values are whole steps, in
/// states 2 and 3 they are half a step lower (and zero). The parity of each value picks the next state.
const NEXT: [[usize; 2]; 4] = [[0, 2], [2, 0], [1, 3], [3, 1]];
/// How many earlier coefficients of the block the contexts look at.
const REACH: usize = 6;

#[inline]
fn magnitude(v: usize, half: usize, unit: u64) -> u32 {
    if v == 0 {
        return 0;
    }
    ((2 * v - half) as u64 * unit / 2).min(u32::MAX as u64) as u32
}
/// Magnitude that stands for a band filled with noise.
fn substitute(level: i32) -> u32 {
    step_fixed(2 * level) / 4 * 3
}
#[inline]
fn push(past: &mut [u64; REACH], v: u32) {
    past.copy_within(..REACH - 1, 1);
    past[0] = v as u64;
}

/// Magnitudes known before the current channel block is coded.
struct Around<'a> {
    prev: &'a [u32],
    mean: &'a [u32],
    other: &'a [u32],
    pair: bool,
}

/// What `Around` says about one coefficient.
struct Spot {
    before: usize,
    before_wide: usize,
    here: usize,
    across: usize,
    twin: usize,
    old: usize,
    mean: u64,
    sum: u64,
    pair: bool,
}

impl Around<'_> {
    #[inline]
    fn at(&self, k: usize, per: f64) -> Spot {
        let a = |v: &[u32], o: isize| v.get((k as isize + o) as usize).map_or(0, |&x| x as u64);
        let (p0, p1) = (a(self.prev, 0), a(self.prev, -1) + a(self.prev, 1));
        let p2 = a(self.prev, -2) + a(self.prev, 2) + a(self.prev, 3) + a(self.prev, -3);
        let (o0, o1) = (a(self.other, 0), a(self.other, -1) + a(self.other, 1));
        let mean = a(self.mean, 0) * 2 + a(self.mean, -1) + a(self.mean, 1);
        Spot {
            before: rel(2 * p0 + p1, per / 4.0),
            before_wide: rel(p0 + p1 + p2, per / 7.0),
            here: rel(p0, per),
            across: rel(2 * o0 + o1, per / 4.0),
            twin: rel(o0, per),
            old: rel(mean, per / 4.0),
            mean,
            sum: 2 * p0 + p1 + p2 + mean + if self.pair { 2 * o0 + o1 } else { 0 },
            pair: self.pair,
        }
    }
}

const COEF_CTX: usize = 10;

impl Spot {
    #[inline]
    fn contexts(&self, past: &[u64; REACH], per: f64, pos: usize, class: usize, half: usize) -> ([usize; COEF_CTX], [usize; 2]) {
        let [m1, m2, ..] = *past;
        let wide: u64 = past.iter().sum();
        let near = rel(2 * m1 + m2, per / 3.0);
        let near_wide = rel(wide, per / 6.0);
        let recent = rel_fine(self.mean + 2 * m1 + m2, per / 7.0);
        let mix = rel_fine(4 * m1 + 2 * m2 + wide + self.sum, per / if self.pair { 27.0 } else { 23.0 });
        let level = |m: u64| ((m as f64 * per * 0.125) as usize + 1) / 2;
        let (q1, q2) = (level(m1).min(3), level(m2).min(3));
        let ctx = [
            near * 16 + self.before,
            near * 16 + self.across,
            self.before * 16 + self.across,
            near_wide * POSITIONS + pos,
            self.before_wide * 16 + near_wide,
            mix * 6 + class,
            (q1 * 4 + q2) * 16 + self.old,
            self.here * 16 + near,
            self.twin * 16 + mix / 2,
            recent * 16 + self.across,
        ];
        (ctx.map(|c| c * 2 + half), [class * 2 + half, mix / 2])
    }
}

const DELTA_J: usize = 26;

impl Model {
    pub fn blank() -> Self {
        let p = POSITIONS;
        Model {
            split: Set::new(&[SIZES * 3, SIZES], 1, [1, 1], 60, 6),
            angle: Set::new(&[ANGLES + 1, p], ANGLES + 1, [1, 1], 120, 6),
            coded: Set::new(&[8 * p, 32, 16 * 8], 1, [2, 3], 250, 6),
            step: Set::new(&[7 * p, 49, 49, 7 * 7 * 2], DELTA_J, [2, 3], 250, 6),
            level: Set::new(&[7 * p, 49, 49, 7 * 7 * 2], DELTA_J, [2, 3], 250, 6),
            fill: Set::new(&[64, 32 * p, 32 * SIZES], FILL.len(), [2, 4], 250, 6),
            coef: Set::new(
                &[256, 256, 256, 16 * p, 256, 32 * 6, 256, 256, 256, 512].map(|n| n * 2),
                UNARY,
                [12, 16],
                400,
                3,
            ),
            escape: Set::new(&[1, 4], 40, [1, 1], 120, 6),
            env: crate::envelope::set(),
            t: Tables::get(),
        }
    }
    pub fn new() -> Self {
        let mut m = Self::blank();
        let mut d = PRIORS;
        if !d.is_empty() {
            for s in m.sets() {
                s.load(&mut d);
            }
            assert!(d.is_empty());
        }
        m
    }
    fn sets(&mut self) -> [&mut Set; 9] {
        [
            &mut self.split,
            &mut self.angle,
            &mut self.coded,
            &mut self.step,
            &mut self.level,
            &mut self.fill,
            &mut self.coef,
            &mut self.escape,
            &mut self.env,
        ]
    }
    pub fn save(&mut self) -> Vec<u8> {
        let mut out = vec![];
        for s in self.sets() {
            s.save(&mut out, 40);
        }
        out
    }

    /// Partition of a frame: `sizes` is filled with size indices in time order.
    pub fn partition<C: BitIo>(&mut self, io: &mut C, prev: usize, sizes: &mut Vec<usize>) {
        let given = if C::ENCODING { std::mem::take(sizes) } else { vec![] };
        let mut at = 0;
        self.split_node(io, SIZES - 1, prev, &given, &mut at, sizes);
    }
    fn split_node<C: BitIo>(&mut self, io: &mut C, size: usize, prev: usize, given: &[usize], at: &mut usize, out: &mut Vec<usize>) {
        if size > 0 {
            let want = C::ENCODING && given[*at] < size;
            let last = out.last().copied().unwrap_or(prev);
            let c = (last as i32 - size as i32).signum() + 1;
            if self.split.bit(self.t, io, &[size * 3 + c as usize, size], [0, 0], 0, want) {
                self.split_node(io, size - 1, prev, given, at, out);
                self.split_node(io, size - 1, prev, given, at, out);
                return;
            }
        }
        *at += 1;
        out.push(size);
    }

    fn delta<C: BitIo>(set: &mut Set, t: &Tables, io: &mut C, ctx: &[usize], sel: [usize; 2], d: i32) -> i32 {
        if !set.bit(t, io, ctx, sel, 0, d != 0) {
            return 0;
        }
        let neg = set.bit(t, io, ctx, sel, 1, d < 0);
        let mut n = 1;
        while n < 100 && set.bit(t, io, ctx, sel, (n as usize + 1).min(DELTA_J - 1), d.abs() > n) {
            n += 1;
        }
        if neg {
            -n
        } else {
            n
        }
    }

    /// Encoder only: choose all values of a channel block together, weighing error against bits,
    /// by following the best way into each of the four states (Viterbi search).
    #[allow(clippy::too_many_arguments)]
    fn search(&self, d: &mut Channel, around: &Around, edges: &[usize], pos: &[usize], class: usize, x: &[f64], r: &Rdo) {
        #[derive(Clone, Copy)]
        struct Path {
            cost: f32,
            past: [u64; REACH],
        }
        let none = Path {
            cost: f32::MAX,
            past: [0; REACH],
        };
        let mut paths = [none; 4];
        paths[0].cost = 0.0;
        let mut back: Vec<[(u8, i32); 4]> = vec![];
        let t = self.t;
        for i in 0..edges.len() - 1 {
            if !d.coded[i] {
                let v = substitute(d.level[i]) as u64;
                paths.iter_mut().for_each(|p| p.past = [v; REACH]);
                continue;
            }
            let unit = step_fixed(d.step[i]) as u64;
            let per = 16.0 / unit as f64;
            let inv = 1.0 / step_real(d.step[i]);
            for k in edges[i]..edges[i + 1] {
                let a = (x[k] * inv).abs();
                let spot = around.at(k, per);
                let mut next = [none; 4];
                let mut from = [(0u8, 0i32); 4];
                for (state, path) in paths.iter().enumerate() {
                    if path.cost == f32::MAX {
                        continue;
                    }
                    let half = state >> 1;
                    let (ctx, sel) = spot.contexts(&path.past, per, pos[i], class, half);
                    let low = (a + 0.5 * half as f64) as usize;
                    // below `first` all candidates cost about the same
                    let first = if low > 4 { low - 1 } else { 0 };
                    let mut bits = 0.0;
                    for v in first..=low + 1 {
                        let quit;
                        let mut more = 0.0;
                        if v < UNARY {
                            let p = self.coef.predict(t, &ctx, sel, v).p1;
                            quit = t.bits(false, p);
                            more = t.bits(true, p);
                        } else {
                            quit = 2.0 * ((v - UNARY + 1) as f32).log2();
                        }
                        let zero = v == 0;
                        if v >= low || (zero && a < 1.3) {
                            let e = if zero { a } else { a - dequant(2 * v as i32 - half as i32, r.recon) } as f32;
                            if e > -0.8 || zero {
                                let e = e * e * if zero { r.zero_penalty } else { 1.0 };
                                let cost = path.cost + e + r.lambda * (bits + quit + !zero as i32 as f32);
                                let to = NEXT[state][v & 1];
                                if cost < next[to].cost {
                                    next[to] = Path { cost, past: path.past };
                                    from[to] = (state as u8, v as i32);
                                }
                            }
                        }
                        bits += more;
                    }
                }
                for (to, p) in next.iter_mut().enumerate() {
                    if p.cost < f32::MAX {
                        push(&mut p.past, magnitude(from[to].1 as usize, from[to].0 as usize >> 1, unit));
                    }
                }
                paths = next;
                back.push(from);
            }
        }
        let mut state = (0..4).min_by(|&a, &b| paths[a].cost.total_cmp(&paths[b].cost)).unwrap();
        for i in (0..edges.len() - 1).rev().filter(|&i| d.coded[i]) {
            for k in (edges[i]..edges[i + 1]).rev() {
                let (s, v) = back.pop().unwrap()[state];
                d.q[k] = if x[k] < 0.0 { -v } else { v };
                state = s as usize;
            }
        }
    }

    /// One block of one element. The encoder may pass `rdo` to have the values in `b.q` chosen
    /// here; otherwise they are coded as given.
    pub fn block<C: BitIo>(&mut self, io: &mut C, st: &mut ElementState, bands: &Bands, b: &mut Block, rdo: Option<&Rdo>) {
        let t = self.t;
        let (size, m, nb) = (b.size, MIN_BLOCK << b.size, bands.count(b.size));
        let pos = &bands.pos[size];
        let channels = st.ch.len();
        if !C::ENCODING {
            b.angle = vec![0; nb];
            b.ch.resize(channels, Channel::default());
            for c in &mut b.ch {
                c.reset(nb, m);
            }
        }
        let long = (size >= 4) as usize;
        if channels == 2 {
            let mut last_same = ANGLES;
            for i in 0..nb {
                let old = st.angle(bands, size, i) as usize;
                let ctx = [last_same, pos[i]];
                if self.angle.bit(t, io, &ctx, [0, 0], ANGLES, b.angle[i] as usize != old) {
                    let (mut v, mut node) = (0, 1);
                    for bit in (0..ANGLES.trailing_zeros()).rev() {
                        let x = self.angle.bit(t, io, &ctx, [0, 0], node - 1, b.angle[i] >> bit & 1 == 1) as usize;
                        v = v * 2 + x;
                        node = node * 2 + x;
                    }
                    b.angle[i] = v as u8;
                } else {
                    b.angle[i] = old as u8;
                }
                last_same = if b.angle[i] as usize == old { ANGLES } else { b.angle[i] as usize };
            }
            st.angle = b.angle.clone();
        }
        st.size = size;

        for c in 0..channels {
            // bring the state to this block size
            {
                let s = &mut st.ch[c];
                if s.size != size {
                    s.mags = resize(&s.mags, s.size, size);
                    s.prev = resize(&s.prev, s.size, size);
                    s.prev2 = resize(&s.prev2, s.size, size);
                    let map = &bands.map[s.size][size];
                    s.step = map.iter().map(|&x| s.step[x]).collect();
                    s.level = map.iter().map(|&x| s.level[x]).collect();
                    s.coded = map.iter().map(|&x| s.coded[x]).collect();
                    s.fill = map.iter().map(|&x| s.fill[x]).collect();
                    s.size = size;
                }
                for (a, &v) in s.prev2.iter_mut().zip(&s.mags) {
                    *a = ((*a as u64 * 5 + v as u64 * 3) / 8) as u32;
                }
                std::mem::swap(&mut s.prev, &mut s.mags);
                s.mags.clear();
                s.mags.resize(m, 0);
            }
            let (first, rest) = st.ch.split_at_mut(c.max(1));
            let (s, other): (&mut ChanState, Option<&ChanState>) = if c == 0 {
                (&mut first[0], rest.first())
            } else {
                (&mut rest[0], Some(&first[0]))
            };
            let other_mags: Vec<u32> = match other {
                Some(o) if o.size == size => o.mags.clone(),
                Some(o) => resize(&o.mags, o.size, size),
                None => vec![0; m],
            };
            // the pair's first channel, already coded for this block
            let pair = if c == 1 { other } else { None };
            let d = &mut b.ch[c];

            // Band information
            let (mut d1, mut d2) = (0, 0);
            let (mut e1, mut e2) = (0, 0);
            let mut below = 3usize;
            for i in 0..nb {
                let bucket = pos[i] * 3 / POSITIONS;
                let up = if i + 1 < nb { s.coded[i + 1] } else { false } as usize;
                let was = s.coded[i] as usize;
                let oth = pair.map_or(0, |o| o.coded[i] as usize);
                let gap = (s.step[i] - 2 * s.level[i]).clamp(0, 15) as usize;
                let ctx = [
                    (was * 4 + (below & 1) * 2 + oth) * POSITIONS + pos[i],
                    was * 16 + up * 8 + below * 2 + oth,
                    gap * 8 + was * 4 + (below & 1) * 2 + c,
                ];
                d.coded[i] = self.coded.bit(t, io, &ctx, [c, bucket], 0, d.coded[i]);
                below = (below << 1 | d.coded[i] as usize) & 3;
                let sel = [long, bucket];
                if d.coded[i] {
                    let od = pair.filter(|o| o.coded[i]).map_or(3, |o| small(o.step[i] - s.step[i]));
                    let ctx = [
                        small(d1) * POSITIONS + pos[i],
                        small(d1) * 7 + small(d2),
                        od * 7 + small(d1),
                        (small(d1 + d2) * 7 + od) * 2 + was,
                    ];
                    let v = Self::delta(&mut self.step, t, io, &ctx, sel, d.step[i] - s.step[i]);
                    d2 = d1;
                    d1 = v;
                    s.step[i] = (s.step[i] + v).clamp(0, MAX_STEP);
                    d.step[i] = s.step[i];
                } else {
                    let od = pair.filter(|o| !o.coded[i]).map_or(3, |o| small(o.level[i] - s.level[i]));
                    let ctx = [
                        small(e1) * POSITIONS + pos[i],
                        small(e1) * 7 + small(e2),
                        od * 7 + small(e1),
                        (small(e1 + e2) * 7 + od) * 2 + was,
                    ];
                    let v = Self::delta(&mut self.level, t, io, &ctx, sel, d.level[i] - s.level[i]);
                    e2 = e1;
                    e1 = v;
                    s.level[i] = (s.level[i] + v).clamp(0, MAX_STEP / 2);
                    d.level[i] = s.level[i];
                }
                s.coded[i] = d.coded[i];
            }

            // Coefficients
            let edges = &bands.edges[size];
            let class = [0, 0, 0, 1, 1, 2, 2][size] * 2 + c;
            let mut fill1 = 4;
            let around = Around {
                prev: &s.prev,
                mean: &s.prev2,
                other: &other_mags,
                pair: c == 1,
            };
            if let (true, Some(r)) = (C::ENCODING, rdo) {
                self.search(d, &around, edges, pos, class, r.x[c], r);
            }
            let mut state = 0;
            let mut past = [0u64; REACH];
            for i in 0..nb {
                let (lo, hi) = (edges[i], edges[i + 1]);
                if !d.coded[i] {
                    let v = substitute(d.level[i]);
                    s.mags[lo..hi].fill(v);
                    past = [v as u64; REACH];
                    continue;
                }
                let unit = step_fixed(d.step[i]) as u64;
                let per = 16.0 / unit as f64;
                for k in lo..hi {
                    let half = state >> 1;
                    let (ctx, sel) = around.at(k, per).contexts(&past, per, pos[i], class, half);
                    let want = d.q[k].unsigned_abs() as usize;
                    let mut v = 0;
                    while v < UNARY && self.coef.bit(t, io, &ctx, sel, v, want > v) {
                        v += 1;
                    }
                    if v == UNARY {
                        // Exp-Golomb for the rest
                        let rest = want.wrapping_sub(UNARY).wrapping_add(1);
                        let len = if C::ENCODING { usize::BITS - 1 - rest.leading_zeros() } else { 0 };
                        let mut n = 0;
                        while n < 24 && self.escape.bit(t, io, &[0, sel[1] / 4], [0, 0], n as usize, len > n) {
                            n += 1;
                        }
                        let mut r = 1usize;
                        for i in (0..n).rev() {
                            r = r << 1 | io.code(rest >> i & 1 == 1, 32768) as usize;
                        }
                        v = UNARY + r - 1;
                    }
                    if v > 0 {
                        let neg = io.code(d.q[k] < 0, 32768);
                        if !C::ENCODING {
                            d.q[k] = if neg { -(v as i32) } else { v as i32 };
                        }
                    }
                    let mag = magnitude(v, half, unit);
                    s.mags[k] = mag;
                    push(&mut past, mag);
                    // from here on q is kept in half steps
                    d.q[k] = (2 * v as i32 - (half as i32).min(v as i32)) * d.q[k].signum();
                    state = NEXT[state][v & 1];
                }

                // Noise level for the zeros of this band
                let zeros = d.q[lo..hi].iter().filter(|&&q| q == 0).count();
                if zeros == 0 {
                    continue;
                }
                if let (true, Some(r)) = (C::ENCODING, rdo) {
                    // the level that brings the band back to its original energy
                    let inv = 1.0 / step_real(d.step[i]);
                    let (mut want, mut have) = (0.0, 0.0);
                    for k in lo..hi {
                        want += (r.x[c][k] * inv).powi(2);
                        have += dequant(d.q[k], r.recon).powi(2);
                    }
                    let f = ((want - have).max(0.0) / zeros as f64).sqrt() * r.fill;
                    d.fill[i] = (0..FILL.len())
                        .min_by(|&a, &b| (FILL[a] - f).abs().total_cmp(&(FILL[b] - f).abs()))
                        .unwrap() as u8;
                }
                let full = ((hi - lo - zeros) * 8 / (hi - lo)).min(3);
                let old = s.fill[i] as usize;
                let ctx = [old * 8 + fill1, (old * 4 + full) * POSITIONS + pos[i], (fill1 * 4 + full) * SIZES + size];
                let top = FILL.len() - 1;
                let mut v = 0;
                while v < top && self.fill.bit(t, io, &ctx, [long, full], v, d.fill[i] as usize > v) {
                    v += 1;
                }
                d.fill[i] = v as u8;
                s.fill[i] = v as u8;
                fill1 = v;
            }
        }
    }
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

/// Value in steps of a coefficient given in half steps.
#[inline]
fn dequant(q: i32, recon: [f64; 2]) -> f64 {
    match q.abs() {
        0 => 0.0,
        a => (0.5 * a as f64 - recon[(a > 2) as usize]) * q.signum() as f64,
    }
}

/// Turn a coded block back into coefficients, one vector per channel.
pub fn reconstruct(b: &Block, st: &mut ElementState, bands: &Bands, h: &Header, out: &mut [Vec<f64>]) {
    let m = MIN_BLOCK << b.size;
    let edges = &bands.edges[b.size];
    let recon = h.recon_real();
    let share = h.share as f64 / 255.0;
    let mut noise = |amp: f64| {
        st.rng = st.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        (st.rng as i32) as f64 / 2147483648.0 * 1.7320508 * amp
    };
    for (d, o) in b.ch.iter().zip(out.iter_mut()) {
        o.clear();
        o.resize(m, 0.0);
        for i in 0..edges.len() - 1 {
            let r = edges[i]..edges[i + 1];
            if d.coded[i] {
                let s = step_real(d.step[i]);
                // The missing energy is made up partly by scaling the coded values, partly by noise.
                let (mut energy, mut zeros) = (0.0, 0.0);
                for &q in &d.q[r.clone()] {
                    energy += dequant(q, recon).powi(2);
                    zeros += (q == 0) as i32 as f64;
                }
                let f = FILL[d.fill[i] as usize];
                let share = if energy > 0.0 { share } else { 0.0 };
                let gain = if share > 0.0 {
                    (1.0 + share * f * f * zeros / energy).sqrt()
                } else {
                    1.0
                } * s;
                let fill = f * (1.0 - share).sqrt() * s;
                for k in r {
                    let q = d.q[k];
                    o[k] = if q == 0 { noise(fill) } else { dequant(q, recon) * gain };
                }
            } else if d.level[i] > 0 {
                let s = step_real(2 * d.level[i]);
                for v in &mut o[r] {
                    *v = noise(s);
                }
            }
        }
    }
    if out.len() == 2 {
        let (a, c) = out.split_at_mut(1);
        for i in 0..edges.len() - 1 {
            if b.angle[i] != 0 {
                let (sin, cos) = (b.angle[i] as f64 * std::f64::consts::PI / ANGLES as f64).sin_cos();
                for k in edges[i]..edges[i + 1] {
                    let (p, s) = (a[0][k], c[0][k]);
                    a[0][k] = cos * p - sin * s;
                    c[0][k] = sin * p + cos * s;
                }
            }
        }
    }
}

/// How channels are grouped: pairs are coded together, the rest alone.
/// 5.1 order is FL FR C LFE BL BR, 7.1 adds SL SR.
pub fn elements(channels: usize) -> Vec<Vec<usize>> {
    match channels {
        1 => vec![vec![0]],
        2 => vec![vec![0, 1]],
        6 => vec![vec![0, 1], vec![2], vec![3], vec![4, 5]],
        8 => vec![vec![0, 1], vec![2], vec![3], vec![4, 5], vec![6, 7]],
        n => (0..n).map(|c| vec![c]).collect(),
    }
}

/// File header.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub version: u8,
    pub channels: u8,
    pub rate: u32,
    pub samples: u64,
    /// Pull of decoded values towards zero, in 1/256 of a step: for 1, and for 2 and up.
    pub recon: [i8; 2],
    /// Share of a band's missing energy restored by scaling instead of noise, in 1/255.
    pub share: u8,
}

pub const HEADER_LEN: usize = 4 + 1 + 1 + 4 + 8 + 2 + 1;

impl Header {
    pub fn write(&self) -> Vec<u8> {
        let mut o = b"TRAC".to_vec();
        o.push(self.version);
        o.push(self.channels);
        o.extend(self.rate.to_le_bytes());
        o.extend(self.samples.to_le_bytes());
        o.extend(self.recon.map(|v| v as u8));
        o.push(self.share);
        o
    }
    pub fn read(d: &[u8]) -> Result<Header, String> {
        if d.len() < HEADER_LEN || &d[..4] != b"TRAC" {
            return Err("not a .trac file".into());
        }
        let h = Header {
            version: d[4],
            channels: d[5],
            rate: u32::from_le_bytes(d[6..10].try_into().unwrap()),
            samples: u64::from_le_bytes(d[10..18].try_into().unwrap()),
            recon: [d[18] as i8, d[19] as i8],
            share: d[20],
        };
        if h.version != VERSION {
            return Err(format!("format version {} is not supported by this decoder", h.version));
        }
        if h.channels == 0 || !(8000..=192000).contains(&h.rate) || h.samples > 1 << 40 {
            return Err("damaged header".into());
        }
        Ok(h)
    }
    pub fn recon_real(&self) -> [f64; 2] {
        [self.recon[0] as f64 / 256.0, self.recon[1] as f64 / 256.0]
    }
    pub fn frames(&self) -> usize {
        (self.samples as usize + 2 * LEAD).div_ceil(FRAME)
    }
}
