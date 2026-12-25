// SPDX-License-Identifier: GPL-3.0-only

//! `.blr` Opus archive expansion (`opus_unpack`).

use blr_core::archive::Archive;
use blr_core::{Error, Result};

use super::dec::OpusDecoder;
use super::packet::OPUS_INVALID_PACKET;
use super::packet::{parse_packet, OPUS_BAD_ARG};
use crate::hooks::Hook;
use crate::model::frame::{OPage, OcState, OPUS_MAXPKT};
use crate::model::{self, Balrogg};

const CMT_MAXLEN: usize = 120 * 1024 * 1024;

struct PageWriter<'a> {
    pages: &'a [OPage],
    serial: u32,
    pg: usize,
    seg: usize,
    body: usize,
    partial: usize,
    page: Vec<u8>,
    out: &'a mut Vec<u8>,
}

impl<'a> PageWriter<'a> {
    fn new(pages: &'a [OPage], serial: u32, out: &'a mut Vec<u8>) -> Self {
        Self {
            pages,
            serial,
            pg: 0,
            seg: 0,
            body: 0,
            partial: 0,
            page: vec![0u8; 27 + 255 + 65025],
            out,
        }
    }

    fn flush(&mut self) {
        let p = self.pages[self.pg];
        let nsegs = p.nsegs as usize;
        let size = 27 + nsegs + self.body;
        let o = &mut self.page;
        o[..4].copy_from_slice(b"OggS");
        o[4] = 0;
        o[5] = p.htype as u8;
        o[6..14].copy_from_slice(&p.granule.to_le_bytes());
        o[14..18].copy_from_slice(&self.serial.to_le_bytes());
        o[18..22].copy_from_slice(&p.seqno.to_le_bytes());
        o[22..26].copy_from_slice(&[0, 0, 0, 0]);
        o[26] = nsegs as u8;
        let crc = blr_core::ogg_crc::page_crc(&o[..size]);
        o[22..26].copy_from_slice(&crc.to_le_bytes());
        self.out.extend_from_slice(&o[..size]);
        self.pg += 1;
        self.seg = 0;
        self.body = 0;
    }

    fn empty(&mut self) {
        while self.pg < self.pages.len() && self.pages[self.pg].nsegs == 0 {
            self.flush();
        }
    }

    fn lace(&mut self) {
        let nsegs = self.pages[self.pg].nsegs as usize;
        self.page[27 + self.seg] = self.partial as u8;
        self.partial = 0;
        self.seg += 1;
        if self.seg == nsegs {
            self.flush();
        }
    }

    fn bytes(&mut self, mut packet: &[u8]) {
        while !packet.is_empty() {
            let take = packet.len().min(255 - self.partial);
            self.empty();
            let nsegs = self.pages[self.pg].nsegs as usize;
            let at = 27 + nsegs + self.body;
            self.page[at..at + take].copy_from_slice(&packet[..take]);
            self.body += take;
            self.partial += take;
            packet = &packet[take..];
            if self.partial == 255 {
                self.lace();
            }
        }
    }

    fn endpacket(&mut self) {
        self.empty();
        self.lace();
    }

    fn packet(&mut self, packet: &[u8]) {
        self.bytes(packet);
        self.endpacket();
    }
}

/// Expand one Opus `.blr` archive back to the original Ogg stream.
pub fn unpack(data: &[u8]) -> Result<Vec<u8>> {
    let a = Archive::parse(data)?;
    if !a.header.is_opus() {
        return Err(Error::Unsupported("not an Opus archive"));
    }
    if a.header.has_gaps() {
        return Err(Error::Unsupported("Opus archives with Ogg gaps"));
    }
    let cfg_id = model::OM_CFG0 + a.header.cfg as u16;
    let cfg = model::config(cfg_id).ok_or(Error::Unsupported("Opus configuration"))?;
    if !model::supported(cfg_id) {
        return Err(Error::Unsupported("Opus model configuration"));
    }
    let want_streams = 1 + usize::from(cfg.oz != 0);
    if a.streams.len() != want_streams {
        return Err(Error::Unsupported("Opus archive stream count"));
    }
    let stream = a.stream(0).unwrap().to_vec();
    let mut model = Balrogg::new(cfg_id, true, stream).ok_or(Error::Unsupported("Opus model"))?;
    if cfg.oz != 0 {
        model.oz_enable_decode(a.stream(1).unwrap().to_vec());
    }
    model.set_length(a.header.original_size);
    model.pvq_choice();

    let mut out: Vec<u8> = Vec::with_capacity(a.header.original_size as usize);
    let mut links = 0usize;
    loop {
        let mut more = 0;
        model.link(&mut more);
        if more == 0 {
            break;
        }
        model.reset_link();
        let mut u = 0u32;
        model.count(model::frame::K_COUNT, &mut u);
        if !(2..=1 << 24).contains(&u) {
            return Err(Error::Malformed("invalid packet count"));
        }
        let npk = u as usize;
        model.count(model::frame::K_COUNT | 0x100, &mut u);
        if !(1..=1 << 24).contains(&u) {
            return Err(Error::Malformed("invalid page count"));
        }
        let npg = u as usize;
        let mut serial = 0u32;
        model.oc_u32(&mut serial);

        let mut pages = Vec::with_capacity(npg);
        let mut cs = OcState::default();
        for _ in 0..npg {
            let mut p = OPage::default();
            model.page(&mut cs, &mut p);
            pages.push(p);
        }

        let mut head = vec![0u8; 65536];
        let mut hn = 0i32;
        model.blob(&mut head, &mut hn);
        if hn < 19 || &head[..8] != b"OpusHead" {
            return Err(Error::Malformed("missing OpusHead"));
        }
        let channels = head[9] as i32;
        if !(1..=2).contains(&channels) || head[18] != 0 {
            return Err(Error::Unsupported("Opus channel mapping"));
        }

        model.count(model::frame::K_COUNT | 0x200, &mut u);
        if u as usize > CMT_MAXLEN {
            return Err(Error::Limit("Opus comments"));
        }
        model.gap_class();
        let mut comments = model.comment_packet(&[], u as usize, model.comment_flags());
        comments.truncate(u as usize);

        let mut w = PageWriter::new(&pages, serial, &mut out);
        w.packet(&head[..hn as usize]);
        w.packet(&comments);

        let mut dec = OpusDecoder::new(channels);
        let mut celt_ctx = model.context();
        let mut packet = vec![0u8; OPUS_MAXPKT as usize];
        for _i in 2..npk {
            let mut nhdr = 0i32;
            let mut l = 0i32;
            model.packet_hdr(&mut cs, &mut nhdr, &mut packet, &mut l);
            if !(1..=OPUS_MAXPKT).contains(&l) || nhdr < 1 || nhdr > l {
                return Err(Error::Malformed("Opus packet header"));
            }
            for b in &mut packet[nhdr as usize..l as usize] {
                *b = 0;
            }
            let parsed = match parse_packet(&packet[..l as usize]) {
                Ok(p) => p,
                Err(e) => return Err(conv(e)),
            };
            if parsed.payload_offset != nhdr as usize {
                return Err(Error::Malformed("Opus packet header mismatch"));
            }
            let sum: usize = parsed.frames.iter().map(|f| f.len()).sum();
            if nhdr as usize + sum > l as usize {
                return Err(Error::Malformed("Opus packet frames"));
            }
            model.packet_trailer(&mut packet[nhdr as usize + sum..l as usize]);

            let input = packet[..l as usize].to_vec();
            let flags = model.comment_flags();
            let _ = flags;
            let th1 = model.th1();
            let mut h = Hook::synthesize(input.clone(), l as u32, model);
            h.ctx = celt_ctx;
            h.set_th1(th1);
            let ret = dec.decode_to(&input, &mut h, Some(&mut packet[..l as usize]));
            celt_ctx = h.ctx;
            let (_, m) = h.finish_with_model();
            model = m;
            if ret != 0 {
                return Err(conv(ret));
            }
            w.packet(&packet[..l as usize]);
        }
        w.empty();
        if w.pg != pages.len() || w.seg != 0 {
            return Err(Error::Malformed("Opus page layout"));
        }
        links += 1;
    }
    if links == 0 {
        return Err(Error::Malformed("no Opus stream"));
    }
    if out.len() as u64 != a.header.original_size {
        return Err(Error::Malformed("Opus decoded size mismatch"));
    }
    if blr_core::crc32c::crc32c(0, &out) != a.header.crc32c {
        return Err(Error::Malformed("Opus decoded CRC mismatch"));
    }
    Ok(out)
}

fn conv(e: i32) -> Error {
    if e == OPUS_BAD_ARG || e == OPUS_INVALID_PACKET {
        Error::Malformed("Opus packet")
    } else {
        Error::Malformed("Opus decode")
    }
}
