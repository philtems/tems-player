//! Entropy coding: binary range coder and probability model.
//!
//! * [`range`] implements Annex C (normative range coder).
//! * [`model`] implements Annex B (probability model).

pub mod model;
pub mod pvq;
pub mod range;

pub use model::{
    band_class, decode_mono_long_frame, decode_mono_long_frame_light, decode_mono_long_frame_mode,
    decode_mono_short_frame, decode_mono_short_frame_mode, decode_ps_long_frame,
    decode_stereo_long_frame, decode_stereo_long_frame_light, decode_stereo_long_frame_mode,
    decode_stereo_short_frame, decode_stereo_short_frame_mode, encode_mono_long_frame,
    encode_mono_long_frame_light, encode_mono_long_frame_mode, encode_mono_short_frame,
    encode_mono_short_frame_mode, encode_ps_long_frame, encode_stereo_long_frame,
    encode_stereo_long_frame_light, encode_stereo_long_frame_mode, encode_stereo_short_frame,
    encode_stereo_short_frame_mode, ChannelData, ModelError, MonoLongFrame, MonoShortFrame,
    ProbTables, PsLongFrame, ShortChannel, StereoLongFrame, StereoShortFrame, WindowData,
    BANDS_LONG, BANDS_SHORT, INTENSITY_SCALE_MAX, INTENSITY_SCALE_MIN, PNS_ENERGY_BITS,
    PNS_ENERGY_MAX, SHORT_WINDOWS,
};
pub use range::{Prob, RangeDecoder, RangeEncoder, PROB_INIT};
