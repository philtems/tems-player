use oac::packet::{
    self, Bandwidth, FRAME_DURATIONS, Format, MAX_FRAME_SIZE, Mode, Packet, PacketConfig, Toc,
};

fn counts_for(units: u8) -> &'static [u8] {
    match units {
        1 => &[1, 2, 4, 8, 16, 24, 32, 48],
        2 => &[1, 2, 4, 8, 12, 16, 24],
        4 => &[1, 2, 4, 6, 8, 12],
        8 => &[1, 2, 3, 4, 6],
        16 => &[1, 2, 3],
        24 => &[1, 2],
        _ => &[1],
    }
}

#[test]
fn toc_roundtrips_for_every_standard_configuration() {
    for &units in &FRAME_DURATIONS {
        for &bandwidth in &[
            Bandwidth::Narrowband,
            Bandwidth::Mediumband,
            Bandwidth::Wideband,
            Bandwidth::Superwideband,
            Bandwidth::Fullband,
        ] {
            for &mode in &[Mode::CeltOnly, Mode::SilkOnly, Mode::Hybrid] {
                // Skip combinations the encoder never produces.
                let valid = match mode {
                    Mode::CeltOnly => {
                        bandwidth != Bandwidth::Mediumband && matches!(units, 1 | 2 | 4 | 8)
                    }
                    Mode::SilkOnly => {
                        matches!(
                            bandwidth,
                            Bandwidth::Narrowband | Bandwidth::Mediumband | Bandwidth::Wideband
                        ) && matches!(units, 4 | 8 | 16 | 24)
                    }
                    Mode::Hybrid => {
                        matches!(bandwidth, Bandwidth::Superwideband | Bandwidth::Fullband)
                            && matches!(units, 4 | 8)
                    }
                };
                if !valid {
                    continue;
                }
                for &count in counts_for(units) {
                    for &channels in &[1u16, 2, 3, 7, 15, 16, 255, 256] {
                        if mode != Mode::CeltOnly && channels > 2 {
                            continue;
                        }
                        let config = PacketConfig {
                            mode,
                            bandwidth,
                            duration_units: units,
                            channels,
                            format: Format::Standard,
                        };
                        let mut buf = [0u8; 8];
                        let n = packet::write_toc(&config, count, true, true, &mut buf).unwrap();
                        let toc = Toc::parse(&buf[..n]).unwrap();
                        assert_eq!(toc.mode, mode, "mode {mode:?} {config:?}");
                        assert_eq!(toc.bandwidth, bandwidth, "{config:?}");
                        assert_eq!(toc.duration_units, units, "{config:?}");
                        assert_eq!(toc.frame_count, count, "{config:?}");
                        assert_eq!(toc.format, Format::Standard, "{config:?}");
                        assert_eq!(toc.channels, channels, "{config:?}");
                        assert!(toc.padding);
                        if n > 1 {
                            assert!(toc.vbr);
                        }
                        assert_eq!(toc.header_len, n);
                    }
                }
            }
        }
    }
}

#[test]
fn toc_roundtrips_for_every_ambisonics_order() {
    for order in 0u8..=oac::MAX_AMBISONICS_ORDER {
        let channels = (u16::from(order) + 1) * (u16::from(order) + 1);
        for &units in &[1u8, 2, 4, 8] {
            for &count in counts_for(units) {
                let config = PacketConfig {
                    mode: Mode::CeltOnly,
                    bandwidth: Bandwidth::Fullband,
                    duration_units: units,
                    channels,
                    format: Format::Ambisonics,
                };
                let mut buf = [0u8; 8];
                let n = packet::write_toc(&config, count, false, false, &mut buf).unwrap();
                assert_eq!(n, 2);
                let toc = Toc::parse(&buf[..n]).unwrap();
                assert_eq!(toc.format, Format::Ambisonics);
                assert_eq!(toc.channels, channels);
                assert_eq!(toc.frame_count, count);
                assert_eq!(toc.duration_units, units);
            }
        }
    }
}

#[test]
fn frame_size_coding_boundaries() {
    for &size in &[0usize, 1, 191, 192, 193, 8383, 8384, 8385, MAX_FRAME_SIZE] {
        let mut buf = [0u8; 3];
        let n = packet::write_size(size, &mut buf).unwrap();
        assert_eq!(n, packet::size_bytes(size));
        assert_eq!(packet::read_size(&buf, 0, n).unwrap(), (size, n));
    }
}

#[test]
fn cbr_and_vbr_packets_roundtrip() {
    let config = PacketConfig {
        mode: Mode::CeltOnly,
        bandwidth: Bandwidth::Fullband,
        duration_units: 8,
        channels: 2,
        format: Format::Standard,
    };
    let f0 = vec![1u8; 10];
    let f1 = vec![2u8; 10];
    let cbr = packet::build_packet(&config, &[&f0, &f1], false, 0).unwrap();
    let parsed = Packet::parse(&cbr).unwrap();
    assert_eq!(parsed.toc.frame_count, 2);
    assert_eq!(parsed.toc.duration_units, 8);
    assert_eq!(parsed.frames, vec![&f0[..], &f1[..]]);
    assert!(parsed.padding.is_empty());

    let a = vec![3u8; 3];
    let b = vec![4u8; 5];
    let c = vec![5u8; 7];
    let vbr = packet::build_packet(&config, &[&a, &b, &c], true, 0).unwrap();
    let parsed = Packet::parse(&vbr).unwrap();
    assert!(parsed.toc.vbr);
    assert_eq!(parsed.toc.frame_count, 3);
    assert_eq!(parsed.frames, vec![&a[..], &b[..], &c[..]]);
}

#[test]
fn padding_roundtrips() {
    let config = PacketConfig {
        mode: Mode::CeltOnly,
        bandwidth: Bandwidth::Fullband,
        duration_units: 1,
        channels: 1,
        format: Format::Standard,
    };
    let frame = vec![0xAAu8; 4];
    for &padding in &[0usize, 1, 2, 253, 254, 255, 508] {
        let packet = packet::build_packet(&config, &[&frame], false, padding).unwrap();
        let parsed = Packet::parse(&packet).unwrap();
        assert_eq!(parsed.frames, vec![&frame[..]]);
        assert_eq!(parsed.padding.len(), padding);
        assert_eq!(parsed.toc.padding, padding > 0);
    }
}

#[test]
fn toc_matches_reference_bytes() {
    let cases = [
        // (mode, bandwidth, units, channels, frames, expected)
        (Mode::CeltOnly, Bandwidth::Fullband, 8, 1, 1, &[0xF8][..]),
        (Mode::CeltOnly, Bandwidth::Fullband, 8, 2, 1, &[0xFC][..]),
        (
            Mode::CeltOnly,
            Bandwidth::Fullband,
            8,
            1,
            2,
            &[0xFA, 0x10][..],
        ),
        (
            Mode::CeltOnly,
            Bandwidth::Fullband,
            8,
            1,
            3,
            &[0xFA, 0x20][..],
        ),
        (
            Mode::CeltOnly,
            Bandwidth::Fullband,
            8,
            1,
            4,
            &[0xFA, 0x30][..],
        ),
        (
            Mode::CeltOnly,
            Bandwidth::Fullband,
            8,
            1,
            6,
            &[0xFA, 0x40][..],
        ),
        (Mode::SilkOnly, Bandwidth::Wideband, 8, 1, 1, &[0x48][..]),
        (Mode::Hybrid, Bandwidth::Fullband, 8, 1, 1, &[0x78][..]),
    ];
    for (mode, bandwidth, units, channels, count, expected) in cases {
        let config = PacketConfig {
            mode,
            bandwidth,
            duration_units: units,
            channels,
            format: Format::Standard,
        };
        let mut buf = [0u8; 8];
        let n = packet::write_toc(&config, count, false, false, &mut buf).unwrap();
        assert_eq!(&buf[..n], expected, "{config:?} x{count}");
    }
}

#[test]
fn invalid_packets_are_rejected() {
    assert!(matches!(Toc::parse(&[]), Err(oac::Error::BadArg(_))));
    // X=1 but no extended byte.
    assert!(Toc::parse(&[0x82]).is_err());
    // 20 ms CELT base (index 3) + F=7 runs past the duration table.
    assert!(Toc::parse(&[0xFA, 0x70]).is_err());
    // P=1 but no padding length.
    assert!(Toc::parse(&[0x81]).is_ok());
    assert!(Packet::parse(&[0x81]).is_err());
    // Padding longer than the packet.
    assert!(Packet::parse(&[0x81, 10]).is_err());
    // CBR payload not divisible by the frame count.
    let not_divisible = [0xFA, 0x10, 0, 0, 0, 0, 0];
    assert!(Packet::parse(&not_divisible).is_err());
    // Ambisonics and SILK cannot signal arbitrary channel counts.
    assert!(packet::validate_config(Mode::CeltOnly, Format::Ambisonics, 3, 1).is_err());
    assert!(packet::validate_config(Mode::SilkOnly, Format::Standard, 3, 1).is_err());
}
