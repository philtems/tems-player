// Translated from the CELT 0.11.4 reference sources. See ../../LICENSE and the
// original copyright notices in the parent repository (COPYING).
pub use crate::sys::types::{CELTMode, PulseCache, kiss_fft_state, kiss_twiddle_cpx, mdct_lookup};
pub type __int16_t = i16;
pub type __int32_t = i32;
pub type __uint32_t = u32;
pub type int16_t = __int16_t;
pub type int32_t = __int32_t;
pub type uint32_t = __uint32_t;
pub type celt_int16 = int16_t;
pub type celt_int32 = int32_t;
pub type celt_uint32 = uint32_t;
pub type celt_word16 = f32;
#[derive(Copy, Clone)]
#[repr(C)]
pub struct CELTHeader {
    pub codec_id: [u8; 8],
    pub codec_version: [u8; 20],
    pub version_id: celt_int32,
    pub header_size: celt_int32,
    pub sample_rate: celt_int32,
    pub nb_channels: celt_int32,
    pub frame_size: celt_int32,
    pub overlap: celt_int32,
    pub bytes_per_packet: celt_int32,
    pub extra_headers: celt_int32,
}
pub type size_t = usize;
pub const CELT_OK: i32 = 0;
pub const CELT_BAD_ARG: i32 = -1;

fn _le_32(i: celt_uint32) -> celt_uint32 {
    i
}

pub fn celt_header_init(
    header: &mut CELTHeader,
    m: &CELTMode,
    frame_size: i32,
    channels: i32,
) -> i32 {
    header.codec_id = *b"CELT    ";
    header.codec_version = *b"experimental        ";
    header.version_id = 0x80001000u32 as celt_int32;
    header.header_size = 56;
    header.sample_rate = m.Fs;
    header.nb_channels = channels as celt_int32;
    header.frame_size = frame_size as celt_int32;
    header.overlap = m.overlap as celt_int32;
    header.bytes_per_packet = -1;
    header.extra_headers = 0;
    CELT_OK
}

pub fn celt_header_to_packet(
    header: &CELTHeader,
    packet: &mut [u8],
    size: celt_uint32,
) -> i32 {
    if size < 56 || packet.len() < core::mem::size_of::<CELTHeader>() {
        return CELT_BAD_ARG;
    }
    packet[..core::mem::size_of::<CELTHeader>()].fill(0);
    let mut pos = 0usize;
    packet[pos..pos + 8].copy_from_slice(&header.codec_id);
    pos += 8;
    packet[pos..pos + 20].copy_from_slice(&header.codec_version);
    pos += 20;
    let vals = [
        header.version_id,
        header.header_size,
        header.sample_rate,
        header.nb_channels,
        header.frame_size,
        header.overlap,
        header.bytes_per_packet,
        header.extra_headers,
    ];
    for v in vals {
        packet[pos..pos + 4].copy_from_slice(&_le_32(v as celt_uint32).to_le_bytes());
        pos += 4;
    }
    core::mem::size_of::<CELTHeader>() as i32
}

pub fn celt_header_from_packet(
    packet: &[u8],
    size: celt_uint32,
) -> Option<CELTHeader> {
    if size < 56 || packet.len() < core::mem::size_of::<CELTHeader>() {
        return None;
    }
    let get = |off: usize| {
        u32::from_le_bytes([
            packet[off],
            packet[off + 1],
            packet[off + 2],
            packet[off + 3],
        ]) as celt_int32
    };
    let mut header = CELTHeader {
        codec_id: [0; 8],
        codec_version: [0; 20],
        version_id: 0,
        header_size: 0,
        sample_rate: 0,
        nb_channels: 0,
        frame_size: 0,
        overlap: 0,
        bytes_per_packet: 0,
        extra_headers: 0,
    };
    header.codec_id.copy_from_slice(&packet[..8]);
    header.codec_version.copy_from_slice(&packet[8..28]);
    header.version_id = get(28);
    header.header_size = get(32);
    header.sample_rate = get(36);
    header.nb_channels = get(40);
    header.frame_size = get(44);
    header.overlap = get(48);
    header.bytes_per_packet = get(52);
    header.extra_headers = get(56);
    Some(header)
}
