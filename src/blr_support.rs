//! balrogg (`.blr`) archive support.
//!
//! A `.blr` file is a lossless recompression of an already-encoded Opus, MP3
//! or Ogg Vorbis stream.  The local `blr` crate expands the archive back to
//! the original encoded bytes; those bytes are then handed to the regular
//! decoder for their codec, so `.blr` playback follows the same path as the
//! saved-in-`.opus`, `.mp3` and `.ogg` files.

use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};

use super::{
    audio_extension, bitrate_for, decode_audio_chunks_reader, get_file_info_reader, FileInfo,
    SourceReader,
};

/// Number of leading bytes inspected when looking for the Ogg codec
/// identification header.  Skeleton streams can precede the audio stream, so
/// scanning more than the first page is useful.
const OGG_HEADER_SCAN: usize = 64 * 1024;

/// Extensions always handled by this module.
pub(crate) fn is_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("blr")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Returns the synthetic file extension that routes the expanded stream to
/// the existing decoder for its codec.
fn payload_extension(payload: &[u8]) -> Result<&'static str> {
    if payload.starts_with(b"OggS") {
        let header = &payload[..payload.len().min(OGG_HEADER_SCAN)];
        if contains(header, b"OpusHead") {
            return Ok("opus");
        }
        if contains(header, b"\x01vorbis") {
            return Ok("ogg");
        }
        bail!("BLR: unsupported Ogg codec in archive");
    }
    if payload.starts_with(b"ID3")
        || (payload.len() >= 2 && payload[0] == 0xFF && (payload[1] & 0xE0) == 0xE0)
    {
        return Ok("mp3");
    }
    bail!("BLR: unsupported archive payload");
}

struct Expanded {
    /// Synthetic path whose extension selects the inner decoder.  The path
    /// itself is never opened: `reader` owns the decoded bytes.
    path: PathBuf,
    reader: SourceReader,
}

fn expand(reader: &SourceReader) -> Result<Expanded> {
    let payload = reader.cached_payload(|| {
        let archive = reader.read_all()?;
        blr::unpack(&archive).map_err(|error| anyhow!("BLR: {error}"))
    })?;
    let extension = payload_extension(&payload)?;
    let path = PathBuf::from(format!("decoded.{extension}"));
    Ok(Expanded {
        reader: SourceReader::from_shared_bytes(&path, payload),
        path,
    })
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let expanded = expand(reader)?;
    let mut info = get_file_info_reader(&expanded.path, &expanded.reader)?;
    // The archive's own size drives the displayed bitrate, not the size of
    // the expanded stream.
    let file_size = reader.len().unwrap_or(0);
    info.path = path.to_path_buf();
    info.file_size = file_size;
    info.bitrate = bitrate_for(file_size, info.duration_secs);
    Ok(info)
}

pub(crate) fn decode_chunks(
    reader: &SourceReader,
    on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let expanded = expand(reader)?;
    decode_audio_chunks_reader(&expanded.path, &expanded.reader, on_chunk)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MP3_ARCHIVE: &[u8] =
        include_bytes!("../crates/balrogg/blr/tests/fixtures/mp3_cbr128_tags_level0.blr");

    #[test]
    fn recognises_the_archive_extension() {
        assert!(is_source(Path::new("track.blr")));
        assert!(is_source(Path::new("track.BLR")));
        assert!(!is_source(Path::new("track.mp3")));
    }

    #[test]
    fn detects_the_inner_codec() {
        assert_eq!(payload_extension(b"OggS....OpusHead").unwrap(), "opus");
        assert_eq!(payload_extension(b"OggS....\x01vorbis").unwrap(), "ogg");
        assert_eq!(payload_extension(b"ID3...").unwrap(), "mp3");
        assert_eq!(payload_extension(&[0xFF, 0xFB, 0x90, 0x00]).unwrap(), "mp3");
        assert!(payload_extension(b"RIFF").is_err());
    }

    #[test]
    fn decodes_an_mp3_archive() {
        let path = Path::new("track.blr");
        let reader = SourceReader::from_bytes_for_test(path, MP3_ARCHIVE.to_vec());

        let info = get_info(path, &reader).unwrap();
        assert_eq!(info.codec, "MP3");
        assert_eq!(info.path, path);
        assert!(info.duration_secs > 0.0);
        assert_eq!(info.file_size, MP3_ARCHIVE.len() as u64);

        let mut samples = 0;
        let (sample_rate, channels) = decode_chunks(&reader, |chunk| {
            samples += chunk.len();
            true
        })
        .unwrap();
        assert!(sample_rate > 0);
        assert!(channels > 0);
        assert!(samples > 0);

        // The expansion is memoised so probing followed by decoding only
        // expands the archive once.
        let cached = reader
            .cached_payload(|| unreachable!("payload is cached"))
            .unwrap();
        assert_eq!(&cached[..], &blr::unpack(MP3_ARCHIVE).unwrap()[..]);
    }
}
