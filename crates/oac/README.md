# OAC in Rust

Pure-Rust implementation of the Open Audio Codec (OAC) bitstream.

The workspace contains:

- `oac/` — the public crate: OAC packet framing, encoder, decoder, status and
  progress reporting.
- `vendor/rusty-opus/` — a vendored copy of the pure-Rust Opus codec
  (`rusty-opus` 1.2.1, BSD-3-Clause), used as the SILK/CELT/Hybrid codec
  core. The OAC-specific bitstream changes are applied to this fork and are
  documented in `vendor/rusty-opus/FORK.md`.
  The package is renamed **`oac-opus-core`** (library `oac_opus_core`) so it
  can coexist in the same dependency graph as the official `rusty-opus`
  crate without either replacing the other.

## Status

Implemented and validated:

- OAC ToC parsing/writing: 1–3 byte ToC, `F` frame count, CBR/VBR, padding,
  standard channel counts (1–256) and ambisonics headers.
- OAC packet parsing and construction: CBR/VBR frame sizes, 1–3 byte length
  coding, frame/padding layout, validation.
- Encoder and decoder for mono/stereo at 8, 12, 16, 24 and 48 kHz, with SILK,
  CELT and hybrid coding (2.5/5/10/20/40/60/80/120 ms packets).
- Native multichannel CELT (standard surround) and native ambisonics for
  `(order+1)^2` channels, including orders 0–15 (1–256 channels). Ambisonics
  and surround are CELT-only, as required by OAC.
- Encoder status/progress (`EncodeStatus`, `EncodePhase`,
  `encode_with_progress`, `finish_with_progress`).
- Bidirectional interoperability with liboac for the tested mono/stereo
  SILK, CELT and hybrid configurations, including multi-frame packets
  (40/60/80/120 ms), plus native 4/9-channel ambisonics and 6-channel
  standard surround.

Not implemented yet (returns `Error::Unsupported`):

- 96 kHz / QEXT.
- Deep PLC, DRED, OSCE and the other DNN tools.
- Lossless (OLAC) coding.

## Building and testing

```sh
cd rust
cargo build
cargo test
```

## Example

```rust
use oac::{Application, Decoder, DecoderConfig, Encoder, EncoderConfig};

let mut encoder = Encoder::new(EncoderConfig::new(
    48_000,
    1,
    Application::Audio,
))?;
let mut decoder = Decoder::new(DecoderConfig::new(48_000, 1))?;

let pcm = vec![0.0f32; 960];
let mut packet = [0u8; 1500];
let len = encoder.encode(&pcm, 960, &mut packet)?;

let mut out = vec![0.0f32; 960];
let samples = decoder.decode_packet(&packet[..len], &mut out)?;
assert_eq!(samples, 960);
# Ok::<(), oac::Error>(())
```


## Ogg (experimental)

`oac::ogg` provides an **experimental, versioned Ogg mapping** for OAC. It
uses `OacHead`/`OacTags` identifiers, never `OpusHead`/`OpusTags`, so an Ogg
OAC file cannot be mistaken for an Opus file.

```rust
use oac::ogg::{OacHead, OacTags, OggWriter};
use oac::Format;

let head = OacHead::new(2, 48_000, Format::Standard, pre_skip);
let tags = OacTags::new("my-encoder");
let mut writer = OggWriter::new(file, head, tags)?;
writer.set_total_samples(total_samples_per_channel)?;
writer.write_packet_with_progress(&packet, &mut |status| {
    println!("{} / {:?} samples", status.samples_written, status.duration_samples);
})?;
writer.finish()?;
```

Reading exposes the two headers, the track duration, per-packet progress, and
an approximate seek by 48 kHz sample position:

```rust
use oac::ogg::OggReader;

let mut reader = OggReader::new(file)?;
println!("{:.3} s", reader.duration_seconds());
while let Some(n) = reader.read_audio_packet(&mut decoder, &mut pcm)? {
    // n samples per channel
}
```

`pre_skip` must be the codec look-ahead in 48 kHz samples (liboac's
`OAC_GET_LOOKAHEAD`); do not leave it at zero for production files. The
mapping is intentionally private until AOMedia publishes an official OAC
container mapping.

## Interoperability harness

`oac/examples/exchange.rs` reads/writes `oac_demo`'s 8-byte-prefix packet
format, which makes it easy to exchange packets with the C reference
implementation:

```sh
# Encode a raw f32 stream with the Rust crate.
OAC_APP=voip OAC_BW=wb cargo run -p oac --example exchange -- \
    encode 48000 1 16000 960 sine.f32 rust.oac

# Decode it with liboac's oac_demo.
oac_demo -d 48000 1 rust.oac rust.raw
```

`OAC_APP` accepts `voip`, `audio` or `lowdelay` (default), and `OAC_BW`
accepts `nb`, `mb`, `wb`, `swb` or `fb`.

## Licence

The `oac` crate is BSD-3-Clause, matching the OAC reference implementation.
The vendored `rusty-opus` retains its BSD-3-Clause licence and notices; see
`vendor/rusty-opus/LICENSE` and `vendor/rusty-opus/NOTICE`.
