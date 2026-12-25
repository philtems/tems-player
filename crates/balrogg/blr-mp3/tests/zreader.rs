// SPDX-License-Identifier: GPL-3.0-only

//! Sliding-window frame reader smoke tests.

use blr_mp3::z::zreader::FrameReader;
use blr_mp3::z::zwriter::write_frame;

fn read_all(name: &str, data: &[u8]) -> usize {
    let mut r = FrameReader::new(data);
    let mut frames = 0;
    let mut literals = 0;
    loop {
        let v = r.read_frame();
        if v == 1 {
            break;
        }
        if v == 0 {
            frames += 1;
        } else {
            literals += 1;
        }
        if frames + literals > data.len() * 2 {
            panic!("{name}: runaway reader");
        }
    }
    eprintln!(
        "{name}: frames {frames} literals {literals} raw {}",
        r.raw_bits()
    );
    frames
}

#[test]
fn writes_crc_frame() {
    let data = include_bytes!("../../../tests/data/crc_lr48k.mp3");
    let mut r = FrameReader::new(data);
    assert_eq!(r.read_frame(), 0);
    let out = write_frame(&r.frame, 0, r.ancillary()).expect("write");
    assert_eq!(&out[..], &data[..out.len()]);
}

#[test]
fn writes_tagged_frame() {
    let data = include_bytes!("../../../tests/data/cbr128_tags.mp3");
    let mut r = FrameReader::new(data);
    while r.read_frame() != 0 {}
    let out = write_frame(&r.frame, 0, r.ancillary()).expect("write");
    let at = r.frame_at();
    assert_eq!(&out[..], &data[at..at + out.len()]);
}

#[test]
fn writes_first_frame() {
    let data = include_bytes!("../../../tests/data/lsf22_mono.mp3");
    let mut r = FrameReader::new(data);
    assert_eq!(r.read_frame(), 0);
    let out = write_frame(&r.frame, 0, r.ancillary()).expect("write");
    assert_eq!(&out[..], &data[..out.len()]);
}

#[test]
fn reads_frames() {
    assert!(
        read_all(
            "lsf22_mono",
            include_bytes!("../../../tests/data/lsf22_mono.mp3")
        ) > 0
    );
    assert!(
        read_all(
            "crc_lr48k",
            include_bytes!("../../../tests/data/crc_lr48k.mp3")
        ) > 0
    );
    assert!(
        read_all(
            "cbr128_tags",
            include_bytes!("../../../tests/data/cbr128_tags.mp3")
        ) > 0
    );
}
