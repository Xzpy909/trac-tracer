use crate::mdct::Bank;
use crate::model::Tables;
use crate::range::Decoder;
use crate::syntax::*;
use crate::wav::Wav;

/// Decode a whole file. Segments are independent apart from the overlap at their edges.
pub fn decode(data: &[u8]) -> Result<Wav, String> {
    let _ = Tables::get();
    let h = Header::read(data)?;
    let bands = Bands::new(h.rate);
    let groups = elements(h.channels as usize);
    let samples = h.samples as usize;
    let frames = h.frames();
    let mut d = &data[HEADER_LEN..];
    if frames.div_ceil(SEGMENT) * 4 > d.len() {
        return Err("file is cut short".into());
    }
    let mut out = vec![vec![0f32; samples]; h.channels as usize];
    let mut bank = Bank::new(MIN_BLOCK, SIZES);
    // The last block of each element waits for the size of the next one.
    let mut held: Vec<(usize, usize, Vec<Vec<f64>>)> = vec![];
    let mut acc: Vec<Vec<f64>> = vec![vec![0.0; 3 * FRAME]; h.channels as usize];
    let mut base = 0usize; // sample position of acc[FRAME]
    let mut last_size = SIZES - 1;
    let mut done = 0;

    let mut emit = |held: &mut Vec<(usize, usize, Vec<Vec<f64>>)>, acc: &mut Vec<Vec<f64>>, base: &mut usize, last: &mut usize, next: usize| {
        for (start, size, mut coef) in held.drain(..) {
            let m = MIN_BLOCK << size;
            while start >= *base + FRAME {
                for (a, o) in acc.iter_mut().zip(&mut out) {
                    // acc[0..FRAME] holds samples base - FRAME .. base, now complete
                    for (i, v) in a[..FRAME].iter().enumerate() {
                        if let Some(p) = (*base + i).checked_sub(FRAME + LEAD) {
                            if p < samples {
                                o[p] = *v as f32;
                            }
                        }
                    }
                    a.copy_within(FRAME.., 0);
                    a[2 * FRAME..].fill(0.0);
                }
                *base += FRAME;
            }
            for (c, a) in coef.iter_mut().zip(acc.iter_mut()) {
                bank.inverse(c, m, m.min(MIN_BLOCK << *last), m.min(MIN_BLOCK << next), &mut a[FRAME + start - *base - m / 2..]);
            }
            *last = size;
        }
    };

    while done < frames {
        let n = SEGMENT.min(frames - done);
        if d.len() < 4 {
            return Err("file is cut short".into());
        }
        let len = u32::from_le_bytes(d[..4].try_into().unwrap()) as usize;
        if d.len() < 4 + len {
            return Err("file is cut short".into());
        }
        let mut io = Decoder::new(&d[4..4 + len]);
        d = &d[4 + len..];
        let mut model = Model::new();
        let mut states: Vec<ElementState> = groups.iter().map(|g| ElementState::new(g.len(), &bands)).collect();
        let mut prev = SIZES - 1;
        let mut sizes = vec![];
        let mut block = Block::default();
        for f in 0..n {
            sizes.clear();
            model.partition(&mut io, prev, &mut sizes);
            let mut start = (done + f) * FRAME;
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
                emit(&mut held, &mut acc, &mut base, &mut last_size, size);
                held.push((start, size, coef));
                start += MIN_BLOCK << size;
                prev = size;
            }
        }
        done += n;
    }
    emit(&mut held, &mut acc, &mut base, &mut last_size, SIZES - 1);
    // flush
    let end = vec![vec![0.0; MIN_BLOCK]; h.channels as usize];
    for i in 1..=2 {
        held.push(((frames + i) * FRAME, 0, end.clone()));
        emit(&mut held, &mut acc, &mut base, &mut last_size, 0);
    }
    Ok(Wav { rate: h.rate, ch: out })
}
