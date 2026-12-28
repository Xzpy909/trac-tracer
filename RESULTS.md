# .trac prototype against Opus 1.6.1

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
- Metrics can be fooled, above all those a codec was tuned on. No listening test has been done yet, and that outranks this page.
- Only stereo music was tested. Speech, mono and surround work but were not tuned or compared.

Speed on one core of a cloud machine: a 4-minute song took 43 seconds to encode and 3 seconds to decode. Encoding it took about 500 MB of memory, and this grows with length.
