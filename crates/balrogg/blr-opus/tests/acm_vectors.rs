// SPDX-License-Identifier: GPL-3.0-only

use blr_opus::model::acm::{build_tables, Acm, ACM_OPUSG, ACM_VLITE, ACM_W16};
use blr_opus::model::core::Core;

const VECTORS: &str = include_str!("fixtures/acm_vectors.txt");

fn next_line<'a>(it: &mut impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    it.next().unwrap().split_whitespace().collect()
}

#[test]
fn acm_matches_c() {
    let tables = build_tables();
    let mut it = VECTORS.lines();
    for prof in [ACM_VLITE, ACM_OPUSG | ACM_W16] {
        let mut core = Core::new(false, Vec::new());
        let mut acm = Acm::new(prof, &tables);
        let mut pos = 0usize;
        let check_b = |acm: &Acm, pos: &mut usize, it: &mut std::str::Lines| {
            let f = next_line(it);
            assert_eq!(f[0], "B");
            let want: u32 = f[1].parse().unwrap();
            assert_eq!(acm.trace[*pos], want, "bit p0 at {pos}");
            *pos += 1;
        };
        for step in 0..2000u32 {
            let p1 = 1000 + (step.wrapping_mul(2654435761) & 0xFFFF);
            let node = (step as u64)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(7);
            let bit = (step.wrapping_mul(2654435761) >> 13) & 1 != 0;
            acm.bit(bit, p1, node, &tables, &mut core);
            check_b(&acm, &mut pos, &mut it);
        }
        for step in 0..400u32 {
            let n = 2 + step % 31;
            let mut pmf = [0u64; 64];
            for (i, slot) in pmf.iter_mut().take(n as usize).enumerate() {
                *slot = 1 + ((i * 37 + step as usize * 13) % 100) as u64;
            }
            let v = step % n;
            let base = (step as u64).wrapping_mul(131).wrapping_add(5);
            let lo = acm.qtree(
                v,
                &pmf,
                n as usize,
                base,
                5,
                step & 1 != 0,
                &tables,
                &mut core,
            );
            loop {
                let f = next_line(&mut it);
                if f[0] == "Q" {
                    assert_eq!(lo, f[1].parse::<u32>().unwrap(), "qtree step {step}");
                    break;
                }
                assert_eq!(f[0], "B");
                let want: u32 = f[1].parse().unwrap();
                assert_eq!(acm.trace[pos], want, "qtree bit at {pos}");
                pos += 1;
            }
            let base = (step as u64).wrapping_mul(257).wrapping_add(11);
            let lo = acm.utree(v, n, base, &tables, &mut core);
            loop {
                let f = next_line(&mut it);
                if f[0] == "U" {
                    assert_eq!(lo, f[1].parse::<u32>().unwrap(), "utree step {step}");
                    break;
                }
                assert_eq!(f[0], "B");
                let want: u32 = f[1].parse().unwrap();
                assert_eq!(acm.trace[pos], want, "utree bit at {pos}");
                pos += 1;
            }
        }
    }
    assert!(it.next().is_none());
}
