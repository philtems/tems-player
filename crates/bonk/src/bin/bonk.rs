use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bonk::{
    read_wav, write_wav_header, AudioInfo, Decoder, EncodeOptions, EncodeStatus, Encoder, Error,
    Result, WavInfo,
};

fn usage() {
    eprintln!(
        "[ Bonk lossy/lossless audio compressor (Rust port, version {} ) ]\n\n\
         [ Encoding into BONK format ]\n\n\
           bonk encode [options] file1.wav file2.wav ...\n\n\
           Options:\n\
             -q n.nn      Set sample quantization level to n.nn (default 1.00)\n\
             -d n         Set downsampling ratio to n:1 (default 2, use 1 to disable)\n\
             -s n         Set predictor size to n (default 128, use 10 for speech)\n\
             -m on|off    Enable/disable middle/side stereo (default on)\n\
             -l           Lossless encoding mode\n\
             -a \"Blah\"    Specify who the file is by\n\
             -t \"Blah\"    Specify the title of the file\n\
             -c \"Blah\"    Include a comment in the file\n\
             -o file.bonk Write output to file.bonk\n\n\
         [ Decoding back to WAV format ]\n\n\
           bonk decode [options] file1.bonk file2.bonk ...\n\n\
           Options:\n\
             -o file.wav  Write output to file.wav\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn option_value(args: &[String], index: &mut usize) -> Result<String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or(Error::InvalidConfig("option is missing its value"))
}

fn default_output(input: &str, extension: &str) -> PathBuf {
    Path::new(input).with_extension(extension)
}

fn describe(artist: Option<&str>, title: Option<&str>, comment: Option<&str>) -> String {
    let mut description = String::new();
    if let Some(artist) = artist {
        description.push_str("Artist: ");
        description.push_str(artist);
        description.push('\n');
    }
    if let Some(title) = title {
        description.push_str("Title: ");
        description.push_str(title);
        description.push('\n');
    }
    if let Some(comment) = comment {
        description.push_str(comment);
        description.push('\n');
    }
    description
}

fn do_encode(args: &[String]) -> Result<()> {
    let mut options = EncodeOptions::default();
    let mut out_name: Option<String> = None;
    let mut artist: Option<String> = None;
    let mut title: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut files = Vec::new();

    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "-o" => out_name = Some(option_value(args, &mut index)?),
            "-a" => artist = Some(option_value(args, &mut index)?),
            "-t" => title = Some(option_value(args, &mut index)?),
            "-c" => comment = Some(option_value(args, &mut index)?),
            "-q" => {
                let value = option_value(args, &mut index)?;
                options.quality = value
                    .parse::<f64>()
                    .map_err(|_| Error::InvalidConfig("bad quantization level"))?;
                if !options.quality.is_finite() || options.quality < 0.0 {
                    return Err(Error::InvalidConfig("bad quantization level"));
                }
            }
            "-d" => {
                let value = option_value(args, &mut index)?;
                options.down_sampling = value
                    .parse::<u8>()
                    .map_err(|_| Error::InvalidConfig("bad down-sampling level"))?;
                if options.down_sampling == 0 {
                    return Err(Error::InvalidConfig("bad down-sampling level"));
                }
            }
            "-s" => {
                let value = option_value(args, &mut index)?;
                options.predictor_taps = value
                    .parse::<u16>()
                    .map_err(|_| Error::InvalidConfig("bad predictor size"))?;
                if options.predictor_taps == 0 || options.predictor_taps as usize > bonk::MAX_TAP {
                    return Err(Error::InvalidConfig("bad predictor size"));
                }
            }
            "-m" => {
                let value = option_value(args, &mut index)?;
                if value.eq_ignore_ascii_case("on") {
                    options.mid_side = true;
                } else if value.eq_ignore_ascii_case("off") {
                    options.mid_side = false;
                } else {
                    return Err(Error::InvalidConfig(
                        "middle/side option can only be \"on\" or \"off\"",
                    ));
                }
            }
            "-l" => {
                options.lossless = true;
                options.down_sampling = 1;
                options.quality = 0.0;
                options.predictor_taps = 32;
            }
            value if value.starts_with('-') => {
                return Err(Error::InvalidConfig("unknown option"));
            }
            _ => files.push(arg.clone()),
        }
        index += 1;
    }

    if files.is_empty() {
        usage();
        return Ok(());
    }
    if out_name.is_some() && files.len() > 1 {
        return Err(Error::InvalidConfig(
            "can only encode one file at a time while using -o",
        ));
    }

    options.comment = describe(artist.as_deref(), title.as_deref(), comment.as_deref());

    // Bonk's own option parser handles -l last, so lossless mode always resets
    // these three settings.
    if options.lossless {
        options.down_sampling = 1;
        options.quality = 0.0;
        options.predictor_taps = 32;
    }

    if options.lossless {
        eprintln!("Quantization options:\n  -l\n");
    } else {
        eprintln!(
            "Quantization options:\n  -d {} -q {:.2} -m {}\n",
            options.down_sampling,
            options.quality,
            if options.mid_side { "on" } else { "off" }
        );
    }

    for input in &files {
        let output = match &out_name {
            Some(name) => PathBuf::from(name),
            None => default_output(input, "bonk"),
        };

        eprintln!("Encoding {input}\n      to {}\n", output.display());

        let file = File::open(input).map_err(|error| {
            Error::Io(io::Error::new(
                error.kind(),
                format!("could not open {input}: {error}"),
            ))
        })?;
        let (wav, samples) = read_wav(BufReader::new(file))?;
        let channels = u8::try_from(wav.channels)
            .map_err(|_| Error::InvalidConfig("WAV file has more than 255 channels"))?;
        let info = AudioInfo {
            sample_rate: wav.sample_rate,
            channels,
            total_samples: samples.len() as u64,
        };

        let out_file = File::create(&output)?;
        let writer = BufWriter::new(out_file);
        let mut encoder =
            Encoder::new(writer, info, options.clone())?.on_progress(|status: &EncodeStatus| {
                eprint!(
                    "\r{:5.1}% complete, averaging {:3.0} kbps ",
                    status.percent(),
                    status.bitrate_kbps()
                );
                let _ = io::stderr().flush();
            });

        encoder.write_samples(&samples)?;
        let mut writer = encoder.finish()?;
        writer.flush()?;
        let size = writer.get_ref().metadata()?.len();

        eprint!("\r                                               \r");
        let duration =
            samples.len() as f64 / f64::from(info.channels) / f64::from(info.sample_rate);
        let kbps = if duration > 0.0 {
            size as f64 * 8.0 / duration / 1000.0
        } else {
            0.0
        };
        let ratio = if size > 0 {
            samples.len() as f64 * 2.0 / size as f64
        } else {
            0.0
        };
        eprintln!("Encoded at {ratio:.1}:1 compression ({kbps:.0} kbps)\n");
    }

    Ok(())
}

fn do_decode(args: &[String]) -> Result<()> {
    let mut out_name: Option<String> = None;
    let mut files = Vec::new();

    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "-o" => out_name = Some(option_value(args, &mut index)?),
            value if value.starts_with('-') => {
                return Err(Error::InvalidConfig("unknown option"));
            }
            _ => files.push(arg.clone()),
        }
        index += 1;
    }

    if files.is_empty() {
        usage();
        return Ok(());
    }
    if out_name.is_some() && files.len() > 1 {
        return Err(Error::InvalidConfig(
            "can only decode one file at a time while using -o",
        ));
    }

    for input in &files {
        let output = match &out_name {
            Some(name) => PathBuf::from(name),
            None => default_output(input, "wav"),
        };

        eprintln!("Decoding {input}\n      to {}\n", output.display());

        let file = File::open(input).map_err(|error| {
            Error::Io(io::Error::new(
                error.kind(),
                format!("could not open {input}: {error}"),
            ))
        })?;
        let mut decoder = Decoder::new(BufReader::new(file))?;
        let info = decoder.info().clone();

        let wav_info = WavInfo {
            channels: u16::from(info.channels),
            sample_rate: info.sample_rate,
            bits_per_sample: 16,
            total_samples: info.total_samples,
        };

        let out_file = File::create(&output)?;
        let mut writer = BufWriter::new(out_file);
        write_wav_header(&mut writer, &wav_info)?;

        let mut buffer = [0i16; 8192];
        let mut written = 0u64;
        let mut bytes = Vec::with_capacity(buffer.len() * 2);
        loop {
            let count = decoder.read_samples(&mut buffer)?;
            if count == 0 {
                break;
            }
            bytes.clear();
            for &sample in &buffer[..count] {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            writer.write_all(&bytes)?;
            written += count as u64;

            let progress = if info.total_samples == 0 {
                100.0
            } else {
                written as f64 * 100.0 / info.total_samples as f64
            };
            eprint!("\r{progress:5.1}% complete ");
            let _ = io::stderr().flush();
        }
        writer.flush()?;

        if written != info.total_samples {
            return Err(Error::Corrupt(
                "stream ended before all samples were decoded",
            ));
        }

        eprint!("\r                        \r");
        let _ = io::stderr().flush();
    }

    Ok(())
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("encode") => do_encode(&args[1..]),
        Some("decode") => do_decode(&args[1..]),
        _ => {
            usage();
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("\nError: {error}");
            ExitCode::FAILURE
        }
    }
}
