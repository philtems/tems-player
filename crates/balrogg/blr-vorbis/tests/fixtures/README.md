# Vorbis fixtures


- `vorbis_setup_tone48k.bin` — third (setup) packet of `tone48k.ogg`.
- `vorbis_comment_tone48k.bin` — second (comment) packet of `tone48k.ogg`.
- `vorbis_comment_coded.bin` — C-coded model-coded form of that packet.
- `vorbis_comment_picture.bin` — synthetic comment packet with a picture block.
- `vorbis_comment_picture_coded.bin` — C-coded model-coded picture packet.
- `vorbis_comment_opaque.bin` — synthetic non-structured comment packet.
- `vorbis_comment_opaque_coded.bin` — C-coded opaque comment packet.
- `vorbis_ident_*.bin` — identification packets for the setup fixtures.
- `vorbis_ident_*_coded.bin` — C-coded model-coded identification streams.
- `vorbis_setup_*.bin` — setup packets from several Ogg Vorbis files.
- `vorbis_setup_*_coded.bin` — C-coded model-coded setup streams.
- `vorbis_audio_tone48k.bin` — first audio packet of `tone48k.ogg`.
- `vorbis_audio_{bulk,mode,type}_*.bin` — C level-0 audio streams for
  `tone48k`, `short`, `noise_pink` and `surround51`.
- `vorbis_audio_bulk_*_l1.bin` — C level-1 bulk streams for the same files.
- `vorbis_audio_bulk_*_l3.bin` — C level-3 bulk streams for the same files.
- `archives/*.bin` — C configuration-112 `.blr` archives for every Ogg
  file in `tests/data`, including chained streams.
- `cm_level3.bin` — C level-3 context-mixer stream (prior/second/dlim/dq).
- `vorbis_codebook_summary.txt` — codebook dimensions, entry counts, lookup
  types and length hashes from the C setup parser.
- `vorbis_floor_summary.txt` — floor field hashes from the C setup parser.
- `vorbis_residue_summary.txt` — residue field hashes from the C setup parser.
- `vorbis_mapping_summary.txt` — mapping and mode hashes from the C setup parser.
- `vorbis_model_vectors.txt`, `vorbis_cm_vectors.txt` — model/mixer streams.
