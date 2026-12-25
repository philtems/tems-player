// SPDX-License-Identifier: GPL-3.0-only

use blr_vorbis::codebook::parse_codebooks;
use blr_vorbis::floor::parse_floors;
use blr_vorbis::residue::{parse_residues, residue_hash};

#[test]
fn parses_real_setup_residues() {
    let packet = include_bytes!("fixtures/vorbis_setup_tone48k.bin");
    let (mut ctx, _books, pos) = parse_codebooks(packet).expect("codebooks");
    let (pos, _floors) = parse_floors(packet, pos, &mut ctx).expect("floors");
    let (_, residues) = parse_residues(packet, pos, &mut ctx).expect("residues");
    let summary = include_str!("fixtures/vorbis_residue_summary.txt");
    let mut lines = summary.lines();
    assert_eq!(lines.next(), Some("nrs 2"));
    assert_eq!(residues.len(), 2);
    for (i, r) in residues.iter().enumerate() {
        let line = lines.next().expect("residue line");
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts[0], "rs");
        assert_eq!(parts[1].parse::<usize>().unwrap(), i);
        assert_eq!(
            parts[2].parse::<u64>().unwrap(),
            residue_hash(r),
            "residue {i}"
        );
    }
}
