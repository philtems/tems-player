// src/main.rs
use anyhow::{Context, Result};
use clap::Parser;
use console::{style, Emoji, Term};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use futures_util::StreamExt;
use indicatif::{ProgressBar, ProgressStyle};
use rand::seq::SliceRandom;
use rand::thread_rng;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use walkdir::WalkDir;

use symphonia::core::audio::{AudioBufferRef, Signal};
use symphonia::core::codecs::{
    CodecType, DecoderOptions, CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP1,
    CODEC_TYPE_MP2, CODEC_TYPE_MP3, CODEC_TYPE_NULL, CODEC_TYPE_OPUS, CODEC_TYPE_VORBIS,
};
use symphonia::core::formats::{FormatOptions, FormatReader, Track};
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use ogg::PacketReader;
use rusty_opus::OpusDecoder;

static TEMP_DSD_FILE_ID: AtomicUsize = AtomicUsize::new(0);

use oxideav_audio_filter::{
    AudioFilter, AudioStreamParams, Biquad, Bitcrusher, Chorus, Compressor, Echo, Flanger, Limiter,
    NoiseGate, Phaser, Reverb, StereoWidener, TapeSaturation, Tremolo, Vibrato,
};
use oxideav_core::{AudioFrame, SampleFormat};

mod aac;
mod audio_output;
mod automix_mode;
mod blr_support;
mod cast;
mod celt_support;
mod loudness;
mod mp3_support;
mod nihav_support;
mod oxideav_support;
mod openfrog_support;
mod settings;
mod source;
mod taa_support;
mod tracker_support;
mod vinyl_dsp;
mod youtube;
use source::SourceReader;
use vinyl_dsp::VinylDsp;

static MUSIC: Emoji = Emoji("🎵 ", "");
static CHECK: Emoji = Emoji("✅ ", "");
static CROSS: Emoji = Emoji("❌ ", "");
static ERROR: Emoji = Emoji("⚠️ ", "");
static SKIP: Emoji = Emoji("⏭ ", "");
static BACK: Emoji = Emoji("⏮ ", "");
static INFO: Emoji = Emoji("ℹ️ ", "");
static HELP: Emoji = Emoji("❓ ", "");
static LIST: Emoji = Emoji("📋 ", "");
static GOTO: Emoji = Emoji("🔢 ", "");
static SEARCH: Emoji = Emoji("🔍 ", "");
static SHUFFLE: Emoji = Emoji("🔀 ", "");
static REPEAT: Emoji = Emoji("🔁 ", "");
static REPEAT_ONE: Emoji = Emoji("🔂 ", "");

#[derive(Parser, Debug)]
#[command(name = "tems-player")]
#[command(author = "Philippe TEMESI")]
#[command(version = "2.7.0")]
#[command(about = "CLI Audio Player", long_about = None)]
struct Args {
    files: Vec<String>,
    #[arg(short, long)]
    directory: Vec<String>,
    #[arg(short, long)]
    m3u: Vec<String>,
    #[arg(long)]
    console: bool,
}

struct FileInfo {
    path: PathBuf,
    sample_rate: u32,
    channels: u16,
    duration_secs: f64,
    codec: String,
    file_size: u64,
    bitrate: Option<u32>,
}

#[derive(Clone, Copy, PartialEq)]
enum RepeatMode {
    Off,
    All,
    One,
    StopAfterTrack,
}

fn cleanup_terminal() {
    print!("\x1b[?25h");
    print!("\x1b[0m");
    print!("\r\n");
    let _ = io::stdout().flush();
    let _ = std::process::Command::new("stty").args(["sane"]).status();
    let _ = std::process::Command::new("stty").args(["echo"]).status();
}

fn resample(samples: &[f32], from_rate: u32, to_rate: u32, _channels: u16) -> Vec<f32> {
    if from_rate == to_rate {
        return samples.to_vec();
    }

    let ratio = from_rate as f64 / to_rate as f64;
    let new_len = (samples.len() as f64 / ratio) as usize;
    let mut resampled = Vec::with_capacity(new_len);

    for i in 0..new_len {
        let src_pos = i as f64 * ratio;
        let src_idx = src_pos.floor() as usize;
        let frac = src_pos - src_idx as f64;

        if src_idx + 1 < samples.len() {
            let sample =
                samples[src_idx] * (1.0 - frac) as f32 + samples[src_idx + 1] * frac as f32;
            resampled.push(sample);
        } else if src_idx < samples.len() {
            resampled.push(samples[src_idx]);
        } else {
            break;
        }
    }

    resampled
}

fn convert_to_stereo(samples: &[f32]) -> Vec<f32> {
    let mut stereo = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        stereo.push(sample);
        stereo.push(sample);
    }
    stereo
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct PlaylistItem {
    source: PathBuf,
    display_name: Option<String>,
}

impl PlaylistItem {
    fn new(source: PathBuf, display_name: Option<String>) -> Self {
        Self {
            source,
            display_name,
        }
    }

    fn name(&self) -> String {
        self.display_name
            .clone()
            .or_else(|| source::display_name(&self.source))
            .unwrap_or_else(|| source::display_location(&self.source))
    }

    fn is_stream(&self) -> bool {
        source::is_http_source(&self.source)
    }

    fn is_remote_file(&self) -> bool {
        source::is_remote_file_source(&self.source) || source::is_youtube_source(&self.source)
    }
}

fn youtube_source_from_input(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if source::is_youtube_source(Path::new(trimmed)) {
        Some(PathBuf::from(trimmed))
    } else if youtube::is_youtube_web_url(trimmed) {
        Some(youtube::web_url_source(trimmed))
    } else {
        None
    }
}

fn resolve_playlist_source(raw: &str, base: Option<&Path>) -> PathBuf {
    let raw = raw.trim();
    if let Some(source) = youtube_source_from_input(raw) {
        return source;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("file://") {
        if let Ok(url) = url::Url::parse(raw) {
            if let Ok(path) = url.to_file_path() {
                return path;
            }
            let decoded = percent_encoding::percent_decode_str(url.path())
                .decode_utf8_lossy()
                .into_owned();
            if !decoded.is_empty() {
                return PathBuf::from(decoded);
            }
        }
    }
    let raw_source = PathBuf::from(raw);
    if source::is_remote_source(&raw_source) {
        raw_source
    } else if raw_source.is_absolute() {
        raw_source
    } else {
        base.map_or(raw_source.clone(), |base| base.join(raw_source))
    }
}

fn is_supported_playlist_source(source: &Path) -> bool {
    source::is_remote_source(source) || (source.exists() && is_audio_file(source))
}

/// Replaces `youtube://` playlist links with their individual videos.  Direct
/// video links without a saved display name have their title fetched so the
/// playlist shows `Artist - Title`.
fn expand_youtube_items(items: Vec<PlaylistItem>) -> Vec<PlaylistItem> {
    expand_youtube_items_with(items, |source| match youtube::video_display_name(source) {
        Ok(name) => Some(name),
        Err(error) => {
            eprintln!(
                "{} Could not fetch YouTube metadata for {}: {}",
                ERROR,
                source::display_location(source),
                error
            );
            None
        }
    })
}

/// Same as [`expand_youtube_items`], without fetching metadata for direct
/// video links.  Used when only the sources are needed.
fn expand_youtube_sources(items: Vec<PlaylistItem>) -> Vec<PlaylistItem> {
    expand_youtube_items_with(items, |_| None)
}

/// Loads one YouTube video or playlist source and returns an error suitable
/// for the GUI notice when the link cannot be expanded.  Unlike the CLI
/// helper above this keeps playlist failures visible instead of silently
/// returning an empty list.
pub(crate) fn load_youtube_source(
    source: PathBuf,
) -> std::result::Result<Vec<PlaylistItem>, String> {
    match youtube::classify_source(&source) {
        Ok(youtube::LinkKind::Video(_)) => {
            let name = youtube::video_display_name(&source).ok();
            Ok(vec![PlaylistItem::new(source, name)])
        }
        Ok(youtube::LinkKind::Playlist(_)) => {
            let entries = youtube::playlist_entries(&source)
                .map_err(|error| format!("{error:#}"))?;
            if entries.is_empty() {
                return Err("This YouTube playlist contains no playable tracks".to_string());
            }
            Ok(entries
                .into_iter()
                .map(|entry| {
                    let name = entry.display_name();
                    PlaylistItem::new(youtube::watch_source(&entry.video_id), Some(name))
                })
                .collect())
        }
        Err(error) => Err(format!("{error:#}")),
    }
}

fn expand_youtube_items_with<F>(
    items: Vec<PlaylistItem>,
    mut video_display_name: F,
) -> Vec<PlaylistItem>
where
    F: FnMut(&Path) -> Option<String>,
{
    let mut expanded = Vec::with_capacity(items.len());
    for item in items {
        if !source::is_youtube_source(&item.source) {
            expanded.push(item);
            continue;
        }
        match youtube::classify_source(&item.source) {
            Ok(youtube::LinkKind::Video(_)) => {
                if item.display_name.is_some() {
                    expanded.push(item);
                } else if let Some(name) = video_display_name(&item.source) {
                    expanded.push(PlaylistItem::new(item.source, Some(name)));
                } else {
                    expanded.push(item);
                }
            }
            Ok(youtube::LinkKind::Playlist(_)) => match youtube::playlist_entries(&item.source) {
                Ok(entries) => {
                    if entries.is_empty() {
                        eprintln!(
                            "{} YouTube playlist {} is empty",
                            ERROR,
                            source::display_location(&item.source)
                        );
                    }
                    expanded.extend(entries.into_iter().map(|entry| {
                        let name = entry.display_name();
                        PlaylistItem::new(youtube::watch_source(&entry.video_id), Some(name))
                    }));
                }
                Err(error) => eprintln!(
                    "{} Could not load YouTube playlist {}: {}",
                    ERROR,
                    source::display_location(&item.source),
                    error
                ),
            },
            Err(error) => eprintln!(
                "{} Invalid YouTube link {}: {}",
                ERROR,
                source::display_location(&item.source),
                error
            ),
        }
    }
    expanded
}

fn parse_m3u(content: &str, base: Option<&Path>) -> Vec<PlaylistItem> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut items = Vec::new();
    let mut display_name = None;
    for line in content.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            display_name = info
                .split_once(',')
                .map(|(_, name)| name.trim().to_string())
                .filter(|name| !name.is_empty());
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let source = resolve_playlist_source(line, base);
        if is_supported_playlist_source(&source) {
            items.push(PlaylistItem::new(source, display_name.take()));
        } else {
            display_name = None;
        }
    }
    items
}

fn parse_xspf(content: &str, base: Option<&Path>) -> Vec<PlaylistItem> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let Ok(document) = roxmltree::Document::parse(content) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for track in document.descendants().filter(|node| {
        node.is_element() && node.tag_name().name().eq_ignore_ascii_case("track")
    }) {
        let mut display_name = None;
        let mut locations = Vec::new();
        for child in track.children().filter(|node| node.is_element()) {
            match child.tag_name().name().to_ascii_lowercase().as_str() {
                "title" => {
                    display_name = child
                        .text()
                        .map(str::trim)
                        .filter(|title| !title.is_empty())
                        .map(str::to_string);
                }
                "location" => {
                    if let Some(location) = child.text().map(str::trim) {
                        if !location.is_empty() {
                            locations.push(location.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        for location in locations {
            let source = resolve_playlist_source(&location, base);
            if is_supported_playlist_source(&source) {
                items.push(PlaylistItem::new(source, display_name.take()));
                break;
            }
        }
    }
    items
}

fn parse_playlist_content(
    content: &str,
    extension: Option<&str>,
    base: Option<&Path>,
) -> Vec<PlaylistItem> {
    let trimmed = content
        .strip_prefix('\u{feff}')
        .unwrap_or(content)
        .trim_start();
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("xspf"))
        || trimmed.starts_with("<?xml")
        || trimmed.starts_with("<playlist")
        || trimmed.starts_with("<xspf")
    {
        parse_xspf(content, base)
    } else {
        parse_m3u(content, base)
    }
}

fn read_playlist_items(path: &Path) -> Vec<PlaylistItem> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let content = String::from_utf8_lossy(&bytes);
    let items = parse_playlist_content(&content, audio_extension(path).as_deref(), path.parent());
    expand_youtube_items(items)
}

fn build_gui_playlist(args: &Args) -> Result<Vec<PlaylistItem>> {
    let mut items = Vec::new();
    for m3u_file in &args.m3u {
        items.extend(read_playlist_items(Path::new(m3u_file)));
    }
    let mut local_args = Args {
        files: Vec::new(),
        directory: args.directory.clone(),
        m3u: Vec::new(),
        console: args.console,
    };
    for file in &args.files {
        let path = PathBuf::from(file);
        if let Some(youtube_source) = youtube_source_from_input(file) {
            items.extend(expand_youtube_items(vec![PlaylistItem::new(
                youtube_source,
                None,
            )]));
        } else if source::is_http_source(&path) {
            items.push(PlaylistItem::new(path, None));
        } else if path.is_file() && is_playlist_file(&path) {
            items.extend(read_playlist_items(&path));
        } else {
            local_args.files.push(file.clone());
        }
    }
    for path in build_playlist(&local_args)? {
        items.push(PlaylistItem::new(path, None));
    }
    local_args.files.clear();
    local_args.directory.clear();
    Ok(items)
}

fn build_playlist(args: &Args) -> Result<Vec<PathBuf>> {
    let mut playlist = Vec::new();
    for m3u_file in &args.m3u {
        playlist.extend(
            read_playlist_items(Path::new(m3u_file))
                .into_iter()
                .map(|item| item.source),
        );
    }
    for dir in &args.directory {
        let dir_path = PathBuf::from(dir);
        if source::is_remote_file_source(&dir_path) {
            playlist.extend(collect_remote_audio_paths(&dir_path)?);
            continue;
        }
        let mut dir_playlist = Vec::new();
        for entry in WalkDir::new(dir)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path.is_file() && is_audio_file(path) {
                dir_playlist.push(path.to_path_buf());
            }
        }
        dir_playlist.sort();
        playlist.extend(dir_playlist);
    }
    for file in &args.files {
        let path = PathBuf::from(file);
        if let Some(youtube_source) = youtube_source_from_input(file) {
            playlist.extend(
                expand_youtube_sources(vec![PlaylistItem::new(youtube_source, None)])
                    .into_iter()
                    .map(|item| item.source),
            );
        } else if source::is_remote_file_source(&path) {
            if is_audio_file(&path) {
                playlist.push(path);
            } else {
                playlist.extend(collect_remote_audio_paths(&path)?);
            }
        } else if path.is_file() && is_playlist_file(&path) {
            playlist.extend(read_playlist_items(&path).into_iter().map(|item| item.source));
        } else if path.exists() && is_audio_file(&path) {
            playlist.push(path);
        } else if path.exists() && path.is_dir() {
            let mut dir_playlist = Vec::new();
            for entry in WalkDir::new(&path)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if entry.path().is_file() && is_audio_file(entry.path()) {
                    dir_playlist.push(entry.path().to_path_buf());
                }
            }
            dir_playlist.sort();
            playlist.extend(dir_playlist);
        }
    }
    Ok(playlist)
}

pub(crate) fn collect_remote_audio_paths(path: &Path) -> Result<Vec<PathBuf>> {
    source::collect_remote_files(path, is_audio_file)
}

const AUDIO_EXTENSIONS: &[&str] = &[
    "mp1", "mp2", "mp3", "mp3pro", "flac", "aac", "adif", "loas", "latm", "m4a", "m4b", "mp4", "opus", "ogg",
    "oga", "oac", "wav", "wave", "alac", "aiff", "aif", "caf", "mkv", "mka", "webm", "ape", "wv",
    "vqf", "vql", "vqe", "bonk", "dsf", "dff", "tta", "taa", "ofr", "ofs", "blr", "celt", "spx", "ac3", "eac3",
    "ec3", "ac4", "dts", "dtshd", "wma", "asf", "mpc", "mpp", "mp+", "shn", "ra", "rm", "rmvb",
    "rma", "ivr", "mid", "midi", "mod", "s3m", "xm", "it",
];

pub(crate) fn supported_extensions_label() -> String {
    AUDIO_EXTENSIONS
        .iter()
        .map(|extension| format!(".{extension}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_audio_file(path: &Path) -> bool {
    let remote_path = source::url_path(path);
    let source_path = remote_path.as_deref().map(Path::new).unwrap_or(path);
    match source_path.extension().and_then(|e| e.to_str()) {
        Some(ext) => AUDIO_EXTENSIONS.contains(&ext.to_lowercase().as_str()),
        None => false,
    }
}

fn audio_extension(path: &Path) -> Option<String> {
    let remote_path = source::url_path(path);
    let source_path = remote_path.as_deref().map(Path::new).unwrap_or(path);
    source_path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
}

fn is_playlist_file(path: &Path) -> bool {
    matches!(
        audio_extension(path).as_deref(),
        Some("m3u" | "m3u8" | "xspf")
    )
}

fn is_opus_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("opus")
}

fn is_oac_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("oac")
}

fn is_ogg_source(path: &Path) -> bool {
    matches!(audio_extension(path).as_deref(), Some("ogg" | "oga"))
}

fn contains_oac_ogg_stream(reader: &SourceReader) -> bool {
    PacketReader::new(BufReader::new(match reader.open_read() {
        Ok(source) => source,
        Err(_) => return false,
    }))
    .read_packet()
    .ok()
    .flatten()
    .is_some_and(|packet| packet.data.starts_with(b"OacHead\0"))
}

fn is_ape_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("ape")
}

fn is_wavpack_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("wv")
}

fn is_vqf_source(path: &Path) -> bool {
    matches!(
        audio_extension(path).as_deref(),
        Some("vqf" | "vql" | "vqe")
    )
}

fn is_bonk_source(path: &Path) -> bool {
    audio_extension(path).as_deref() == Some("bonk")
}

fn is_dsd_source(path: &Path) -> bool {
    matches!(audio_extension(path).as_deref(), Some("dsf" | "dff"))
}

fn channel_count_or_stereo(count: usize) -> u16 {
    // Some codecs (notably AAC in M4A) do not expose a channel count in the
    // codec parameters.  Without a usable count, decoding produces no samples
    // and playback ends immediately, so use stereo as a safe default (mono is
    // duplicated and extra channels are downmixed).
    if count == 0 {
        2
    } else {
        count as u16
    }
}

fn probe_hint(path: &Path) -> Hint {
    let mut hint = Hint::new();
    if let Some(extension) = audio_extension(path) {
        hint.with_extension(&extension);
    }
    hint
}

fn codec_name(codec: CodecType) -> String {
    match codec {
        CODEC_TYPE_OPUS => "Opus".to_string(),
        CODEC_TYPE_VORBIS => "Vorbis".to_string(),
        CODEC_TYPE_AAC => "AAC".to_string(),
        CODEC_TYPE_ALAC => "ALAC".to_string(),
        CODEC_TYPE_FLAC => "FLAC".to_string(),
        CODEC_TYPE_MP1 => "MP1".to_string(),
        CODEC_TYPE_MP2 => "MP2".to_string(),
        CODEC_TYPE_MP3 => "MP3".to_string(),
        _ => format!("{codec:?}"),
    }
}

/// Selects the first audio track. Container formats such as WebM/MKV may also
/// contain video tracks, so tracks with audio parameters are preferred.
fn find_audio_track(format: &dyn FormatReader) -> Option<Track> {
    let tracks = format.tracks();
    tracks
        .iter()
        .find(|track| {
            track.codec_params.codec != CODEC_TYPE_NULL
                && (track.codec_params.channels.is_some()
                    || track.codec_params.sample_rate.is_some())
        })
        .or_else(|| {
            tracks
                .iter()
                .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
        })
        .cloned()
}

fn track_duration_secs(track: &Track, sample_rate: u32, file_size: u64) -> f64 {
    if let (Some(n_frames), Some(time_base)) =
        (track.codec_params.n_frames, track.codec_params.time_base)
    {
        let time = time_base.calc_time(n_frames);
        time.seconds as f64 + time.frac
    } else if let Some(n_frames) = track.codec_params.n_frames {
        n_frames as f64 / sample_rate.max(1) as f64
    } else {
        (file_size as f64 / 24000.0).min(3600.0)
    }
}

pub(crate) fn get_file_info(path: &Path) -> Result<FileInfo> {
    let source_reader = SourceReader::open(path)?;
    get_file_info_reader(path, &source_reader)
}

pub(crate) fn get_file_info_reader(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    if blr_support::is_source(path) {
        blr_support::get_info(path, reader)
    } else if is_oac_source(path) || (is_ogg_source(path) && contains_oac_ogg_stream(reader)) {
        get_oac_info(path, reader)
    } else if celt_support::is_source(path)
        || (is_ogg_source(path) && celt_support::contains_ogg_stream(reader))
    {
        celt_support::get_info(path, reader)
    } else if taa_support::is_source(path) {
        taa_support::get_info(path, reader)
    } else if openfrog_support::is_source(path) {
        openfrog_support::get_info(path, reader)
    } else if mp3_support::is_source(path) {
        mp3_support::get_info(path, reader)
    } else if aac::is_source(path) {
        aac::get_info(path, reader)
    } else if nihav_support::is_source(path) {
        nihav_support::get_info(path, reader)
    } else if tracker_support::is_source(path) {
        tracker_support::get_info(path, reader)
    } else if oxideav_support::is_source(path) {
        oxideav_support::get_info(path, reader)
    } else if is_dsd_source(path) {
        get_dsd_info(path, reader)
    } else if is_opus_source(path) {
        get_opus_info(path, reader)
    } else if is_ape_source(path) {
        get_ape_info(path, reader)
    } else if is_wavpack_source(path) {
        get_wavpack_info(path, reader)
    } else if is_vqf_source(path) {
        get_vqf_info(path, reader)
    } else if is_bonk_source(path) {
        get_bonk_info(path, reader)
    } else {
        get_audio_info(path, reader)
    }
}

fn bitrate_for(file_size: u64, duration_secs: f64) -> Option<u32> {
    (duration_secs > 0.0).then_some((file_size as f64 * 8.0 / duration_secs / 1000.0) as u32)
}

fn get_oac_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let ogg_reader = oac::ogg::OggReader::new(reader.open_read()?)?;
    let head = ogg_reader.head();
    let duration_secs = ogg_reader.duration_seconds();
    let file_size = reader.len().unwrap_or(0);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate: head.input_sample_rate,
        channels: head.channels,
        duration_secs,
        codec: "OAC".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn decode_oac_reader(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let mut ogg_reader = oac::ogg::OggReader::new(reader.open_read()?)?;
    let head = ogg_reader.head().clone();
    let sample_rate = head.input_sample_rate;
    let channels = head.channels;
    let mut decoder =
        oac::Decoder::new(oac::DecoderConfig::new(sample_rate, channels).with_format(head.format))?;
    let mut pcm = vec![0.0; 5760 * usize::from(channels)];
    while let Some(packet) = ogg_reader.read_packet()? {
        let samples = decoder.decode_packet(&packet.data, &mut pcm)?;
        let chunk = pcm[..samples * usize::from(channels)].to_vec();
        if !chunk.is_empty() && !on_chunk(chunk) {
            break;
        }
    }
    Ok((sample_rate, channels))
}

struct DsdInput {
    reader: Option<dsd_reader::DsdReader>,
    temporary_path: Option<PathBuf>,
}

impl DsdInput {
    fn reader(&self) -> &dsd_reader::DsdReader {
        self.reader.as_ref().unwrap()
    }
}

impl Drop for DsdInput {
    fn drop(&mut self) {
        drop(self.reader.take());
        if let Some(path) = &self.temporary_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn open_dsd_reader(path: &Path, reader: &SourceReader) -> Result<DsdInput> {
    let temporary_path = if reader.is_remote() {
        let extension = audio_extension(path).unwrap_or_else(|| "dsd".to_string());
        let temporary_path = std::env::temp_dir().join(format!(
            "tems-player-dsd-{}-{}.{}",
            std::process::id(),
            TEMP_DSD_FILE_ID.fetch_add(1, Ordering::Relaxed),
            extension
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)?;
        if let Err(error) = file.write_all(&reader.read_all()?) {
            let _ = std::fs::remove_file(&temporary_path);
            return Err(error.into());
        }
        Some(temporary_path)
    } else {
        None
    };
    let dsd_path = temporary_path.as_deref().unwrap_or(path);
    let result = dsd_reader::DsdReader::from_container(dsd_path.to_path_buf())
        .map_err(|error| anyhow::anyhow!("{error}"));
    match result {
        Ok(reader) => Ok(DsdInput {
            reader: Some(reader),
            temporary_path,
        }),
        Err(error) => {
            if let Some(path) = temporary_path {
                let _ = std::fs::remove_file(path);
            }
            Err(error)
        }
    }
}

fn get_dsd_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let dsd_input = open_dsd_reader(path, reader)?;
    let dsd_sample_rate = dsd_input.reader().dsd_rate() as u32 * dsd_reader::DSD_64_RATE;
    let channels = dsd_input.reader().channels_num() as u16;
    let sample_rate = dsd_pcm::Decimator::new(dsd_sample_rate, channels as usize)
        .map_err(|error| anyhow::anyhow!("{error}"))?
        .output_rate();
    let duration_secs = dsd_input.reader().audio_length() as f64 / channels.max(1) as f64 * 8.0
        / dsd_sample_rate.max(1) as f64;
    let file_size = reader.len().unwrap_or(0);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels,
        duration_secs,
        codec: if audio_extension(path).as_deref() == Some("dsf") {
            "DSF"
        } else {
            "DFF"
        }
        .to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn get_ape_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let file_size = reader.len().unwrap_or(0);
    let decoder = ape_decoder::ApeDecoder::new(reader.open_read()?)?;
    let info = decoder.info();
    let duration_secs = info.total_samples as f64 / info.sample_rate.max(1) as f64;
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate: info.sample_rate,
        channels: info.channels,
        duration_secs,
        codec: "APE".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn get_vqf_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let file_size = reader.len().unwrap_or(0);
    let mut vqf_reader = twinvq::VqfReader::new(reader.open_read()?)?;
    let sample_rate = vqf_reader.info().sample_rate;
    let channels = vqf_reader.info().channels as u16;
    let frame_size = vqf_reader.info().frame_size;
    let mut packet = Vec::new();
    let mut frame_count = 0usize;
    while vqf_reader.read_packet(&mut packet)? {
        frame_count += 1;
    }
    let duration_secs =
        frame_count.saturating_sub(2) as f64 * frame_size as f64 / sample_rate.max(1) as f64;
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels,
        duration_secs,
        codec: "VQF".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn get_bonk_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let file_size = reader.len().unwrap_or(0);
    let decoder = bonk::Decoder::new(reader.open_read()?)?;
    let info = decoder.info();
    let duration_secs = info.total_samples as f64
        / f64::from(info.channels.max(1))
        / info.sample_rate.max(1) as f64;
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate: info.sample_rate,
        channels: u16::from(info.channels),
        duration_secs,
        codec: "Bonk".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn get_wavpack_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let file_size = reader.len().unwrap_or(0);
    let mut header = [0u8; wavicle::block::HEADER_LEN];
    reader.open_read()?.read_exact(&mut header)?;
    let block = wavicle::BlockHeader::parse(&header)?;
    let sample_rate = block.flags.sample_rate().unwrap_or(44100);
    let duration_secs = block
        .total_samples
        .map(|samples| samples as f64 / sample_rate.max(1) as f64)
        .unwrap_or(0.0);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels: block.flags.output_channels().min(u16::MAX as u32) as u16,
        duration_secs,
        codec: "WavPack".to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

fn get_opus_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let file_size = reader.len().unwrap_or(0);
    let mut packet_reader = PacketReader::new(BufReader::new(reader.open_read()?));
    let mut total_frames = 0u64;
    loop {
        match packet_reader.read_packet() {
            Ok(Some(packet)) => {
                let granule_position = packet.absgp_page();
                if granule_position != u64::MAX {
                    total_frames = granule_position;
                }
            }
            Ok(None) => break,
            Err(error) => return Err(error.into()),
        }
    }
    let duration_secs = total_frames as f64 / 48000.0;
    let bitrate = if duration_secs > 0.0 {
        Some((file_size as f64 * 8.0 / duration_secs / 1000.0) as u32)
    } else {
        None
    };
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate: 48000,
        channels: 2,
        duration_secs,
        codec: "Opus".to_string(),
        file_size,
        bitrate,
    })
}

fn get_audio_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let file_size = reader.len().unwrap_or(0);
    let mss = MediaSourceStream::new(reader.open_media_source()?, Default::default());
    let hint = probe_hint(path);
    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let format = probed.format;
    let track = find_audio_track(format.as_ref()).context("No audio track found")?;
    if aac::is_aac_track(&track) {
        let mut format = format;
        return aac::get_container_info(path, reader, format.as_mut(), &track);
    }
    let is_opus = track.codec_params.codec == CODEC_TYPE_OPUS;
    let sample_rate = if is_opus {
        48000
    } else {
        track.codec_params.sample_rate.unwrap_or(44100)
    };
    let channels = if is_opus {
        2
    } else {
        channel_count_or_stereo(
            track
                .codec_params
                .channels
                .unwrap_or(Default::default())
                .count(),
        )
    };
    let codec = codec_name(track.codec_params.codec);
    let duration_secs = track_duration_secs(&track, sample_rate, file_size);
    let bitrate = if duration_secs > 0.0 {
        Some((file_size as f64 * 8.0 / duration_secs / 1000.0) as u32)
    } else {
        None
    };
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate,
        channels,
        duration_secs,
        codec,
        file_size,
        bitrate,
    })
}

fn ape_pcm_to_f32(
    bytes: &[u8],
    bits_per_sample: u16,
    signed_8bit: bool,
    is_floating_point: bool,
) -> Result<Vec<f32>> {
    let bytes_per_sample = (bits_per_sample / 8) as usize;
    if bytes_per_sample == 0 || bytes.len() % bytes_per_sample != 0 {
        anyhow::bail!("Invalid APE PCM sample buffer");
    }
    let samples = match bits_per_sample {
        8 => bytes
            .iter()
            .map(|byte| {
                let value = if signed_8bit {
                    *byte as i8 as f32
                } else {
                    *byte as f32 - 128.0
                };
                value / 128.0
            })
            .collect(),
        16 => bytes
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0)
            .collect(),
        24 => bytes
            .chunks_exact(3)
            .map(|chunk| {
                let value =
                    (chunk[0] as i32) | ((chunk[1] as i32) << 8) | ((chunk[2] as i32) << 16);
                let value = (value << 8) >> 8;
                value as f32 / 8_388_608.0
            })
            .collect(),
        32 => bytes
            .chunks_exact(4)
            .map(|chunk| {
                let bytes = [chunk[0], chunk[1], chunk[2], chunk[3]];
                if is_floating_point {
                    f32::from_le_bytes(bytes)
                } else {
                    i32::from_le_bytes(bytes) as f32 / 2_147_483_648.0
                }
            })
            .collect(),
        _ => anyhow::bail!("Unsupported APE bit depth: {bits_per_sample}"),
    };
    Ok(samples)
}

fn decode_ape_reader(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let mut decoder = ape_decoder::ApeDecoder::new(reader.open_read()?)?;
    let info = decoder.info().clone();
    for frame in decoder.frames() {
        let frame = frame?;
        let samples = ape_pcm_to_f32(
            &frame,
            info.bits_per_sample,
            info.is_signed_8bit,
            info.is_floating_point,
        )?;
        if !samples.is_empty() && !on_chunk(samples) {
            break;
        }
    }
    Ok((info.sample_rate, info.channels))
}

fn wavpack_samples_to_f32(decoded: &wavicle::DecodedStream) -> Result<Vec<f32>> {
    if decoded.is_float {
        return Ok(decoded
            .samples
            .iter()
            .map(|sample| f32::from_bits(*sample as u32))
            .collect());
    }
    let scale = match decoded.bits_per_sample {
        8 => 128.0,
        16 => 32_768.0,
        24 => 8_388_608.0,
        32 => 2_147_483_648.0,
        bits => anyhow::bail!("Unsupported WavPack bit depth: {bits}"),
    };
    Ok(decoded
        .samples
        .iter()
        .map(|sample| *sample as f32 / scale)
        .collect())
}

fn decode_wavpack_reader(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    let decoded = wavicle::decode_stream(&bytes)?;
    let samples = wavpack_samples_to_f32(&decoded)?;
    if !samples.is_empty() {
        let _ = on_chunk(samples);
    }
    Ok((
        decoded.sample_rate,
        decoded.channels.min(u16::MAX as u32) as u16,
    ))
}

fn decode_opus_format(
    format: &mut dyn FormatReader,
    track_id: u32,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<()> {
    let mut opus_decoder = OpusDecoder::new(48000, 2)?;
    let mut pcm_buffer = vec![0f32; 11520];
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(symphonia::core::errors::Error::IoError(error))
                if error.kind() == io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if packet.track_id() != track_id || packet.data.is_empty() {
            continue;
        }
        if let Ok(count) = opus_decoder.decode(&packet.data, 5760, &mut pcm_buffer) {
            let mut samples = Vec::with_capacity(count * 2);
            for value in &pcm_buffer[..count * 2] {
                samples.push(value.clamp(-1.0, 1.0));
            }
            if !samples.is_empty() && !on_chunk(samples) {
                break;
            }
        }
    }
    Ok(())
}

pub(crate) fn decode_audio_chunks_reader(
    path: &Path,
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    if blr_support::is_source(path) {
        return blr_support::decode_chunks(reader, on_chunk);
    }
    if is_oac_source(path) || (is_ogg_source(path) && contains_oac_ogg_stream(reader)) {
        return decode_oac_reader(reader, on_chunk);
    }
    if celt_support::is_source(path)
        || (is_ogg_source(path) && celt_support::contains_ogg_stream(reader))
    {
        return celt_support::decode_chunks(reader, on_chunk);
    }
    if taa_support::is_source(path) {
        return taa_support::decode_chunks(reader, on_chunk);
    }
    if openfrog_support::is_source(path) {
        return openfrog_support::decode_chunks(path, reader, on_chunk);
    }
    if mp3_support::is_source(path) {
        return mp3_support::decode_chunks(reader, on_chunk);
    }
    if aac::is_source(path) {
        return aac::decode_raw(reader, on_chunk);
    }
    if nihav_support::is_source(path) {
        return nihav_support::decode_chunks(reader, on_chunk);
    }
    if tracker_support::is_source(path) {
        return tracker_support::decode_chunks(path, reader, on_chunk);
    }
    if oxideav_support::is_source(path) {
        return oxideav_support::decode_chunks(path, reader, on_chunk);
    }
    if is_dsd_source(path) {
        return decode_dsd_reader(path, reader, on_chunk);
    }
    if is_vqf_source(path) {
        return decode_vqf_reader(reader, on_chunk);
    }
    if is_bonk_source(path) {
        return decode_bonk_reader(reader, on_chunk);
    }
    if is_ape_source(path) {
        return decode_ape_reader(reader, on_chunk);
    }
    if is_wavpack_source(path) {
        return decode_wavpack_reader(reader, on_chunk);
    }
    if is_opus_source(path) {
        let mut packet_reader = PacketReader::new(BufReader::new(reader.open_read()?));
        let mut opus_decoder = OpusDecoder::new(48000, 2)?;
        let mut pcm_buffer = vec![0f32; 11520];
        let mut header_packets_skipped = 0;
        let mut is_decoding = false;
        while let Some(packet) = packet_reader.read_packet()? {
            if packet.data.is_empty() {
                continue;
            }
            if !is_decoding {
                header_packets_skipped += 1;
                if header_packets_skipped >= 3 {
                    is_decoding = true;
                }
                continue;
            }
            if let Ok(count) = opus_decoder.decode(&packet.data, 5760, &mut pcm_buffer) {
                let mut samples = Vec::with_capacity(count * 2);
                for value in &pcm_buffer[..count * 2] {
                    samples.push(value.clamp(-1.0, 1.0));
                }
                if !samples.is_empty() && !on_chunk(samples) {
                    break;
                }
            }
        }
        return Ok((48000, 2));
    }

    let mss = MediaSourceStream::new(reader.open_media_source()?, Default::default());
    let hint = probe_hint(path);
    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut format = probed.format;
    let track = find_audio_track(format.as_ref()).context("No audio track found")?;
    let track_id = track.id;
    if aac::is_aac_track(&track) {
        return aac::decode_container(format.as_mut(), &track, on_chunk);
    }
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44100);
    let channels = channel_count_or_stereo(
        track
            .codec_params
            .channels
            .unwrap_or(Default::default())
            .count(),
    );
    if track.codec_params.codec == CODEC_TYPE_OPUS {
        decode_opus_format(format.as_mut(), track_id, on_chunk)?;
        return Ok((48000, 2));
    }
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(symphonia::core::errors::Error::IoError(error))
                if error.kind() == io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(symphonia::core::errors::Error::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => continue,
        };
        let samples = convert_audio_buffer(decoded, channels);
        if !samples.is_empty() && !on_chunk(samples) {
            break;
        }
    }
    Ok((sample_rate, channels))
}

fn decode_dsd_reader(
    path: &Path,
    source_reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let dsd_input = open_dsd_reader(path, source_reader)?;
    let sample_rate = dsd_input.reader().dsd_rate() as u32 * dsd_reader::DSD_64_RATE;
    let channels = dsd_input.reader().channels_num();
    let mut decimator = dsd_pcm::Decimator::new(sample_rate, channels)
        .map_err(anyhow::Error::msg)?
        .with_bit_order(dsd_pcm::BitOrder::MsbFirst);
    let mut pcm = Vec::new();
    for (_, channel_bytes) in dsd_input
        .reader()
        .planar_iter(false, None)
        .map_err(|error| anyhow::anyhow!("{error}"))?
    {
        let planar: Vec<&[u8]> = channel_bytes.iter().map(|bytes| bytes.as_ref()).collect();
        decimator
            .process_planar(&planar, &mut pcm)
            .map_err(anyhow::Error::msg)?;
        if !pcm.is_empty() {
            let chunk: Vec<f32> = pcm.drain(..).map(|sample| sample as f32).collect();
            if !on_chunk(chunk) {
                return Ok((decimator.output_rate(), channels as u16));
            }
        }
    }
    decimator.finish(&mut pcm);
    if !pcm.is_empty() {
        let chunk: Vec<f32> = pcm.into_iter().map(|sample| sample as f32).collect();
        let _ = on_chunk(chunk);
    }
    Ok((decimator.output_rate(), channels as u16))
}

fn decode_vqf_reader(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let mut vqf_reader = twinvq::VqfReader::new(reader.open_read()?)?;
    let sample_rate = vqf_reader.info().sample_rate;
    let channels = vqf_reader.info().channels as u16;
    let mut decoder = vqf_reader.decoder()?;
    let mut packet = Vec::new();
    while vqf_reader.read_packet(&mut packet)? {
        if let Some(frame) = decoder.decode_packet(&packet)? {
            let mut samples = Vec::with_capacity(frame.samples * frame.channels);
            for index in 0..frame.samples {
                for channel in 0..frame.channels {
                    samples.push(frame.data[channel * frame.samples + index]);
                }
            }
            if !samples.is_empty() && !on_chunk(samples) {
                break;
            }
        }
    }
    Ok((sample_rate, channels))
}

fn decode_bonk_reader(
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let mut decoder = bonk::Decoder::new(reader.open_read()?)?;
    let sample_rate = decoder.info().sample_rate;
    let channels = decoder.info().channels;
    let mut buffer = [0i16; 8192];
    loop {
        let count = decoder.read_samples(&mut buffer)?;
        if count == 0 {
            break;
        }
        let samples: Vec<f32> = buffer[..count]
            .iter()
            .map(|&sample| f32::from(sample) / 32_768.0)
            .collect();
        if !samples.is_empty() && !on_chunk(samples) {
            break;
        }
    }
    Ok((sample_rate, u16::from(channels)))
}

fn load_opus_reader(reader: &SourceReader) -> Result<(Vec<f32>, u32, u16)> {
    let mut packet_reader = PacketReader::new(BufReader::new(reader.open_read()?));
    let mut opus_decoder = OpusDecoder::new(48000, 2)?;
    let mut pcm_buffer = vec![0f32; 11520];
    let mut all_samples = Vec::new();
    let mut header_packets_skipped = 0;
    let mut is_decoding = false;
    while let Ok(Some(packet)) = packet_reader.read_packet() {
        if packet.data.is_empty() {
            continue;
        }
        if !is_decoding {
            header_packets_skipped += 1;
            if header_packets_skipped >= 3 {
                is_decoding = true;
            }
            continue;
        }
        if let Ok(cnt) = opus_decoder.decode(&packet.data, 5760, &mut pcm_buffer) {
            for value in &pcm_buffer[..cnt * 2] {
                all_samples.push(value.clamp(-1.0, 1.0));
            }
        }
    }
    Ok((all_samples, 48000, 2))
}

fn load_audio_reader(path: &Path, reader: &SourceReader) -> Result<(Vec<f32>, u32, u16)> {
    let mut samples = Vec::new();
    let (sample_rate, channels) = decode_audio_chunks_reader(path, reader, |chunk| {
        samples.extend(chunk);
        true
    })?;
    Ok((samples, sample_rate, channels))
}

fn convert_audio_buffer(buffer: AudioBufferRef, target_channels: u16) -> Vec<f32> {
    match buffer {
        AudioBufferRef::F32(buf) => {
            let ch = buf.spec().channels.count();
            let smp = buf.chan(0).len();
            let mut out = Vec::with_capacity(smp * target_channels as usize);
            for i in 0..smp {
                if ch == 1 {
                    let s = buf.chan(0)[i];
                    out.push(s);
                    if target_channels == 2 {
                        out.push(s);
                    }
                } else {
                    for c in 0..ch.min(target_channels as usize) {
                        out.push(buf.chan(c)[i]);
                    }
                }
            }
            out
        }
        AudioBufferRef::S16(buf) => {
            let ch = buf.spec().channels.count();
            let smp = buf.chan(0).len();
            let mut out = Vec::with_capacity(smp * target_channels as usize);
            for i in 0..smp {
                if ch == 1 {
                    let s = buf.chan(0)[i] as f32 / 32768.0;
                    out.push(s);
                    if target_channels == 2 {
                        out.push(s);
                    }
                } else {
                    for c in 0..ch.min(target_channels as usize) {
                        out.push(buf.chan(c)[i] as f32 / 32768.0);
                    }
                }
            }
            out
        }
        AudioBufferRef::S32(buf) => {
            let ch = buf.spec().channels.count();
            let smp = buf.chan(0).len();
            let mut out = Vec::with_capacity(smp * target_channels as usize);
            for i in 0..smp {
                if ch == 1 {
                    let s = buf.chan(0)[i] as f32 / 2147483648.0;
                    out.push(s);
                    if target_channels == 2 {
                        out.push(s);
                    }
                } else {
                    for c in 0..ch.min(target_channels as usize) {
                        out.push(buf.chan(c)[i] as f32 / 2147483648.0);
                    }
                }
            }
            out
        }
        AudioBufferRef::U8(buf) => {
            let ch = buf.spec().channels.count();
            let smp = buf.chan(0).len();
            let mut out = Vec::with_capacity(smp * target_channels as usize);
            for i in 0..smp {
                if ch == 1 {
                    let s = (buf.chan(0)[i] as f32 - 128.0) / 128.0;
                    out.push(s);
                    if target_channels == 2 {
                        out.push(s);
                    }
                } else {
                    for c in 0..ch.min(target_channels as usize) {
                        out.push((buf.chan(c)[i] as f32 - 128.0) / 128.0);
                    }
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn send_stream_chunk(
    sender: &mpsc::SyncSender<Vec<f32>>,
    chunk: &[f32],
    stop: &AtomicBool,
) -> bool {
    let mut pending = chunk.to_vec();
    loop {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        match sender.try_send(pending) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(data)) => {
                pending = data;
                thread::sleep(Duration::from_millis(5));
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return false,
        }
    }
}

struct HttpStreamReader {
    receiver: Mutex<mpsc::Receiver<Result<Vec<u8>, String>>>,
    current: std::io::Cursor<Vec<u8>>,
    stop: Arc<AtomicBool>,
}

impl Read for HttpStreamReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let count = self.current.read(buffer)?;
            if count > 0 {
                return Ok(count);
            }
            if self.stop.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Other, "stream stopped"));
            }
            match self
                .receiver
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(100))
            {
                Ok(Ok(chunk)) => self.current = std::io::Cursor::new(chunk),
                Ok(Err(error)) => return Err(io::Error::new(io::ErrorKind::Other, error)),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
    }
}

pub(crate) fn play_stream(
    url: String,
    volume: Arc<Mutex<f32>>,
    stop_flag: Arc<AtomicBool>,
    position: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
    metadata: Arc<Mutex<Option<String>>>,
    equalizer: Arc<Mutex<EqualizerSettings>>,
    filters: Arc<Mutex<FilterChain>>,
    output_device: Option<audio_output::OutputDeviceSelection>,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(15))
        .http1_only()
        .user_agent("Mozilla/5.0 (compatible; TeMS-Player/0.2)")
        .build()?;
    let request_url = reqwest::Url::parse(&url)?;
    anyhow::ensure!(
        request_url.scheme() == "http" || request_url.scheme() == "https",
        "Only HTTP(S) radio URLs are supported"
    );
    let (network_tx, network_rx) = mpsc::sync_channel::<Result<Vec<u8>, String>>(4);
    let (headers_tx, headers_rx) = mpsc::channel::<Result<(u16, String, String), String>>();
    let network_stop = stop_flag.clone();
    let network_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let _network_handle = thread::spawn(move || {
        network_runtime.block_on(async move {
            let response = tokio::select! {
                response = client
                    .get(request_url.clone())
                    .header(reqwest::header::ACCEPT, "audio/*, application/octet-stream;q=0.9, */*;q=0.8")
                    .send() => match response {
                    Ok(response) => response,
                    Err(error) => {
                        let mut details = format!("Could not connect to radio: {error}");
                        if let Some(cause) = std::error::Error::source(&error) {
                            details.push_str(&format!("; cause: {cause}"));
                        }
                        let _ = headers_tx.send(Err(details));
                        return;
                    }
                },
                _ = async {
                    while !network_stop.load(Ordering::Relaxed) {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                } => {
                    let _ = headers_tx.send(Err("stream stopped".to_string()));
                    return;
                }
            };
            let status = response.status().as_u16();
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();
            let final_url = response.url().clone();
            if headers_tx
                .send(Ok((status, content_type, final_url.to_string())))
                .is_err()
            {
                return;
            }
            let mut stream = response.bytes_stream();
            while !network_stop.load(Ordering::Relaxed) {
                match stream.next().await {
                    Some(Ok(bytes)) => {
                        let mut pending = Ok(bytes.to_vec());
                        loop {
                            if network_stop.load(Ordering::Relaxed) {
                                return;
                            }
                            match network_tx.try_send(pending) {
                                Ok(()) => break,
                                Err(mpsc::TrySendError::Full(data)) => {
                                    pending = data;
                                    tokio::time::sleep(Duration::from_millis(5)).await;
                                }
                                Err(mpsc::TrySendError::Disconnected(_)) => return,
                            }
                        }
                    }
                    Some(Err(error)) => {
                        let _ = network_tx.try_send(Err(error.to_string()));
                        return;
                    }
                    None => return,
                }
            }
        });
    });
    let (status, content_type, final_url) = headers_rx
        .recv_timeout(Duration::from_secs(20))
        .context("Timed out connecting to radio stream")?
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    anyhow::ensure!(status >= 200 && status < 300, "HTTP status {status}");
    let final_url = reqwest::Url::parse(&final_url)?;
    anyhow::ensure!(
        !url.to_ascii_lowercase().contains(".m3u8")
            && !final_url.path().to_ascii_lowercase().ends_with(".m3u8")
            && !content_type.contains("mpegurl"),
        "HLS playlists are not supported"
    );
    let url_path = final_url.path().to_ascii_lowercase();
    let mut hint = Hint::new();
    if let Some(extension) = Path::new(&url_path)
        .extension()
        .and_then(|ext| ext.to_str())
    {
        hint.with_extension(extension);
    }
    let reader = HttpStreamReader {
        receiver: Mutex::new(network_rx),
        current: std::io::Cursor::new(Vec::new()),
        stop: stop_flag.clone(),
    };
    let mss = MediaSourceStream::new(Box::new(ReadOnlySource::new(reader)), Default::default());
    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut format = probed.format;
    let track = find_audio_track(format.as_ref()).context("No supported audio track found")?;
    let track_id = track.id;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let device = audio_output::resolve_output_device(output_device.as_ref())
        .context("No audio output device available")?;
    let config = device.default_output_config()?;
    let output_rate = config.sample_rate().0;
    let output_channels = config.channels() as usize;
    let stream_config: cpal::StreamConfig = config.into();
    let max_buffer_samples = output_rate as usize * output_channels * 3;
    let chunk_capacity =
        (max_buffer_samples / (output_rate as usize / 4 * output_channels).max(1)).clamp(1, 16);
    let (chunk_tx, chunk_rx) = mpsc::sync_channel::<Vec<f32>>(chunk_capacity);
    let callback_stop = stop_flag.clone();
    let callback_position = position.clone();
    let callback_pause = paused.clone();
    let callback_volume = volume.clone();
    let callback_equalizer = equalizer.clone();
    let callback_filters = filters.clone();
    let mut equalizer_processor = EqualizerProcessor::new(output_rate, output_channels);
    let mut filter_processor = AudioFilterProcessor::new(output_rate, output_channels);
    let mut current = Vec::<f32>::new();
    let mut cursor = 0usize;
    let mut ended = false;
    let producer_done = Arc::new(AtomicBool::new(false));
    let callback_done = producer_done.clone();
    let output_stream = device.build_output_stream(
        &stream_config,
        move |data: &mut [f32], _| {
            if callback_stop.load(Ordering::Relaxed) || callback_pause.load(Ordering::Relaxed) {
                data.fill(0.0);
                return;
            }
            let gain = *callback_volume.lock().unwrap();
            let mut written = 0;
            while written < data.len() {
                if cursor >= current.len() {
                    match chunk_rx.try_recv() {
                        Ok(chunk) => {
                            current = chunk;
                            cursor = 0;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            ended = true;
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                    }
                }
                let count = (data.len() - written).min(current.len() - cursor);
                for index in 0..count {
                    data[written + index] = current[cursor + index] * gain;
                }
                cursor += count;
                written += count;
            }
            data[written..].fill(0.0);
            let settings = *callback_equalizer.lock().unwrap();
            equalizer_processor.process(data, output_channels, settings);
            let filter_chain = callback_filters.lock().unwrap();
            filter_processor.process(data, output_channels, &filter_chain);
            if ended && cursor >= current.len() && callback_done.load(Ordering::Relaxed) {
                callback_position.store(usize::MAX, Ordering::Relaxed);
            }
            if callback_position.load(Ordering::Relaxed) != usize::MAX {
                callback_position.fetch_add(
                    written / output_channels * 1000 / output_rate as usize,
                    Ordering::Relaxed,
                );
            }
            let _ = ended;
        },
        |error| eprintln!("Audio stream error: {error}"),
        None,
    )?;
    output_stream.play()?;
    let mut first_audio = true;
    while !stop_flag.load(Ordering::Relaxed) {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(symphonia::core::errors::Error::IoError(error))
                if error.kind() == io::ErrorKind::UnexpectedEof =>
            {
                break
            }
            Err(error) => return Err(error.into()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(symphonia::core::errors::Error::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => continue,
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let sample_rate = spec.rate;
        if first_audio {
            *metadata.lock().unwrap() = Some(format!(
                "{} · {} Hz · {} channels · live",
                codec_name(track.codec_params.codec),
                sample_rate,
                channels
            ));
            first_audio = false;
        }
        let pcm = convert_audio_buffer(decoded, channels as u16);
        let frames = pcm.len() / channels;
        if frames == 0 {
            continue;
        }
        let ratio = sample_rate as f64 / output_rate as f64;
        let output_frames = (frames as f64 / ratio) as usize;
        let mut converted = Vec::with_capacity(output_frames * output_channels);
        for frame in 0..output_frames {
            let source_frame = ((frame as f64 * ratio) as usize).min(frames.saturating_sub(1));
            for channel in 0..output_channels {
                let sample = if channels == 1 {
                    pcm[source_frame]
                } else {
                    pcm[source_frame * channels + channel.min(channels - 1)]
                };
                converted.push(sample);
            }
        }
        let chunk_size = (output_rate as usize / 4 * output_channels).max(output_channels);
        for chunk in converted.chunks(chunk_size) {
            if !send_stream_chunk(&chunk_tx, chunk, &stop_flag) {
                break;
            }
        }
    }
    producer_done.store(true, Ordering::Relaxed);
    drop(chunk_tx);
    while !stop_flag.load(Ordering::Relaxed) && position.load(Ordering::Relaxed) != usize::MAX {
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn format_time(seconds: f64) -> String {
    let m = (seconds / 60.0) as u64;
    let s = (seconds % 60.0) as u64;
    format!("{:02}:{:02}", m, s)
}

fn show_help() {
    println!(
        "{}",
        style("\n╔═══════════════════════════════════════════╗").cyan()
    );
    println!(
        "{}",
        style("║                Controls                   ║").cyan()
    );
    println!(
        "{}",
        style("╚═══════════════════════════════════════════╝").cyan()
    );
    println!("  {} Space   : Play/Pause", style("•").green());
    println!("  {} n / ↓   : Next track", style("•").green());
    println!("  {} p / ↑   : Previous track", style("•").green());
    println!("  {} ← / →   : Seek -5s / +5s", style("•").green());
    println!("  {} + / =   : Increase volume", style("•").green());
    println!("  {} -       : Decrease volume", style("•").green());
    println!("  {} i       : Show current file info", style("•").green());
    println!(
        "  {} l       : Show playlist (up to 500 files)",
        style("•").green()
    );
    println!("  {} g <num> : Go to track number", style("•").green());
    println!(
        "  {} / <text> : Search in playlist (up to 200 results)",
        style("•").green()
    );
    println!("  {} s       : Toggle shuffle mode", style("•").green());
    println!("  {} r       : Toggle repeat mode", style("•").green());
    println!("  {} h       : Show this help", style("•").green());
    println!("  {} q       : Quit", style("•").green());
    println!("");
}

fn show_playlist(playlist: &[PathBuf], current_index: usize, term_width: usize) {
    println!(
        "{}",
        style("\n╔═══════════════════════════════════════════╗").cyan()
    );
    println!(
        "{}",
        style("║              Playlist (500 max)           ║").cyan()
    );
    println!(
        "{}",
        style("╚═══════════════════════════════════════════╝").cyan()
    );
    let start = if current_index > 250 {
        current_index - 250
    } else {
        0
    };
    let end = (start + 500).min(playlist.len());
    for i in start..end {
        let marker = if i == current_index { "▶" } else { " " };
        let num = format!("{:3}", i + 1);
        let name = source::display_name(&playlist[i])
            .unwrap_or_else(|| source::display_location(&playlist[i]));
        let path_str = source::display_location(&playlist[i]);
        let max_path_len = term_width.saturating_sub(30);
        let display_path = if path_str.len() > max_path_len {
            format!("...{}", &path_str[path_str.len() - max_path_len + 3..])
        } else {
            path_str.to_string()
        };
        println!(
            "  {} {}. {} {}",
            style(marker).green().bold(),
            style(num).dim(),
            style(name).white(),
            style(display_path).dim()
        );
    }
    if playlist.len() > end {
        println!("  ... and {} more", playlist.len() - end);
    }
    println!("");
}

fn show_search_results(results: &[(usize, String)], _term_width: usize) {
    println!(
        "{}",
        style("\n╔═══════════════════════════════════════════╗").cyan()
    );
    println!(
        "{}",
        style("║           Search Results (200 max)         ║").cyan()
    );
    println!(
        "{}",
        style("╚═══════════════════════════════════════════╝").cyan()
    );
    for (idx, name) in results.iter().take(200) {
        let num = format!("{:3}", idx + 1);
        println!("  {}. {}", style(num).dim(), style(name).white());
    }
    if results.len() > 200 {
        println!("  ... and {} more results", results.len() - 200);
    }
    println!("");
}

fn show_file_info(info: &FileInfo, current_time: f64, term_width: usize) {
    let duration_str = format_time(info.duration_secs);
    let current_str = format_time(current_time);
    let channel_str = match info.channels {
        1 => "Mono",
        2 => "Stereo",
        _ => "Multi",
    };
    let size_str = if info.file_size < 1024 {
        format!("{} B", info.file_size)
    } else if info.file_size < 1048576 {
        format!("{:.1} KB", info.file_size as f64 / 1024.0)
    } else {
        format!("{:.1} MB", info.file_size as f64 / 1048576.0)
    };
    let bitrate_str = info
        .bitrate
        .map_or("N/A".to_string(), |b| format!("{} kbps", b));
    let path_str = source::display_location(&info.path);
    let max_path_len = term_width.saturating_sub(30);
    let display_path = if path_str.len() > max_path_len {
        format!("...{}", &path_str[path_str.len() - max_path_len + 3..])
    } else {
        path_str.to_string()
    };
    println!(
        "{}",
        style("\n╔═══════════════════════════════════════════╗").cyan()
    );
    println!(
        "{}",
        style("║              File Information             ║").cyan()
    );
    println!(
        "{}",
        style("╚═══════════════════════════════════════════╝").cyan()
    );
    println!(
        "  {} {}",
        style("Name:").bold(),
        source::display_name(&info.path).unwrap_or_else(|| source::display_location(&info.path))
    );
    println!("  {} {}", style("Path:").bold(), display_path);
    println!("  {} {}", style("Codec:").bold(), info.codec);
    println!(
        "  {} {}",
        style("Sample Rate:").bold(),
        format!("{} Hz", info.sample_rate)
    );
    println!("  {} {}", style("Channels:").bold(), channel_str);
    println!("  {} {}", style("Size:").bold(), size_str);
    println!("  {} {}", style("Bitrate:").bold(), bitrate_str);
    println!("  {} {}", style("Duration:").bold(), duration_str);
    println!("  {} {}", style("Position:").bold(), current_str);
    println!("");
}

fn search_playlist(playlist: &[PathBuf], query: &str) -> Vec<(usize, String)> {
    let query_lower = query.to_lowercase();
    let words: Vec<&str> = query_lower.split_whitespace().collect();
    let mut results = Vec::new();
    for (idx, path) in playlist.iter().enumerate() {
        let name = source::display_name(path)
            .unwrap_or_else(|| source::display_location(path))
            .to_lowercase();
        let path_str = source::display_location(path).to_lowercase();
        let matches = if words.is_empty() {
            name.contains(&query_lower) || path_str.contains(&query_lower)
        } else {
            words
                .iter()
                .all(|word| name.contains(word) || path_str.contains(word))
        };
        if matches {
            results.push((
                idx,
                source::display_name(path).unwrap_or_else(|| source::display_location(path)),
            ));
        }
    }
    results
}

fn get_random_index(current: usize, playlist_len: usize) -> usize {
    let mut rng = thread_rng();
    let candidates: Vec<usize> = (0..playlist_len).filter(|&i| i != current).collect();
    if candidates.is_empty() {
        current
    } else {
        *candidates.choose(&mut rng).unwrap()
    }
}

fn read_input(
    rx: &mpsc::Receiver<console::Key>,
    prompt: &str,
    timeout: Duration,
) -> Option<String> {
    print!("\r\x1b[2K{}", prompt);
    io::stdout().flush().ok();
    let mut result = String::new();
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(key) => match key {
                console::Key::Char(c) if c.is_ascii_digit() => {
                    result.push(c);
                    print!("{}", c);
                    io::stdout().flush().ok();
                }
                console::Key::Enter => {
                    print!("\r\x1b[2K");
                    io::stdout().flush().ok();
                    return Some(result);
                }
                console::Key::Char('q') => {
                    print!("\r\x1b[2K");
                    io::stdout().flush().ok();
                    return None;
                }
                _ => {}
            },
            Err(_) => continue,
        }
    }
    print!("\r\x1b[2K");
    io::stdout().flush().ok();
    None
}

fn read_search(rx: &mpsc::Receiver<console::Key>) -> Option<String> {
    print!("\r\x1b[2K{} Search: ", SEARCH);
    io::stdout().flush().ok();
    let mut result = String::new();
    while let Ok(key) = rx.recv_timeout(Duration::from_secs(30)) {
        match key {
            console::Key::Char(c) if c.is_ascii_graphic() || c == ' ' => {
                result.push(c);
                print!("{}", c);
                io::stdout().flush().ok();
            }
            console::Key::Char(c) if c == '\x08' || c == '\x7f' => {
                result.pop();
                print!("\r\x1b[2K{} Search: {}", SEARCH, result);
                io::stdout().flush().ok();
            }
            console::Key::Enter => {
                print!("\r\x1b[2K");
                io::stdout().flush().ok();
                if result.is_empty() {
                    return None;
                }
                return Some(result);
            }
            console::Key::Escape => {
                print!("\r\x1b[2K");
                io::stdout().flush().ok();
                return None;
            }
            _ => {}
        }
    }
    print!("\r\x1b[2K");
    io::stdout().flush().ok();
    None
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct EqualizerSettings {
    bands: [f32; 10],
    preamp: f32,
    bypass: bool,
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        Self {
            bands: [0.0; 10],
            preamp: 0.0,
            bypass: false,
        }
    }
}

/// One adjustable knob shown in the filter window.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FilterParam {
    pub(crate) name: &'static str,
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) default: f32,
    pub(crate) unit: &'static str,
    pub(crate) logarithmic: bool,
    pub(crate) integer: bool,
}

const fn hz(name: &'static str, default: f32, min: f32, max: f32) -> FilterParam {
    FilterParam {
        name,
        min,
        max,
        default,
        unit: "Hz",
        logarithmic: true,
        integer: false,
    }
}
const fn db(name: &'static str, default: f32, min: f32, max: f32) -> FilterParam {
    FilterParam {
        name,
        min,
        max,
        default,
        unit: "dB",
        logarithmic: false,
        integer: false,
    }
}
const fn ms(name: &'static str, default: f32, min: f32, max: f32) -> FilterParam {
    FilterParam {
        name,
        min,
        max,
        default,
        unit: "ms",
        logarithmic: false,
        integer: false,
    }
}
const fn ratio(name: &'static str, default: f32, min: f32, max: f32) -> FilterParam {
    FilterParam {
        name,
        min,
        max,
        default,
        unit: "",
        logarithmic: false,
        integer: false,
    }
}
const fn integer(name: &'static str, default: f32, min: f32, max: f32) -> FilterParam {
    FilterParam {
        name,
        min,
        max,
        default,
        unit: "",
        logarithmic: false,
        integer: true,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FilterKind {
    #[default]
    None,
    LowPass,
    HighPass,
    BandPass,
    Notch,
    Peaking,
    LowShelf,
    HighShelf,
    Echo,
    Reverb,
    Chorus,
    Flanger,
    Phaser,
    Tremolo,
    Vibrato,
    Compressor,
    Limiter,
    NoiseGate,
    Bitcrusher,
    TapeSaturation,
    StereoWidener,
    Vinyl,
}

macro_rules! filter_params {
    ($($param:expr),* $(,)?) => {{
        static PARAMS: &[FilterParam] = &[$($param),*];
        PARAMS
    }};
}

impl FilterKind {
    pub(crate) const CLASSIC: [FilterKind; 7] = [
        Self::LowPass,
        Self::HighPass,
        Self::BandPass,
        Self::Notch,
        Self::Peaking,
        Self::LowShelf,
        Self::HighShelf,
    ];
    pub(crate) const EFFECTS: [FilterKind; 14] = [
        Self::Echo,
        Self::Reverb,
        Self::Chorus,
        Self::Flanger,
        Self::Phaser,
        Self::Tremolo,
        Self::Vibrato,
        Self::Compressor,
        Self::Limiter,
        Self::NoiseGate,
        Self::Bitcrusher,
        Self::TapeSaturation,
        Self::StereoWidener,
        Self::Vinyl,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::None => "No filter",
            Self::LowPass => "Low-pass",
            Self::HighPass => "High-pass",
            Self::BandPass => "Band-pass",
            Self::Notch => "Notch",
            Self::Peaking => "Peaking EQ",
            Self::LowShelf => "Low shelf",
            Self::HighShelf => "High shelf",
            Self::Echo => "Echo",
            Self::Reverb => "Reverb",
            Self::Chorus => "Chorus",
            Self::Flanger => "Flanger",
            Self::Phaser => "Phaser",
            Self::Tremolo => "Tremolo",
            Self::Vibrato => "Vibrato",
            Self::Compressor => "Compressor",
            Self::Limiter => "Limiter",
            Self::NoiseGate => "Noise gate",
            Self::Bitcrusher => "Bitcrusher",
            Self::TapeSaturation => "Tape saturation",
            Self::StereoWidener => "Stereo widener",
            Self::Vinyl => "Vinyl",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::None => "Normal playback with no filter or effect applied.",
            Self::LowPass => {
                "Keeps the frequencies below the cutoff and attenuates everything above it. Useful to tame hiss or bright recordings."
            }
            Self::HighPass => {
                "Keeps the frequencies above the cutoff and removes the low end. Useful to remove rumble or reinforce voices."
            }
            Self::BandPass => {
                "Keeps a band around the centre frequency and attenuates both sides. Q controls how narrow the band is."
            }
            Self::Notch => {
                "Removes a narrow band around the centre frequency. Useful against a hum or a resonant whistle."
            }
            Self::Peaking => {
                "Boosts or cuts a band around the centre frequency. Q sets the width and Gain sets the amount."
            }
            Self::LowShelf => {
                "Boosts or cuts all frequencies below the shelf frequency, leaving the rest flat."
            }
            Self::HighShelf => {
                "Boosts or cuts all frequencies above the shelf frequency, leaving the rest flat."
            }
            Self::Echo => {
                "Single-tap delay with feedback. Delay sets the spacing, Feedback the number of repeats and Mix the wet level."
            }
            Self::Reverb => {
                "Schroeder algorithmic reverb. Room size and damping shape the tail; Wet and Dry set the blend."
            }
            Self::Chorus => {
                "Short modulated delays that thicken the sound. Voices, base delay, depth, rate and mix are adjustable."
            }
            Self::Flanger => {
                "Short swept delay with feedback. Creates the classic jet-plane sweeping comb effect."
            }
            Self::Phaser => {
                "Cascaded all-pass sections swept by an LFO. Stages, rate, depth, feedback and mix are adjustable."
            }
            Self::Tremolo => {
                "Sine-wave amplitude modulation. Rate sets the speed and Depth the amount of volume movement."
            }
            Self::Vibrato => {
                "Sine-wave pitch modulation. Rate sets the speed and Depth the amount of pitch movement."
            }
            Self::Compressor => {
                "Peak compressor with soft knee and make-up gain. Reduces loud peaks and evens out the level."
            }
            Self::Limiter => {
                "Brickwall peak limiter with optional look-ahead. Prevents peaks from exceeding the ceiling."
            }
            Self::NoiseGate => {
                "Silences the signal below the threshold. Attack, release and hold control how quickly it opens and closes."
            }
            Self::Bitcrusher => {
                "Reduces the bit depth and the sample rate for a lo-fi, crunchy sound."
            }
            Self::TapeSaturation => {
                "Soft-clip waveshaper with asymmetric drive. Adds warmth and harmonics without hard clipping."
            }
            Self::StereoWidener => {
                "Mid/side stereo width control. 0 is mono, 1 is unchanged and 2 is extra wide."
            }
            Self::Vinyl => {
                "Vinyl and cassette character from the doux project: wow and flutter, tone limiting, hiss and gentle saturation. Type 0 is dull, 1 is clear and 2 is cassette."
            }
        }
    }

    pub(crate) fn params(self) -> &'static [FilterParam] {
        match self {
            Self::None => filter_params![],
            Self::LowPass => filter_params![
                hz("Cutoff", 8000.0, 20.0, 20000.0),
                ratio("Q", 0.707, 0.1, 10.0),
            ],
            Self::HighPass => filter_params![
                hz("Cutoff", 120.0, 20.0, 20000.0),
                ratio("Q", 0.707, 0.1, 10.0),
            ],
            Self::BandPass => filter_params![
                hz("Centre", 1000.0, 20.0, 20000.0),
                ratio("Q", 1.0, 0.1, 20.0),
            ],
            Self::Notch => filter_params![
                hz("Centre", 1000.0, 20.0, 20000.0),
                ratio("Q", 4.0, 0.1, 30.0),
            ],
            Self::Peaking => filter_params![
                hz("Centre", 1000.0, 20.0, 20000.0),
                ratio("Q", 1.0, 0.1, 20.0),
                db("Gain", 0.0, -24.0, 24.0),
            ],
            Self::LowShelf => filter_params![
                hz("Frequency", 200.0, 20.0, 20000.0),
                ratio("Q", 0.707, 0.1, 10.0),
                db("Gain", 0.0, -24.0, 24.0),
            ],
            Self::HighShelf => filter_params![
                hz("Frequency", 4000.0, 20.0, 20000.0),
                ratio("Q", 0.707, 0.1, 10.0),
                db("Gain", 0.0, -24.0, 24.0),
            ],
            Self::Echo => filter_params![
                ms("Delay", 350.0, 1.0, 2000.0),
                ratio("Feedback", 0.35, 0.0, 0.95),
                ratio("Mix", 0.3, 0.0, 1.0),
            ],
            Self::Reverb => filter_params![
                ratio("Room size", 0.6, 0.0, 1.0),
                ratio("Damping", 0.5, 0.0, 1.0),
                ratio("Wet", 0.3, 0.0, 1.0),
                ratio("Dry", 0.7, 0.0, 1.0),
            ],
            Self::Chorus => filter_params![
                integer("Voices", 2.0, 1.0, 4.0),
                ms("Base delay", 20.0, 5.0, 50.0),
                ms("Depth", 5.0, 0.0, 20.0),
                hz("Rate", 0.8, 0.05, 5.0),
                ratio("Mix", 0.5, 0.0, 1.0),
            ],
            Self::Flanger => filter_params![
                hz("Rate", 0.3, 0.05, 5.0),
                ms("Depth", 2.5, 0.1, 10.0),
                ratio("Feedback", 0.5, 0.0, 0.95),
                ratio("Mix", 0.5, 0.0, 1.0),
            ],
            Self::Phaser => filter_params![
                integer("Stages", 4.0, 2.0, 12.0),
                hz("Rate", 0.5, 0.05, 5.0),
                hz("Depth", 400.0, 50.0, 4000.0),
                ratio("Feedback", 0.3, 0.0, 0.95),
                ratio("Mix", 0.5, 0.0, 1.0),
            ],
            Self::Tremolo => {
                filter_params![hz("Rate", 5.0, 0.05, 20.0), ratio("Depth", 0.5, 0.0, 1.0),]
            }
            Self::Vibrato => {
                filter_params![hz("Rate", 5.0, 0.05, 20.0), ms("Depth", 2.0, 0.0, 10.0),]
            }
            Self::Compressor => filter_params![
                db("Threshold", -18.0, -60.0, 0.0),
                ratio("Ratio", 3.0, 1.0, 20.0),
                ms("Attack", 10.0, 0.1, 200.0),
                ms("Release", 120.0, 5.0, 2000.0),
                db("Knee", 6.0, 0.0, 24.0),
                db("Make-up", 0.0, -12.0, 24.0),
            ],
            Self::Limiter => filter_params![
                db("Ceiling", -1.0, -24.0, 0.0),
                ms("Release", 50.0, 1.0, 1000.0),
                integer("Look-ahead", 64.0, 0.0, 2048.0),
            ],
            Self::NoiseGate => filter_params![
                db("Threshold", -45.0, -90.0, 0.0),
                ms("Attack", 5.0, 0.1, 200.0),
                ms("Release", 120.0, 5.0, 2000.0),
                ms("Hold", 50.0, 0.0, 1000.0),
            ],
            Self::Bitcrusher => filter_params![
                integer("Bits", 8.0, 1.0, 16.0),
                integer("Decimation", 4.0, 1.0, 64.0),
            ],
            Self::TapeSaturation => filter_params![
                ratio("Drive", 1.5, 0.0, 10.0),
                ratio("Asymmetry", 0.2, -1.0, 1.0),
            ],
            Self::StereoWidener => filter_params![ratio("Width", 1.5, 0.0, 2.0)],
            Self::Vinyl => filter_params![
                ratio("Mix", 0.6, 0.0, 1.0),
                ratio("Wow / flutter", 0.3, 0.0, 1.0),
                ratio("Hiss", 0.2, 0.0, 1.0),
                ratio("Tone", 0.0, -1.0, 1.0),
                integer("Type", 0.0, 0.0, 2.0),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FilterSettings {
    pub(crate) kind: FilterKind,
    pub(crate) values: [f32; 6],
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            kind: FilterKind::None,
            values: [0.0; 6],
        }
    }
}

impl FilterSettings {
    pub(crate) fn for_kind(kind: FilterKind) -> Self {
        let mut values = [0.0; 6];
        for (slot, param) in values.iter_mut().zip(kind.params()) {
            *slot = param.default;
        }
        Self { kind, values }
    }

    pub(crate) fn sanitized(self) -> Self {
        let mut values = [0.0; 6];
        for (index, param) in self.kind.params().iter().enumerate() {
            values[index] = self.values[index].clamp(param.min, param.max);
        }
        Self {
            kind: self.kind,
            values,
        }
    }
}

/// An ordered chain of filters. `filters[0]` is applied first, then the next
/// entry, and so on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FilterChain {
    pub(crate) filters: Vec<FilterSettings>,
    pub(crate) effects_enabled: bool,
}

impl Default for FilterChain {
    fn default() -> Self {
        Self {
            filters: Vec::new(),
            effects_enabled: true,
        }
    }
}

impl FilterChain {
    pub(crate) fn is_empty(&self) -> bool {
        self.filters.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.filters.len()
    }

    pub(crate) fn contains(&self, kind: FilterKind) -> bool {
        self.position(kind).is_some()
    }

    pub(crate) fn position(&self, kind: FilterKind) -> Option<usize> {
        self.filters.iter().position(|filter| filter.kind == kind)
    }

    /// Adds a filter to the end of the chain and returns its position. An
    /// existing filter of the same kind is reused instead of duplicated.
    pub(crate) fn add(&mut self, kind: FilterKind) -> usize {
        if kind == FilterKind::None {
            return 0;
        }
        if let Some(index) = self.position(kind) {
            return index;
        }
        self.filters.push(FilterSettings::for_kind(kind));
        self.filters.len() - 1
    }

    pub(crate) fn remove(&mut self, index: usize) -> Option<FilterSettings> {
        (index < self.filters.len()).then(|| self.filters.remove(index))
    }

    pub(crate) fn move_filter(&mut self, from: usize, to: usize) {
        if from == to || from >= self.filters.len() || to >= self.filters.len() {
            return;
        }
        let filter = self.filters.remove(from);
        self.filters.insert(to, filter);
    }

    pub(crate) fn sanitized(self) -> Self {
        Self {
            filters: self
                .filters
                .into_iter()
                .filter(|filter| filter.kind != FilterKind::None)
                .map(FilterSettings::sanitized)
                .collect(),
            effects_enabled: self.effects_enabled,
        }
    }

    pub(crate) fn summary(&self) -> String {
        if self.filters.is_empty() {
            "No filter".to_string()
        } else {
            self.filters
                .iter()
                .map(|filter| filter.kind.label())
                .collect::<Vec<_>>()
                .join(" + ")
        }
    }
}

impl From<FilterSettings> for FilterChain {
    fn from(settings: FilterSettings) -> Self {
        if settings.kind == FilterKind::None {
            Self::default()
        } else {
            Self {
                filters: vec![settings],
                effects_enabled: true,
            }
        }
    }
}

/// One filter with its own processing state.
struct FilterStage {
    sample_rate: u32,
    channels: usize,
    settings: FilterSettings,
    biquad: Option<Biquad>,
    effect: Option<Box<dyn AudioFilter>>,
    vinyl: Vec<VinylDsp>,
    vinyl_input: Vec<Vec<f32>>,
    vinyl_output: Vec<f32>,
}

impl FilterStage {
    fn new(settings: FilterSettings, sample_rate: u32, channels: usize) -> Self {
        let mut stage = Self {
            sample_rate,
            channels,
            settings,
            biquad: None,
            effect: None,
            vinyl: Vec::new(),
            vinyl_input: Vec::new(),
            vinyl_output: Vec::new(),
        };
        stage.rebuild();
        stage
    }

    fn process(&mut self, samples: &mut [f32], channels: usize, frames: usize) {
        if let Some(biquad) = self.biquad.as_mut() {
            biquad.process_in_place(samples, channels as u16, self.sample_rate);
        } else if let Some(mut effect) = self.effect.take() {
            self.run_effect(effect.as_mut(), samples, channels, frames);
            self.effect = Some(effect);
        } else if !self.vinyl.is_empty() {
            self.run_vinyl(samples, channels, frames);
        }
    }

    fn rebuild(&mut self) {
        self.biquad = None;
        self.effect = None;
        let kind = self.settings.kind;
        if kind == FilterKind::Vinyl {
            if self.vinyl.len() != self.channels {
                self.vinyl.clear();
                VinylDsp::class_init(self.sample_rate as i32);
                for _ in 0..self.channels {
                    let mut dsp = VinylDsp::new();
                    dsp.instance_init(self.sample_rate as i32);
                    self.vinyl.push(dsp);
                }
                self.vinyl_input = vec![Vec::new(); self.channels];
            }
            let values = self.settings.values;
            for dsp in &mut self.vinyl {
                dsp.set_param(faust_types::ParamIndex(0), values[0]);
                dsp.set_param(faust_types::ParamIndex(1), values[1]);
                dsp.set_param(faust_types::ParamIndex(2), values[2]);
                dsp.set_param(faust_types::ParamIndex(3), values[3]);
                dsp.set_param(faust_types::ParamIndex(4), values[4]);
                dsp.control();
            }
            return;
        }
        self.vinyl.clear();
        self.biquad = self.make_biquad();
        if self.biquad.is_none() {
            self.effect = self.make_effect();
        }
    }

    fn make_biquad(&self) -> Option<Biquad> {
        let rate = self.sample_rate;
        let v = &self.settings.values;
        Some(match self.settings.kind {
            FilterKind::LowPass => Biquad::low_pass(rate, v[0], v[1]),
            FilterKind::HighPass => Biquad::high_pass(rate, v[0], v[1]),
            FilterKind::BandPass => Biquad::band_pass(rate, v[0], v[1]),
            FilterKind::Notch => Biquad::notch(rate, v[0], v[1]),
            FilterKind::Peaking => Biquad::peaking(rate, v[0], v[1], v[2]),
            FilterKind::LowShelf => Biquad::low_shelf(rate, v[0], v[1], v[2]),
            FilterKind::HighShelf => Biquad::high_shelf(rate, v[0], v[1], v[2]),
            _ => return None,
        })
    }

    fn make_effect(&self) -> Option<Box<dyn AudioFilter>> {
        let v = &self.settings.values;
        let effect: Box<dyn AudioFilter> = match self.settings.kind {
            FilterKind::Echo => Box::new(Echo::new(v[0], v[1], v[2])),
            FilterKind::Reverb => Box::new(Reverb::new(v[0], v[1], v[2], v[3])),
            FilterKind::Chorus => Box::new(Chorus::new(v[0] as u8, v[1], v[2], v[3], v[4])),
            FilterKind::Flanger => Box::new(Flanger::new(v[0], v[1], v[2], v[3])),
            FilterKind::Phaser => Box::new(Phaser::new(v[0] as u8, v[1], v[2], v[3], v[4])),
            FilterKind::Tremolo => Box::new(Tremolo::new(v[0], v[1])),
            FilterKind::Vibrato => Box::new(Vibrato::new(v[0], v[1])),
            FilterKind::Compressor => Box::new(Compressor::new(v[0], v[1], v[2], v[3], v[4], v[5])),
            FilterKind::Limiter => Box::new(Limiter::new(v[0], v[1], v[2].max(0.0) as usize)),
            FilterKind::NoiseGate => Box::new(NoiseGate::new(v[0], v[1], v[2], v[3])),
            FilterKind::Bitcrusher => Box::new(Bitcrusher::new(v[0] as u8, v[1].max(1.0) as u32)),
            FilterKind::TapeSaturation => Box::new(TapeSaturation::new(v[0], v[1])),
            FilterKind::StereoWidener => Box::new(StereoWidener::new(v[0])),
            _ => return None,
        };
        Some(effect)
    }

    fn run_effect(
        &self,
        effect: &mut dyn AudioFilter,
        samples: &mut [f32],
        channels: usize,
        frames: usize,
    ) {
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for sample in samples.iter() {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let input = AudioFrame {
            samples: frames as u32,
            pts: None,
            data: vec![bytes],
        };
        let params = AudioStreamParams {
            format: SampleFormat::F32,
            channels: channels as u16,
            sample_rate: self.sample_rate,
        };
        let Ok(outputs) = effect.process(&input, params) else {
            return;
        };
        let Some(plane) = outputs.first().and_then(|frame| frame.data.first()) else {
            return;
        };
        let count = samples.len().min(plane.len() / 4);
        for (sample, chunk) in samples[..count].iter_mut().zip(plane.chunks_exact(4)) {
            *sample = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
    }

    fn run_vinyl(&mut self, samples: &mut [f32], channels: usize, frames: usize) {
        let Self {
            vinyl,
            vinyl_input,
            vinyl_output,
            ..
        } = self;
        vinyl_output.resize(frames, 0.0);
        for (channel, dsp) in vinyl.iter_mut().enumerate() {
            let input = &mut vinyl_input[channel];
            input.clear();
            input.extend(
                samples
                    .iter()
                    .skip(channel)
                    .step_by(channels)
                    .take(frames)
                    .copied(),
            );
            dsp.compute(frames, &[&input[..]], &mut [&mut vinyl_output[..]]);
            for (frame, value) in vinyl_output.iter().enumerate().take(frames) {
                samples[frame * channels + channel] = *value;
            }
        }
    }
}

/// Applies an ordered filter chain to the interleaved output buffer.
struct AudioFilterProcessor {
    sample_rate: u32,
    channels: usize,
    chain: FilterChain,
    stages: Vec<FilterStage>,
}

impl AudioFilterProcessor {
    fn new(sample_rate: u32, channels: usize) -> Self {
        Self {
            sample_rate,
            channels: channels.max(1),
            chain: FilterChain::default(),
            stages: Vec::new(),
        }
    }

    fn process(&mut self, samples: &mut [f32], channels: usize, chain: &FilterChain) {
        let channels = channels.max(1);
        if channels != self.channels {
            self.channels = channels;
            self.chain = FilterChain::default();
            self.stages.clear();
        }
        if chain.filters != self.chain.filters {
            self.chain = chain.clone();
            self.rebuild();
        } else {
            self.chain.effects_enabled = chain.effects_enabled;
        }
        if self.stages.is_empty() || samples.is_empty() {
            return;
        }
        let frames = samples.len() / channels;
        if frames == 0 {
            return;
        }
        for stage in &mut self.stages {
            if chain.effects_enabled || !FilterKind::EFFECTS.contains(&stage.settings.kind) {
                stage.process(samples, channels, frames);
            }
        }
    }

    fn rebuild(&mut self) {
        self.stages.clear();
        for settings in &self.chain.filters {
            if settings.kind != FilterKind::None {
                self.stages
                    .push(FilterStage::new(*settings, self.sample_rate, self.channels));
            }
        }
    }
}

#[derive(Clone, Copy)]
struct BiquadCoefficients {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl BiquadCoefficients {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

struct EqualizerProcessor {
    coefficients: [BiquadCoefficients; 10],
    states: Vec<[BiquadState; 10]>,
    settings: EqualizerSettings,
    sample_rate: u32,
}

impl EqualizerProcessor {
    fn new(sample_rate: u32, channels: usize) -> Self {
        Self {
            coefficients: [BiquadCoefficients::identity(); 10],
            states: vec![[BiquadState::default(); 10]; channels.max(1)],
            settings: EqualizerSettings::default(),
            sample_rate,
        }
    }

    fn process(&mut self, samples: &mut [f32], channels: usize, settings: EqualizerSettings) {
        let channels = channels.max(1).min(self.states.len());
        if settings != self.settings {
            self.settings = settings;
            for channel in &mut self.states {
                channel.fill(BiquadState::default());
            }
            let frequencies = [
                31.0, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
            ];
            let nyquist = self.sample_rate as f32 * 0.5;
            for (index, frequency) in frequencies.into_iter().enumerate() {
                self.coefficients[index] = peaking_coefficients(
                    frequency,
                    settings.bands[index],
                    self.sample_rate as f32,
                    nyquist,
                );
            }
        }
        if settings.bypass {
            for channel in &mut self.states {
                channel.fill(BiquadState::default());
            }
            return;
        }
        let preamp = 10.0_f32.powf(settings.preamp / 20.0);
        for (index, sample) in samples.iter_mut().enumerate() {
            let channel = index % channels;
            let mut value = *sample;
            for (band, coefficients) in self.coefficients.iter().enumerate() {
                let state = &mut self.states[channel][band];
                let output = coefficients.b0 * value + state.z1;
                state.z1 = coefficients.b1 * value - coefficients.a1 * output + state.z2;
                state.z2 = coefficients.b2 * value - coefficients.a2 * output;
                value = output;
            }
            *sample = value * preamp;
        }
    }
}

fn peaking_coefficients(
    frequency: f32,
    gain_db: f32,
    sample_rate: f32,
    nyquist: f32,
) -> BiquadCoefficients {
    if frequency >= nyquist || gain_db == 0.0 || sample_rate == 0.0 {
        return BiquadCoefficients::identity();
    }
    let a = 10.0_f32.powf(gain_db / 40.0);
    let omega = 2.0 * std::f32::consts::PI * frequency / sample_rate;
    let alpha = omega.sin() / (2.0 * 1.4);
    let a0 = 1.0 + alpha / a;
    BiquadCoefficients {
        b0: (1.0 + alpha * a) / a0,
        b1: (-2.0 * omega.cos()) / a0,
        b2: (1.0 - alpha * a) / a0,
        a1: (-2.0 * omega.cos()) / a0,
        a2: (1.0 - alpha / a) / a0,
    }
}

pub(crate) struct PlaybackVolume {
    global: Arc<Mutex<f32>>,
    gain: Arc<Mutex<f32>>,
    equalizer: Arc<Mutex<EqualizerSettings>>,
    filters: Arc<Mutex<FilterChain>>,
    track_gain: Arc<AtomicU32>,
    normalization_enabled: Arc<AtomicBool>,
}

pub(crate) fn play_audio(
    samples: Arc<Vec<f32>>,
    sample_rate: u32,
    channels: u16,
    volume: PlaybackVolume,
    stop_flag: Arc<AtomicBool>,
    pos: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
) -> Result<()> {
    let host = cpal::default_host();
    let device = match host.default_output_device() {
        Some(d) => d,
        None => return Ok(()),
    };

    let target_rate = sample_rate;
    let mut config = None;

    if let Ok(configs) = device.supported_output_configs() {
        for c in configs {
            if c.channels() == channels {
                let min_rate = c.min_sample_rate().0;
                let max_rate = c.max_sample_rate().0;
                if target_rate >= min_rate && target_rate <= max_rate {
                    config = Some(cpal::StreamConfig {
                        channels,
                        sample_rate: cpal::SampleRate(target_rate),
                        buffer_size: cpal::BufferSize::Default,
                    });
                    break;
                }
            }
        }
    }

    let config = match config {
        Some(c) => c,
        None => {
            eprintln!("{} Using default 44100 Hz for this track", ERROR);
            cpal::StreamConfig {
                channels,
                sample_rate: cpal::SampleRate(44100),
                buffer_size: cpal::BufferSize::Default,
            }
        }
    };

    let mut processed = samples.as_ref().to_vec();

    if channels == 1 && config.channels == 2 {
        processed = convert_to_stereo(&processed);
    }

    if sample_rate != config.sample_rate.0 {
        processed = resample(
            &processed,
            sample_rate,
            config.sample_rate.0,
            config.channels,
        );
    }

    let samples_arc = Arc::new(processed);
    let playing = Arc::new(AtomicBool::new(true));
    let playing_clone = playing.clone();
    let pos_clone = pos.clone();
    let samples_clone = samples_arc.clone();
    let stop = stop_flag.clone();
    let vol_ref = volume.global;
    let gain_ref = volume.gain;
    let equalizer_ref = volume.equalizer;
    let filters_ref = volume.filters;
    let track_gain = volume.track_gain;
    let normalization_ref = volume.normalization_enabled;
    let mut equalizer_processor =
        EqualizerProcessor::new(config.sample_rate.0, config.channels as usize);
    let mut filter_processor =
        AudioFilterProcessor::new(config.sample_rate.0, config.channels as usize);
    let paused_clone = paused.clone();

    // Variable pour suivre l'état de la pause
    let last_paused = Arc::new(AtomicBool::new(false));
    let last_paused_clone = last_paused.clone();

    let stream = match device.build_output_stream(
        &config,
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            if !playing_clone.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
                data.fill(0.0);
                return;
            }

            let current_pos = pos_clone.load(Ordering::Relaxed);
            let samples_len = samples_clone.len();

            if current_pos >= samples_len {
                data.fill(0.0);
                playing_clone.store(false, Ordering::Relaxed);
                return;
            }

            let normalization_enabled = normalization_ref.load(Ordering::Relaxed);
            let normalization_gain = if normalization_enabled {
                f32::from_bits(track_gain.load(Ordering::Relaxed))
            } else {
                1.0
            };
            let vol = *vol_ref.lock().unwrap() * *gain_ref.lock().unwrap();
            let is_paused = paused_clone.load(Ordering::Relaxed);
            let was_paused = last_paused_clone.load(Ordering::Relaxed);

            // Si on vient de sortir de pause, ne pas écrire de silence
            if is_paused {
                // En pause, écrire du silence
                data.fill(0.0);
                // Mettre à jour le flag
                if !was_paused {
                    last_paused_clone.store(true, Ordering::Relaxed);
                }
                return;
            }

            // Si on vient de reprendre après une pause, ne pas avancer la position immédiatement
            if was_paused {
                last_paused_clone.store(false, Ordering::Relaxed);
                data.fill(0.0);
                return;
            }

            // Lecture normale
            let mut i = 0;
            let to_write = data.len().min(samples_len - current_pos);
            while i < to_write {
                data[i] = samples_clone[current_pos + i];
                i += 1;
            }
            if i < data.len() {
                data[i..].fill(0.0);
            }
            let settings = *equalizer_ref.lock().unwrap();
            equalizer_processor.process(data, config.channels as usize, settings);
            let filter_chain = filters_ref.lock().unwrap();
            filter_processor.process(data, config.channels as usize, &filter_chain);
            for sample in data.iter_mut() {
                if normalization_enabled {
                    *sample = (*sample * normalization_gain).clamp(-0.95, 0.95);
                }
                *sample *= vol;
            }

            pos_clone.store(current_pos + i, Ordering::Relaxed);
        },
        |err| eprintln!("{} Stream error: {}", ERROR, err),
        None,
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "{} Failed to create audio stream: {} - skipping track",
                ERROR, e
            );
            return Ok(());
        }
    };

    if let Err(e) = stream.play() {
        eprintln!("{} Failed to start stream: {} - skipping track", ERROR, e);
        return Ok(());
    }

    while pos.load(Ordering::Relaxed) < samples_arc.len() && !stop_flag.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(5));
    }

    playing.store(false, Ordering::Relaxed);

    Ok(())
}

pub(crate) struct DecodedAudioBuffer {
    pub chunks: Arc<Mutex<Vec<Arc<Vec<f32>>>>>,
    pub done: Arc<AtomicBool>,
    pub start_position: usize,
}

pub(crate) struct AudioPlaybackControl {
    pub stop: Arc<AtomicBool>,
    pub position: Arc<AtomicUsize>,
    pub paused: Arc<AtomicBool>,
    pub completion: Arc<AtomicBool>,
}

pub(crate) fn play_audio_stream(
    decoded_buffer: DecodedAudioBuffer,
    sample_rate: u32,
    channels: u16,
    volume: PlaybackVolume,
    control: AudioPlaybackControl,
    output_device: Option<audio_output::OutputDeviceSelection>,
) -> Result<()> {
    let device = match audio_output::resolve_output_device(output_device.as_ref()) {
        Some(device) => device,
        None => return Ok(()),
    };

    let source_channels = channels.max(1);
    let source_rate = sample_rate.max(1);
    let mut output_config = None;
    if let Ok(configs) = device.supported_output_configs() {
        for config in configs {
            if config.channels() == source_channels
                && source_rate >= config.min_sample_rate().0
                && source_rate <= config.max_sample_rate().0
            {
                output_config = Some(cpal::StreamConfig {
                    channels: source_channels,
                    sample_rate: cpal::SampleRate(source_rate),
                    buffer_size: cpal::BufferSize::Default,
                });
                break;
            }
        }
    }
    let config = match output_config {
        Some(config) => config,
        None => device.default_output_config()?.config(),
    };
    let output_rate = config.sample_rate.0.max(1);
    let output_channels = config.channels.max(1);
    let decoded_chunks = decoded_buffer.chunks;
    let decoder_done = decoded_buffer.done;
    let mut chunk_index = 0usize;
    let mut start_offset = decoded_buffer.start_position;
    let mut current_chunk = Vec::new();
    let mut current_chunk_pos = 0usize;
    let mut current_source_len = 0usize;
    let mut source_samples_reported = 0usize;
    let normalization_ref = volume.normalization_enabled;
    let global_ref = volume.global;
    let gain_ref = volume.gain;
    let equalizer_ref = volume.equalizer;
    let filters_ref = volume.filters;
    let track_gain = volume.track_gain;
    let mut equalizer_processor = EqualizerProcessor::new(output_rate, output_channels as usize);
    let mut filter_processor = AudioFilterProcessor::new(output_rate, output_channels as usize);
    control.completion.store(false, Ordering::Relaxed);
    let callback_completion = control.completion.clone();
    let callback_stop = control.stop.clone();
    let playback_position = control.position;
    let playback_paused = control.paused;

    let stream = match device.build_output_stream(
        &config,
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            data.fill(0.0);
            if callback_stop.load(Ordering::Relaxed) || playback_paused.load(Ordering::Relaxed) {
                return;
            }

            let mut written = 0usize;
            while written < data.len() {
                if current_chunk_pos >= current_chunk.len() {
                    current_chunk.clear();
                    current_chunk_pos = 0;
                    source_samples_reported = 0;
                    let chunk = {
                        let chunks = decoded_chunks.lock().unwrap();
                        if chunk_index < chunks.len() {
                            let chunk = chunks[chunk_index].clone();
                            chunk_index += 1;
                            Some(chunk)
                        } else {
                            None
                        }
                    };

                    if let Some(chunk) = chunk {
                        let skipped = start_offset.min(chunk.len());
                        start_offset -= skipped;
                        let chunk = &chunk[skipped..];
                        current_source_len = chunk.len();
                        let input_channels = source_channels as usize;
                        let output_channels = output_channels as usize;
                        let frames = chunk.len() / input_channels;
                        let mut converted = Vec::with_capacity(frames * output_channels);
                        for frame in 0..frames {
                            let input =
                                &chunk[frame * input_channels..(frame + 1) * input_channels];
                            if output_channels == 1 {
                                converted
                                    .push(input.iter().copied().sum::<f32>() / input.len() as f32);
                            } else if input_channels == 1 {
                                converted.extend(std::iter::repeat(input[0]).take(output_channels));
                            } else {
                                for channel in 0..output_channels {
                                    converted.push(input[channel.min(input_channels - 1)]);
                                }
                            }
                        }
                        current_chunk = if source_rate != output_rate {
                            resample(&converted, source_rate, output_rate, output_channels as u16)
                        } else {
                            converted
                        };
                        if current_chunk.is_empty() {
                            continue;
                        }
                    } else if decoder_done.load(Ordering::Relaxed)
                        && chunk_index >= decoded_chunks.lock().unwrap().len()
                    {
                        callback_completion.store(true, Ordering::Relaxed);
                        break;
                    } else {
                        break;
                    }
                }

                let count = (data.len() - written).min(current_chunk.len() - current_chunk_pos);
                data[written..written + count]
                    .copy_from_slice(&current_chunk[current_chunk_pos..current_chunk_pos + count]);
                current_chunk_pos += count;
                written += count;

                let source_progress = if current_chunk.is_empty() {
                    current_source_len
                } else {
                    current_chunk_pos.saturating_mul(current_source_len) / current_chunk.len()
                };
                let progress_delta = source_progress.saturating_sub(source_samples_reported);
                if progress_delta > 0 {
                    playback_position.fetch_add(progress_delta, Ordering::Relaxed);
                    source_samples_reported = source_progress;
                }
            }

            let normalization_enabled = normalization_ref.load(Ordering::Relaxed);
            let normalization_gain = if normalization_enabled {
                f32::from_bits(track_gain.load(Ordering::Relaxed))
            } else {
                1.0
            };
            let vol = *global_ref.lock().unwrap() * *gain_ref.lock().unwrap();
            let settings = *equalizer_ref.lock().unwrap();
            equalizer_processor.process(data, output_channels as usize, settings);
            let filter_chain = filters_ref.lock().unwrap();
            filter_processor.process(data, output_channels as usize, &filter_chain);
            for sample in data.iter_mut() {
                if normalization_enabled {
                    *sample = (*sample * normalization_gain).clamp(-0.95, 0.95);
                }
                *sample *= vol;
            }
        },
        |err| eprintln!("{} Stream error: {}", ERROR, err),
        None,
    ) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!(
                "{} Failed to create audio stream: {} - skipping track",
                ERROR, error
            );
            return Ok(());
        }
    };

    if let Err(error) = stream.play() {
        eprintln!(
            "{} Failed to start stream: {} - skipping track",
            ERROR, error
        );
        return Ok(());
    }

    while !control.completion.load(Ordering::Relaxed) && !control.stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(5));
    }

    Ok(())
}

#[cfg(test)]
mod source_reader_tests {
    use super::{
        ape_pcm_to_f32, channel_count_or_stereo, decode_audio_chunks_reader, get_file_info,
        get_file_info_reader, is_audio_file, load_audio_reader, wavpack_samples_to_f32,
        SourceReader,
    };
    use oac::ogg::{OacHead, OacTags, OggWriter};
    use oac::{Application, Encoder, EncoderConfig, Format};
    use std::io::Write;
    use std::path::Path;

    #[test]
    fn recognises_extended_audio_containers() {
        for extension in [
            "webm", "mkv", "mka", "mp4", "m4b", "caf", "aiff", "aif", "oga", "oac", "mp1", "mp2",
            "mp3", "mp3pro",
            "wave", "ape", "wv", "vqf", "vql", "vqe", "bonk", "dsf", "dff", "tta", "taa", "ofr", "ofs",
            "blr", "celt",
            "ac3", "eac3", "ec3", "ac4", "dts", "dtshd", "wma", "asf", "mpc", "mpp", "mp+", "shn",
            "adif", "loas", "latm", "ra", "rm", "rmvb", "rma", "ivr", "mid", "midi", "mod", "s3m",
            "xm", "it",
        ] {
            assert!(
                is_audio_file(Path::new(&format!("track.{extension}"))),
                "extension {extension}"
            );
        }
        assert!(!is_audio_file(Path::new("movie.txt")));
    }

    #[test]
    fn oac_is_decoded_for_oac_and_ogg_extensions() {
        let rate = 48_000;
        let channels = 2;
        let frame_size = 960;
        let mut encoder = Encoder::new(EncoderConfig {
            application: Application::Audio,
            ..EncoderConfig::new(rate, channels, Application::Audio)
        })
        .unwrap();
        let head = OacHead::new(channels, rate, Format::Standard, 0);
        let mut writer = OggWriter::new(Vec::new(), head, OacTags::new("player test")).unwrap();
        let pcm = vec![0.1; frame_size * usize::from(channels)];
        let mut packet = [0u8; 4096];
        for _ in 0..3 {
            let size = encoder.encode(&pcm, frame_size, &mut packet).unwrap();
            writer.write_packet(&packet[..size]).unwrap();
        }
        writer.finish().unwrap();
        let bytes = writer.into_inner();

        for extension in ["oac", "ogg"] {
            let path = Path::new(&format!("track.{extension}")).to_path_buf();
            let reader = SourceReader::from_bytes_for_test(&path, bytes.clone());
            let info = get_file_info_reader(&path, &reader).unwrap();
            assert_eq!(info.codec, "OAC");
            assert_eq!(info.sample_rate, rate);
            assert_eq!(info.channels, channels);

            let (samples, sample_rate, decoded_channels) =
                load_audio_reader(&path, &reader).unwrap();
            assert_eq!(sample_rate, rate);
            assert_eq!(decoded_channels, channels);
            assert!(!samples.is_empty());

            let mut decoded_samples = 0;
            let (stream_rate, stream_channels) =
                decode_audio_chunks_reader(&path, &reader, |chunk| {
                    decoded_samples += chunk.len();
                    true
                })
                .unwrap();
            assert_eq!(stream_rate, rate);
            assert_eq!(stream_channels, channels);
            assert!(decoded_samples > 0);
        }
    }

    #[test]
    fn opus_in_ogg_keeps_the_existing_decoder_path() {
        let path = Path::new("track.ogg");
        let mut encoder =
            rusty_opus::OpusEncoder::new(48_000, 2, rusty_opus::Application::Audio).unwrap();
        let pcm = vec![0.1; 960 * 2];
        let mut audio_packet = [0u8; 4096];
        let audio_packet_len = encoder.encode(&pcm, 960, &mut audio_packet).unwrap();

        let mut writer = ogg::PacketWriter::new(Vec::new());
        let serial = 1;
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, 2]);
        head.extend_from_slice(&0u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        writer
            .write_packet(head, serial, ogg::PacketWriteEndInfo::EndPage, 0)
            .unwrap();

        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&4u32.to_le_bytes());
        tags.extend_from_slice(b"test");
        tags.extend_from_slice(&0u32.to_le_bytes());
        writer
            .write_packet(tags, serial, ogg::PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        writer
            .write_packet(
                audio_packet[..audio_packet_len].to_vec(),
                serial,
                ogg::PacketWriteEndInfo::EndStream,
                960,
            )
            .unwrap();
        let reader = SourceReader::from_bytes_for_test(path, writer.into_inner());

        assert!(!super::contains_oac_ogg_stream(&reader));
        let info = get_file_info_reader(path, &reader).unwrap();
        assert_eq!(info.codec, "Opus");
        let (samples, sample_rate, channels) = load_audio_reader(path, &reader).unwrap();
        assert_eq!(sample_rate, 48_000);
        assert_eq!(channels, 2);
        assert!(!samples.is_empty());
    }

    #[test]
    fn ape_pcm_bytes_are_converted_to_normalized_samples() {
        let samples = ape_pcm_to_f32(&[0x00, 0x40, 0x00, 0xc0], 16, false, false).unwrap();
        assert!((samples[0] - 0.5).abs() < 0.0001);
        assert!((samples[1] + 0.5).abs() < 0.0001);

        let samples =
            ape_pcm_to_f32(&[0x00, 0x00, 0x40, 0x00, 0x00, 0x80], 24, false, false).unwrap();
        assert!((samples[0] - 0.5).abs() < 0.0001);
        assert!((samples[1] + 1.0).abs() < 0.0001);
    }

    #[test]
    fn wavpack_integer_and_float_samples_are_converted() {
        let mut decoded = wavicle::DecodedStream {
            samples: vec![16_384, -16_384],
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            is_float: false,
        };
        let samples = wavpack_samples_to_f32(&decoded).unwrap();
        assert!((samples[0] - 0.5).abs() < 0.0001);
        assert!((samples[1] + 0.5).abs() < 0.0001);

        decoded.is_float = true;
        decoded.samples = vec![0.5f32.to_bits() as i32];
        let samples = wavpack_samples_to_f32(&decoded).unwrap();
        assert_eq!(samples[0], 0.5);
    }

    #[test]
    fn missing_channel_counts_default_to_stereo_instead_of_zero() {
        assert_eq!(channel_count_or_stereo(0), 2);
        assert_eq!(channel_count_or_stereo(1), 1);
        assert_eq!(channel_count_or_stereo(2), 2);
    }

    fn make_test_vqf() -> Vec<u8> {
        let comm = [0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 8];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TWIN97012000");
        bytes.extend_from_slice(&20u32.to_be_bytes());
        bytes.extend_from_slice(b"COMM");
        bytes.extend_from_slice(&12u32.to_be_bytes());
        bytes.extend_from_slice(&comm);
        bytes.extend_from_slice(b"DATA");
        bytes.extend_from_slice(&[0; 4 * 64]);
        bytes
    }

    fn make_test_dsf() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"DSD ");
        bytes.extend_from_slice(&28u64.to_le_bytes());
        bytes.extend_from_slice(&(92u64 + 8192).to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&52u64.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&2_822_400u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&32_768u64.to_le_bytes());
        bytes.extend_from_slice(&4096u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&8204u64.to_le_bytes());
        bytes.extend_from_slice(&[0x69; 8192]);
        bytes
    }

    fn make_test_dff() -> Vec<u8> {
        let mut prop = Vec::new();
        prop.extend_from_slice(b"SND ");
        prop.extend_from_slice(b"FS  ");
        prop.extend_from_slice(&4u64.to_be_bytes());
        prop.extend_from_slice(&2_822_400u32.to_be_bytes());
        prop.extend_from_slice(b"CHNL");
        prop.extend_from_slice(&10u64.to_be_bytes());
        prop.extend_from_slice(&2u16.to_be_bytes());
        prop.extend_from_slice(b"SLFTSRGT");
        prop.extend_from_slice(b"CMPR");
        prop.extend_from_slice(&20u64.to_be_bytes());
        prop.extend_from_slice(b"DSD ");
        prop.push(14);
        prop.extend_from_slice(b"not compressed");
        prop.push(0);

        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"FRM8");
        bytes.extend_from_slice(&(16u64 + 16 + 12 + prop.len() as u64 + 12 + 8192).to_be_bytes());
        bytes.extend_from_slice(b"DSD ");
        bytes.extend_from_slice(b"FVER");
        bytes.extend_from_slice(&4u64.to_be_bytes());
        bytes.extend_from_slice(&0x0105_0000u32.to_be_bytes());
        bytes.extend_from_slice(b"PROP");
        bytes.extend_from_slice(&(prop.len() as u64).to_be_bytes());
        bytes.extend_from_slice(&prop);
        bytes.extend_from_slice(b"DSD ");
        bytes.extend_from_slice(&8192u64.to_be_bytes());
        bytes.extend_from_slice(&[0x69; 8192]);
        bytes
    }

    fn write_test_dsd(label: &str, extension: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tems-player-source-{}-{label}.{extension}",
            std::process::id()
        ));
        let bytes = if extension == "dsf" {
            make_test_dsf()
        } else {
            make_test_dff()
        };
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&bytes).unwrap();
        path
    }

    fn write_test_wav(label: &str) -> std::path::PathBuf {
        let mut samples = Vec::new();
        for index in 0..1600i16 {
            samples.extend_from_slice(&(index * 8).to_le_bytes());
        }
        let data_len = samples.len() as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&16000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend_from_slice(&samples);
        let path = std::env::temp_dir().join(format!(
            "tems-player-source-{}-{}.wav",
            std::process::id(),
            label
        ));
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&bytes).unwrap();
        path
    }

    #[test]
    fn vqf_files_are_probed_streamed_and_loaded() {
        let source = Path::new("track.vqf");
        let reader = SourceReader::from_bytes_for_test(source, make_test_vqf());
        let info = get_file_info_reader(source, &reader).unwrap();
        assert_eq!(info.codec, "VQF");
        assert_eq!(info.sample_rate, 8000);
        assert_eq!(info.channels, 1);
        assert!((info.duration_secs - 0.128).abs() < 0.0001);

        let mut decoded_samples = 0usize;
        let (sample_rate, channels) = decode_audio_chunks_reader(source, &reader, |chunk| {
            decoded_samples += chunk.len();
            true
        })
        .unwrap();
        assert_eq!(sample_rate, 8000);
        assert_eq!(channels, 1);
        assert_eq!(decoded_samples, 1024);

        let (samples, sample_rate, channels) = load_audio_reader(source, &reader).unwrap();
        assert_eq!(sample_rate, 8000);
        assert_eq!(channels, 1);
        assert_eq!(samples.len(), 1024);
    }

    #[test]
    fn bonk_files_are_probed_streamed_and_loaded() {
        let total_samples = 1600u64;
        let info = bonk::AudioInfo {
            sample_rate: 8000,
            channels: 1,
            total_samples,
        };
        let mut encoder =
            bonk::Encoder::new(Vec::new(), info, bonk::EncodeOptions::lossless()).unwrap();
        let samples: Vec<i16> = (0..total_samples).map(|index| (index * 8) as i16).collect();
        encoder.write_samples(&samples).unwrap();
        let bytes = encoder.finish().unwrap();

        let source = Path::new("track.bonk");
        let reader = SourceReader::from_bytes_for_test(source, bytes);
        let info = get_file_info_reader(source, &reader).unwrap();
        assert_eq!(info.codec, "Bonk");
        assert_eq!(info.sample_rate, 8000);
        assert_eq!(info.channels, 1);
        assert!((info.duration_secs - total_samples as f64 / 8000.0).abs() < 0.0001);

        let mut decoded_samples = 0usize;
        let (sample_rate, channels) = decode_audio_chunks_reader(source, &reader, |chunk| {
            decoded_samples += chunk.len();
            true
        })
        .unwrap();
        assert_eq!(sample_rate, 8000);
        assert_eq!(channels, 1);
        assert_eq!(decoded_samples, total_samples as usize);

        let (samples, sample_rate, channels) = load_audio_reader(source, &reader).unwrap();
        assert_eq!(sample_rate, 8000);
        assert_eq!(channels, 1);
        assert_eq!(samples.len(), total_samples as usize);
        assert!((samples[1] - 8.0 / 32_768.0).abs() < 0.0001);
    }

    #[test]
    fn dsd_containers_are_probed_decoded_and_loaded() {
        for extension in ["dsf", "dff"] {
            let path = write_test_dsd(extension, extension);
            let reader = SourceReader::open(&path).unwrap();
            let info = get_file_info_reader(&path, &reader).unwrap();
            assert_eq!(info.codec, extension.to_ascii_uppercase());
            assert_eq!(info.sample_rate, 88_200);
            assert_eq!(info.channels, 2);
            assert!((info.duration_secs - 32_768.0 / 2_822_400.0).abs() < 0.0001);

            let mut decoded_samples = 0usize;
            let (sample_rate, channels) = decode_audio_chunks_reader(&path, &reader, |chunk| {
                decoded_samples += chunk.len();
                true
            })
            .unwrap();
            assert_eq!(sample_rate, 88_200);
            assert_eq!(channels, 2);
            assert_eq!(decoded_samples, 2048);

            let (samples, sample_rate, channels) = load_audio_reader(&path, &reader).unwrap();
            assert_eq!(sample_rate, 88_200);
            assert_eq!(channels, 2);
            assert_eq!(samples.len(), 2048);
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn local_files_are_probed_and_decoded_through_source_reader() {
        let path = write_test_wav("local");
        let info = get_file_info(&path).unwrap();
        assert_eq!(info.sample_rate, 8000);
        assert_eq!(info.channels, 1);
        let reader = SourceReader::open(&path).unwrap();
        let mut decoded_samples = 0usize;
        let (sample_rate, channels) = decode_audio_chunks_reader(&path, &reader, |chunk| {
            decoded_samples += chunk.len();
            true
        })
        .unwrap();
        assert_eq!(sample_rate, 8000);
        assert_eq!(channels, 1);
        assert!(decoded_samples > 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn in_memory_remote_files_are_probed_and_decoded_like_local_files() {
        let path = write_test_wav("remote");
        let bytes = std::fs::read(&path).unwrap();
        let source = Path::new("sftp://user:pass@example.com/music/song.wav");
        let reader = SourceReader::from_bytes_for_test(source, bytes);
        let info = get_file_info_reader(source, &reader).unwrap();
        assert_eq!(info.sample_rate, 8000);
        assert_eq!(info.channels, 1);
        let mut decoded_samples = 0usize;
        let (sample_rate, channels) = decode_audio_chunks_reader(source, &reader, |chunk| {
            decoded_samples += chunk.len();
            true
        })
        .unwrap();
        assert_eq!(sample_rate, 8000);
        assert_eq!(channels, 1);
        assert!(decoded_samples > 0);
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod cli_playlist_tests {
    use super::{build_gui_playlist, build_playlist, is_playlist_file, Args};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tems-player-{name}-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(files: Vec<String>, m3u: Vec<String>) -> Args {
        Args {
            files,
            directory: Vec::new(),
            m3u,
            console: false,
        }
    }

    #[test]
    fn positional_m3u_files_are_detected_and_expanded() {
        let dir = temp_dir("positional-m3u");
        std::fs::write(dir.join("one.mp3"), b"").unwrap();
        std::fs::write(dir.join("two.flac"), b"").unwrap();
        let m3u = dir.join("list.M3U");
        std::fs::write(
            &m3u,
            "#EXTM3U\n#EXTINF:-1,First track\none.mp3\n#EXTINF:-1,Second track\ntwo.flac\n",
        )
        .unwrap();

        assert!(is_playlist_file(Path::new("list.m3u")));
        assert!(is_playlist_file(Path::new("list.M3U8")));
        assert!(!is_playlist_file(Path::new("song.mp3")));

        let playlist = build_playlist(&args(vec![m3u.to_string_lossy().into_owned()], vec![]))
            .unwrap();
        assert_eq!(
            playlist,
            vec![dir.join("one.mp3"), dir.join("two.flac")]
        );

        let gui_items =
            build_gui_playlist(&args(vec![m3u.to_string_lossy().into_owned()], vec![]))
                .unwrap();
        assert_eq!(gui_items.len(), 2);
        assert_eq!(gui_items[0].display_name.as_deref(), Some("First track"));
        assert_eq!(gui_items[0].source, dir.join("one.mp3"));
        assert_eq!(gui_items[1].display_name.as_deref(), Some("Second track"));
        assert_eq!(gui_items[1].source, dir.join("two.flac"));

        let explicit = build_playlist(&args(
            vec![],
            vec![m3u.to_string_lossy().into_owned()],
        ))
        .unwrap();
        assert_eq!(explicit, playlist);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn youtube_links_are_accepted_in_playlists_and_command_line() {
        use super::parse_m3u;
        let items = parse_m3u(
            "#EXTM3U\n#EXTINF:-1,YouTube direct\nyoutube://www.youtube.com/watch?v=dQw4w9WgXcQ\n#EXTINF:-1,YouTube playlist\nyoutube://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI\n",
            None,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].display_name.as_deref(), Some("YouTube direct"));
        assert_eq!(
            items[0].source,
            PathBuf::from("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert!(items[0].is_remote_file());
        assert!(!items[0].is_stream());
        assert_eq!(items[1].name(), "YouTube playlist");

        let web_items = parse_m3u(
            "#EXTM3U\n#EXTINF:-1,YouTube web\nhttps://www.youtube.com/watch?v=dQw4w9WgXcQ\n",
            None,
        );
        assert_eq!(web_items.len(), 1);
        assert_eq!(
            web_items[0].source,
            PathBuf::from("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );

        let args = args(
            vec!["youtube://www.youtube.com/watch?v=dQw4w9WgXcQ".to_string()],
            vec![],
        );
        assert_eq!(
            build_playlist(&args).unwrap(),
            vec![PathBuf::from(
                "youtube://www.youtube.com/watch?v=dQw4w9WgXcQ"
            )]
        );
        let gui_items = super::expand_youtube_items_with(
            vec![super::PlaylistItem::new(
                PathBuf::from("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ"),
                None,
            )],
            |_| Some("Rick Astley - Never Gonna Give You Up".to_string()),
        );
        assert_eq!(gui_items.len(), 1);
        assert_eq!(
            gui_items[0].source,
            PathBuf::from("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert_eq!(
            gui_items[0].name(),
            "Rick Astley - Never Gonna Give You Up"
        );
    }

    #[test]
    fn extended_m3u8_and_xspf_playlists_are_detected_and_parsed() {
        let dir = temp_dir("playlist-formats");
        let one = dir.join("one.mp3");
        let two = dir.join("two.flac");
        std::fs::write(&one, b"").unwrap();
        std::fs::write(&two, b"").unwrap();

        let m3u8 = dir.join("list.m3u8");
        let m3u8_content = format!(
            "\u{feff}#EXTM3U\n#EXTINF:123,Chanson é\n{}\n#EXTINF:-1,Second\n{}\n",
            one.display(),
            two.display()
        );
        std::fs::write(&m3u8, m3u8_content).unwrap();
        let m3u8_items = build_gui_playlist(&args(
            vec![m3u8.to_string_lossy().into_owned()],
            vec![],
        ))
        .unwrap();
        assert_eq!(m3u8_items.len(), 2);
        assert_eq!(m3u8_items[0].display_name.as_deref(), Some("Chanson é"));
        assert_eq!(m3u8_items[0].source, one);
        assert_eq!(m3u8_items[1].display_name.as_deref(), Some("Second"));
        assert_eq!(m3u8_items[1].source, two);

        let one_uri = url::Url::from_file_path(&one).unwrap();
        let xspf = dir.join("list.xspf");
        let xspf_content = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <playlist version=\"1\" xmlns=\"http://xspf.org/ns/0/\">\n\
               <trackList>\n\
                 <track><location>{}</location><title>First &amp; best</title></track>\n\
                 <track><location>two.flac</location><title>Second</title></track>\n\
                 <track><location>missing.mp3</location><title>Ignored</title></track>\n\
               </trackList>\n\
             </playlist>\n",
            one_uri
        );
        std::fs::write(&xspf, xspf_content).unwrap();
        assert!(is_playlist_file(Path::new("list.xspf")));

        let xspf_items = build_gui_playlist(&args(
            vec![xspf.to_string_lossy().into_owned()],
            vec![],
        ))
        .unwrap();
        assert_eq!(xspf_items.len(), 2);
        assert_eq!(xspf_items[0].display_name.as_deref(), Some("First & best"));
        assert_eq!(xspf_items[0].source, one);
        assert_eq!(xspf_items[1].display_name.as_deref(), Some("Second"));
        assert_eq!(xspf_items[1].source, two);

        let explicit = build_playlist(&args(vec![], vec![xspf.to_string_lossy().into_owned()]))
            .unwrap();
        assert_eq!(explicit.len(), 2);

        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod equalizer_tests {
    use super::{EqualizerProcessor, EqualizerSettings};

    #[test]
    fn flat_equalizer_preserves_samples() {
        let mut processor = EqualizerProcessor::new(44100, 2);
        let mut samples = vec![0.25, -0.5, 0.75, -1.0];
        processor.process(&mut samples, 2, EqualizerSettings::default());
        assert_eq!(samples, vec![0.25, -0.5, 0.75, -1.0]);
    }

    #[test]
    fn bypass_preserves_samples() {
        let mut processor = EqualizerProcessor::new(44100, 2);
        let settings = EqualizerSettings {
            bands: [12.0; 10],
            preamp: 6.0,
            bypass: true,
        };
        let mut samples = vec![0.25, -0.5, 0.75, -1.0];
        processor.process(&mut samples, 2, settings);
        assert_eq!(samples, vec![0.25, -0.5, 0.75, -1.0]);
    }

    #[test]
    fn equalizer_applies_band_gain() {
        let mut processor = EqualizerProcessor::new(44100, 1);
        let settings = EqualizerSettings {
            bands: [12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            preamp: 0.0,
            bypass: false,
        };
        let mut samples = vec![1.0; 256];
        processor.process(&mut samples, 1, settings);
        assert!(samples.iter().all(|sample| sample.is_finite()));
        assert_ne!(samples, vec![1.0; 256]);
    }
}

#[cfg(test)]
mod filter_tests {
    use super::{AudioFilterProcessor, FilterChain, FilterKind, FilterSettings};

    #[test]
    fn no_filter_preserves_samples() {
        let mut processor = AudioFilterProcessor::new(44100, 2);
        let mut samples = vec![0.25, -0.5, 0.75, -1.0];
        processor.process(&mut samples, 2, &FilterChain::default());
        assert_eq!(samples, vec![0.25, -0.5, 0.75, -1.0]);
    }

    #[test]
    fn disabled_effects_preserve_filters_and_bypass_only_effects() {
        let mut chain = FilterChain::default();
        chain.add(FilterKind::LowPass);
        chain.add(FilterKind::Echo);
        chain.effects_enabled = false;
        let mut processor = AudioFilterProcessor::new(44100, 1);
        let mut samples = (0..1024)
            .map(|index| if index % 2 == 0 { 1.0 } else { -1.0 })
            .collect::<Vec<f32>>();
        let original = samples.clone();
        processor.process(&mut samples, 1, &chain);
        assert_ne!(samples, original);
        assert_eq!(chain.filters.len(), 2);
        assert!(!chain.effects_enabled);
    }

    #[test]
    fn low_pass_attenuates_high_frequencies() {
        let mut processor = AudioFilterProcessor::new(44100, 1);
        let chain = FilterChain::from(FilterSettings::for_kind(FilterKind::LowPass));
        let mut samples = (0..1024)
            .map(|index| if index % 2 == 0 { 1.0 } else { -1.0 })
            .collect::<Vec<f32>>();
        processor.process(&mut samples, 1, &chain);
        let rms = (samples[256..]
            .iter()
            .map(|sample| sample * sample)
            .sum::<f32>()
            / (samples.len() - 256) as f32)
            .sqrt();
        assert!(rms < 0.35, "high-frequency RMS was {rms}");
    }

    #[test]
    fn vinyl_effect_produces_finite_audio() {
        let mut processor = AudioFilterProcessor::new(48000, 2);
        let chain = FilterChain::from(FilterSettings::for_kind(FilterKind::Vinyl));
        let mut samples = (0..2048)
            .flat_map(|index| {
                let value = (index as f32 * 0.05).sin() * 0.25;
                [value, value * 0.8]
            })
            .collect::<Vec<f32>>();
        processor.process(&mut samples, 2, &chain);
        assert!(samples.iter().all(|sample| sample.is_finite()));
        assert!(samples.iter().any(|sample| sample.abs() > 0.001));
    }

    #[test]
    fn all_filters_run_and_produce_finite_audio() {
        for kind in FilterKind::CLASSIC
            .into_iter()
            .chain(FilterKind::EFFECTS.into_iter())
        {
            let mut processor = AudioFilterProcessor::new(48000, 2);
            let chain = FilterChain::from(FilterSettings::for_kind(kind));
            let mut samples = (0..1024)
                .flat_map(|index| {
                    let value = (index as f32 * 0.03).sin() * 0.2;
                    [value, value]
                })
                .collect::<Vec<f32>>();
            processor.process(&mut samples, 2, &chain);
            assert!(
                samples.iter().all(|sample| sample.is_finite()),
                "{} produced a non-finite sample",
                kind.label()
            );
            assert!(
                samples.iter().any(|sample| sample.abs() > 0.0001),
                "{} silenced the signal",
                kind.label()
            );
        }
    }

    #[test]
    fn several_filters_run_together() {
        let mut chain = FilterChain::default();
        chain.add(FilterKind::HighPass);
        chain.add(FilterKind::Echo);
        chain.add(FilterKind::Tremolo);
        let mut processor = AudioFilterProcessor::new(48000, 2);
        let mut samples = (0..2048)
            .flat_map(|index| {
                let value = (index as f32 * 0.03).sin() * 0.2;
                [value, value * 0.8]
            })
            .collect::<Vec<f32>>();
        processor.process(&mut samples, 2, &chain);
        assert!(samples.iter().all(|sample| sample.is_finite()));
        assert!(samples.iter().any(|sample| sample.abs() > 0.0001));
    }

    #[test]
    fn filters_can_be_reordered() {
        let mut chain = FilterChain::default();
        chain.add(FilterKind::HighPass);
        chain.add(FilterKind::Echo);
        chain.add(FilterKind::Tremolo);
        chain.move_filter(2, 0);
        let kinds = chain
            .filters
            .iter()
            .map(|filter| filter.kind)
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![FilterKind::Tremolo, FilterKind::HighPass, FilterKind::Echo]
        );
    }

    #[test]
    fn reset_returns_to_normal_playback() {
        let settings = FilterSettings::for_kind(FilterKind::Echo);
        assert_eq!(settings.kind, FilterKind::Echo);
        let reset = FilterSettings::default();
        assert_eq!(reset.kind, FilterKind::None);
        assert_eq!(reset.values, [0.0; 6]);
    }
}

mod gui;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn FreeConsole() -> i32;
}

fn main() -> Result<()> {
    let args = Args::parse();
    if !args.console {
        #[cfg(windows)]
        unsafe {
            FreeConsole();
        }
        return gui::run(args);
    }
    let term = Term::stdout();
    let term_width = term.size().1 as usize;

    let playlist = build_playlist(&args)?;
    if playlist.is_empty() {
        cleanup_terminal();
        println!("{} No audio files found!", ERROR);
        return Ok(());
    }

    term.clear_screen()?;
    println!(
        "{}",
        style("╔═══════════════════════════════════════════╗").cyan()
    );
    println!(
        "{}",
        style("║         TeMS player - multiformat         ║").cyan()
    );
    println!(
        "{}",
        style("║      2026, v2.7.0, https://www.tems.be    ║").cyan()
    );
    println!(
        "{}",
        style("╚═══════════════════════════════════════════╝").cyan()
    );
    println!("{} Playlist: {} files", MUSIC, playlist.len());
    println!(
        "\n{} Press {} for help",
        style("💡 Tip:").yellow(),
        style("h").green()
    );
    println!("");

    let mut current_index = 0;
    let volume = Arc::new(Mutex::new(1.0));
    let global_stop = Arc::new(AtomicBool::new(false));
    let mut shuffle_mode = false;
    let mut repeat_mode = RepeatMode::Off;
    let paused = Arc::new(AtomicBool::new(false));

    let (tx, rx) = mpsc::channel();
    let t_in = term.clone();
    let gs_in = global_stop.clone();

    let _input_handle = thread::spawn(move || {
        while !gs_in.load(Ordering::Relaxed) {
            if let Ok(key) = t_in.read_key() {
                let _ = tx.send(key);
            }
        }
    });

    while !global_stop.load(Ordering::Relaxed) {
        if current_index >= playlist.len() {
            match repeat_mode {
                RepeatMode::All => {
                    current_index = 0;
                    continue;
                }
                _ => break,
            }
        }

        let file = &playlist[current_index];
        let source_reader = match SourceReader::open(file) {
            Ok(reader) => reader,
            Err(error) => {
                eprintln!(
                    "{} Error opening {}: {} - skipping",
                    ERROR,
                    source::display_name(file)
                        .unwrap_or_else(|| file.to_string_lossy().into_owned()),
                    error
                );
                current_index += 1;
                continue;
            }
        };
        let file_info = match get_file_info_reader(file, &source_reader) {
            Ok(info) => info,
            Err(error) => {
                eprintln!(
                    "{} Error reading {}: {} - skipping",
                    ERROR,
                    source::display_name(file)
                        .unwrap_or_else(|| file.to_string_lossy().into_owned()),
                    error
                );
                current_index += 1;
                continue;
            }
        };

        let mode_indicator = format!(
            "{}{}",
            if shuffle_mode { "🔀 " } else { "" },
            match repeat_mode {
                RepeatMode::Off => "",
                RepeatMode::All => "🔁 ",
                RepeatMode::One => "🔂 ",
                RepeatMode::StopAfterTrack => "⏹ ",
            }
        );

        println!(
            "{} Playing: {} ({}/{}) {}",
            MUSIC,
            source::display_name(file).unwrap_or_else(|| source::display_location(file)),
            current_index + 1,
            playlist.len(),
            mode_indicator
        );

        let load_result = if is_opus_source(file) {
            load_opus_reader(&source_reader)
        } else {
            load_audio_reader(file, &source_reader)
        };

        let (samples, sample_rate, channels) = match load_result {
            Ok(data) => data,
            Err(e) => {
                eprintln!(
                    "{} Error loading {}: {} - skipping",
                    ERROR,
                    source::display_name(file).unwrap_or_else(|| source::display_location(file)),
                    e
                );
                current_index += 1;
                continue;
            }
        };

        let samples_len = samples.len();
        let total_secs = samples_len as f64 / (channels as f64 * sample_rate as f64);

        let pb = ProgressBar::new(samples_len as u64);
        pb.set_style(
            ProgressStyle::default_bar()
                .template("{spinner:.green} [{bar:40.cyan/blue}] {percent}% {msg}")
                .unwrap()
                .progress_chars("=> "),
        );

        let pos = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let samples_arc = Arc::new(samples);

        let samples_for_audio = samples_arc.clone();
        let pos_for_audio = pos.clone();
        let stop_for_audio = stop.clone();
        let volume_for_audio = volume.clone();
        let paused_for_audio = paused.clone();

        let play_handle = thread::spawn(move || {
            let _ = play_audio(
                samples_for_audio,
                sample_rate,
                channels,
                PlaybackVolume {
                    global: volume_for_audio,
                    gain: Arc::new(Mutex::new(1.0)),
                    equalizer: Arc::new(Mutex::new(EqualizerSettings::default())),
                    filters: Arc::new(Mutex::new(FilterChain::default())),
                    track_gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                    normalization_enabled: Arc::new(AtomicBool::new(false)),
                },
                stop_for_audio,
                pos_for_audio,
                paused_for_audio,
            );
        });

        let mut track_done = false;
        let mut skip_to_next = false;
        let mut goto_triggered = false;
        let mut prev_triggered = false;
        let mut was_stopped = false;

        while !track_done && !global_stop.load(Ordering::Relaxed) {
            if pos.load(Ordering::Relaxed) >= samples_len {
                if repeat_mode == RepeatMode::One {
                    pos.store(0, Ordering::Relaxed);
                    continue;
                }
                stop.store(true, Ordering::Relaxed);
                track_done = true;
                break;
            }

            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(key) => match key {
                    console::Key::Char('q') => {
                        global_stop.store(true, Ordering::Relaxed);
                        stop.store(true, Ordering::Relaxed);
                        was_stopped = true;
                        track_done = true;
                    }
                    console::Key::Char(' ') => {
                        paused.store(!paused.load(Ordering::Relaxed), Ordering::Relaxed);
                        let status = if paused.load(Ordering::Relaxed) {
                            "PAUSED"
                        } else {
                            "PLAYING"
                        };
                        println!("{} {}", style("→").dim(), status);
                    }
                    console::Key::Char('n') | console::Key::ArrowDown => {
                        stop.store(true, Ordering::Relaxed);
                        skip_to_next = true;
                        track_done = true;
                    }
                    console::Key::Char('p') | console::Key::ArrowUp => {
                        if current_index > 0 {
                            if shuffle_mode {
                                current_index = get_random_index(current_index, playlist.len());
                            } else {
                                current_index -= 1;
                            }
                            prev_triggered = true;
                        }
                        stop.store(true, Ordering::Relaxed);
                        track_done = true;
                    }
                    console::Key::Char('i') => {
                        let curr = pos.load(Ordering::Relaxed);
                        let t = curr as f64 / (channels as f64 * sample_rate as f64);
                        show_file_info(&file_info, t, term_width);
                    }
                    console::Key::Char('l') => {
                        show_playlist(&playlist, current_index, term_width);
                    }
                    console::Key::Char('s') => {
                        shuffle_mode = !shuffle_mode;
                        println!(
                            "{} Shuffle: {}",
                            SHUFFLE,
                            if shuffle_mode { "ON" } else { "OFF" }
                        );
                    }
                    console::Key::Char('r') => {
                        repeat_mode = match repeat_mode {
                            RepeatMode::Off => RepeatMode::All,
                            RepeatMode::All => RepeatMode::One,
                            RepeatMode::One => RepeatMode::StopAfterTrack,
                            RepeatMode::StopAfterTrack => RepeatMode::Off,
                        };
                        let mode_str = match repeat_mode {
                            RepeatMode::Off => "OFF",
                            RepeatMode::All => "ALL",
                            RepeatMode::One => "ONE",
                            RepeatMode::StopAfterTrack => "STOP AFTER",
                        };
                        println!("{} Repeat: {}", REPEAT, mode_str);
                    }
                    console::Key::Char('/') => {
                        if let Some(query) = read_search(&rx) {
                            let results = search_playlist(&playlist, &query);
                            show_search_results(&results, term_width);
                        }
                    }
                    console::Key::Char('g') => {
                        if let Some(num_str) =
                            read_input(&rx, &format!("{} Track #: ", GOTO), Duration::from_secs(5))
                        {
                            if let Ok(num) = num_str.parse::<usize>() {
                                if num > 0 && num <= playlist.len() {
                                    current_index = num - 1;
                                    stop.store(true, Ordering::Relaxed);
                                    goto_triggered = true;
                                    track_done = true;
                                    println!(
                                        "{} Going to track {}: {}",
                                        SKIP,
                                        num,
                                        source::display_name(&playlist[current_index])
                                            .unwrap_or_else(|| {
                                                source::display_location(&playlist[current_index])
                                            })
                                    );
                                } else if !num_str.is_empty() {
                                    println!(
                                        "{} Invalid track number: {} (1-{})",
                                        ERROR,
                                        num,
                                        playlist.len()
                                    );
                                }
                            }
                        }
                    }
                    console::Key::Char('+') | console::Key::Char('=') => {
                        let mut v = volume.lock().unwrap();
                        *v = (*v + 0.1).min(2.0);
                        println!("{} Volume: {:.1}", style("→").dim(), *v);
                    }
                    console::Key::Char('-') => {
                        let mut v = volume.lock().unwrap();
                        *v = (*v - 0.1).max(0.0);
                        println!("{} Volume: {:.1}", style("→").dim(), *v);
                    }
                    console::Key::ArrowLeft => {
                        let c = pos.load(Ordering::Relaxed);
                        let s = (5 * sample_rate * channels as u32) as usize;
                        let new_pos = if c > s { c - s } else { 0 };
                        pos.store(new_pos, Ordering::Relaxed);
                        println!("{} Seek -5s", BACK);
                    }
                    console::Key::ArrowRight => {
                        let c = pos.load(Ordering::Relaxed);
                        let s = (5 * sample_rate * channels as u32) as usize;
                        let new_pos = (c + s).min(samples_len);
                        pos.store(new_pos, Ordering::Relaxed);
                        println!("{} Seek +5s", SKIP);
                    }
                    console::Key::Char('h') => {
                        show_help();
                    }
                    _ => {}
                },
                Err(_) => {}
            }

            let curr = pos.load(Ordering::Relaxed);
            if curr < samples_len {
                pb.set_position(curr as u64);
                let t_curr = curr as f64 / (channels as f64 * sample_rate as f64);
                pb.set_message(format!(
                    "{} / {}",
                    format_time(t_curr),
                    format_time(total_secs)
                ));
            }
        }

        stop.store(true, Ordering::Relaxed);
        let _ = play_handle.join();
        pb.finish_and_clear();

        if was_stopped {
            break;
        }

        if goto_triggered {
            goto_triggered = false;
        } else if prev_triggered {
            prev_triggered = false;
        } else if skip_to_next {
            if shuffle_mode {
                current_index = get_random_index(current_index, playlist.len());
            } else {
                current_index += 1;
            }
            skip_to_next = false;
        } else if repeat_mode == RepeatMode::One {
            continue;
        } else if repeat_mode == RepeatMode::StopAfterTrack {
            break;
        } else if shuffle_mode {
            current_index = get_random_index(current_index, playlist.len());
        } else {
            current_index += 1;
        }
    }

    cleanup_terminal();

    println!("{} Goodbye!", CHECK);
    Ok(())
}
