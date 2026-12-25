// SPDX-License-Identifier: GPL-3.0-only

use blr_vorbis::codebook::{length_hash, parse_codebooks};

#[test]
fn parses_real_setup_codebooks() {
    let packet = include_bytes!("fixtures/vorbis_setup_tone48k.bin");
    let summary = include_str!("fixtures/vorbis_codebook_summary.txt");
    let (_, books, _) = parse_codebooks(packet).expect("codebooks");
    let mut lines = summary.lines();
    assert_eq!(lines.next(), Some("nbk 42"));
    assert_eq!(books.len(), 42);
    for (i, book) in books.iter().enumerate() {
        let line = lines.next().expect("summary line");
        let f: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(f[0], "bk");
        assert_eq!(f[1].parse::<usize>().unwrap(), i);
        assert_eq!(f[2].parse::<u32>().unwrap(), book.dim, "book {i} dim");
        assert_eq!(f[3].parse::<u32>().unwrap(), book.ent, "book {i} ent");
        assert_eq!(
            f[4].parse::<u32>().unwrap(),
            u32::from(book.look),
            "book {i} look"
        );
        assert_eq!(
            f[5].parse::<u64>().unwrap(),
            length_hash(book),
            "book {i} lengths"
        );
    }
}
