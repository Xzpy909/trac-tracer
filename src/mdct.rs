//! Orthonormal MDCT for power-of-two block sizes, and the window slopes.

use std::f64::consts::PI;

/// DCT-IV of size `m` through a complex FFT of size `m / 2`. It is its own inverse.
pub struct Dct4 {
    m: usize,
    twist: Vec<(f64, f64)>,
    roots: Vec<(f64, f64)>,
    rev: Vec<u32>,
    buf: Vec<(f64, f64)>,
}

#[inline]
fn mul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

impl Dct4 {
    pub fn new(m: usize) -> Self {
        assert!(m.is_power_of_two() && m >= 4);
        let h = m / 2;
        let scale = (2.0 / m as f64).sqrt().sqrt();
        let twist = (0..h)
            .map(|n| {
                let a = -PI * (8 * n + 1) as f64 / (8 * m) as f64;
                (a.cos() * scale, a.sin() * scale)
            })
            .collect();
        let roots = (0..h / 2)
            .map(|n| {
                let a = -2.0 * PI * n as f64 / h as f64;
                (a.cos(), a.sin())
            })
            .collect();
        let bits = h.trailing_zeros();
        let rev = (0..h as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        Dct4 {
            m,
            twist,
            roots,
            rev,
            buf: vec![(0.0, 0.0); h],
        }
    }

    pub fn run(&mut self, v: &mut [f64]) {
        let (m, h) = (self.m, self.m / 2);
        for n in 0..h {
            self.buf[self.rev[n] as usize] = mul((v[2 * n], v[m - 1 - 2 * n]), self.twist[n]);
        }
        let mut len = 1;
        while len < h {
            let stride = h / (2 * len);
            for start in (0..h).step_by(2 * len) {
                for i in 0..len {
                    let a = self.buf[start + i];
                    let b = mul(self.buf[start + i + len], self.roots[i * stride]);
                    self.buf[start + i] = (a.0 + b.0, a.1 + b.1);
                    self.buf[start + i + len] = (a.0 - b.0, a.1 - b.1);
                }
            }
            len *= 2;
        }
        for k in 0..h {
            let y = mul(self.buf[k], self.twist[k]);
            v[2 * k] = y.0;
            v[m - 1 - 2 * k] = -y.1;
        }
    }
}

/// Rising slope of `len` samples. `s[i]^2 + s[len-1-i]^2 == 1`.
fn slope(len: usize) -> Vec<f64> {
    (0..len)
        .map(|i| {
            let x = (PI * (i as f64 + 0.5) / (2 * len) as f64).sin();
            // Halfway between a sine and the Vorbis window.
            let vorbis = PI / 2.0 * x * x;
            let sine = PI * (i as f64 + 0.5) / (2 * len) as f64;
            (0.5 * vorbis + 0.5 * sine).sin()
        })
        .collect()
}

/// Transforms for every block size, `min << i` for `i` in `0..count`.
pub struct Bank {
    min: usize,
    dct: Vec<Dct4>,
    slopes: Vec<Vec<f64>>,
    tmp: Vec<f64>,
}

impl Bank {
    pub fn new(min: usize, count: usize) -> Self {
        Bank {
            min,
            dct: (0..count).map(|i| Dct4::new(min << i)).collect(),
            slopes: (0..count).map(|i| slope(min << i)).collect(),
            tmp: vec![0.0; min << count],
        }
    }

    fn index(&self, size: usize) -> usize {
        (size / self.min).trailing_zeros() as usize
    }

    /// Transform the block that covers `start .. start + m` of `x`. `left` and `right` are the
    /// overlap lengths, centred on the block's edges. Samples outside `x` count as zero.
    pub fn forward(&mut self, x: &[f32], start: isize, m: usize, left: usize, right: usize, out: &mut [f64]) {
        let base = start - (m / 2) as isize;
        let t = &mut self.tmp[..2 * m];
        for (i, v) in t.iter_mut().enumerate() {
            let p = base + i as isize;
            *v = if p >= 0 && (p as usize) < x.len() { x[p as usize] as f64 } else { 0.0 };
        }
        let (a, b) = (m / 2 - left / 2, 3 * m / 2 - right / 2);
        t[..a].fill(0.0);
        t[b + right..].fill(0.0);
        let (sl, sr) = (
            &self.slopes[(left / self.min).trailing_zeros() as usize],
            &self.slopes[(right / self.min).trailing_zeros() as usize],
        );
        for i in 0..left {
            t[a + i] *= sl[i];
        }
        for i in 0..right {
            t[b + i] *= sr[right - 1 - i];
        }
        let h = m / 2;
        for n in 0..h {
            out[n] = -t[3 * h - 1 - n] - t[3 * h + n];
            out[n + h] = t[n] - t[m - 1 - n];
        }
        let i = self.index(m);
        self.dct[i].run(&mut out[..m]);
    }

    /// Inverse of `forward`: adds the windowed block into `acc`, where index 0 is `start - m / 2`.
    pub fn inverse(&mut self, coef: &mut [f64], m: usize, left: usize, right: usize, acc: &mut [f64]) {
        let i = self.index(m);
        self.dct[i].run(&mut coef[..m]);
        let h = m / 2;
        let t = &mut self.tmp[..2 * m];
        for n in 0..h {
            t[n] = coef[n + h];
            t[h + n] = -coef[m - 1 - n];
            t[m + n] = -coef[h - 1 - n];
            t[3 * h + n] = -coef[n];
        }
        let (a, b) = (h - left / 2, 3 * h - right / 2);
        let (sl, sr) = (
            &self.slopes[(left / self.min).trailing_zeros() as usize],
            &self.slopes[(right / self.min).trailing_zeros() as usize],
        );
        for i in 0..left {
            acc[a + i] += t[a + i] * sl[i];
        }
        for i in a + left..b {
            acc[i] += t[i];
        }
        for i in 0..right {
            acc[b + i] += t[b + i] * sr[right - 1 - i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dct4_matches_the_definition() {
        let m = 16;
        let x: Vec<f64> = (0..m).map(|i| ((i * 7 + 3) % 11) as f64 - 5.0).collect();
        let mut y = x.clone();
        Dct4::new(m).run(&mut y);
        for k in 0..m {
            let s: f64 = (0..m).map(|n| x[n] * (PI / m as f64 * (n as f64 + 0.5) * (k as f64 + 0.5)).cos()).sum();
            assert!((s * (2.0 / m as f64).sqrt() - y[k]).abs() < 1e-9);
        }
    }

    #[test]
    fn mixed_block_sizes_reconstruct() {
        let sizes = [256usize, 256, 128, 128, 512, 1024, 128, 1024];
        let total: usize = sizes.iter().sum();
        let x: Vec<f32> = (0..total).map(|i| ((i * i) % 997) as f32 - 498.0).collect();
        let mut bank = Bank::new(128, 4);
        let pad = 512;
        let mut acc = vec![0.0; total + 2 * pad];
        let mut at = 0;
        for (i, &m) in sizes.iter().enumerate() {
            let l = if i > 0 { m.min(sizes[i - 1]) } else { m };
            let r = if i + 1 < sizes.len() { m.min(sizes[i + 1]) } else { m };
            let mut c = vec![0.0; m];
            bank.forward(&x, at as isize, m, l, r, &mut c);
            bank.inverse(&mut c, m, l, r, &mut acc[pad + at - m / 2..]);
            at += m;
        }
        for i in 128..total - 512 {
            assert!((acc[pad + i] - x[i] as f64).abs() < 1e-6, "sample {i}");
        }
    }

    #[test]
    fn low_notes_do_not_leak_to_the_top() {
        let mut b = Bank::new(128, 6);
        let x: Vec<f32> = (0..16384).map(|i| (i as f64 * 0.00785).sin() as f32 * 6000.0).collect();
        let mut o = vec![0.0; 4096];
        b.forward(&x, 8192, 4096, 4096, 4096, &mut o);
        assert!(o[2048..].iter().all(|v| v.abs() < 0.01));
    }
}
