# Test fixtures

All `.blr` files here were produced by the balrogg C binary at upstream commit
`f7f2ca7` (version 1.7), configured with `--disable-simd`:

```sh
../../../tools/gen-fixtures.sh
```

The script copies the repository to a temporary directory, bootstraps and
builds the C code, encodes three files from `tests/data/`, and regenerates
`rc_vectors.txt` with `tools/rc-vectors.c`.

| Fixture | SHA-256 | Source | Source SHA-256 |
| --- | --- | --- | --- |
| `tiny.ogg.blr` | `24fa9824e1aca259f521293630c815cc41e63c04d1b135de1f50bd9b3f9e3dd2` | `tests/data/tiny.ogg` | `74c3a779c20604c8d6ae6b33d623de3ede4c197d13a7eb6cfc0fd999acbbd70a` |
| `chain3.ogg.blr` | `7876767fbfddccbfdd9d9eba79bbb885bc991c0c4ec9633f3b35f46c3d1a5240` | `tests/data/chain3.ogg` | `cf78c09965ec1ffbd030aef5defb85e6daf9773f4c8c43b24c3ced362563e01f` |
| `silk_mono_16k.opus.blr` | `e2f73c15b3fbba0334e8e54c79e5409d066589f762bb96961447fdad140ca354` | `tests/data/silk_mono_16k.opus` | `0146aa29cad13efd0550340148e01abb49ccea62ff5f51083b872b9d77e1cbba` |

`rc_vectors.txt` is the output of the C range coder for a fixed sequence
exercising `rc_enc_bit`, `rc_enc_bit_ad`, `rc_enc_bit_packed` and
`rc_enc_bits`; the Rust test compares the encoded bytes exactly and replays the
decisions through `Decoder`.

Notes on the fixtures:

* `tiny.ogg.blr` contains chunks for streams 2, 3, 4 before stream 1, so it
  exercises placeholder creation in the parser.
* `chain3.ogg.blr` is a chained Vorbis file with ten interleaved streams.
* `silk_mono_16k.opus.blr` has the Opus flag set and a single stream.
* All three decode back to their source file with the C 1.7 binary; the Rust
  tests verify the stored original size and CRC-32C against the sources.
