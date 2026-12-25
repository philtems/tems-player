// SPDX-License-Identifier: GPL-3.0-only

//! Model-coded Vorbis comment headers (`fmt/cmt.c`).

#![allow(clippy::needless_range_loop)]

use blr_core::rc::{adapt, Decoder, Encoder, RC_ALIM, RC_PINIT};

const C_BLOCK: usize = 16384;
const C_WINDOW: usize = 65536;
const C_HASH: usize = 65536;
const C_MATCH: usize = 259;
const CMT_MAXLEN: usize = 120 * 1024 * 1024;

const C_VENDOR: usize = 0;
const C_KEY: usize = 1;
const C_VALUE: usize = 2;
const C_TAIL: usize = 3;
const C_OPAQUE: usize = 4;
const C_PICTURE: usize = 5;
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
const SD_BITS: u32 = 7;

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

const DICT: &[u8] = b"TITLE=\x00ARTIST=\x00ALBUM=\x00ALBUMARTIST=\x00DATE=\x00GENRE=\x00TRACKNUMBER=\x00TRACKTOTAL=\x00DISCNUMBER=\x00DISCTOTAL=\x00COMMENT=\x00DESCRIPTION=\x00COMPOSER=\x00PERFORMER=\x00COPYRIGHT=\x00LICENSE=\x00ENCODER=\x00METADATA_BLOCK_PICTURE=\x00REPLAYGAIN_TRACK_GAIN=\x00REPLAYGAIN_TRACK_PEAK=\x00REPLAYGAIN_ALBUM_GAIN=\x00REPLAYGAIN_ALBUM_PEAK=\x00R128_TRACK_GAIN=\x00R128_ALBUM_GAIN=\x00MUSICBRAINZ_TRACKID=\x00MUSICBRAINZ_ALBUMID=\x00MUSICBRAINZ_ARTISTID=\x00MUSICBRAINZ_ALBUMARTISTID=\x00Xiph.Org libVorbis I \x00libopus\x00Lavf\x00Lavc\x00https://\x00http://\x00image/jpeg\x00image/png\x00Front cover\x00";

const SD_VORBIS: &[u8] = b"Xiphophorus libVorbis I 20000508\x00Xiphophorus libVorbis I 20001031\x00Xiphophorus libVorbis I 20010225\x00Xiphophorus libVorbis I 20010615\x00Xiphophorus libVorbis I 20010813\x00Xiphophorus libVorbis I 20011231\x00Xiph.Org libVorbis I 20020717\x00Xiph.Org libVorbis I 20030909\x00Xiph.Org libVorbis I 20040629\x00Xiph.Org libVorbis I 20050304\x00Xiph.Org libVorbis I 20070622\x00Xiph.Org libVorbis I 20080501\x00Xiph.Org libVorbis I 20090624\x00Xiph.Org libVorbis I 20090709\x00Xiph.Org libVorbis I 20100325 (Everywhere)\x00Xiph.Org libVorbis I 20101101 (Schaufenugget)\x00Xiph.Org libVorbis I 20120203 (Omnipresent)\x00Xiph.Org libVorbis I 20140122 (Turpak\xC3\xA4r\xC3\xA4jiin)\x00Xiph.Org libVorbis I 20150105 (\xE2\x9B\x84\xE2\x9B\x84\xE2\x9B\x84\xE2\x9B\x84)\x00Xiph.Org libVorbis I 20180316 (Now 100% fewer shells)\x00Xiph.Org libVorbis I 20200704 (Reducing Environment)\x00";
const SD_LIBOPUS: &[u8] = b"1.0.1\x001.0.2\x001.0.3\x001.1\x001.1.1\x001.1.2\x001.1.3\x001.1.4\x001.1.5\x001.2\x001.2.1\x001.3\x001.3.1\x001.4\x001.5\x001.5.1\x001.5.2\x00";
const SD_OPUSENC: &[u8] = b"0.1\x000.1.1\x000.2\x000.2.1\x00";
const SD_TOOLS: &[u8] =
    b"0.1.2\x000.1.3\x000.1.4\x000.1.5\x000.1.6\x000.1.7\x000.1.8\x000.1.9\x000.1.10\x000.2\x00";
const SD_FFMPEG: &[u8] = b"57.83.100\x0057.107.100\x0058.12.100\x0058.18.100\x0058.20.100\x0058.35.100\x0058.29.100\x0058.54.100\x0058.45.100\x0058.91.100\x0058.76.100\x0058.134.100\x0059.16.100\x0059.18.100\x0059.27.100\x0059.37.100\x0060.3.100\x0060.3.100\x0060.16.100\x0060.31.102\x0061.1.100\x0061.3.100\x0061.7.100\x0061.19.100\x0062.3.100\x0062.11.100\x00";
const SD_KEYS: &[u8] = b"TITLE=\x00ARTIST=\x00ALBUM=\x00ALBUMARTIST=\x00DATE=\x00GENRE=\x00TRACKNUMBER=\x00TRACKTOTAL=\x00DISCNUMBER=\x00DISCTOTAL=\x00COMMENT=\x00DESCRIPTION=\x00COMPOSER=\x00PERFORMER=\x00COPYRIGHT=\x00LICENSE=\x00ORGANIZATION=\x00LOCATION=\x00CONTACT=\x00ISRC=\x00VERSION=\x00LYRICS=\x00ENCODER=\x00ENCODED_BY=\x00ENCODER_OPTIONS=\x00LANGUAGE=\x00REPLAYGAIN_TRACK_GAIN=\x00REPLAYGAIN_TRACK_PEAK=\x00REPLAYGAIN_ALBUM_GAIN=\x00REPLAYGAIN_ALBUM_PEAK=\x00R128_TRACK_GAIN=\x00R128_ALBUM_GAIN=\x00MUSICBRAINZ_TRACKID=\x00MUSICBRAINZ_ALBUMID=\x00MUSICBRAINZ_ARTISTID=\x00MUSICBRAINZ_ALBUMARTISTID=\x00METADATA_BLOCK_PICTURE=\x00title=\x00artist=\x00album=\x00album_artist=\x00date=\x00genre=\x00track=\x00disc=\x00comment=\x00description=\x00composer=\x00performer=\x00copyright=\x00encoder=\x00encoded_by=\x00language=\x00DURATION=\x00handler_name=\x00major_brand=\x00minor_version=\x00compatible_brands=\x00creation_time=\x00vendor_id=\x00";

fn split0(data: &[u8]) -> Vec<Vec<u8>> {
    data.split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_vec())
        .collect()
}

fn sd_put(dst: &mut Vec<u8>, a: &[u8], b: &[u8], c: &[u8], d: &[u8]) -> Vec<u8> {
    let start = dst.len();
    dst.extend_from_slice(a);
    dst.extend_from_slice(b);
    dst.extend_from_slice(c);
    dst.extend_from_slice(d);
    dst[start..].to_vec()
}

struct SDict {
    v: Vec<Vec<u8>>,
    f: Vec<Vec<u8>>,
    nkey: usize,
}

fn sd_build() -> SDict {
    let mut store = Vec::new();
    let mut v = split0(SD_VORBIS);
    let ff = split0(SD_FFMPEG);
    for (k, p) in ff.iter().enumerate() {
        if k & 1 == 0 {
            v.push(sd_put(&mut store, b"Lavf", p, b"", b""));
        }
    }
    let lo = split0(SD_LIBOPUS);
    for p in &lo {
        v.push(sd_put(&mut store, b"libopus ", p, b"", b""));
    }
    let oe = split0(SD_OPUSENC);
    for p in &lo {
        for q in &oe {
            v.push(sd_put(&mut store, b"libopus ", p, b", libopusenc ", q));
        }
    }
    let mut f = Vec::new();
    for p in split0(SD_TOOLS) {
        f.push(sd_put(
            &mut store,
            b"ENCODER=opusenc from opus-tools ",
            &p,
            b"",
            b"",
        ));
    }
    for (k, p) in ff.iter().enumerate() {
        if k & 1 != 0 {
            f.push(sd_put(&mut store, b"encoder=Lavc", p, b" libopus", b""));
            f.push(sd_put(&mut store, b"encoder=Lavc", p, b" libvorbis", b""));
        } else {
            f.push(sd_put(&mut store, b"encoder=Lavf", p, b"", b""));
        }
    }
    let nkey = f.len();
    f.extend(split0(SD_KEYS));
    SDict { v, f, nkey }
}

enum Coder<'a> {
    Enc(Encoder),
    Dec(Decoder<'a>),
}

struct Cmt<'a> {
    enc: bool,
    input: &'a [u8],
    out: Vec<u8>,
    coder: Coder<'a>,
    p: [[u16; 256]; C_CONTEXTS],
    count: [[u8; 256]; C_CONTEXTS],
    win: [u8; C_WINDOW],
    buf: [u8; C_BLOCK],
    hash: Vec<u32>,
    pos: u32,
    dict: Vec<u32>,
    ndict: usize,
    t: SDict,
}

fn hash4(b: &[u8]) -> u32 {
    let h = u32::from(b[0]).wrapping_mul(0x1E35_A7BD)
        ^ u32::from(b[1]).wrapping_mul(0x9E37_79B1)
        ^ (u32::from(b[2]) << 8 | u32::from(b[3]));
    (h ^ (h >> 16)) & (C_HASH as u32 - 1)
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn un64(b: u8) -> i32 {
    match b {
        b'A'..=b'Z' => i32::from(b - b'A'),
        b'a'..=b'z' => i32::from(b - b'a') + 26,
        b'0'..=b'9' => i32::from(b - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        _ => -1,
    }
}

fn unquad(b: &[u8], raw: &mut [u8]) {
    let a = un64(b[0]);
    let v = un64(b[1]);
    let d = un64(b[2]);
    let e = un64(b[3]);
    raw[0] = (a << 2 | v >> 4) as u8;
    raw[1] = (v << 4 | if d < 0 { 0 } else { d >> 2 }) as u8;
    raw[2] = ((if d < 0 { 0 } else { d << 6 }) | if e < 0 { 0 } else { e }) as u8;
}

fn rd32be(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn pic32(input: &[u8], at: usize, off: u32) -> u32 {
    let p = at + off as usize / 3 * 4;
    let mut raw = [0u8; 6];
    unquad(&input[p..p + 4], &mut raw[..3]);
    unquad(&input[p + 4..p + 8], &mut raw[3..]);
    rd32be(&raw[off as usize % 3..])
}

fn base64_len(input: &[u8], at: usize, n: usize) -> Option<u32> {
    if n == 0 || n % 4 != 0 {
        return None;
    }
    let mut pad = 0usize;
    let mut left = n;
    let mut at = at;
    while left != 0 {
        let take = left.min(4096);
        let buf = input.get(at..at + take)?;
        for i in (0..take).step_by(4) {
            let a = un64(buf[i]);
            let b = un64(buf[i + 1]);
            let d = un64(buf[i + 2]);
            let e = un64(buf[i + 3]);
            if a < 0 || b < 0 {
                return None;
            }
            if left == take && i + 4 == take && buf[i + 3] == b'=' {
                pad = if buf[i + 2] == b'=' { 2 } else { 1 };
                if if pad == 2 {
                    b & 15 != 0
                } else {
                    d < 0 || d & 3 != 0
                } {
                    return None;
                }
            } else if d < 0 || e < 0 {
                return None;
            }
        }
        at += take;
        left -= take;
    }
    Some((n / 4 * 3 - pad) as u32)
}

fn picture(input: &[u8], at: usize, n: usize) -> Option<(u32, u32)> {
    let bytes = base64_len(input, at, n)?;
    if bytes < 32 {
        return None;
    }
    let mut v = pic32(input, at, 4);
    if v > bytes - 32 {
        return None;
    }
    let mut p = 8 + v;
    v = pic32(input, at, p);
    if v > bytes - p - 24 {
        return None;
    }
    p += 4 + v + 16;
    v = pic32(input, at, p);
    let head = p + 4;
    if v == bytes - head {
        Some((bytes, head))
    } else {
        None
    }
}

fn picture_key(b: &[u8]) -> bool {
    const KEY: &[u8] = b"METADATA_BLOCK_PICTURE=";
    if b.len() != KEY.len() {
        return false;
    }
    for (i, &v) in b.iter().enumerate() {
        let mut v = v;
        if v.is_ascii_lowercase() {
            v -= b'a' - b'A';
        }
        if v != KEY[i] {
            return false;
        }
    }
    true
}

impl<'a> Cmt<'a> {
    fn new(input: &'a [u8], coder: Coder<'a>) -> Self {
        let mut win = [0u8; C_WINDOW];
        let n = DICT.len().min(C_WINDOW);
        win[..n].copy_from_slice(&DICT[..n]);
        let enc = matches!(coder, Coder::Enc(_));
        Self {
            enc,
            input,
            out: Vec::new(),
            coder,
            p: [[0u16; 256]; C_CONTEXTS],
            count: [[0u8; 256]; C_CONTEXTS],
            win,
            buf: [0u8; C_BLOCK],
            hash: vec![0u32; C_HASH],
            pos: n as u32,
            dict: Vec::new(),
            ndict: 0,
            t: sd_build(),
        }
    }

    fn bit(&mut self, prob: u32, bit: u32) -> u32 {
        match &mut self.coder {
            Coder::Enc(e) => {
                e.encode_bit_raw(prob, bit != 0);
                bit
            }
            Coder::Dec(d) => u32::from(d.decode_bit_raw(prob)),
        }
    }

    fn emit(&mut self, b: &[u8]) {
        if !self.enc {
            self.out.extend_from_slice(b);
        }
    }

    fn symbol(&mut self, ctx: usize, bits: u32, v: u32) -> u32 {
        let mut idx = 1usize;
        for k in (0..bits).rev() {
            let pr = u32::from(self.p[ctx][idx] ^ RC_PINIT);
            let b = self.bit(pr, (v >> k) & 1);
            self.p[ctx][idx] =
                adapt(pr as u16, &mut self.count[ctx][idx], RC_ALIM as i32, b != 0) ^ RC_PINIT;
            idx = idx * 2 + b as usize;
        }
        idx as u32 - (1u32 << bits)
    }

    fn emit32(&mut self, v: u32) {
        self.emit(&v.to_le_bytes());
    }

    fn number(&mut self, ctx: usize, v: u32) -> u32 {
        let mut x = self.symbol(C_IDX + 2 + usize::from(ctx == C_COUNT), 8, v.min(255));
        if x < 255 {
            return x;
        }
        let mut v = v - 255;
        x = 0;
        for i in 0..4 {
            x |= self.symbol(ctx + i, 8, v & 255) << (8 * i);
            v >>= 8;
        }
        x + 255
    }

    fn field(&mut self, at: &mut usize, n: usize, ctx: usize) -> Option<u32> {
        if n - *at < 4 {
            return None;
        }
        let v = if self.enc { le32(self.input, *at) } else { 0 };
        let v = self.number(ctx, v);
        self.emit32(v);
        *at += 4;
        Some(v)
    }

    fn hlook(&self, h: u32) -> u32 {
        if self.hash[h as usize] != 0 {
            return self.hash[h as usize];
        }
        let (mut lo, mut hi) = (0usize, self.ndict);
        while lo < hi {
            let m = lo + (hi - lo) / 2;
            if self.dict[m] >> 16 < h {
                lo = m + 1;
            } else {
                hi = m;
            }
        }
        if lo < self.ndict && self.dict[lo] >> 16 == h {
            self.dict[lo] & 0xffff
        } else {
            0
        }
    }

    fn text(&mut self, at: usize, mut n: usize, role: usize) {
        let mut prev = 0u8;
        let mut at = at;
        while n != 0 {
            let take = n.min(C_BLOCK);
            if self.enc {
                let src = &self.input[at..at + take];
                self.buf[..take].copy_from_slice(src);
            }
            let mut i = 0usize;
            while i < take {
                let mut dist = 0u32;
                let mut len = 0usize;
                if self.enc && take - i >= 4 {
                    let p = self.hlook(hash4(&self.buf[i..]));
                    if p != 0 && self.pos.wrapping_sub(p - 1) <= C_WINDOW as u32 {
                        dist = self.pos - (p - 1);
                        while len < C_MATCH && len < take - i {
                            let b = if (len as u32) < dist {
                                self.win[(p - 1 + len as u32) as usize & (C_WINDOW - 1)]
                            } else {
                                self.buf[i + len - dist as usize]
                            };
                            if b != self.buf[i + len] {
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
                        if len >= 4 { len as u32 - 4 } else { 0 },
                    ) as usize;
                    let d = if dist != 0 { dist - 1 } else { 0 };
                    let lo = self.symbol(C_DIST, 8, d & 255);
                    let hi = self.symbol(C_DIST + 1, 8, d >> 8);
                    dist = 1 + (lo | hi << 8);
                    assert!(dist != 0 && dist <= self.pos.min(C_WINDOW as u32) && len <= take - i);
                } else {
                    self.buf[i] = self.symbol(
                        role * 16 + usize::from(prev >> 4),
                        8,
                        if self.enc { u32::from(self.buf[i]) } else { 0 },
                    ) as u8;
                    len = 1;
                }
                for j in 0..len {
                    if self.enc {
                        if i + j + 4 <= take {
                            self.hash[hash4(&self.buf[i + j..]) as usize] = self.pos + 1;
                        }
                    } else if match_ {
                        self.buf[i + j] = self.win[(self.pos - dist) as usize & (C_WINDOW - 1)];
                    }
                    self.win[self.pos as usize & (C_WINDOW - 1)] = self.buf[i + j];
                    self.pos += 1;
                }
                prev = self.buf[i + len - 1];
                i += len;
            }
            let block = self.buf[..take].to_vec();
            self.emit(&block);
            at += take;
            n -= take;
        }
    }

    fn feed(&mut self, b: &[u8]) {
        for (j, &v) in b.iter().enumerate() {
            if self.enc && j + 4 <= b.len() {
                self.hash[hash4(&b[j..]) as usize] = self.pos + 1;
            }
            self.win[self.pos as usize & (C_WINDOW - 1)] = v;
            self.pos += 1;
        }
    }

    fn put_str(&mut self, s: &[u8]) {
        self.emit32(s.len() as u32);
        self.emit(s);
        self.feed(s);
    }

    fn sd_find(
        &self,
        tab: &[Vec<u8>],
        lo: usize,
        hi: usize,
        at: usize,
        n: usize,
        whole: bool,
    ) -> u32 {
        let m = n.min(128);
        let b = &self.input[at..at + m];
        let mut best = 0usize;
        let mut r = 0u32;
        for (k, s) in tab.iter().enumerate().take(hi).skip(lo) {
            let l = s.len();
            if if whole {
                l == n && l <= m
            } else {
                l <= m && l > best
            } && b[..l] == s[..]
            {
                r = k as u32 + 1;
                best = l;
                if whole {
                    break;
                }
            }
        }
        r
    }

    fn structured(&self, n: usize) -> bool {
        let at = 7usize;
        if n < at + 8 {
            return false;
        }
        if &self.input[..7] != b"\x03vorbis" {
            return false;
        }
        let len = le32(self.input, at) as usize;
        if len > n - at - 4 {
            return false;
        }
        let mut at = at + 4 + len;
        let count = le32(self.input, at) as usize;
        at += 4;
        if count > (n - at) / 4 {
            return false;
        }
        for _ in 0..count {
            if n - at < 4 {
                return false;
            }
            let len = le32(self.input, at) as usize;
            at += 4;
            if len > n - at {
                return false;
            }
            at += len;
        }
        true
    }

    fn image(&mut self, at: usize, n: usize, bytes: u32, head: u32) -> Option<()> {
        let mut pad = if self.enc {
            (n / 4 * 3) as u32 - bytes
        } else {
            0
        };
        let mut prev = 0u8;
        pad = self.symbol(C_PAD, 2, pad);
        if n == 0 || n % 4 != 0 || pad > 2 {
            return None;
        }
        let bytes = (n / 4 * 3) as u32 - pad;
        let head = self.number(C_SIZE, head);
        if head < 32 || head > bytes {
            return None;
        }
        let mut i = 0u32;
        while i < bytes {
            let take = 3.min(bytes - i) as usize;
            let mut b = [0u8; 4];
            let mut raw = [0u8; 3];
            if self.enc {
                let off = i as usize / 3 * 4;
                b.copy_from_slice(&self.input[at + off..at + off + 4]);
                unquad(&b, &mut raw);
            }
            for j in 0..take {
                if i + (j as u32) < head {
                    raw[j] = self.symbol(
                        C_PICTURE * 16 + usize::from(prev >> 4),
                        8,
                        u32::from(raw[j]),
                    ) as u8;
                } else {
                    let mut v = 0u32;
                    for k in (0..8).rev() {
                        v = v * 2 + self.bit(RC_PINIT as u32, u32::from(raw[j] >> k & 1));
                    }
                    raw[j] = v as u8;
                }
                prev = raw[j];
            }
            b[0] = B64[(raw[0] >> 2) as usize];
            b[1] = B64[(((raw[0] & 3) << 4) | (raw[1] >> 4)) as usize];
            b[2] = if take > 1 {
                B64[(((raw[1] & 15) << 2) | (raw[2] >> 6)) as usize]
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
        Some(())
    }

    fn code(&mut self, n: usize) -> Option<()> {
        if n > CMT_MAXLEN {
            return None;
        }
        if self.enc {
            let nd = self.pos as usize - 3;
            self.dict = (0..nd)
                .map(|j| (hash4(&self.win[j..]) << 16) | (j as u32 + 1))
                .collect();
            self.dict.sort_unstable_by_key(|&v| v >> 16);
            self.dict.dedup_by_key(|&mut v| v >> 16);
            self.ndict = self.dict.len();
        }
        let form = self.symbol(C_FORM, 1, u32::from(self.enc && self.structured(n)));
        if form == 0 {
            self.text(0, n, C_OPAQUE);
            return Some(());
        }
        if n < 15 {
            return None;
        }
        self.emit(b"\x03vorbis");
        let mut at = 7usize;
        let mut x = if self.enc {
            self.sd_find(
                &self.t.v,
                0,
                self.t.v.len(),
                at + 4,
                le32(self.input, at) as usize,
                true,
            )
        } else {
            0
        };
        x = self.symbol(C_IDX, SD_BITS, x);
        if x as usize > self.t.v.len() {
            return None;
        }
        if x != 0 {
            let s = self.t.v[x as usize - 1].clone();
            if s.len() > n - at - 8 {
                return None;
            }
            self.put_str(&s);
            at += 4 + s.len();
        } else {
            let len = self.field(&mut at, n, C_SIZE)? as usize;
            if len > n - at - 4 {
                return None;
            }
            self.text(at, len, C_VENDOR);
            at += len;
        }
        let count = self.field(&mut at, n, C_COUNT)?;
        if count as usize > (n - at) / 4 {
            return None;
        }
        for _ in 0..count {
            let mut split = 0u32;
            let mut bytes = 0u32;
            let mut head = 0u32;
            let mut pic = false;
            let mut x = 0u32;
            if self.enc {
                if n - at < 4 {
                    return None;
                }
                let flen = le32(self.input, at) as usize;
                if flen > n - at - 4 {
                    return None;
                }
                x = self.sd_find(&self.t.f, 0, self.t.nkey, at + 4, flen, true);
                if x == 0 {
                    x = self.sd_find(&self.t.f, self.t.nkey, self.t.f.len(), at + 4, flen, false);
                }
            }
            x = self.symbol(C_IDX + 1, SD_BITS, x);
            if x as usize > self.t.f.len() {
                return None;
            }
            if x != 0 && x as usize <= self.t.nkey {
                let s = self.t.f[x as usize - 1].clone();
                if n - at < 4 || s.len() > n - at - 4 {
                    return None;
                }
                self.put_str(&s);
                at += 4 + s.len();
                continue;
            }
            let len: usize;
            if x != 0 {
                let s = self.t.f[x as usize - 1].clone();
                if n - at < 4 {
                    return None;
                }
                split = s.len() as u32;
                let v = if self.enc {
                    le32(self.input, at) - split
                } else {
                    0
                };
                len = split as usize + self.number(C_SIZE, v) as usize;
                if len < split as usize || len > n - at - 4 {
                    return None;
                }
                self.emit32(len as u32);
                at += 4;
                self.emit(&s);
                self.feed(&s);
                if self.enc && picture_key(&s) {
                    if let Some((b, h)) =
                        picture(self.input, at + split as usize, len - split as usize)
                    {
                        bytes = b;
                        head = h;
                        pic = true;
                    }
                }
            } else {
                len = self.field(&mut at, n, C_SIZE)? as usize;
                if len > n - at {
                    return None;
                }
                if self.enc {
                    let take = len.min(255);
                    let key = &self.input[at..at + take];
                    for (j, &b) in key.iter().enumerate() {
                        if b == b'=' {
                            split = j as u32 + 1;
                            break;
                        }
                    }
                    if picture_key(&key[..split as usize]) {
                        if let Some((b, h)) =
                            picture(self.input, at + split as usize, len - split as usize)
                        {
                            bytes = b;
                            head = h;
                            pic = true;
                        }
                    }
                }
                split = self.symbol(C_SPLIT, 8, split);
                if split as usize > len {
                    return None;
                }
                self.text(at, split as usize, C_KEY);
            }
            let pic = self.symbol(C_FORM, 1, u32::from(pic));
            if pic != 0 {
                self.image(at + split as usize, len - split as usize, bytes, head)?;
            } else {
                self.text(at + split as usize, len - split as usize, C_VALUE);
            }
            at += len;
        }
        self.text(at, n - at, C_TAIL);
        Some(())
    }
}

/// Compress a raw Vorbis comment packet into a range-coded stream.
pub fn encode(packet: &[u8]) -> Option<Vec<u8>> {
    let mut c = Cmt::new(packet, Coder::Enc(Encoder::new()));
    c.code(packet.len())?;
    match c.coder {
        Coder::Enc(e) => Some(e.finish()),
        Coder::Dec(_) => unreachable!(),
    }
}

/// Compress a comment packet into an existing coder.
pub fn encode_into(packet: &[u8], e: Encoder) -> Option<Encoder> {
    let mut c = Cmt::new(packet, Coder::Enc(e));
    c.code(packet.len())?;
    match c.coder {
        Coder::Enc(e) => Some(e),
        Coder::Dec(_) => None,
    }
}

/// Decompress a comment stream from an existing decoder.
pub fn decode_into<'a>(len: usize, d: Decoder<'a>) -> Option<(Decoder<'a>, Vec<u8>)> {
    let mut c = Cmt::new(&[], Coder::Dec(d));
    c.code(len)?;
    match c.coder {
        Coder::Dec(d) => Some((d, c.out)),
        Coder::Enc(_) => None,
    }
}

/// Decompress a range-coded Vorbis comment stream of `len` output bytes.
pub fn decode(data: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut c = Cmt::new(&[], Coder::Dec(Decoder::new(data)));
    c.code(len)?;
    Some(c.out)
}
