use std::fs;
use trac::{decoder, encoder, syntax::Model, wav};

const HELP: &str = "trac encode IN.wav OUT.trac [--bitrate KBPS] [--set NAME=VALUE]...
trac decode IN.trac OUT.wav [--float]
trac train OUT.bin KBPS[,KBPS...] IN.wav...    (learn the starting probabilities)";

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut files, mut kbps, mut float) = (vec![], 96.0, false);
    let mut p = encoder::Params::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--bitrate" => {
                kbps = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0.0)
                    .ok_or("--bitrate needs a number")?
            }
            "--float" => float = true,
            "--set" => {
                let (n, v) = it.next().and_then(|v| v.split_once('=')).ok_or("--set needs NAME=VALUE")?;
                p.set(n, v.parse().map_err(|_| format!("bad value for {n}"))?)?;
            }
            _ => files.push(a.as_str()),
        }
    }
    let read = |f: &str| fs::read(f).map_err(|e| format!("{f}: {e}"));
    let save = |f: &str, d: Vec<u8>| fs::write(f, d).map_err(|e| format!("{f}: {e}"));
    match files[..] {
        ["encode", i, o] => save(o, encoder::encode(&wav::read(&read(i)?)?, kbps, &p)?),
        ["decode", i, o] => save(o, wav::write(&decoder::decode(&read(i)?)?, float)),
        ["train", o, rates, ref ins @ ..] if !ins.is_empty() => {
            let mut m = Model::blank();
            for i in ins {
                let w = wav::read(&read(i)?)?;
                for r in rates.split(',') {
                    encoder::encode_with(&w, r.parse().map_err(|_| "bad bitrate")?, &p, Some(&mut m))?;
                }
            }
            save(o, m.save())
        }
        _ => Err(HELP.into()),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
