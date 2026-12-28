use crate::envelope;
use crate::mdct::Bank;
use crate::range::Decoder;
use crate::syntax::*;
use crate::wav::Wav;

/// Overlap-add of blocks into samples. Used by the decoder, and by the encoder to hear its own result.
pub struct Synth {
    bank: Bank,
    /// The latest block waits here for the size of the next one.
    held: Option<(usize, usize, Vec<Vec<f64>>)>,
    acc: Vec<Vec<f64>>,
    base: usize,
    last: usize,
    pub out: Vec<Vec<f32>>,
}

impl Synth {
    pub fn new(channels: usize) -> Self {
        Synth {
            bank: Bank::new(MIN_BLOCK, SIZES),
            held: None,
            acc: vec![vec![0.0; 3 * FRAME]; channels],
            base: 0,
            last: SIZES - 1,
            out: vec![vec![]; channels],
        }
    }

    fn emit(&mut self, next: usize) {
        let Some((start, size, mut coef)) = self.held.take() else { return };
        let m = MIN_BLOCK << size;
        while start >= self.base + FRAME {
            self.shift();
        }
        for (c, a) in coef.iter_mut().zip(self.acc.iter_mut()) {
            self.bank.inverse(
                c,
                m,
                m.min(MIN_BLOCK << self.last),
                m.min(MIN_BLOCK << next),
                &mut a[FRAME + start - self.base - m / 2..],
            );
        }
        self.last = size;
    }

    /// `acc[0..FRAME]` is complete: hand it out. The first one lies before the start.
    fn shift(&mut self) {
        for (a, o) in self.acc.iter_mut().zip(&mut self.out) {
            if self.base > 0 {
                o.extend(a[..FRAME].iter().map(|&v| v as f32));
            }
            a.copy_within(FRAME.., 0);
            a[2 * FRAME..].fill(0.0);
        }
        self.base += FRAME;
    }

    pub fn push(&mut self, start: usize, size: usize, coef: Vec<Vec<f64>>) {
        self.emit(size);
        self.held = Some((start, size, coef));
    }

    /// All samples, with the lead-in still in front.
    pub fn finish(mut self) -> Vec<Vec<f32>> {
        self.emit(SIZES - 1);
        self.shift();
        self.shift();
        self.out
    }
}

/// Decode a whole file.
pub fn decode(data: &[u8]) -> Result<Wav, String> {
    let h = Header::read(data)?;
    let bands = Bands::new(h.rate);
    let groups = elements(h.channels as usize);
    let frames = h.frames();
    let short = || "file is cut short".to_string();
    let mut d = &data[HEADER_LEN..];
    if frames.div_ceil(SEGMENT) * 8 > d.len() {
        return Err(short());
    }
    let mut synth = Synth::new(h.channels as usize);
    let mut gains: Vec<envelope::Gains> = vec![vec![]; h.channels as usize];
    let mut calm = envelope::Calm::default();
    let mut done = 0;
    while done < frames {
        let n = SEGMENT.min(frames - done);
        let mut part = || -> Result<&[u8], String> {
            let len = d.get(..4).ok_or_else(short)?;
            let len = u32::from_le_bytes(len.try_into().unwrap()) as usize;
            let p = d[4..].get(..len).ok_or_else(short)?;
            d = &d[4 + len..];
            Ok(p)
        };
        let mut io = Decoder::new(part()?);
        let mut io2 = Decoder::new(part()?);
        let mut model = Model::new();
        let mut states: Vec<ElementState> = groups.iter().map(|g| ElementState::new(g.len(), &bands)).collect();
        let mut prev = SIZES - 1;
        let mut sizes = vec![];
        let mut block = Block::default();
        for f in done..done + n {
            sizes.clear();
            model.partition(&mut io, prev, &mut sizes);
            let mut start = f * FRAME;
            for &size in &sizes {
                let mut coef = vec![vec![]; h.channels as usize];
                for (g, st) in groups.iter().zip(&mut states) {
                    block.size = size;
                    model.block(&mut io, st, &bands, &mut block, None);
                    let mut o = vec![vec![]; g.len()];
                    reconstruct(&block, st, &bands, &h, &mut o);
                    for (&c, o) in g.iter().zip(o) {
                        coef[c] = o;
                    }
                }
                calm.block(start, MIN_BLOCK << size);
                synth.push(start, size, coef);
                start += MIN_BLOCK << size;
                prev = size;
            }
        }
        let slots = done * envelope::PER_FRAME..(done + n) * envelope::PER_FRAME;
        for g in &mut gains {
            g.resize(slots.end, [0; envelope::REGIONS]);
        }
        envelope::code(&mut model.env, &mut io2, &mut gains, &calm, slots);
        done += n;
    }
    let mut ch = synth.finish();
    for (x, g) in ch.iter_mut().zip(&gains) {
        envelope::apply(x, g, h.rate);
        x.drain(..LEAD);
        x.truncate(h.samples as usize);
    }
    Ok(Wav { rate: h.rate, ch })
}
