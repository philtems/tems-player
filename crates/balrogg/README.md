# balrogg-rs

Version **2026.1.0** — Opus, MP3 and Vorbis are implemented by the unified
`blr` API.  Author: Philippe TEMESI — <https://www.tems.be>.

A pure-Rust implementation of [balrogg](../README.md)'s archive format, aimed
at embedding in audio encoders (compress after Opus/MP3/Vorbis encoding) and
players (expand before playback).

**Status: Opus, MP3 and Vorbis are implemented.** The shared foundation (the
model range coder, the `.blr` containers and both checksums) is validated
byte-for-byte against the C 1.7 implementation. All Opus configurations in the
1.7 table are modelled; CELT-only, SILK-only and hybrid archives recompress
byte-identically and the Rust unpacker expands the C archives. The MP3 `z`
engine, walkers and reference effort levels are complete. Vorbis packs and
unpacks configuration-112 archives byte-for-byte, including chained streams
and files above 1 MiB. See [`CHANGELOG.md`](CHANGELOG.md) for the detailed
implemented/remaining status.

## Unified API

`blr::pack` / `blr::unpack` expose the application-level API:

```rust
let archive = blr::pack(&opus_bytes, blr::Codec::Opus)?;
let restored = blr::unpack(&archive)?;
```

`Codec::Opus`, `Codec::Mp3` and `Codec::Vorbis` are supported. `pack_opus`,
`pack_mp3` and `pack_vorbis` let callers choose an explicit model
configuration.

## Format target

The crate implements the archive format produced by **balrogg 1.7** (upstream
commit `f7f2ca7`). balrogg explicitly does not guarantee archive compatibility
between releases, and the header has no useful version discriminator
(`ARC_VERSION` is `0` in every release), so:

* the tables and model semantics of 1.7 are frozen in this workspace;
* archives from other releases are treated as unsupported rather than guessed;
* the upstream commit is recorded in `blr-core/tests/fixtures/`.

When upstream moves to 2.0, a new decoder version can coexist behind a Cargo
feature or a new major version.

The implemented milestones and remaining limitations are tracked in
[`CHANGELOG.md`](CHANGELOG.md).

## Layout

```
rust/
  Cargo.toml                 workspace
  blr-core/                  shared codecs, no codec-specific logic
    src/rc.rs                model range coder + adaptive bit models
    src/archive.rs           .blr Ogg container (parse/serialise)
    src/mp3.rs               .blr MP3 container (parse/serialise)
    src/crc32c.rs            archive CRC
    src/ogg_crc.rs           Ogg page CRC
    tests/                   golden vectors + fixture archives
  blr-mp3/                   MP3 support (parser, z codec and walkers)
    src/header.rs            MPEG frame headers (mh_parse)
    src/scan.rs              frame runs, segmentation, sniffing
    src/walk/mod.rs          walker stream framing and .z payloads
    src/walk/mc.rs           direct context-mixing walker
    src/walk/fz.rs           symbolic walker
    src/walk/mw.rs           walker frame state machine
    src/z/rc.rs              z range coder and counter models
    src/z/rates.rs           adaptive rate tables
    src/z/bits.rs            bit buffer reader/writer
    src/z/coef.rs            coefficient context model
    src/z/frame.rs           MP3 frame layout and header helpers
    src/z/huff.rs            Huffman/spectrum coding
    src/z/mix.rs             logistic mixing helpers
    src/z/scf.rs             MPEG-1/LSF scalefactor models
    src/z/sideinfo.rs        raw side-information coding
    src/z/side.rs            adaptive header/side model
    src/z/part23.rs          part2/part3 length model
    src/z/model.rs           frame orchestration, ANC and MDB
    src/z/maindata.rs        raw scalefactor + spectrum coding
    src/z/zreader.rs         sliding-window frame reader
    src/z/zwriter.rs         direct frame writer
    src/z/zcodec.rs          complete .z container pack/unpack
    src/z/hufftab.rs         Huffman tables (generated)
    src/z/tables.rs          shared MP3 tables (generated)
  blr-vorbis/                Vorbis support
    src/model.rs             adaptive field model
    src/cm.rs                context-mixing bit coder
    src/codebook.rs          setup codebooks and Huffman trees
    src/comment.rs           Vorbis comment header
    src/comment_codec.rs     model-coded comment codec
    src/audio.rs             audio codebook/floor/residue and effort codecs
    src/floor.rs             floor type 1 parser
    src/residue.rs           residue parser
    src/mapping.rs           mapping and mode parser
    src/io.rs                little-endian packet bit I/O
    src/dict.rs              setup-header dictionary
    src/setup.rs             identification header and setup structures
    src/setup_codec.rs       identification and setup-header coding
    src/ogg.rs               Ogg pages and page-header model
    src/pack.rs              Vorbis to .blr packer
    src/unpack.rs            .blr to Vorbis unpacker
    src/tier.rs              size/header-driven coding tiers
    src/config.rs            reference configurations and effort table
  blr-opus/                  Opus support
    src/ec.rs                libopus range coder (ec_dec / ec_enc)
    src/laplace.rs           CELT coarse-energy Laplace model
    src/trace.rs             OREC_S_* sites and op records
    src/hooks.rs             oe_* hook layer (analyze log, synth replay)
    src/celt/mod.rs          CELT mode, pulse search
    src/celt/rate.rs         bit allocation (clt_compute_allocation)
    src/celt/energy.rs       coarse/fine/final energy decoding
    src/celt/bands.rs        split/theta/PVQ band decoding
    src/celt/dec.rs          top-level CELT frame decode
    src/celt/context.rs      per-operation CELT model context
    src/opus/packet.rs       Opus packet parsing
    src/opus/dec.rs          full Opus packet decode (SILK/CELT/hybrid)
    src/opus/pack.rs         Ogg Opus -> .blr compression
    src/opus/unpack.rs       .blr Opus archive expansion
    src/model/               balrogg model (ctx, frame, comment, PVQ)
    src/silk/mod.rs          SILK state and constants
    src/silk/dec.rs          SILK indices/pulses/signs decoder
    src/silk/tables.rs       SILK tables extracted from the C tree
    src/celt/cwrs.rs         PVQ codeword counts
    src/celt/tables.rs       mode tables extracted from the C tree
    tests/                   C entropy/mode vectors + hook round-trip
  tools/gen-fixtures.sh      regenerate fixtures from the C oracle
  tools/model-vectors.c      model-layer differential vectors
  tools/rc-vectors.c         model range-coder vector generator
  tools/ec-vectors.c         libopus entropy-coder vector generator
  tools/celt-vectors.c       CELT mode/pulse table vector generator
  tools/celt-rate-vectors.c  CELT bit-allocation vector generator
  tools/celt-energy-vectors.c  CELT energy-op vector generator
  tools/celt-bands-vectors.c   CELT band/PVQ op vector generator
  tools/celt-dec-vectors.c     CELT frame-decode vector generator
  tools/opus-dec-vectors.c     CELT-only Opus packet vector generator
  tools/silk-vectors.c         SILK packet vector generator
  tools/mp3-scan-vectors.c     MP3 segmentation vector generator
  tools/zrc-vectors.c          MP3 z range-coder vector generator
  tools/zhuff-vectors.c        MP3 z Huffman/spectrum vector generator
  tools/zcoef-vectors.c        MP3 z coefficient-model vector generator
  tools/zscf-vectors.c         MP3 z scalefactor-model vector generator
  tools/zsideinfo-vectors.c    MP3 raw side-information vector generator
  tools/zside-vectors.c        MP3 adaptive side-model vector generator
  tools/zpart23-vectors.c      MP3 part2/3-length vector generator
  tools/zmodel-vectors.c       MP3 full frame-model vector generator
  tools/zmaindata-vectors.c    MP3 raw main-data vector generator
  tools/mp3-walk-vectors.c     MP3 walker archive fixture generator
  tools/gen-hufftab.py         regenerate the Huffman tables
  tools/gen-mp3-tables.py      regenerate the shared MP3 tables
```

`blr-vorbis` implements the adaptive field model, the full context mixer, the
Ogg page reader and page-header model, the configuration/effort tables, the
setup dictionary, codebook/floor/residue/mapping/mode/comment parsers, the
model-coded identification/comment/setup codecs, and the level-0/1/3 audio
codecs in both directions. The archive driver packs and unpacks
configuration-112 `.blr` archives, including chained streams, header reuse,
replayed runs and 1 MiB chunk-record ordering. Every Ogg file in `tests/data`
round-trips byte-for-byte against C archives. Remaining Vorbis work is Ogg
gaps, the other presets and ACM/ZC configuration families, and matching the C
CLI's class/level configuration selection; see [`CHANGELOG.md`](CHANGELOG.md).
MOD/IT/S3M/XM are out of scope. There is deliberately no dependency on the
filesystem in the codec crates: the API works on byte slices, so callers can
use memory, a memory map, or a temp file as they prefer.

MP3 support covers frame headers (`mh_parse`), run detection
(`scan_run`), the forward/inverse main-data transform used to lay a run out
for compression, and `segments`, all checked byte-for-byte against
`tools/mp3-scan-vectors.c`.  The complete `z` engine — range coder,
counters, bit trees, run bits, adaptive rate tables, bit buffers, frame
layout, Huffman/spectrum coding, coefficient context model, MPEG-1/LSF
scalefactors, raw side information, part2/3 lengths, adaptive header/side
model, frame orchestration and raw main data — is checked against the
corresponding `tools/z*-vectors.c` generators.  The sliding-window reader,
frame writer and multi-frame `.z` container round-trip every bundled MP3
byte for byte (MPEG-1, LSF, free-format, CRC, VBR and tagged streams).

`blr::pack_mp3` / `blr::unpack_mp3` wrap the codec in the MP3 `.blr`
container (stored or `z` engine, optional explicit level).  The direct and
symbolic walkers (`blr::pack_mp3_walk`), the level-2 `choose` strategy
(`blr::pack_mp3_choose`) and the full reference effort mapping
(`blr::pack_mp3_level`) are also implemented.  Archive expansion accepts all
engines and configuration bytes emitted by the C codec (stored, `z`, walk
and symbolic).  Oracle streams at every `z` level and walker archives are in
`blr-mp3/tests/fixtures`.  All bundled MP3 files—including the tagged
`cbr128_tags.mp3` stream—and all 20 reference effort levels reproduce the C
CLI archives byte for byte.

## Testing

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

The range-coder test does not merely round-trip: it reproduces the exact bytes
emitted by `src/coder/rc.c` for a fixed sequence of 500 iterations exercising
every model variant. The container tests parse archives produced by the C 1.7
binary (including a chained Vorbis file whose chunks are interleaved) and check
the original size and CRC-32C against the real source files. `blr-opus` does
the same for the libopus entropy coder: `tools/ec-vectors.c` links the real C
`entenc.c`/`entdec.c` and the Rust test compares the complete buffers and
decoded values, including the raw-bit tail and `ec_tell`/`ec_tell_frac`.

The hook layer has its own synthetic round-trip: a queue model synthesises a
packet through `Hook::synthesize`, the analyzer decodes it, logs every op and
replays it, and the test requires the replay to be byte-identical. It covers
every operation kind, including Laplace and the three theta modes.

### Oracles

Two independent references are used:

1. **The C 1.7 binary**, built with `--disable-simd`. It is the only oracle that
   can validate a `.blr` round-trip end-to-end (`C encode → Rust decode` and
   `Rust encode → C decode`). SIMD and scalar builds produce identical archives,
   so the scalar build is the canonical reference.
2. **[`rusty-opus`](https://crates.io/crates/rusty-opus)** (BSD-3-Clause, pure
   Rust) for Opus packet-level validation: decoded PCM and the exposed
   `last_range` range-decoder state. It is independent from both the C code and
   this port, which makes divergences easy to localise. The Opus spike showed
   that its symbol stream matches the C decoder on 1,503 packets; it is used as
   an **oracle**, not as the production decoder base (see
   [`OPUS-SPIKE.md`](OPUS-SPIKE.md)). `rusty-opus` is a test dependency only;
   `blr-core` keeps zero dependencies.

Regenerate the committed fixtures (requires `autoconf`, `automake`, a C
compiler and the repository's C sources):

```sh
rust/tools/gen-fixtures.sh
```

## Design notes

* **Bit exactness over idiom.** The coding path is all integer arithmetic.
  Ported code uses explicit widths, `wrapping_*` where C relies on unsigned
  wraparound, and explicit little-endian conversions. The C build compares
  archives across big-endian hosts, so the format is endian-defined and the
  Rust port must preserve that.
* **No panics on untrusted input.** Parsing returns `Result`; the range coder
  only asserts on internal invariants. Fuzzing and limit checks are part of the
  later codec milestones.
* **No globals.** Unlike the C library (`src/opus/ctx.c` shares context caches
  between links), Rust instances own their state, so callers can compress
  independent files in parallel.
* **SIMD later.** The scalar path is the semantic reference. SIMD kernels, if
  needed, must leave the output byte-identical.

## Licensing

GPL-3.0-only, like balrogg itself. A port is a derivative work, so the crate
cannot be relicensed. The Opus parser in the C tree is derived from libopus
(BSD-3-Clause); `rusty-opus`, used as a test oracle, is also BSD-3-Clause.
Both are compatible with GPLv3.
