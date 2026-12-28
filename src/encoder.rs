//! The encoder: chooses block sizes, stereo rotation and step sizes from a simple hearing model,
//! and searches for the overall quality that gives the wanted bitrate.

use std::f64::consts::FRAC_1_SQRT_2;

use crate::decoder::Synth;
use crate::envelope;
use crate::mdct::Bank;
use crate::range::Encoder;
use crate::syntax::*;
use crate::wav::Wav;

macro_rules! params {
    ($($(#[$d:meta])* $n:ident = $v:expr;)*) => {
        /// Everything that can be tuned without changing the format.
        #[derive(Clone, Debug)]
        pub struct Params { $($(#[$d])* pub $n: f64,)* }
        impl Default for Params { fn default() -> Self { Params { $($n: $v,)* } } }
        impl Params {
            pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
                match name { $(stringify!($n) => self.$n = value,)* _ => return Err(format!("unknown parameter {name}")) }
                Ok(())
            }
        }
    };
}

params! {
    /// How strongly the allowed noise follows the signal: 0 = same noise everywhere, 1 = same distance everywhere.
    alpha = 0.72;
    /// Noise offsets in bits (3 dB) at 100, 500, 1500, 4000, 9000 and 16000 Hz.
    w0 = 0.3; w1 = 0.0; w2 = 0.0; w3 = 0.0; w4 = 1.1; w5 = 2.5;
    /// Less noise allowed on tonal bands.
    tonal = 0.1;
    /// Masking of neighbouring bands, in dB per band upwards and downwards.
    up = 10.0; down = 27.0;
    /// Weight of quiet moments within a block (pre-echo control), and decay per slot of masking after a loud one.
    quiet = 1.0; decay = 0.6;
    /// Rounding: weight of bits against error, extra weight on dropping a value to zero.
    lambda = 0.13; zero = 1.3;
    recon1 = -0.13; recon2 = -0.02;
    /// Share of missing energy restored by scaling instead of noise.
    share = 0.45;
    /// Level of noise substitution and of noise filling.
    noise = 0.9; fill = 0.87;
    /// The same for noise substitution in the second channel of a pair, which mostly holds the width.
    wide = 0.7;
    /// A band is coded only when a value reaches this many steps.
    keep = 0.62;
    /// Change of step size (in 1.5 dB) that is ignored to save side information.
    sticky = 1.3; hold = 0.6;
    /// Loudness correction over time: differences ignored, and offset, in steps of 1.5 dB.
    ignore = 0.65; bias = 0.0;
    /// Part of the second channel that follows the first and is left out of its noise level.
    apart = 1.0;
    /// Bits a new rotation angle must save.
    turn = 4.0;
    /// Bits that splitting a block must save, and noise offset for the comparison.
    split = 100.0; judge = 1.0;
    /// Largest block size index allowed.
    largest = 6.0;
    /// Fixed overall offset instead of a bitrate, for experiments; 0 = off.
    fixed = 0.0;
}

/// Average level of music per band (log2 of power, 16-bit units, at -23 LUFS), so that `alpha`
/// turns around a typical spectrum instead of tilting everything.
const TYPICAL: [f64; POSITIONS] = [
    26.1, 26.2, 25.2, 23.9, 23.3, 22.3, 21.6, 21.0, 20.7, 20.3, 19.9, 19.6, 19.1, 18.7, 18.4, 17.9, 17.4, 16.6, 15.6, 14.9, 14.4, 13.9, 13.1, 12.0,
    10.5, 9.1, 7.9, 7.0,
];

struct ElementPlan {
    /// Per channel and band: log2 of the allowed noise before the overall offset.
    noise: Vec<Vec<f64>>,
    coef: Vec<Vec<f64>>,
}

struct BlockPlan {
    size: usize,
    el: Vec<ElementPlan>,
}

struct Analysis<'a> {
    p: &'a Params,
    bands: &'a Bands,
    weight: Vec<f64>,
    /// `slots[channel][slot]`: mean power per band of the smallest block size, with masking after loud moments.
    slots: Vec<Vec<Vec<f64>>>,
    raw: Vec<Vec<Vec<f64>>>,
}

fn power(x: &[f64]) -> f64 {
    x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64
}

impl Analysis<'_> {
    fn noise(&self, c: usize, start: usize, size: usize, x: &[f64]) -> Vec<f64> {
        let p = self.p;
        let edges = &self.bands.edges[size];
        let nb = edges.len() - 1;
        let m = MIN_BLOCK << size;
        // pre-echo: compare quiet moments with the average over the block's reach
        let first = (start as isize - (m / 4) as isize).div_euclid(MIN_BLOCK as isize).max(0) as usize;
        let last = ((start + m + m / 4) / MIN_BLOCK).min(self.slots[c].len() - 1).max(first);
        let map = &self.bands.map[0][size];
        let n0 = self.bands.count(0);
        let mut ratio = vec![1.0; n0];
        if size > 0 {
            for (b, r) in ratio.iter_mut().enumerate() {
                let (mut a, mut h, mut n) = (0.0, 0.0, 0.0);
                for t in first..=last {
                    a += self.raw[c][t][b] + 4.0;
                    h += (self.slots[c][t][b] + 4.0).powf(-p.quiet);
                    n += 1.0;
                }
                *r = ((h / n).powf(-1.0 / p.quiet) / (a / n)).min(1.0);
            }
        }
        let mut e: Vec<f64> = (0..nb).map(|b| power(&x[edges[b]..edges[b + 1]]) * ratio[map[b]] + 1.0).collect();
        let (up, down) = (10f64.powf(-p.up / 10.0), 10f64.powf(-p.down / 10.0));
        let pos = &self.bands.pos[size];
        for b in 1..nb {
            e[b] = e[b].max(e[b - 1] * up.powi((pos[b] - pos[b - 1]) as i32));
        }
        for b in (0..nb - 1).rev() {
            e[b] = e[b].max(e[b + 1] * down.powi((pos[b + 1] - pos[b]) as i32));
        }
        (0..nb)
            .map(|b| {
                let s = &x[edges[b]..edges[b + 1]];
                let n = s.len() as f64;
                let am = (s.iter().map(|v| v * v + 1.0).sum::<f64>() / n).log2();
                let gm = s.iter().map(|v| (v * v + 1.0).log2()).sum::<f64>() / n;
                let tone = ((am - gm) - 1.6).max(-1.0);
                p.alpha * (e[b].log2() - TYPICAL[pos[b]]) + 0.45 * TYPICAL[pos[b]] + self.weight[pos[b]] - p.tonal * tone
            })
            .collect()
    }
}

/// Estimated bits for a band when noise `n` (log2) is allowed.
fn bits(x: &[f64], n: f64) -> f64 {
    let scale = (-n).exp2();
    let (mut product, mut sum) = (1.0f64, 0.0);
    for v in x {
        product *= 1.0 + v * v * scale;
        if product > 1e200 {
            sum += product.log2();
            product = 1.0;
        }
    }
    0.5 * (sum + product.log2())
}

fn plan(x: &[Vec<f32>], frames: usize, groups: &[Vec<usize>], bands: &Bands, p: &Params, g0: f64) -> Vec<Vec<BlockPlan>> {
    let mut bank = Bank::new(MIN_BLOCK, SIZES);
    let hz = [100.0f64, 500.0, 1500.0, 4000.0, 9000.0, 16000.0];
    let ws = [p.w0, p.w1, p.w2, p.w3, p.w4, p.w5];
    // band centres on the full scale; the band table is the same for every rate
    const CENTRES: [f64; POSITIONS] = [
        50.0, 150.0, 250.0, 350.0, 455.0, 570.0, 700.0, 845.0, 1000.0, 1175.0, 1375.0, 1600.0, 1860.0, 2160.0, 2510.0, 2925.0, 3425.0, 4050.0,
        4850.0, 5850.0, 7050.0, 8500.0, 10150.0, 11900.0, 13750.0, 15650.0, 17550.0, 19400.0,
    ];
    let weight = CENTRES
        .iter()
        .map(|&f| {
            let i = (1..5).find(|&i| f < hz[i]).unwrap_or(5);
            let t = ((f / hz[i - 1]).ln() / (hz[i] / hz[i - 1]).ln()).clamp(0.0, 1.0);
            ws[i - 1] * (1.0 - t) + ws[i] * t
        })
        .collect();
    let n0 = bands.count(0);
    let mut raw = vec![];
    let mut slots = vec![];
    let mut buf = vec![0.0; FRAME];
    for x in x {
        let mut r: Vec<Vec<f64>> = vec![];
        let mut s: Vec<Vec<f64>> = vec![];
        for t in 0..frames * FRAME / MIN_BLOCK {
            bank.forward(x, (t * MIN_BLOCK) as isize, MIN_BLOCK, MIN_BLOCK, MIN_BLOCK, &mut buf);
            let e: Vec<f64> = (0..n0).map(|b| power(&buf[bands.edges[0][b]..bands.edges[0][b + 1]])).collect();
            s.push(match s.last() {
                Some(l) => e.iter().zip(l).map(|(a, b)| a.max(b * p.decay)).collect(),
                None => e.clone(),
            });
            r.push(e);
        }
        raw.push(r);
        slots.push(s);
    }
    let a = Analysis {
        p,
        bands,
        weight,
        slots,
        raw,
    };

    // Block sizes, frame by frame
    let mut sizes: Vec<Vec<usize>> = vec![];
    for f in 0..frames {
        let mut best: Vec<(f64, Vec<usize>)> = vec![];
        for size in 0..SIZES {
            let m = MIN_BLOCK << size;
            let mut now = vec![];
            for i in 0..FRAME / m {
                let start = f * FRAME + i * m;
                let mut cost = p.split;
                for g in groups {
                    let mut c2 = vec![];
                    let mut n2 = vec![];
                    for &c in g {
                        let mut o = vec![0.0; m];
                        bank.forward(&x[c], start as isize, m, m, m, &mut o);
                        n2.push(a.noise(c, start, size, &o));
                        c2.push(o);
                    }
                    let edges = &bands.edges[size];
                    for b in 0..edges.len() - 1 {
                        let r = edges[b]..edges[b + 1];
                        let mut v: f64 = (0..g.len()).map(|c| bits(&c2[c][r.clone()], n2[c][b] + g0 + p.judge)).sum();
                        if g.len() == 2 {
                            let (mid, side): (Vec<f64>, Vec<f64>) = r
                                .clone()
                                .map(|k| ((c2[0][k] + c2[1][k]) * FRAC_1_SQRT_2, (c2[0][k] - c2[1][k]) * FRAC_1_SQRT_2))
                                .unzip();
                            let n = 1.0 - ((-n2[0][b]).exp2() + (-n2[1][b]).exp2()).log2() + g0 + p.judge;
                            v = v.min(bits(&mid, n) + bits(&side, n));
                        }
                        cost += v;
                    }
                }
                now.push((cost, vec![size]));
            }
            if size > 0 {
                for (i, n) in now.iter_mut().enumerate() {
                    let c = best[2 * i].0 + best[2 * i + 1].0;
                    if c < n.0 || size as f64 > p.largest {
                        *n = (c, [&best[2 * i].1[..], &best[2 * i + 1].1[..]].concat());
                    }
                }
            }
            best = now;
        }
        sizes.push(best.pop().unwrap().1);
    }

    // Final spectra with the real overlaps
    let flat: Vec<usize> = sizes.iter().flatten().copied().collect();
    let mut at = 0;
    let mut start = 0;
    sizes
        .iter()
        .map(|s| {
            s.iter()
                .map(|&size| {
                    let m = MIN_BLOCK << size;
                    let l = m.min(MIN_BLOCK << if at > 0 { flat[at - 1] } else { SIZES - 1 });
                    let r = m.min(MIN_BLOCK << flat.get(at + 1).copied().unwrap_or(SIZES - 1));
                    let el = groups
                        .iter()
                        .map(|g| {
                            let mut e = ElementPlan { noise: vec![], coef: vec![] };
                            for &c in g {
                                let mut o = vec![0.0; m];
                                bank.forward(&x[c], start as isize, m, l, r, &mut o);
                                e.noise.push(a.noise(c, start, size, &o));
                                e.coef.push(o);
                            }
                            e
                        })
                        .collect();
                    at += 1;
                    start += m;
                    BlockPlan { size, el }
                })
                .collect()
        })
        .collect()
}

/// Choose rotation, steps and noise levels of one block for overall offset `g`.
#[allow(clippy::too_many_arguments)]
fn decide(e: &ElementPlan, size: usize, st: &ElementState, bands: &Bands, p: &Params, g: f64, b: &mut Block, x: &mut Vec<Vec<f64>>) {
    let edges = &bands.edges[size];
    let nb = edges.len() - 1;
    let m = MIN_BLOCK << size;
    b.size = size;
    b.angle.clear();
    b.angle.resize(nb, 0);
    b.ch.resize(e.coef.len(), Channel::default());
    for c in &mut b.ch {
        c.reset(nb, m);
    }
    x.clone_from(&e.coef);
    let mut noise: Vec<Vec<f64>> = e.noise.iter().map(|v| v.iter().map(|n| n + g).collect()).collect();
    if e.coef.len() == 2 {
        for i in 0..nb {
            let r = edges[i]..edges[i + 1];
            let n = r.len() as f64;
            let (l, rr) = (&e.coef[0][r.clone()], &e.coef[1][r.clone()]);
            let (el, er) = (power(l), power(rr));
            let cross = l.iter().zip(rr).map(|(a, b)| a * b).sum::<f64>() / n;
            let (il, ir) = ((-noise[0][i]).exp2(), (-noise[1][i]).exp2());
            let old = st.angle(bands, size, i) as usize;
            let mut best = (f64::MAX, 0, 0.0, 0.0);
            for a in 0..ANGLES {
                let (s, c) = (a as f64 * std::f64::consts::PI / ANGLES as f64).sin_cos();
                let ep = c * c * el + s * s * er + 2.0 * s * c * cross;
                let es = (el + er - ep).max(0.0);
                let (ip, is) = (c * c * il + s * s * ir, s * s * il + c * c * ir);
                let v = n * 0.5 * ((1.0 + ep.max(0.0) * ip).log2() + (1.0 + es * is).log2()) + if a == old { 0.0 } else { p.turn };
                if v < best.0 {
                    best = (v, a, ip, is);
                }
            }
            b.angle[i] = best.1 as u8;
            noise[0][i] = -best.2.log2();
            noise[1][i] = -best.3.log2();
            if best.1 > 0 {
                let (s, c) = (best.1 as f64 * std::f64::consts::PI / ANGLES as f64).sin_cos();
                for k in r {
                    let (l, r) = (e.coef[0][k], e.coef[1][k]);
                    x[0][k] = c * l + s * r;
                    x[1][k] = -s * l + c * r;
                }
            }
        }
    }
    for (c, d) in b.ch.iter_mut().enumerate() {
        for i in 0..nb {
            let v = &x[c][edges[i]..edges[i + 1]];
            let want = 4.0 * (4.0 + 0.5 * (12f64.log2() + noise[c][i]));
            let old = st.step(bands, c, size, i);
            let s = if (want - old as f64).abs() < p.sticky {
                old
            } else {
                want.round() as i32
            }
            .clamp(0, MAX_STEP);
            let u = step_real(s);
            let peak = v.iter().fold(0f64, |a, v| a.max(v.abs()));
            if peak >= p.keep * u {
                d.coded[i] = true;
                d.step[i] = s;
            } else {
                let mut e = power(v);
                if c == 1 {
                    // noise cannot follow the first channel; at full level it would only widen the sound
                    let first = &x[0][edges[i]..edges[i + 1]];
                    let cross = first.iter().zip(v).map(|(a, b)| a * b).sum::<f64>() / v.len() as f64;
                    e -= p.apart * cross * cross / (power(first) + 1e-9);
                }
                let rms = e.max(0.0).sqrt() * if c == 1 { p.wide } else { p.noise };
                let want = if rms > 0.07 { 2.0 * (rms.log2() + 4.0) } else { 0.0 };
                let old = st.level(bands, c, size, i);
                d.level[i] = if (want - old as f64).abs() < p.hold { old } else { want.round() as i32 }.clamp(0, MAX_STEP / 2);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_segment(
    frames: &[Vec<BlockPlan>],
    groups: &[Vec<usize>],
    bands: &Bands,
    p: &Params,
    h: &Header,
    g: f64,
    model: &mut Model,
    synth: &mut Synth,
    at: &mut usize,
) -> Vec<u8> {
    let mut io = Encoder::new();
    let mut st: Vec<ElementState> = groups.iter().map(|g| ElementState::new(g.len(), bands)).collect();
    let mut prev = SIZES - 1;
    let mut block = Block::default();
    let mut x = vec![];
    for f in frames {
        let mut sizes: Vec<usize> = f.iter().map(|b| b.size).collect();
        model.partition(&mut io, prev, &mut sizes);
        for b in f {
            let mut coef = vec![vec![]; h.channels as usize];
            for ((e, st), group) in b.el.iter().zip(&mut st).zip(groups) {
                decide(e, b.size, st, bands, p, g, &mut block, &mut x);
                let none: &[f64] = &[];
                let rdo = Rdo {
                    x: [&x[0], x.get(1).map_or(none, |v| v)],
                    lambda: p.lambda as f32,
                    zero_penalty: p.zero as f32,
                    fill: p.fill,
                    recon: [p.recon1, p.recon2],
                };
                model.block(&mut io, st, bands, &mut block, Some(&rdo));
                let mut o = vec![vec![]; group.len()];
                reconstruct(&block, st, bands, h, &mut o);
                for (&c, o) in group.iter().zip(o) {
                    coef[c] = o;
                }
            }
            synth.push(*at, b.size, coef);
            *at += MIN_BLOCK << b.size;
            prev = b.size;
        }
    }
    io.finish()
}

/// Encode to about `kbps` kilobits per second on average over the whole file.
pub fn encode(w: &Wav, kbps: f64, p: &Params) -> Result<Vec<u8>, String> {
    encode_with(w, kbps, p, None)
}

/// As `encode`; with `train`, one shared model keeps learning from file to file.
pub fn encode_with(w: &Wav, kbps: f64, p: &Params, train: Option<&mut Model>) -> Result<Vec<u8>, String> {
    let samples = w.ch.first().map_or(0, |c| c.len());
    if w.ch.is_empty() || w.ch.len() > 255 || !(8000..=192000).contains(&w.rate) {
        return Err("unsupported channel count or sample rate".into());
    }
    let q = |v: f64| (v * 256.0).round().clamp(-127.0, 127.0);
    let mut p = p.clone();
    let recon = [q(p.recon1), q(p.recon2)];
    (p.recon1, p.recon2) = (recon[0] / 256.0, recon[1] / 256.0);
    let h = Header {
        version: VERSION,
        channels: w.ch.len() as u8,
        rate: w.rate,
        samples: samples as u64,
        recon: recon.map(|v| v as i8),
        share: (p.share * 255.0).round().clamp(0.0, 255.0) as u8,
    };
    let bands = Bands::new(w.rate);
    let groups = elements(w.ch.len());
    let frames = h.frames();
    let x: Vec<Vec<f32>> = w.ch.iter().map(|c| [&vec![0.0; LEAD][..], &c[..]].concat()).collect();
    let target = kbps * 1000.0 * samples as f64 / w.rate as f64 / 8.0 - HEADER_LEN as f64;

    // A first guess of the overall offset; the block sizes depend on it only a little.
    let per_channel = kbps / w.ch.len() as f64;
    let mut g = 5.0 - 2.5 * (per_channel / 32.0).log2();
    if p.fixed != 0.0 {
        g = p.fixed;
    }
    let mut planned = g;
    let mut plans = plan(&x, frames, &groups, &bands, &p, g);
    let slots = frames * envelope::PER_FRAME;
    let run = |plans: &Vec<Vec<BlockPlan>>, g: f64, shared: Option<&mut Model>| -> Vec<Vec<u8>> {
        let mut synth = Synth::new(w.ch.len());
        let mut at = 0;
        let mut out = vec![];
        let mut models: Vec<Model> = vec![];
        let segments = plans.chunks(SEGMENT);
        let mut shared = shared;
        for f in segments.clone() {
            let mut m = shared.as_ref().map_or_else(Model::new, |m| (**m).clone());
            out.push(encode_segment(f, &groups, &bands, &p, &h, g, &mut m, &mut synth, &mut at));
            if let Some(s) = shared.as_mut() {
                **s = m.clone();
            }
            models.push(m);
        }
        // listen to the result and correct loudness over time
        let heard = synth.finish();
        let mut calm = envelope::Calm::default();
        let mut start = 0;
        for b in plans.iter().flatten() {
            calm.block(start, MIN_BLOCK << b.size);
            start += MIN_BLOCK << b.size;
        }
        let mut gains: Vec<envelope::Gains> = x
            .iter()
            .zip(&heard)
            .map(|(a, b)| envelope::measure(a, b, slots, w.rate, p.ignore, p.bias))
            .collect();
        let mut all = vec![];
        for (i, (core, mut m)) in out.into_iter().zip(models).enumerate() {
            let mut io = Encoder::new();
            let first = i * SEGMENT * envelope::PER_FRAME;
            envelope::code(&mut m.env, &mut io, &mut gains, &calm, first..(first + SEGMENT * envelope::PER_FRAME).min(slots));
            if let Some(s) = shared.as_mut() {
                s.env = m.env;
            }
            all.push(core);
            all.push(io.finish());
        }
        all
    };
    let size = |s: &Vec<Vec<u8>>| s.iter().map(|v| v.len() + 4).sum::<usize>() as f64;
    let mut best = run(&plans, g, None);
    for round in 0..if p.fixed != 0.0 { 0 } else { 2 } {
        let (mut lo, mut hi): (Option<(f64, f64)>, Option<(f64, f64)>) = (None, None);
        for _ in 0..12 {
            let n = size(&best);
            let e = (n / target).log2();
            if e.abs() < if round == 0 { 0.03 } else { 0.003 } {
                break;
            }
            if e > 0.0 {
                lo = Some((g, e));
            } else {
                hi = Some((g, e));
            }
            g = match (lo, hi) {
                (Some(a), Some(b)) => {
                    if (b.0 - a.0).abs() < 1e-3 {
                        break;
                    }
                    let t = (a.1 / (a.1 - b.1)).clamp(0.1, 0.9);
                    a.0 + (b.0 - a.0) * t
                }
                _ => (g + e * 2.5).clamp(-30.0, 40.0),
            };
            best = run(&plans, g, None);
        }
        if round == 0 {
            if (g - planned).abs() < 0.7 {
                continue;
            }
            planned = g;
            plans = plan(&x, frames, &groups, &bands, &p, g);
            best = run(&plans, g, None);
        }
    }
    if let Some(m) = train {
        run(&plans, g, Some(m));
    }
    let mut out = h.write();
    for s in best {
        out.extend((s.len() as u32).to_le_bytes());
        out.extend(s);
    }
    Ok(out)
}
