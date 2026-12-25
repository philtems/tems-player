//! Remote audio sources (SFTP and WebDAV) support.
//!
//! Remote files are only downloaded when the player actually needs them
//! (current, previous or upcoming track).  Playlists therefore stay cheap to
//! load, even when they contain many remote entries.

use anyhow::{anyhow, bail, Context, Result};
use percent_encoding::percent_decode_str;
use std::collections::HashSet;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RemoteScheme {
    Sftp,
    WebDav,
    WebDavSecure,
}

#[derive(Clone, Debug)]
struct ParsedRemote {
    scheme: RemoteScheme,
    username: String,
    password: Option<String>,
    host: String,
    port: Option<u16>,
    path: String,
    base_url: Url,
}

/// Returns the URL scheme when `source` looks like a URL.
pub fn scheme(source: &Path) -> Option<String> {
    let text = source.to_string_lossy();
    let (scheme, rest) = text.split_once("://")?;
    if rest.is_empty() || scheme.is_empty() {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

pub fn is_http_source(source: &Path) -> bool {
    matches!(scheme(source).as_deref(), Some("http") | Some("https"))
}

/// YouTube links use the portable `youtube://` scheme (the `https://` part is
/// implied).  They are resolved and downloaded lazily like remote files.
pub fn is_youtube_source(source: &Path) -> bool {
    scheme(source).as_deref() == Some("youtube")
}

/// Live radio streams keep their historical behaviour: HTTP(S) URLs are
/// streamed instead of being downloaded completely.
pub fn is_remote_file_source(source: &Path) -> bool {
    matches!(
        scheme(source).as_deref(),
        Some("sftp") | Some("webdav") | Some("webdavs")
    )
}

pub fn is_remote_source(source: &Path) -> bool {
    is_http_source(source) || is_remote_file_source(source) || is_youtube_source(source)
}

pub fn is_supported_url(text: &str) -> bool {
    if is_youtube_source(Path::new(text.trim())) {
        return crate::youtube::classify_text(text).is_ok();
    }
    if crate::youtube::is_youtube_web_url(text) {
        return true;
    }
    let Ok(url) = Url::parse(text) else {
        return false;
    };
    matches!(
        url.scheme(),
        "http" | "https" | "sftp" | "webdav" | "webdavs"
    ) && url.host_str().is_some()
}

/// Add GUI-provided credentials to a URL that does not already contain them.
pub fn with_credentials(text: &str, username: &str, password: &str) -> Result<String> {
    if is_youtube_source(Path::new(text.trim())) {
        if !is_supported_url(text) {
            bail!("Invalid YouTube URL: {text}");
        }
        return Ok(text.trim().to_string());
    }
    if crate::youtube::is_youtube_web_url(text) {
        // YouTube links do not use username/password credentials.
        return Ok(text.trim().to_string());
    }
    let mut url = Url::parse(text).with_context(|| format!("Invalid URL: {text}"))?;
    if !is_supported_url(text) {
        bail!("Supported schemes: http://, https://, youtube://, sftp://, webdav:// and webdavs://");
    }
    if !username.is_empty() && url.username().is_empty() {
        url.set_username(username)
            .map_err(|_| anyhow!("Invalid username"))?;
    }
    if !password.is_empty() && url.password().is_none() {
        url.set_password(Some(password))
            .map_err(|_| anyhow!("Invalid password"))?;
    }
    Ok(url.to_string())
}

/// A filename suitable for the playlist.  Credentials are never displayed.
pub fn display_name(source: &Path) -> Option<String> {
    let text = source.to_string_lossy();
    if is_youtube_source(source) {
        return crate::youtube::display_name(source);
    }
    if is_remote_source(source) {
        let url = Url::parse(&text).ok()?;
        // Directory URLs end with a slash, so ignore trailing empty
        // segments instead of only looking at the last one.
        let name = url
            .path_segments()
            .and_then(|segments| segments.filter(|segment| !segment.is_empty()).last())?;
        return Some(percent_decode_str(name).decode_utf8_lossy().into_owned());
    }
    source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// Path part of a remote URL, decoded and without the server, scheme or
/// credentials.  Used by the remote browser so directory listings stay
/// readable.
pub fn display_remote_path(source: &Path) -> Option<String> {
    if !is_remote_source(source) {
        return None;
    }
    let url = Url::parse(&source.to_string_lossy()).ok()?;
    let path = percent_decode_str(url.path())
        .decode_utf8_lossy()
        .into_owned();
    Some(if path.is_empty() {
        "/".to_string()
    } else {
        path
    })
}

/// Server part of a remote URL (`host` or `host:port`), without credentials
/// or scheme.  Used as the remote browser's window title.
pub fn display_remote_server(source: &Path) -> Option<String> {
    if !is_remote_source(source) {
        return None;
    }
    let url = Url::parse(&source.to_string_lossy()).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// Path (without credentials or query) used for extension detection.
pub fn url_path(source: &Path) -> Option<String> {
    let text = source.to_string_lossy();
    if !is_remote_source(source) {
        return None;
    }
    Url::parse(&text).ok().map(|url| url.path().to_string())
}

/// Human-readable location, with any password removed and URL escapes
/// decoded.
pub fn display_location(source: &Path) -> String {
    let text = source.to_string_lossy();
    if is_youtube_source(source) {
        return text.into_owned();
    }
    if !is_remote_source(source) {
        return text.into_owned();
    }
    remote_display(source, true).unwrap_or_else(|| text.into_owned())
}

/// Human-readable parent location (directory) of a track, without the
/// filename.  Credentials, query parameters and URL escapes are never
/// displayed.
pub fn display_directory(source: &Path) -> String {
    let text = source.to_string_lossy();
    if is_youtube_source(source) {
        return "YouTube".to_string();
    }
    if !is_remote_source(source) {
        return source
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".to_string());
    }
    remote_display(source, false).unwrap_or_else(|| text.into_owned())
}

fn remote_display(source: &Path, keep_filename: bool) -> Option<String> {
    let text = source.to_string_lossy();
    let mut url = Url::parse(&text).ok()?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let encoded_path = url.path().to_owned();
    let decoded_path = percent_decode_str(&encoded_path)
        .decode_utf8_lossy()
        .into_owned();
    let path_start = url[..url::Position::BeforePath].len();
    let mut display = url.to_string();
    if keep_filename {
        display.replace_range(path_start..path_start + encoded_path.len(), &decoded_path);
    } else {
        let parent = decoded_path
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("/");
        let parent = if parent.is_empty() { "/" } else { parent };
        display.truncate(path_start);
        display.push_str(parent);
    }
    Some(display)
}

fn parse_remote(source: &Path) -> Result<Option<ParsedRemote>> {
    let text = source.to_string_lossy();
    let scheme_name = match scheme(source).as_deref() {
        Some("sftp") => RemoteScheme::Sftp,
        Some("webdav") => RemoteScheme::WebDav,
        Some("webdavs") => RemoteScheme::WebDavSecure,
        _ => return Ok(None),
    };
    let url = Url::parse(&text)
        .with_context(|| format!("Invalid remote URL: {}", display_location(source)))?;
    let host = url
        .host_str()
        .with_context(|| format!("Missing host in remote URL: {}", display_location(source)))?
        .to_string();
    let username = percent_decode_str(url.username())
        .decode_utf8_lossy()
        .into_owned();
    let password = url.password().map(|password| {
        percent_decode_str(password)
            .decode_utf8_lossy()
            .into_owned()
    });
    let path = percent_decode_str(url.path())
        .decode_utf8_lossy()
        .into_owned();
    Ok(Some(ParsedRemote {
        scheme: scheme_name,
        username,
        password,
        host,
        port: url.port(),
        path,
        base_url: url,
    }))
}

/// Downloads a remote file completely.  This is called lazily, from a decoder
/// thread, never while a playlist is being loaded.
pub fn fetch_remote_bytes(source: &Path) -> Result<Vec<u8>> {
    let parsed = parse_remote(source)?
        .with_context(|| format!("Not a remote file source: {}", display_location(source)))?;
    match parsed.scheme {
        RemoteScheme::Sftp => fetch_sftp(parsed),
        RemoteScheme::WebDav | RemoteScheme::WebDavSecure => fetch_webdav(parsed),
    }
}

/// Recursively lists the audio files below a remote URL.
///
/// If `source` points to a file, the file itself is returned (even when its
/// name has no audio extension, because the user explicitly selected it).
/// Directory entries are filtered with `is_wanted`.
pub fn collect_remote_files<F>(source: &Path, is_wanted: F) -> Result<Vec<PathBuf>>
where
    F: Fn(&Path) -> bool + Copy,
{
    let parsed = parse_remote(source)?
        .with_context(|| format!("Not a remote file source: {}", display_location(source)))?;
    match parsed.scheme {
        RemoteScheme::Sftp => collect_sftp_files(parsed, is_wanted),
        RemoteScheme::WebDav | RemoteScheme::WebDavSecure => {
            collect_webdav_files(source, parsed, is_wanted)
        }
    }
}

#[derive(Clone)]
pub struct RemoteEntry {
    pub source: PathBuf,
    pub is_directory: bool,
}

pub fn list_remote_directory(source: &Path) -> Result<Vec<RemoteEntry>> {
    let parsed = parse_remote(source)?
        .with_context(|| format!("Not a remote file source: {}", display_location(source)))?;
    match parsed.scheme {
        RemoteScheme::Sftp => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async move {
                let connection = open_sftp(&parsed).await?;
                let directory = sftp_remote_path(&parsed.path);
                let metadata = connection.sftp.metadata(directory.clone()).await?;
                if !metadata.is_dir() {
                    bail!("Remote URL is not a directory");
                }
                let mut entries = Vec::new();
                for entry in connection.sftp.read_dir(directory).await? {
                    let path = entry.path();
                    let is_directory =
                        matches!(entry.file_type(), russh_sftp::protocol::FileType::Dir);
                    if matches!(
                        entry.file_type(),
                        russh_sftp::protocol::FileType::Dir | russh_sftp::protocol::FileType::File
                    ) {
                        entries.push(RemoteEntry {
                            source: sftp_source_url(&parsed, &path),
                            is_directory,
                        });
                    }
                }
                entries.sort_by(|left, right| {
                    right
                        .is_directory
                        .cmp(&left.is_directory)
                        .then_with(|| left.source.cmp(&right.source))
                });
                Ok(entries)
            })
        }
        RemoteScheme::WebDav | RemoteScheme::WebDavSecure => {
            let client = webdav_client()?;
            let mut directory = webdav_request_url(&parsed)?;
            if !directory.path().ends_with('/') {
                directory.set_path(&format!("{}/", directory.path()));
            }
            let entries = webdav_propfind(&client, &directory, &parsed, "1")?
                .ok_or_else(|| anyhow!("The WebDAV server does not support directory browsing"))?;
            let mut result = Vec::new();
            for entry in entries {
                let Ok(mut child) = webdav_child_request_url(&directory, &entry.href) else {
                    continue;
                };
                if child.host_str() != directory.host_str()
                    || normalized_resource_url(&child) == normalized_resource_url(&directory)
                {
                    continue;
                }
                if entry.is_collection && !child.path().ends_with('/') {
                    child.set_path(&format!("{}/", child.path()));
                }
                result.push(RemoteEntry {
                    source: webdav_source_url(&parsed, &child)?,
                    is_directory: entry.is_collection,
                });
            }
            result.sort_by(|left, right| {
                right
                    .is_directory
                    .cmp(&left.is_directory)
                    .then_with(|| left.source.cmp(&right.source))
            });
            Ok(result)
        }
    }
}

struct SftpHandler;

impl russh::client::Handler for SftpHandler {
    type Error = anyhow::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Host-key pinning/known_hosts integration is left to a future release.
        Ok(true)
    }
}

struct SftpConnection {
    sftp: russh_sftp::client::SftpSession,
    _session: russh::client::Handle<SftpHandler>,
}

async fn open_sftp(parsed: &ParsedRemote) -> Result<SftpConnection> {
    let host = parsed.host.clone();
    let username = parsed.username.clone();
    let port = parsed.port.unwrap_or(22);
    let mut session = tokio::time::timeout(
        Duration::from_secs(30),
        russh::client::connect(
            Arc::new(russh::client::Config::default()),
            (host.as_str(), port),
            SftpHandler,
        ),
    )
    .await
    .map_err(|_| anyhow!("SFTP connection timed out"))??;
    let authenticated = tokio::time::timeout(
        Duration::from_secs(30),
        session.authenticate_password(
            username.clone(),
            parsed.password.clone().unwrap_or_default(),
        ),
    )
    .await
    .map_err(|_| anyhow!("SFTP authentication timed out"))??;
    if !authenticated.success() {
        bail!(
            "SFTP authentication failed for {}@{}",
            username,
            parsed.host
        );
    }
    let channel = session.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    let sftp = russh_sftp::client::SftpSession::new(channel.into_stream()).await?;
    Ok(SftpConnection {
        sftp,
        _session: session,
    })
}

fn sftp_remote_path(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else {
        path.to_string()
    }
}

fn sftp_source_url(parsed: &ParsedRemote, path: &str) -> PathBuf {
    let mut url = parsed.base_url.clone();
    url.set_query(None);
    url.set_fragment(None);
    if let Ok(mut segments) = url.path_segments_mut() {
        segments.clear();
        for segment in path.split('/').filter(|segment| !segment.is_empty()) {
            segments.push(segment);
        }
    }
    PathBuf::from(url.to_string())
}

fn fetch_sftp(parsed: ParsedRemote) -> Result<Vec<u8>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let connection = open_sftp(&parsed).await?;
        let path = sftp_remote_path(&parsed.path);
        let data = tokio::time::timeout(Duration::from_secs(300), connection.sftp.read(path))
            .await
            .map_err(|_| anyhow!("SFTP download timed out"))??;
        Ok(data)
    })
}

fn collect_sftp_files<F>(parsed: ParsedRemote, is_wanted: F) -> Result<Vec<PathBuf>>
where
    F: Fn(&Path) -> bool + Copy,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let connection = open_sftp(&parsed).await?;
        let root = sftp_remote_path(&parsed.path);
        let metadata = connection.sftp.metadata(root.clone()).await?;
        if !metadata.is_dir() {
            return Ok(vec![sftp_source_url(&parsed, &root)]);
        }
        let mut files = Vec::new();
        let mut pending = vec![root];
        let mut visited = HashSet::new();
        while let Some(directory) = pending.pop() {
            if !visited.insert(directory.clone()) {
                continue;
            }
            let entries = connection.sftp.read_dir(directory).await?;
            for entry in entries {
                let path = entry.path();
                match entry.file_type() {
                    russh_sftp::protocol::FileType::Dir => pending.push(path),
                    russh_sftp::protocol::FileType::File => {
                        let source_path = sftp_source_url(&parsed, &path);
                        if is_wanted(&source_path) {
                            files.push(source_path);
                        }
                    }
                    _ => {}
                }
            }
        }
        files.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
        Ok(files)
    })
}

fn webdav_client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(300))
        .user_agent("Mozilla/5.0 (compatible; TeMS-Player/0.2)")
        .build()?)
}

fn webdav_request_url(parsed: &ParsedRemote) -> Result<Url> {
    // `Url::set_scheme` cannot switch between the special http(s) schemes and
    // the non-special webdav(s) schemes, so rebuild the URL from its authority
    // and path components.
    let text = parsed.base_url.as_str();
    let rest = text.split_once("://").map(|(_, rest)| rest).unwrap_or(text);
    let scheme = if parsed.scheme == RemoteScheme::WebDavSecure {
        "https"
    } else {
        "http"
    };
    let mut url =
        Url::parse(&format!("{scheme}://{rest}")).map_err(|_| anyhow!("Invalid WebDAV URL"))?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
    Ok(url)
}

fn webdav_source_url(parsed: &ParsedRemote, request_url: &Url) -> Result<PathBuf> {
    // Keep the original WebDAV scheme and credentials, and only copy the
    // resource path/query from the request URL.  `Url::set_scheme` cannot
    // convert a special http(s) URL back to a non-special webdav scheme.
    let mut url = parsed.base_url.clone();
    url.set_path(request_url.path());
    if let Some(query) = request_url.query() {
        url.set_query(Some(query));
    }
    url.set_fragment(None);
    Ok(PathBuf::from(url.to_string()))
}

fn basic_auth(
    request: reqwest::blocking::RequestBuilder,
    parsed: &ParsedRemote,
) -> reqwest::blocking::RequestBuilder {
    if !parsed.username.is_empty() || parsed.password.is_some() {
        request.basic_auth(
            parsed.username.clone(),
            Some(parsed.password.clone().unwrap_or_default()),
        )
    } else {
        request
    }
}

fn fetch_webdav(parsed: ParsedRemote) -> Result<Vec<u8>> {
    let client = webdav_client()?;
    let request = basic_auth(
        client.get(webdav_request_url(&parsed)?).header(
            reqwest::header::ACCEPT,
            "audio/*, application/octet-stream;q=0.9, */*;q=0.8",
        ),
        &parsed,
    );
    let response = request.send()?;
    let status = response.status();
    if !status.is_success() {
        bail!("WebDAV HTTP status {status}");
    }
    Ok(response.bytes()?.to_vec())
}

#[derive(Debug)]
struct DavEntry {
    href: String,
    is_collection: bool,
}

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop><d:resourcetype/></d:prop>
</d:propfind>"#;

fn parse_dav_multistatus(xml: &str) -> Result<Vec<DavEntry>> {
    let document = roxmltree::Document::parse(xml).context("Invalid WebDAV XML response")?;
    let mut entries = Vec::new();
    for response in document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "response")
    {
        let href = response
            .children()
            .find(|node| node.is_element() && node.tag_name().name() == "href")
            .and_then(|node| node.text())
            .map(str::trim)
            .unwrap_or("");
        if href.is_empty() {
            continue;
        }
        let is_collection = response
            .descendants()
            .any(|node| node.is_element() && node.tag_name().name() == "collection");
        entries.push(DavEntry {
            href: href.to_string(),
            is_collection,
        });
    }
    Ok(entries)
}

fn webdav_propfind(
    client: &reqwest::blocking::Client,
    url: &Url,
    parsed: &ParsedRemote,
    depth: &str,
) -> Result<Option<Vec<DavEntry>>> {
    let request = basic_auth(
        client
            .request(
                reqwest::Method::from_bytes(b"PROPFIND")
                    .map_err(|_| anyhow!("Invalid WebDAV method"))?,
                url.clone(),
            )
            .header("Depth", depth)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/xml; charset=utf-8",
            )
            .header(
                reqwest::header::ACCEPT,
                "application/xml, text/xml, */*;q=0.8",
            )
            .body(PROPFIND_BODY),
        parsed,
    );
    let response = request.send()?;
    let status = response.status();
    if status == reqwest::StatusCode::METHOD_NOT_ALLOWED
        || status == reqwest::StatusCode::NOT_IMPLEMENTED
    {
        return Ok(None);
    }
    if !status.is_success() {
        bail!("WebDAV PROPFIND HTTP status {status}");
    }
    let text = response.text()?;
    if text.trim().is_empty() {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(parse_dav_multistatus(&text)?))
}

fn webdav_child_request_url(base: &Url, href: &str) -> Result<Url> {
    let mut child = base
        .join(href)
        .with_context(|| format!("Invalid WebDAV href: {href}"))?;
    child.set_fragment(None);
    Ok(child)
}

fn normalized_resource_url(url: &Url) -> String {
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let mut path = url.path().trim_end_matches('/').to_string();
    if path.is_empty() {
        path.push('/');
    }
    // Ignore the scheme: a reverse proxy may advertise https hrefs while the
    // configured source uses http (or vice versa).
    match url.port() {
        Some(port) => format!("{}:{}{}", url.host_str().unwrap_or(""), port, path),
        None => format!("{}{}", url.host_str().unwrap_or(""), path),
    }
}

fn collect_webdav_files<F>(
    source: &Path,
    parsed: ParsedRemote,
    is_wanted: F,
) -> Result<Vec<PathBuf>>
where
    F: Fn(&Path) -> bool + Copy,
{
    let client = webdav_client()?;
    let mut root = webdav_request_url(&parsed)?;
    let root_entries = webdav_propfind(&client, &root, &parsed, "0")?.unwrap_or_default();
    let root_key = normalized_resource_url(&root);
    let root_entry = root_entries
        .iter()
        .find(|entry| {
            webdav_child_request_url(&root, &entry.href)
                .map(|url| normalized_resource_url(&url) == root_key)
                .unwrap_or(false)
        })
        .or_else(|| root_entries.first());
    if !root_entry.is_some_and(|entry| entry.is_collection) {
        return Ok(vec![source.to_path_buf()]);
    }
    if !root.path().ends_with('/') {
        let path = format!("{}/", root.path());
        root.set_path(&path);
    }

    let mut files = Vec::new();
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    while let Some(mut directory) = pending.pop() {
        if !directory.path().ends_with('/') {
            let path = format!("{}/", directory.path());
            directory.set_path(&path);
        }
        if !visited.insert(normalized_resource_url(&directory)) {
            continue;
        }
        let entries = webdav_propfind(&client, &directory, &parsed, "1")?.unwrap_or_default();
        for entry in entries {
            let Ok(mut child) = webdav_child_request_url(&directory, &entry.href) else {
                continue;
            };
            // Never forward Basic credentials to another host advertised by
            // the WebDAV server.
            if child.host_str() != directory.host_str() {
                continue;
            }
            if normalized_resource_url(&child) == normalized_resource_url(&directory) {
                continue;
            }
            if entry.is_collection {
                if !child.path().ends_with('/') {
                    let path = format!("{}/", child.path());
                    child.set_path(&path);
                }
                pending.push(child);
            } else {
                let source_path = webdav_source_url(&parsed, &child)?;
                if is_wanted(&source_path) {
                    files.push(source_path);
                }
            }
        }
    }
    files.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
    Ok(files)
}

pub trait ReadSeek: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

/// Lazily materialised source: local files stay on disk, remote files are
/// downloaded once into memory and can then be probed and decoded repeatedly.
#[derive(Clone)]
pub struct SourceReader {
    source: PathBuf,
    bytes: Option<Arc<[u8]>>,
    length: Option<u64>,
    /// Memoised derived stream, used by compressed archive formats whose
    /// payload is needed by both the probe and the decoder.  Cloning a reader
    /// shares this cache.
    payload: Arc<Mutex<Option<Arc<[u8]>>>>,
}

impl SourceReader {
    pub fn open(source: &Path) -> Result<Self> {
        if is_youtube_source(source) {
            let bytes: Arc<[u8]> = crate::youtube::fetch_audio_bytes(source)?.into();
            let length = bytes.len() as u64;
            Ok(Self {
                source: source.to_path_buf(),
                bytes: Some(bytes),
                length: Some(length),
                payload: Arc::new(Mutex::new(None)),
            })
        } else if is_remote_file_source(source) {
            let bytes: Arc<[u8]> = fetch_remote_bytes(source)?.into();
            let length = bytes.len() as u64;
            Ok(Self {
                source: source.to_path_buf(),
                bytes: Some(bytes),
                length: Some(length),
                payload: Arc::new(Mutex::new(None)),
            })
        } else {
            let length = std::fs::metadata(source)
                .map(|metadata| metadata.len())
                .ok();
            Ok(Self {
                source: source.to_path_buf(),
                bytes: None,
                length,
                payload: Arc::new(Mutex::new(None)),
            })
        }
    }

    /// Builds a reader over an already-materialised buffer.  Used for decoded
    /// streams (for example the payload of a `.blr` archive) that do not
    /// correspond to a local path.
    pub fn from_shared_bytes(source: &Path, bytes: Arc<[u8]>) -> Self {
        let length = bytes.len() as u64;
        Self {
            source: source.to_path_buf(),
            bytes: Some(bytes),
            length: Some(length),
            payload: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub fn from_bytes_for_test(source: &Path, bytes: Vec<u8>) -> Self {
        Self::from_shared_bytes(source, bytes.into())
    }

    pub fn len(&self) -> Option<u64> {
        self.length
    }

    pub fn is_remote(&self) -> bool {
        self.bytes.is_some()
    }

    pub fn open_media_source(&self) -> Result<Box<dyn symphonia::core::io::MediaSource>> {
        if let Some(bytes) = &self.bytes {
            Ok(Box::new(Cursor::new(bytes.clone())))
        } else {
            Ok(Box::new(std::fs::File::open(&self.source)?))
        }
    }

    pub fn open_read(&self) -> Result<Box<dyn ReadSeek>> {
        if let Some(bytes) = &self.bytes {
            Ok(Box::new(Cursor::new(bytes.clone())))
        } else {
            Ok(Box::new(std::fs::File::open(&self.source)?))
        }
    }

    pub fn read_all(&self) -> Result<Vec<u8>> {
        let mut reader = self.open_read()?;
        let mut bytes = Vec::with_capacity(self.length.unwrap_or(0) as usize);
        reader.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Returns a memoised derived stream, computing it with `load` on first
    /// use.  Archive decoders use this so the costly expansion is performed
    /// once even though the UI probes the track before decoding it.
    pub fn cached_payload<F>(&self, load: F) -> Result<Arc<[u8]>>
    where
        F: FnOnce() -> Result<Vec<u8>>,
    {
        if let Some(payload) = self.payload.lock().unwrap().clone() {
            return Ok(payload);
        }
        let payload: Arc<[u8]> = load()?.into();
        *self.payload.lock().unwrap() = Some(payload.clone());
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sftp_credentials_and_percent_encoded_path() {
        let source = Path::new("sftp://alice:s%40cret@example.com:2222/music/My%20Song.flac");
        let parsed = parse_remote(source).unwrap().unwrap();
        assert_eq!(parsed.scheme, RemoteScheme::Sftp);
        assert_eq!(parsed.username, "alice");
        assert_eq!(parsed.password.as_deref(), Some("s@cret"));
        assert_eq!(parsed.host, "example.com");
        assert_eq!(parsed.port, Some(2222));
        assert_eq!(parsed.path, "/music/My Song.flac");
        assert_eq!(display_name(source).as_deref(), Some("My Song.flac"));
    }

    #[test]
    fn recognises_webdav_schemes_but_not_as_live_streams() {
        let webdav = Path::new("webdav://user:pass@example.com/share/song.mp3");
        let webdavs = Path::new("webdavs://example.com/share/song.flac");
        assert!(is_remote_file_source(webdav));
        assert!(is_remote_file_source(webdavs));
        assert!(!is_http_source(webdav));
        assert!(!is_http_source(webdavs));
        assert_eq!(url_path(webdav).as_deref(), Some("/share/song.mp3"));
        assert_eq!(display_name(webdavs).as_deref(), Some("song.flac"));
        assert_eq!(
            display_location(webdav),
            "webdav://example.com/share/song.mp3"
        );
    }

    #[test]
    fn display_location_decodes_url_escapes() {
        assert_eq!(
            display_location(Path::new(
                "sftp://alice:s%40cret@example.com:2222/My%20Music/My%20Song.flac"
            )),
            "sftp://example.com:2222/My Music/My Song.flac"
        );
        assert_eq!(
            display_location(Path::new(
                "webdavs://example.com/share/My%20Music/song.flac"
            )),
            "webdavs://example.com/share/My Music/song.flac"
        );
    }

    #[test]
    fn display_directory_omits_the_filename_for_local_and_remote_sources() {
        assert_eq!(
            display_directory(Path::new("/music/artist/album/song.flac")),
            "/music/artist/album"
        );
        assert_eq!(
            display_directory(Path::new(
                "sftp://alice:s%40cret@example.com:2222/My%20Music/My%20Song.flac"
            )),
            "sftp://example.com:2222/My Music"
        );
        assert_eq!(
            display_directory(Path::new(
                "webdavs://example.com/share/My%20Music/song.flac"
            )),
            "webdavs://example.com/share/My Music"
        );
    }

    #[test]
    fn display_remote_path_and_server_omit_scheme_and_credentials() {
        let source = Path::new("sftp://alice:s%40cret@example.com:2222/My%20Music/");
        assert_eq!(display_remote_path(source).as_deref(), Some("/My Music/"));
        assert_eq!(
            display_remote_server(source).as_deref(),
            Some("example.com:2222")
        );
        assert_eq!(
            display_remote_server(Path::new("webdavs://example.com/share/")).as_deref(),
            Some("example.com")
        );
        assert_eq!(display_remote_path(Path::new("/local/music")), None);
    }

    #[test]
    fn display_name_of_a_directory_url_ignores_the_trailing_slash() {
        assert_eq!(
            display_name(Path::new("sftp://example.com/music/My%20Music/")).as_deref(),
            Some("My Music")
        );
        assert_eq!(
            display_name(Path::new("webdav://example.com/share/album/")).as_deref(),
            Some("album")
        );
    }

    #[test]
    fn adds_gui_credentials_without_exposing_them_in_display_name() {
        let url = with_credentials("sftp://example.com/music/song.ogg", "bob", "p@ss").unwrap();
        assert!(url.contains("bob"));
        let parsed = parse_remote(Path::new(&url)).unwrap().unwrap();
        assert_eq!(parsed.username, "bob");
        assert_eq!(parsed.password.as_deref(), Some("p@ss"));
        assert_eq!(display_name(Path::new(&url)).as_deref(), Some("song.ogg"));
        assert!(!display_location(Path::new(&url)).contains("p@ss"));
    }

    #[test]
    fn parses_webdav_multistatus_and_builds_child_sources() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
            <d:multistatus xmlns:d="DAV:">
              <d:response>
                <d:href>/share/music/</d:href>
                <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat>
              </d:response>
              <d:response>
                <d:href>/share/music/My%20Song.mp3</d:href>
                <d:propstat><d:prop><d:resourcetype/></d:prop></d:propstat>
              </d:response>
            </d:multistatus>"#;
        let entries = parse_dav_multistatus(xml).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_collection);
        assert!(!entries[1].is_collection);

        let parsed = parse_remote(Path::new(
            "webdavs://alice:s%40cret@example.com:8443/share/music/",
        ))
        .unwrap()
        .unwrap();
        let root = webdav_request_url(&parsed).unwrap();
        assert_eq!(root.as_str(), "https://example.com:8443/share/music/");
        let child = webdav_child_request_url(&root, &entries[1].href).unwrap();
        let child_source = webdav_source_url(&parsed, &child).unwrap();
        let child_url = Url::parse(&child_source.to_string_lossy()).unwrap();
        assert_eq!(child_url.scheme(), "webdavs");
        assert_eq!(child_url.host_str(), Some("example.com"));
        assert_eq!(child_url.port(), Some(8443));
        assert_eq!(child_url.path(), "/share/music/My%20Song.mp3");
        assert_eq!(display_name(&child_source).as_deref(), Some("My Song.mp3"));
    }

    #[test]
    fn builds_sftp_child_urls_with_encoded_paths_and_credentials() {
        let parsed = parse_remote(Path::new("sftp://alice:s%40cret@example.com:2222/music"))
            .unwrap()
            .unwrap();
        let child = sftp_source_url(&parsed, "/music/My Song#1.flac");
        assert_eq!(
            child,
            PathBuf::from("sftp://alice:s%40cret@example.com:2222/music/My%20Song%231.flac")
        );
        assert_eq!(display_name(&child).as_deref(), Some("My Song#1.flac"));
    }

    #[test]
    fn recognises_youtube_sources_as_remote_not_live_streams() {
        let video = Path::new("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(is_youtube_source(video));
        assert!(is_remote_source(video));
        assert!(!is_http_source(video));
        assert!(!is_remote_file_source(video));
        assert_eq!(display_name(video).as_deref(), Some("YouTube: dQw4w9WgXcQ"));
        assert_eq!(display_directory(video), "YouTube");
        assert_eq!(
            display_location(video),
            "youtube://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
    }

    #[test]
    fn accepts_http_radio_and_remote_file_urls() {
        assert!(is_supported_url("https://radio.example/live.mp3"));
        assert!(is_supported_url("sftp://user:pass@host/path/file.flac"));
        assert!(is_supported_url("webdav://host/path/file.flac"));
        assert!(is_supported_url("youtube://www.youtube.com/watch?v=dQw4w9WgXcQ"));
        assert!(is_supported_url("https://music.youtube.com/watch?v=dQw4w9WgXcQ"));
        assert!(is_supported_url("youtube.com/watch?v=dQw4w9WgXcQ"));
        assert!(!is_supported_url("ftp://host/file.flac"));
        assert!(!is_supported_url("not a url"));
        assert_eq!(
            with_credentials(
                "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
                "user",
                "pass"
            )
            .unwrap(),
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
        );
    }
}
