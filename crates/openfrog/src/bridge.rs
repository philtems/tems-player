//! Pure-Rust bridge between the safe crate API and the ported codec core.
//!
//! The codec core in `codec.rs` is a mechanical Rust port of the
//! reference decoder/predictor implementation (unsafe pointer-style code,
//! with no C code or C build step).  This module gives it the small,
//! panic-safe interface used by the rest of the crate.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::codec;

#[repr(C)]
pub(crate) struct OfrInfoC {
    pub channels: u32,
    pub samplerate: u32,
    pub bitspersample: u32,
    pub bitrate: u32,
    pub version: u32,
    pub no_points: i64,
    pub original_size: i64,
    pub compressed_size: i64,
    pub length_ms: i64,
    pub method: *const c_char,
    pub speedup: *const c_char,
    pub sample_type: *const c_char,
    pub channel_config: *const c_char,
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

fn catch_codec<T>(f: impl FnOnce() -> T) -> std::result::Result<T, ()> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| ())
}

fn alloc_zeroed(size: usize) -> *mut c_void {
    let p = unsafe { malloc(size) };
    if !p.is_null() {
        unsafe { std::ptr::write_bytes(p as *mut u8, 0, size) };
    }
    p
}

pub(crate) fn ofr_instance_new() -> *mut c_void {
    match catch_codec(|| unsafe { codec::OptimFROG_createInstance() }) {
        Ok(p) => p as *mut c_void,
        Err(()) => std::ptr::null_mut(),
    }
}

pub(crate) fn ofr_instance_free(inst: *mut c_void) {
    if !inst.is_null() {
        let _ = catch_codec(|| unsafe {
            codec::OptimFROG_destroyInstance(inst as isize as i64)
        });
    }
}

pub(crate) fn ofr_open_file(inst: *mut c_void, path: *const c_char, read_tags: c_int) -> c_int {
    match catch_codec(|| unsafe {
        codec::OptimFROG_open(
            inst as isize as i64,
            path,
            read_tags as c_char,
        ) as c_int
    }) {
        Ok(v) => v,
        Err(()) => 0,
    }
}

pub(crate) fn ofr_close_file(inst: *mut c_void) -> c_int {
    match catch_codec(|| unsafe {
        codec::OptimFROG_close_0(inst as isize as i64) as c_int
    }) {
        Ok(v) => v,
        Err(()) => 0,
    }
}

pub(crate) fn ofr_get_info_value(inst: *mut c_void) -> Option<OfrInfoC> {
    let mut raw = [0u8; 128];
    let ok = match catch_codec(|| unsafe {
        codec::OptimFROG_getInfo_0(
            inst as isize as i64,
            raw.as_mut_ptr() as isize as i64,
        ) as c_int
    }) {
        Ok(v) => v,
        Err(()) => 0,
    };
    if ok == 0 {
        return None;
    }
    unsafe {
        let rd = |off: usize| -> *const u8 { raw.as_ptr().add(off) };
        let ru32 = |off: usize| -> u32 { std::ptr::read_unaligned(rd(off) as *const u32) };
        let ri64 = |off: usize| -> i64 { std::ptr::read_unaligned(rd(off) as *const i64) };
        let rptr = |off: usize| -> *const c_char {
            std::ptr::read_unaligned(rd(off) as *const *const c_char)
        };
        Some(OfrInfoC {
            channels: ru32(0),
            samplerate: ru32(4),
            bitspersample: ru32(8),
            bitrate: ru32(12),
            version: ru32(16),
            no_points: ri64(36),
            original_size: ri64(44),
            compressed_size: ri64(52),
            length_ms: ri64(60),
            method: rptr(20),
            speedup: rptr(28),
            sample_type: rptr(68),
            channel_config: rptr(76),
        })
    }
}

pub(crate) fn cstr_to_string(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

pub(crate) fn ofr_read_points(
    inst: *mut c_void,
    data: *mut c_void,
    points: c_uint,
    max16: c_int,
) -> i32 {
    match catch_codec(|| unsafe {
        codec::OptimFROG_read(
            inst as isize as i64,
            data as isize as i64,
            points as c_int,
            max16 as c_char,
        ) as i32
    }) {
        Ok(v) => v,
        Err(()) => -1,
    }
}

pub(crate) fn ofr_read_head_data(inst: *mut c_void, data: *mut c_void, max_size: c_uint) -> i32 {
    match catch_codec(|| unsafe {
        codec::OptimFROG_readHead(
            inst as isize as i64,
            data as isize as i64,
            max_size,
        ) as i32
    }) {
        Ok(v) => v,
        Err(()) => -1,
    }
}

pub(crate) fn ofr_read_tail_data(inst: *mut c_void, data: *mut c_void, max_size: c_uint) -> i32 {
    match catch_codec(|| unsafe {
        codec::OptimFROG_readTail_0(
            inst as isize as i64,
            data as isize as i64,
            max_size,
        ) as i32
    }) {
        Ok(v) => v,
        Err(()) => -1,
    }
}

pub(crate) fn ofr_seekable_fn(inst: *mut c_void) -> c_int {
    match catch_codec(|| unsafe {
        codec::OptimFROG_seekable(inst as isize as i64) as c_int
    }) {
        Ok(v) => v,
        Err(()) => 0,
    }
}

pub(crate) fn ofr_get_pos_fn(inst: *mut c_void) -> i64 {
    match catch_codec(|| unsafe {
        codec::OptimFROG_getPos(inst as isize as i64) as i64
    }) {
        Ok(v) => v,
        Err(()) => 0,
    }
}

pub(crate) fn ofr_recoverable_fn(inst: *mut c_void) -> c_int {
    match catch_codec(|| unsafe {
        codec::OptimFROG_recoverableErrors(inst as isize as i64) as c_int
    }) {
        Ok(v) => v,
        Err(()) => 0,
    }
}

pub(crate) fn ofr_seek_point_fn(inst: *mut c_void, point: i64) -> c_int {
    match catch_codec(|| unsafe {
        codec::OptimFROG_seekPoint_0(
            inst as isize as i64,
            point as i64,
        ) as c_int
    }) {
        Ok(v) => v,
        Err(()) => 0,
    }
}

pub(crate) fn ofr_seek_time_fn(inst: *mut c_void, ms: i64) -> c_int {
    match catch_codec(|| unsafe {
        codec::OptimFROG_seekTime_0(inst as isize as i64, ms as c_int) as c_int
    }) {
        Ok(v) => v,
        Err(()) => 0,
    }
}

/* ------------------------------------------------------------------------- */
/* Filter 1 predictor bridge                                                 */
/* ------------------------------------------------------------------------- */

pub(crate) fn ofr_pred_alloc(channels: c_int) -> *mut c_void {
    let size = if channels == 1 { 273552 } else { 416960 };
    alloc_zeroed(size)
}

pub(crate) fn ofr_pred_free(p: *mut c_void) {
    if !p.is_null() {
        unsafe { free(p) };
    }
}

pub(crate) fn ofr_pred_init_mono(mem: *mut c_void, p3: c_int, p2: c_int, alpha: f64) {
    unsafe {
        codec::sub_18D90(
            (mem as *mut u8).add(16) as isize as i64,
            p3 as c_uint,
            p2,
            alpha,
        );
    }
}

pub(crate) fn ofr_pred_predict_mono(mem: *mut c_void) -> c_int {
    unsafe {
        codec::ofr_cvtsd2si32(codec::sub_18CC0(
            (mem as *mut u8).add(16) as isize as i64,
        ))
    }
}

pub(crate) fn ofr_pred_update_mono(mem: *mut c_void, sample: f64) {
    unsafe {
        codec::sub_19130((mem as *mut u8).add(16) as *mut c_uint, sample);
    }
}

pub(crate) fn ofr_pred_init_stereo(
    mem: *mut c_void,
    p3: c_int,
    diff: c_int,
    p2: c_int,
    alpha: f64,
) {
    unsafe {
        codec::sub_18780(
            (mem as *mut u8).add(16) as isize as i64,
            p3,
            diff as c_uint,
            p2,
            alpha,
        );
    }
}

pub(crate) fn ofr_pred_predict_left(mem: *mut c_void) -> c_int {
    unsafe {
        codec::ofr_cvtsd2si32(codec::sub_17120(
            (mem as *mut u8).add(16) as isize as i64,
        ))
    }
}

pub(crate) fn ofr_pred_predict_right(mem: *mut c_void) -> c_int {
    unsafe {
        codec::ofr_cvtsd2si32(codec::sub_171C0(
            (mem as *mut u8).add(16) as isize as i64,
        ))
    }
}

pub(crate) fn ofr_pred_update_left(mem: *mut c_void, sample: f64) {
    unsafe {
        codec::sub_18800((mem as *mut u8).add(16) as *mut c_uint, sample);
    }
}

pub(crate) fn ofr_pred_update_right(mem: *mut c_void, sample: f64) {
    unsafe {
        codec::sub_18A60((mem as *mut u8).add(16) as isize as i64, sample);
    }
}

/* ------------------------------------------------------------------------- */
/* Filter 2 predictor bridge                                                 */
/* ------------------------------------------------------------------------- */

unsafe fn write_i32_at(p: *mut u8, off: usize, v: i32) {
    std::ptr::write_unaligned(p.add(off) as *mut i32, v);
}

unsafe fn write_f64_at(p: *mut u8, off: usize, v: f64) {
    std::ptr::write_unaligned(p.add(off) as *mut f64, v);
}

fn filter2_m128(sample: f64) -> codec::__m128 {
    let mut v: codec::__m128 = unsafe { std::mem::zeroed() };
    unsafe { v.m128d_f64[0] = sample; }
    v
}

pub(crate) fn ofr_filter2_alloc(channels: c_int) -> *mut c_void {
    let size = if channels == 1 { 2888 } else { 5624 };
    let p = alloc_zeroed(size);
    if !p.is_null() {
        unsafe {
            if channels == 1 {
                codec::sub_F400(p as *mut codec::_QWORD);
            } else {
                codec::sub_F4A0(p as *mut codec::_QWORD);
            }
        }
    }
    p
}

pub(crate) fn ofr_filter2_free(p: *mut c_void) {
    if !p.is_null() {
        unsafe { free(p) };
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ofr_filter2_init_mono(
    mem: *mut c_void,
    min: c_int,
    max: c_int,
    bit_width: c_int,
    stages: c_int,
    base_rate: c_int,
    p1: c_int,
    p3val: c_int,
    p4val: c_int,
    orders: *const c_int,
    rates: *const c_int,
) {
    let p = mem as *mut u8;
    unsafe {
        write_i32_at(p, 2600, min);
        write_i32_at(p, 2604, max);
        write_i32_at(p, 2608, 32 - bit_width);
        let mut max_abs = (min as f64).abs();
        let m = (max as f64).abs();
        if m > max_abs {
            max_abs = m;
        }
        if max_abs < 1.0 {
            max_abs = 1.0;
        }
        write_f64_at(p, 2856, base_rate as f64 / 1024.0);
        write_i32_at(p, 2864, stages);
        write_i32_at(p, 2868, p1);
        write_i32_at(p, 2872, p3val);
        write_i32_at(p, 2876, p4val);
        for i in 0..stages as usize {
            write_f64_at(p, 2648 + 8 * i, (*rates.add(i)) as f64 / 1000.0);
            write_f64_at(p, 2720 + 8 * i, max_abs);
            write_i32_at(p, 2788 + 4 * i, *orders.add(i));
            write_i32_at(p, 2824 + 4 * i, 0);
        }
        codec::sub_13910(
            p.add(8) as isize as i64,
            p.add(2640) as isize as i64,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ofr_filter2_init_stereo(
    mem: *mut c_void,
    min: c_int,
    max: c_int,
    bit_width: c_int,
    stages: c_int,
    base_rate: c_int,
    p1: c_int,
    p3val: c_int,
    p4val: c_int,
    orders1: *const c_int,
    orders2: *const c_int,
    rates: *const c_int,
) {
    let p = mem as *mut u8;
    unsafe {
        write_i32_at(p, 5328, min);
        write_i32_at(p, 5332, max);
        write_i32_at(p, 5336, min);
        write_i32_at(p, 5340, max);
        write_i32_at(p, 5344, 32 - bit_width);
        let mut max_abs = (min as f64).abs();
        let m = (max as f64).abs();
        if m > max_abs {
            max_abs = m;
        }
        if max_abs < 1.0 {
            max_abs = 1.0;
        }
        write_f64_at(p, 5592, base_rate as f64 / 1024.0);
        write_i32_at(p, 5600, stages);
        write_i32_at(p, 5604, p1);
        write_i32_at(p, 5608, p3val);
        write_i32_at(p, 5612, p4val);
        for i in 0..stages as usize {
            write_f64_at(p, 5384 + 8 * i, (*rates.add(i)) as f64 / 1000.0);
            write_f64_at(p, 5456 + 8 * i, max_abs);
            write_i32_at(p, 5524 + 4 * i, *orders1.add(i));
            write_i32_at(p, 5560 + 4 * i, *orders2.add(i));
        }
        codec::sub_13A00(
            p.add(8) as isize as i64,
            p.add(5376) as isize as i64,
        );
    }
}

pub(crate) fn ofr_filter2_predict_mono(p: *mut c_void) -> c_int {
    unsafe {
        codec::sub_131E0((p as *mut u8).add(8) as isize as i64) as c_int
    }
}

pub(crate) fn ofr_filter2_update_mono(p: *mut c_void, sample: f64) {
    unsafe {
        codec::sub_13300(
            (p as *mut u8).add(8) as isize as i64,
            filter2_m128(sample),
        );
    }
}

pub(crate) fn ofr_filter2_predict_left(p: *mut c_void) -> c_int {
    unsafe {
        codec::sub_134C0((p as *mut u8).add(8) as isize as i64) as c_int
    }
}

pub(crate) fn ofr_filter2_update_left(p: *mut c_void, sample: f64) {
    unsafe {
        codec::sub_135E0(
            (p as *mut u8).add(8) as isize as i64,
            filter2_m128(sample),
        );
    }
}

pub(crate) fn ofr_filter2_predict_right(p: *mut c_void) -> c_int {
    unsafe {
        codec::sub_136E0((p as *mut u8).add(8) as isize as i64) as c_int
    }
}

pub(crate) fn ofr_filter2_update_right(p: *mut c_void, sample: f64) {
    unsafe {
        codec::sub_13810(
            (p as *mut u8).add(8) as isize as i64,
            filter2_m128(sample),
        );
    }
}
