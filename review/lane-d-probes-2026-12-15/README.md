# Lane D original probes (2026-12-15)

Review evidence for FilmCraft #99 / Poema #985 (and the earlier #977 review at a716fb43).
Text only: probe diffs, probe test, and their logs. Cargo dependency lines were dropped from the logs.

- `review-977-a716fb43/` — crossfade seam probe (`rust-probe.diff`, `rust-xf-seam.log`) and the sawtooth probe (`zz-sawtooth-probe.test.mjs`, `sawtooth.txt`).
- `review-99-985/` — seam / crossfade / speed-seam / read-law probe (`rust-probe-5fb55ab9.diff`), its runs at 5fb55ab9 and the e0f82d08 baseline, the varispeed block-split probe, and speed-seam tables for both readers.

Apply a `.diff` to a FilmCraft checkout with `git apply`, then run `cargo test -p render` for the named tests.
Not for merging into main.
