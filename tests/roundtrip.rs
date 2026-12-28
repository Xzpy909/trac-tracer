use trac::{decoder::decode, encoder::encode, encoder::Params, wav::Wav};

/// A made-up piece: a chord that swells, a click twice a second and some hiss.
fn piece(channels: usize, seconds: f64, rate: u32) -> Wav {
    let n = (seconds * rate as f64) as usize;
    let mut seed = 1u32;
    let ch = (0..channels)
        .map(|c| {
            (0..n)
                .map(|i| {
                    let t = i as f64 / rate as f64;
                    seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                    let hiss = (seed >> 16) as f64 / 65536.0 - 0.5;
                    let chord: f64 = [220.0, 277.2, 329.6, 1318.5]
                        .iter()
                        .map(|f| (t * f * (1.0 + 0.001 * c as f64) * 6.2831853).sin())
                        .sum();
                    let since = t % 0.5;
                    (chord * 1500.0 * (0.6 + 0.4 * (t * 3.0).sin()) + hiss * (200.0 + 12000.0 * (-since * 60.0).exp())) as f32
                })
                .collect()
        })
        .collect();
    Wav { rate, ch }
}

fn snr(a: &[f32], b: &[f32]) -> f64 {
    let s: f64 = a.iter().map(|v| (*v as f64).powi(2)).sum();
    let e: f64 = a.iter().zip(b).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum();
    10.0 * (s / e).log10()
}

#[test]
fn keeps_length_channels_and_sound() {
    for (channels, rate, kbps) in [
        (1, 48000, 64.0),
        (2, 48000, 96.0),
        (2, 44100, 96.0),
        (3, 32000, 96.0),
        (6, 48000, 256.0),
        (8, 48000, 320.0),
    ] {
        let w = piece(channels, 2.0, rate);
        let d = encode(&w, kbps, &Params::default()).unwrap();
        let got = d.len() as f64 * 8.0 / 2.0 / 1000.0;
        assert!((got / kbps - 1.0).abs() < 0.03, "{channels} channels: asked {kbps}, got {got}");
        let o = decode(&d).unwrap();
        assert_eq!((o.rate, o.ch.len()), (rate, channels));
        for (a, b) in w.ch.iter().zip(&o.ch) {
            assert_eq!(a.len(), b.len());
            assert!(snr(a, b) > 9.0, "{channels} channels at {rate}: {:.1} dB", snr(a, b));
        }
    }
}

#[test]
fn short_silent_and_loud_input() {
    for n in [0usize, 1, 100, 4095, 4097] {
        let w = Wav {
            rate: 48000,
            ch: vec![vec![1000.0; n]; 2],
        };
        let o = decode(&encode(&w, 64.0, &Params::default()).unwrap()).unwrap();
        assert_eq!(o.ch[1].len(), n);
    }
    let silent = Wav {
        rate: 48000,
        ch: vec![vec![0.0; 48000]; 2],
    };
    let d = encode(&silent, 64.0, &Params::default()).unwrap();
    assert!(d.len() < 500, "silence takes {} bytes", d.len());
    assert!(decode(&d).unwrap().ch.iter().flatten().all(|v| v.abs() < 1.0));
    let loud = Wav {
        rate: 48000,
        ch: vec![(0..48000).map(|i| if i / 50 % 2 == 0 { 32767.0 } else { -32768.0 }).collect(); 2],
    };
    assert!(decode(&encode(&loud, 128.0, &Params::default()).unwrap()).unwrap().ch[0]
        .iter()
        .all(|v| v.is_finite()));
}

#[test]
fn longer_than_one_segment() {
    let w = piece(2, 95.0, 16000);
    let o = decode(&encode(&w, 48.0, &Params::default()).unwrap()).unwrap();
    // also right where the second segment starts
    let at = 352 * 4096 - 2048;
    {
        assert!(snr(&w.ch[0][at - 8000..at + 8000], &o.ch[0][at - 8000..at + 8000]) > 9.0);
    }
    assert!(snr(&w.ch[0], &o.ch[0]) > 9.0);
}

#[test]
fn damaged_files_do_not_crash() {
    let d = encode(&piece(2, 1.0, 48000), 64.0, &Params::default()).unwrap();
    for cut in [0, 3, 10, 20, 24, 100, d.len() - 1] {
        assert!(decode(&d[..cut]).is_err());
    }
    let mut seed = 7u32;
    for _ in 0..150 {
        let mut x = d.clone();
        for _ in 0..3 {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            // past the header, which has its own checks
            let i = 21 + (seed >> 8) as usize % (x.len() - 21);
            x[i] ^= 1 << (seed % 8);
        }
        let _ = decode(&x);
    }
    let mut newer = d.clone();
    newer[4] = 99;
    assert!(decode(&newer).is_err());
}

/// A stored file must keep decoding to the same sound. Run with MAKE_DATA=1 to write it again,
/// which is allowed only while the format is version 0.
#[test]
fn stored_file_still_plays() {
    let (file, sound) = ("tests/data/v0.trac", "tests/data/v0.wav");
    if std::env::var("MAKE_DATA").is_ok() {
        let d = encode(&piece(2, 1.0, 48000), 64.0, &Params::default()).unwrap();
        std::fs::write(sound, trac::wav::write(&decode(&d).unwrap(), false)).unwrap();
        std::fs::write(file, d).unwrap();
    }
    let got = decode(&std::fs::read(file).unwrap()).unwrap();
    let want = trac::wav::read(&std::fs::read(sound).unwrap()).unwrap();
    for (a, b) in got.ch.iter().flatten().zip(want.ch.iter().flatten()) {
        assert!((a.clamp(-32768.0, 32767.0) - b).abs() < 1.0);
    }
}
