// SPDX-License-Identifier: GPL-3.0-only

//! Opus packet glue.

pub mod dec;
pub mod packet;

pub use dec::OpusDecoder;
pub use packet::*;

pub mod pack;
pub mod unpack;
