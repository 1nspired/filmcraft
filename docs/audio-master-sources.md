# Programme master: public sources

This page lists every source behind FilmCraft's loudness meter, true-peak meter, compressor,
limiter, sidechain ducker and programme master in `crates/audio-dsp`. The work is clean-room
(AGENTS.md rule 23): it uses only the public standards, textbooks and papers listed here.

## Standards

| Source | Used for |
|---|---|
| ITU-R BS.1770-4 (10/2015), *Algorithms to measure audio programme loudness and true-peak audio level*, Annex 1 | K-weighting (pre-filter and RLB high-pass), channel weights, 400 ms gating blocks with 75 % overlap, the −70 LUFS absolute gate and the −10 LU relative gate |
| ITU-R BS.1770-4, Annex 2 and its Appendix 1 | True peak: at least 4× oversampling at 48 kHz, an interpolating low-pass, the absolute value of the oversampled signal |
| EBU R 128 (v5.0, 2023), *Loudness normalisation and permitted maximum level of audio signals* | Target loudness (−23 LUFS ±0.5 LU) and maximum true peak (−1 dBTP) as the default bar; other targets are parameters |
| EBU Tech 3341 v4.0 (21 Nov 2023), *Loudness Metering: "EBU Mode" metering to supplement EBU R 128* | Momentary (0.4 s) and short-term (3 s) windows, update rate of at least 10 Hz, and the minimum-requirement test signals 1 to 23 (Table 1) with their tolerances: ±0.1 LU for M, S and I, +0.2/−0.4 dB for true peak |
| EBU Tech 3342 v4 (21 Nov 2023), *Loudness Range: a measure to supplement EBU R 128 loudness normalisation* | Loudness range: short-term values, −70 LUFS absolute gate, −20 LU relative gate, 10th to 95th percentile, and test signals 1 to 6 (±1 LU) |
| EBU Tech 3343, *Guidelines for production of programmes in accordance with EBU R 128* | Practical guidance on loudness targets and true-peak headroom for delivery |

Test signals: the Tech 3341 and 3342 conformance signals defined by formula (Tech 3341 cases 1 to
6 and 9 to 23; Tech 3342 cases 1 to 4) are synthesised in the tests from those tables. Tech 3341
cases 7 and 8 and Tech 3342 cases 5 and 6 are authentic programme recordings that only exist as
EBU files; the tests do not include them and say so.

## Textbooks and papers

| Source | Used for |
|---|---|
| R. Bristow-Johnson, *Cookbook formulae for audio EQ biquad filter coefficients* (public note) | Biquad sections and the bilinear transform with frequency pre-warping |
| A. V. Oppenheim, R. W. Schafer, *Discrete-Time Signal Processing*, 3rd ed., Pearson 2010, ch. 4 (sampling-rate change, polyphase interpolation) and ch. 7 (window design) | The polyphase interpolator for true peak |
| J. F. Kaiser, "Nonrecursive digital filter design using the I0-sinh window function", *Proc. IEEE ISCAS*, 1974 | Kaiser window for the interpolation prototype |
| D. Giannoulis, M. Massberg, J. D. Reiss, "Digital Dynamic Range Compressor Design — A Tutorial and Analysis", *J. Audio Eng. Soc.* 60(6), 2012, pp. 399–408 | Compressor gain computer (threshold, ratio, soft knee), log-domain level detection, smooth attack/release, sidechain keying |
| U. Zölzer (ed.), *DAFX: Digital Audio Effects*, 2nd ed., Wiley 2011, ch. 4 "Nonlinear processing" | Limiter structure: look-ahead delay, peak hold, attack/release of the gain |
| J. D. Reiss, A. P. McPherson, *Audio Effects: Theory, Implementation and Application*, CRC Press 2014, ch. 6 "Dynamics processing" | Sidechain (keyed) ducking: gain reduction on one signal driven by another's level |
| D. Lemire, "Streaming Maximum-Minimum Filter Using No More than Three Comparisons per Element", *Nordic Journal of Computing* 13(4), 2006 | Running window maximum for the limiter's look-ahead hold |

## What was not used

- No GPL, LGPL or AGPL source was opened, including FFmpeg's.
- No other product's code, documentation of its internals, or reference implementation was read.
- The `ffmpeg` program is only run as an external measuring tool (its `ebur128` readings, in
  `crates/audio-dsp/tests/loudness_oracle.rs`); its code is not read or linked.

## The bar for the programme master

A mastered programme passes when, measured by this meter:

- integrated loudness is within 0.1 LU of the target;
- the maximum true peak is at or under the ceiling;
- the meter itself passes the formula-defined Tech 3341 and Tech 3342 signals above.

The master does not aim to match any other product sample for sample.
