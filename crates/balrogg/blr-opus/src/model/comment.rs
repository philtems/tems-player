#![allow(
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::manual_range_contains,
    clippy::if_same_then_else,
    clippy::identity_op,
    clippy::needless_late_init,
    clippy::unnecessary_cast,
    clippy::collapsible_if,
    clippy::type_complexity,
    clippy::manual_memcpy
)]
#![allow(missing_docs)]
// SPDX-License-Identifier: GPL-3.0-only

//! Comment packet model from `src/fmt/cmt.c`.
//!
//! The OpusTags/Vorbis-comment packet is compressed with a separate binary
//! model on the same range coder as the rest of the archive.

use super::core::Core;

const C_BLOCK: usize = 16384;
const C_WINDOW: usize = 65536;
const C_HASH: usize = 65536;
const C_MATCH: usize = 259;
const C_ROLES: usize = 6;
const C_FLAG: usize = C_ROLES * 16;
const C_MLEN: usize = C_FLAG + C_ROLES;
const C_DIST: usize = C_MLEN + C_ROLES;
const C_SIZE: usize = C_DIST + 2;
const C_COUNT: usize = C_SIZE + 4;
const C_SPLIT: usize = C_COUNT + 4;
const C_FORM: usize = C_SPLIT + 1;
const C_PAD: usize = C_FORM + 1;
const C_IDX: usize = C_PAD + 1;
const C_CONTEXTS: usize = C_IDX + 4;
const SD_BITS: usize = 7;

const C_VENDOR: usize = 0;
const C_KEY: usize = 1;
const C_VALUE: usize = 2;
const C_TAIL: usize = 3;
const C_OPAQUE: usize = 4;
const C_PICTURE: usize = 5;

const DICT: &[u8] =
    b"TITLE=\x00ARTIST=\x00ALBUM=\x00ALBUMARTIST=\x00DATE=\x00GENRE=\x00TRACKNUMBER=\x00\
TRACKTOTAL=\x00DISCNUMBER=\x00DISCTOTAL=\x00COMMENT=\x00DESCRIPTION=\x00\
COMPOSER=\x00PERFORMER=\x00COPYRIGHT=\x00LICENSE=\x00ENCODER=\x00\
METADATA_BLOCK_PICTURE=\x00REPLAYGAIN_TRACK_GAIN=\x00REPLAYGAIN_TRACK_PEAK=\x00\
REPLAYGAIN_ALBUM_GAIN=\x00REPLAYGAIN_ALBUM_PEAK=\x00R128_TRACK_GAIN=\x00\
R128_ALBUM_GAIN=\x00MUSICBRAINZ_TRACKID=\x00MUSICBRAINZ_ALBUMID=\x00\
MUSICBRAINZ_ARTISTID=\x00MUSICBRAINZ_ALBUMARTISTID=\x00\
Xiph.Org libVorbis I \x00libopus\x00Lavf\x00Lavc\x00https://\x00http://\x00\
image/jpeg\x00image/png\x00Front cover\x00";

const DICT_OPUS: &[u8] =
    b"encoder=Lavc6\x00encoder=Lavf6\x00 libopus\x00language=\x00DURATION=00:0\x00\
ENCODER=opusenc from opus-tools 0.2\x00ENCODER_OPTIONS=--bitrate \x00\
handler_name=SoundHandler\x00major_brand=\x00vendor_id=[0][0][0][0]\x00\
comment=\x00title=\x00artist=\x00album=\x00date=\x00genre=\x00track=\x00";

const SD_VORBIS: &[u8] =
    b"Xiphophorus libVorbis I 20000508\x00Xiphophorus libVorbis I 20001031\x00\
Xiphophorus libVorbis I 20010225\x00Xiphophorus libVorbis I 20010615\x00\
Xiphophorus libVorbis I 20010813\x00Xiphophorus libVorbis I 20011231\x00\
Xiph.Org libVorbis I 20020717\x00Xiph.Org libVorbis I 20030909\x00\
Xiph.Org libVorbis I 20040629\x00Xiph.Org libVorbis I 20050304\x00\
Xiph.Org libVorbis I 20070622\x00Xiph.Org libVorbis I 20080501\x00\
Xiph.Org libVorbis I 20090624\x00Xiph.Org libVorbis I 20090709\x00\
Xiph.Org libVorbis I 20100325 (Everywhere)\x00\
Xiph.Org libVorbis I 20101101 (Schaufenugget)\x00\
Xiph.Org libVorbis I 20120203 (Omnipresent)\x00\
Xiph.Org libVorbis I 20140122 (Turpak\xC3\xA4r\xC3\xA4jiin)\x00\
Xiph.Org libVorbis I 20150105 (\xE2\x9B\x84\xE2\x9B\x84\xE2\x9B\x84\xE2\x9B\x84)\x00\
Xiph.Org libVorbis I 20180316 (Now 100% fewer shells)\x00\
Xiph.Org libVorbis I 20200704 (Reducing Environment)\x00";

const SD_LIBOPUS: &[u8] = b"1.0.1\x001.0.2\x001.0.3\x001.1\x001.1.1\x001.1.2\x001.1.3\x001.1.4\x00\
1.1.5\x001.2\x001.2.1\x001.3\x001.3.1\x001.4\x001.5\x001.5.1\x001.5.2\x00";

const SD_OPUSENC: &[u8] = b"0.1\x000.1.1\x000.2\x000.2.1\x00";

const SD_TOOLS: &[u8] = b"0.1.2\x000.1.3\x000.1.4\x000.1.5\x000.1.6\x000.1.7\x000.1.8\x00\
0.1.9\x000.1.10\x000.2\x00";

const SD_FFMPEG: &[u8] = b"57.83.100\x0057.107.100\x0058.12.100\x0058.18.100\x0058.20.100\x00\
58.35.100\x0058.29.100\x0058.54.100\x0058.45.100\x0058.91.100\x00\
58.76.100\x0058.134.100\x0059.16.100\x0059.18.100\x0059.27.100\x00\
59.37.100\x0060.3.100\x0060.3.100\x0060.16.100\x0060.31.102\x00\
61.1.100\x0061.3.100\x0061.7.100\x0061.19.100\x0062.3.100\x0062.11.100\x00";

const SD_KEYS: &[u8] =
    b"TITLE=\x00ARTIST=\x00ALBUM=\x00ALBUMARTIST=\x00DATE=\x00GENRE=\x00TRACKNUMBER=\x00\
TRACKTOTAL=\x00DISCNUMBER=\x00DISCTOTAL=\x00COMMENT=\x00DESCRIPTION=\x00COMPOSER=\x00\
PERFORMER=\x00COPYRIGHT=\x00LICENSE=\x00ORGANIZATION=\x00LOCATION=\x00CONTACT=\x00\
ISRC=\x00VERSION=\x00LYRICS=\x00ENCODER=\x00ENCODED_BY=\x00ENCODER_OPTIONS=\x00\
LANGUAGE=\x00REPLAYGAIN_TRACK_GAIN=\x00REPLAYGAIN_TRACK_PEAK=\x00\
REPLAYGAIN_ALBUM_GAIN=\x00REPLAYGAIN_ALBUM_PEAK=\x00R128_TRACK_GAIN=\x00\
R128_ALBUM_GAIN=\x00MUSICBRAINZ_TRACKID=\x00MUSICBRAINZ_ALBUMID=\x00\
MUSICBRAINZ_ARTISTID=\x00MUSICBRAINZ_ALBUMARTISTID=\x00METADATA_BLOCK_PICTURE=\x00\
title=\x00artist=\x00album=\x00album_artist=\x00date=\x00genre=\x00track=\x00disc=\x00\
comment=\x00description=\x00composer=\x00performer=\x00copyright=\x00encoder=\x00\
encoded_by=\x00language=\x00DURATION=\x00handler_name=\x00major_brand=\x00\
minor_version=\x00compatible_brands=\x00creation_time=\x00vendor_id=\x00";

const SD_OPTIONS: &[u8] = b"--quiet --ignorelength --raw --padding --discard-comments \
--discard-pictures --comp --expect-loss --max-delay --save-range \
--set-ctl-int --no-phase-inv --framesize --downmix-stereo --downmix-mono \
--cvbr --vbr --hard-cbr --speech --music --bitrate --serial ";

fn split0(s: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..s.len() {
        if s[i] == 0 {
            out.push(s[start..i].to_vec());
            start = i + 1;
        }
    }
    if start < s.len() {
        out.push(s[start..].to_vec());
    }
    out
}

struct SDict {
    v: Vec<Vec<u8>>,
    f: Vec<Vec<u8>>,
    nkey: usize,
}

fn sd_build() -> SDict {
    let mut v = Vec::new();
    let mut f = Vec::new();
    for p in split0(SD_VORBIS) {
        v.push(p);
    }
    let ff = split0(SD_FFMPEG);
    for (k, p) in ff.iter().enumerate() {
        if k & 1 == 0 {
            let mut x = b"Lavf".to_vec();
            x.extend_from_slice(p);
            v.push(x);
        }
    }
    let lo = split0(SD_LIBOPUS);
    for p in &lo {
        let mut x = b"libopus ".to_vec();
        x.extend_from_slice(p);
        v.push(x);
    }
    for p in &lo {
        for q in split0(SD_OPUSENC) {
            let mut x = b"libopus ".to_vec();
            x.extend_from_slice(p);
            x.extend_from_slice(b", libopusenc ");
            x.extend_from_slice(&q);
            v.push(x);
        }
    }
    for p in split0(SD_TOOLS) {
        let mut x = b"ENCODER=opusenc from opus-tools ".to_vec();
        x.extend_from_slice(&p);
        f.push(x);
    }
    for (k, p) in ff.iter().enumerate() {
        if k & 1 != 0 {
            let mut x = b"encoder=Lavc".to_vec();
            x.extend_from_slice(p);
            x.extend_from_slice(b" libopus");
            f.push(x);
            let mut x = b"encoder=Lavc".to_vec();
            x.extend_from_slice(p);
            x.extend_from_slice(b" libvorbis");
            f.push(x);
        } else {
            let mut x = b"encoder=Lavf".to_vec();
            x.extend_from_slice(p);
            f.push(x);
        }
    }
    let nkey = f.len();
    for p in split0(SD_KEYS) {
        f.push(p);
    }
    SDict { v, f, nkey }
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn hash4(b: &[u8]) -> usize {
    let h = (b[0] as u32).wrapping_mul(0x1E35_A7BD) ^ (b[1] as u32).wrapping_mul(0x9E37_79B1);
    let h = h ^ (((b[2] as u32) << 8) | b[3] as u32);
    ((h ^ (h >> 16)) & (C_HASH as u32 - 1)) as usize
}

fn rc_adapt(v: u16, count: &mut u8, lim: i32, bit: bool) -> u16 {
    let c = *count as u32;
    let rate = 65535 / (c + 3);
    if (c as i32) < lim {
        *count = (c + 1) as u8;
    }
    if bit {
        v - (((v as u32 * rate) >> 16) as u16)
    } else {
        v + ((((0xFFFF - v as u32) * rate) >> 16) as u16)
    }
}

struct Comment<'a> {
    core: &'a mut Core,
    enc: bool,
    p: [[u16; 256]; C_CONTEXTS],
    count: [[u8; 256]; C_CONTEXTS],
    win: [u8; C_WINDOW],
    pos: u32,
    out: Vec<u8>,
    t: SDict,
    hash: Vec<u32>,
    dict: Vec<u32>,
    ndict: usize,
}

impl<'a> Comment<'a> {
    fn new(core: &'a mut Core, flags: i32) -> Self {
        let enc = !core.decode;
        let mut c = Self {
            core,
            enc,
            p: [[0; 256]; C_CONTEXTS],
            count: [[0; 256]; C_CONTEXTS],
            win: [0; C_WINDOW],
            pos: 0,
            out: Vec::new(),
            t: sd_build(),
            hash: Vec::new(),
            dict: Vec::new(),
            ndict: 0,
        };
        let mut hh = 1469598103934665603u64;
        for &b in DICT {
            hh = (hh ^ b as u64).wrapping_mul(1099511628211);
        }
        c.win[..DICT.len()].copy_from_slice(DICT);
        c.pos = DICT.len() as u32;
        if flags & 2 != 0 {
            let n = DICT_OPUS.len();
            c.win[c.pos as usize..c.pos as usize + n].copy_from_slice(DICT_OPUS);
            c.pos += n as u32;
        }
        if flags & 1 != 0 {
            let n = SD_OPTIONS.len();
            c.win[c.pos as usize..c.pos as usize + n].copy_from_slice(SD_OPTIONS);
            c.pos += n as u32;
        }
        if c.enc {
            let nd = c.pos as usize - 3;
            let mut dict = Vec::with_capacity(nd);
            for j in 0..nd {
                let h = hash4(&c.win[j..j + 4]) as u32;
                dict.push(h << 16 | (j as u32 + 1));
            }
            dict.sort();
            let mut uniq = Vec::with_capacity(dict.len());
            for j in 0..dict.len() {
                if j + 1 == dict.len() || (dict[j + 1] >> 16) != (dict[j] >> 16) {
                    uniq.push(dict[j]);
                }
            }
            let dict = uniq;
            c.ndict = dict.len();
            c.dict = dict;
            c.hash = vec![0; C_HASH];
        }
        c
    }

    fn symbol(&mut self, ctx: usize, bits: usize, v: u32) -> u32 {
        let mut idx = 1usize;
        for k in (0..bits).rev() {
            let pr = self.p[ctx][idx] ^ 0x8000;
            let bit = self.core.bit_raw(pr as u32, (v >> k) & 1 != 0);
            self.p[ctx][idx] = rc_adapt(pr, &mut self.count[ctx][idx], 120, bit) ^ 0x8000;
            idx = idx * 2 + u32::from(bit) as usize;
        }
        (idx - (1usize << bits)) as u32
    }

    fn emit(&mut self, b: &[u8]) {
        if !self.enc {
            self.out.extend_from_slice(b);
        }
    }

    fn emit32(&mut self, v: u32) {
        self.emit(&v.to_le_bytes());
    }

    fn feed(&mut self, b: &[u8]) {
        for (j, &x) in b.iter().enumerate() {
            if self.enc && j + 4 <= b.len() {
                let h = hash4(&b[j..j + 4]);
                self.hash[h] = self.pos + 1;
            }
            self.win[self.pos as usize & (C_WINDOW - 1)] = x;
            self.pos += 1;
        }
    }

    fn hlook(&self, h: usize) -> u32 {
        if self.hash[h] != 0 {
            return self.hash[h];
        }
        let mut lo = 0usize;
        let mut hi = self.ndict;
        while lo < hi {
            let m = lo + (hi - lo) / 2;
            if self.dict[m] >> 16 < h as u32 {
                lo = m + 1;
            } else {
                hi = m;
            }
        }
        if lo < self.ndict && self.dict[lo] >> 16 == h as u32 {
            self.dict[lo] & 0xFFFF
        } else {
            0
        }
    }

    fn number(&mut self, ctx: usize, v: u32) -> u32 {
        let x = self.symbol(C_IDX + 2 + usize::from(ctx == C_COUNT), 8, v.min(255));
        if x < 255 {
            return x;
        }
        let v = v - 255;
        let mut x = 0u32;
        for i in 0..4 {
            x |= self.symbol(ctx + i, 8, (v >> (8 * i)) & 255) << (8 * i);
        }
        x + 255
    }

    fn field(&mut self, data: &[u8], at: &mut usize, ctx: usize) -> u32 {
        let v = self.number(ctx, if self.enc { le32(data, *at) } else { 0 });
        self.emit32(v);
        *at += 4;
        v
    }

    fn put_str(&mut self, s: &[u8]) {
        self.emit32(s.len() as u32);
        self.emit(s);
        self.feed(s);
    }

    fn text(&mut self, data: &[u8], mut at: usize, mut n: usize, role: usize) {
        let mut prev = 0usize;
        while n > 0 {
            let take = n.min(C_BLOCK);
            let mut buf = [0u8; C_BLOCK];
            if self.enc {
                buf[..take].copy_from_slice(&data[at..at + take]);
            }
            let mut i = 0usize;
            while i < take {
                let mut dist = 0u32;
                let mut len = 0usize;
                if self.enc && take - i >= 4 {
                    let p = self.hlook(hash4(&buf[i..i + 4]));
                    if p != 0 && self.pos.wrapping_sub(p - 1) <= C_WINDOW as u32 {
                        dist = self.pos - (p - 1);
                        while len < C_MATCH && len < take - i {
                            let b = if (len as u32) < dist {
                                self.win[(p as usize - 1 + len) & (C_WINDOW - 1)]
                            } else {
                                buf[i + len - dist as usize]
                            };
                            if b != buf[i + len] {
                                break;
                            }
                            len += 1;
                        }
                    }
                }
                let match_ = self.symbol(C_FLAG + role, 1, u32::from(len >= 4)) != 0;
                if match_ {
                    len = 4 + self.symbol(
                        C_MLEN + role,
                        8,
                        if self.enc { (len - 4) as u32 } else { 0 },
                    ) as usize;
                    let d = if dist != 0 { dist - 1 } else { 0 };
                    let lo = self.symbol(C_DIST, 8, d & 255);
                    let hi = self.symbol(C_DIST + 1, 8, d >> 8);
                    dist = 1 + (lo | hi << 8);
                    assert!(dist != 0 && dist <= self.pos.min(C_WINDOW as u32));
                    assert!(len <= take - i);
                } else {
                    let v = self.symbol(
                        role * 16 + (prev >> 4),
                        8,
                        if self.enc { buf[i] as u32 } else { 0 },
                    );
                    buf[i] = v as u8;
                    len = 1;
                }
                for j in 0..len {
                    if self.enc {
                        if i + j + 4 <= take {
                            let h = hash4(&buf[i + j..i + j + 4]);
                            self.hash[h] = self.pos + 1;
                        }
                    } else if match_ {
                        buf[i + j] =
                            self.win[(self.pos.wrapping_sub(dist) as usize) & (C_WINDOW - 1)];
                    }
                    self.win[self.pos as usize & (C_WINDOW - 1)] = buf[i + j];
                    self.pos += 1;
                }
                prev = buf[i + len - 1] as usize;
                i += len;
            }
            self.emit(&buf[..take]);
            at += take;
            n -= take;
        }
    }

    fn structured(data: &[u8], n: usize, opus: bool) -> bool {
        let at0 = if opus { 8 } else { 7 };
        if n < at0 + 8 {
            return false;
        }
        if opus {
            if &data[..8] != b"OpusTags" {
                return false;
            }
        } else if &data[..7] != b"\x03vorbis" {
            return false;
        }
        let mut at = at0;
        let mut len = le32(data, at) as usize;
        at += 4;
        if len > n - at - 4 {
            return false;
        }
        at += len;
        let mut count = le32(data, at) as usize;
        at += 4;
        if count > (n - at) / 4 {
            return false;
        }
        while count > 0 {
            if n - at < 4 {
                return false;
            }
            len = le32(data, at) as usize;
            at += 4;
            if len > n - at {
                return false;
            }
            at += len;
            count -= 1;
        }
        true
    }

    fn sd_find(
        &self,
        tab: &[Vec<u8>],
        lo: usize,
        hi: usize,
        data: &[u8],
        at: usize,
        n: usize,
        whole: bool,
    ) -> u32 {
        let m = n.min(128);
        let mut best = 0usize;
        let mut r = 0u32;
        for k in lo..hi {
            let l = tab[k].len();
            if if whole {
                l == n && l <= m
            } else {
                l <= m && l > best
            } {
                if data[at..at + l] == tab[k][..] {
                    r = k as u32 + 1;
                    best = l;
                    if whole {
                        break;
                    }
                }
            }
        }
        r
    }

    fn code(&mut self, data: &[u8], n: usize, flags: i32) -> Vec<u8> {
        let opus = flags & 1 != 0;
        let mut at = if opus { 8 } else { 7 };
        let mut form = i32::from(self.enc && Self::structured(data, n, opus));
        form = self.symbol(C_FORM, 1, form as u32) as i32;
        if form == 0 {
            self.text(data, 0, n, C_OPAQUE);
            return std::mem::take(&mut self.out);
        }
        if opus {
            self.emit(b"OpusTags");
        } else {
            self.emit(b"\x03vorbis");
        }
        let mut x = 0u32;
        if self.enc {
            x = self.sd_find(
                &self.t.v,
                0,
                self.t.v.len(),
                data,
                at + 4,
                le32(data, at) as usize,
                true,
            );
        }
        x = self.symbol(C_IDX, SD_BITS, x);
        if x != 0 {
            let s = self.t.v[x as usize - 1].clone();
            self.put_str(&s);
            at += 4 + s.len();
        } else {
            let len = self.field(data, &mut at, C_SIZE) as usize;
            self.text(data, at, len, C_VENDOR);
            at += len;
        }
        let count = self.field(data, &mut at, C_COUNT);
        for _ in 0..count {
            let mut split = 0usize;
            let mut bytes = 0u32;
            let mut head = 0u32;
            let mut pic = 0u32;
            x = 0;
            if self.enc {
                let len = le32(data, at) as usize;
                x = self.sd_find(&self.t.f, 0, self.t.nkey, data, at + 4, len, true);
                if x == 0 {
                    x = self.sd_find(
                        &self.t.f,
                        self.t.nkey,
                        self.t.f.len(),
                        data,
                        at + 4,
                        len,
                        false,
                    );
                }
            }
            x = self.symbol(C_IDX + 1, SD_BITS, x);
            if x != 0 && (x as usize) <= self.t.nkey {
                let s = self.t.f[x as usize - 1].clone();
                self.put_str(&s);
                at += 4 + s.len();
                continue;
            }
            let len;
            if x != 0 {
                let s = self.t.f[x as usize - 1].clone();
                split = s.len();
                let extra = if self.enc {
                    le32(data, at) as usize - split
                } else {
                    0
                };
                len = split + self.number(C_SIZE, extra as u32) as usize;
                self.emit32(len as u32);
                at += 4;
                self.emit(&s);
                self.feed(&s);
                if self.enc && picture_key(&s) {
                    let (b, h) = picture(data, at + split, len - split);
                    bytes = b;
                    head = h;
                    pic = u32::from(bytes != 0 || head != 0);
                }
            } else {
                let l = self.field(data, &mut at, C_SIZE) as usize;
                len = l;
                if self.enc {
                    let take = l.min(255);
                    let key = &data[at..at + take];
                    for (j, &b) in key.iter().enumerate() {
                        if b == b'=' {
                            split = j + 1;
                            break;
                        }
                    }
                    if picture_key(&data[at..at + split]) {
                        let (b, h) = picture(data, at + split, l - split);
                        bytes = b;
                        head = h;
                        pic = u32::from(bytes != 0 || head != 0);
                    }
                }
                split = self.symbol(C_SPLIT, 8, split as u32) as usize;
                self.text(data, at, split, C_KEY);
            }
            pic = self.symbol(C_FORM, 1, pic);
            if pic != 0 {
                self.image(data, at + split, len - split, bytes, head);
            } else {
                self.text(data, at + split, len - split, C_VALUE);
            }
            at += len;
        }
        self.text(data, at, n - at, C_TAIL);
        std::mem::take(&mut self.out)
    }

    fn image(&mut self, data: &[u8], at: usize, n: usize, mut bytes: u32, mut head: u32) {
        let mut pad = if self.enc {
            (n / 4 * 3) as u32 - bytes
        } else {
            0
        };
        pad = self.symbol(C_PAD, 2, pad);
        assert!(n != 0 && n % 4 == 0 && pad <= 2);
        bytes = (n / 4 * 3) as u32 - pad;
        head = self.number(C_SIZE, head);
        assert!(head >= 32 && head <= bytes);
        let mut i = 0u32;
        let mut prev = 0u32;
        while i < bytes {
            let take = 3.min(bytes - i);
            let mut raw = [0u8; 3];
            if self.enc {
                let off = (i as usize) / 3 * 4;
                let mut b = [0u8; 4];
                b.copy_from_slice(&data[at + off..at + off + 4]);
                raw = unquad(&b);
            }
            for j in 0..take as usize {
                if (i + j as u32) < head {
                    raw[j] =
                        self.symbol(C_PICTURE * 16 + (prev >> 4) as usize, 8, raw[j] as u32) as u8;
                } else {
                    let mut v = 0u32;
                    for k in (0..8).rev() {
                        v = v * 2 + u32::from(self.core.bit_raw(0x8000, raw[j] >> k & 1 != 0));
                    }
                    raw[j] = v as u8;
                }
                prev = raw[j] as u32;
            }
            let mut b = [0u8; 4];
            b[0] = B64[(raw[0] >> 2) as usize];
            b[1] = B64[((raw[0] & 3) << 4 | raw[1] >> 4) as usize];
            b[2] = if take > 1 {
                B64[((raw[1] & 15) << 2 | raw[2] >> 6) as usize]
            } else {
                b'='
            };
            b[3] = if take > 2 {
                B64[(raw[2] & 63) as usize]
            } else {
                b'='
            };
            self.emit(&b);
            i += 3;
        }
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn un64(b: u8) -> i32 {
    match b {
        b'A'..=b'Z' => (b - b'A') as i32,
        b'a'..=b'z' => (b - b'a' + 26) as i32,
        b'0'..=b'9' => (b - b'0' + 52) as i32,
        b'+' => 62,
        b'/' => 63,
        _ => -1,
    }
}

fn unquad(b: &[u8; 4]) -> [u8; 3] {
    let a = un64(b[0]);
    let v = un64(b[1]);
    let d = un64(b[2]);
    let e = un64(b[3]);
    [
        (a << 2 | v >> 4) as u8,
        (v << 4 | if d < 0 { 0 } else { d >> 2 }) as u8,
        ((if d < 0 { 0 } else { d << 6 }) | if e < 0 { 0 } else { e }) as u8,
    ]
}

fn pic32(data: &[u8], at: usize) -> u32 {
    let mut raw = [0u8; 6];
    let b: [u8; 8] = data[at..at + 8].try_into().unwrap();
    raw[..3].copy_from_slice(&unquad(&b[..4].try_into().unwrap()));
    raw[3..].copy_from_slice(&unquad(&b[4..].try_into().unwrap()));
    u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
}

fn picture_key(b: &[u8]) -> bool {
    const KEY: &[u8] = b"METADATA_BLOCK_PICTURE=";
    if b.len() != KEY.len() {
        return false;
    }
    b.iter().zip(KEY).all(|(&a, &k)| {
        let v = if a.is_ascii_lowercase() { a - 32 } else { a };
        v == k
    })
}

fn picture(data: &[u8], at: usize, n: usize) -> (u32, u32) {
    if n == 0 || n % 4 != 0 || n < 44 {
        return (0, 0);
    }
    // Decode enough of the base64 picture to validate its header.
    let bytes = (n / 4 * 3) as u32;
    let mut v = pic32(data, at + (4 / 3) * 4);
    if v > bytes - 32 {
        return (0, 0);
    }
    let p = 8 + v;
    v = pic32(data, at + (p / 3 * 4) as usize);
    if v > bytes - p - 24 {
        return (0, 0);
    }
    let p2 = p + 4 + v + 16;
    v = pic32(data, at + (p2 / 3 * 4) as usize);
    let head = p2 + 4;
    if v == bytes - head {
        (bytes, head)
    } else {
        (0, 0)
    }
}

/// Encode or decode one comment packet (`cmt_code`).
pub fn comment_packet(core: &mut Core, data: &[u8], n: usize, flags: i32) -> Vec<u8> {
    let mut c = Comment::new(core, flags);
    c.code(data, n, flags)
}
