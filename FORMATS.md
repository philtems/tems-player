# Supported audio formats

This document describes the formats **TeMS Player** can read, the container or
transport used, and the crate that performs demultiplexing and decoding.
The versions listed are those from the project's `Cargo.lock` (the AAC crate is
added at version 0.1).

## Overview

The player separates three stages:

1. **Opening the source** — local file, SFTP/WebDAV file, video or YouTube
   playlist (`youtube://`, best audio stream downloaded via the local `ytdl`
   crate), or HTTP(S) radio stream.
2. **Demultiplexing** — extracting audio packets from the container or
   transport (MP4, Matroska, Ogg, ADTS, etc.).
3. **Decoding** — converting packets to interleaved normalized `f32` PCM in
   `[-1, 1]`, then resampling and CPAL output.

Unless otherwise noted, containers that can also hold video (MP4, MKV, WebM,
ASF, RealMedia) only play the **first audio track**.

## Formats and decoders

| Format / codec | Extensions | Demultiplexing | Decoding | Notes |
| --- | --- | --- | --- | --- |
| AAC-LC, HE-AAC, HE-AAC v2, AAC-LD, AAC-ELD, ELDv2, xHE-AAC/USAC | `.aac`, `.adif`, `.loas`, `.latm` | Native transport (ADTS, ADIF, LATM/LOAS) detected in the file | `fdk-aac-rs` | Pure Rust decoding. See the AAC section below. |
| AAC in MP4/M4A/M4B | `.m4a`, `.m4b`, `.mp4` | `symphonia-format-isomp4` | `fdk-aac-rs` | The `AudioSpecificConfig` is read from the `esds` atom. |
| AAC in Matroska/WebM | `.mkv`, `.mka`, `.webm` | `symphonia-format-mkv` | `fdk-aac-rs` | The configuration is read from the codec private data. |
| ALAC | `.m4a`, `.m4b`, `.mp4`, `.alac` | `symphonia-format-isomp4` | `symphonia-codec-alac` | Apple's lossless ALAC. |
| FLAC | `.flac` (and FLAC tracks in supported containers) | `symphonia-bundle-flac` | `symphonia-bundle-flac` | Native FLAC or FLAC in MP4/MKV/Ogg depending on the container. |
| MP1 (MPEG-1 Layer I) | `.mp1` | `oxideav-mp1` | `oxideav-mp1` | Frame synchronization detection. |
| MP2 (MPEG-1/2 Layer II) | `.mp2` | `oxideav-mp2` | `oxideav-mp2` | Includes MPEG-2 LSF. |
| MP3 (MPEG-1/2 Layer III) | `.mp3` | `tems-mp3` (`crates/tems-mp3`) | `tems-mp3` (`crates/tems-mp3`) | Standard stream detection via `tems_mp3::detect`. |
| mp3PRO (MPEG Layer III + SBR) | `.mp3`, `.mp3pro` | `tems-mp3` (`crates/tems-mp3`) | `tems-mp3` (`crates/tems-mp3`) | Detected by `tems_mp3::detect` and decoded with full SBR synthesis at 2× the core frequency. |
| Vorbis | `.ogg`, `.oga` (and Vorbis tracks in MKV/WebM) | `symphonia-format-ogg` / `symphonia-format-mkv` | `symphonia-codec-vorbis` | — |
| Opus | `.opus`, `.ogg`, `.oga`, `.mkv`, `.mka`, `.webm` | Dedicated Ogg reader or `symphonia-format-mkv` | `rusty-opus` | Pure Rust Opus decoder, 48 kHz stereo output. |
| OAC (Open Audio Codec) | `.oac`, `.ogg` (`OacHead` Ogg stream) | `oac::ogg::OggReader` | `oac` (based on `oac-opus-core`, derived from `rusty-opus`) | Native OAC format, including in Ogg. |
| PCM / ADPCM | `.wav`, `.wave`, `.aiff`, `.aif`, `.caf` | `symphonia-format-riff`, `symphonia-format-caf` | `symphonia-codec-pcm`, `symphonia-codec-adpcm` | Integer/floating-point PCM and ADPCM depending on the container. |
| Monkey’s Audio (APE) | `.ape` | `ape-decoder` | `ape-decoder` | Versions 3950 and later. |
| WavPack | `.wv` | `wavicle` | `wavicle` | Lossless, 16/24/32-bit integer or 32-bit float, mono/stereo. |
| TwinVQ / VQF | `.vqf`, `.vql`, `.vqe` | `twinvq` (`crates/vqf-rs`) | `twinvq` (`crates/vqf-rs`) | Mono or stereo. |
| Bonk | `.bonk` | `bonk` (`crates/bonk`) | `bonk` (`crates/bonk`) | Bonk 0.6 lossless or lossy encoder/decoder, 1 or more channels. |
| DSD in DSF/DFF | `.dsf`, `.dff` | `dsd-reader` | `dsd-reader` + `dsd-pcm` | DSD64/128/256/512, 1 to 6 channels, conversion to PCM. Uncompressed DFF only. |
| TTA (True Audio) | `.tta` | `oxideav-tta` | `oxideav-tta` | Lossless. |
| TAA (TeMS Advanced Audio) | `.taa` | `taa` (`crates/taa`) | `taa` (`crates/taa`) | Experimental MDCT codec, 44.1/48 kHz, mono or stereo, 16-bit PCM. |
| OptimFROG (OFR/OFS) | `.ofr`, `.ofs` | `openfrog` (`crates/openfrog`) | `openfrog` (`crates/openfrog`) | Lossless, mono or stereo, 8/16/24/32-bit integer PCM. `FLOAT32` float streams are not supported by the decoder. |
| MIDI | `.mid`, `.midi` | `oxideav-midi` | `oxideav-midi` | Synthesis with an automatic or selected SoundFont 2 (`.sf2`) bank. |
| Tracker MOD/S3M/XM/IT | `.mod`, `.s3m`, `.xm`, `.it` | `oxideav-mod`, `oxideav-s3m` | `oxideav-mod`, `oxideav-s3m` | Playback using the samples embedded in the module. |
| balrogg | `.blr` | `blr` (`crates/balrogg/blr`) | Internal codec decoder (Opus, MP3 or Vorbis) | Lossless archive of an Opus, MP3 or Ogg Vorbis stream; the original stream is restored and then decoded normally. |
| Ogg-CELT | `.celt`, `.ogg` | `celt-rs` (`crates/celt-rs`) | `celt-rs` (`crates/celt-rs`) | CELT encapsulated in Ogg, also detected in `.ogg` files. |
| Speex | `.spx` | Ogg (`ogg`) | `oxideav-speex` | Narrowband (8 kHz), wideband (16 kHz) and ultra-wideband (32 kHz), mono or intensity stereo. |
| AC-3 | `.ac3` | `oxideav-ac3` | `oxideav-ac3` | Dolby Digital. |
| E-AC-3 | `.eac3`, `.ec3` | `oxideav-ac3` | `oxideav-ac3` | Dolby Digital Plus. |
| AC-4 | `.ac4` | `oxideav-ac4` | `oxideav-ac4` | — |
| DTS Core | `.dts`, `.dtshd` | `oxideav-dts` | `oxideav-dts` | DTS Core only; EXSS/XCH/XXCH/X96/XLL extension substreams are not decoded. |
| WMA v1 / v2 | `.wma`, `.asf` | `oxideav-wma` | `oxideav-wma` | WMA Pro and WMA Lossless are not supported. |
| Musepack SV7/SV8 | `.mpc`, `.mpp`, `.mp+` | `oxideav-musepack` | `oxideav-musepack` | — |
| Shorten | `.shn` | `oxideav-shorten` | `oxideav-shorten` | Lossless, often inside a WAV/AIFF header. |
| RealAudio 1.0 (14.4), 2.0 (28.8), Cook and Lossless | `.ra`, `.rm`, `.rmvb`, `.rma`, `.ivr` | `nihav-realmedia` | `nihav-realmedia` | RealMedia, standalone RealAudio and IVR containers. Video tracks are ignored. |
| RealAudio SIPR | `.ra`, `.rm`, `.rmvb`, `.rma`, `.ivr` | `nihav-realmedia` | `nihav-commonfmt` | ACELP.net / SIPR. |
| ATRAC3 in RealMedia | `.ra`, `.rm`, `.rmvb`, `.rma`, `.ivr` | `nihav-realmedia` | `nihav-commonfmt` | First audio track only. |
| AC-3 in RealMedia | `.ra`, `.rm`, `.rmvb`, `.rma`, `.ivr` | `nihav-realmedia` | `oxideav-ac3` | RealMedia `dnet` stream (byte-swapped 16-bit words). |
| AAC in RealMedia | `.ra`, `.rm`, `.rmvb`, `.rma`, `.ivr` | `nihav-realmedia` | `fdk-aac-rs` | `raac`/`racp` streams; AAC-LC configuration reconstructed if the `AudioSpecificConfig` is missing. |

## AAC in detail

AAC files are decoded by **`fdk-aac-rs` 0.1**, a Rust port of the
Fraunhofer FDK AAC 2.0.3 codec. The port is bit-exact with the reference C++
library and does not depend on any C/C++ library.

### Supported profiles and tools

| Profile / tool | Status |
| --- | --- |
| AAC-LC (AOT 2) | Supported. |
| HE-AAC / AAC-SBR (AOT 5) | Supported, explicit or implicit SBR depending on the transport. |
| HE-AAC v2 / AAC-PS (AOT 29) | Supported. |
| AAC-LD (AOT 23) | Supported. |
| AAC-ELD (AOT 39) | Supported, including LD-SBR. |
| ELDv2 (LD MPEG Surround) | Supported. |
| USAC / xHE-AAC (AOT 42) | Supported: FD and LPD cores, eSBR, MPS212. |
| MPEG-D DRC | Supported by the decoder; the player uses the default settings. |
| DVB and MPEG metadata | Supported by the decoder. |
| Downmix, limiter, concealment | Supported by the decoder; default settings. |

### AAC transports

| Transport | Use in the player |
| --- | --- |
| ADTS | `.aac` files (`0xFFF` sync detection). |
| ADIF | `.aac` or `.adif` files starting with `ADIF`. |
| LATM/LOAS | `.loas`, `.latm` or `.aac` files with LOAS sync `0x2B7`. |
| Raw access units | AAC tracks in MP4/M4A/M4B and Matroska/WebM, with `AudioSpecificConfig`. |
| DRM | Broadcast transport supported by the crate, but not exposed as a file format by the player: it requires out-of-band SDC configuration. |

### Notes

- The decoder automatically selects the AOT and SBR/PS/USAC parameters from
  the stream or from the `AudioSpecificConfig`.
- The duration of ADTS files is computed by walking the frame headers.
  For ADIF/LATM/LOAS, it is estimated from the bitrate measured over the
  first packets.
- HTTP(S) radio streams are still demultiplexed by Symphonia; Symphonia's native
  AAC decoder is kept for this live streaming path. Local, SFTP and WebDAV
  files go through `fdk-aac-rs`.

## Crates used

| Crate | Version | Role |
| --- | --- | --- |
| `symphonia` | 0.5 (0.5.5) | Demultiplexing MP4, Matroska/WebM, Ogg, RIFF/WAV, AIFF, CAF; FLAC, ALAC, MP3, Vorbis, PCM/ADPCM decoders. |
| `fdk-aac-rs` | 0.1 (0.1.0) | Pure Rust AAC decoding (all profiles listed above). |
| `rusty-opus` | 1.1 (1.2.1) | Opus decoding. |
| `oac` | 0.1 (local, `crates/oac/oac`) | OAC decoding and OAC Ogg container. |
| `twinvq` | 0.1 (local, `crates/vqf-rs`) | TwinVQ/VQF decoding. |
| `bonk` | 2026.1.0 (local, `crates/bonk`) | Bonk decoding (lossless and lossy). |
| `ape-decoder` | 0.3 (0.3.2) | Monkey’s Audio (APE) decoding. |
| `wavicle` | 0.2 (0.2.0) | WavPack decoding. |
| `dsd-reader` | 0.4 (0.4.0) | Reading DSF/DFF containers. |
| `dsd-pcm` | 0.1 (0.1.0) | DSD to PCM decimation. |
| `oxideav-core` | 0.1 (0.1.43) | Common OxideAV types and traits. |
| `oxideav-tta` | 0.0.4 | TTA decoding. |
| `taa` | 0.3.0 (local, `crates/taa`) | TAA (TeMS Advanced Audio) decoding. |
| `openfrog` | 1.0.0 (local, `crates/openfrog`) | OptimFROG (OFR/OFS) decoding. |
| `tems-mp3` | 0.1 (local, `crates/tems-mp3`) | MP3 / mp3PRO decoding and detection (Layer III core + SBR). |
| `oxideav-mp1` | 0.0.7 | MP1 decoding. |
| `oxideav-mp2` | 0.0.11 | MP2 decoding. |
| `celt-rs` | 2026.1.0 (local, `crates/celt-rs`) | Ogg-CELT decoding and Ogg demultiplexing. |
| `oxideav-speex` | 0.0.12 | Speex decoding in Ogg. |
| `oxideav-ac3` | 0.0.12 | AC-3 and E-AC-3 decoding. |
| `oxideav-ac4` | 0.0.9 | AC-4 decoding. |
| `oxideav-dts` | 0.0.3 | DTS Core decoding. |
| `oxideav-wma` | 0.0.5 | WMA v1/v2 decoding and ASF container. |
| `oxideav-musepack` | 0.0.4 | Musepack SV7/SV8 decoding. |
| `oxideav-shorten` | 0.0.4 | Shorten decoding. |
| `oxideav-midi` | 0.0.5 (local patch, `crates/oxideav-midi`) | MIDI synthesis with SoundFont 2. |
| `oxideav-mod` | 0.0.11 | MOD, XM and IT decoding. |
| `oxideav-s3m` | 0.0.9 | S3M decoding. |
| `nihav-core`, `nihav-realmedia`, `nihav-commonfmt`, `nihav-mpeg` | 0.1 (local, `crates/nihav`) | RealMedia/RealAudio/IVR demultiplexing and RealAudio 14.4/28.8, Cook, Lossless, SIPR, ATRAC3 and AAC decoding. NihAV video decoders are not compiled. |
| `ogg` | 0.9 (0.9.2) | Reading Ogg packets for Opus/OAC/Speex. |
| `oxideav-audio-filter` | 0.1.2 | Audio filters in the DSP chain (excluding decoding). |

## Unsupported formats

- WMA Pro and WMA Lossless.
- DTS extension substreams (EXSS/XCH/XXCH/X96/XLL): only DTS Core is
  decoded.
- DST-compressed DFF, and raw DSD streams without a DSF/DFF container.
- HLS playlists (`.m3u8`) as radio streams.
- AAC DRM transport as a standalone file (see the AAC section).
