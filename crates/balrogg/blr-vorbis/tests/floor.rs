// SPDX-License-Identifier: GPL-3.0-only

use blr_vorbis::codebook::parse_codebooks;
use blr_vorbis::floor::{floor_hash, parse_floors};

#[test]
fn parses_real_setup_floors() {
    let packet = include_bytes!("fixtures/vorbis_setup_tone48k.bin");
    let (mut ctx, _books, pos) = parse_codebooks(packet).expect("codebooks");
    let (_, floors) = parse_floors(packet, pos, &mut ctx).expect("floors");
    let summary = include_str!("fixtures/vorbis_floor_summary.txt");
    let mut lines = summary.lines();
    assert_eq!(lines.next(), Some("nfl 2"));
    assert_eq!(floors.len(), 2);
    for (i, f) in floors.iter().enumerate() {
        let line = lines.next().expect("floor line");
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts[0], "fl");
        assert_eq!(parts[1].parse::<usize>().unwrap(), i);
        assert_eq!(parts[2].parse::<u64>().unwrap(), floor_hash(f), "floor {i}");
    }
}
