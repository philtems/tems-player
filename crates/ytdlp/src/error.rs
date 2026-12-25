use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("no YouTube video id found in {0:?}")]
    VideoIdNotFound(String),

    #[error("no YouTube playlist id found in {0:?}")]
    PlaylistIdNotFound(String),

    #[error("search query is empty")]
    EmptyQuery,

    #[error("no YouTube Music artist found for {0:?}")]
    ArtistNotFound(String),

    #[error("artist {artist_id} is unavailable: {reason}")]
    ArtistUnavailable { artist_id: String, reason: String },

    #[error("no YouTube Music album found for {0:?}")]
    AlbumNotFound(String),

    #[error("album {album_id} is unavailable: {reason}")]
    AlbumUnavailable { album_id: String, reason: String },

    #[error("playlist {playlist_id} is unavailable: {reason}")]
    PlaylistUnavailable { playlist_id: String, reason: String },

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid cookies: {0}")]
    InvalidCookies(String),

    #[error("video is unavailable ({status}): {reason}")]
    Unplayable { status: String, reason: String },

    #[error("YouTube returned video {got} instead of {expected}")]
    VideoMismatch { expected: String, got: String },

    #[error("no downloadable format for video {video_id} ({skipped} format(s) skipped)")]
    NoDownloadableFormats { video_id: String, skipped: usize },

    #[error("no JavaScript runtime found to solve YouTube challenges (install deno, node or bun, or set YTDL_JS_RUNTIME)")]
    JsRuntimeNotFound,

    #[error("JavaScript challenge solving failed: {0}")]
    JsChallenge(String),

    #[error("format {0} not found")]
    FormatNotFound(u32),

    #[error("format {itag} has no {kind} stream")]
    WrongFormatKind { itag: u32, kind: &'static str },

    #[error("format selection failed: {0}")]
    FormatSelection(String),

    #[error("HTTP download failed ({status}) for {url}")]
    DownloadStatus { status: u16, url: String },

    #[error("ffmpeg not found ({0})")]
    FfmpegNotFound(String),

    #[error("ffmpeg failed ({status}): {stderr}")]
    FfmpegFailed { status: i32, stderr: String },
}

pub type Result<T> = std::result::Result<T, Error>;
