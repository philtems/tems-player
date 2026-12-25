// SPDX-License-Identifier: GPL-3.0-only

//! The `.z` frame stream codec (`zcodec.c` / `zapi.c`).

use crate::z::model::Model;
use crate::z::rates::{RATES_W250, RATES_W28};
use crate::z::rc::{code_bit, code_tree_lt, counters_init, Ctr, Rc};
use crate::z::zreader::FrameReader;
use crate::z::zwriter::FrameWriter;

const Z_MAGIC: u32 = 0x0105_0405;
const LITERAL_BITS: i32 = 9;
const LITERAL_END: u32 = 0x100;

const ZC_KSHIFT: [[i32; 3]; 4] = [[5, 4, 3], [5, 4, 0], [5, 5, 3], [5, 5, 4]];

fn setup(opt: u32, n: usize) -> (i32, i32) {
    let tier = if n < 16384 {
        0
    } else if n < 65536 {
        1
    } else if n < 262144 {
        2
    } else {
        3
    };
    let kind = if opt & crate::z::coef::MP3Z_SLIM != 0 {
        0
    } else if opt & crate::z::coef::MP3Z_MIX4 != 0 {
        1
    } else if opt & crate::z::coef::MP3Z_MIX != 0 {
        2
    } else {
        3
    };
    (
        if tier < 3 { ZC_KSHIFT[kind][tier] } else { 0 },
        if tier < 3 { 2 } else { 0 },
    )
}

fn code_literal(rc: &mut Rc<'_>, literal: &mut [Ctr], sym: u32) -> u32 {
    code_tree_lt(
        rc,
        literal,
        LITERAL_BITS,
        sym,
        (LITERAL_END + 1) as i32,
        &RATES_W250,
        0xa3,
    )
}

fn header(size: usize, nframes: i32) -> Vec<u8> {
    let mut h = Vec::with_capacity(16);
    for v in [Z_MAGIC, size as u32, nframes as u32, 0] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    h
}

/// Compress an MP3 byte stream into a `.z` stream.
pub fn pack(input: &[u8], opt: u32) -> Option<Vec<u8>> {
    let (kshift, nzshift) = setup(opt, input.len());
    let mut model = Model::new(opt, kshift, nzshift);
    let mut reader = FrameReader::new(input);
    let mut rc = Rc::encoder();
    let mut flag = Ctr::default();
    let mut literal = [Ctr::default(); 512];
    counters_init(std::slice::from_mut(&mut flag));
    counters_init(&mut literal);
    let mut nframes = 0i32;
    let mut r = reader.read_frame();
    model.set_in_resync(reader.in_resync());
    loop {
        code_bit(&mut rc, &mut flag, r != 0, &RATES_W28, 16);
        if r == 0 {
            model.frame = reader.frame.clone();
            model.set_free_bytes(reader.free_bytes());
            let bits = reader.anc_bits().max(0);
            let n = (bits as usize).div_ceil(8);
            model.set_ancillary_bits(&reader.anc()[..n], bits);
            model.code_frame(&mut rc);
            if model.bad {
                return None;
            }
            nframes += 1;
            r = reader.read_frame();
            model.set_in_resync(reader.in_resync());
            continue;
        }
        let bits = reader.anc_bits().max(0);
        let n = (bits as usize).div_ceil(8);
        model.set_ancillary_bits(&reader.anc()[..n], bits);
        model.anc_trailing(&mut rc);
        if r == 1 {
            break;
        }
        let mut rr = r;
        while rr < 0 {
            code_literal(&mut rc, &mut literal, (rr + 0x100) as u32);
            rr = reader.read_frame();
            model.set_in_resync(reader.in_resync());
        }
        code_literal(&mut rc, &mut literal, LITERAL_END);
        r = rr;
    }
    rc.finish();
    let mut out = header(input.len(), nframes);
    out.extend_from_slice(&rc.into_bytes());
    Some(out)
}

/// Expand a `.z` stream back to MP3 bytes.
pub fn unpack(input: &[u8], opt: u32) -> Option<Vec<u8>> {
    if input.len() < 16 {
        return None;
    }
    let magic = u32::from_le_bytes(input[0..4].try_into().ok()?);
    let size = u32::from_le_bytes(input[4..8].try_into().ok()?) as usize;
    let stored = u32::from_le_bytes(input[8..12].try_into().ok()?) as i32;
    let flags = u32::from_le_bytes(input[12..16].try_into().ok()?);
    if magic != Z_MAGIC || flags != 0 || size == 0 {
        return None;
    }
    let (kshift, nzshift) = setup(opt, size);
    let mut model = Model::new(opt, kshift, nzshift);
    let mut rc = Rc::decoder(&input[16..]);
    let mut flag = Ctr::default();
    let mut literal = [Ctr::default(); 512];
    counters_init(std::slice::from_mut(&mut flag));
    counters_init(&mut literal);
    let mut writer = FrameWriter::new(size);
    let mut nframes = 0i32;
    loop {
        let frame = !code_bit(&mut rc, &mut flag, false, &RATES_W28, 16);
        if frame {
            if nframes >= stored {
                return None;
            }
            model.code_frame(&mut rc);
            if model.bad {
                return None;
            }
            let (anc, bits) = model.ancillary();
            writer.frame = model.frame.clone();
            writer.free_bytes = model.free_bytes();
            writer.set_ancillary(anc, bits);
            writer.write_frame();
            nframes += 1;
            continue;
        }
        model.anc_trailing(&mut rc);
        let (anc, bits) = model.ancillary();
        writer.set_ancillary(anc, bits);
        writer.flush_all();
        if writer.bad() || writer.output_len() >= size {
            break;
        }
        loop {
            let v = code_literal(&mut rc, &mut literal, 0);
            if v == LITERAL_END {
                break;
            }
            writer.push_literals(&[v as u8]);
            if writer.output_len() >= size {
                break;
            }
        }
        if writer.output_len() >= size {
            break;
        }
    }
    writer.flush_all();
    if writer.bad() || writer.output_len() != size {
        return None;
    }
    Some(writer.into_bytes())
}
