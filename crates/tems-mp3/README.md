# tems-mp3

Pure-Rust MP3 / mp3PRO codec crate. The OxideAV core types/traits
(`src/core`, exposed as `tems_mp3::core`) and the OxideAV MPEG Layer III core
(`src/mp3core`, also re-exported as `tems_mp3::oxideav_mp3`) are integrated
directly into this crate, so there is no path dependency on sibling crates and
no `[patch.crates-io]` entry.

## Features

- **Classic MP3**: decode and encode MPEG Layer III through `oxideav-mp3`,
  including all Layer III sample rates supported by the core crate.
- **mp3PRO**: adds the mp3PRO ancillary extension layer on top of the MP3
  core:
  - 4+8(+8)+4-bit extension block parser/builder (`ext_type_hi`, `ext_len`,
    low nibble, payload length escape);
  - SBR CRC flag + 7-bit CRC (polynomial `0x45`, initial value `0xFFFF`,
    mask `0x7F`);
  - SBR header syntax (`hdr_field0`, `amp_res`, `start/stop/xover`,
    `hdr_field1`, `extra_1`, `extra_2`, `smoothing_mode`, mono field);
  - encoder-side SBR analysis: encoder preset selection from `0x46FF20`,
    64-band full-rate QMF analysis, table-based envelope-energy quantization
    (`0x47A084`/`0x47A108` log2 approximation) and Huffman delta coding,
    adaptive FIXFIX grid / frequency-resolution choice fitting the ancillary
    budget, harmonic/sinusoidal component detection and syntax encoding,
    stereo-coupled packets, CRC-7, and reserved ancillary bytes in the MP3
    core bit budget to stay at the requested bitrate;
  - `sbr/encoder_tables.rs` exposes the extracted THOMSON `0x479xxx`/`0x47Axxx`
    encoder tables and scalar helpers (`sub_442CA0`, `sub_442E80`,
    `sub_4426D0`, `sub_442700`, `sub_4424D0`);
  - `sbr/alloc.rs` implements the allocation orchestration with aggressive
    caching (cached `q^(4/3)` table, quantizer Pareto-frontier cache keyed by
    quantized compressed magnitudes, binary-search frontier construction over
    the `DWORD_479FFC` bit-cost thresholds, cached Huffman codebooks and
    per-frame harmonic detection reuse); it provides:
    channel weights and distortion target (`sub_442230`), per-band block
    quantization search (`sub_442700`), greedy bit-budget allocation across
    channel/envelope/band blocks, and reconstructed band energies fed back
    into envelope quantization;
  - extension placement at the solved ancillary position after the MP3 core
    main-data bits, automatic core-bitrate adjustment when padding space is
    insufficient, and doubled output sample rate on decode;
  - complete SBR synthesis (`src/sbr/`): 32-band complex QMF analysis, SBR
    grid / envelope / noise / inversion / harmonic parsing, header-derived
    band tables, patched HF generation with threshold smoothing, envelope and
    noise adjustment, limiter, harmonic injection and 64-band QMF synthesis
    (1152 output samples per core frame at 32/44.1/48 kHz output).
- **Detection**: `detect()` / `detect_file()` identify classical MP3, mp3PRO,
  MPEG Layer I/II, report core/output sample rates, channels, channel mode,
  bitrate range, CBR/VBR, Xing/Info/VBRI tags and ID3v1/v2 presence.
- **Encoding status & progress**: synchronous `ProgressReporter` callbacks
  plus a cloneable thread-safe `EncodeMonitor` exposing `EncodeStatus`
  (`Idle`, `Running(EncodeProgress)`, `Completed(EncodeSummary)`, `Failed`).
  Phases are `Preparing`, `Encoding` (MP3 core), `SbrProcessing` (mp3PRO
  post-processing, per-frame QMF analysis/allocation/ancillary injection;
  progress percentage follows frames), `Finalizing`, `Completed`, `Failed`.
  For mp3PRO, `EncodeProgress::overall_percent` provides a monotonic global
  percentage across phases (core encoding 0–30%, SBR 30–97%, finalizing
  100%), so 100% is only reached after the SBR post-processing completes.

All API docs, comments and error messages are in English.

## Quick start

```rust
use tems_mp3::{decode, detect, encode_pcm, EncoderOptions, OutputFormat};

// Encode a mono 44.1 kHz sine as mp3PRO (core 22.05 kHz + SBR extension).
let pcm: Vec<i16> = (0..44_100)
    .map(|i| ((i as f32 / 44_100.0 * 2.0 * std::f32::consts::PI * 440.0).sin() * 12000.0) as i16)
    .collect();
let options = EncoderOptions {
    format: OutputFormat::Mp3Pro,
    bitrate_kbps: 32,
    ..EncoderOptions::default()
};
let encoded = encode_pcm(&pcm, 44_100, 1, &options, None)?;
let report = detect(&encoded.bytes);
assert!(report.is_mp3pro);
let decoded = decode(&encoded.bytes, &Default::default())?;
assert_eq!(decoded.sample_rate, 44_100);
# Ok::<(), tems_mp3::Error>(())
```

For progress monitoring:

```rust
use tems_mp3::{encode_pcm, EncodeMonitor, EncoderOptions, EncodeStatus};

let monitor = EncodeMonitor::new();
let mut reporter = monitor.clone();
encode_pcm(&pcm, 44_100, 1, &EncoderOptions::mp3(), Some(&mut reporter))?;
match monitor.status() {
    EncodeStatus::Completed(summary) => println!("{} bytes", summary.bytes_written),
    _ => {}
}
```

## Notes

The embedded `mp3core` module (from `oxideav-mp3`) remains the source of truth
for the MPEG Layer III core transform, quantization and synthesis. `tems-mp3`
wraps it with the mp3PRO extension layer, detection, status/progress and
convenient PCM helpers.
mp3PRO decoding currently reconstructs the output at 2× core rate by
upsampling the decoded core PCM and exposes parsed SBR header/extensions;
a full SBR QMF high-band synthesizer can be added later without changing the
public API.
