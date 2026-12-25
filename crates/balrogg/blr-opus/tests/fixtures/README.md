# Opus entropy-coder vectors

`ec_vectors.txt` is produced by `rust/tools/ec-vectors.c`, which links the real
C sources from balrogg 1.7 (upstream `f7f2ca7`):

```sh
rust/tools/gen-fixtures.sh
```

The C harness compiles `src/opus/parse/entenc.c` and `entdec.c` with
`orec_mode = OREC_OFF`, so it exercises the plain libopus range coder used by
balrogg, but not the recording layer. It emits three vectors:

| Vector | Covers |
| --- | --- |
| `basic` | `ec_enc_bit_logp`, `ec_enc_icdf`, `ec_enc_icdf16`, `ec_enc_uint` (small), `ec_encode` / `ec_decode_bin` + update |
| `uint` | large `ec_enc_uint` / `ec_dec_uint` (raw low bits at the end) |
| `bits` | `ec_enc_bits` / `ec_dec_bits` |

Each line records `storage`, the forward `offs`, the raw-bit tail length
`end`, the front/tail hex, and the complete zero-padded buffer. The Rust test
rebuilds the full buffer, so the final partial raw-bit byte (stored just before
the tail by `ec_enc_done`) is preserved.

`basic_ok`, `uint_ok` and `bits_ok` are the C decoder's self-checks;
`tell`/`tell_frac` on `basic_ok` are the C values for `ec_tell` and
`ec_tell_frac` after the last symbol.

## CELT mode tables

`celt_tables.txt` is produced by `rust/tools/celt-vectors.c`, which links the
real `celt_modes.c` and calls the `celt.h` inline helpers:

* `get_pulses(i)` for `i = 0..255`;
* `bits2pulses_search(mode, band, LM, bits)` for eight sampled bands,
  `LM = 0..3`, `bits = 0..300`;
* `pulses2bits(mode, band, LM, pulses)` up to each row's pulse cap.

The Rust test compares the ported mode tables and search directly to these
values. `celt_tables.txt` carries the op-log-like `# generated` header added
by `gen-fixtures.sh`; lines starting with `#` are ignored by the parser.

## CELT bit allocation

`celt_rate.txt` is produced by `rust/tools/celt-rate-vectors.c`, which links
the real `celt_rate.c`, `celt_modes.c`, `entdec.c` and `entenc.c`. It runs 192
parameter combinations (`start` 0/17, `C` 1/2, `LM` 0..3, `alloc_trim` 0/3/6/9,
`total` 120/420/720) from a fixed 256-byte stream (byte `i` is
`(i * 73 + 17) & 0xff`). For each case it records the allocation results:
`codedBands`, `balance`, `intensity`, `dual_stereo`, and the 21-band `pulses`,
`ebits` and `fine_priority` arrays. The Rust test rebuilds the same offsets,
caps and stream and compares every value.

## CELT energy operations

`celt_energy.txt` is produced by `rust/tools/celt-energy-vectors.c`, which
links the real `celt_energy.c`, `celt_laplace.c`, `celt_modes.c`, `entdec.c`
and `entenc.c` in `OREC_ANALYZE` mode. The `om_*` stubs print every model
operation plus the `orec_*` context (band, channel, intra, fine-bit count).
Seven cases cover the coarse-energy Laplace/small-ICDF/bit budget branches,
fine energy with and without the storage budget, and finalise with one and two
channels. The Rust test replays the same calls with a recording model and
compares every op and context field.

## CELT band/PVQ operations

`celt_bands.txt` is produced by `rust/tools/celt-bands-vectors.c`, which
links the real `celt_bands.c` (plus `celt_cwrs.c`, `celt_laplace.c` and the
entropy coder) in `OREC_ANALYZE` mode. It builds the `celt_b2p`/`celt_split`
tables exactly like `celt_dec.c`, then runs `quant_all_bands` over 48
combinations of `C`, `LM`, short blocks, dual stereo and intensity from a
fixed byte stream. Every `om_*` operation is printed with the full `orec_*`
context (band, PVQ N/K/offset/role, split depth, pB/pb, TF change, frame).
The Rust test ports the recursive split/theta/PVQ path and compares all 1,148
operations.

## Top-level CELT frame decode

`celt_dec.txt` is produced by `rust/tools/celt-dec-vectors.c`, which links the
real `celt_dec.c` and every CELT stage in `OREC_ANALYZE` mode. It covers
1/2 channels, frame sizes 120/240/480/960 and four packet lengths, resetting
the `orec_*` globals between cases. Every operation is printed with the full
context and an FNV-1a hash of `orec_fq`/`orec_fpri`. The Rust test drives
`celt_decode_with_ec` through the hook layer and matches all 6,140 operations,
the final range state and the fq/fpri hashes.

## CELT-only Opus packet decode

`celt_packets.bin` holds 30 length-prefixed CELT-only, single-frame packets
extracted from `tests/data/celt_st_128k.opus`. `opus_dec.txt` is produced by
`rust/tools/opus-dec-vectors.c`, which links the real `opus_dec.c` and every
`src/opus/parse` source, then runs `opus_decode` in `OREC_ANALYZE` mode with a
fresh decoder and reset `orec_*` globals per packet. The Rust test exercises
packet parsing, the CELT start/end-band setup and the per-frame hook reset,
and matches all 12,945 operations.

## SILK packet decode

`silk_packets.bin` holds 20 SILK-only packets extracted from
`tests/data/silk_speech_12k.opus`. `silk.txt` is produced by
`rust/tools/silk-vectors.c`, which links the real `silk_*.c` decoder and runs
`silk_Decode` in `OREC_ANALYZE` mode with a fresh decoder per packet. It
covers VAD/LBRR headers, NLSF indices, gains, pitch, LTP, shell-coded pulses,
signs, stereo prediction and multi-frame packets. The Rust test matches all
11,773 operations and the (mostly zero) `orec_*` context.

## Full Opus packet decode

`opus_silk.txt` and `opus_hyb.txt` are produced by the same
`opus-dec-vectors` harness, using the SILK packets and 20 hybrid packets from
`tests/data/hyb_mono_40k.opus` (`hyb_packets.bin`). They exercise the full
`opus_decode` path: SILK, CELT, hybrid, redundancy subframes, mode
transitions and the `F5`/`F2_5` frame sizes. The Rust test matches the
operation/context stream for all three datasets (CELT, SILK, hybrid) in
`tests/opus_dec.rs`.

## balrogg model layer

`model_ops.txt` and `model_bits.bin` are produced by
`tools/model-vectors.c`, which drives the real `src/opus/*.c` model with a
fixed operation list (base configuration 245), then stores the operation
stream, the per-operation range-coder fingerprints, five synthetic frame
patches and two comment packets. `tests/model.rs` replays the operations
through `model::Balrogg` and checks both the encoder bytes and the decoder
values.

`silk_l1.blr` is a level-1 archive made by the C binary from
`tests/data/silk_speech_12k.opus`; `tests/unpack.rs` expands it, compares the
result with the original Ogg file, and recompresses the file byte-for-byte
against the C archive.

`celt_c245.blr`, `hyb_c245.blr` and `silk_mono_c245.blr` are produced by
`tools/opus-pack245.c`, which forces the C encoder to configuration 245.
`tests/c245.rs` checks that the Rust packer reproduces the compressed stream
(the C API leaves the header CRC at zero) and that the Rust unpacker expands
the C archives. `celt_c263.blr` is the same CELT input forced to
configuration 263, covering the flat PVQ level-6 path.  The `*_c272.blr`
fixtures are produced by `tools/opus-pack272.c` and cover the plain tree
PVQ path; `*_c287.blr` (from `tools/opus-pack287.c`) cover the side-context
tree path, `*_c288.blr` (from `tools/opus-pack288.c`) add the blended split
model, and `*_c295.blr` through `*_c299.blr` (from `tools/opus-packcfg.c`) add
the mixed split model and the faster side/blend rates.  The `*_c37x` and
`*_c38x` fixtures (also from `tools/opus-packcfg.c`) cover the `oz` side
coder, including its tree and partial-stream modes.  `*_c342.blr` and
`*_c364.blr` cover the ACM configurations, including 348; `*_c301.blr`
cover the RULE/tuning configurations; `*_c307` .. `*_c333` cover the
advanced side-context configurations; `*_c312` .. `*_c339` cover the
low-level side configurations; the remaining `*_c38x` files cover the
TREEZ `oz` variants.