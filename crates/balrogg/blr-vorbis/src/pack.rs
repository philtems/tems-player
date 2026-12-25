// SPDX-License-Identifier: GPL-3.0-only

//! Ogg Vorbis to `.blr` compression (`src/vorbis/pack.c`).

use blr_core::archive::{encode_records, Header, CHUNK_SIZE};
use blr_core::crc32c::crc32c;
use blr_core::rc::{chunk_log_start, chunk_log_take, Encoder};
use blr_core::{Error, Result};

use crate::audio::{AudioEncoder, BitBuf};
use crate::codebook::Ctx;
use crate::comment_codec;
use crate::config;
use crate::model::Model;
use crate::ogg::{self, OggHdr, Page};
use crate::setup::{parse_ident, Info};
use crate::setup_codec::{self, Setup};
use crate::tier::Tier;

/// Base configuration id stored in Vorbis archives.
pub const CFG0: i32 = 100;

struct Pg {
    page: Page,
    off: usize,
}

impl Pg {
    fn body<'a>(&self, input: &'a [u8]) -> &'a [u8] {
        &input[self.off + self.page.body_at..self.off + self.page.len]
    }
}

fn ilog(v: u32) -> u32 {
    if v == 0 {
        0
    } else {
        32 - v.leading_zeros()
    }
}

fn parse_pages(input: &[u8]) -> Result<Vec<Pg>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let mut ended = false;
    while at < input.len() {
        let page =
            ogg::parse(&input[at..]).ok_or(Error::Unsupported("gapped or malformed Ogg stream"))?;
        if !ogg::crc_ok(&input[at..at + page.len]) {
            return Err(Error::Unsupported("gapped or malformed Ogg stream"));
        }
        if ended && page.kind & 2 == 0 {
            return Err(Error::Unsupported("gapped Ogg stream"));
        }
        ended = page.kind & 4 != 0;
        out.push(Pg { page, off: at });
        at += out.last().unwrap().page.len;
    }
    if out.is_empty() {
        return Err(Error::Malformed("empty Ogg stream"));
    }
    Ok(out)
}

fn pkt_samples(setup: Option<&Setup>, info: Option<&Info>, pkt: &[u8]) -> Option<u32> {
    if pkt.is_empty() || pkt[0] & 1 != 0 {
        return Some(0);
    }
    let setup = setup?;
    let info = info?;
    let d = ilog(setup.modes.nmode - 1);
    let mut bits = BitBuf::new(pkt.to_vec());
    bits.get(1)?;
    let md = bits.get(d)? as usize;
    if md >= setup.modes.nmode as usize {
        return None;
    }
    let half = if setup.modes.blockflag[md] != 0 {
        info.block1
    } else {
        info.block0
    } / 2;
    Some(half)
}

fn page_samples(
    setup: Option<&Setup>,
    info: Option<&Info>,
    page: &Page,
    body: &[u8],
    carry: &mut u32,
) -> Option<u32> {
    let frag = page.np() > 0 && page.kind & 1 != 0;
    let mut s = 0u32;
    let mut tl = 0u32;
    let mut at = 0usize;
    for i in 0..page.np() {
        let pl = page.plen(i);
        let last = i + 1 == page.np();
        let pk = body.get(at..at + pl)?;
        at += pl;
        if pl == 0 || (i == 0 && frag) {
            continue;
        }
        if last && page.tail {
            tl = pkt_samples(setup, info, pk)?;
        } else {
            s = s.wrapping_add(pkt_samples(setup, info, pk)?);
        }
    }
    if frag && !(page.np() == 1 && page.tail) {
        s = s.wrapping_add(*carry);
        *carry = 0;
    }
    if tl != 0 {
        *carry = tl;
    }
    Some(s)
}

/// Compress one Ogg Vorbis stream at configuration `cfg`.
pub fn pack(input: &[u8], cfg: i32) -> Result<Vec<u8>> {
    let conf = config::find(cfg as i16).ok_or(Error::Unsupported("Vorbis configuration"))?;
    if cfg != 112 || conf.pre != 3 || conf.vidx != 3 {
        return Err(Error::Unsupported("Vorbis configuration"));
    }
    let pages = parse_pages(input)?;
    let npages = pages.len();

    let mut links: Vec<Link> = Vec::new();
    let mut eos = true;
    for (k, pg) in pages.iter().enumerate() {
        if pg.page.kind & 2 != 0 {
            links.push(Link {
                a: k,
                z: k,
                serial: pg.page.serial,
                rep: None,
                hdup: None,
                rec: false,
                keep: false,
                setup: None,
            });
            eos = false;
        }
        if links.is_empty() {
            return Err(Error::Malformed("page precedes any Ogg bitstream"));
        }
        if eos {
            return Err(Error::Malformed("page follows end of Ogg stream"));
        }
        let len = links.len();
        links[len - 1].z = k;
        links[len - 1].serial = pg.page.serial;
        if pg.page.kind & 4 != 0 {
            eos = true;
        }
    }

    let mut hdrs = vec![false; npages];
    for (k, pg) in pages.iter().enumerate() {
        hdrs[k] = allhdr(pg, input);
    }
    let mut skip = vec![false; npages];
    let nl = links.len();
    for i in 0..nl {
        if !one_serial(&pages, &links[i]) {
            continue;
        }
        let (xo, xn) = run_of(&pages, &links[i]);
        for j in 0..i {
            if links[j].rep.is_some() {
                continue;
            }
            let (yo, yn) = run_of(&pages, &links[j]);
            if xn == yn && same_run(input, xo, yo, xn) {
                links[i].rep = Some(j);
                links[j].rec = true;
                break;
            }
        }
        if links[i].rep.is_some() {
            continue;
        }
        if let Some((xo, xn)) = hdr_run(&pages, &links[i], &hdrs) {
            for j in 0..i {
                if links[j].rep.is_some() || links[j].hdup.is_some() {
                    continue;
                }
                if let Some((yo, yn)) = hdr_run(&pages, &links[j], &hdrs) {
                    if xn == yn && same_run(input, xo, yo, xn) {
                        links[i].hdup = Some(j);
                        links[j].keep = true;
                        break;
                    }
                }
            }
        }
        if links[i].hdup.is_some() {
            for k in links[i].a + 1..=links[i].z {
                if !hdrs[k] {
                    break;
                }
                skip[k] = true;
            }
        }
    }

    let olen = input.len() as u64;
    let mut tier = Tier::new(olen);
    let mut hdr = OggHdr::new();
    let mut ctx = Ctx::new();
    let mut lrep = Model::new(BACKCFG);
    let mut hrep = Model::new(BACKCFG);
    let mut setups: Vec<Setup> = Vec::new();
    let mut audio: Option<AudioEncoder> = None;
    let mut link_streams: Vec<Vec<u8>> = Vec::new();
    let mut rec_links: Vec<usize> = Vec::new();
    let mut keep_links: Vec<usize> = Vec::new();
    let mut cp = [0x8000u16; 32];
    let mut e0 = Encoder::new();
    e0.set_log_id(Some(1));
    let mut prev = 0usize;
    chunk_log_start();

    for i in 0..nl {
        e0.encode_bit(&mut cp[prev], true);
        prev = 1;
        if let Some(rep) = links[i].rep {
            e0.encode_bit(&mut cp[2], true);
            let j = rec_links
                .iter()
                .position(|&r| r == rep)
                .ok_or(Error::Malformed("replayed run is not recorded"))?;
            lrep.encode(&mut e0, (rec_links.len() - 1 - j) as u32);
            hdr.encode_serial(&mut e0, links[i].serial);
            continue;
        }
        e0.encode_bit(&mut cp[2], false);
        e0.encode_bit(&mut cp[6], links[i].rec);
        e0.encode_bit(&mut cp[10], links[i].hdup.is_some());
        if let Some(h) = links[i].hdup {
            let j = keep_links
                .iter()
                .position(|&r| r == h)
                .ok_or(Error::Malformed("reused header is not kept"))?;
            hrep.encode(&mut e0, (keep_links.len() - 1 - j) as u32);
        } else {
            e0.encode_bit(&mut cp[14], links[i].keep);
        }
        let npage = (links[i].a..=links[i].z).filter(|&k| !skip[k]).count();
        e0.encode_bits(npage as u64, 32);

        hdr.reset();
        let et_id = (2 + 3 * i) as u32;
        let em_id = (3 + 3 * i) as u32;
        let eb_id = (4 + 3 * i) as u32;
        let mut eb = Encoder::new();
        let mut em = Encoder::new();
        let mut et = Encoder::new();
        et.set_log_id(Some(et_id));
        em.set_log_id(Some(em_id));
        eb.set_log_id(Some(eb_id));
        let mut stream_held = false;
        if let Some(a) = audio.as_mut() {
            a.reset_link(
                std::mem::replace(&mut eb, Encoder::new()),
                std::mem::replace(&mut em, Encoder::new()),
                std::mem::replace(&mut et, Encoder::new()),
            );
            a.set_log_ids(Some(et_id), Some(em_id), Some(eb_id));
            a.set_shifts(tier.ish, tier.csh, tier.zsh);
            eb = a.take_stream();
            stream_held = true;
        }
        let (a, z) = (links[i].a, links[i].z);
        let mut info: Option<Info> = None;
        let mut setup: Option<Setup> = links[i]
            .hdup
            .and_then(|h| links[h].setup)
            .map(|s| setups[s].clone());
        let mut w = 0usize;
        let mut spill = 0usize;
        let mut cont = false;
        let mut carry = 0u32;
        let setups_before = setups.len();

        for k in a..=z {
            let pg = &pages[k];
            let body = pg.body(input);
            let np = pg.page.np();
            let mut df = vec![false; np];
            let mut o = 0usize;
            for (j, slot) in df.iter_mut().enumerate().take(np) {
                let pl = pg.page.plen(j);
                if ogg::whole(&pg.page, j) && pl > 0 && body[o] & 1 == 0 {
                    *slot = true;
                }
                o += pl;
            }
            let first_page = k == a;
            if !skip[k] {
                if let Some(enc) = audio.as_mut() {
                    hdr.encode_page(enc.mode.stream(), &pg.page, first_page, &df);
                } else {
                    hdr.encode_page(&mut em, &pg.page, first_page, &df);
                }
            }
            let mut at = 0usize;
            for (j, &is_open) in df.iter().enumerate().take(np) {
                let pl = pg.page.plen(j);
                let off = at;
                at += pl;
                if j == 0 && pg.page.kind & 1 != 0 && cont {
                    if pl > spill {
                        return Err(Error::Malformed("continued packet exceeds its link"));
                    }
                    spill -= pl;
                    if !(np == 1 && pg.page.tail) {
                        if spill != 0 {
                            return Err(Error::Malformed("continued packet is short"));
                        }
                        cont = false;
                    }
                    continue;
                }
                if pl == 0 {
                    continue;
                }
                let mut joined = Vec::new();
                let pkt: &[u8] = if j + 1 == np && pg.page.tail {
                    joined.extend_from_slice(&body[off..off + pl]);
                    let mut k2 = k + 1;
                    let mut total = pl;
                    loop {
                        if k2 > z {
                            return Err(Error::Malformed("continued packet exceeds its link"));
                        }
                        let p2 = &pages[k2];
                        if p2.page.kind & 1 == 0 || p2.page.np() == 0 {
                            return Err(Error::Malformed("missing page continuation"));
                        }
                        let b2 = p2.body(input);
                        let first = p2.page.plen(0);
                        let end = first.min(b2.len());
                        joined.extend_from_slice(&b2[..end]);
                        total += end;
                        if !(p2.page.np() == 1 && p2.page.tail) {
                            break;
                        }
                        k2 += 1;
                    }
                    spill = total - pl;
                    cont = true;
                    if let Some(enc) = audio.as_mut() {
                        hdr.encode_cont(enc.mode.stream(), spill as u32);
                    } else {
                        hdr.encode_cont(&mut em, spill as u32);
                    }
                    &joined
                } else {
                    &body[off..off + pl]
                };
                if pkt.is_empty() {
                    continue;
                }
                if pkt[0] & 1 != 0 {
                    if w >= 3 {
                        return Err(Error::Malformed("too many Vorbis header packets"));
                    }
                    if !skip[k] {
                        match w {
                            0 => {
                                eb = setup_codec::encode_ident_into(pkt, &mut ctx, eb).ok_or(
                                    Error::Malformed("invalid Vorbis identification header"),
                                )?;
                                let inf = parse_ident(pkt).ok_or(Error::Malformed(
                                    "invalid Vorbis identification header",
                                ))?;
                                tier.header(olen, inf.rate, inf.bitrate_nominal as i32, inf.block1);
                                info = Some(inf);
                                if let Some(a) = audio.as_mut() {
                                    a.set_shifts(tier.ish, tier.csh, tier.zsh);
                                }
                            }
                            1 => {
                                eb = comment_codec::encode_into(pkt, eb)
                                    .ok_or(Error::Malformed("invalid Vorbis comment header"))?;
                            }
                            _ => {
                                let ch = u32::from(
                                    info.ok_or(Error::Malformed("setup before identification"))?
                                        .channels,
                                );
                                let (e, st) = setup_codec::encode_setup_into(pkt, ch, &mut ctx, eb)
                                    .ok_or(Error::Malformed("invalid Vorbis setup header"))?;
                                eb = e;
                                let clears = ctx.clear;
                                ctx.clear = [false; crate::codebook::VB_NSLOT];
                                if audio.is_none() {
                                    let e = std::mem::replace(&mut eb, Encoder::new());
                                    let m = std::mem::replace(&mut em, Encoder::new());
                                    let mut a =
                                        AudioEncoder::new_level_tuned_with(tier.tune(), e, m);
                                    a.set_log_ids(Some(et_id), Some(em_id), Some(eb_id));
                                    a.set_shifts(tier.ish, tier.csh, tier.zsh);
                                    a.clear_slots(&clears);
                                    audio = Some(a);
                                } else if let Some(a) = audio.as_mut() {
                                    a.clear_slots(&clears);
                                }
                                setups.push(st.clone());
                                setup = Some(st);
                            }
                        }
                    }
                    w += 1;
                    if w == 3 && stream_held {
                        if let Some(a) = audio.as_mut() {
                            a.set_stream(std::mem::replace(&mut eb, Encoder::new()));
                        }
                        stream_held = false;
                    }
                } else {
                    if skip[k] {
                        return Err(Error::Malformed("dropped page continues audio"));
                    }
                    if w != 3 {
                        return Err(Error::Malformed("audio before the setup header"));
                    }
                    if audio.is_none() {
                        let e = std::mem::replace(&mut eb, Encoder::new());
                        let m = std::mem::replace(&mut em, Encoder::new());
                        audio = Some(AudioEncoder::new_level_tuned_with(tier.tune(), e, m));
                        audio
                            .as_mut()
                            .unwrap()
                            .set_log_ids(Some(et_id), Some(em_id), Some(eb_id));
                    }
                    let audio = audio.as_mut().unwrap();
                    audio.set_shifts(tier.ish, tier.csh, tier.zsh);
                    let st = setup
                        .as_ref()
                        .ok_or(Error::Malformed("missing Vorbis setup"))?;
                    let inf = info
                        .as_ref()
                        .ok_or(Error::Malformed("missing identification"))?;
                    audio
                        .code_packet_open(st, inf, pkt, pg.page.kind & 1 != 0, is_open)
                        .ok_or(Error::Malformed("invalid Vorbis audio packet"))?;
                }
            }
            let s = page_samples(setup.as_ref(), info.as_ref(), &pg.page, body, &mut carry)
                .ok_or(Error::Malformed("invalid Vorbis page"))?;
            hdr.step(s);
        }
        if cont {
            return Err(Error::Malformed("continued packet is short"));
        }
        if setups.len() > setups_before {
            links[i].setup = Some(setups.len() - 1);
        }
        if let Some(a) = audio.as_mut() {
            if stream_held {
                a.set_stream(std::mem::replace(&mut eb, Encoder::new()));
            }
            let (b, m, t) = a.finish_link();
            link_streams.push(t);
            link_streams.push(m);
            link_streams.push(b);
        } else {
            link_streams.push(et.finish());
            link_streams.push(em.finish());
            link_streams.push(eb.finish());
        }
        ctx.endlink();
        if links[i].rec {
            rec_links.push(i);
        }
        if links[i].keep {
            keep_links.push(i);
        }
    }
    e0.encode_bit(&mut cp[prev], false);
    let control = e0.finish();
    let events = chunk_log_take();
    if std::env::var_os("LONG").is_some() {
        eprintln!(
            "EVENTS {} ids {:?}",
            events.len(),
            &events[..events.len().min(12)]
        );
    }

    let nstream = 1 + link_streams.len();
    let mut emitted = vec![0usize; nstream + 1];
    let mut records: Vec<(u32, &[u8])> = Vec::new();
    for id in events {
        if id == 0 || id as usize >= emitted.len() {
            return Err(Error::Malformed("invalid chunk log stream"));
        }
        let data = if id == 1 {
            control.as_slice()
        } else {
            link_streams[id as usize - 2].as_slice()
        };
        let off = emitted[id as usize] * CHUNK_SIZE;
        if off + CHUNK_SIZE > data.len() {
            return Err(Error::Malformed("invalid chunk log boundary"));
        }
        records.push((id, &data[off..off + CHUNK_SIZE]));
        emitted[id as usize] += 1;
    }
    let nlinks = link_streams.len() / 3;
    for k in 0..nlinks {
        for id in [2 + 3 * k, 3 + 3 * k, 4 + 3 * k] {
            let id = id as u32;
            let data = link_streams[id as usize - 2].as_slice();
            let mut off = emitted[id as usize] * CHUNK_SIZE;
            if off > data.len() {
                return Err(Error::Malformed("invalid chunk log boundary"));
            }
            while off < data.len() {
                let len = (data.len() - off).min(CHUNK_SIZE);
                records.push((id, &data[off..off + len]));
                off += len;
            }
        }
    }
    {
        let data = control.as_slice();
        let mut off = emitted[1] * CHUNK_SIZE;
        if off > data.len() {
            return Err(Error::Malformed("invalid chunk log boundary"));
        }
        while off < data.len() {
            let len = (data.len() - off).min(CHUNK_SIZE);
            records.push((1, &data[off..off + len]));
            off += len;
        }
    }
    let header = Header {
        flags: 0,
        cfg: (cfg - CFG0) as u8,
        original_size: input.len() as u64,
        crc32c: crc32c(0, input),
    };
    encode_records(header, &records)
}

fn allhdr(pg: &Pg, input: &[u8]) -> bool {
    let page = &pg.page;
    if page.np() == 0 || page.tail || page.kind & 1 != 0 {
        return false;
    }
    let body = pg.body(input);
    let mut at = 0usize;
    for i in 0..page.np() {
        let pl = page.plen(i);
        if pl == 0 || at + pl > body.len() || body[at] & 1 == 0 {
            return false;
        }
        at += pl;
    }
    true
}

fn run_of(pages: &[Pg], l: &Link) -> (usize, usize) {
    let off = pages[l.a].off;
    let end = pages[l.z].off + pages[l.z].page.len;
    (off, end - off)
}

fn one_serial(pages: &[Pg], l: &Link) -> bool {
    (l.a..=l.z).all(|i| pages[i].page.serial == l.serial)
}

fn hdr_run(pages: &[Pg], l: &Link, hdrs: &[bool]) -> Option<(usize, usize)> {
    let mut beg = 0usize;
    let mut end = 0usize;
    let mut n = 0usize;
    for i in l.a + 1..=l.z {
        if !hdrs[i] {
            break;
        }
        if n == 0 {
            beg = pages[i].off;
        }
        end = pages[i].off + pages[i].page.len;
        n += 1;
    }
    if n == 0 {
        None
    } else {
        Some((beg, end - beg))
    }
}

fn same_run(input: &[u8], x: usize, y: usize, n: usize) -> bool {
    let mut ax = x;
    let mut ay = y;
    let end = x + n;
    while ax < end {
        let pa = match ogg::parse(&input[ax..]) {
            Some(p) => p,
            None => return false,
        };
        let pb = match ogg::parse(&input[ay..]) {
            Some(p) => p,
            None => return false,
        };
        if pa.len != pb.len || ax + pa.len > end || ay + pb.len > input.len() {
            return false;
        }
        let ra = &input[ax..ax + pa.len];
        let rb = &input[ay..ay + pb.len];
        for i in 0..ra.len() {
            let skip = (14..18).contains(&i) || (22..26).contains(&i);
            if !skip && ra[i] != rb[i] {
                return false;
            }
        }
        ax += pa.len;
        ay += pb.len;
    }
    true
}

struct Link {
    a: usize,
    z: usize,
    serial: u32,
    rep: Option<usize>,
    hdup: Option<usize>,
    rec: bool,
    keep: bool,
    setup: Option<usize>,
}

const BACKCFG: crate::model::ModelCfg = crate::model::ModelCfg {
    depth: 5,
    sgn: 0,
    shist: 0,
    freeze: 2,
    bank: 1,
    order: 0,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn archives_match_c() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = manifest.join("tests/fixtures/archives");
        let data = manifest.join("../../tests/data");
        for ent in std::fs::read_dir(&dir).expect("fixture directory") {
            let ent = ent.expect("fixture entry");
            let file = ent.file_name().into_string().expect("fixture name");
            let stem = file.trim_end_matches(".bin");
            let ogg = std::fs::read(data.join(format!("{stem}.ogg"))).expect("ogg");
            let want = std::fs::read(ent.path()).expect("archive");
            let got = pack(&ogg, 112).unwrap_or_else(|e| panic!("{stem}: {e:?}"));
            if got != want {
                let at = got.iter().zip(&want).position(|(a, b)| a != b);
                panic!(
                    "{stem}: archive mismatch len {} vs {} at {:?}",
                    got.len(),
                    want.len(),
                    at
                );
            }
            let back =
                crate::unpack::unpack(&want).unwrap_or_else(|e| panic!("{stem} unpack: {e:?}"));
            if back != ogg {
                let at = back.iter().zip(&ogg).position(|(a, b)| a != b);
                panic!(
                    "{stem}: round trip len {} vs {} at {:?}",
                    back.len(),
                    ogg.len(),
                    at
                );
            }
        }
    }
}
