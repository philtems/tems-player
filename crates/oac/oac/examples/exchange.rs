//! Exchange packets with `oac_demo`'s simple 8-byte-prefix framing.
//!
//! The demo format is a sequence of records: a 32-bit big-endian packet
//! length, a 32-bit big-endian range-coder value, then the OAC packet.

use std::env;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};

use oac::{Application, Decoder, DecoderConfig, Encoder, EncoderConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: exchange decode <rate> <ch> <in.oac> <out.f32>");
        eprintln!("       exchange encode <rate> <ch> <bitrate> <frame> <in.f32> <out.oac>");
        std::process::exit(2);
    }
    match args[1].as_str() {
        "decode" => decode(&args[2..]),
        "encode" => encode(&args[2..]),
        other => Err(format!("unknown mode {other}").into()),
    }
}

fn read_u32(reader: &mut impl Read) -> std::io::Result<Option<u32>> {
    let mut buf = [0u8; 4];
    match reader.read_exact(&mut buf) {
        Ok(()) => Ok(Some(u32::from_be_bytes(buf))),
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(err) => Err(err),
    }
}

fn decode(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let rate: u32 = args[0].parse()?;
    let channels: u16 = args[1].parse()?;
    let mut input = BufReader::new(File::open(&args[2])?);
    let mut output = BufWriter::new(File::create(&args[3])?);
    let format = if env::var("OAC_FORMAT").as_deref() == Ok("ambix") {
        oac::Format::Ambisonics
    } else {
        oac::Format::Standard
    };
    let mut decoder = Decoder::new(DecoderConfig::new(rate, channels).with_format(format))?;
    let mut packet = vec![0u8; oac::MAX_FRAME_SIZE + 3];
    let mut pcm = vec![0.0f32; 6 * rate as usize * usize::from(channels) / 50];
    let mut packets = 0usize;
    while let Some(len) = read_u32(&mut input)? {
        let _range = read_u32(&mut input)?;
        let len = len as usize;
        packet.resize(len, 0);
        input.read_exact(&mut packet)?;
        let samples = decoder.decode_packet(&packet, &mut pcm)?;
        for sample in &pcm[..samples * usize::from(channels)] {
            output.write_all(&sample.to_le_bytes())?;
        }
        packets += 1;
    }
    eprintln!("decoded {packets} packets");
    Ok(())
}

fn encode(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let rate: u32 = args[0].parse()?;
    let channels: u16 = args[1].parse()?;
    let bitrate: u32 = args[2].parse()?;
    let frame: usize = args[3].parse()?;
    let mut input = BufReader::new(File::open(&args[4])?);
    let mut output = BufWriter::new(File::create(&args[5])?);
    let application = match env::var("OAC_APP").as_deref() {
        Ok("voip") => Application::Voip,
        Ok("audio") => Application::Audio,
        _ => Application::RestrictedLowDelay,
    };
    let format = if env::var("OAC_FORMAT").as_deref() == Ok("ambix") {
        oac::Format::Ambisonics
    } else {
        oac::Format::Standard
    };
    let bandwidth = match env::var("OAC_BW").as_deref() {
        Ok("nb") => Some(oac::Bandwidth::Narrowband),
        Ok("mb") => Some(oac::Bandwidth::Mediumband),
        Ok("wb") => Some(oac::Bandwidth::Wideband),
        Ok("swb") => Some(oac::Bandwidth::Superwideband),
        Ok("fb") => Some(oac::Bandwidth::Fullband),
        _ => None,
    };
    let mut encoder = Encoder::new(EncoderConfig {
        application,
        bitrate_bps: bitrate,
        bandwidth,
        format,
        ..EncoderConfig::new(rate, channels, application)
    })?;
    let per_frame = frame * usize::from(channels);
    let mut pcm = vec![0.0f32; per_frame];
    let mut packet = vec![0u8; oac::MAX_FRAME_SIZE + 3];
    let mut packets = 0usize;
    loop {
        let mut bytes = vec![0u8; per_frame * 4];
        let mut read = 0;
        while read < bytes.len() {
            let n = input.read(&mut bytes[read..])?;
            if n == 0 {
                break;
            }
            read += n;
        }
        if read == 0 {
            break;
        }
        if read < bytes.len() {
            bytes.truncate(read);
        }
        for (i, chunk) in bytes.chunks_exact(4).enumerate() {
            pcm[i] = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for sample in &mut pcm[read / 4..] {
            *sample = 0.0;
        }
        let len = encoder.encode(&pcm, frame, &mut packet)?;
        output.write_all(&(len as u32).to_be_bytes())?;
        output.write_all(&0u32.to_be_bytes())?;
        output.write_all(&packet[..len])?;
        packets += 1;
        if read < bytes.len() {
            break;
        }
    }
    eprintln!("encoded {packets} packets");
    Ok(())
}
