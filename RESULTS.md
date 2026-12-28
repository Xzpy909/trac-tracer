# .trac prototype against Opus 1.6.1

## Second version

After the first listening test two faults were fixed:

- **Blurred attacks.** The loudness gains spread attacks over about 10 ms, and the shortest block (2.7 ms) was still too long. Gains are now off around attacks and blocks go down to 1.3 ms.
- **A wash of reverb or wind.** Above 7 kHz the noise that replaces quiet detail made the stereo image too wide.

| Sound added in the 12 ms before each hit, above 2 kHz, in dB | Opus 48 | first 48 | second 48 | Opus 64 | first 64 | second 64 |
|---|---|---|---|---|---|---|
| Castanets | 1.3 | 2.9 | 1.1 | 1.2 | 2.3 | 0.8 |
| Claves (tuning clip) | 6.5 | 6.6 | 0.8 | 3.9 | 5.8 | 0.6 |
| Clapping (tuning clip) | 1.2 | 4.1 | 0.5 | 1.0 | 3.3 | 0.4 |

The difference between left and right was too loud by 1.6 dB at 11 to 16 kHz in 8 fresh songs at 48 kbps; it is now 0.3 dB. Opus makes it 7.7 dB too quiet.

Scores on 16 fresh songs that neither version had been measured on, .trac with 10% less than Opus's real bitrate. Averages; higher is better:

| Asked | | kbps | Zimtohrli (max 5) | 2f-model (max 100) | ViSQOL (max 5) | PEAQ (max 0) |
|---|---|---|---|---|---|---|
| 48 | Opus | 50.0 | 4.654 | 69.3 | 4.268 | −1.25 |
| | first version | 45.0 | 4.706 | 75.7 | 4.491 | −1.21 |
| | second version | 45.0 | 4.697 | 74.1 | 4.464 | −1.23 |
| 64 | Opus | 66.5 | 4.776 | 78.4 | 4.372 | −0.70 |
| | first version | 59.8 | 4.811 | 88.1 | 4.547 | −0.85 |
| | second version | 59.8 | 4.806 | 85.6 | 4.532 | −0.86 |
| 96 | Opus | 99.5 | 4.893 | 98.9 | 4.498 | −0.33 |
| | second version | 89.6 | 4.908 | 98.8 | 4.612 | −0.40 |

- All four scores are slightly lower than for the first version. The changes follow what was heard, not the scores. Whether that was right is for the next listening test.
- PEAQ prefers Opus on 13 of 16 songs at 64 and 14 of 16 at 96.
- Castanets are no longer an unseen clip: the pre-attack measurement above was also looked at while the fix was made. The settings themselves were judged on the tuning clips.

## First version

### Listening test

One listener, 14 blind rounds (7 clips at 48 and 64, .trac with 10% less): .trac preferred 4 times, Opus 5 times, no difference 5 times. By the rule set beforehand (Opus must not be preferred in more than half of the rounds) .trac passed, narrowly.

- .trac preferred: choir at 48 and 64, glockenspiel at 48, soul at 64.
- Opus preferred: jazz at 48 and 64, castanets at 48 and 64, soul at 48.
- Marked as broken: .trac on castanets at 48 and 64, soul at 48 and jazz at 48; Opus on choir, soul and glockenspiel at 48.

### Scores

Stereo music, 29 clips of up to 12 seconds that were never used for tuning. Opus ran through `opusenc` with default settings. Each clip was then made as .trac with 10% (or 20%) less than the real bitrate Opus used for it, counting the whole .trac file but only the audio packets of Opus. Averages; higher is better everywhere.

| Asked | | kbps | Zimtohrli (max 5) | 2f-model (max 100) | ViSQOL (max 5) | PEAQ (max 0) |
|---|---|---|---|---|---|---|
| 48 | Opus | 52.4 | 4.657 | 70.8 | 4.215 | −1.23 |
| | .trac, 10% less | 47.2 | 4.706 | 76.8 | 4.500 | −1.13 |
| | .trac, 20% less | 41.9 | 4.651 | 72.8 | 4.473 | −1.31 |
| 64 | Opus | 69.1 | 4.768 | 79.1 | 4.307 | −0.70 |
| | .trac, 10% less | 62.2 | 4.816 | 87.9 | 4.564 | −0.76 |
| | .trac, 20% less | 55.2 | 4.775 | 83.2 | 4.537 | −0.91 |
| 96 | Opus | 102.6 | 4.894 | 97.4 | 4.480 | −0.33 |
| | .trac, 10% less | 92.4 | 4.916 | 99.9 | 4.632 | −0.33 |
| | .trac, 20% less | 82.1 | 4.892 | 98.5 | 4.614 | −0.44 |

With 10% less, .trac is ahead on both metrics it was tuned on (Zimtohrli, 2f-model) at all three bitrates, and on ViSQOL, which it was not tuned on.

What speaks against it:

- PEAQ sees no gain. At 64 it rates Opus slightly higher on 26 of 29 clips, although the average difference is small (0.06 ± 0.12).
- Castanets, the hardest attacks in the set, are worse than Opus at 48 and 64 (2f-model 75 against 97 at 48).
- With 20% less, Zimtohrli is about level and PEAQ is worse.
- Metrics can be fooled, above all those a codec was tuned on. The listening test outranks them.
- Only stereo music was tested. Speech, mono and surround work but were not tuned or compared.

Speed on one core of a cloud machine: a 4-minute song took 43 seconds to encode and 3 seconds to decode. Encoding it took about 500 MB of memory, and this grows with length.
