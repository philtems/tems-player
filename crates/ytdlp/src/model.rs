use crate::error::{Error, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt;
use url::Url;

/// A single downloadable YouTube media stream.
#[derive(Debug, Clone)]
pub struct Format {
    pub itag: u32,
    pub url: String,
    pub mime_type: String,
    /// Normalized container used to pair video and audio streams (`mp4`, `webm`, ...).
    pub container: String,
    /// File extension for the raw stream (`mp4`, `m4a`, `webm`, `3gp`, ...).
    pub ext: String,
    pub codecs: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f32>,
    pub quality: Option<String>,
    pub quality_label: Option<String>,
    pub bitrate: Option<u64>,
    pub average_bitrate: Option<u64>,
    pub content_length: Option<u64>,
    pub audio_quality: Option<String>,
    pub audio_channels: Option<u32>,
    pub audio_sample_rate: Option<u32>,
    pub approx_duration_ms: Option<u64>,
    pub is_drc: bool,
    pub audio_language: Option<String>,
    pub audio_track_name: Option<String>,
    /// Identifier of the InnerTube client profile that produced this format.
    pub client: String,
}

impl Format {
    pub fn has_audio(&self) -> bool {
        self.audio_codec.is_some()
    }

    pub fn has_video(&self) -> bool {
        self.video_codec.is_some()
    }

    pub fn is_audio_only(&self) -> bool {
        self.has_audio() && !self.has_video()
    }

    pub fn is_video_only(&self) -> bool {
        self.has_video() && !self.has_audio()
    }

    pub fn is_muxed(&self) -> bool {
        self.has_audio() && self.has_video()
    }

    pub fn is_opus(&self) -> bool {
        self.audio_codec
            .as_deref()
            .is_some_and(|codec| codec.to_ascii_lowercase().starts_with("opus"))
    }

    pub fn is_vp9(&self) -> bool {
        self.video_codec.as_deref().is_some_and(|codec| {
            let codec = codec.to_ascii_lowercase();
            codec.starts_with("vp9") || codec.starts_with("vp09")
        })
    }

    pub fn is_h264(&self) -> bool {
        self.video_codec.as_deref().is_some_and(|codec| {
            let codec = codec.to_ascii_lowercase();
            codec.starts_with("avc1") || codec.starts_with("avc3")
        })
    }

    pub fn effective_bitrate(&self) -> Option<u64> {
        self.bitrate.or(self.average_bitrate)
    }

    pub fn kind(&self) -> &'static str {
        if self.is_muxed() {
            "muxed"
        } else if self.is_audio_only() {
            "audio"
        } else if self.is_video_only() {
            "video"
        } else {
            "unknown"
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {} {}", self.itag, self.kind(), self.ext)?;
        if let Some(codecs) = &self.codecs {
            write!(f, " {codecs}")?;
        }
        if let Some(height) = self.height {
            if let Some(width) = self.width {
                write!(f, " {width}x{height}")?;
            } else {
                write!(f, " {height}p")?;
            }
        } else if let Some(label) = &self.quality_label {
            write!(f, " {label}")?;
        }
        if let Some(fps) = self.fps {
            if fps > 1.0 && fps.fract() == 0.0 {
                write!(f, " {fps:.0}fps")?;
            }
        }
        if let Some(bitrate) = self.effective_bitrate() {
            write!(f, " {:.0}kbps", bitrate as f64 / 1000.0)?;
        }
        Ok(())
    }
}

/// Metadata and available formats for a YouTube video.
#[derive(Debug, Clone)]
pub struct VideoInfo {
    pub id: String,
    pub title: String,
    pub author: String,
    pub channel_id: Option<String>,
    pub duration_seconds: Option<u64>,
    pub view_count: Option<u64>,
    pub description: Option<String>,
    pub keywords: Vec<String>,
    pub is_live: bool,
    pub thumbnail_url: Option<String>,
    pub formats: Vec<Format>,
    pub hls_manifest_url: Option<String>,
    /// InnerTube client profile that successfully extracted the video.
    pub client: String,
    /// Number of streams returned by YouTube that could not be used directly
    /// (no URL, DRM-protected or OTF stream).
    pub skipped_formats: usize,
}

impl VideoInfo {
    pub fn format_by_itag(&self, itag: u32) -> Option<&Format> {
        self.formats.iter().find(|format| format.itag == itag)
    }

    pub fn audio_formats(&self) -> impl Iterator<Item = &Format> {
        self.formats.iter().filter(|format| format.is_audio_only())
    }

    pub fn video_formats(&self) -> impl Iterator<Item = &Format> {
        self.formats.iter().filter(|format| format.is_video_only())
    }

    pub fn muxed_formats(&self) -> impl Iterator<Item = &Format> {
        self.formats.iter().filter(|format| format.is_muxed())
    }

    /// Best video-only stream (no audio): VP9 is preferred over H.264, then
    /// resolution and bitrate.
    pub fn best_video(&self) -> Option<&Format> {
        self.video_formats().max_by_key(|format| video_rank(format))
    }

    /// Best video-only stream in the requested container (`mp4`, `webm`, ...).
    pub fn best_video_in_container(&self, container: &str) -> Option<&Format> {
        self.video_formats()
            .filter(|format| format.container.eq_ignore_ascii_case(container))
            .max_by_key(|format| video_rank(format))
    }

    /// Best audio-only stream: Opus is preferred over AAC/m4a, then bitrate
    /// (non-DRC preferred on ties).
    pub fn best_audio(&self) -> Option<&Format> {
        self.audio_formats().max_by_key(|format| audio_rank(format))
    }

    /// Best audio-only Opus stream, ranked by bitrate (non-DRC preferred on ties).
    pub fn best_opus_audio(&self) -> Option<&Format> {
        self.audio_formats()
            .filter(|format| format.is_opus())
            .max_by_key(|format| audio_rank(format))
    }

    /// Best audio-only stream in the requested container (`mp4` for m4a, `webm` for opus, ...).
    pub fn best_audio_in_container(&self, container: &str) -> Option<&Format> {
        self.audio_formats()
            .filter(|format| format.container.eq_ignore_ascii_case(container))
            .max_by_key(|format| audio_rank(format))
    }

    /// Best progressive format containing both video and audio.
    pub fn best_muxed(&self) -> Option<&Format> {
        self.muxed_formats().max_by_key(|format| video_rank(format))
    }
}

fn video_rank(format: &Format) -> (u8, u32, u64) {
    let codec_rank = if format.is_vp9() {
        2
    } else if format.is_h264() {
        1
    } else {
        0
    };
    (
        codec_rank,
        format.height.unwrap_or(0),
        format.effective_bitrate().unwrap_or(0),
    )
}

fn audio_rank(format: &Format) -> (u8, u64, u8) {
    (
        u8::from(format.is_opus()),
        format.effective_bitrate().unwrap_or(0),
        u8::from(!format.is_drc),
    )
}

/// A format returned by the `player` endpoint before its URL is resolved.
pub(crate) struct FormatCandidate {
    raw: RawFormat,
    url: String,
    encrypted_signature: Option<String>,
    signature_param: Option<String>,
}

impl FormatCandidate {
    pub(crate) fn encrypted_signature(&self) -> Option<&str> {
        self.encrypted_signature.as_deref()
    }

    pub(crate) fn n_challenge(&self) -> Option<String> {
        let url = Url::parse(&self.url).ok()?;
        url.query_pairs()
            .find(|(key, _)| key == "n")
            .map(|(_, value)| value.into_owned())
            .filter(|value| !value.is_empty())
    }

    fn finalize_url(&mut self, signature: Option<&str>, n_solution: Option<&str>) -> bool {
        if self.encrypted_signature.is_some() {
            let Some(signature) = signature else {
                return false;
            };
            let param = self
                .signature_param
                .as_deref()
                .filter(|param| !param.is_empty())
                .unwrap_or("signature");
            let separator = if self.url.contains('?') { '&' } else { '?' };
            self.url.push(separator);
            self.url.push_str(param);
            self.url.push('=');
            self.url.push_str(signature);
        }

        if self.n_challenge().is_some() {
            let Some(n_solution) = n_solution else {
                return false;
            };
            let Ok(mut url) = Url::parse(&self.url) else {
                return false;
            };
            let query: Vec<(String, String)> = url
                .query_pairs()
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect();
            url.set_query(None);
            {
                let mut pairs = url.query_pairs_mut();
                for (key, value) in query {
                    if key == "n" {
                        pairs.append_pair("n", n_solution);
                    } else {
                        pairs.append_pair(&key, &value);
                    }
                }
            }
            self.url = url.to_string();
        }
        true
    }
}

/// Parsed player metadata and format candidates, awaiting challenge solving.
pub(crate) struct ParsedPlayer {
    id: String,
    title: String,
    author: String,
    channel_id: Option<String>,
    duration_seconds: Option<u64>,
    view_count: Option<u64>,
    description: Option<String>,
    keywords: Vec<String>,
    is_live: bool,
    thumbnail_url: Option<String>,
    hls_manifest_url: Option<String>,
    client: String,
    pub(crate) candidates: Vec<FormatCandidate>,
    pub(crate) skipped_formats: usize,
}

impl ParsedPlayer {
    /// Applies solved signature/`n` challenges and builds the final video info.
    pub(crate) fn finalize_solved(
        mut self,
        sig_solutions: &HashMap<String, String>,
        n_solutions: &HashMap<String, String>,
    ) -> Result<VideoInfo> {
        let mut formats = Vec::new();
        let mut seen = HashSet::new();
        let mut extra_skipped = 0usize;
        let candidates = std::mem::take(&mut self.candidates);

        for mut candidate in candidates {
            let sig = candidate
                .encrypted_signature
                .as_ref()
                .and_then(|challenge| sig_solutions.get(challenge).map(String::as_str));
            let n = candidate
                .n_challenge()
                .and_then(|challenge| n_solutions.get(&challenge).cloned());
            let missing_solution = (candidate.encrypted_signature.is_some() && sig.is_none())
                || (candidate.n_challenge().is_some() && n.is_none());
            if missing_solution || !candidate.finalize_url(sig, n.as_deref()) {
                extra_skipped += 1;
                continue;
            }
            if let Some(format) = convert_candidate(&candidate, &self.client, &mut seen) {
                formats.push(format);
            }
        }

        if formats.is_empty() {
            return Err(Error::NoDownloadableFormats {
                video_id: self.id.clone(),
                skipped: self.skipped_formats + extra_skipped,
            });
        }

        let skipped_formats = self.skipped_formats + extra_skipped;
        Ok(VideoInfo {
            id: self.id,
            title: self.title,
            author: self.author,
            channel_id: self.channel_id,
            duration_seconds: self.duration_seconds,
            view_count: self.view_count,
            description: self.description,
            keywords: self.keywords,
            is_live: self.is_live,
            thumbnail_url: self.thumbnail_url,
            formats,
            hls_manifest_url: self.hls_manifest_url,
            client: self.client,
            skipped_formats,
        })
    }
}

/// Parses the JSON response of the InnerTube `player` endpoint.
///
/// Formats that require JavaScript challenges (`signatureCipher` or an `n`
/// parameter) are skipped; use [`parse_player_data`] followed by
/// [`ParsedPlayer::finalize_solved`] to resolve them.
#[cfg(test)]
pub(crate) fn parse_player_response(
    bytes: &[u8],
    expected_id: &str,
    client_key: &str,
) -> Result<VideoInfo> {
    parse_player_data(bytes, expected_id, client_key)?
        .finalize_solved(&HashMap::new(), &HashMap::new())
}

pub(crate) fn parse_player_data(
    bytes: &[u8],
    expected_id: &str,
    client_key: &str,
) -> Result<ParsedPlayer> {
    let response: RawPlayerResponse = serde_json::from_slice(bytes)?;

    if let Some(status) = response
        .playability_status
        .as_ref()
        .and_then(|status| status.status.as_deref())
    {
        if status != "OK" {
            let reason = response
                .playability_status
                .as_ref()
                .and_then(|status| status.reason.clone())
                .unwrap_or_else(|| "no reason provided".to_string());
            return Err(Error::Unplayable {
                status: status.to_string(),
                reason,
            });
        }
    }

    let details = response.video_details.unwrap_or_default();
    if let Some(returned_id) = details.video_id.as_deref() {
        if !returned_id.is_empty() && returned_id != expected_id {
            return Err(Error::VideoMismatch {
                expected: expected_id.to_string(),
                got: returned_id.to_string(),
            });
        }
    }

    let streaming = response.streaming_data.unwrap_or_default();
    let mut candidates = Vec::new();
    let mut skipped_formats = 0usize;

    for raw in streaming
        .formats
        .into_iter()
        .chain(streaming.adaptive_formats)
    {
        let Some(candidate) = build_candidate(raw, &mut skipped_formats) else {
            continue;
        };
        candidates.push(candidate);
    }

    let is_live = details.is_live_content.unwrap_or(false)
        || response
            .microformat
            .as_ref()
            .and_then(|microformat| microformat.player_microformat_renderer.as_ref())
            .and_then(|renderer| renderer.live_broadcast_details.as_ref())
            .and_then(|details| details.is_live_now)
            .unwrap_or(false);

    let thumbnail_url = details
        .thumbnail
        .as_ref()
        .and_then(|thumbnails| {
            thumbnails.thumbnails.iter().max_by_key(|thumbnail| {
                thumbnail.width.unwrap_or(0) * thumbnail.height.unwrap_or(0)
            })
        })
        .and_then(|thumbnail| thumbnail.url.clone());

    Ok(ParsedPlayer {
        id: expected_id.to_string(),
        title: details
            .title
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| expected_id.to_string()),
        author: details.author.unwrap_or_default(),
        channel_id: details.channel_id,
        duration_seconds: details.length_seconds,
        view_count: details.view_count,
        description: details.short_description,
        keywords: details.keywords.unwrap_or_default(),
        is_live,
        thumbnail_url,
        hls_manifest_url: streaming.hls_manifest_url,
        client: client_key.to_string(),
        candidates,
        skipped_formats,
    })
}

fn build_candidate(raw: RawFormat, skipped: &mut usize) -> Option<FormatCandidate> {
    if raw.stream_type.as_deref() == Some("FORMAT_STREAM_TYPE_OTF") {
        *skipped += 1;
        return None;
    }
    if raw
        .drm_families
        .as_ref()
        .is_some_and(|families| !families.is_empty())
    {
        *skipped += 1;
        return None;
    }
    if raw.itag.is_none() {
        *skipped += 1;
        return None;
    }

    if let Some(url) = raw.url.as_ref().filter(|url| !url.is_empty()) {
        return Some(FormatCandidate {
            url: url.clone(),
            raw,
            encrypted_signature: None,
            signature_param: None,
        });
    }

    let Some(cipher) = raw
        .signature_cipher
        .as_deref()
        .filter(|cipher| !cipher.is_empty())
    else {
        // SABR-only formats have neither `url` nor `signatureCipher`.
        *skipped += 1;
        return None;
    };

    let mut url = None;
    let mut signature = None;
    let mut signature_param = None;
    for (key, value) in url::form_urlencoded::parse(cipher.as_bytes()) {
        match key.as_ref() {
            "url" => url = Some(value.into_owned()),
            "s" => signature = Some(value.into_owned()),
            "sp" => signature_param = Some(value.into_owned()),
            _ => {}
        }
    }
    let (Some(url), Some(signature)) = (url.filter(|url| !url.is_empty()), signature) else {
        *skipped += 1;
        return None;
    };
    Some(FormatCandidate {
        url,
        raw,
        encrypted_signature: Some(signature),
        signature_param,
    })
}

fn convert_candidate(
    candidate: &FormatCandidate,
    client_key: &str,
    seen: &mut HashSet<(u32, Option<String>, bool)>,
) -> Option<Format> {
    let raw = &candidate.raw;
    let itag = raw.itag?;
    let audio_track = raw.audio_track.as_ref();
    let audio_track_id = audio_track.and_then(|track| track.id.clone());
    let key = (itag, audio_track_id.clone(), raw.is_drc.unwrap_or(false));
    if !seen.insert(key) {
        return None;
    }

    let mime_type = raw
        .mime_type
        .clone()
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let parsed = ParsedMime::parse(&mime_type);

    Some(Format {
        itag,
        url: candidate.url.clone(),
        mime_type,
        container: parsed.container,
        ext: parsed.ext,
        codecs: parsed.codecs,
        video_codec: parsed.video_codec,
        audio_codec: parsed.audio_codec,
        width: raw.width,
        height: raw.height,
        fps: raw.fps,
        quality: raw.quality.clone(),
        quality_label: raw.quality_label.clone(),
        bitrate: raw.bitrate,
        average_bitrate: raw.average_bitrate,
        content_length: raw.content_length,
        audio_quality: raw.audio_quality.clone(),
        audio_channels: raw.audio_channels,
        audio_sample_rate: raw.audio_sample_rate,
        approx_duration_ms: raw.approx_duration_ms,
        is_drc: raw.is_drc.unwrap_or(false),
        audio_language: audio_track_id
            .as_deref()
            .and_then(|id| id.split('.').next())
            .map(str::to_string),
        audio_track_name: audio_track.and_then(|track| track.display_name.clone()),
        client: client_key.to_string(),
    })
}

#[derive(Debug)]
struct ParsedMime {
    container: String,
    ext: String,
    codecs: Option<String>,
    video_codec: Option<String>,
    audio_codec: Option<String>,
}

impl ParsedMime {
    fn parse(mime_type: &str) -> Self {
        let (main, params) = mime_type
            .split_once(';')
            .map(|(main, params)| (main.trim(), params))
            .unwrap_or((mime_type.trim(), ""));

        let (major, subtype) = main
            .split_once('/')
            .map(|(major, subtype)| {
                (
                    major.trim().to_ascii_lowercase(),
                    subtype.trim().to_ascii_lowercase(),
                )
            })
            .unwrap_or_else(|| (String::new(), String::new()));

        let codecs = extract_codecs(params);
        let mut video_codec = None;
        let mut audio_codec = None;

        if let Some(codecs) = &codecs {
            for codec in codecs
                .split(',')
                .map(str::trim)
                .filter(|codec| !codec.is_empty())
            {
                if is_audio_codec(codec) {
                    if audio_codec.is_none() {
                        audio_codec = Some(codec.to_string());
                    }
                } else if video_codec.is_none() {
                    video_codec = Some(codec.to_string());
                }
            }
        }

        if major == "audio" && audio_codec.is_none() {
            audio_codec = Some(codecs.clone().unwrap_or_else(|| "unknown".to_string()));
        } else if major == "video" && video_codec.is_none() && audio_codec.is_none() {
            video_codec = Some(codecs.clone().unwrap_or_else(|| "unknown".to_string()));
        }

        let container = if subtype.starts_with("mp4") {
            "mp4".to_string()
        } else if subtype.starts_with("webm") {
            "webm".to_string()
        } else if subtype.starts_with("3gpp") || subtype.starts_with("3gp") {
            "3gpp".to_string()
        } else if subtype.is_empty() {
            "bin".to_string()
        } else {
            subtype.clone()
        };

        let ext = if major == "audio" && container == "mp4" {
            "m4a".to_string()
        } else if container == "3gpp" {
            "3gp".to_string()
        } else if container == "bin" {
            "bin".to_string()
        } else {
            container.clone()
        };

        Self {
            container,
            ext,
            codecs,
            video_codec,
            audio_codec,
        }
    }
}

fn extract_codecs(params: &str) -> Option<String> {
    let start = params.find("codecs=")?;
    let rest = params[start + "codecs=".len()..].trim_start();
    let value = if let Some(rest) = rest.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        rest.split(';').next().unwrap_or("").trim()
    };
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn is_audio_codec(codec: &str) -> bool {
    let codec = codec.to_ascii_lowercase();
    [
        "mp4a", "opus", "vorbis", "ac-3", "ec-3", "flac", "mp3", "alac", "pcm", "dts",
    ]
    .iter()
    .any(|prefix| codec.starts_with(prefix))
}

fn value_to_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|v| u64::try_from(v).ok()))
            .or_else(|| number.as_f64().filter(|v| *v >= 0.0).map(|v| v as u64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn value_to_f32(value: &Value) -> Option<f32> {
    match value {
        Value::Number(number) => number.as_f64().map(|v| v as f32),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn de_opt_u64<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(value_to_u64))
}

fn de_opt_u32<'de, D>(deserializer: D) -> std::result::Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value
        .as_ref()
        .and_then(value_to_u64)
        .and_then(|v| u32::try_from(v).ok()))
}

fn de_opt_f32<'de, D>(deserializer: D) -> std::result::Result<Option<f32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(value_to_f32))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawPlayerResponse {
    playability_status: Option<RawPlayabilityStatus>,
    video_details: Option<RawVideoDetails>,
    streaming_data: Option<RawStreamingData>,
    microformat: Option<RawMicroformat>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawPlayabilityStatus {
    status: Option<String>,
    reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawVideoDetails {
    video_id: Option<String>,
    title: Option<String>,
    author: Option<String>,
    channel_id: Option<String>,
    #[serde(deserialize_with = "de_opt_u64")]
    length_seconds: Option<u64>,
    #[serde(deserialize_with = "de_opt_u64")]
    view_count: Option<u64>,
    short_description: Option<String>,
    keywords: Option<Vec<String>>,
    is_live_content: Option<bool>,
    thumbnail: Option<RawThumbnailList>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawThumbnailList {
    thumbnails: Vec<RawThumbnail>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawThumbnail {
    url: Option<String>,
    #[serde(deserialize_with = "de_opt_u32")]
    width: Option<u32>,
    #[serde(deserialize_with = "de_opt_u32")]
    height: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawStreamingData {
    formats: Vec<RawFormat>,
    adaptive_formats: Vec<RawFormat>,
    hls_manifest_url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawFormat {
    #[serde(deserialize_with = "de_opt_u32")]
    itag: Option<u32>,
    url: Option<String>,
    signature_cipher: Option<String>,
    mime_type: Option<String>,
    #[serde(deserialize_with = "de_opt_u32")]
    width: Option<u32>,
    #[serde(deserialize_with = "de_opt_u32")]
    height: Option<u32>,
    #[serde(deserialize_with = "de_opt_f32")]
    fps: Option<f32>,
    #[serde(deserialize_with = "de_opt_u64")]
    bitrate: Option<u64>,
    #[serde(deserialize_with = "de_opt_u64")]
    average_bitrate: Option<u64>,
    #[serde(deserialize_with = "de_opt_u64")]
    content_length: Option<u64>,
    quality: Option<String>,
    quality_label: Option<String>,
    audio_quality: Option<String>,
    #[serde(deserialize_with = "de_opt_u32")]
    audio_channels: Option<u32>,
    #[serde(deserialize_with = "de_opt_u32")]
    audio_sample_rate: Option<u32>,
    #[serde(deserialize_with = "de_opt_u64")]
    approx_duration_ms: Option<u64>,
    is_drc: Option<bool>,
    audio_track: Option<RawAudioTrack>,
    drm_families: Option<Vec<String>>,
    #[serde(rename = "type")]
    stream_type: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawAudioTrack {
    id: Option<String>,
    display_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawMicroformat {
    player_microformat_renderer: Option<RawMicroformatRenderer>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawMicroformatRenderer {
    live_broadcast_details: Option<RawLiveBroadcastDetails>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawLiveBroadcastDetails {
    is_live_now: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_format(
        itag: u32,
        mime: &str,
        height: Option<u32>,
        bitrate: u64,
        url: &str,
    ) -> Format {
        let parsed = ParsedMime::parse(mime);
        Format {
            itag,
            url: url.to_string(),
            mime_type: mime.to_string(),
            container: parsed.container,
            ext: parsed.ext,
            codecs: parsed.codecs,
            video_codec: parsed.video_codec,
            audio_codec: parsed.audio_codec,
            width: height.map(|h| h * 16 / 9),
            height,
            fps: Some(30.0),
            quality: None,
            quality_label: None,
            bitrate: Some(bitrate),
            average_bitrate: None,
            content_length: Some(1000),
            audio_quality: None,
            audio_channels: None,
            audio_sample_rate: None,
            approx_duration_ms: None,
            is_drc: false,
            audio_language: None,
            audio_track_name: None,
            client: "visionos".to_string(),
        }
    }

    fn sample_info() -> VideoInfo {
        VideoInfo {
            id: "dQw4w9WgXcQ".to_string(),
            title: "Test".to_string(),
            author: "Author".to_string(),
            channel_id: None,
            duration_seconds: Some(10),
            view_count: None,
            description: None,
            keywords: vec![],
            is_live: false,
            thumbnail_url: None,
            hls_manifest_url: None,
            client: "visionos".to_string(),
            skipped_formats: 0,
            formats: vec![
                sample_format(
                    137,
                    "video/mp4; codecs=\"avc1.640028\"",
                    Some(1080),
                    4_000_000,
                    "https://v/137",
                ),
                sample_format(
                    247,
                    "video/webm; codecs=\"vp9\"",
                    Some(720),
                    800_000,
                    "https://v/247",
                ),
                sample_format(
                    140,
                    "audio/mp4; codecs=\"mp4a.40.2\"",
                    None,
                    130_000,
                    "https://a/140",
                ),
                sample_format(
                    251,
                    "audio/webm; codecs=\"opus\"",
                    None,
                    136_000,
                    "https://a/251",
                ),
                sample_format(
                    18,
                    "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"",
                    Some(360),
                    500_000,
                    "https://m/18",
                ),
            ],
        }
    }

    #[test]
    fn classifies_mime_and_codecs() {
        let info = sample_info();
        let video = info.format_by_itag(137).unwrap();
        assert!(video.is_video_only());
        assert_eq!(video.container, "mp4");
        assert_eq!(video.ext, "mp4");
        assert_eq!(video.video_codec.as_deref(), Some("avc1.640028"));
        assert!(video.audio_codec.is_none());

        let audio = info.format_by_itag(251).unwrap();
        assert!(audio.is_audio_only());
        assert_eq!(audio.container, "webm");
        assert_eq!(audio.ext, "webm");
        assert_eq!(audio.audio_codec.as_deref(), Some("opus"));

        let muxed = info.format_by_itag(18).unwrap();
        assert!(muxed.is_muxed());
        assert_eq!(muxed.video_codec.as_deref(), Some("avc1.42001E"));
        assert_eq!(muxed.audio_codec.as_deref(), Some("mp4a.40.2"));
    }

    #[test]
    fn selects_best_formats() {
        let info = sample_info();
        assert_eq!(info.best_video().unwrap().itag, 247);
        assert_eq!(info.best_video_in_container("mp4").unwrap().itag, 137);
        assert_eq!(info.best_video_in_container("webm").unwrap().itag, 247);
        assert_eq!(info.best_audio().unwrap().itag, 251);
        assert_eq!(info.best_opus_audio().unwrap().itag, 251);
        assert_eq!(info.best_audio_in_container("mp4").unwrap().itag, 140);
        assert_eq!(info.best_muxed().unwrap().itag, 18);
    }

    #[test]
    fn prefers_vp9_over_h264_and_falls_back_to_h264() {
        let mut info = sample_info();
        assert_eq!(info.best_video().unwrap().itag, 247);

        info.formats.retain(|format| format.itag != 247);
        assert_eq!(info.best_video().unwrap().itag, 137);
    }

    #[test]
    fn prefers_opus_even_when_aac_has_a_higher_bitrate() {
        let mut info = sample_info();
        let aac = info
            .formats
            .iter_mut()
            .find(|format| format.itag == 140)
            .unwrap();
        aac.bitrate = Some(160_000);
        assert_eq!(info.best_audio().unwrap().itag, 251);
        assert_eq!(info.best_opus_audio().unwrap().itag, 251);

        info.formats.retain(|format| format.itag != 251);
        assert_eq!(info.best_audio().unwrap().itag, 140);
    }

    #[test]
    fn parses_real_player_response() {
        let json = r#"{
          "playabilityStatus": {"status": "OK"},
          "videoDetails": {
            "videoId": "dQw4w9WgXcQ",
            "title": "Rick Astley - Never Gonna Give You Up",
            "lengthSeconds": "213",
            "channelId": "UCuAXFkgsw1L7xaCfnd5JJOw",
            "shortDescription": "desc",
            "keywords": ["rick"],
            "viewCount": "1847394801",
            "author": "Rick Astley",
            "isLiveContent": false,
            "thumbnail": {"thumbnails": [
              {"url": "https://i.ytimg.com/a.jpg", "width": 320, "height": 180},
              {"url": "https://i.ytimg.com/b.jpg", "width": 1280, "height": 720}
            ]}
          },
          "streamingData": {
            "adaptiveFormats": [
              {
                "itag": 137,
                "url": "https://rr1.googlevideo.com/videoplayback?id=137",
                "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                "bitrate": 4334157,
                "width": 1920,
                "height": 1080,
                "contentLength": "80911999",
                "quality": "hd1080",
                "fps": 25,
                "qualityLabel": "1080p",
                "averageBitrate": 3040000,
                "approxDurationMs": "213040"
              },
              {
                "itag": 140,
                "url": "https://rr1.googlevideo.com/videoplayback?id=140",
                "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                "bitrate": 130677,
                "contentLength": "3449447",
                "quality": "tiny",
                "audioQuality": "AUDIO_QUALITY_MEDIUM",
                "approxDurationMs": "213159",
                "audioSampleRate": "44100",
                "audioChannels": 2,
                "audioTrack": {"id": "en.4", "displayName": "English"}
              },
              {
                "itag": 313,
                "signatureCipher": "s=abc&url=https%3A%2F%2Fexample.com",
                "mimeType": "video/webm; codecs=\"vp9\""
              }
            ],
            "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_variant/x"
          }
        }"#;

        let info = parse_player_response(json.as_bytes(), "dQw4w9WgXcQ", "visionos").unwrap();
        assert_eq!(info.title, "Rick Astley - Never Gonna Give You Up");
        assert_eq!(info.author, "Rick Astley");
        assert_eq!(info.duration_seconds, Some(213));
        assert_eq!(info.view_count, Some(1847394801));
        assert_eq!(
            info.thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/b.jpg")
        );
        assert_eq!(info.formats.len(), 2);
        assert_eq!(info.skipped_formats, 1);
        assert_eq!(info.client, "visionos");
        assert_eq!(info.best_video().unwrap().itag, 137);
        assert_eq!(info.best_audio().unwrap().itag, 140);
        assert_eq!(
            info.best_audio().unwrap().audio_language.as_deref(),
            Some("en")
        );
        assert_eq!(info.best_audio().unwrap().audio_channels, Some(2));
        assert_eq!(info.best_audio().unwrap().content_length, Some(3449447));
        assert!(info.hls_manifest_url.is_some());
    }

    #[test]
    fn reports_unplayable_response() {
        let json = r#"{
          "playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Sign in to confirm you're not a bot"}
        }"#;
        let err = parse_player_response(json.as_bytes(), "dQw4w9WgXcQ", "visionos").unwrap_err();
        match err {
            Error::Unplayable { status, reason } => {
                assert_eq!(status, "LOGIN_REQUIRED");
                assert!(reason.contains("Sign in"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn resolves_signature_and_n_challenges() {
        let json = r#"{
          "playabilityStatus": {"status": "OK"},
          "videoDetails": {"videoId": "dQw4w9WgXcQ", "title": "Test"},
          "streamingData": {
            "adaptiveFormats": [
              {
                "itag": 140,
                "url": "https://example.com/videoplayback?foo=bar&n=challenge_n",
                "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                "bitrate": 130000
              },
              {
                "itag": 137,
                "signatureCipher": "s=challenge_sig&sp=signature&url=https%3A%2F%2Fexample.com%2Fvideoplayback%3Ffoo%3Dbar%26n%3Dchallenge_both",
                "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                "bitrate": 4000000,
                "height": 1080
              }
            ]
          }
        }"#;

        let parsed = parse_player_data(json.as_bytes(), "dQw4w9WgXcQ", "web").unwrap();
        let mut sig = HashMap::new();
        sig.insert("challenge_sig".to_string(), "solved_sig".to_string());
        let mut n = HashMap::new();
        n.insert("challenge_n".to_string(), "solved_n".to_string());
        n.insert("challenge_both".to_string(), "solved_both".to_string());

        let info = parsed.finalize_solved(&sig, &n).unwrap();
        assert_eq!(info.formats.len(), 2);
        let audio = info.format_by_itag(140).unwrap();
        assert!(audio.url.contains("n=solved_n"));
        assert!(!audio.url.contains("challenge_n"));
        let video = info.format_by_itag(137).unwrap();
        assert!(video.url.contains("foo=bar"));
        assert!(video.url.contains("n=solved_both"));
        assert!(video.url.contains("signature=solved_sig"));
        assert_eq!(info.skipped_formats, 0);
    }

    #[test]
    fn unsolved_challenges_are_counted_as_skipped() {
        let json = r#"{
          "playabilityStatus": {"status": "OK"},
          "videoDetails": {"videoId": "dQw4w9WgXcQ", "title": "Test"},
          "streamingData": {
            "formats": [
              {
                "itag": 18,
                "signatureCipher": "s=abc&url=https%3A%2F%2Fexample.com%2Fvideo",
                "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\""
              }
            ]
          }
        }"#;
        let err = parse_player_response(json.as_bytes(), "dQw4w9WgXcQ", "web").unwrap_err();
        match err {
            Error::NoDownloadableFormats { skipped, .. } => assert_eq!(skipped, 1),
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
