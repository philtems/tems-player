// SPDX-License-Identifier: GPL-3.0-only

//! Ogg Opus to `.blr` compression (`opus_pack`).

use blr_core::archive::{encode, Header, FLAG_OPUS};
use blr_core::{Error, Result};

use super::dec::OpusDecoder;
use super::packet::{parse_packet, OPUS_BAD_ARG, OPUS_INVALID_PACKET};
use crate::hooks::Hook;
use crate::model::frame::{OPage, OcState};
use crate::model::{self, Balrogg};

struct Ogg {
    pages: Vec<OPage>,
    packets: Vec<Vec<u8>>,
    serial: u32,
}

fn le32(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

fn parse_ogg(input: &[u8]) -> Result<Ogg> {
    let mut pages = Vec::new();
    let mut packets = Vec::new();
    let mut partial = Vec::new();
    let mut pos = 0usize;
    let mut serial = 0u32;
    while pos + 27 <= input.len() {
        if &input[pos..pos + 4] != b"OggS" {
            return Err(Error::Malformed("not an Ogg stream"));
        }
        let nseg = input[pos + 26] as usize;
        if pos + 27 + nseg > input.len() {
            return Err(Error::Malformed("truncated Ogg page"));
        }
        let lace = &input[pos + 27..pos + 27 + nseg];
        let body = pos + 27 + nseg;
        let blen: usize = lace.iter().map(|&b| b as usize).sum();
        if body + blen > input.len() {
            return Err(Error::Malformed("truncated Ogg page body"));
        }
        let page = OPage {
            htype: input[pos + 5] as i32,
            nsegs: nseg as i32,
            seqno: le32(input, pos + 18),
            granule: u64::from_le_bytes(input[pos + 6..pos + 14].try_into().unwrap()),
        };
        if pages.is_empty() {
            serial = le32(input, pos + 14);
        } else if le32(input, pos + 14) != serial {
            return Err(Error::Unsupported("chained Ogg streams"));
        }
        pages.push(page);
        let mut at = body;
        for &l in lace {
            partial.extend_from_slice(&input[at..at + l as usize]);
            at += l as usize;
            if l < 255 {
                packets.push(std::mem::take(&mut partial));
            }
        }
        pos = body + blen;
    }
    if pos != input.len() {
        return Err(Error::Malformed("trailing Ogg bytes"));
    }
    if !partial.is_empty() {
        return Err(Error::Malformed("incomplete Ogg packet"));
    }
    Ok(Ogg {
        pages,
        packets,
        serial,
    })
}

fn gap_class(head: &[u8]) -> i32 {
    // The C code reads the four-byte vendor length and the vendor prefix
    // into one buffer starting at offset 12, then classifies that buffer.
    if head.len() < 12 {
        return 2;
    }
    let n = (le32(head, 8) as usize).min(head.len() - 12).min(16);
    let vendor = &head[12..12 + n];
    if vendor.starts_with(b"libopus") {
        0
    } else if vendor.starts_with(b"ffmpeg")
        || vendor.starts_with(b"Lavf")
        || vendor.starts_with(b"Lavc")
    {
        1
    } else {
        2
    }
}

fn stream_rate(s: &Ogg) -> usize {
    let bytes: u64 = s.packets[2..].iter().map(|p| p.len() as u64).sum();
    let gran = s
        .pages
        .iter()
        .rev()
        .find(|p| p.granule != u64::MAX && p.granule != 0)
        .map(|p| p.granule)
        .unwrap_or(0);
    if gran == 0 {
        0
    } else if (bytes as u128) * 48000 >= 32000u128 * gran as u128 {
        2
    } else if (bytes as u128) * 48000 >= 20000u128 * gran as u128 {
        1
    } else {
        0
    }
}

/// Compress one Ogg Opus stream.
pub fn pack(input: &[u8], cfg_id: u16) -> Result<Vec<u8>> {
    let cfg = model::config(cfg_id).ok_or(Error::Unsupported("Opus configuration"))?;
    if !model::supported(cfg_id) {
        return Err(Error::Unsupported("Opus model configuration"));
    }
    if cfg.oz != 0 {
        // keep the existing oz path single-pass
        return pack_pass(input, cfg_id, false, None).map(|(v, _)| v);
    }
    let s = parse_ogg(input)?;
    let rate = stream_rate(&s);
    let cost = cfg.act != 0 && (cfg.act >> (2 * rate)) & 3 == 2;
    if cost {
        let (_, opts) = pack_pass(input, cfg_id, true, None)?;
        pack_pass(input, cfg_id, false, Some(opts)).map(|(v, _)| v)
    } else {
        pack_pass(input, cfg_id, false, None).map(|(v, _)| v)
    }
}

fn pack_pass(
    input: &[u8],
    cfg_id: u16,
    stat: bool,
    opts: Option<[u8; 4]>,
) -> Result<(Vec<u8>, [u8; 4])> {
    let cfg = model::config(cfg_id).ok_or(Error::Unsupported("Opus configuration"))?;
    if !model::supported(cfg_id) {
        return Err(Error::Unsupported("Opus model configuration"));
    }
    let s = parse_ogg(input)?;
    if s.packets.len() < 2 || s.packets[0].len() < 19 || &s.packets[0][..8] != b"OpusHead" {
        return Err(Error::Malformed("not an Ogg Opus stream"));
    }
    let channels = s.packets[0][9] as i32;
    if !(1..=2).contains(&channels) || s.packets[0][18] != 0 {
        return Err(Error::Unsupported("Opus channel mapping"));
    }
    let mut model =
        Balrogg::new(cfg_id, false, Vec::new()).ok_or(Error::Unsupported("Opus model"))?;
    if let Some(o) = opts {
        model.set_pvq_opts(o);
    }
    model.set_length(input.len() as u64);
    model.set_om_stat(stat);
    if !stat && opts.is_none() && cfg.act != 0 {
        model.prepare_pvq_choice(stream_rate(&s));
    }
    model.pvq_choice();
    if cfg.oz != 0 {
        model.oz_enable_encode();
    }

    let mut more = 1;
    model.link(&mut more);
    model.reset_link();

    let mut u = s.packets.len() as u32;
    model.count(model::frame::K_COUNT, &mut u);
    u = s.pages.len() as u32;
    model.count(model::frame::K_COUNT | 0x100, &mut u);
    let mut serial = s.serial;
    model.oc_u32(&mut serial);

    let mut cs = OcState::default();
    for p in &s.pages {
        let mut p = *p;
        model.page(&mut cs, &mut p);
    }

    let mut head = s.packets[0].clone();
    let mut hn = head.len() as i32;
    model.blob(&mut head, &mut hn);

    let comments = s.packets[1].clone();
    let mut cn = comments.len() as u32;
    model.count(model::frame::K_COUNT | 0x200, &mut cn);
    let gc = gap_class(&comments);
    let mut g = gc;
    model.encode_gap_class(&mut g);
    model.set_gap_cls(gc);
    let flags = model.comment_flags();
    let _ = model.comment_packet(&comments, comments.len(), flags);

    let mut dec = OpusDecoder::new(channels);
    let mut celt_ctx = model.context();
    for pkt in &s.packets[2..] {
        let mut sub = pkt.clone();
        let mut l = sub.len() as i32;
        let (poff0, sum) = match parse_packet(&sub) {
            Ok(p) => (
                p.payload_offset,
                p.frames.iter().map(|f| f.len()).sum::<usize>(),
            ),
            Err(e) => return Err(conv(e)),
        };
        let mut poff = poff0 as i32;
        model.packet_hdr(&mut cs, &mut poff, &mut sub, &mut l);
        let tr = poff as usize + sum;
        if tr > sub.len() {
            return Err(Error::Malformed("Opus packet frames"));
        }
        model.packet_trailer(&mut sub[tr..]);

        let input = sub.clone();
        let th1 = model.th1();
        let mut h = Hook::analyze(input.clone(), l as u32, model);
        h.ctx = celt_ctx;
        h.set_th1(th1);
        let ret = dec.decode(&input, &mut h);
        celt_ctx = h.ctx;
        let (_, m) = h.finish_with_model();
        model = m;
        if ret != 0 {
            return Err(conv(ret));
        }
    }
    more = 0;
    model.link(&mut more);

    let stream = model.finish_stream();
    let raw = model.oz_finish();
    let header = Header {
        flags: FLAG_OPUS,
        cfg: (cfg_id - model::OM_CFG0) as u8,
        original_size: input.len() as u64,
        crc32c: blr_core::crc32c::crc32c(0, input),
    };
    let picks = if stat {
        model.tune_pvq(cfg.lam as i32)
    } else {
        model.pvq_opts()
    };
    let out = if cfg.oz != 0 {
        encode(header, &[&stream, &raw])?
    } else {
        encode(header, &[&stream])?
    };
    Ok((out, picks))
}

fn conv(e: i32) -> Error {
    if e == OPUS_BAD_ARG || e == OPUS_INVALID_PACKET {
        Error::Malformed("Opus packet")
    } else {
        Error::Malformed("Opus decode")
    }
}
