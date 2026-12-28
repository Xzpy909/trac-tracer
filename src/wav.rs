//! Small WAV reader and writer: 16, 24 and 32 bit integers and 32 bit float in, 16 bit or float out.

pub struct Wav {
    pub rate: u32,
    /// One vector per channel, in 16-bit sample units.
    pub ch: Vec<Vec<f32>>,
}

pub fn read(d: &[u8]) -> Result<Wav, String> {
    let bad = || "not a usable WAV file".to_string();
    if d.len() < 12 || &d[..4] != b"RIFF" || &d[8..12] != b"WAVE" {
        return Err(bad());
    }
    let (mut at, mut fmt) = (12, None);
    while at + 8 <= d.len() {
        let len = u32::from_le_bytes(d[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &d[at + 8..(at + 8).saturating_add(len).min(d.len())];
        match &d[at..at + 4] {
            b"fmt " if body.len() >= 16 => {
                let u16_at = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
                let mut tag = u16_at(0);
                if tag == 0xfffe && body.len() >= 26 {
                    tag = u16_at(24);
                }
                fmt = Some((tag, u16_at(2) as usize, u32::from_le_bytes(body[4..8].try_into().unwrap()), u16_at(14)));
            }
            b"data" => {
                let (tag, n, rate, bits) = fmt.ok_or_else(bad)?;
                let size = bits as usize / 8;
                if n == 0 || size == 0 {
                    return Err(bad());
                }
                let mut ch = vec![Vec::with_capacity(body.len() / size / n); n];
                for f in body.chunks_exact(size * n) {
                    for (c, s) in ch.iter_mut().zip(f.chunks_exact(size)) {
                        c.push(match (tag, bits) {
                            (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32,
                            (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) as f64 / 65536.0) as f32,
                            (1, 32) => (i32::from_le_bytes(s.try_into().unwrap()) as f64 / 65536.0) as f32,
                            (3, 32) => Some(f32::from_le_bytes(s.try_into().unwrap()) * 32768.0)
                                .filter(|v| v.is_finite())
                                .unwrap_or(0.0)
                                .clamp(-1e6, 1e6),
                            _ => return Err(format!("WAV format {tag} with {bits} bits is not supported")),
                        });
                    }
                }
                return Ok(Wav { rate, ch });
            }
            _ => {}
        }
        at = (at + 8).saturating_add(len + (len & 1));
    }
    Err(bad())
}

pub fn write(w: &Wav, float: bool) -> Vec<u8> {
    let n = w.ch.len();
    let len = w.ch.first().map_or(0, |c| c.len());
    let size = if float { 4 } else { 2 };
    let bytes = (len * n * size) as u32;
    let mut o = Vec::with_capacity(bytes as usize + 44);
    o.extend(b"RIFF");
    o.extend(bytes.saturating_add(36).to_le_bytes());
    o.extend(b"WAVEfmt ");
    o.extend(16u32.to_le_bytes());
    o.extend((if float { 3u16 } else { 1 }).to_le_bytes());
    o.extend((n as u16).to_le_bytes());
    o.extend(w.rate.to_le_bytes());
    o.extend((w.rate * (n * size) as u32).to_le_bytes());
    o.extend(((n * size) as u16).to_le_bytes());
    o.extend((size as u16 * 8).to_le_bytes());
    o.extend(b"data");
    o.extend(bytes.to_le_bytes());
    for i in 0..len {
        for c in &w.ch {
            if float {
                o.extend((c[i] / 32768.0).to_le_bytes());
            } else {
                o.extend((c[i].round().clamp(-32768.0, 32767.0) as i16).to_le_bytes());
            }
        }
    }
    o
}
