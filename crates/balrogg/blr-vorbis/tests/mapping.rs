// SPDX-License-Identifier: GPL-3.0-only

use blr_vorbis::codebook::parse_codebooks;
use blr_vorbis::floor::parse_floors;
use blr_vorbis::mapping::{mapping_hash, modes_hash, parse_mappings};
use blr_vorbis::residue::parse_residues;

#[test]
fn parses_real_setup_mappings_and_modes() {
    let packet = include_bytes!("fixtures/vorbis_setup_tone48k.bin");
    let (mut ctx, _books, pos) = parse_codebooks(packet).expect("codebooks");
    let (pos, _floors) = parse_floors(packet, pos, &mut ctx).expect("floors");
    let (pos, _residues) = parse_residues(packet, pos, &mut ctx).expect("residues");
    let (_, maps, modes) = parse_mappings(packet, pos, &mut ctx, 1).expect("mappings");
    let summary = include_str!("fixtures/vorbis_mapping_summary.txt");
    let mut lines = summary.lines();
    assert_eq!(lines.next(), Some("nmp 2 nmd 2"));
    assert_eq!(maps.len(), 2);
    for (i, m) in maps.iter().enumerate() {
        let line = lines.next().expect("mapping line");
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts[0], "mp");
        assert_eq!(parts[1].parse::<usize>().unwrap(), i);
        assert_eq!(
            parts[2].parse::<u64>().unwrap(),
            mapping_hash(m),
            "mapping {i}"
        );
    }
    let md = lines.next().expect("mode line");
    assert_eq!(md, format!("md {}", modes_hash(&modes)));
}
