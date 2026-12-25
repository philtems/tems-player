// SPDX-License-Identifier: GPL-3.0-only

//! `.blr` to Ogg Vorbis decompression (`src/vorbis/pack.c`).

use blr_core::archive::{Archive, FLAG_GAPS};
use blr_core::rc::Decoder;
use blr_core::{Error, Result};

use crate::audio::{AudioDecoder, BitBuf, ModeDecoder};
use crate::codebook::{Ctx, VB_NSLOT};
use crate::comment_codec;
use crate::config;
use crate::model::{Model, ModelCfg};
use crate::ogg::{self, OggHdr, Page};
use crate::setup::parse_ident;
use crate::setup_codec::{self, Setup};
use crate::tier::Tier;

use crate::pack::CFG0;

const MAXPAY: usize = 255 * 255;

const BACKCFG: ModelCfg = ModelCfg {
    depth: 5,
    sgn: 0,
    shist: 0,
    freeze: 2,
    bank: 1,
    order: 0,
};

fn ilog(v: u32) -> u32 {
    if v == 0 {
        0
    } else {
        32 - v.leading_zeros()
    }
}

fn pkt_samples(setup: Option<&Setup>, block0: u32, block1: u32, pkt: &[u8]) -> Option<u32> {
    if pkt.is_empty() || pkt[0] & 1 != 0 {
        return Some(0);
    }
    let setup = setup?;
    let d = ilog(setup.modes.nmode - 1);
    let mut bits = BitBuf::new(pkt.to_vec());
    bits.get(1)?;
    let md = bits.get(d)? as usize;
    if md >= setup.modes.nmode as usize {
        return None;
    }
    Some(
        if setup.modes.blockflag[md] != 0 {
            block1
        } else {
            block0
        } / 2,
    )
}

fn page_samples(
    setup: Option<&Setup>,
    block0: u32,
    block1: u32,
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
            tl = pkt_samples(setup, block0, block1, pk)?;
        } else {
            s = s.wrapping_add(pkt_samples(setup, block0, block1, pk)?);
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

fn decode_hdr<'a>(
    w: usize,
    len: usize,
    ch: u8,
    ctx: &mut Ctx,
    db: Decoder<'a>,
) -> Option<(Decoder<'a>, Vec<u8>, Option<Setup>)> {
    match w {
        0 => setup_codec::decode_ident_into(len, ctx, db).map(|(d, raw)| (d, raw, None)),
        1 => comment_codec::decode_into(len, db).map(|(d, raw)| (d, raw, None)),
        _ => setup_codec::decode_setup_into(len, u32::from(ch), ctx, db)
            .map(|(d, raw, st)| (d, raw, Some(st))),
    }
}

fn allhdr(page: &Page, body: &[u8]) -> bool {
    if page.np() == 0 || page.tail || page.kind & 1 != 0 {
        return false;
    }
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

fn replay(out: &mut Vec<u8>, bytes: &[u8], serial: u32) -> Result<()> {
    let mut at = 0usize;
    while at < bytes.len() {
        let page =
            ogg::parse(&bytes[at..]).ok_or(Error::Malformed("replayed run is not page aligned"))?;
        let mut copy = bytes[at..at + page.len].to_vec();
        copy[14..18].copy_from_slice(&serial.to_le_bytes());
        let crc = ogg::crc_page(&copy);
        copy[22..26].copy_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&copy);
        at += page.len;
    }
    Ok(())
}

struct Rec {
    off: usize,
    len: usize,
}

struct Keep {
    off: usize,
    len: usize,
    npk: usize,
    setup: Option<usize>,
}

/// Decompress one Vorbis `.blr` archive.
pub fn unpack(data: &[u8]) -> Result<Vec<u8>> {
    let a = Archive::parse(data)?;
    if a.header.is_opus() || a.header.flags & FLAG_GAPS != 0 {
        return Err(Error::Unsupported("not a plain Vorbis archive"));
    }
    let cfg = CFG0 + i32::from(a.header.cfg);
    let conf = config::find(cfg as i16).ok_or(Error::Unsupported("Vorbis configuration"))?;
    if cfg != 112 || conf.pre != 3 || conf.vidx != 3 {
        return Err(Error::Unsupported("Vorbis configuration"));
    }
    let streams: Vec<Vec<u8>> = a.streams.iter().map(|s| s.to_vec()).collect();
    if streams.len() < 4 {
        return Err(Error::Malformed("incomplete Vorbis archive"));
    }
    let olen = a.header.original_size;
    let mut tier = Tier::new(olen);
    let mut hdr = OggHdr::new();
    let mut ctx = Ctx::new();
    let mut lrep = Model::new(BACKCFG);
    let mut hrep = Model::new(BACKCFG);
    let mut setups: Vec<Setup> = Vec::new();
    let mut recs: Vec<Rec> = Vec::new();
    let mut keeps: Vec<Keep> = Vec::new();
    let mut audio: Option<AudioDecoder> = None;
    let mut pending_clear = [false; VB_NSLOT];
    let mut cp = [0x8000u16; 32];
    let mut d0 = Decoder::new(&streams[0]);
    let mut prev = 0usize;
    let mut si = 1usize;
    let mut out: Vec<u8> = Vec::with_capacity(olen as usize);

    loop {
        if d0.spent() {
            return Err(Error::Malformed("the control stream ran out"));
        }
        if !d0.decode_bit(&mut cp[prev]) {
            break;
        }
        prev = 1;
        if d0.decode_bit(&mut cp[2]) {
            let back = lrep.decode(&mut d0) as usize;
            let serial = hdr.decode_serial(&mut d0);
            if back >= recs.len() {
                return Err(Error::Malformed("run reference out of range"));
            }
            let r = &recs[recs.len() - 1 - back];
            let bytes = out[r.off..r.off + r.len].to_vec();
            replay(&mut out, &bytes, serial)?;
            continue;
        }
        let rec = d0.decode_bit(&mut cp[6]);
        let dup = d0.decode_bit(&mut cp[10]);
        let mut cur_setup: Option<usize> = None;
        let mut hoff = 0usize;
        let mut hlen = 0usize;
        let mut hpk = 0usize;
        let keep;
        if dup {
            let back = hrep.decode(&mut d0) as usize;
            if back >= keeps.len() {
                return Err(Error::Malformed("header reference out of range"));
            }
            let k = &keeps[keeps.len() - 1 - back];
            hoff = k.off;
            hlen = k.len;
            hpk = k.npk;
            cur_setup = k.setup;
            keep = false;
        } else {
            keep = d0.decode_bit(&mut cp[14]);
        }
        let mut pages = d0.decode_bits(32) as u32;
        if pages == 0 {
            return Err(Error::Malformed("a Vorbis link has no coded pages"));
        }
        if si + 3 > streams.len() {
            return Err(Error::Malformed("incomplete stream chain"));
        }
        let ty_stream = streams[si].as_slice();
        let mut link_dm: Option<Decoder> = Some(Decoder::new(&streams[si + 1]));
        let mut link_db: Option<Decoder> = Some(Decoder::new(&streams[si + 2]));
        si += 3;

        let mark = out.len();
        let had_setups = setups.len();
        let mut setup: Option<Setup> = cur_setup.map(|s| setups[s].clone());
        let mut info = None;
        let mut w = 0usize;
        let mut spill = 0usize;
        let mut cont = false;
        let mut carry = 0u32;
        let mut jb: Vec<u8> = Vec::new();
        let mut first = true;
        let mut audio_ready = false;
        let mut body = vec![0u8; MAXPAY];
        hdr.reset();
        let mut page = Page::default();

        macro_rules! ensure_audio {
            () => {{
                if !audio_ready {
                    let d = link_db
                        .take()
                        .ok_or(Error::Malformed("missing bulk stream"))?;
                    let m = link_dm
                        .take()
                        .ok_or(Error::Malformed("missing mode stream"))?;
                    if let Some(a) = audio.as_mut() {
                        a.reset_link(d, m, Decoder::new(ty_stream));
                    } else {
                        audio = Some(AudioDecoder::new_level_streams_tuned_with(
                            tier.tune(),
                            d,
                            ModeDecoder::new_with(m),
                            ty_stream,
                        ));
                    }
                    if let Some(a) = audio.as_mut() {
                        a.set_shifts(tier.ish, tier.csh, tier.zsh);
                        if pending_clear.iter().any(|&c| c) {
                            a.clear_slots(&pending_clear);
                            pending_clear = [false; VB_NSLOT];
                        }
                    }
                    audio_ready = true;
                }
            }};
        }

        while pages > 0 {
            pages -= 1;
            let mut df = vec![false; 255];
            let nopen = {
                let dm_ref = if audio_ready {
                    audio.as_mut().unwrap().mode.stream()
                } else {
                    link_dm.as_mut().unwrap()
                };
                hdr.decode_page(dm_ref, &mut page, first, &mut df)
            };
            if nopen == 0 && page.np() > 0 && page.plen(page.np() - 1) > MAXPAY * 255 {
                return Err(Error::Malformed("a page claims too many bytes"));
            }
            body.fill(0);
            let np = page.np();
            let mut at = 0usize;
            for (j, &is_open) in df.iter().enumerate().take(np) {
                let pl = page.plen(j);
                if j == 0 && page.kind & 1 != 0 && cont {
                    if pl > spill {
                        return Err(Error::Malformed("page takes too many bytes"));
                    }
                    let from = jb.len() - spill;
                    if pl > 0 {
                        body[at..at + pl].copy_from_slice(&jb[from..from + pl]);
                    }
                    spill -= pl;
                    if !(np == 1 && page.tail) {
                        if spill != 0 {
                            return Err(Error::Malformed("page closes a packet early"));
                        }
                        cont = false;
                    }
                    at += pl;
                    continue;
                }
                if is_open {
                    if w < 3 {
                        return Err(Error::Malformed("a header packet claims a length"));
                    }
                    ensure_audio!();
                    let a = audio.as_mut().unwrap();
                    let st = setup.as_ref().ok_or(Error::Malformed("missing setup"))?;
                    let inf = info.as_ref().ok_or(Error::Malformed("missing ident"))?;
                    let pkt = a
                        .decode_packet_open(st, inf, MAXPAY - at, page.kind & 1 != 0, true)
                        .ok_or(Error::Malformed("invalid Vorbis audio packet"))?;
                    let n = pkt.len();
                    if n > MAXPAY - at {
                        return Err(Error::Malformed("audio packet exceeds page"));
                    }
                    body[at..at + n].copy_from_slice(&pkt);
                    page.set_plen(j, n);
                    at += n;
                    continue;
                }
                if pl == 0 {
                    continue;
                }
                if j + 1 == np && page.tail {
                    let ex = {
                        let dm_ref = if audio_ready {
                            audio.as_mut().unwrap().mode.stream()
                        } else {
                            link_dm.as_mut().unwrap()
                        };
                        hdr.decode_cont(dm_ref)
                    } as usize;
                    if ex > MAXPAY * 255 {
                        return Err(Error::Malformed("packet spills too far"));
                    }
                    let tot = pl + ex;
                    jb = vec![0u8; tot];
                    if w < 3 {
                        let d = link_db
                            .take()
                            .ok_or(Error::Malformed("missing bulk stream"))?;
                        let ch = info.map(|i| i.channels).unwrap_or(1);
                        let (d2, raw, parsed) = decode_hdr(w, tot, ch, &mut ctx, d)
                            .ok_or(Error::Malformed("invalid Vorbis header"))?;
                        link_db = Some(d2);
                        if w == 0 {
                            info = parse_ident(&raw);
                            if let Some(i) = info {
                                tier.header(olen, i.rate, i.bitrate_nominal as i32, i.block1);
                            }
                        } else if w == 2 {
                            pending_clear = ctx.clear;
                            ctx.clear = [false; VB_NSLOT];
                            if let Some(st) = parsed {
                                setup = Some(st.clone());
                                setups.push(st);
                            }
                        }
                        w += 1;
                        let n = raw.len().min(tot);
                        jb[..n].copy_from_slice(&raw[..n]);
                    } else {
                        ensure_audio!();
                        let a = audio.as_mut().unwrap();
                        let st = setup.as_ref().ok_or(Error::Malformed("missing setup"))?;
                        let inf = info.as_ref().ok_or(Error::Malformed("missing ident"))?;
                        jb = a
                            .decode_packet_open(st, inf, tot, page.kind & 1 != 0, false)
                            .ok_or(Error::Malformed("invalid Vorbis audio packet"))?;
                    }
                    let n = pl.min(jb.len());
                    body[at..at + n].copy_from_slice(&jb[..n]);
                    spill = ex;
                    cont = true;
                    at += pl;
                    continue;
                }
                if w < 3 {
                    let ch = info.map(|i| i.channels).unwrap_or(1);
                    let d = link_db
                        .take()
                        .ok_or(Error::Malformed("missing bulk stream"))?;
                    let (d2, raw, parsed) = decode_hdr(w, pl, ch, &mut ctx, d)
                        .ok_or(Error::Malformed("invalid Vorbis header"))?;
                    link_db = Some(d2);
                    if w == 0 {
                        info = parse_ident(&raw);
                        if let Some(i) = info {
                            tier.header(olen, i.rate, i.bitrate_nominal as i32, i.block1);
                        }
                    } else if w == 2 {
                        pending_clear = ctx.clear;
                        ctx.clear = [false; VB_NSLOT];
                        if let Some(st) = parsed {
                            setup = Some(st.clone());
                            setups.push(st);
                        }
                    }
                    let n = pl.min(raw.len());
                    body[at..at + n].copy_from_slice(&raw[..n]);
                    w += 1;
                    at += pl;
                    continue;
                }
                ensure_audio!();
                let a = audio.as_mut().unwrap();
                let st = setup.as_ref().ok_or(Error::Malformed("missing setup"))?;
                let inf = info.as_ref().ok_or(Error::Malformed("missing ident"))?;
                let pkt = a
                    .decode_packet_open(st, inf, pl, page.kind & 1 != 0, false)
                    .ok_or(Error::Malformed("invalid Vorbis audio packet"))?;
                let n = pl.min(pkt.len());
                body[at..at + n].copy_from_slice(&pkt[..n]);
                at += pl;
            }
            if nopen > 0 {
                page.pack_lacing()
                    .ok_or(Error::Malformed("invalid page lacing"))?;
            }
            let raw = ogg::write_page(&page, &body[..at])
                .ok_or(Error::Malformed("cannot rebuild Ogg page"))?;
            out.extend_from_slice(&raw);
            if first && dup {
                let bytes = out[hoff..hoff + hlen].to_vec();
                let serial = page.serial;
                replay(&mut out, &bytes, serial)?;
                w += hpk;
            }
            let (b0, b1) = info
                .as_ref()
                .map(|i| (i.block0, i.block1))
                .unwrap_or((0, 0));
            let s = page_samples(setup.as_ref(), b0, b1, &page, &body[..at], &mut carry)
                .ok_or(Error::Malformed("invalid Vorbis page"))?;
            hdr.step(s);
            first = false;
            if page.kind & 4 != 0 && pages != 0 {
                return Err(Error::Malformed("page count extends past the stream"));
            }
        }
        if cont {
            return Err(Error::Malformed("link ends in a continued packet"));
        }
        if setups.len() > had_setups {
            cur_setup = Some(setups.len() - 1);
        }
        ctx.endlink();
        if rec {
            recs.push(Rec {
                off: mark,
                len: out.len() - mark,
            });
        }
        if keep {
            let got = ogg::parse(&out[mark..])
                .ok_or(Error::Malformed("cannot reparse first link page"))?;
            let o2 = mark + got.len;
            let mut e2 = o2;
            let mut npk = 0usize;
            while e2 < out.len() {
                let p = match ogg::parse(&out[e2..]) {
                    Some(p) => p,
                    None => break,
                };
                let body = &out[e2 + p.body_at..e2 + p.len];
                if !allhdr(&p, body) {
                    break;
                }
                npk += p.np();
                e2 += p.len;
            }
            keeps.push(Keep {
                off: o2,
                len: e2 - o2,
                npk,
                setup: cur_setup,
            });
        }
    }
    if si != streams.len() {
        return Err(Error::Malformed("unused archive streams"));
    }
    if out.len() as u64 != olen {
        return Err(Error::Malformed("decoded Vorbis size mismatch"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn round_trips_c_archives() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = manifest.join("tests/fixtures/archives");
        let data = manifest.join("../../tests/data");
        for ent in std::fs::read_dir(&dir).expect("fixture directory") {
            let ent = ent.expect("fixture entry");
            let file = ent.file_name().into_string().expect("fixture name");
            let stem = file.trim_end_matches(".bin");
            let ogg = std::fs::read(data.join(format!("{stem}.ogg"))).expect("ogg");
            let coded = std::fs::read(ent.path()).expect("archive");
            let out = unpack(&coded).unwrap_or_else(|e| panic!("{stem}: {e:?}"));
            if out != ogg {
                let at = out.iter().zip(&ogg).position(|(a, b)| a != b);
                panic!(
                    "{stem}: round trip len {} vs {} at {:?}",
                    out.len(),
                    ogg.len(),
                    at
                );
            }
        }
    }
}
