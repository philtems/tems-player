# MP3 fixtures

These files are generated from the balrogg 1.7 C implementation by
`rust/tools/gen-fixtures.sh`.

- `mp3_scan.txt` — `scan_run`/`segments` output for every MP3 file in
  `tests/data`, at full length and at a cut window. Each line records the
  segment offset, length, kind, frame count, free-format size, and an FNV-1a
  checksum of the forward-transformed main data.
- `zrc_vectors.txt` — checksums of the adaptive rate tables plus encoded
  streams and decoded-bit hashes for the `z` range coder, counter models,
  bounded bit trees, run bits and raw bits.
- `zhuff_vectors.txt` — encoded Huffman/spectrum streams (including escape
  tables and unaligned ends) and hashes of the decoded coefficients.
- `zcoef_vectors.txt` — encoded coefficient-model streams for every
  configuration level, plus hashes of the reconstructed side information and
  spectra.
- `zscf_vectors.txt` — encoded MPEG-1/LSF scalefactor-model streams plus
  hashes of the reconstructed scalefactors, part2 lengths and context state.
- `zsideinfo_vectors.txt` — raw side-information streams and the
  reconstructed main-data/page fields.
- `zpart23_vectors.txt` — encoded part2/3 lengths and the reconstructed
  lengths for normal and raw frames.
- `zside_vectors.txt` — adaptive header/side-field streams across MPEG-1,
  LSF, mono and free-format frames.
- `zmodel_vectors.txt` — full frame-model streams at configurations 41/42/44,
  with the reconstructed frames and error flags.
- `zmaindata_vectors.txt` — raw main-data streams (fixed scalefactors and
  spectrum) across MPEG-1/LSF long, short and mixed blocks.
- `zcodec_lsf22_level{0,4,5,6,7}.z` — raw `.z` streams for `lsf22_mono.mp3`
  at every configuration level, with the 23-byte MP3 archive header stripped.
- `walk_lsf22_{direct,sym0,sym1}.bin` — direct and symbolic walker payloads
  for `lsf22_mono.mp3`, again without the archive header.
