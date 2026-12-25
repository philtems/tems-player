# automix (vendored subset)

Vendored subset of the `automix` crate version 2.0.1 (GPL-3.0-only, author:
volt / vvvooolt), used for smart crossfade planning in TeMS Player.

Only the pure-DSP analysis and transition planning modules are included:

- `analyzer` (BPM, beats, key, loudness/energy curves)
- `matcher` (`TransitionPointFinder`)
- `types`, `dsp`, `music_theory`

The upstream `mixer` module (`Deck`, `Crossfader`, RubberBand FFI) and its
`build.rs` link directive are intentionally omitted so the player does not
depend on the native RubberBand library. The original crate source is available
at <https://crates.io/crates/automix/2.0.1>.
