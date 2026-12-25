//! Lightweight profiling counters, enabled with `TAA_PROFILE`.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub static MDCT_NS: AtomicU64 = AtomicU64::new(0);
pub static PAYLOAD_NS: AtomicU64 = AtomicU64::new(0);
pub static ENCODE_CALLS: AtomicU64 = AtomicU64::new(0);
pub static FRAMES: AtomicU64 = AtomicU64::new(0);
pub static PSY_NS: AtomicU64 = AtomicU64::new(0);
pub static SHAPE_NS: AtomicU64 = AtomicU64::new(0);
pub static REPAIR_NS: AtomicU64 = AtomicU64::new(0);
pub static ENCODE_NS: AtomicU64 = AtomicU64::new(0);
pub static RANGE_NS: AtomicU64 = AtomicU64::new(0);
pub static MODE0: AtomicU64 = AtomicU64::new(0);
pub static MODE1: AtomicU64 = AtomicU64::new(0);
pub static MODE2: AtomicU64 = AtomicU64::new(0);
pub static REPAIR_CALLS: AtomicU64 = AtomicU64::new(0);
pub static REFINE_STEPS: AtomicU64 = AtomicU64::new(0);
pub static COMP_STEPS: AtomicU64 = AtomicU64::new(0);
pub static DECODE_FRAMES: AtomicU64 = AtomicU64::new(0);
pub static DECODE_RANGE_NS: AtomicU64 = AtomicU64::new(0);
pub static DECODE_DEQUANT_NS: AtomicU64 = AtomicU64::new(0);
pub static DECODE_IMDCT_NS: AtomicU64 = AtomicU64::new(0);
pub static DECODE_OVERLAP_NS: AtomicU64 = AtomicU64::new(0);
pub static DECODE_OUTPUT_NS: AtomicU64 = AtomicU64::new(0);
pub static COMP_ITERS: AtomicU64 = AtomicU64::new(0);
pub static MOVE_ITERS: AtomicU64 = AtomicU64::new(0);

pub fn enabled() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("TAA_PROFILE").is_some())
}

pub fn timer() -> Option<Instant> {
    enabled().then(Instant::now)
}

pub fn stop(counter: &AtomicU64, start: Option<Instant>) {
    if let Some(start) = start {
        counter.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

pub fn timed<T>(counter: &AtomicU64, function: impl FnOnce() -> T) -> T {
    let start = timer();
    let value = function();
    stop(counter, start);
    value
}

pub fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

pub fn reset() {
    for counter in [
        &MDCT_NS,
        &PAYLOAD_NS,
        &ENCODE_CALLS,
        &FRAMES,
        &PSY_NS,
        &SHAPE_NS,
        &REPAIR_NS,
        &ENCODE_NS,
        &RANGE_NS,
        &MODE0,
        &MODE1,
        &MODE2,
        &REPAIR_CALLS,
        &REFINE_STEPS,
        &COMP_STEPS,
        &DECODE_FRAMES,
        &DECODE_RANGE_NS,
        &DECODE_DEQUANT_NS,
        &DECODE_IMDCT_NS,
        &DECODE_OVERLAP_NS,
        &DECODE_OUTPUT_NS,
        &COMP_ITERS,
        &MOVE_ITERS,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
}

pub fn dump_decode() {
    if !enabled() {
        return;
    }
    let frames = DECODE_FRAMES.load(Ordering::Relaxed).max(1);
    let ms = |value: u64| value as f64 / 1e6;
    eprintln!(
        "decode: frames={frames} range={:.1} ms dequant={:.1} ms imdct={:.1} ms overlap={:.1} ms output={:.1} ms",
        ms(DECODE_RANGE_NS.load(Ordering::Relaxed)),
        ms(DECODE_DEQUANT_NS.load(Ordering::Relaxed)),
        ms(DECODE_IMDCT_NS.load(Ordering::Relaxed)),
        ms(DECODE_OVERLAP_NS.load(Ordering::Relaxed)),
        ms(DECODE_OUTPUT_NS.load(Ordering::Relaxed)),
    );
}

pub fn dump() {
    if !enabled() {
        return;
    }
    let frames = FRAMES.load(Ordering::Relaxed).max(1);
    let ms = |value: u64| value as f64 / 1e6;
    eprintln!(
        "profile: frames={frames} mdct={:.1} ms payload={:.1} ms calls={} ({:.1}/frame) repairs={} ({:.1}/frame) refine={} comp={} comp_iter={} ({:.1}/frame) move_iter={} ({:.1}/frame)",
        ms(MDCT_NS.load(Ordering::Relaxed)),
        ms(PAYLOAD_NS.load(Ordering::Relaxed)),
        ENCODE_CALLS.load(Ordering::Relaxed),
        ENCODE_CALLS.load(Ordering::Relaxed) as f64 / frames as f64,
        REPAIR_CALLS.load(Ordering::Relaxed),
        REPAIR_CALLS.load(Ordering::Relaxed) as f64 / frames as f64,
        REFINE_STEPS.load(Ordering::Relaxed),
        COMP_STEPS.load(Ordering::Relaxed),
        COMP_ITERS.load(Ordering::Relaxed),
        COMP_ITERS.load(Ordering::Relaxed) as f64 / frames as f64,
        MOVE_ITERS.load(Ordering::Relaxed),
        MOVE_ITERS.load(Ordering::Relaxed) as f64 / frames as f64,
    );
    eprintln!(
        "profile: psy={:.1} ms shape={:.1} ms repair={:.1} ms encode={:.1} ms range={:.1} ms modes={}/{}/{}",
        ms(PSY_NS.load(Ordering::Relaxed)),
        ms(SHAPE_NS.load(Ordering::Relaxed)),
        ms(REPAIR_NS.load(Ordering::Relaxed)),
        ms(ENCODE_NS.load(Ordering::Relaxed)),
        ms(RANGE_NS.load(Ordering::Relaxed)),
        MODE0.load(Ordering::Relaxed),
        MODE1.load(Ordering::Relaxed),
        MODE2.load(Ordering::Relaxed),
    );
}
