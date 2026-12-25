//! Independent Rust library and CLI to inspect formats and download public
//! YouTube videos/audio.
//!
//! The library exposes the raw streams: video-only, audio-only and muxed
//! formats are returned separately. Muxing and audio conversion are left to
//! the caller (the bundled CLI uses `ffmpeg` for that).

pub mod auth;
pub mod download;
pub mod error;
pub mod innertube;
pub mod jsc;
pub mod model;
pub mod music;
pub mod playlist;
pub mod playlist_id;
pub mod search;
pub mod video_id;

pub use auth::Auth;
pub use download::{DownloadProgress, DownloadSummary};
pub use error::{Error, Result};
pub use model::{Format, VideoInfo};
pub use music::{AlbumInfo, AlbumSummary, AlbumTrack, ArtistAlbums};
pub use playlist::{PlaylistInfo, PlaylistItem};
pub use playlist_id::{is_valid_playlist_id, parse_playlist_id};
pub use search::{SearchContinuation, SearchItem, SearchKind, SearchResults};
pub use video_id::{is_valid_video_id, parse_video_id};

use std::path::Path;

pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

/// Asynchronous YouTube client.
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    user_agent: Option<String>,
    auth: Auth,
}

impl Client {
    /// Creates a client with a default HTTP configuration.
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(DEFAULT_USER_AGENT)
            .build()?;
        Ok(Self {
            http,
            user_agent: None,
            auth: Auth::default(),
        })
    }

    /// Creates a client that uses a custom `User-Agent` for InnerTube requests
    /// and media downloads.
    ///
    /// YouTube may reject a custom agent that does not match the client profile
    /// used for extraction; the default profile agents are recommended unless
    /// you specifically need an override.
    pub fn with_user_agent(user_agent: impl Into<String>) -> Result<Self> {
        let user_agent = user_agent.into();
        let http = reqwest::Client::builder().user_agent(&user_agent).build()?;
        Ok(Self {
            http,
            user_agent: Some(user_agent),
            auth: Auth::default(),
        })
    }

    /// Creates a client from a preconfigured `reqwest::Client`.
    pub fn with_http_client(http: reqwest::Client) -> Self {
        Self {
            http,
            user_agent: None,
            auth: Auth::default(),
        }
    }

    /// Adds an existing [`Auth`] context (for example built from cookies
    /// obtained by an application's embedded webview).
    pub fn with_auth(mut self, auth: Auth) -> Self {
        self.auth.extend(auth);
        self
    }

    /// Adds authentication from a raw `Cookie` header value.
    ///
    /// For example: `SAPISID=...; __Secure-3PSID=...; SID=...`.
    pub fn with_cookies(mut self, cookie_header: impl AsRef<str>) -> Result<Self> {
        self.auth
            .extend(Auth::from_cookie_header(cookie_header.as_ref()));
        Ok(self)
    }

    /// Adds authentication from a Netscape `cookies.txt` file.
    ///
    /// Cookies are sent to YouTube origins only, and a `SAPISIDHASH`
    /// `Authorization` header is generated automatically when a `SAPISID` or
    /// `__Secure-3PAPISID` cookie is present.
    pub fn with_cookie_file(mut self, path: impl AsRef<Path>) -> Result<Self> {
        self.auth.extend(Auth::from_file(path)?);
        Ok(self)
    }

    /// Returns true when a `SAPISID` cookie is available for authenticated
    /// InnerTube requests.
    pub fn is_authenticated(&self) -> bool {
        self.auth.has_sapisid()
    }

    /// Fetches metadata and the list of formats for a URL or raw video id.
    pub async fn video_info(&self, url_or_id: &str) -> Result<VideoInfo> {
        let video_id = parse_video_id(url_or_id)?;
        self.video_info_by_id(&video_id).await
    }

    /// Fetches metadata and formats for a validated 11-character video id.
    pub async fn video_info_by_id(&self, video_id: &str) -> Result<VideoInfo> {
        if !is_valid_video_id(video_id) {
            return Err(Error::VideoIdNotFound(video_id.to_string()));
        }

        let mut last_error = None;
        for profile in innertube::profiles_for(&self.auth) {
            match innertube::extract_video_info(
                &self.http,
                video_id,
                profile,
                self.user_agent.as_deref(),
                &self.auth,
            )
            .await
            {
                Ok(info) => return Ok(info),
                Err(error) => last_error = Some(error),
            }
        }

        // Cookie-capable clients return enciphered or SABR-only streams that
        // cannot be used without solving the JS player challenge, and some
        // (such as `web`) require a PO Token that this crate does not provide.
        // Retry the anonymous clients without any session cookies so public
        // videos keep working when the client is authenticated.
        if !self.auth.is_empty() {
            let anonymous_auth = Auth::default();
            for profile in innertube::PROFILES {
                if let Ok(info) = innertube::extract_video_info(
                    &self.http,
                    video_id,
                    profile,
                    self.user_agent.as_deref(),
                    &anonymous_auth,
                )
                .await
                {
                    return Ok(info);
                }
            }
        }

        Err(last_error.unwrap_or_else(|| Error::NoDownloadableFormats {
            video_id: video_id.to_string(),
            skipped: 0,
        }))
    }

    /// Fetches a playlist and all of its items (following continuation pages).
    ///
    /// No media is downloaded: the returned [`PlaylistInfo`] contains metadata
    /// and [`PlaylistItem`] entries that can be inspected, passed one by one to
    /// [`Client::video_info`] via [`PlaylistItem::watch_url`], or downloaded
    /// later.
    pub async fn playlist_info(&self, url_or_id: &str) -> Result<PlaylistInfo> {
        let playlist_id = parse_playlist_id(url_or_id)?;
        self.fetch_playlist(&playlist_id, None).await
    }

    /// Same as [`Client::playlist_info`] but stops after collecting at most
    /// `max_items` entries (the first page is still fetched to read metadata).
    pub async fn playlist_info_limited(
        &self,
        url_or_id: &str,
        max_items: usize,
    ) -> Result<PlaylistInfo> {
        let playlist_id = parse_playlist_id(url_or_id)?;
        self.fetch_playlist(&playlist_id, Some(max_items)).await
    }

    async fn fetch_playlist(
        &self,
        playlist_id: &str,
        max_items: Option<usize>,
    ) -> Result<PlaylistInfo> {
        let mut first_error = None;
        for profile in innertube::profiles_for(&self.auth) {
            match crate::playlist::extract_playlist(
                &self.http,
                playlist_id,
                profile,
                self.user_agent.as_deref(),
                &self.auth,
                max_items,
            )
            .await
            {
                Ok(info) => return Ok(info),
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }

        // Some authenticated client profiles do not expose the web playlist
        // browse layout.  Retry public playlists with the anonymous profiles
        // and without cookies, as `video_info` already does.
        if !self.auth.is_empty() {
            let anonymous_auth = Auth::default();
            for profile in innertube::PROFILES {
                match crate::playlist::extract_playlist(
                    &self.http,
                    playlist_id,
                    profile,
                    self.user_agent.as_deref(),
                    &anonymous_auth,
                    max_items,
                )
                .await
                {
                    Ok(info) => return Ok(info),
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                }
            }
        }

        Err(first_error.unwrap_or_else(|| Error::PlaylistUnavailable {
            playlist_id: playlist_id.to_string(),
            reason: "no client profile succeeded".to_string(),
        }))
    }

    /// Runs a mixed YouTube Music search (songs, videos, albums, artists and
    /// playlists) and returns the first page of results.
    ///
    /// Filtering is done client-side on [`SearchResults`] with methods such as
    /// [`SearchResults::songs`], [`SearchResults::albums`] and
    /// [`SearchResults::artists`].
    pub async fn search(&self, query: &str) -> Result<SearchResults> {
        self.search_inner(query, None, None).await
    }

    /// Same as [`Client::search`] but follows the continuation tokens of all
    /// result shelves until at least `max_items` mixed results are collected.
    pub async fn search_limited(&self, query: &str, max_items: usize) -> Result<SearchResults> {
        self.search_inner(query, Some(max_items), None).await
    }

    /// Performs a mixed search then follows only the continuation tokens of
    /// the shelf matching `kind` until `max_items` matching items are
    /// collected (or results are exhausted). Filtering remains client-side:
    /// no server-side filter parameter is sent.
    pub async fn search_filtered(
        &self,
        query: &str,
        kind: SearchKind,
        max_items: usize,
    ) -> Result<SearchResults> {
        self.search_inner(query, Some(max_items), Some(kind)).await
    }

    async fn search_inner(
        &self,
        query: &str,
        max_items: Option<usize>,
        filter: Option<SearchKind>,
    ) -> Result<SearchResults> {
        let query = query.trim();
        if query.is_empty() {
            return Err(Error::EmptyQuery);
        }
        crate::search::search_music(
            &self.http,
            &innertube::MUSIC_PROFILE,
            self.user_agent.as_deref(),
            &self.auth,
            query,
            max_items,
            filter,
        )
        .await
    }

    /// Lists all albums of an artist on YouTube Music.
    ///
    /// `artist` may be an artist browse id (`UC...` / `MPLA...`), a YouTube
    /// Music channel/browse URL, or a name resolved through a client-side
    /// filtered search. Each returned [`AlbumSummary`] exposes the album
    /// `browse_id` usable with [`Client::album_info_by_id`].
    pub async fn artist_albums(&self, artist: &str) -> Result<ArtistAlbums> {
        self.artist_albums_inner(artist, None).await
    }

    /// Same as [`Client::artist_albums`] but stops after `max_items` albums.
    pub async fn artist_albums_limited(
        &self,
        artist: &str,
        max_items: usize,
    ) -> Result<ArtistAlbums> {
        self.artist_albums_inner(artist, Some(max_items)).await
    }

    /// Lists all albums from an explicit artist browse id.
    pub async fn artist_albums_by_id(&self, artist_browse_id: &str) -> Result<ArtistAlbums> {
        self.artist_albums_by_id_inner(artist_browse_id, None).await
    }

    /// Same as [`Client::artist_albums_by_id`] but stops after `max_items`
    /// albums.
    pub async fn artist_albums_by_id_limited(
        &self,
        artist_browse_id: &str,
        max_items: usize,
    ) -> Result<ArtistAlbums> {
        self.artist_albums_by_id_inner(artist_browse_id, Some(max_items))
            .await
    }

    async fn artist_albums_inner(
        &self,
        artist: &str,
        max_items: Option<usize>,
    ) -> Result<ArtistAlbums> {
        let value = artist.trim();
        let browse_id = match crate::music::normalize_artist_browse_id(value) {
            Some(id) => id,
            None => self.resolve_artist_browse_id(value).await?,
        };
        self.artist_albums_by_id_inner(&browse_id, max_items).await
    }

    async fn artist_albums_by_id_inner(
        &self,
        artist_browse_id: &str,
        max_items: Option<usize>,
    ) -> Result<ArtistAlbums> {
        let browse_id =
            crate::music::normalize_artist_browse_id(artist_browse_id).ok_or_else(|| {
                Error::ArtistUnavailable {
                    artist_id: artist_browse_id.to_string(),
                    reason: "invalid artist browse id (expected UC... or a channel URL)"
                        .to_string(),
                }
            })?;
        crate::music::fetch_artist_albums(
            &self.http,
            &innertube::MUSIC_PROFILE,
            self.user_agent.as_deref(),
            &self.auth,
            &browse_id,
            max_items,
        )
        .await
    }

    async fn resolve_artist_browse_id(&self, query: &str) -> Result<String> {
        let results = self.search_filtered(query, SearchKind::Artist, 5).await?;
        let chosen = results
            .items
            .iter()
            .find(|item| item.title.trim().eq_ignore_ascii_case(query.trim()))
            .or_else(|| results.items.first())
            .ok_or_else(|| Error::ArtistNotFound(query.to_string()))?;
        chosen
            .browse_id
            .clone()
            .ok_or_else(|| Error::ArtistNotFound(query.to_string()))
    }

    /// Fetches album metadata and its ordered tracklist on YouTube Music.
    ///
    /// `album` may be an album browse id (`MPRE...`), a YouTube Music
    /// `/browse/MPRE...` URL, or an album name resolved through a client-side
    /// filtered search. Each [`AlbumTrack`] exposes a `video_id` usable with
    /// [`Client::video_info_by_id`] and `watch_url()`.
    pub async fn album_info(&self, album: &str) -> Result<AlbumInfo> {
        let value = album.trim();
        let browse_id = match crate::music::parse_album_browse_id(value) {
            Some(id) => id,
            None => self.resolve_album_browse_id(value).await?,
        };
        self.album_info_by_id(&browse_id).await
    }

    /// Fetches album metadata and its ordered tracklist from an explicit album
    /// browse id (`MPRE...`).
    pub async fn album_info_by_id(&self, album_browse_id: &str) -> Result<AlbumInfo> {
        let browse_id = crate::music::parse_album_browse_id(album_browse_id).ok_or_else(|| {
            Error::AlbumUnavailable {
                album_id: album_browse_id.to_string(),
                reason: "invalid album browse id (expected MPRE...)".to_string(),
            }
        })?;
        crate::music::fetch_album_info(
            &self.http,
            &innertube::MUSIC_PROFILE,
            self.user_agent.as_deref(),
            &self.auth,
            &browse_id,
        )
        .await
    }

    async fn resolve_album_browse_id(&self, query: &str) -> Result<String> {
        let results = self.search_filtered(query, SearchKind::Album, 10).await?;
        let chosen = results
            .items
            .iter()
            .find(|item| item.title.trim().eq_ignore_ascii_case(query.trim()))
            .or_else(|| results.items.first())
            .ok_or_else(|| Error::AlbumNotFound(query.to_string()))?;
        chosen
            .browse_id
            .clone()
            .ok_or_else(|| Error::AlbumNotFound(query.to_string()))
    }

    /// Downloads a single format to `path` without reporting progress.
    pub async fn download_format(
        &self,
        format: &Format,
        path: impl AsRef<Path>,
    ) -> Result<DownloadSummary> {
        self.download_format_with_progress(format, path, |_| {})
            .await
    }

    /// Downloads a single format into memory.
    ///
    /// Useful when the caller decodes the stream directly instead of keeping a
    /// temporary file on disk.
    pub async fn download_format_bytes(&self, format: &Format) -> Result<Vec<u8>> {
        download::download_format_bytes(&self.http, format).await
    }

    /// Downloads a single format to `path`, invoking `on_progress` as chunks arrive.
    pub async fn download_format_with_progress<F>(
        &self,
        format: &Format,
        path: impl AsRef<Path>,
        on_progress: F,
    ) -> Result<DownloadSummary>
    where
        F: FnMut(DownloadProgress),
    {
        download::download_format(&self.http, format, path, on_progress).await
    }
}
