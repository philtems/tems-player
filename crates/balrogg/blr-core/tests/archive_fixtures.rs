// SPDX-License-Identifier: GPL-3.0-only

//! Container tests against archives produced by the C 1.7 binary, plus
//! synthetic round-trips.

use blr_core::archive::{self, Archive, Kind, CHUNK_SIZE};
use blr_core::crc32c::crc32c;
use blr_core::ReadAt;
use std::fs;
use std::path::PathBuf;

fn path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn fixture(name: &str) -> Vec<u8> {
    fs::read(path(&format!("tests/fixtures/{name}"))).unwrap()
}

fn original(name: &str) -> Vec<u8> {
    fs::read(path(&format!("../../tests/data/{name}"))).unwrap()
}

fn streams_of(arc: &Archive<'_>) -> Vec<Vec<u8>> {
    arc.streams.iter().map(|s| s.to_vec()).collect()
}

#[test]
fn tiny_vorbis_archive() {
    let bytes = fixture("tiny.ogg.blr");
    assert_eq!(archive::sniff(&bytes), Some(Kind::Vorbis));
    let arc = Archive::parse(&bytes).unwrap();
    assert_eq!(arc.header.flags, 0);
    assert_eq!(arc.header.cfg, 12);
    assert_eq!(arc.header.original_size, 3654);
    assert_eq!(arc.header.crc32c, crc32c(0, &original("tiny.ogg")));
    // Chunks arrive as stream 2, 3, 4, then 1: the parser must create
    // placeholders and fill stream 1 last.
    assert_eq!(arc.streams.len(), 4);
    assert_eq!(arc.streams[0].len(), 5);
    assert_eq!(arc.streams[1].len(), 1);
    assert_eq!(arc.streams[2].len(), 20);
    assert_eq!(arc.streams[3].len(), 283);
    assert_eq!(arc.streams[0].chunks().len(), 1);
}

#[test]
fn opus_archive() {
    let bytes = fixture("silk_mono_16k.opus.blr");
    assert_eq!(archive::sniff(&bytes), Some(Kind::Opus));
    let arc = Archive::parse(&bytes).unwrap();
    assert!(arc.header.is_opus());
    assert!(!arc.header.has_gaps());
    assert_eq!(arc.header.cfg, 87);
    assert_eq!(arc.header.original_size, 21_959);
    assert_eq!(
        arc.header.crc32c,
        crc32c(0, &original("silk_mono_16k.opus"))
    );
    assert_eq!(arc.streams.len(), 1);
    assert_eq!(arc.streams[0].len(), 16_048);
}

#[test]
fn chained_vorbis_archive() {
    let bytes = fixture("chain3.ogg.blr");
    let arc = Archive::parse(&bytes).unwrap();
    assert_eq!(arc.header.original_size, 32_803);
    assert_eq!(arc.header.crc32c, crc32c(0, &original("chain3.ogg")));
    assert_eq!(arc.streams.len(), 10);
    assert_eq!(arc.streams.iter().map(|s| s.len()).sum::<u64>(), 11_245);
    // Chunk records are interleaved: stream 2 comes first in the file but
    // must end up at index 1.
    assert_eq!(arc.streams[1].len(), 1);
    assert_eq!(arc.streams[3].len(), 1723);
}

#[test]
fn reencode_parsed_archive() {
    for name in ["tiny.ogg.blr", "chain3.ogg.blr", "silk_mono_16k.opus.blr"] {
        let bytes = fixture(name);
        let arc = Archive::parse(&bytes).unwrap();
        let streams = streams_of(&arc);
        let refs: Vec<&[u8]> = streams.iter().map(|s| s.as_slice()).collect();
        let rebuilt = archive::encode(arc.header, &refs).unwrap();
        let again = Archive::parse(&rebuilt).unwrap();
        assert_eq!(again.header, arc.header);
        assert_eq!(streams_of(&again), streams, "{name}");
        if name == "silk_mono_16k.opus.blr" {
            // A single stream with one chunk must serialise byte-identically
            // to the C encoder's output.
            assert_eq!(rebuilt, bytes, "{name} byte layout");
        }
    }
}

#[test]
fn random_access_and_bounds() {
    let bytes = fixture("chain3.ogg.blr");
    let arc = Archive::parse(&bytes).unwrap();
    let stream = &arc.streams[6];
    assert_eq!(stream.len(), 1523);

    let whole = stream.to_vec();
    let mut buf = [0u8; 100];
    for off in [0u64, 1, 999, 1423] {
        stream.read_at(off, &mut buf).unwrap();
        assert_eq!(buf, whole[off as usize..off as usize + 100]);
    }
    assert!(stream.read_at(1500, &mut buf).is_err());
    assert!(stream.read_at(u64::MAX, &mut buf).is_err());

    let slice: &[u8] = &whole;
    slice.read_at(10, &mut buf[..10]).unwrap();
    assert_eq!(&buf[..10], &whole[10..20]);
    assert!(slice.read_at(1520, &mut buf[..10]).is_err());
}

#[test]
fn large_stream_is_chunked() {
    let data: Vec<u8> = (0..(CHUNK_SIZE * 2 + 7))
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let header = archive::Header {
        flags: archive::FLAG_OPUS,
        cfg: 3,
        original_size: data.len() as u64,
        crc32c: crc32c(0, &data),
    };
    let bytes = archive::encode(header, &[&data]).unwrap();
    let arc = Archive::parse(&bytes).unwrap();
    assert_eq!(arc.streams[0].chunks().len(), 3);
    assert_eq!(arc.streams[0].len(), data.len() as u64);
    assert_eq!(arc.streams[0].to_vec(), data);
    assert_eq!(arc.header, header);
}

#[test]
fn rejects_non_ogg_archives() {
    // An MP3 archive header: kind 0x01 at offset 8.
    let mut bytes = fixture("tiny.ogg.blr");
    bytes[8] = 0x01;
    assert_eq!(archive::sniff(&bytes), Some(Kind::Mp3));
    assert!(matches!(
        Archive::parse(&bytes),
        Err(blr_core::Error::Unsupported(_))
    ));
}
