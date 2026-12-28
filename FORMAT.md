# The .trac format, version 0

Version 0 is the prototype. Files made with it may stop playing at any time; from version 1 on, every released version stays playable.
The code is the exact definition (`src/syntax.rs`, `src/envelope.rs`, `src/model.rs`, `src/range.rs`); this page explains it.

## File

| Bytes | What |
|---|---|
| 4 | `TRAC` |
| 1 | format version, 0 |
| 1 | channels |
| 4 | sample rate |
| 8 | samples per channel |
| 2 | pull of decoded values towards zero, signed, 1/256 step: smallest value, larger values |
| 1 | share of missing energy restored by scaling instead of noise, 1/255 |
| rest | segments |

Numbers are little endian. A segment holds up to 352 frames of 4096 samples (30 s at 48 kHz) and is two parts, each a 4-byte length and that many bytes: the sound, then the loudness gains. Every segment starts with fresh probabilities, so playback can start at any segment. The first 2048 decoded samples are lead-in and are dropped.

## Channels

Channels are coded in pairs or alone. Stereo is one pair. 5.1 (FL FR C LFE BL BR) is front pair, C, LFE, back pair; 7.1 adds a side pair. Other counts are coded one by one. Only stereo has been tuned.

## Sound

1. A frame is one block of 4096 samples or is split in halves, again and again, down to 64. All channels share the split.
2. Each block is an MDCT. Neighbouring blocks overlap over the length of the shorter one, centred on their border.
3. The spectrum up to 20.3 kHz is cut into up to 28 bands. Each band of a pair is rotated by one of 16 angles: 0 is left/right, 4 is mid/side.
4. A band is either coded with a step size (1.5 dB apart), or only has a noise level (3 dB apart).
5. Coded values use two interleaved quantisers. In states 0 and 1 a value `q` means `q` steps, in states 2 and 3 it means `q` minus half a step, or zero. Whether `q` is odd picks the next state.
6. Each coded band with zeros says how much energy they are missing. It is given back partly by scaling the band, partly as noise on the zeros.

## Loudness gains

After decoding, the sound from 1.1 to 20.3 kHz is corrected in slots of 512 samples and 15 regions, with gains 1.5 dB apart (at most 18 dB). They are applied in an MDCT of 256. This undoes the smearing of long blocks and errors in loudness. Slots that a block shorter than 512 samples reaches into (give or take 128 samples) have no gains and none are stored: such blocks mark an attack, and a gain would blur it.

## Packing

Everything is coded as yes/no decisions with an arithmetic coder. The probability of each comes from several adaptive tables, chosen by what is already known (neighbours in frequency, the previous blocks, the other channel) and mixed by weights that also adapt. This part is integer arithmetic, apart from products and sums of 64-bit floats that every machine rounds the same way. `src/priors.bin` is the starting state, learned from the tuning clips; it is part of the format.
