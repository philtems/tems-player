# MP3 archive fixtures

`mp3_lsf22_level0.blr` is produced by the pinned balrogg 1.7 C CLI:

```sh
balrogg -8 e tests/data/lsf22_mono.mp3 blr/tests/fixtures/mp3_lsf22_level0.blr
```

`-8` selects the level-0 `z` model (archive configuration byte 40), which is
the default effort used by the unified Rust API. The fixture checks both the
MP3 container header and the inner `.z` stream byte for byte.

`mp3_lsf22_level{2,3,4,14,17}.blr` are reference archives for the effort
levels used by the level-mapping tests, and `mp3_lsf22_{direct,sym0,sym1}.blr`
are the CFGS 400/405/445 walker archives.  They exercise the non-`z` MP3
engines and the effort-level mapping.

`mp3_cbr128_tags_level0.blr` is the C level-0 `z` archive for the tagged
`cbr128_tags.mp3` stream.  It covers the ancillary/resync path after a run of
frames and the ID3 tail; the Rust archive must match it byte for byte.
