# trac

An audio format of our own, for music at low bitrates. It is a prototype: version 0 files may stop playing with later versions.

```
cargo build --release
target/release/trac encode in.wav out.trac --bitrate 64
target/release/trac decode out.trac out.wav
```

`--bitrate` is the average over the whole file, all channels together. Loud or busy moments get more.

- [FORMAT.md](FORMAT.md) describes the file.
- [RESULTS.md](RESULTS.md) compares it with Opus.
- [NOTICE](NOTICE) has the copyright line and credits outside sources.

## Tests

`cargo test --release` checks the code. The comparison with Opus needs about 1 GB of tools and clips outside the repository:

```
bench/setup.sh /tmp/bench                                        # once, Ubuntu 24.04, as root
/tmp/bench/venv/bin/python bench/clips.py /tmp/bench             # once
/tmp/bench/venv/bin/python bench/compare.py /tmp/bench tune
/tmp/bench/venv/bin/python bench/compare.py /tmp/bench unseen    # for final results only
```

Change the encoder by looking at the `tune` clips only. The `unseen` clips are there to catch settings that fit the tuning clips and nothing else.

After a change to the bitstream, learn the starting probabilities again: empty `src/priors.bin`, build, run
`trac train new.bin 48,64,96 /tmp/bench/ref/tune_*.wav`, put the result in its place and build again.
