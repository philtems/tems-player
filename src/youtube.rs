//! YouTube audio support backed by the local `ytdl` crate.
//!
//! Sources use the portable `youtube://` scheme: the `https://` part is
//! implied, so `youtube://www.youtube.com/watch?v=...` and
//! `youtube://www.youtube.com/playlist?list=...` are accepted.  A link is
//! classified as either a single video or a playlist; playlists are expanded
//! into one entry per video, while single videos are resolved lazily when the
//! track is decoded (using the best available audio-only stream).

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

const COOKIES_FILE: &str = "youtube-cookies.txt";
const AUTH_INFO_FILE: &str = "youtube-auth.json";

/// Non-sensitive summary of the saved YouTube authentication.
#[derive(Debug, Clone)]
pub struct YoutubeAuthInfo {
    pub authenticated: bool,
    pub cookie_count: usize,
}

/// Loads the YouTube authentication saved in the settings directory, if any.
pub fn load_auth() -> Result<Option<ytdl::Auth>> {
    let dir = super::settings::settings_dir()?;
    load_auth_from(&dir)
}

fn load_auth_from(dir: &Path) -> Result<Option<ytdl::Auth>> {
    let path = dir.join(COOKIES_FILE);
    if !path.exists() {
        return Ok(None);
    }
    let auth = ytdl::Auth::from_file(&path)
        .with_context(|| format!("Could not read YouTube cookies from {}", path.display()))?;
    if auth.is_empty() {
        Ok(None)
    } else {
        Ok(Some(auth))
    }
}

fn authenticated_client() -> Result<ytdl::Client> {
    let client = ytdl::Client::new()?;
    Ok(match load_auth()? {
        Some(auth) => client.with_auth(auth),
        None => client,
    })
}

/// Returns the summary of the saved YouTube authentication (`None` when no
/// cookies have been saved).
pub fn auth_info() -> Result<Option<YoutubeAuthInfo>> {
    let dir = super::settings::settings_dir()?;
    let Some(auth) = load_auth_from(&dir)? else {
        return Ok(None);
    };
    Ok(Some(auth_info_from(&auth)))
}

fn cookie_count(auth: &ytdl::Auth) -> usize {
    auth.to_netscape()
        .lines()
        .filter(|line| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with('#')
        })
        .count()
}

fn auth_info_from(auth: &ytdl::Auth) -> YoutubeAuthInfo {
    YoutubeAuthInfo {
        authenticated: auth.has_sapisid(),
        cookie_count: cookie_count(auth),
    }
}

/// Outcome of an interactive YouTube sign-in through the `ytdl-login` helper.
pub enum SignInOutcome {
    SignedIn(YoutubeAuthInfo),
    Cancelled,
}

/// Runs the dedicated `ytdl-login` helper in a separate process, loads the
/// cookies it exported and saves them in the settings directory.
///
/// The helper is kept out of the GUI process so its WebView event loop cannot
/// interfere with the host event loop and closing the login window can never
/// close TeMS Player.
pub fn sign_in() -> Result<SignInOutcome> {
    let dir = super::settings::settings_dir()?;
    let helper = ytdl_login_binary()?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_path = dir.join(format!(
        ".youtube-login-{}-{nonce}.cookies.txt",
        std::process::id()
    ));

    let output = Command::new(&helper)
        .arg("--output")
        .arg(&temp_path)
        .output()
        .with_context(|| format!("Could not launch YouTube login helper {}", helper.display()));
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
    };

    if !output.status.success() {
        let _ = fs::remove_file(&temp_path);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.to_ascii_lowercase().contains("cancelled") {
            return Ok(SignInOutcome::Cancelled);
        }
        bail!(if stderr.is_empty() {
            format!("YouTube login helper exited with {}", output.status)
        } else {
            stderr
        });
    }

    let auth = match ytdl::Auth::from_file(&temp_path) {
        Ok(auth) => auth,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(error).context("Could not read cookies written by the YouTube login helper");
        }
    };
    let _ = fs::remove_file(&temp_path);
    if auth.is_empty() {
        bail!("The YouTube login helper did not save any cookies");
    }
    Ok(SignInOutcome::SignedIn(save_auth(&auth)?))
}

fn ytdl_login_binary() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("YTDL_LOGIN_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        bail!("YTDL_LOGIN_BIN does not point to a file: {}", path.display());
    }

    let file_name = format!("ytdl-login{}", std::env::consts::EXE_SUFFIX);
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(dir) = current_exe.parent() {
            let sibling = dir.join(&file_name);
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
    }

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(&file_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    bail!(
        "Could not find the YouTube login helper `{file_name}` next to the application.          Build the `ytdl-login` binary or set YTDL_LOGIN_BIN to its path."
    )
}

/// Persists cookies obtained after a YouTube sign-in into the settings
/// directory and returns a summary of the saved authentication.
pub fn save_auth(auth: &ytdl::Auth) -> Result<YoutubeAuthInfo> {
    let dir = super::settings::settings_dir()?;
    let cookies = auth.to_netscape();
    write_private_file(&dir.join(COOKIES_FILE), cookies.as_bytes())?;
    let saved_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let info = serde_json::json!({
        "saved_at": saved_at,
        "authenticated": auth.has_sapisid(),
        "cookie_count": cookie_count(auth),
    });
    write_private_file(
        &dir.join(AUTH_INFO_FILE),
        serde_json::to_string_pretty(&info)?.as_bytes(),
    )?;
    Ok(auth_info_from(auth))
}

/// Removes the saved YouTube cookies and metadata from the settings directory.
pub fn clear_auth() -> Result<()> {
    let dir = super::settings::settings_dir()?;
    for file in [COOKIES_FILE, AUTH_INFO_FILE] {
        let path = dir.join(file);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Could not remove {}", path.display()));
            }
        }
    }
    Ok(())
}

fn write_private_file(path: &Path, content: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("Could not write {}", path.display()))?;
        file.write_all(content)
            .with_context(|| format!("Could not write {}", path.display()))?;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        fs::write(path, content)
            .with_context(|| format!("Could not write {}", path.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum LinkKind {
    Video(String),
    Playlist(String),
}

#[derive(Debug, Clone)]
pub struct PlaylistEntry {
    pub video_id: String,
    pub title: Option<String>,
    pub author: Option<String>,
}

impl PlaylistEntry {
    /// Playlist label in the `Artist - Title` form, falling back to whichever
    /// part is available.
    pub fn display_name(&self) -> String {
        track_label(
            self.author.as_deref(),
            self.title.as_deref(),
            &self.video_id,
        )
    }
}

/// Strips YouTube Music's auto-generated ` - Topic` channel suffix so the
/// displayed artist is the artist name itself.
fn clean_author(author: &str) -> &str {
    let author = author.trim();
    const SUFFIX: &str = " - Topic";
    if author.len() >= SUFFIX.len() {
        let split = author.len() - SUFFIX.len();
        if author.is_char_boundary(split) && author[split..].eq_ignore_ascii_case(SUFFIX) {
            return author[..split].trim_end();
        }
    }
    author
}

/// Builds a playlist label as `Artist - Title`, omitting missing parts and
/// falling back to `fallback` when both are empty.
pub fn track_label(author: Option<&str>, title: Option<&str>, fallback: &str) -> String {
    let author = author.map(clean_author).filter(|author| !author.is_empty());
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    match (author, title) {
        (Some(author), Some(title)) => format!("{author} - {title}"),
        (Some(author), None) => author.to_string(),
        (None, Some(title)) => title.to_string(),
        (None, None) => fallback.to_string(),
    }
}

/// Returns `true` when `source` uses the `youtube://` scheme.
pub fn is_youtube_source(source: &Path) -> bool {
    let text = source.to_string_lossy();
    let Some((scheme, rest)) = text.split_once("://") else {
        return false;
    };
    scheme.eq_ignore_ascii_case("youtube") && !rest.trim().is_empty()
}

/// Strips the `youtube://` prefix (case-insensitively) and restores the
/// implied `https://` for links, while still accepting raw video/playlist ids.
pub fn normalize_input(input: &str) -> String {
    let trimmed = input.trim();
    let rest = strip_youtube_prefix(trimmed).unwrap_or(trimmed).trim();
    if rest.is_empty() {
        return String::new();
    }
    if let Some((scheme, tail)) = split_http_scheme(rest) {
        return format!("{scheme}://{}", canonicalize_host(tail));
    }
    let lower = rest.to_ascii_lowercase();
    if lower.starts_with("www.youtube.com")
        || lower.starts_with("youtube.com")
        || lower.starts_with("m.youtube.com")
        || lower.starts_with("music.youtube.com")
        || lower.starts_with("youtu.be")
        || lower.contains("youtube.com")
        || lower.contains("youtu.be")
        || lower.contains("youtube-nocookie.com")
    {
        return format!("https://{}", canonicalize_host(rest));
    }
    if lower.starts_with("watch?")
        || lower.starts_with("playlist?")
        || lower.starts_with("browse/")
    {
        return format!("https://www.youtube.com/{rest}");
    }
    rest.to_string()
}

fn strip_youtube_prefix(text: &str) -> Option<&str> {
    if text.len() >= "youtube://".len()
        && text[.."youtube://".len()].eq_ignore_ascii_case("youtube://")
    {
        Some(&text["youtube://".len()..])
    } else {
        None
    }
}

/// Splits an explicit `http://` or `https://` scheme (case-insensitively).
fn split_http_scheme(text: &str) -> Option<(&'static str, &str)> {
    for scheme in ["https://", "http://"] {
        if text.len() >= scheme.len() && text[..scheme.len()].eq_ignore_ascii_case(scheme) {
            return Some((&scheme[..scheme.len() - 3], &text[scheme.len()..]));
        }
    }
    None
}

/// YouTube Music links are served by the standard YouTube frontend.
fn canonicalize_host(rest: &str) -> String {
    let authority_end = rest
        .find(['/', '?', '#'])
        .unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.eq_ignore_ascii_case("music.youtube.com") {
        format!("www.youtube.com{}", &rest[authority_end..])
    } else {
        rest.to_string()
    }
}

/// Normalises a `youtube://` source into a URL/id understood by `ytdl`.
pub fn normalize_source(source: &Path) -> String {
    normalize_input(&source.to_string_lossy())
}

/// Detects whether a YouTube link points to a single video or a playlist.
pub fn classify_text(input: &str) -> Result<LinkKind> {
    let normalized = normalize_input(input);
    if normalized.is_empty() {
        bail!("Empty YouTube link");
    }

    let looks_like_playlist_url = if normalized.starts_with("http://")
        || normalized.starts_with("https://")
    {
        Url::parse(&normalized).ok().is_some_and(|url| {
            let host = url.host_str().unwrap_or("").to_ascii_lowercase();
            let is_short = host == "youtu.be" || host == "www.youtu.be";
            let path = url.path();
            !is_short
                && (path == "/playlist"
                    || path.starts_with("/playlist/")
                    || path.starts_with("/browse")
                    || path.ends_with("/playlist"))
        })
    } else {
        false
    };

    if looks_like_playlist_url {
        if let Ok(id) = ytdl::parse_playlist_id(&normalized) {
            return Ok(LinkKind::Playlist(id));
        }
    }

    if let Ok(video_id) = ytdl::parse_video_id(&normalized) {
        return Ok(LinkKind::Video(video_id));
    }

    if let Ok(playlist_id) = ytdl::parse_playlist_id(&normalized) {
        return Ok(LinkKind::Playlist(playlist_id));
    }

    bail!("Not a recognised YouTube video or playlist link: {input}")
}

/// Detects whether a `youtube://` source is a video or a playlist.
pub fn classify_source(source: &Path) -> Result<LinkKind> {
    classify_text(&source.to_string_lossy())
}

/// Returns `true` for a standard `http(s)://` YouTube link, as well as
/// schemeless links such as `youtube.com/...` or `youtu.be/...`.
pub fn is_youtube_web_url(input: &str) -> bool {
    let trimmed = input.trim();
    if strip_youtube_prefix(trimmed).is_some() {
        return false;
    }
    let normalized = normalize_input(trimmed);
    let Ok(url) = Url::parse(&normalized) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let is_youtube_host = matches!(
        host.as_str(),
        "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "music.youtube.com"
            | "youtu.be"
            | "www.youtu.be"
            | "youtube-nocookie.com"
            | "www.youtube-nocookie.com"
    ) || host.ends_with(".youtube.com")
        || host.ends_with(".youtube-nocookie.com");
    is_youtube_host && classify_text(trimmed).is_ok()
}

/// Converts a standard `http(s)://` YouTube link into the portable
/// `youtube://` source form.  `music.youtube.com` is rewritten to
/// `www.youtube.com`.
pub fn web_url_source(input: &str) -> PathBuf {
    let trimmed = input.trim();
    let normalized = normalize_input(trimmed);
    if let Some((_, rest)) = split_http_scheme(&normalized) {
        PathBuf::from(format!("youtube://{rest}"))
    } else {
        PathBuf::from(trimmed)
    }
}

/// Canonical portable source for a YouTube video id.
pub fn watch_source(video_id: &str) -> PathBuf {
    PathBuf::from(format!(
        "youtube://www.youtube.com/watch?v={video_id}"
    ))
}

/// Short human-readable label used before the real title is known.
pub fn display_name(source: &Path) -> Option<String> {
    match classify_source(source).ok()? {
        LinkKind::Video(id) => Some(format!("YouTube: {id}")),
        LinkKind::Playlist(id) => Some(format!("YouTube playlist: {id}")),
    }
}

/// Fetches all playable entries of a YouTube playlist.
pub fn playlist_entries(source: &Path) -> Result<Vec<PlaylistEntry>> {
    match classify_source(source)? {
        LinkKind::Playlist(_) => {}
        LinkKind::Video(_) => bail!("This YouTube link is a video, not a playlist"),
    }
    let normalized = normalize_source(source);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let client = authenticated_client()?;
        let playlist = client.playlist_info(&normalized).await?;
        Ok(playlist
            .items
            .into_iter()
            .filter(|item| item.is_playable != Some(false))
            .map(|item| PlaylistEntry {
                title: (!item.title.trim().is_empty()).then(|| item.title.trim().to_string()),
                author: item
                    .author
                    .as_deref()
                    .map(str::trim)
                    .filter(|author| !author.is_empty())
                    .map(str::to_string),
                video_id: item.video_id,
            })
            .collect())
    })
}

/// Fetches the metadata of a single YouTube video and returns its playlist
/// label in the `Artist - Title` form.
pub fn video_display_name(source: &Path) -> Result<String> {
    match classify_source(source)? {
        LinkKind::Video(_) => {}
        LinkKind::Playlist(id) => {
            bail!("YouTube playlist {id} must be expanded into its items before reading its title")
        }
    }
    let normalized = normalize_source(source);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let client = authenticated_client()?;
        let info = client.video_info(&normalized).await?;
        Ok(track_label(Some(&info.author), Some(&info.title), &info.id))
    })
}

/// Searches YouTube Music for tracks, albums or artists.
///
/// `kind` of `None` performs the mixed first-page search; `Some(kind)` follows
/// the matching result shelf until `limit` items are collected.
pub fn search_music(
    query: &str,
    kind: Option<ytdl::SearchKind>,
    limit: usize,
) -> Result<ytdl::SearchResults> {
    let query = query.trim().to_string();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let client = authenticated_client()?;
        match kind {
            Some(kind) => Ok(client.search_filtered(&query, kind, limit).await?),
            None => Ok(client.search(&query).await?),
        }
    })
}

/// Lists the albums of a YouTube Music artist (name, browse id or URL).
pub fn artist_albums(artist: &str) -> Result<ytdl::ArtistAlbums> {
    let artist = artist.trim().to_string();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let client = authenticated_client()?;
        Ok(client.artist_albums(&artist).await?)
    })
}

/// Fetches an album and its ordered track list from its browse id.
pub fn album_info(album_browse_id: &str) -> Result<ytdl::AlbumInfo> {
    let album_browse_id = album_browse_id.trim().to_string();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let client = authenticated_client()?;
        Ok(client.album_info_by_id(&album_browse_id).await?)
    })
}

/// Fetches the tracks of an artist through a filtered YouTube Music search.
///
/// The `ytdl` crate exposes artist albums and album tracklists; an artist's
/// individual tracks are obtained by searching song results for the artist
/// name and following the song shelf continuations.
pub fn artist_tracks(artist_name: &str, limit: usize) -> Result<Vec<ytdl::SearchItem>> {
    let artist_name = artist_name.trim().to_string();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let client = authenticated_client()?;
        let results = client
            .search_filtered(&artist_name, ytdl::SearchKind::Song, limit)
            .await?;
        Ok(results
            .items
            .into_iter()
            .filter(|item| item.video_id.is_some())
            .collect())
    })
}

/// Resolves a single YouTube video and downloads its best available audio
/// stream into memory.
pub fn fetch_audio_bytes(source: &Path) -> Result<Vec<u8>> {
    match classify_source(source)? {
        LinkKind::Video(_) => {}
        LinkKind::Playlist(id) => {
            bail!("YouTube playlist {id} must be expanded into its items before playback")
        }
    }
    let normalized = normalize_source(source);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let client = authenticated_client()?;
        let info = client.video_info(&normalized).await?;
        // Prefer the highest-quality audio-only Opus stream (YouTube itag 251
        // or equivalent); fall back to any audio-only stream, then muxed.
        let format = info
            .best_opus_audio()
            .or_else(|| info.best_audio())
            .or_else(|| info.best_muxed())
            .context("No downloadable audio format for this YouTube video")?;
        client
            .download_format_bytes(format)
            .await
            .with_context(|| format!("Could not download YouTube audio for {}", info.id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_youtube_scheme_and_implied_https() {
        assert_eq!(
            normalize_input("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert_eq!(
            normalize_input("YOUTUBE://youtu.be/dQw4w9WgXcQ?t=10"),
            "https://youtu.be/dQw4w9WgXcQ?t=10"
        );
        assert_eq!(
            normalize_input("youtube://watch?v=dQw4w9WgXcQ"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert_eq!(
            normalize_input("youtube://dQw4w9WgXcQ"),
            "dQw4w9WgXcQ"
        );
        assert_eq!(
            normalize_input("https://youtube.com/watch?v=dQw4w9WgXcQ"),
            "https://youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert_eq!(
            normalize_input("https://music.youtube.com/watch?v=dQw4w9WgXcQ"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert_eq!(
            normalize_input("MUSIC.YOUTUBE.COM/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"),
            "https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"
        );
        assert_eq!(
            normalize_input("HTTPS://WWW.YOUTUBE.COM/watch?v=dQw4w9WgXcQ"),
            "https://WWW.YOUTUBE.COM/watch?v=dQw4w9WgXcQ"
        );
    }

    #[test]
    fn classifies_video_and_playlist_links() {
        assert_eq!(
            classify_text("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap(),
            LinkKind::Video("dQw4w9WgXcQ".to_string())
        );
        assert_eq!(
            classify_text("youtube://youtu.be/dQw4w9WgXcQ?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI")
                .unwrap(),
            LinkKind::Video("dQw4w9WgXcQ".to_string())
        );
        assert_eq!(
            classify_text(
                "youtube://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"
            )
            .unwrap(),
            LinkKind::Playlist("PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI".to_string())
        );
        assert_eq!(
            classify_text("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI")
                .unwrap(),
            LinkKind::Video("dQw4w9WgXcQ".to_string())
        );
        assert_eq!(
            classify_text("youtube://PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI").unwrap(),
            LinkKind::Playlist("PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI".to_string())
        );
        assert!(classify_text("youtube://example.com/not-youtube").is_err());
    }

    #[test]
    fn recognises_standard_youtube_web_links() {
        assert!(is_youtube_web_url(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        ));
        assert!(is_youtube_web_url(
            "https://youtu.be/dQw4w9WgXcQ"
        ));
        assert!(!is_youtube_web_url("https://example.com/watch?v=dQw4w9WgXcQ"));
        assert_eq!(
            web_url_source("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            PathBuf::from("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert_eq!(
            web_url_source("https://youtube.com/watch?v=dQw4w9WgXcQ"),
            PathBuf::from("youtube://youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert_eq!(
            web_url_source("https://music.youtube.com/watch?v=dQw4w9WgXcQ"),
            PathBuf::from("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert_eq!(
            web_url_source("music.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"),
            PathBuf::from(
                "youtube://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"
            )
        );
        assert_eq!(
            web_url_source("youtu.be/dQw4w9WgXcQ?si=abc"),
            PathBuf::from("youtube://youtu.be/dQw4w9WgXcQ?si=abc")
        );
        assert_eq!(
            web_url_source("www.youtube.com/shorts/dQw4w9WgXcQ"),
            PathBuf::from("youtube://www.youtube.com/shorts/dQw4w9WgXcQ")
        );
        assert!(is_youtube_web_url("https://music.youtube.com/watch?v=dQw4w9WgXcQ"));
        assert!(is_youtube_web_url("youtube.com/watch?v=dQw4w9WgXcQ"));
        assert!(is_youtube_web_url("youtu.be/dQw4w9WgXcQ"));
        assert!(!is_youtube_web_url("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ"));
    }

    #[test]
    fn formats_track_labels_with_artist_then_title() {
        assert_eq!(
            track_label(Some("Rick Astley"), Some("Never Gonna Give You Up"), "id"),
            "Rick Astley - Never Gonna Give You Up"
        );
        assert_eq!(
            track_label(
                Some(" Rick Astley - Topic "),
                Some(" Never Gonna Give You Up "),
                "id"
            ),
            "Rick Astley - Never Gonna Give You Up"
        );
        assert_eq!(track_label(Some(""), Some("Title"), "id"), "Title");
        assert_eq!(track_label(Some("Artist"), Some(""), "id"), "Artist");
        assert_eq!(track_label(None, None, "fallback-id"), "fallback-id");

        let entry = PlaylistEntry {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: Some("Never Gonna Give You Up".to_string()),
            author: Some("Rick Astley".to_string()),
        };
        assert_eq!(entry.display_name(), "Rick Astley - Never Gonna Give You Up");
    }

    #[test]
    fn canonical_watch_source_round_trips() {
        let source = watch_source("dQw4w9WgXcQ");
        assert!(is_youtube_source(&source));
        assert_eq!(
            classify_source(&source).unwrap(),
            LinkKind::Video("dQw4w9WgXcQ".to_string())
        );
        assert_eq!(
            display_name(&source).as_deref(),
            Some("YouTube: dQw4w9WgXcQ")
        );
    }

    #[test]
    fn saves_and_clears_youtube_auth_in_settings_folder() {
        let dir = std::env::temp_dir().join(format!(
            "tems-player-youtube-auth-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let auth = ytdl::Auth::from_cookie_header("SAPISID=secret; __Secure-3PSID=psid");
        let cookies = auth.to_netscape();
        write_private_file(&dir.join(COOKIES_FILE), cookies.as_bytes()).unwrap();
        let saved_at = 1_700_000_000u64;
        write_private_file(
            &dir.join(AUTH_INFO_FILE),
            serde_json::json!({ "saved_at": saved_at }).to_string().as_bytes(),
        )
        .unwrap();

        let loaded = load_auth_from(&dir).unwrap().unwrap();
        assert!(loaded.has_sapisid());
        let info = auth_info_from(&loaded);
        assert!(info.authenticated);
        assert_eq!(info.cookie_count, 2);
        let metadata: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(AUTH_INFO_FILE)).unwrap()).unwrap();
        assert_eq!(metadata["saved_at"], saved_at);

        let _ = fs::remove_dir_all(&dir);
    }
}
