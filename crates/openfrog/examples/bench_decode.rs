//! Reproducible decoder benchmark for openfrog.
//!
//! Usage:
//!   cargo run --release --example bench_decode -- [OPTIONS]
//!
//! Options:
//!   --dir <PATH>       Directory containing OFR files (default: /tmp/opencode/ofr_test)
//!   --prefix <STR>     Filename prefix filter (default: m_)
//!   --iters <N>        Timed iterations per file (default: 5)
//!   --warmup <N>       Warm-up iterations per file (default: 1)
//!   --csv              Emit CSV instead of an aligned table
//!   --help             Show this help
//!
//! The benchmark measures four phases separately: open, decode (`read_all`),
//! drop, and total. PCM checksums are computed outside the timed section and
//! checked for determinism between iterations.

use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use openfrog::Decoder;

struct Opts {
    dir: PathBuf,
    prefix: String,
    iters: usize,
    warmup: usize,
    csv: bool,
}

fn usage() -> &'static str {
    "usage: bench_decode [--dir PATH] [--prefix STR] [--iters N] [--warmup N] [--csv]"
}

fn parse_args() -> Result<Opts, String> {
    let mut opts = Opts {
        dir: PathBuf::from("/tmp/opencode/ofr_test"),
        prefix: "m_".to_string(),
        iters: 5,
        warmup: 1,
        csv: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{}", usage());
                std::process::exit(0);
            }
            "--dir" => {
                opts.dir = PathBuf::from(args.next().ok_or("--dir requires a path")?);
            }
            "--prefix" => {
                opts.prefix = args.next().ok_or("--prefix requires a value")?;
            }
            "--iters" => {
                let value = args.next().ok_or("--iters requires a number")?;
                opts.iters = value
                    .parse()
                    .map_err(|_| format!("invalid --iters value: {value}"))?;
                if opts.iters == 0 {
                    return Err("--iters must be >= 1".into());
                }
            }
            "--warmup" => {
                let value = args.next().ok_or("--warmup requires a number")?;
                opts.warmup = value
                    .parse()
                    .map_err(|_| format!("invalid --warmup value: {value}"))?;
            }
            "--csv" => opts.csv = true,
            other => return Err(format!("unknown argument: {other}\n{}", usage())),
        }
    }
    Ok(opts)
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

fn checksum(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

struct IterSample {
    open_ms: f64,
    decode_ms: f64,
    drop_ms: f64,
    total_ms: f64,
}

fn timed_iter(path: &Path) -> Result<(IterSample, openfrog::StreamInfo, usize, u64), String> {
    let t0 = Instant::now();
    let t_open = Instant::now();
    let mut dec = Decoder::open(path).map_err(|e| format!("open failed: {e}"))?;
    let open = t_open.elapsed().as_secs_f64() * 1000.0;
    let info = dec.info().clone();

    let t_decode = Instant::now();
    let pcm = dec
        .read_all(false)
        .map_err(|e| format!("decode failed: {e}"))?;
    let decode = t_decode.elapsed().as_secs_f64() * 1000.0;

    let t_drop = Instant::now();
    drop(dec);
    let drop_ms = t_drop.elapsed().as_secs_f64() * 1000.0;
    let total = t0.elapsed().as_secs_f64() * 1000.0;

    // Keep the decoded data observable and validate its size/checksum outside
    // the timed region.
    black_box(pcm.as_ptr());
    let expected = info.no_points.saturating_mul(info.frame_bytes() as u64);
    if expected != 0 && pcm.len() as u64 != expected {
        return Err(format!(
            "decoded size mismatch: got {} bytes, expected {}",
            pcm.len(),
            expected
        ));
    }
    let sum = checksum(&pcm);
    Ok((
        IterSample {
            open_ms: open,
            decode_ms: decode,
            drop_ms,
            total_ms: total,
        },
        info,
        pcm.len(),
        sum,
    ))
}

#[derive(Default)]
struct Row {
    file: String,
    frames: u64,
    channels: u32,
    sample_type: String,
    compressed: u64,
    pcm_bytes: usize,
    open_ms: f64,
    decode_ms: f64,
    drop_ms: f64,
    total_ms: f64,
    decode_mbps: f64,
    total_mbps: f64,
    checksum: u64,
}

fn run_file(path: &Path, opts: &Opts) -> Result<Row, String> {
    let compressed = fs::metadata(path).map_err(|e| format!("metadata: {e}"))?.len();

    let mut reference_sum = None;
    for _ in 0..opts.warmup {
        let (_, _, _, sum) = timed_iter(path)?;
        if let Some(prev) = reference_sum {
            if prev != sum {
                return Err(format!("non-deterministic output checksum during warmup: {prev:#x} != {sum:#x}"));
            }
        }
        reference_sum = Some(sum);
    }

    let mut open_times = Vec::with_capacity(opts.iters);
    let mut decode_times = Vec::with_capacity(opts.iters);
    let mut drop_times = Vec::with_capacity(opts.iters);
    let mut total_times = Vec::with_capacity(opts.iters);
    let mut info = None;
    let mut pcm_bytes = 0usize;
    let mut final_sum = 0u64;

    for _ in 0..opts.iters {
        let (sample, i, nbytes, sum) = timed_iter(path)?;
        if let Some(first) = reference_sum {
            if first != sum {
                return Err(format!("non-deterministic output checksum: {first:#x} != {sum:#x}"));
            }
        } else {
            reference_sum = Some(sum);
        }
        info = Some(i);
        pcm_bytes = nbytes;
        final_sum = sum;
        open_times.push(sample.open_ms);
        decode_times.push(sample.decode_ms);
        drop_times.push(sample.drop_ms);
        total_times.push(sample.total_ms);
    }

    let info = info.unwrap();
    let open_ms = median(&mut open_times);
    let decode_ms = median(&mut decode_times);
    let drop_ms = median(&mut drop_times);
    let total_ms = median(&mut total_times);
    let decode_mbps = if decode_ms > 0.0 {
        pcm_bytes as f64 / (decode_ms * 1000.0)
    } else {
        0.0
    };
    let total_mbps = if total_ms > 0.0 {
        pcm_bytes as f64 / (total_ms * 1000.0)
    } else {
        0.0
    };

    Ok(Row {
        file: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        frames: info.no_points,
        channels: info.channels,
        sample_type: info.sample_type,
        compressed,
        pcm_bytes,
        open_ms,
        decode_ms,
        drop_ms,
        total_ms,
        decode_mbps,
        total_mbps,
        checksum: final_sum,
    })
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    let mut files: Vec<PathBuf> = match fs::read_dir(&opts.dir) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension().and_then(|s| s.to_str()) == Some("ofr")
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .map(|name| name.starts_with(&opts.prefix))
                        .unwrap_or(false)
            })
            .collect(),
        Err(e) => {
            eprintln!("cannot read directory {}: {e}", opts.dir.display());
            return ExitCode::from(1);
        }
    };
    files.sort();

    if files.is_empty() {
        eprintln!(
            "no .ofr files matching prefix {:?} in {}",
            opts.prefix,
            opts.dir.display()
        );
        return ExitCode::from(1);
    }

    println!(
        "# openfrog bench_decode: dir={} prefix={:?} iters={} warmup={}",
        opts.dir.display(),
        opts.prefix,
        opts.iters,
        opts.warmup
    );
    println!("# build: debug_assertions={} target={}/{}", cfg!(debug_assertions), std::env::consts::OS, std::env::consts::ARCH);

    let mut rows = Vec::with_capacity(files.len());
    for path in &files {
        match run_file(path, &opts) {
            Ok(row) => rows.push(row),
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                return ExitCode::from(1);
            }
        }
    }

    if opts.csv {
        println!("file,frames,channels,sample_type,compressed_bytes,pcm_bytes,open_ms_median,decode_ms_median,drop_ms_median,total_ms_median,decode_MBps,total_MBps,checksum");
        for r in &rows {
            println!(
                "{},{},{},{},{},{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:016x}",
                r.file,
                r.frames,
                r.channels,
                r.sample_type,
                r.compressed,
                r.pcm_bytes,
                r.open_ms,
                r.decode_ms,
                r.drop_ms,
                r.total_ms,
                r.decode_mbps,
                r.total_mbps,
                r.checksum
            );
        }
    } else {
        println!(
            "{:<22} {:>8} {:>2} {:<12} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9}",
            "file", "frames", "ch", "type", "comp_B", "pcm_B", "open_ms", "dec_ms",
            "drop_ms", "total_ms", "dec_MB/s"
        );
        for r in &rows {
            println!(
                "{:<22} {:>8} {:>2} {:<12} {:>9} {:>9} {:>9.3} {:>9.3} {:>9.3} {:>9.3} {:>9.3}",
                r.file,
                r.frames,
                r.channels,
                r.sample_type,
                r.compressed,
                r.pcm_bytes,
                r.open_ms,
                r.decode_ms,
                r.drop_ms,
                r.total_ms,
                r.decode_mbps
            );
        }
        println!("# checksums:");
        for r in &rows {
            println!("#   {} {:016x} (total {:.3} MB/s)", r.file, r.checksum, r.total_mbps);
        }
    }
    ExitCode::SUCCESS
}
