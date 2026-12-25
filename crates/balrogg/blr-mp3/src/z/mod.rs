// SPDX-License-Identifier: GPL-3.0-only

//! The MP3 `z` fallback engine.
//!
//! Mirrors the unity build in `src/mp3/z.c`.  The range coder, rate tables,
//! bit buffers, Huffman/spectrum coder, coefficient context model, the
//! MPEG-1/LSF scalefactor models, raw side information, the adaptive
//! header/side model, part2/3 lengths, the complete frame orchestration,
//! raw main-data coding, the sliding-window frame reader, the direct frame
//! writer and the `.z` container are ported.
//!
//! [`zcodec::pack`] and [`zcodec::unpack`] reproduce the C codec's stream
//! byte for byte for every bundled MP3 (MPEG-1, LSF, free-format, CRC, VBR
//! and tagged streams), including ancillary and padding bits.

pub mod bits;
pub mod coef;
pub mod frame;
pub mod huff;
pub mod hufftab;
pub mod maindata;
pub mod mix;
pub mod model;
pub mod part23;
pub mod rates;
pub mod rc;
pub mod scf;
pub mod side;
pub mod sideinfo;
pub mod tables;
pub mod zcodec;
pub mod zreader;
pub mod zwriter;
