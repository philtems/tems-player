#![forbid(unsafe_code)]
use std::ffi::{c_void, CString};
use std::path::Path;

fn path_to_cstring(path: &Path) -> Result<CString> {
    let bytes = {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            path.as_os_str().as_bytes().to_vec()
        }
        #[cfg(not(unix))]
        {
            path.to_string_lossy().into_owned().into_bytes()
        }
    };
    CString::new(bytes)
        .map_err(|_| Error::InvalidData("path contains an interior NUL byte".into()))
}

use crate::error::{Error, Result};
use crate::bridge;
use crate::format::StreamInfo;

/// Streaming decoder for OptimFROG (OFR/OFS) files.
pub struct Decoder {
    inst: *mut c_void,
    info: StreamInfo,
}

impl Decoder {
    /// Open an OptimFROG file from a filesystem path.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        Self::open_internal(path.as_ref(), false)
    }

    /// Open an OptimFROG file and also ask the native decoder to parse tags.
    pub fn open_with_tags<P: AsRef<Path>>(path: P) -> Result<Self> {
        Self::open_internal(path.as_ref(), true)
    }

    fn open_internal(path: &Path, read_tags: bool) -> Result<Self> {
        let cpath = path_to_cstring(path)?;
        let inst = bridge::ofr_instance_new();
        if inst.is_null() {
            return Err(Error::Decode("could not create decoder instance".into()));
        }
        let ok = bridge::ofr_open_file(inst, cpath.as_ptr(), read_tags as i32);
        if ok == 0 {
            bridge::ofr_instance_free(inst);
            return Err(Error::Decode(format!(
                "could not open OptimFROG file: {}",
                path.display()
            )));
        }
        let info = match read_info(inst) {
            Ok(i) => i,
            Err(e) => {
                bridge::ofr_close_file(inst);
                bridge::ofr_instance_free(inst);
                return Err(e);
            }
        };
        Ok(Self { inst, info })
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// True if the underlying stream supports seeking.
    pub fn is_seekable(&self) -> bool {
        bridge::ofr_seekable_fn(self.inst) != 0
    }

    /// Current decoding position in points (frames).
    pub fn position(&self) -> u64 {
        let p = bridge::ofr_get_pos_fn(self.inst);
        if p < 0 { 0 } else { p as u64 }
    }

    /// Number of points (frames) decoded so far; alias for [`position`].
    pub fn get_pos(&self) -> u64 {
        self.position()
    }

    /// Whether recoverable errors were encountered while decoding.
    pub fn had_recoverable_errors(&self) -> bool {
        bridge::ofr_recoverable_fn(self.inst) != 0
    }

    pub fn seek_point(&mut self, point: u64) -> Result<()> {
        let ok = bridge::ofr_seek_point_fn(self.inst, point as i64);
        if ok != 0 {
            Ok(())
        } else {
            Err(Error::Decode(format!("could not seek to point {point}")))
        }
    }

    pub fn seek_time_ms(&mut self, milliseconds: u64) -> Result<()> {
        let ok = bridge::ofr_seek_time_fn(self.inst, milliseconds as i64);
        if ok != 0 {
            Ok(())
        } else {
            Err(Error::Decode(format!(
                "could not seek to time {milliseconds} ms"
            )))
        }
    }

    pub fn seek_time(&mut self, seconds: f64) -> Result<()> {
        if seconds < 0.0 || !seconds.is_finite() {
            return Err(Error::InvalidData("invalid seek time".into()));
        }
        self.seek_point((seconds * self.info.sample_rate as f64).round() as u64)
    }

    /// Read the stored original file header bytes.
    pub fn read_head(&self) -> Result<Vec<u8>> {
        let size = bridge::ofr_read_head_data(self.inst, std::ptr::null_mut(), 0);
        if size < 0 {
            return Err(Error::Decode("could not read header size".into()));
        }
        if size == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; size as usize];
        let n = bridge::ofr_read_head_data(
            self.inst,
            buf.as_mut_ptr() as *mut c_void,
            size as u32,
        );
        if n < 0 {
            return Err(Error::Decode("could not read header".into()));
        }
        buf.truncate(n as usize);
        Ok(buf)
    }

    /// Read the stored original file trailing/footer bytes.
    pub fn read_tail(&self) -> Result<Vec<u8>> {
        let size = bridge::ofr_read_tail_data(self.inst, std::ptr::null_mut(), 0);
        if size < 0 {
            return Err(Error::Decode("could not read tail size".into()));
        }
        if size == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; size as usize];
        let n = bridge::ofr_read_tail_data(
            self.inst,
            buf.as_mut_ptr() as *mut c_void,
            size as u32,
        );
        if n < 0 {
            return Err(Error::Decode("could not read tail".into()));
        }
        buf.truncate(n as usize);
        Ok(buf)
    }

    /// Head bytes. Alias for [`read_head`].
    pub fn head(&self) -> Result<Vec<u8>> {
        self.read_head()
    }

    /// Tail bytes. Alias for [`read_tail`].
    pub fn tail(&self) -> Result<Vec<u8>> {
        self.read_tail()
    }

    fn output_bytes_per_sample(&self, max16bit: bool) -> usize {
        if max16bit && self.info.bits_per_sample > 16 {
            2
        } else {
            (self.info.bits_per_sample / 8) as usize
        }
    }

    /// Decode up to `points` points (one sample per channel) from the stream.
    ///
    /// The returned bytes are in the original packed PCM format (interleaved).
    pub fn read_points(&mut self, points: u32, max16bit: bool) -> Result<Vec<u8>> {
        if points == 0 {
            return Ok(Vec::new());
        }
        let bps = self.output_bytes_per_sample(max16bit);
        let frame = bps * self.info.channels as usize;
        let cap = points as usize * frame;
        let mut buf = vec![0u8; cap];
        let n = bridge::ofr_read_points(
            self.inst,
            buf.as_mut_ptr() as *mut c_void,
            points,
            max16bit as i32,
        );
        if n < 0 {
            return Err(Error::Decode("decoder failed while reading samples".into()));
        }
        buf.truncate(n as usize * frame);
        Ok(buf)
    }

    /// Decode up to `points` points and append them into `dest`.
    pub fn read_into(&mut self, dest: &mut Vec<u8>, points: u32, max16bit: bool) -> Result<usize> {
        let data = self.read_points(points, max16bit)?;
        let frame = (if max16bit && self.info.bits_per_sample > 16 {
            2
        } else {
            (self.info.bits_per_sample / 8) as usize
        }) * self.info.channels as usize;
        let pts = data.len() / frame;
        dest.extend_from_slice(&data);
        Ok(pts)
    }

    /// Decode all remaining points and return them as packed little-endian PCM.
    pub fn read_all(&mut self, max16bit: bool) -> Result<Vec<u8>> {
        let frame = self.output_bytes_per_sample(max16bit) * self.info.channels as usize;
        let expected = self.info.no_points.saturating_mul(frame as u64);
        let mut out = Vec::with_capacity(expected as usize);
        let chunk_points = (65536 / frame.max(1)).max(1) as u32;
        loop {
            let data = self.read_points(chunk_points, max16bit)?;
            if data.is_empty() {
                break;
            }
            out.extend_from_slice(&data);
            if out.len() >= expected as usize && expected > 0 {
                break;
            }
        }
        Ok(out)
    }

    /// Decode all remaining points; alias for [`read_all`].
    pub fn read_all_pcm(&mut self, max16bit: bool) -> Result<Vec<u8>> {
        self.read_all(max16bit)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        bridge::ofr_close_file(self.inst);
        bridge::ofr_instance_free(self.inst);
    }
}

fn read_info(inst: *mut c_void) -> Result<StreamInfo> {
    let raw = bridge::ofr_get_info_value(inst)
        .ok_or_else(|| Error::Decode("could not read stream information".into()))?;
    let version = raw.version;
    let encoder_version = if version >= 4500 {
        let s = version.to_string();
        if s.len() >= 4 {
            format!("{}.{}", &s[..1], &s[1..])
        } else {
            s
        }
    } else {
        String::new()
    };
    Ok(StreamInfo {
        channels: raw.channels,
        sample_rate: raw.samplerate,
        bits_per_sample: raw.bitspersample,
        bitrate: raw.bitrate,
        version,
        encoder_version,
        method: bridge::cstr_to_string(raw.method),
        speedup: bridge::cstr_to_string(raw.speedup),
        no_points: raw.no_points.max(0) as u64,
        original_size: raw.original_size.max(0) as u64,
        compressed_size: raw.compressed_size.max(0) as u64,
        length_ms: raw.length_ms.max(0) as u64,
        sample_type: bridge::cstr_to_string(raw.sample_type),
        channel_config: bridge::cstr_to_string(raw.channel_config),
    })
}

/// Decode an entire OptimFROG file to raw PCM, returning its metadata too.
pub fn decode_file_to_pcm<P: AsRef<Path>>(path: P) -> Result<(StreamInfo, Vec<u8>)> {
    let mut dec = Decoder::open(path)?;
    let info = dec.info().clone();
    let pcm = dec.read_all(false)?;
    Ok((info, pcm))
}
