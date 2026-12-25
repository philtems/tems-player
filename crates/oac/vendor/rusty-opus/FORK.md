# `oac-opus-core` — rusty-opus fork for OAC

This directory is a vendored copy of `rusty-opus` 1.2.1
(<https://github.com/Remade-With-Rust/rusty-opus>), BSD-3-Clause.
It is the SILK/CELT/Hybrid codec core of the `oac` crate.

The package is published internally as **`oac-opus-core`** (library
`oac_opus_core`), not as `rusty-opus`. This is deliberate: an application can
depend on the official `rusty-opus` crate and on `oac` at the same time
without Cargo treating the two codec cores as the same package. Do **not**
add a `[patch.crates-io]` entry redirecting `rusty-opus` to this fork: the
fork changes OAC's CELT entropy tables and is not RFC 6716 compatible.

## Why a fork?

OAC is derived from Opus, but its bitstream is not RFC 6716 compatible. The
following changes make the codec interoperate with liboac's OAC bitstream
(current `main`, 48 kHz mono/stereo paths).

### CELT entropy tables and budget thresholds

- `TRIM_ICDF` → `{119, 109, 85, 53, 30, 14, 6, 3, 2, 1, 0}`.
- `SPREAD_ICDF` → `{30, 28, 12, 0}`.
- `TAPSET_ICDF` → `{3, 2, 0}` with 4-bit `ftb` (the table is scaled to 16).
- The post-filter “off” flag is coded only when 18 bits remain; the “on”
  branch still needs 16. The decoder uses the same 18-bit gate.
- The trim symbol budget is `7 << BITRES` (was `6 << BITRES`).
- `tf_select` reserves its bit when `tell + logp + 1 <= budget`.

### CELT mode tables and pulse cache

The OAC 48 kHz mode has a different 19th band edge (`76` instead of `78`),
hence different `logN` values, and regenerated `cache_bits50`/`cache_caps50`
tables. `cache_index50` is indexed by the **band width N** (193 entries for
the 48 kHz mode), not by `(LM, band)`. `bits2pulses` and `pulses2bits` follow
that layout, and the no-split pulse choice now implements OAC's
`bust_safety` correction.

### Band splitting

- `quant_partition` carries OAC's per-channel `split_mem` state across bands
  and uses it to select the triangular vs uniform theta PDF.
- `bitexact_log2` / `bitexact_delta` replace the older
  `bitexact_log2tan` delta computation.
- `MAX_TF_TMP` is 192 samples (the largest OAC band width at LM=3).

### Multichannel and ambisonics

- `quant_all_bands_multi` is ported from `celt/bands.c`: C > 2 is coded
  independently per channel, band-major.
- The CELT decoder accepts OAC's external bandwidth signal through
  `decode_with_bands`, since the CELT payload has no bandwidth field of its
  own.
- CELT state/energy histories are sized for `channels.max(2)`, and the
  allocation fine-energy path uses `/ channels` instead of the stereo-only
  right shift.
- The PVQ table lookup now checks row boundaries (OAC bands can be 192 wide)
  and the PVQ construction arrays cover high pulse counts.
- `dynalloc_analysis` and coarse-energy two-pass buffers follow the channel
  count; the ambisonics flag makes pitch/transient analysis use channel 0.

## Upstream

Everything else is upstream `rusty-opus` 1.2.1. To update, replace this
directory with the new upstream source, then reapply the OAC changes above.
The public API is unchanged except where noted by the `oac` crate.
