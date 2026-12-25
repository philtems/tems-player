// SPDX-License-Identifier: GPL-3.0-only

//! Byte-exact checks against the C segmentation fixtures.

use blr_mp3::{run_fwd, segments, sniff, FrameRun, SEG_RUN};

const FIXTURE: &str = include_str!("fixtures/mp3_scan.txt");

fn data(name: &str) -> &'static [u8] {
    match name {
        "cbr128_tags.mp3" => include_bytes!("../../../tests/data/cbr128_tags.mp3"),
        "crc_lr48k.mp3" => include_bytes!("../../../tests/data/crc_lr48k.mp3"),
        "free_32k.mp3" => include_bytes!("../../../tests/data/free_32k.mp3"),
        "lsf22_mono.mp3" => include_bytes!("../../../tests/data/lsf22_mono.mp3"),
        "m25_8k.mp3" => include_bytes!("../../../tests/data/m25_8k.mp3"),
        "nores_32k.mp3" => include_bytes!("../../../tests/data/nores_32k.mp3"),
        "short_2fr_id3v1.mp3" => include_bytes!("../../../tests/data/short_2fr_id3v1.mp3"),
        "short_4fr_lsf.mp3" => include_bytes!("../../../tests/data/short_4fr_lsf.mp3"),
        "short_m25_ape.mp3" => include_bytes!("../../../tests/data/short_m25_ape.mp3"),
        "vbr_v4.mp3" => include_bytes!("../../../tests/data/vbr_v4.mp3"),
        other => panic!("unknown fixture {other}"),
    }
}

fn fnv(p: &[u8]) -> u64 {
    let mut h = 1_469_598_103_934_665_603u64;
    for &b in p {
        h ^= u64::from(b);
        h = h.wrapping_mul(1_099_511_628_211);
    }
    h
}

fn fwd_checksum(b: &[u8], seg: &FrameRun) -> u64 {
    if seg.run == SEG_RUN {
        let mut t = vec![0u8; seg.len];
        run_fwd(&b[seg.at..], seg, &mut t);
        fnv(&t)
    } else {
        fnv(&vec![0u8; seg.len])
    }
}

#[test]
fn segmentation_matches_c() {
    let mut lines = FIXTURE.lines().peekable();
    let mut cases = 0usize;
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(f[0], "file", "unexpected fixture line: {line}");
        let name = f[1].rsplit('/').next().unwrap();
        let lim: usize = f[3].parse().unwrap();
        let whole: bool = f[5] == "1";
        let want_sniff: bool = f[7] == "1";
        let b = data(name);

        assert_eq!(sniff(b, whole), want_sniff, "{name} lim {lim}");

        let used_line = lines.next().unwrap();
        let u: Vec<&str> = used_line.split_whitespace().collect();
        assert_eq!(u[0], "used");
        let want_used: usize = u[1].parse().unwrap();
        let want_nseg: usize = u[3].parse().unwrap();

        let (segs, used) = segments(b, lim, whole);
        assert_eq!(used, want_used, "{name} lim {lim} used");
        assert_eq!(segs.len(), want_nseg, "{name} lim {lim} nseg");
        for seg in &segs {
            let l = lines.next().unwrap();
            let s: Vec<&str> = l.split_whitespace().collect();
            assert_eq!(s[0], "seg");
            let at: usize = s[1].parse().unwrap();
            let len: usize = s[2].parse().unwrap();
            let run: u8 = s[3].parse().unwrap();
            let nfr: u32 = s[4].parse().unwrap();
            let freeb: u32 = s[5].parse().unwrap();
            let want_sum: u64 = s[6].parse().unwrap();
            assert_eq!(seg.at, at, "{name} lim {lim} seg.at");
            assert_eq!(seg.len, len, "{name} lim {lim} seg.len");
            assert_eq!(seg.run, run, "{name} lim {lim} seg.run");
            assert_eq!(seg.nfr, nfr, "{name} lim {lim} seg.nfr");
            assert_eq!(seg.freeb, freeb, "{name} lim {lim} seg.freeb");
            assert_eq!(
                fwd_checksum(b, seg),
                want_sum,
                "{name} lim {lim} seg@{at} forward transform"
            );
        }
        cases += 1;
    }
    assert_eq!(cases, 16, "fixture should cover all scan cases");
}
