//! Command-line front end: `taa encode`, `taa decode` and `taa import`.
//!
//! `import` decodes compressed sources (MP3, AAC, FLAC, Opus, Vorbis, ...)
//! through `ffmpeg`/`ffprobe`, then encodes the resulting PCM with TAA. The
//! crate itself still has no dependency; the external tools are only used by
//! this command.

use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;
use std::process::Command;

use taa::anticollapse::AntiCollapse;
use taa::container::{decode_pcm, decode_wav, encode_pcm, encode_wav};
use taa::fold::Fold;
use taa::spread::Spread;
use taa::{EncodeConfig, PcmFormat, ShapeSmoothing};

fn main() {
    if let Err(error) = run() {
        eprintln!("taa: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        usage();
        return Ok(());
    };
    match command {
        "encode" => encode(&args[1..]),
        "decode" => decode(&args[1..]),
        "import" => import(&args[1..]),
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        other => Err(format!("unknown command `{other}`").into()),
    }
}

fn encode(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut positional = Vec::new();
    let mut bitrate = 128_000u32;
    let mut raw: Option<PcmFormat> = None;
    let mut block_switching = true;
    let mut stereo_ms = true;
    let mut pns = false;
    let mut intensity = true;
    let mut per_band = true;
    let mut tns = true;
    let mut pvq = false;
    let mut reservoir = false;
    let mut lightweight = false;
    let mut parametric_stereo = false;
    let mut sbr = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-b" | "--bitrate" => {
                i += 1;
                let value = args.get(i).ok_or("missing bitrate value")?;
                bitrate = parse_kbps(value)?;
            }
            "--raw" => {
                let rate = args.get(i + 1).ok_or("missing raw sample rate")?;
                let channels = args.get(i + 2).ok_or("missing raw channel count")?;
                raw = Some(PcmFormat::new(parse_rate(rate)?, parse_channels(channels)?));
                i += 2;
            }
            "--no-short-blocks" => block_switching = false,
            "--no-ms" => stereo_ms = false,
            "--pns" => pns = true,
            "--no-pns" => pns = false,
            "--no-intensity" => intensity = false,
            "--no-per-band" => per_band = false,
            "--no-tns" => tns = false,
            "--pvq" => pvq = true,
            "--no-pvq" => pvq = false,
            "--reservoir" => reservoir = true,
            "--no-reservoir" => reservoir = false,
            "--light" | "--lightweight" => lightweight = true,
            "--no-light" | "--no-lightweight" => lightweight = false,
            "--ps" | "--parametric-stereo" => parametric_stereo = true,
            "--no-ps" => parametric_stereo = false,
            "--sbr" => sbr = true,
            "--no-sbr" => sbr = false,
            other => positional.push(other.to_string()),
        }
        i += 1;
    }
    if positional.len() != 2 {
        return Err("usage: taa encode <input.wav|input.pcm> <output.taa> [-b 128]".into());
    }
    let config = EncodeConfig::new(bitrate)
        .with_block_switching(block_switching)
        .with_stereo_ms(stereo_ms)
        .with_pns(pns)
        .with_intensity_stereo(intensity)
        .with_per_band(per_band)
        .with_tns(tns)
        .with_pvq(pvq)
        .with_reservoir(reservoir)
        .with_lightweight(lightweight)
        .with_parametric_stereo(parametric_stereo)
        .with_sbr(sbr);
    let writer = BufWriter::new(File::create(&positional[1])?);
    if let Some(format) = raw {
        let bytes = std::fs::read(&positional[0])?;
        if bytes.len() % 2 != 0 {
            return Err("raw PCM input has an odd byte count".into());
        }
        let samples: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        encode_pcm(&samples, format, config, writer)?;
    } else {
        let reader = BufReader::new(File::open(&positional[0])?);
        encode_wav(reader, writer, config)?;
    }
    Ok(())
}

fn decode(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut positional = Vec::new();
    let mut raw = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--raw" => raw = true,
            "--hole-fill" => {
                i += 1;
                let value = args.get(i).ok_or("missing --hole-fill value")?;
                let alpha = value
                    .split(',')
                    .next()
                    .ok_or("invalid --hole-fill value")?
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --hole-fill value `{value}`"))?;
                if !(0.0..=1.0).contains(&alpha) {
                    return Err(
                        format!("invalid --hole-fill alpha `{alpha}` (expected 0..1)").into(),
                    );
                }
                std::env::set_var("TAA_HOLE_FILL", value);
            }
            "--spread" => {
                i += 1;
                let value = args.get(i).ok_or("missing --spread value")?;
                Spread::parse(value).ok_or_else(|| {
                    format!("invalid --spread value `{value}` (expected level,cutoff_hz,density)")
                })?;
                std::env::set_var("TAA_SPREAD", value);
            }
            "--no-spread" => std::env::set_var("TAA_SPREAD", "off"),
            "--fold" => {
                i += 1;
                let value = args.get(i).ok_or("missing --fold value")?;
                Fold::parse(value).ok_or_else(|| {
                    format!("invalid --fold value `{value}` (expected alpha,cutoff_hz)")
                })?;
                std::env::set_var("TAA_FOLD", value);
            }
            "--no-fold" => std::env::set_var("TAA_FOLD", "off"),
            "--anti-collapse" => {
                i += 1;
                let value = args.get(i).ok_or("missing --anti-collapse value")?;
                AntiCollapse::parse(value).ok_or_else(|| {
                    format!("invalid --anti-collapse value `{value}` (expected alpha,cutoff_hz)")
                })?;
                std::env::set_var("TAA_ANTI_COLLAPSE", value);
            }
            "--no-anti-collapse" => std::env::set_var("TAA_ANTI_COLLAPSE", "off"),
            "--short-post" => std::env::set_var("TAA_SHORT_POST", "on"),
            "--no-short-post" => std::env::set_var("TAA_SHORT_POST", "off"),
            other => positional.push(other.to_string()),
        }
        i += 1;
    }
    if positional.len() != 2 {
        return Err(
            "usage: taa decode <input.taa> <output.wav|output.pcm> [--raw] [--hole-fill a,c,r,d]"
                .into(),
        );
    }
    let reader = BufReader::new(File::open(&positional[0])?);
    let writer = BufWriter::new(File::create(&positional[1])?);
    if raw {
        let info = decode_pcm(reader, writer)?;
        eprintln!(
            "{} Hz, {} ch, {} samples",
            info.sample_rate, info.channels, info.samples_per_channel
        );
    } else {
        decode_wav(reader, writer)?;
    }
    Ok(())
}

/// Options accepted by `taa import`. `None` means "let the auto mode decide".
#[derive(Default)]
struct ImportOptions {
    bitrate: Option<u32>,
    sample_rate: Option<u32>,
    channels: Option<u8>,
    block_switching: Option<bool>,
    stereo_ms: Option<bool>,
    pns: Option<bool>,
    intensity: Option<bool>,
    per_band: Option<bool>,
    tns: Option<bool>,
    pvq: Option<bool>,
    reservoir: Option<bool>,
    lightweight: Option<bool>,
    parametric_stereo: Option<bool>,
    sbr: Option<bool>,
    tilt: Option<i32>,
    smoothing: Option<ShapeSmoothing>,
    manual: bool,
    dry_run: bool,
}

/// What `ffprobe` tells us about the source.
#[derive(Debug, Clone)]
struct SourceInfo {
    codec: String,
    sample_rate: u32,
    channels: u8,
    bit_rate: Option<u64>,
    duration: Option<f64>,
    lossless: bool,
}

fn import(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut options = ImportOptions::default();
    let mut positional = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-b" | "--bitrate" => {
                i += 1;
                let value = args.get(i).ok_or("missing bitrate value")?;
                options.bitrate = Some(parse_kbps(value)?);
            }
            "--sample-rate" => {
                i += 1;
                let value = args.get(i).ok_or("missing sample rate")?;
                options.sample_rate = Some(parse_rate(value)?);
            }
            "--channels" => {
                i += 1;
                let value = args.get(i).ok_or("missing channel count")?;
                options.channels = Some(parse_channels(value)?);
            }
            "--no-short-blocks" => options.block_switching = Some(false),
            "--short-blocks" => options.block_switching = Some(true),
            "--no-ms" => options.stereo_ms = Some(false),
            "--ms" => options.stereo_ms = Some(true),
            "--pns" => options.pns = Some(true),
            "--no-pns" => options.pns = Some(false),
            "--no-intensity" => options.intensity = Some(false),
            "--intensity" => options.intensity = Some(true),
            "--no-per-band" => options.per_band = Some(false),
            "--per-band" => options.per_band = Some(true),
            "--no-tns" => options.tns = Some(false),
            "--tns" => options.tns = Some(true),
            "--pvq" => options.pvq = Some(true),
            "--no-pvq" => options.pvq = Some(false),
            "--reservoir" => options.reservoir = Some(true),
            "--no-reservoir" => options.reservoir = Some(false),
            "--light" | "--lightweight" => options.lightweight = Some(true),
            "--no-light" | "--no-lightweight" => options.lightweight = Some(false),
            "--ps" | "--parametric-stereo" => options.parametric_stereo = Some(true),
            "--no-ps" => options.parametric_stereo = Some(false),
            "--sbr" => options.sbr = Some(true),
            "--no-sbr" => options.sbr = Some(false),
            "--tilt" => {
                i += 1;
                let value = args.get(i).ok_or("missing tilt value")?;
                options.tilt = Some(
                    value
                        .parse()
                        .map_err(|_| format!("invalid tilt `{value}`"))?,
                );
            }
            "--smoothing" => {
                i += 1;
                let value = args.get(i).ok_or("missing smoothing value")?;
                options.smoothing = Some(parse_smoothing(value)?);
            }
            "--manual" => options.manual = true,
            "--auto" => options.manual = false,
            "--dry-run" => options.dry_run = true,
            other => positional.push(other.to_string()),
        }
        i += 1;
    }
    if positional.len() != 2 {
        return Err("usage: taa import <input> <output.taa> [options]".into());
    }
    let input = &positional[0];
    let output = &positional[1];
    if !Path::new(input).exists() {
        return Err(format!("input file not found: {input}").into());
    }

    let source = probe_source(input)?;
    let rate = options
        .sample_rate
        .unwrap_or_else(|| choose_sample_rate(source.sample_rate));
    let requested_channels = options
        .channels
        .unwrap_or(if source.channels == 1 { 1 } else { 2 });
    let mut samples = decode_source(input, rate, requested_channels)?;
    let mut channels = requested_channels;

    // If the source is stereo but the two channels are effectively identical,
    // encode mono and save the stereo overhead. An explicit --channels wins.
    let mut mono_ratio = None;
    if channels == 2 && options.channels.is_none() {
        let ratio = stereo_difference_ratio(&samples, rate);
        mono_ratio = Some(ratio);
        if ratio < 1e-5 {
            samples = downmix_to_mono(&samples);
            channels = 1;
        }
    }

    let mut bitrate = match (options.manual, options.bitrate) {
        (true, None) => 128_000,
        (_, Some(bitrate)) => bitrate,
        (false, None) => auto_bitrate(&source, channels),
    };
    if options.lightweight == Some(true) && bitrate < 128_000 {
        bitrate = 128_000;
    }
    let config = build_config(&options, bitrate, channels);

    print_source(&source, input);
    if let Some(ratio) = mono_ratio {
        let db = 10.0 * ratio.max(1e-30).log10();
        eprintln!("content: inter-channel difference {db:.1} dB");
    }
    eprintln!(
        "target: {} Hz, {} ch, {} kb/s, tilt {}, smoothing {:?}",
        rate,
        channels,
        bitrate / 1000,
        config.spectral_tilt,
        config.shape_smoothing
    );
    let light = config.lightweight;
    let intensity_effective =
        !light && config.intensity_stereo && channels == 2 && bitrate <= 96_000;
    let pns_effective = !light && config.pns && bitrate <= 96_000;
    eprintln!(
        "tools: profile={} blocks={} ms={} intensity={} pns={} per-band={} tns={}",
        if config.sbr {
            5
        } else if config.parametric_stereo {
            4
        } else if light {
            3
        } else {
            0
        },
        !light && config.block_switching,
        config.stereo_ms,
        intensity_effective,
        pns_effective,
        !light && config.per_band,
        config.tns
    );
    if options.dry_run {
        return Ok(());
    }

    let writer = BufWriter::new(File::create(output)?);
    encode_pcm(&samples, PcmFormat::new(rate, channels), config, writer)?;
    let input_bytes = std::fs::metadata(input)?.len();
    let output_bytes = std::fs::metadata(output)?.len();
    let seconds = if rate > 0 && channels > 0 {
        samples.len() as f64 / f64::from(channels) / f64::from(rate)
    } else {
        0.0
    };
    eprintln!(
        "done: {:.1} s, {} -> {} bytes ({:.2}x)",
        seconds,
        input_bytes,
        output_bytes,
        if output_bytes > 0 {
            input_bytes as f64 / output_bytes as f64
        } else {
            0.0
        }
    );
    Ok(())
}

fn build_config(options: &ImportOptions, bitrate: u32, channels: u8) -> EncodeConfig {
    let mut config = EncodeConfig::new(bitrate)
        .with_block_switching(options.block_switching.unwrap_or(true))
        .with_stereo_ms(options.stereo_ms.unwrap_or(channels == 2))
        .with_pns(options.pns.unwrap_or(false))
        .with_intensity_stereo(
            options
                .intensity
                .unwrap_or(channels == 2 && bitrate <= 96_000),
        )
        .with_per_band(options.per_band.unwrap_or(true))
        .with_tns(options.tns.unwrap_or(true))
        .with_pvq(options.pvq.unwrap_or(false))
        .with_reservoir(options.reservoir.unwrap_or(false))
        .with_lightweight(options.lightweight.unwrap_or(false))
        .with_parametric_stereo(options.parametric_stereo.unwrap_or(false))
        .with_sbr(options.sbr.unwrap_or(false));
    if let Some(tilt) = options.tilt {
        config = config.with_spectral_tilt(tilt);
    }
    if let Some(smoothing) = options.smoothing {
        config = config.with_shape_smoothing(smoothing);
    }
    config
}

fn print_source(source: &SourceInfo, path: &str) {
    let kbps = source
        .bit_rate
        .map(|value| format!("{:.0} kb/s", value as f64 / 1000.0))
        .unwrap_or_else(|| "bitrate unknown".to_string());
    let duration = source
        .duration
        .map(|value| format!("{value:.1} s"))
        .unwrap_or_else(|| "duration unknown".to_string());
    eprintln!(
        "source: {path} ({}, {} Hz, {} ch, {kbps}, {duration})",
        source.codec, source.sample_rate, source.channels
    );
}

fn probe_source(path: &str) -> Result<SourceInfo, Box<dyn std::error::Error>> {
    let stream = ffprobe(
        &[
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_name,sample_rate,channels,bit_rate",
            "-of",
            "flat",
        ],
        path,
    )?;
    let format = ffprobe(
        &[
            "-show_entries",
            "format=format_name,duration,bit_rate",
            "-of",
            "flat",
        ],
        path,
    )?;

    let codec =
        flat_value(&stream, ".codec_name").ok_or("ffprobe found no audio codec in the source")?;
    let sample_rate = flat_value(&stream, ".sample_rate")
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or("ffprobe found no sample rate in the source")?;
    let channels = flat_value(&stream, ".channels")
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or("ffprobe found no channel count in the source")?;
    let stream_bitrate = flat_value(&stream, ".bit_rate").and_then(|value| value.parse().ok());
    let format_bitrate = flat_value(&format, ".bit_rate").and_then(|value| value.parse().ok());
    let duration = flat_value(&format, ".duration").and_then(|value| value.parse().ok());
    let lossless = matches!(
        codec.as_str(),
        "flac" | "alac" | "wavpack" | "ape" | "truehd" | "mlp" | "tta" | "tak" | "shorten"
    ) || codec.starts_with("pcm_");

    Ok(SourceInfo {
        codec,
        sample_rate,
        channels,
        bit_rate: stream_bitrate.or(format_bitrate),
        duration,
        lossless,
    })
}

fn ffprobe(args: &[&str], path: &str) -> Result<String, Box<dyn std::error::Error>> {
    let output = Command::new("ffprobe")
        .arg("-v")
        .arg("error")
        .args(args)
        .arg(path)
        .output()
        .map_err(|error| format!("failed to run ffprobe (is ffmpeg installed?): {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn flat_value(output: &str, suffix: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.ends_with(suffix) {
            Some(value.trim_matches('"').to_string())
        } else {
            None
        }
    })
}

fn decode_source(
    path: &str,
    sample_rate: u32,
    channels: u8,
) -> Result<Vec<i16>, Box<dyn std::error::Error>> {
    let rate = sample_rate.to_string();
    let channels = channels.to_string();
    let output = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-i",
            path,
            "-map",
            "0:a:0",
            "-ar",
            rate.as_str(),
            "-ac",
            channels.as_str(),
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "-",
        ])
        .output()
        .map_err(|error| format!("failed to run ffmpeg (is ffmpeg installed?): {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffmpeg failed to decode the source: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    if output.stdout.len() % 2 != 0 {
        return Err("ffmpeg returned an odd number of PCM bytes".into());
    }
    Ok(output
        .stdout
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect())
}

fn choose_sample_rate(source_rate: u32) -> u32 {
    match source_rate {
        0 => 44_100,
        rate if rate % 48_000 == 0 => 48_000,
        rate if rate % 44_100 == 0 => 44_100,
        rate if rate >= 48_000 => 48_000,
        _ => 44_100,
    }
}

fn auto_bitrate(source: &SourceInfo, channels: u8) -> u32 {
    if source.lossless {
        return if channels == 1 { 128_000 } else { 192_000 };
    }
    let source_kbps = source
        .bit_rate
        .map(|value| (value as f64 / 1000.0).round() as u32);
    let target = match source_kbps {
        Some(kbps) if kbps <= 64 => 96_000,
        Some(kbps) if kbps <= 96 => 128_000,
        Some(kbps) if kbps <= 128 => 192_000,
        Some(kbps) if kbps <= 192 => 256_000,
        Some(_) => 384_000,
        None => {
            if channels == 1 {
                128_000
            } else {
                192_000
            }
        }
    };
    if channels == 1 {
        target.min(192_000)
    } else {
        target
    }
}

/// Ratio between the difference signal power and the average channel power.
/// 0 means the two channels are identical; 1 means they are uncorrelated with
/// equal power.
fn stereo_difference_ratio(samples: &[i16], sample_rate: u32) -> f64 {
    let frames = (samples.len() / 2).min(sample_rate as usize * 10);
    let mut left = 0.0f64;
    let mut right = 0.0f64;
    let mut difference = 0.0f64;
    for i in 0..frames {
        let l = f64::from(samples[2 * i]);
        let r = f64::from(samples[2 * i + 1]);
        left += l * l;
        right += r * r;
        let d = l - r;
        difference += d * d;
    }
    let average = (left + right) / 2.0;
    if average <= 1.0 {
        0.0
    } else {
        difference / average
    }
}

fn downmix_to_mono(samples: &[i16]) -> Vec<i16> {
    samples
        .chunks_exact(2)
        .map(|pair| ((i32::from(pair[0]) + i32::from(pair[1])) / 2) as i16)
        .collect()
}

fn parse_smoothing(text: &str) -> Result<ShapeSmoothing, String> {
    match text {
        "none" => Ok(ShapeSmoothing::None),
        "median7" => Ok(ShapeSmoothing::Median7),
        "median7round2" | "median7-round2" => Ok(ShapeSmoothing::Median7Round2),
        _ => Err(format!(
            "invalid smoothing `{text}` (use none, median7 or median7round2)"
        )),
    }
}

fn parse_kbps(text: &str) -> Result<u32, String> {
    let kbps: u32 = text
        .parse()
        .map_err(|_| format!("invalid bitrate `{text}`"))?;
    match kbps {
        64 | 96 | 128 | 192 | 256 | 384 => Ok(kbps * 1000),
        _ => Err(format!(
            "unsupported bitrate `{kbps}` (use 64, 96, 128, 192, 256 or 384)"
        )),
    }
}

fn parse_rate(text: &str) -> Result<u32, String> {
    match text {
        "44100" | "44.1" => Ok(44_100),
        "48000" | "48" => Ok(48_000),
        _ => Err(format!(
            "unsupported sample rate `{text}` (use 44100 or 48000)"
        )),
    }
}

fn parse_channels(text: &str) -> Result<u8, String> {
    match text {
        "1" => Ok(1),
        "2" => Ok(2),
        _ => Err(format!("unsupported channel count `{text}` (use 1 or 2)")),
    }
}

fn usage() {
    eprintln!("taa — TeMS Advanced Audio");
    eprintln!("  taa encode <input.wav|input.pcm> <output.taa> [-b 128] [--raw RATE CHANNELS]");
    eprintln!(
        "             [--no-short-blocks] [--no-ms] [--pns] [--no-intensity] [--no-per-band]"
    );
    eprintln!("             [--no-tns] [--pvq] [--reservoir] [--light]");
    eprintln!(
        "  taa decode <input.taa> <output.wav|output.pcm> [--raw] [--hole-fill a,c,r,d] [--spread l,cut,d] [--fold a,cut] [--anti-collapse a,cut] [--short-post] [--no-*]"
    );
    eprintln!("  taa import <input> <output.taa> [--auto|--manual] [-b 128]");
    eprintln!("             [--sample-rate 44100|48000] [--channels 1|2]");
    eprintln!(
        "             [--no-short-blocks] [--no-ms] [--pns] [--no-intensity] [--no-per-band]"
    );
    eprintln!(
        "             [--no-tns] [--pvq] [--reservoir] [--light] [--tilt N] [--smoothing none|median7|median7round2]"
    );
    eprintln!("             [--dry-run]");
    eprintln!();
    eprintln!("  RATE is 44100 or 48000, CHANNELS is 1 or 2.");
    eprintln!("  Raw PCM is interleaved signed 16-bit little-endian.");
    eprintln!("  `import` reads MP3/AAC/FLAC/Opus/Vorbis/... through ffmpeg and ffprobe.");
    eprintln!(
        "  --hole-fill enables experimental fine hole filling: alpha,cutoff,max_run,delta_cap"
    );
    eprintln!("  --spread overrides spectral spreading: level 1..3,cutoff Hz,max density");
    eprintln!("  --fold overrides zero-bit band folding: alpha,cutoff Hz");
    eprintln!("  --anti-collapse overrides short-block anti-collapse: alpha,cutoff Hz");
    eprintln!("  spreading, folding and anti-collapse are on by default at 64/96 kb/s; --no-* disables them");
    eprintln!(
        "  --light encodes profile 3 (>=128 kb/s): long blocks, full-band M/S, TNS, scalar coding"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(codec: &str, bit_rate: Option<u64>, lossless: bool) -> SourceInfo {
        SourceInfo {
            codec: codec.to_string(),
            sample_rate: 44_100,
            channels: 2,
            bit_rate,
            duration: Some(10.0),
            lossless,
        }
    }

    #[test]
    fn selects_supported_sample_rate_families() {
        assert_eq!(choose_sample_rate(44_100), 44_100);
        assert_eq!(choose_sample_rate(48_000), 48_000);
        assert_eq!(choose_sample_rate(88_200), 44_100);
        assert_eq!(choose_sample_rate(96_000), 48_000);
        assert_eq!(choose_sample_rate(22_050), 44_100);
        assert_eq!(choose_sample_rate(32_000), 44_100);
    }

    #[test]
    fn chooses_bitrate_from_source_type_and_rate() {
        assert_eq!(auto_bitrate(&source("flac", None, true), 2), 192_000);
        assert_eq!(auto_bitrate(&source("flac", None, true), 1), 128_000);
        assert_eq!(auto_bitrate(&source("mp3", Some(64_000), false), 2), 96_000);
        assert_eq!(
            auto_bitrate(&source("mp3", Some(96_000), false), 2),
            128_000
        );
        assert_eq!(
            auto_bitrate(&source("mp3", Some(128_000), false), 2),
            192_000
        );
        assert_eq!(
            auto_bitrate(&source("aac", Some(256_000), false), 2),
            384_000
        );
        assert_eq!(
            auto_bitrate(&source("opus", Some(256_000), false), 1),
            192_000
        );
    }

    #[test]
    fn parses_flat_ffprobe_output() {
        let text = "streams.stream.0.codec_name=\"flac\"\nstreams.stream.0.sample_rate=\"44100\"\n";
        assert_eq!(flat_value(text, ".codec_name").as_deref(), Some("flac"));
        assert_eq!(flat_value(text, ".sample_rate").as_deref(), Some("44100"));
        assert_eq!(flat_value(text, ".channels"), None);
    }

    #[test]
    fn parses_smoothing_names() {
        assert_eq!(parse_smoothing("none").unwrap(), ShapeSmoothing::None);
        assert_eq!(parse_smoothing("median7").unwrap(), ShapeSmoothing::Median7);
        assert_eq!(
            parse_smoothing("median7round2").unwrap(),
            ShapeSmoothing::Median7Round2
        );
        assert!(parse_smoothing("bogus").is_err());
    }
}
