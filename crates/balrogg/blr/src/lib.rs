// SPDX-License-Identifier: GPL-3.0-only
//
// Copyright (C) 2026 Kamila Szewczyk and the balrogg authors.
//
// This file is part of a pure-Rust reimplementation of the balrogg
// recompressor. It is distributed under the GNU General Public License,
// version 3. See the COPYING file at the root of the repository.

//! Unified balrogg API.
//!
//! This release implements the Opus, MP3 and Vorbis codecs.
//!
//! Archives are byte-compatible with the pinned balrogg 1.7 format.
//!
//! # Example
//!
//! ```no_run
//! let opus = std::fs::read("track.opus").unwrap();
//! let archive = blr::pack(&opus, blr::Codec::Opus).unwrap();
//! let restored = blr::unpack(&archive).unwrap();
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use blr_core::archive::FLAG_OPUS;
use blr_core::crc32c::crc32c;
use blr_core::mp3::{self, ENGINE_STORE, ENGINE_SYM, ENGINE_WALK, ENGINE_Z};
pub use blr_core::{Error, Result};

/// The application version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Opus configuration used by [`pack`].
///
/// Configuration 245 is the flat level-0 model. It is the most conservative
/// supported configuration and handles CELT, SILK and hybrid streams.
pub const DEFAULT_OPUS_CONFIG: u16 = 245;

/// Vorbis configuration used by [`pack`].
///
/// Configuration 112 is the level-3 preset used by the reference encoder's
/// default effort for most stereo streams.
pub const DEFAULT_VORBIS_CONFIG: i32 = 112;

/// MP3 `z` configuration used by [`pack`].
///
/// This is the level-0 model selected by the reference CLI's default effort
/// setting.
pub const DEFAULT_MP3_OPT: u32 = blr_mp3::z::coef::MP3Z_LEVEL0;

/// Source/container codec handled by the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// Ogg Opus.
    Opus,
    /// MP3 frames.
    Mp3,
    /// Ogg Vorbis.
    Vorbis,
}

/// Compress an encoded audio stream into a `.blr` archive.
///
/// All three codecs are implemented.
pub fn pack(input: &[u8], codec: Codec) -> Result<Vec<u8>> {
    match codec {
        Codec::Opus => blr_opus::opus::pack::pack(input, DEFAULT_OPUS_CONFIG),
        Codec::Mp3 => pack_mp3(input, DEFAULT_MP3_OPT),
        Codec::Vorbis => pack_vorbis(input, DEFAULT_VORBIS_CONFIG),
    }
}

/// Compress an Ogg Vorbis stream with an explicit configuration id.
///
/// Configuration 112 is currently supported.
pub fn pack_vorbis(input: &[u8], cfg: i32) -> Result<Vec<u8>> {
    blr_vorbis::pack::pack(input, cfg)
}

/// Compress an Ogg Opus stream with an explicit model configuration.
pub fn pack_opus(input: &[u8], cfg_id: u16) -> Result<Vec<u8>> {
    blr_opus::opus::pack::pack(input, cfg_id)
}

/// Compress an MP3 stream with an explicit `z` configuration.
///
/// `opt` must be one of [`MP3Z_LEVEL0`](blr_mp3::z::coef::MP3Z_LEVEL0),
/// [`MP3Z_LEVEL4`](blr_mp3::z::coef::MP3Z_LEVEL4),
/// [`MP3Z_LEVEL5`](blr_mp3::z::coef::MP3Z_LEVEL5),
/// [`MP3Z_LEVEL6`](blr_mp3::z::coef::MP3Z_LEVEL6) or
/// [`MP3Z_LEVEL7`](blr_mp3::z::coef::MP3Z_LEVEL7). If the compressed stream
/// is not smaller than the input, the archive stores the bytes unchanged.
pub fn pack_mp3(input: &[u8], opt: u32) -> Result<Vec<u8>> {
    let cfg = mp3_cfg(opt)?;
    let header = mp3::Header {
        engine: ENGINE_Z,
        cfg,
        original_size: input.len() as u64,
        crc32c: crc32c(0, input),
    };
    if input.is_empty() {
        return Ok(mp3::Header {
            engine: ENGINE_STORE,
            cfg: 0,
            ..header
        }
        .frame(input));
    }
    match blr_mp3::z::zcodec::pack(input, opt) {
        Some(z) if z.len() < input.len() => Ok(header.frame(&z)),
        _ => Ok(mp3::Header {
            engine: ENGINE_STORE,
            cfg: 0,
            ..header
        }
        .frame(input)),
    }
}

/// Compress an MP3 stream with a walker engine.
///
/// `WalkEngine::Direct` selects the direct context-mixing coder;
/// `WalkEngine::Sym0` and `WalkEngine::Sym1` select the symbolic coder
/// without and with sign modeling. If the compressed stream is not smaller
/// than the input, the archive stores the bytes unchanged.
pub fn pack_mp3_walk(input: &[u8], engine: blr_mp3::walk::WalkEngine) -> Result<Vec<u8>> {
    let (eng, cfg) = match engine {
        blr_mp3::walk::WalkEngine::Direct => (ENGINE_WALK, 0),
        blr_mp3::walk::WalkEngine::Sym0 => (ENGINE_SYM, 5),
        blr_mp3::walk::WalkEngine::Sym1 => (ENGINE_SYM, 45),
    };
    let header = mp3::Header {
        engine: eng,
        cfg,
        original_size: input.len() as u64,
        crc32c: crc32c(0, input),
    };
    match blr_mp3::walk::pack(input, engine) {
        Some(p) if p.len() < input.len() => Ok(header.frame(&p)),
        _ => Ok(mp3::Header {
            engine: ENGINE_STORE,
            cfg: 0,
            ..header
        }
        .frame(input)),
    }
}

/// Compress an MP3 stream with the symbolic `choose` strategy.
///
/// This reproduces the reference level-2 configuration: the signed symbolic
/// model is tried first, then the unsigned model for inputs up to 64 KiB; the
/// smaller archive wins.
pub fn pack_mp3_choose(input: &[u8]) -> Result<Vec<u8>> {
    let best = pack_mp3_walk(input, blr_mp3::walk::WalkEngine::Sym1)?;
    if input.len() > 64 * 1024 {
        return Ok(best);
    }
    let alt = pack_mp3_walk(input, blr_mp3::walk::WalkEngine::Sym0)?;
    Ok(if alt.len() < best.len() { alt } else { best })
}

/// Compress an MP3 stream at a reference effort level (`1..=20`).
///
/// Levels 1 and 2 use the symbolic coders, level 3 uses the level-7 `z`
/// model, and higher levels map to the remaining `z` models exactly like
/// `mp3_level_cfg` in the C implementation.
pub fn pack_mp3_level(input: &[u8], level: u8) -> Result<Vec<u8>> {
    use blr_mp3::z::coef::{MP3Z_LEVEL0, MP3Z_LEVEL4, MP3Z_LEVEL5, MP3Z_LEVEL6, MP3Z_LEVEL7};
    match level {
        1 => pack_mp3_walk(input, blr_mp3::walk::WalkEngine::Sym0),
        2 => pack_mp3_choose(input),
        3 => pack_mp3(input, MP3Z_LEVEL7),
        4..=9 => pack_mp3(input, MP3Z_LEVEL0),
        10..=13 => pack_mp3(input, MP3Z_LEVEL4),
        14..=16 => pack_mp3(input, MP3Z_LEVEL5),
        17..=20 => pack_mp3(input, MP3Z_LEVEL6),
        _ => Err(Error::Unsupported("MP3 effort level")),
    }
}

/// Map a public `z` option mask to the archive configuration byte.
fn mp3_cfg(opt: u32) -> Result<u8> {
    use blr_mp3::z::coef::{MP3Z_LEVEL0, MP3Z_LEVEL4, MP3Z_LEVEL5, MP3Z_LEVEL6, MP3Z_LEVEL7};
    match opt {
        MP3Z_LEVEL0 => Ok(40),
        MP3Z_LEVEL4 => Ok(41),
        MP3Z_LEVEL5 => Ok(42),
        MP3Z_LEVEL6 => Ok(43),
        MP3Z_LEVEL7 => Ok(44),
        _ => Err(Error::Unsupported("MP3 z configuration")),
    }
}

/// Inverse of [`mp3_cfg`].
fn mp3_opt(cfg: u8) -> Result<u32> {
    use blr_mp3::z::coef::{MP3Z_LEVEL0, MP3Z_LEVEL4, MP3Z_LEVEL5, MP3Z_LEVEL6, MP3Z_LEVEL7};
    match cfg {
        40 => Ok(MP3Z_LEVEL0),
        41 => Ok(MP3Z_LEVEL4),
        42 => Ok(MP3Z_LEVEL5),
        43 => Ok(MP3Z_LEVEL6),
        44 => Ok(MP3Z_LEVEL7),
        _ => Err(Error::Unsupported("MP3 z configuration")),
    }
}

/// Expand a `.blr` archive back to the original encoded stream.
///
/// Opus, MP3 and Vorbis archives are expanded.
pub fn unpack(archive: &[u8]) -> Result<Vec<u8>> {
    if archive.len() < 10 || &archive[..7] != b"BALROGG" {
        return Err(Error::NotAnArchive);
    }
    let flags = archive[8];
    if flags & blr_core::archive::FLAG_MP3 != 0 {
        return unpack_mp3(archive);
    }
    if flags & FLAG_OPUS != 0 {
        blr_opus::opus::unpack::unpack(archive)
    } else {
        let a = blr_core::archive::Archive::parse(archive)?;
        let out = blr_vorbis::unpack::unpack(archive)?;
        if out.len() as u64 != a.header.original_size {
            return Err(Error::Malformed("Vorbis decoded size mismatch"));
        }
        if crc32c(0, &out) != a.header.crc32c {
            return Err(Error::Malformed("Vorbis decoded CRC mismatch"));
        }
        Ok(out)
    }
}

/// Expand an MP3 `.blr` archive.
///
/// The embedded stream is verified against the header's original size and
/// CRC-32C checksum.
pub fn unpack_mp3(archive: &[u8]) -> Result<Vec<u8>> {
    let header = mp3::Header::parse(archive)?;
    let payload = &archive[mp3::HEADER_LEN..];
    let out = match header.engine {
        ENGINE_STORE => {
            if payload.len() as u64 != header.original_size {
                return Err(Error::Malformed("MP3 stored size mismatch"));
            }
            payload.to_vec()
        }
        ENGINE_Z => {
            let opt = mp3_opt(header.cfg)?;
            blr_mp3::z::zcodec::unpack(payload, opt).ok_or(Error::Malformed("MP3 z stream"))?
        }
        ENGINE_WALK => {
            if header.cfg != 0 {
                return Err(Error::Unsupported("MP3 walk configuration"));
            }
            blr_mp3::walk::unpack(
                payload,
                header.original_size as usize,
                blr_mp3::walk::WalkEngine::Direct,
            )
            .ok_or(Error::Malformed("MP3 walk stream"))?
        }
        ENGINE_SYM => {
            let engine = match header.cfg {
                5 => blr_mp3::walk::WalkEngine::Sym0,
                45 => blr_mp3::walk::WalkEngine::Sym1,
                _ => return Err(Error::Unsupported("MP3 symbolic configuration")),
            };
            blr_mp3::walk::unpack(payload, header.original_size as usize, engine)
                .ok_or(Error::Malformed("MP3 symbolic stream"))?
        }
        _ => return Err(Error::Unsupported("MP3 compression engine")),
    };
    if out.len() as u64 != header.original_size {
        return Err(Error::Malformed("MP3 decoded size mismatch"));
    }
    if crc32c(0, &out) != header.crc32c {
        return Err(Error::Malformed("MP3 decoded CRC mismatch"));
    }
    Ok(out)
}
